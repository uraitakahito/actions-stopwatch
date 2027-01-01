//! GitHub の API に HTTPS で聞く。

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use actions_stopwatch_core::pace::{Reply, Wait};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_store::{self as store, CallId, Store};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::HeaderValue;
use hyper::{HeaderMap, Method, Request, StatusCode, Uri, header};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client as HyperClient;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;

use crate::api::{
    Annotation, Installation, InstalledRepos, Items, Job, JobPage, RateLimit, RateLimits, Run,
    RunPage,
};
use crate::auth::{Auth, BadKey, InstallationToken, Secret};

const BASE: &str = "https://api.github.com";
/// 応答 1 つを待つ長さの上限（本文を読み終わるまで）。
const TIMEOUT: Duration = Duration::from_secs(30);
/// 応答の本文の大きさの上限。job 100 個の応答でも 1 MB ほど。
const MAX_BODY: usize = 16 * 1024 * 1024;
/// 一覧の 1 ページの件数。これに満たないページは、終わりのページ。
pub const PER_PAGE: usize = 100;
/// 名の変わった repo は、GitHub が新しい path を教える。1 度だけたどる。
const MAX_MOVES: usize = 1;
/// installation token を取る path の終わり。
const ACCESS_TOKENS: &str = "/access_tokens";
/// 今の installation token を取り消す path。
const REVOKE: &str = "/installation/token";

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
    /// App を入れた account の外の repo（組織の repo など）。App は作った account にだけ入れる。
    OutsideAccount {
        account: String,
        repo: String,
    },
    /// GitHub が出した token に、読み取りのほかの権限が付いていた。使わずに捨てた。
    NotReadOnly(Vec<String>),
    /// GitHub が 200 でない答えを返した。
    Rejected {
        status: StatusCode,
        path: String,
        /// 聞きすぎで断られた時の、戻る時刻（UNIX 秒）。残りの回数を使い切った時も、二次の制限の時も。
        rate_limited_until: Option<i64>,
        /// 聞きすぎの断りのうち、残りの回数を使い切った物か（偽なら二次の制限。字を分けるため）。
        spent: bool,
        /// どう名乗って聞いたか（訳の字を分けるため）。
        named: Named,
    },
    /// 応答が、知っている形でない。
    Malformed {
        path: String,
        source: serde_json::Error,
    },
    /// token の応答が、知っている形でない。元の誤りは応答の字を含みうるので、持たない。
    MalformedToken,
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
            Self::OutsideAccount { account, repo } => write!(
                f,
                "{repo} は、GitHub App を入れた account（{account}）の repo でない。App で測れるのは、App を作った account の repo だけ（組織の repo は測れない）"
            ),
            Self::NotReadOnly(beyond) => write!(
                f,
                "GitHub が出した token に、読み取りのほかの権限（{}）が付いていた。使わずに止めた",
                beyond.join(" ")
            ),
            Self::Rejected {
                rate_limited_until: Some(_),
                spent: true,
                ..
            } => write!(f, "GitHub に聞ける回数を使い切った"),
            Self::Rejected {
                rate_limited_until: Some(_),
                ..
            } => write!(
                f,
                "GitHub に待てと言われた（二次の制限。続けて速く聞きすぎた。回数はまだ残っている）"
            ),
            Self::Rejected {
                status,
                path,
                named,
                ..
            } if *status == StatusCode::UNAUTHORIZED => match named {
                Named::App => write!(f, "GitHub が認証を断った（App ID か鍵の誤り）: {path}"),
                Named::Token => {
                    write!(
                        f,
                        "GitHub が token を断った（切れたか、取り消された）: {path}"
                    )
                }
                Named::Nobody => write!(f, "GitHub が認証を求めた: {path}"),
            },
            Self::Rejected {
                status,
                path,
                named,
                ..
            } if *status == StatusCode::NOT_FOUND => match named {
                Named::App => write!(
                    f,
                    "見つからない（名の誤りか、GitHub App を入れていない repo。App で測れるのは App を作った account の repo だけ。check-app で確かめる）: {path}"
                ),
                Named::Token => write!(
                    f,
                    "見つからない（名の誤りか、token で読めない repo）: {path}"
                ),
                Named::Nobody => write!(
                    f,
                    "見つからない（名の誤りか、公開でない repo。公開でない repo は --app で GitHub App として認証すると読める）: {path}"
                ),
            },
            Self::Rejected { status, path, .. }
                if *status == StatusCode::UNPROCESSABLE_ENTITY && path.ends_with(ACCESS_TOKENS) =>
            {
                write!(
                    f,
                    "GitHub が token を出さなかった（測る repo に GitHub App を入れていない・App の account の外の repo・名が変わった repo を前の名で名指した（今の名で）・App に無い権限を頼んだ のどれか。check-app で確かめる）: {path}"
                )
            }
            Self::Rejected { status, path, .. } => write!(f, "GitHub が {status} を返した: {path}"),
            Self::Malformed { path, source } => {
                write!(f, "GitHub の応答を読めない: {path}: {source}")
            }
            Self::MalformedToken => write!(f, "GitHub の token の応答を読めない"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// 聞きすぎで断られた時（残りの回数を使い切った・二次の制限）の、戻る時刻（UNIX 秒）。
    pub fn rate_limited_until(&self) -> Option<i64> {
        match self {
            Self::Rejected {
                rate_limited_until, ..
            } => *rate_limited_until,
            _ => None,
        }
    }
}

