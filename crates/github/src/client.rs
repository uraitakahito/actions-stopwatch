//! GitHub の API に HTTPS で聞く。

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use actions_stopwatch_core::pace::{Reply, Wait};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_store::{self as store, Store};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper::header::HeaderValue;
use hyper::{HeaderMap, Method, Request, StatusCode, header};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client as HyperClient;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;

use crate::api::{Installation, InstalledRepos, Job, JobPage, RateLimit, RateLimits, Run, RunPage};
use crate::auth::{Auth, BadKey, InstallationToken, Secret};

const BASE: &str = "https://api.github.com";
/// 応答 1 つを待つ長さの上限（本文を読み終わるまで）。
const TIMEOUT: Duration = Duration::from_secs(30);
/// 応答の本文の大きさの上限。job 100 個の応答でも 1 MB ほど。
const MAX_BODY: usize = 16 * 1024 * 1024;
const PER_PAGE: usize = 100;
/// 名の変わった repo は、GitHub が新しい path を教える。1 度だけたどる。
const MAX_MOVES: usize = 1;

#[derive(Debug)]
pub enum Error {
    /// 届かなかった・途中で切れた。
    Transport(String),
    TimedOut,
    /// 今は送れない。送っていないか、聞きすぎだと断られた。
    Waiting(Wait),
    /// 送った記録を読み書きできない。記録なしには送らない。
    Store(store::Error),
    /// 署名に使えない鍵。
    BadKey(BadKey),
    /// App が、どこにも入っていない。
    NotInstalled,
    /// GitHub が 200 でない答えを返した。
    Rejected {
        status: StatusCode,
        path: String,
        /// 残りの回数が 0 の時の、戻る時刻（UNIX 秒）。
        rate_limited_until: Option<i64>,
    },
    /// 応答が、知っている形でない。
    Malformed {
        path: String,
        source: serde_json::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "GitHub に届かない: {e}"),
            Self::TimedOut => write!(f, "GitHub が {} 秒の内に答えない", TIMEOUT.as_secs()),
            Self::Waiting(wait) => write!(f, "GitHub に聞くのを {} まで待っている", wait.until),
            Self::Store(e) => write!(f, "GitHub に送った数を残せない: {e}"),
            Self::BadKey(e) => e.fmt(f),
            Self::NotInstalled => write!(f, "GitHub App が、まだどこにも install されていない"),
            Self::Rejected {
                rate_limited_until: Some(_),
                ..
            } => write!(f, "GitHub に聞ける回数を使い切った"),
            Self::Rejected { status, path, .. } if *status == StatusCode::UNAUTHORIZED => {
                write!(f, "GitHub が認証を断った（App ID か鍵の誤り）: {path}")
            }
            Self::Rejected { status, path, .. } if *status == StatusCode::NOT_FOUND => {
                write!(f, "見つからない（名の誤りか、読めない repo）: {path}")
            }
            Self::Rejected { status, path, .. } => write!(f, "GitHub が {status} を返した: {path}"),
            Self::Malformed { path, source } => {
                write!(f, "GitHub の応答を読めない: {path}: {source}")
            }
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// 回数を使い切って断られた時の、戻る時刻（UNIX 秒）。
    pub fn rate_limited_until(&self) -> Option<i64> {
        match self {
            Self::Rejected {
                rate_limited_until, ..
            } => *rate_limited_until,
            _ => None,
        }
    }
}

/// 前に聞いた時からの違い。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer<T> {
    Unchanged,
    New {
        value: T,
        /// 次に聞く時に渡すと、変わっていなければ [`Answer::Unchanged`] が返る。
        etag: Option<String>,
    },
}

/// 今の時刻。試験では、進められる時計を渡す。
pub type Clock = Arc<dyn Fn() -> OffsetDateTime + Send + Sync>;

