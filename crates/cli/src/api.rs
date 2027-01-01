//! `repo`・`runs`・`status` — API の server に頼み、答えを字にする。

use std::fmt::Write;
use std::time::Duration;

use actions_stopwatch_client::config::retry::RetryConfig;
use actions_stopwatch_client::config::timeout::TimeoutConfig;
use actions_stopwatch_client::config::{BehaviorVersion, Config};
use actions_stopwatch_client::error::{ProvideErrorMetadata, SdkError};
use actions_stopwatch_client::operation::get_collector_state::GetCollectorStateOutput;
use actions_stopwatch_client::types::{Repo, RepoListing, RunAttempt};
use actions_stopwatch_core::collector::{self, Reason, State};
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

    /// 測っている repo の名（run を残しただけで測っていない repo は入れない）。
    pub async fn measured(&self) -> Result<Vec<String>, String> {
        let answer = self.client.list_repos().send().await;
        let answer = answer.map_err(|e| self.describe(&e))?;
        let measured = answer
            .repos()
            .iter()
            .filter(|r| r.recorded_since().is_some());
        Ok(measured.map(|repo| repo.name().to_owned()).collect())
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
            .map(|attempt| run_line(attempt, offset))
            .collect())
    }

    pub async fn status(&self, offset: UtcOffset) -> Result<String, String> {
        let answer = self.client.get_collector_state().send().await;
        let answer = answer.map_err(|e| self.describe(&e))?;
        let repos = answer.repos().iter();
        let repos: String = repos.map(|repo| listing_line(repo, offset)).collect();
        Ok(collector_line(&answer, offset) + &repos)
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

fn run_line(attempt: &RunAttempt, offset: UtcOffset) -> String {
    let status = Status::from_word(attempt.status());
    let conclusion = attempt.conclusion().map(Conclusion::from_word);
    let mut line = format!(
        "{}  {} #{} 試み {}  {}",
        printable(attempt.repo()),
        printable(workflow_name(attempt.workflow())),
        attempt.run_number(),
        attempt.attempt(),
        if attempt.hit_time_limit() {
            "上限で切れた"
        } else {
            run_state(status, conclusion)
        },
    );
    if let Some(start) = instant(attempt.started_at()) {
        // 動いている run は、GitHub から最後に受け取った時刻まで。その後どうなったかは、分かっていない。
        let end = attempt.ended_at().or(Some(attempt.seen_at()));
        let end = end.and_then(instant).unwrap_or(start);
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

fn collector_line(answer: &GetCollectorStateOutput, offset: UtcOffset) -> String {
    let at = |at: Option<&DateTime>| at.and_then(instant).map(|at| clock(at, offset));
    let mut line = match collector::from_word(answer.state()) {
        Some(State::Running) => "収集は動いている".to_owned(),
        Some(State::Waiting) => "収集は待っている".to_owned(),
        Some(State::Stopped) => "収集は止まっている".to_owned(),
        // 新しい server が、知らない状態を言ってきた。
        None => format!("収集の状態: {}", printable(answer.state())),
    };
    if let Some(reason) = answer.reason() {
        let _ = write!(line, "（{}）", why(reason, answer.window_seconds()));
    }
    if let Some(since) = at(answer.since()) {
        let _ = write!(line, "  {since} から");
    }
    if let Some(resumes) = at(answer.resumes_at()) {
        let _ = write!(line, "  {resumes} に続ける");
    }
    if let Some(heartbeat) = at(answer.heartbeat_at()) {
        let _ = write!(line, "  最後に動いたのは {heartbeat}");
    }
    line.push('\n');
    line
}

fn why(reason: &str, window_seconds: Option<i64>) -> String {
    let known = match Reason::from_word(reason) {
        Some(Reason::CallLimit) => {
            return match window_seconds {
                Some(seconds) => format!("{} 分に送る回数を使い切った", seconds / 60),
                None => "送る回数を使い切った".to_owned(),
            };
        }
        Some(Reason::RetryAfter) => "GitHub に、待つように言われた",
        Some(Reason::NearlySpent) => "GitHub の残りの回数が少ない",
        Some(Reason::Refused) => "GitHub に断られた",
        Some(Reason::GithubFailing) => "GitHub に届かない",
        Some(Reason::Unauthorized) => "GitHub の認証が通らない",
        Some(Reason::Signal) => "止められた",
        Some(Reason::HeartbeatLost) => "合図なしに途絶えた",
        None if reason == "never_started" => "まだ 1 度も起きていない",
        None => return printable(reason),
    };
    known.to_owned()
}

fn listing_line(repo: &RepoListing, offset: UtcOffset) -> String {
    let mut line = match repo.listed_at().and_then(instant) {
        Some(at) => format!(
            "{}  一覧は {} の物",
            printable(repo.name()),
            clock(at, offset)
        ),
        None => format!("{}  一覧はまだ取れていない", printable(repo.name())),
    };
    if repo.failures() > 0 {
        let _ = write!(
            line,
            "  続けて {} 回取れなかった: {}",
            repo.failures(),
            printable(repo.error().unwrap_or("-"))
        );
        if let Some(next) = repo.next_at().and_then(instant) {
            let _ = write!(line, "（次は {}）", clock(next, offset));
        }
    }
    line.push('\n');
    line
}

fn instant(at: &DateTime) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(at.as_nanos()).ok()
}
