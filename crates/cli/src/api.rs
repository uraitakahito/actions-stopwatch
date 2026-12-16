//! `repo` と `runs` — API の server に頼み、答えを字にする。

use std::fmt::Write;
use std::time::Duration;

use actions_stopwatch_client::config::retry::RetryConfig;
use actions_stopwatch_client::config::timeout::TimeoutConfig;
use actions_stopwatch_client::config::{BehaviorVersion, Config};
use actions_stopwatch_client::error::{ProvideErrorMetadata, SdkError};
use actions_stopwatch_client::types::{Repo, RunAttempt};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::timing::{Conclusion, Span, Status};
use aws_smithy_types::DateTime;
use time::{OffsetDateTime, UtcOffset};

use crate::probe::{clock, minutes, printable, run_state, workflow_name};

/// 1 つの頼みを待つ長さ。server は 5 秒で諦めて答えるので、それより長くする。
const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Api {
    client: actions_stopwatch_client::Client,
    url: String,
}

impl Api {
    pub fn new(url: &str) -> Result<Self, String> {
        let url = url.trim_end_matches('/');
        if !url.starts_with("http://") {
            return Err("API の URL は http:// で始める".to_owned());
        }
        let config = Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .endpoint_url(url)
            .http_client(aws_smithy_http_client::Builder::new().build_http())
            .retry_config(RetryConfig::disabled())
            .timeout_config(TimeoutConfig::builder().operation_timeout(TIMEOUT).build())
            .build();
        Ok(Self {
            client: actions_stopwatch_client::Client::from_conf(config),
            url: url.to_owned(),
        })
    }

    pub async fn add_repo(&self, repo: &RepoName, offset: UtcOffset) -> Result<String, String> {
        let put = self.client.put_repo();
        let answer = put.owner(repo.owner()).name(repo.name()).send().await;
        let answer = answer.map_err(|e| self.describe(&e))?;
        Ok(repo_line(answer.repo(), offset))
    }

    pub async fn list_repos(&self, offset: UtcOffset) -> Result<String, String> {
        let answer = self.client.list_repos().send().await;
        let answer = answer.map_err(|e| self.describe(&e))?;
        if answer.repos().is_empty() {
            return Ok("repo が無い（repo add で足す）\n".to_owned());
        }
        Ok(answer
            .repos()
            .iter()
            .map(|repo| repo_line(repo, offset))
            .collect())
    }

    pub async fn remove_repo(&self, repo: &RepoName) -> Result<String, String> {
        let remove = self.client.remove_repo();
        let answer = remove.owner(repo.owner()).name(repo.name()).send().await;
        answer.map_err(|e| self.describe(&e))?;
        Ok(format!("{repo} を外し、記録も消した\n"))
    }

    pub async fn runs(
        &self,
        repo: Option<&RepoName>,
        limit: u16,
        now: OffsetDateTime,
        offset: UtcOffset,
    ) -> Result<String, String> {
        let answer = self
            .client
            .list_runs()
            .set_repo(repo.map(RepoName::to_string))
            .max_results(limit.into())
            .send()
            .await
            .map_err(|e| self.describe(&e))?;
        if answer.attempts().is_empty() {
            return Ok("run が無い\n".to_owned());
        }
        Ok(answer
            .attempts()
            .iter()
            .map(|attempt| run_line(attempt, now, offset))
            .collect())
    }

    fn no_answer(&self) -> String {
        format!(
            "API の server（{}）が答えない。足す・外す頼みなら、済んだかを repo list で見る",
            self.url
        )
    }

    fn describe<E, R>(&self, error: &SdkError<E, R>) -> String
    where
        E: ProvideErrorMetadata + std::error::Error + 'static,
        R: std::fmt::Debug,
    {
        match error {
            SdkError::ServiceError(e) => match e.err().message() {
                Some(message) => printable(message),
                None => format!("{} の答えが読めない", self.url),
            },
            // 頼みは届いていて、後で済むこともある。
            SdkError::TimeoutError(_) => self.no_answer(),
            SdkError::DispatchFailure(e) if e.is_timeout() => self.no_answer(),
            SdkError::DispatchFailure(_) => format!(
                "API の server（{}）に届かない: {}",
                self.url,
                root_cause(error)
            ),
            _ => format!("{} の答えが読めない", self.url),
        }
    }
}

/// 誤りのいちばん奥の訳（「Connection refused」など）。外側は、部品の中の形しか言わない。
fn root_cause(error: &dyn std::error::Error) -> String {
    let mut cause = error;
    while let Some(deeper) = cause.source() {
        cause = deeper;
    }
    cause.to_string()
}

fn repo_line(repo: &Repo, offset: UtcOffset) -> String {
    let since = match repo.recorded_since().and_then(instant) {
        Some(at) => format!("{} から測っている", clock(at, offset)),
        None => "測っていない（残した run があるだけ）".to_owned(),
    };
    format!("{}  {since}\n", printable(repo.name()))
}

fn run_line(attempt: &RunAttempt, now: OffsetDateTime, offset: UtcOffset) -> String {
    let status = Status::from_word(attempt.status());
    let conclusion = attempt.conclusion().map(Conclusion::from_word);
    let mut line = format!(
        "{}  {} #{} 試み {}  {}",
        printable(attempt.repo()),
        printable(workflow_name(attempt.workflow())),
        attempt.run_number(),
        attempt.attempt(),
        run_state(status, conclusion),
    );
    if let Some(start) = instant(attempt.started_at()) {
        let end = attempt.ended_at().and_then(instant).unwrap_or(now);
        // String への write! は落ちない。
        let _ = write!(
            line,
            "  {} から  {}",
            clock(start, offset),
            minutes(Span::new(start, end).duration())
        );
    }
    let _ = writeln!(
        line,
        "  （{}・{}）",
        printable(attempt.event()),
        printable(attempt.branch().unwrap_or("-")),
    );
    line
}

fn instant(at: &DateTime) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(at.as_nanos()).ok()
}
