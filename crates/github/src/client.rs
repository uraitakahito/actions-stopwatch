//! GitHub の API に HTTPS で聞く。今は認証無しで、公開の repo だけを読める。

use std::fmt;
use std::time::Duration;

use actions_stopwatch_core::repo::RepoName;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper::{Request, StatusCode, header};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client as HyperClient;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde::de::DeserializeOwned;

use crate::api::{Job, JobPage, Run, RunPage};

const BASE: &str = "https://api.github.com";
/// 応答 1 つを待つ長さの上限（本文を読み終わるまで）。
const TIMEOUT: Duration = Duration::from_secs(30);
/// 応答の本文の大きさの上限。job 100 個の応答でも 1 MB ほど。
const MAX_BODY: usize = 16 * 1024 * 1024;
const JOBS_PER_PAGE: usize = 100;

#[derive(Debug)]
pub enum Error {
    /// 届かなかった・途中で切れた。
    Transport(String),
    TimedOut,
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
            Self::Rejected {
                rate_limited_until: Some(_),
                ..
            } => write!(
                f,
                "GitHub に聞ける回数を使い切った（認証無しは 1 時間に 60 回）"
            ),
            Self::Rejected { status, path, .. } if *status == StatusCode::NOT_FOUND => {
                write!(f, "見つからない（名の誤りか、公開でない repo）: {path}")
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

pub struct Client {
    http: HyperClient<HttpsConnector<HttpConnector>, Empty<Bytes>>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        let connector = HttpsConnectorBuilder::new()
            .with_webpki_roots()
            .https_only()
            .enable_http1()
            .build();
        Self {
            http: HyperClient::builder(TokioExecutor::new()).build(connector),
        }
    }

    /// 新しい順に、直近の run を `limit` 件まで（100 まで）。
    pub async fn recent_runs(&self, repo: &RepoName, limit: u8) -> Result<Vec<Run>, Error> {
        let page: RunPage = self
            .get(&format!("/repos/{repo}/actions/runs?per_page={limit}"))
            .await?;
        Ok(page.workflow_runs)
    }

    /// run の試み 1 つ。一覧にはいちばん新しい試みしか出ないので、前の試みはこれで聞く。
    pub async fn run_attempt(&self, repo: &RepoName, id: u64, attempt: u32) -> Result<Run, Error> {
        self.get(&format!(
            "/repos/{repo}/actions/runs/{id}/attempts/{attempt}"
        ))
        .await
    }

    /// 試み 1 つの job をみな。100 個を越えたらページをめくる。
    pub async fn jobs(&self, repo: &RepoName, id: u64, attempt: u32) -> Result<Vec<Job>, Error> {
        let mut jobs: Vec<Job> = Vec::new();
        for page in 1.. {
            let next: JobPage = self
                .get(&format!(
                    "/repos/{repo}/actions/runs/{id}/attempts/{attempt}/jobs?per_page={JOBS_PER_PAGE}&page={page}"
                ))
                .await?;
            let empty = next.jobs.is_empty();
            jobs.extend(next.jobs);
            if empty || jobs.len() >= next.total_count {
                break;
            }
        }
        Ok(jobs)
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let request = Request::get(format!("{BASE}{path}"))
            .header(header::ACCEPT, "application/vnd.github+json")
            .header(header::USER_AGENT, "actions-stopwatch")
            .header("x-github-api-version", "2022-11-28")
            .body(Empty::new())
            .map_err(|e| Error::Transport(e.to_string()))?;
        let (parts, body) = tokio::time::timeout(TIMEOUT, async {
            let response = self
                .http
                .request(request)
                .await
                .map_err(|e| Error::Transport(with_causes(&e)))?;
            let (parts, body) = response.into_parts();
            let body = Limited::new(body, MAX_BODY)
                .collect()
                .await
                .map_err(|e| Error::Transport(with_causes(e.as_ref())))?
                .to_bytes();
            Ok((parts, body))
        })
        .await
        .map_err(|_| Error::TimedOut)??;
        if parts.status != StatusCode::OK {
            let header = |name: &str| parts.headers.get(name)?.to_str().ok()?.parse::<i64>().ok();
            return Err(Error::Rejected {
                status: parts.status,
                path: path.to_owned(),
                rate_limited_until: rate_limited_until(
                    parts.status,
                    header("x-ratelimit-remaining"),
                    header("x-ratelimit-reset"),
                ),
            });
        }
        serde_json::from_slice(&body).map_err(|source| Error::Malformed {
            path: path.to_owned(),
            source,
        })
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