/// 要求は 1 つずつ送る（聞く関数がみな `&mut self` なので、並べて送れない）。
pub struct Client {
    http: HyperClient<HttpsConnector<HttpConnector>, Empty<Bytes>>,
    base: String,
    auth: Auth,
    clock: Clock,
    pace: Option<Store>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        Self::at(BASE)
    }

    /// `base`（`https://…`、終わりに `/` を付けない）に聞く。暗号の無い `http://` は、試験の偽の GitHub
    /// （同じ機械の中）にだけ許す。
    pub fn at(base: &str) -> Self {
        let connector = HttpsConnectorBuilder::new().with_webpki_roots();
        let connector = if base.starts_with("http://127.0.0.1:") {
            connector.https_or_http()
        } else {
            connector.https_only()
        };
        Self {
            http: HyperClient::builder(TokioExecutor::new())
                .build(connector.enable_http1().build()),
            base: base.to_owned(),
            auth: Auth::Anonymous,
            clock: Arc::new(OffsetDateTime::now_utc),
            pace: None,
        }
    }

    /// 送った数を `store` に残し、窓と GitHub の言う待ちを守る。待つ間は送らずに [`Error::Waiting`] を返す。
    pub fn paced(self, store: Store, clock: Clock) -> Self {
        Self {
            pace: Some(store),
            clock,
            ..self
        }
    }

    pub fn authenticated(self, auth: Auth) -> Self {
        Self { auth, ..self }
    }

    /// 今の名乗りの、残りの回数。聞いても減らない。
    pub async fn rate_limit(&mut self) -> Result<RateLimit, Error> {
        let limits: RateLimits = self.get("/rate_limit").await?;
        Ok(limits.resources.core)
    }

    /// App を入れた repo の名をみな（`owner/name`）。App として名乗っている時だけ聞ける。
    pub async fn installed_repos(&mut self) -> Result<Vec<String>, Error> {
        let mut names = Vec::new();
        for page in 1.. {
            let next: InstalledRepos = self
                .get(&format!(
                    "/installation/repositories?per_page={PER_PAGE}&page={page}"
                ))
                .await?;
            let empty = next.repositories.is_empty();
            names.extend(next.repositories.into_iter().map(|repo| repo.full_name));
            if empty || names.len() >= next.total_count {
                break;
            }
        }
        Ok(names)
    }

    /// App に付いている権限（名と、`read` か `write`）。1 度も聞いていないか、App でなければ無い。
    pub fn permissions(&self) -> Option<&BTreeMap<String, String>> {
        match &self.auth {
            Auth::App(app) => app.permissions(),
            Auth::Anonymous | Auth::Token(_) => None,
        }
    }

    /// 新しい順に、直近の run を `limit` 件まで（100 まで）。
    pub async fn recent_runs(&mut self, repo: &RepoName, limit: u8) -> Result<Vec<Run>, Error> {
        let page: RunPage = self
            .get(&format!("/repos/{repo}/actions/runs?per_page={limit}"))
            .await?;
        Ok(page.workflow_runs)
    }

    /// run の一覧の 1 ページ（1 から）。新しい順に 100 件ずつ。
    pub async fn runs(
        &mut self,
        repo: &RepoName,
        page: u32,
        etag: Option<&str>,
    ) -> Result<Answer<Vec<Run>>, Error> {
        let path = format!("/repos/{repo}/actions/runs?per_page={PER_PAGE}&page={page}");
        Ok(match self.ask(&path, etag).await? {
            Answer::Unchanged => Answer::Unchanged,
            Answer::New { value, etag } => {
                let RunPage { workflow_runs } = value;
                Answer::New {
                    value: workflow_runs,
                    etag,
                }
            }
        })
    }

    /// run の試み 1 つ。一覧にはいちばん新しい試みしか出ないので、前の試みはこれで聞く。
    pub async fn run_attempt(
        &mut self,
        repo: &RepoName,
        id: u64,
        attempt: u32,
    ) -> Result<Run, Error> {
        self.get(&format!(
            "/repos/{repo}/actions/runs/{id}/attempts/{attempt}"
        ))
        .await
    }

    /// 試み 1 つの job をみな。100 個を越えたらページをめくる。
    /// 途中のページで待ちになると、読めた分も捨てる。窓が 1 度に通す 5 ページ（500 個）を越える試みは、読み終われない。
    pub async fn jobs(
        &mut self,
        repo: &RepoName,
        id: u64,
        attempt: u32,
    ) -> Result<Vec<Job>, Error> {
        let mut jobs: Vec<Job> = Vec::new();
        // 聞いている間に job が増えると、同じ job が次のページにも出る。
        let mut seen = HashSet::new();
        for page in 1.. {
            let next: JobPage = self
                .get(&format!(
                    "/repos/{repo}/actions/runs/{id}/attempts/{attempt}/jobs?per_page={PER_PAGE}&page={page}"
                ))
                .await?;
            let empty = next.jobs.is_empty();
            jobs.extend(next.jobs.into_iter().filter(|job| seen.insert(job.id)));
            if empty || jobs.len() >= next.total_count {
                break;
            }
        }
        Ok(jobs)
    }

    async fn get<T: DeserializeOwned>(&mut self, path: &str) -> Result<T, Error> {
        match self.ask(path, None).await? {
            Answer::New { value, .. } => Ok(value),
            // etag を渡していないので、304 は来ないはず。
            Answer::Unchanged => Err(rejected(StatusCode::NOT_MODIFIED, path, None)),
        }
    }

    async fn ask<T: DeserializeOwned>(
        &mut self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<Answer<T>, Error> {
        let bearer = self.bearer().await?;
        let mut target = path.to_owned();
        let mut moves = 0;
        loop {
            let (status, headers, body) = self
                .send(Method::GET, &target, etag, bearer.as_ref())
                .await?;
            if status == StatusCode::OK {
                let value = read(path, &body)?;
                let etag = text(&headers, header::ETAG.as_str()).map(str::to_owned);
                return Ok(Answer::New { value, etag });
            }
            if status == StatusCode::NOT_MODIFIED {
                return Ok(Answer::Unchanged);
            }
            match self.moved_to(status, &headers) {
                Some(next) if moves < MAX_MOVES => {
                    target = next;
                    moves += 1;
                }
                _ => return Err(refused(status, path, &headers)),
            }
        }
    }

    /// 要求に付ける token。App なら、切れる前に取り直す。
    async fn bearer(&mut self) -> Result<Option<Secret>, Error> {
        let now = (self.clock)();
        let jwt = match &self.auth {
            Auth::Anonymous => return Ok(None),
            Auth::Token(token) => return Ok(Some(token.clone())),
            Auth::App(app) => match app.token(now) {
                Some(token) => return Ok(Some(token)),
                None => app.jwt(now).map_err(Error::BadKey)?,
            },
        };
        // 自分の account にだけ入れる App なので、入っている所は 1 つ。
        let path = "/app/installations?per_page=1";
        let (status, headers, body) = self.send(Method::GET, path, None, Some(&jwt)).await?;
        if status != StatusCode::OK {
            return Err(refused(status, path, &headers));
        }
        let installations: Vec<Installation> = read(path, &body)?;
        let Installation { id } = installations.first().ok_or(Error::NotInstalled)?;
        let path = format!("/app/installations/{id}/access_tokens");
        let (status, headers, body) = self.send(Method::POST, &path, None, Some(&jwt)).await?;
        if status != StatusCode::CREATED {
            return Err(refused(status, &path, &headers));
        }
        let token: InstallationToken = read(&path, &body)?;
        Ok(match &mut self.auth {
            Auth::App(app) => Some(app.keep(token)),
            Auth::Anonymous | Auth::Token(_) => None,
        })
    }

    /// 移った先の path。同じ所（`base`）の中だけをたどる。
    fn moved_to(&self, status: StatusCode, headers: &HeaderMap) -> Option<String> {
        if !status.is_redirection() {
            return None;
        }
        let path = text(headers, header::LOCATION.as_str())?.strip_prefix(&self.base)?;
        path.starts_with('/').then(|| path.to_owned())
    }

    /// 1 回だけ送る。窓が閉じていれば送らない。
    async fn send(
        &mut self,
        method: Method,
        path: &str,
        etag: Option<&str>,
        bearer: Option<&Secret>,
    ) -> Result<(StatusCode, HeaderMap, Bytes), Error> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header(header::ACCEPT, "application/vnd.github+json")
            .header(header::USER_AGENT, "actions-stopwatch")
            .header("x-github-api-version", "2022-11-28");
        if let Some(etag) = etag {
            request = request.header(header::IF_NONE_MATCH, etag);
        }
        if let Some(bearer) = bearer {
            let value = HeaderValue::try_from(format!("Bearer {}", bearer.expose()));
            let mut value =
                value.map_err(|_| Error::Transport("token に、送れない字がある".to_owned()))?;
            value.set_sensitive(true);
            request = request.header(header::AUTHORIZATION, value);
        }
        let request = request
            .body(Empty::new())
            .map_err(|e| Error::Transport(e.to_string()))?;
        if let Some(store) = &self.pace {
            let admitted = store
                .admit_call((self.clock)())
                .await
                .map_err(Error::Store)?;
            admitted.map_err(Error::Waiting)?;
        }
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        let (parts, body) = tokio::time::timeout_at(deadline, self.http.request(request))
            .await
            .map_err(|_| Error::TimedOut)?
            .map_err(|e| Error::Transport(with_causes(&e)))?
            .into_parts();
        let body = tokio::time::timeout_at(deadline, Limited::new(body, MAX_BODY).collect())
            .await
            .map_err(|_| Error::TimedOut)
            .and_then(|read| read.map_err(|e| Error::Transport(with_causes(e.as_ref()))))
            .map(|read| read.to_bytes());
        if parts.status == StatusCode::UNAUTHORIZED
            && let Auth::App(app) = &mut self.auth
        {
            // 取り消された token を使い続けない。次に聞く時に取り直す。
            app.forget();
        }
        // 本文が途中で切れても、断られたことは番号と header で分かるので、先に待ちを残す。
        if let Some(store) = &self.pace {
            let reply = reply(
                parts.status,
                &parts.headers,
                body.as_deref().unwrap_or_default(),
            );
            let hold = store.settle_call(&reply, (self.clock)()).await;
            // 断られていなければ答えは貰えているので、待つのは次に送る時から。
            if let Some(hold) = hold.map_err(Error::Store)?
                && reply.over_limit
            {
                return Err(Error::Waiting(hold.into()));
            }
        }
        Ok((parts.status, parts.headers, body?))
    }
}

