//! GitHub の Actions の API が返す JSON のうち、使う欄だけ。

use std::collections::BTreeMap;

use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{self, Conclusion, Status};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use time::OffsetDateTime;

/// App が入っている所（`GET /app/installations`）。
#[derive(Clone, Debug, Deserialize)]
pub struct Installation {
    pub id: u64,
    /// 入れた account。
    #[serde(default)]
    pub account: Option<Account>,
    /// 入れた所で許された権限（名と、`read` か `write`）。
    #[serde(default)]
    pub permissions: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Account {
    pub login: String,
}

/// 残りの回数（`GET /rate_limit`）。
#[derive(Clone, Debug, Deserialize)]
pub struct RateLimits {
    pub resources: Resources,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Resources {
    pub core: RateLimit,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RateLimit {
    pub limit: u32,
    pub remaining: u32,
    #[serde(with = "time::serde::timestamp")]
    pub reset: OffsetDateTime,
}

/// App を入れた repo の一覧（`GET /installation/repositories`）。
#[derive(Clone, Debug, Deserialize)]
pub struct InstalledRepos {
    /// ページに分ける前の数。
    pub total_count: usize,
    pub repositories: Vec<InstalledRepo>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct InstalledRepo {
    pub full_name: String,
}

/// run の一覧（`GET /repos/{repo}/actions/runs`）。
#[derive(Debug, Deserialize)]
pub struct RunPage {
    pub workflow_runs: Items<Run>,
}

/// 並びの 1 ページ。読めない形の物が混ざっても、ほかの物は読む。
#[derive(Debug)]
pub struct Items<T> {
    pub read: Vec<T>,
    pub unreadable: Vec<Unreadable>,
}

/// 読めない形だった物。
#[derive(Debug)]
pub struct Unreadable {
    pub id: Option<u64>,
    pub error: serde_json::Error,
}

impl<T> Items<T> {
    /// 応答に並んでいた数。終わりのページかは、これで決める。
    pub fn count(&self) -> usize {
        self.read.len() + self.unreadable.len()
    }

    /// 読めた物が 1 つも無ければ、応答の形が変わっているので、誤りにする。
    pub fn some(mut self) -> Result<Self, serde_json::Error> {
        match self.unreadable.pop() {
            Some(last) if self.read.is_empty() => Err(last.error),
            last => {
                self.unreadable.extend(last);
                Ok(self)
            }
        }
    }

    /// 読めない物が 1 つでもあれば、誤りにする。
    pub fn all(mut self) -> Result<Vec<T>, serde_json::Error> {
        match self.unreadable.pop() {
            Some(last) => Err(last.error),
            None => Ok(self.read),
        }
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Items<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut items = Self {
            read: Vec::new(),
            unreadable: Vec::new(),
        };
        for value in Vec::<Value>::deserialize(d)? {
            let id = value.get("id").and_then(Value::as_u64);
            match serde_json::from_value(value) {
                Ok(item) => items.read.push(item),
                Err(error) => items.unreadable.push(Unreadable { id, error }),
            }
        }
        Ok(items)
    }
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
    pub head_commit: Option<Commit>,
    #[serde(deserialize_with = "status")]
    pub status: Status,
    #[serde(default, deserialize_with = "conclusion")]
    pub conclusion: Option<Conclusion>,
    pub html_url: String,
    pub repository: Option<Repository>,
    /// 一覧では run が作られた時刻、`/attempts/{n}` ではその試みが作られた時刻。聞く口で意味が変わる。
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// この試みの始まり。流し直した試みの時間は、ここから測る。
    #[serde(with = "time::serde::rfc3339")]
    pub run_started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// run の在る repo。名が変わっていれば、ここに新しい名が出る。
#[derive(Clone, Debug, Deserialize)]
pub struct Repository {
    pub full_name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Commit {
    pub message: String,
}

/// 試み 1 つの job の一覧（`GET /repos/{repo}/actions/runs/{id}/attempts/{n}/jobs`）。
#[derive(Debug, Deserialize)]
pub struct JobPage {
    /// ページに分ける前の数。
    pub total_count: usize,
    pub jobs: Items<Job>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Job {
    pub id: u64,
    pub run_attempt: u32,
    pub name: String,
    #[serde(deserialize_with = "status")]
    pub status: Status,
    #[serde(default, deserialize_with = "conclusion")]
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
    #[serde(deserialize_with = "status")]
    pub status: Status,
    #[serde(default, deserialize_with = "conclusion")]
    pub conclusion: Option<Conclusion>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub started_at: Option<OffsetDateTime>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub completed_at: Option<OffsetDateTime>,
}

fn status<'de, D: Deserializer<'de>>(d: D) -> Result<Status, D::Error> {
    Ok(Status::from_word(&String::deserialize(d)?))
}

fn conclusion<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Conclusion>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.map(|word| Conclusion::from_word(&word)))
}

impl From<Run> for Attempt {
    fn from(run: Run) -> Self {
        Self {
            run_id: run.id,
            number: run.run_attempt,
            run_number: run.run_number,
            workflow: run.path,
            event: run.event,
            branch: run.head_branch,
            commit_title: run
                .head_commit
                .and_then(|c| c.message.lines().next().map(str::to_owned)),
            status: run.status,
            conclusion: run.conclusion,
            url: run.html_url,
            started_at: run.run_started_at,
            updated_at: run.updated_at,
        }
    }
}

impl From<Job> for timing::Job {
    fn from(job: Job) -> Self {
        Self {
            id: job.id,
            name: job.name,
            attempt: job.run_attempt,
            status: job.status,
            conclusion: job.conclusion,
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
            status: step.status,
            conclusion: step.conclusion,
            started_at: step.started_at,
            completed_at: step.completed_at,
        }
    }
}

/// job に付いた注記。
#[derive(Clone, Debug, Deserialize)]
pub struct Annotation {
    pub message: Option<String>,
}
