//! GitHub の Actions の API が返す JSON のうち、使う欄だけ。

use actions_stopwatch_core::timing;
use serde::Deserialize;
use time::OffsetDateTime;

/// run の一覧（`GET /repos/{repo}/actions/runs`）。
#[derive(Clone, Debug, Deserialize)]
pub struct RunPage {
    pub workflow_runs: Vec<Run>,
}

/// run の試み 1 つ。一覧に並ぶのは、run ごとにいちばん新しい試みだけ。
#[derive(Clone, Debug, Deserialize)]
pub struct Run {
    pub id: u64,
    /// workflow の file（`.github/workflows/ci.yml`）。
    pub path: String,
    pub run_number: u64,
    /// 試みの番号（1 から）。流し直すたびに増える。
    pub run_attempt: u32,
    pub event: String,
    pub head_branch: Option<String>,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    pub html_url: String,
    /// 一覧では run が作られた時刻、`/attempts/{n}` ではその試みが作られた時刻。聞く口で意味が変わる。
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// この試みの始まり。流し直した試みの時間は、ここから測る。
    #[serde(with = "time::serde::rfc3339")]
    pub run_started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// 試み 1 つの job の一覧（`GET /repos/{repo}/actions/runs/{id}/attempts/{n}/jobs`）。
#[derive(Clone, Debug, Deserialize)]
pub struct JobPage {
    /// ページに分ける前の数。
    pub total_count: usize,
    pub jobs: Vec<Job>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Job {
    pub id: u64,
    pub run_attempt: u32,
    pub name: String,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub started_at: Option<OffsetDateTime>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub completed_at: Option<OffsetDateTime>,
    /// runner が付かなかった job では、`null` か空の字。
    pub runner_name: Option<String>,
    #[serde(default)]
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Step {
    pub number: u32,
    pub name: String,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub started_at: Option<OffsetDateTime>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub completed_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    InProgress,
    Completed,
    /// 承認待ち（環境の保護）。
    Waiting,
    /// `concurrency` の順番待ち。
    Pending,
    Requested,
    /// GitHub が後から足した状態。読めないことで収集を止めない。
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
    ActionRequired,
    Neutral,
    Stale,
    StartupFailure,
    #[serde(other)]
    Unknown,
}

impl From<Status> for timing::Status {
    fn from(status: Status) -> Self {
        match status {
            Status::Queued => Self::Queued,
            Status::InProgress => Self::InProgress,
            Status::Completed => Self::Completed,
            Status::Waiting | Status::Pending | Status::Requested | Status::Unknown => Self::Held,
        }
    }
}

impl From<Conclusion> for timing::Conclusion {
    fn from(conclusion: Conclusion) -> Self {
        match conclusion {
            Conclusion::Success => Self::Success,
            Conclusion::Failure => Self::Failure,
            Conclusion::Cancelled => Self::Cancelled,
            Conclusion::Skipped => Self::Skipped,
            _ => Self::Other,
        }
    }
}

impl From<Job> for timing::Job {
    fn from(job: Job) -> Self {
        Self {
            name: job.name,
            attempt: job.run_attempt,
            status: job.status.into(),
            conclusion: job.conclusion.map(Into::into),
            created_at: job.created_at,
            started_at: job.started_at,
            completed_at: job.completed_at,
            runner: job.runner_name.filter(|name| !name.is_empty()),
            steps: job.steps.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<Step> for timing::Step {
    fn from(step: Step) -> Self {
        Self {
            number: step.number,
            name: step.name,
            status: step.status.into(),
            conclusion: step.conclusion.map(Into::into),
            started_at: step.started_at,
            completed_at: step.completed_at,
        }
    }
}