fn read<T: DeserializeOwned>(path: &str, body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|source| Error::Malformed {
        path: path.to_owned(),
        source,
    })
}

fn refused(status: StatusCode, path: &str, headers: &HeaderMap) -> Error {
    let until = rate_limited_until(
        status,
        number(headers, "x-ratelimit-remaining"),
        number(headers, "x-ratelimit-reset"),
    );
    rejected(status, path, until)
}

fn rejected(status: StatusCode, path: &str, rate_limited_until: Option<i64>) -> Error {
    Error::Rejected {
        status,
        path: path.to_owned(),
        rate_limited_until,
    }
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn number(headers: &HeaderMap, name: &str) -> Option<i64> {
    text(headers, name)?.parse().ok()
}

fn reply(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> Reply {
    let retry_after = number(headers, header::RETRY_AFTER.as_str());
    let remaining = number(headers, "x-ratelimit-remaining");
    // 403 は、権限が無い時にも返る。聞きすぎの断りかは、待つ長さ・残りの回数・訳の文で見分ける。
    let over_limit = status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::FORBIDDEN
            && (retry_after.is_some()
                || remaining == Some(0)
                || String::from_utf8_lossy(body)
                    .to_lowercase()
                    .contains("rate limit"));
    Reply {
        over_limit,
        retry_after: retry_after.map(time::Duration::seconds),
        remaining,
        reset: number(headers, "x-ratelimit-reset")
            .and_then(|at| OffsetDateTime::from_unix_timestamp(at).ok()),
    }
}

/// 回数を使い切って断られた時だけ、戻る時刻を返す。最後の 1 回が 404 だった時も残りは 0 なので、断りの番号も見る。
fn rate_limited_until(
    status: StatusCode,
    remaining: Option<i64>,
    reset: Option<i64>,
) -> Option<i64> {
    let refused = matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    );
    (refused && remaining == Some(0)).then_some(reset).flatten()
}

/// hyper の誤りは、訳（名前を引けない・証明書が合わない など）を内側の誤りに持つ。
fn with_causes(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(e) = source {
        text.push_str(": ");
        text.push_str(&e.to_string());
        source = e.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refusal_with_nothing_left_is_a_rate_limit() {
        let at = |status, remaining| rate_limited_until(status, Some(remaining), Some(1000));
        assert_eq!(at(StatusCode::FORBIDDEN, 0), Some(1000));
        assert_eq!(at(StatusCode::TOO_MANY_REQUESTS, 0), Some(1000));
        assert_eq!(at(StatusCode::FORBIDDEN, 1), None);
        assert_eq!(at(StatusCode::NOT_FOUND, 0), None);
    }
}