/// どう名乗って聞いたか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Nobody,
    Token,
    App,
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

/// 要求 1 つの名乗り。
#[derive(Clone, Copy)]
enum Caller<'a> {
    Anonymous,
    /// token を持つ物として（App の installation token も）。
    Token(&'a Secret),
    /// App 自身として（JWT）。token を取る時だけ。
    App(&'a Secret),
}

/// 今の時刻。試験では、進められる時計を渡す。
pub type Clock = Arc<dyn Fn() -> OffsetDateTime + Send + Sync>;

/// 要求は 1 つずつ送る（聞く関数がみな `&mut self` なので、並べて送れない）。
pub struct Client {
    http: HyperClient<HttpsConnector<HttpConnector>, Full<Bytes>>,
    base: String,
    auth: Auth,
    clock: Clock,
    pace: Option<Store>,
    /// 最後に送った読む要求（[`Client::take_call`]）。token を取る要求は入れない。
    last_call: Option<CallId>,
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
        let connector = if is_this_machine(base) {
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
            last_call: None,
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

    /// 前に呼んだ時より後に送った、最後の読む要求（`store` に残した行）を取り出す。送っていなければ `None`。
    ///
    /// 読む要求の前に取り直した token の要求は入らない（一覧の回の印は、一覧の要求に付けるため）。
    /// 移った先をたどったなら、最後に送った物。`paced` でなければ、いつも `None`。
    pub fn take_call(&mut self) -> Option<CallId> {
        self.last_call.take()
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

    /// 今の token に付いている権限（名と、`read` か `write`）。1 度も聞いていないか、App でなければ無い。
    /// token は読み取りだけに絞って頼むので、App に許された権限は [`Client::granted`] で見る。
    pub fn permissions(&self) -> Option<&BTreeMap<String, String>> {
        match &self.auth {
            Auth::App(app) => app.permissions(),
            Auth::Anonymous | Auth::Token(_) => None,
        }
    }

    /// App を入れた所で許された権限と、入れた account。1 度も token を取っていないか、App でなければ無い。
    pub fn granted(&self) -> Option<(&BTreeMap<String, String>, Option<&str>)> {
        match &self.auth {
            Auth::App(app) => app.installation().map(|i| {
                let account = i.account.as_ref().map(|a| a.login.as_str());
                (&i.permissions, account)
            }),
            Auth::Anonymous | Auth::Token(_) => None,
        }
    }

    /// App で名乗る時、`repo` が App を入れた account の物かを、測る前に確かめる（違えば 404 でなく訳を返す）。
    /// App でなければ何もしない。
    pub async fn check_owner(&mut self, repo: &RepoName) -> Result<(), Error> {
        if !matches!(self.auth, Auth::App(_)) {
            return Ok(());
        }
        let jwt = match &self.auth {
            Auth::App(app) if app.installation().is_none() => {
                Some(app.jwt((self.clock)()).map_err(Error::BadKey)?)
            }
            _ => None,
        };
        if let Some(jwt) = jwt {
            self.installation(&jwt).await?;
        }
        let account = match &self.auth {
            Auth::App(app) => app
                .installation()
                .and_then(|i| i.account.as_ref())
                .map(|a| a.login.clone()),
            _ => None,
        };
        match account {
            // GitHub の名は、大文字と小文字を分けない。
            Some(account) if !account.eq_ignore_ascii_case(repo.owner()) => {
                Err(Error::OutsideAccount {
                    account,
                    repo: repo.to_string(),
                })
            }
            _ => Ok(()),
        }
    }

    fn named(&self) -> Named {
        match self.auth {
            Auth::Anonymous => Named::Nobody,
            Auth::Token(_) => Named::Token,
            Auth::App(_) => Named::App,
        }
    }

    /// 新しい順に、直近の run を `limit` 件まで（100 まで）。
    pub async fn recent_runs(&mut self, repo: &RepoName, limit: u8) -> Result<Vec<Run>, Error> {
        let path = format!("/repos/{repo}/actions/runs?per_page={limit}");
        let page: RunPage = self.get(&path).await?;
        page.workflow_runs.all().map_err(malformed(&path))
    }

    /// run の一覧の 1 ページ（1 から）。新しい順に 100 件ずつ。読めない形の run は、読めた物と分けて返す。
    pub async fn runs(
        &mut self,
        repo: &RepoName,
        page: u32,
        etag: Option<&str>,
    ) -> Result<Answer<Items<Run>>, Error> {
        let path = format!("/repos/{repo}/actions/runs?per_page={PER_PAGE}&page={page}");
        Ok(match self.ask(&path, etag).await? {
            Answer::Unchanged => Answer::Unchanged,
            Answer::New { value, etag } => {
                let RunPage { workflow_runs } = value;
                // 後ろのページには 1 件しか無いことがある。読めない 1 件で、一覧を止めない。
                let value = match page {
                    1 => workflow_runs.some().map_err(malformed(&path))?,
                    _ => workflow_runs,
                };
                Answer::New { value, etag }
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

    /// run のいちばん新しい試み。
    pub async fn run(&mut self, repo: &RepoName, id: u64) -> Result<Run, Error> {
        self.get(&format!("/repos/{repo}/actions/runs/{id}")).await
    }

    /// 試み 1 つの job の 1 ページ（1 から）。読めない形の job は、読めた物と分けて返す。
    pub async fn job_page(
        &mut self,
        repo: &RepoName,
        id: u64,
        attempt: u32,
        page: u32,
    ) -> Result<JobPage, Error> {
        let path = jobs_path(repo, id, attempt, page);
        let JobPage { total_count, jobs } = self.get(&path).await?;
        let jobs = jobs.some().map_err(malformed(&path))?;
        Ok(JobPage { total_count, jobs })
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
            let next = self.job_page(repo, id, attempt, page).await?;
            let read = next.jobs.all();
            let read = read.map_err(malformed(&jobs_path(repo, id, attempt, page)))?;
            let empty = read.is_empty();
            jobs.extend(read.into_iter().filter(|job| seen.insert(job.id)));
            if empty || jobs.len() >= next.total_count {
                break;
            }
        }
        Ok(jobs)
    }

    /// job に付いた注記（取り消された訳が、ここにだけ出る）。1 ページ目だけ。
    pub async fn annotations(
        &mut self,
        repo: &RepoName,
        job: u64,
    ) -> Result<Vec<Annotation>, Error> {
        self.get(&format!(
            "/repos/{repo}/check-runs/{job}/annotations?per_page={PER_PAGE}"
        ))
        .await
    }

    async fn get<T: DeserializeOwned>(&mut self, path: &str) -> Result<T, Error> {
        match self.ask(path, None).await? {
            Answer::New { value, .. } => Ok(value),
            // etag を渡していないので、304 は来ないはず。
            Answer::Unchanged => Err(rejected(StatusCode::NOT_MODIFIED, path, None, self.named())),
        }
    }

    async fn ask<T: DeserializeOwned>(
        &mut self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<Answer<T>, Error> {
        let bearer = self.bearer().await;
        // token を取る要求は、読む要求ではない。取れずに落ちた時も残さない。
        self.last_call = None;
        let bearer = bearer?;
        let mut target = path.to_owned();
        let mut moves = 0;
        loop {
            let caller = bearer.as_ref().map_or(Caller::Anonymous, Caller::Token);
            let (status, headers, body) = self.send(Method::GET, &target, etag, caller).await?;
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
                _ => {
                    let now = (self.clock)();
                    return Err(refused(status, path, &headers, &body, now, self.named()));
                }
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
        if let Auth::App(app) = &mut self.auth
            && app.renewing(now)
        {
            // 切れた token の取り直しでは、許された権限が増えていないかも読み直す（1 時間に 1 回）。
            // 取れなかった後の聞き直しでは読み直さない（窓が狭い時に、これだけで使い切らないため）。
            app.forget();
            app.installed(None);
        }
        let id = self.installation(&jwt).await?;
        let path = format!("/app/installations/{id}{ACCESS_TOKENS}");
        let request = match &self.auth {
            Auth::App(app) => app.token_request(),
            _ => return Ok(None),
        };
        let (status, headers, body) = self
            .send_with(Method::POST, &path, None, Caller::App(&jwt), request)
            .await?;
        let Auth::App(app) = &mut self.auth else {
            return Ok(None);
        };
        if status == StatusCode::NOT_FOUND {
            // App を入れ直すと、番号が変わる。
            app.installed(None);
        }
        if status != StatusCode::CREATED {
            let now = (self.clock)();
            return Err(refused(status, &path, &headers, &body, now, Named::App));
        }
        let token: InstallationToken =
            serde_json::from_slice(&body).map_err(|_| Error::MalformedToken)?;
        match app.keep(token) {
            Ok(token) => Ok(Some(token)),
            Err((beyond, token)) => {
                // 使わない token も GitHub では 1 時間生きているので、取り消してから止める（落ちても止める）。
                let _ = self
                    .send(Method::DELETE, REVOKE, None, Caller::Token(&token))
                    .await;
                Err(Error::NotReadOnly(beyond))
            }
        }
    }

    /// App の入っている所。1 度聞いたら覚えておく。毎回聞くと、窓が 1 回分ずつしか空かない時に、
    /// これを聞くだけで使い切り、token を取る所まで進めない。
    async fn installation(&mut self, jwt: &Secret) -> Result<u64, Error> {
        if let Auth::App(app) = &self.auth
            && let Some(installation) = app.installation()
        {
            return Ok(installation.id);
        }
        // 自分の account にだけ入れる App なので、入っている所は 1 つ。
        let path = "/app/installations?per_page=1";
        let (status, headers, body) = self.send(Method::GET, path, None, Caller::App(jwt)).await?;
        if status != StatusCode::OK {
            let now = (self.clock)();
            return Err(refused(status, path, &headers, &body, now, Named::App));
        }
        let installations: Vec<Installation> = read(path, &body)?;
        let installation = installations
            .into_iter()
            .next()
            .ok_or(Error::NotInstalled)?;
        let id = installation.id;
        if let Auth::App(app) = &mut self.auth {
            app.installed(Some(installation));
        }
        Ok(id)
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
        caller: Caller<'_>,
    ) -> Result<(StatusCode, HeaderMap, Bytes), Error> {
        self.send_with(method, path, etag, caller, String::new())
            .await
    }

    /// 本文 `body`（JSON。空なら本文なし）を付けて、1 回だけ送る。
    async fn send_with(
        &mut self,
        method: Method,
        path: &str,
        etag: Option<&str>,
        caller: Caller<'_>,
        body: String,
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
        if let Caller::Token(secret) | Caller::App(secret) = caller {
            request = request.header(header::AUTHORIZATION, authorization(secret)?);
        }
        if !body.is_empty() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let request = request
            .body(Full::new(Bytes::from(body)))
            .map_err(|e| Error::Transport(e.to_string()))?;
        if let Some(store) = &self.pace {
            let admitted = store
                .admit_call((self.clock)())
                .await
                .map_err(Error::Store)?;
            self.last_call = Some(admitted.map_err(Error::Waiting)?);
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
            let mut reply = reply(
                parts.status,
                &parts.headers,
                body.as_deref().unwrap_or_default(),
            );
            let other_budget =
                matches!(caller, Caller::App(_)) || parts.status == StatusCode::UNAUTHORIZED;
            if other_budget && !reply.over_limit {
                // App 自身と、認証を断られた時の残りは、測るのに使う回数の残りではない。
                reply.remaining = None;
            }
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

/// 暗号なしで送ってよい、同じ機械の中か。字の頭だけでは、`http://127.0.0.1:1@…` のような別の host を見分けられない。
fn is_this_machine(base: &str) -> bool {
    base.parse::<Uri>()
        .is_ok_and(|uri| uri.scheme_str() == Some("http") && uri.host() == Some("127.0.0.1"))
}

fn authorization(secret: &Secret) -> Result<HeaderValue, Error> {
    let mut value = HeaderValue::try_from(format!("Bearer {}", secret.expose()))
        .map_err(|_| Error::Transport("token に、送れない字がある".to_owned()))?;
    value.set_sensitive(true);
    Ok(value)
}

fn read<T: DeserializeOwned>(path: &str, body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(malformed(path))
}

fn malformed(path: &str) -> impl Fn(serde_json::Error) -> Error {
    move |source| Error::Malformed {
        path: path.to_owned(),
        source,
    }
}

fn jobs_path(repo: &RepoName, id: u64, attempt: u32, page: u32) -> String {
    format!(
        "/repos/{repo}/actions/runs/{id}/attempts/{attempt}/jobs?per_page={PER_PAGE}&page={page}"
    )
}

fn refused(
    status: StatusCode,
    path: &str,
    headers: &HeaderMap,
    body: &[u8],
    now: OffsetDateTime,
    named: Named,
) -> Error {
    let limit = rate_limited_until(&reply(status, headers, body), now);
    rejected(status, path, limit, named)
}

/// `limit` は、聞きすぎの断りの時の、戻る時刻と、残りの回数を使い切ったか。
fn rejected(status: StatusCode, path: &str, limit: Option<(i64, bool)>, named: Named) -> Error {
    Error::Rejected {
        status,
        path: path.to_owned(),
        rate_limited_until: limit.map(|(until, _)| until),
        spent: limit.is_some_and(|(_, spent)| spent),
        named,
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

/// 聞きすぎで断られた時だけ、戻る時刻を返す。最後の 1 回が 404 だった時も残りは 0 なので、断りかは `reply` で見る。
/// 残りを使い切っていれば回数が戻る時刻、二次の制限なら待てと言われた長さの後（言われなければ GitHub の docs の
/// とおり 1 分の後）。
/// 使い切ったかも返す。
fn rate_limited_until(reply: &Reply, now: OffsetDateTime) -> Option<(i64, bool)> {
    if !reply.over_limit {
        return None;
    }
    let (until, spent) = match (reply.remaining, reply.reset) {
        (Some(0), Some(reset)) => (reset, true),
        _ => (
            now + reply.retry_after.unwrap_or(time::Duration::MINUTE),
            false,
        ),
    };
    Some((until.unix_timestamp(), spent))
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
    fn only_a_refusal_for_asking_too_much_is_a_rate_limit() {
        let now = OffsetDateTime::from_unix_timestamp(500).unwrap();
        let at = |status, headers: &[(&'static str, &str)], body: &str| {
            let mut map = HeaderMap::new();
            for (name, value) in headers {
                map.insert(*name, HeaderValue::from_str(value).unwrap());
            }
            rate_limited_until(&reply(status, &map, body.as_bytes()), now)
        };
        let spent = [
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1000"),
        ];
        assert_eq!(at(StatusCode::FORBIDDEN, &spent, ""), Some((1000, true)));
        assert_eq!(
            at(StatusCode::TOO_MANY_REQUESTS, &spent, ""),
            Some((1000, true))
        );
        // 二次の制限: 待てと言われた長さの後。言われなければ 1 分の後。
        let secondary = [("x-ratelimit-remaining", "40"), ("retry-after", "30")];
        assert_eq!(
            at(StatusCode::FORBIDDEN, &secondary, ""),
            Some((530, false))
        );
        assert_eq!(
            at(StatusCode::TOO_MANY_REQUESTS, &[], ""),
            Some((560, false))
        );
        let said = "You have exceeded a secondary rate limit";
        assert_eq!(at(StatusCode::FORBIDDEN, &[], said), Some((560, false)));
        // 権限が無い 403 と、残りが 0 の 404 は、聞きすぎではない。
        let left = [("x-ratelimit-remaining", "1")];
        assert_eq!(
            at(StatusCode::FORBIDDEN, &left, "Resource not accessible"),
            None
        );
        assert_eq!(at(StatusCode::NOT_FOUND, &spent, ""), None);
    }

    #[test]
    fn the_authorization_header_is_hidden_from_debug() {
        let value = authorization(&Secret::new("himitsu")).unwrap();
        assert_eq!(format!("{value:?}"), "Sensitive");
    }
}
