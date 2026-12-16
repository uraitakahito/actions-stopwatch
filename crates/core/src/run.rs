//! run の試み（流し直すたびに 1 つ増える）。測る単位は run ではなく試み。

use time::OffsetDateTime;

use crate::timing::{Conclusion, Job, Status};

/// run の試み 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    /// GitHub の run の id。流し直しても変わらない。
    pub run_id: u64,
    /// 試みの番号（1 から）。
    pub number: u32,
    /// workflow ごとの run の通し番号（画面の `#376`）。
    pub run_number: u64,
    /// workflow の file（`.github/workflows/ci.yml`）。
    pub workflow: String,
    pub event: String,
    pub branch: Option<String>,
    /// commit の文の 1 行目。
    pub commit_title: Option<String>,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    pub url: String,
    /// この試みの始まり。流し直した試みの時間は、ここから測る。
    pub started_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

impl Attempt {
    /// 試みの終わり。終わっていなければ `None`。
    ///
    /// GitHub は試みの終わりの時刻を返さない。`updated_at` は終わった後にも動くので、最後に終わった job の時刻を使い、
    /// job が無い時だけ `updated_at` を使う。
    pub fn ended_at(&self, jobs: &[Job]) -> Option<OffsetDateTime> {
        if self.status != Status::Completed {
            return None;
        }
        let last = jobs.iter().filter_map(|j| j.completed_at).max();
        Some(last.unwrap_or(self.updated_at).max(self.started_at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn attempt(status: Status) -> Attempt {
        Attempt {
            run_id: 1,
            number: 1,
            run_number: 1,
            workflow: ".github/workflows/ci.yml".into(),
            event: "push".into(),
            branch: None,
            commit_title: None,
            status,
            conclusion: None,
            url: String::new(),
            started_at: datetime!(2026-12-01 00:00 UTC),
            updated_at: datetime!(2026-12-01 05:00 UTC),
        }
    }

    fn job(completed_at: OffsetDateTime) -> Job {
        Job {
            id: 1,
            name: "test".into(),
            attempt: 1,
            status: Status::Completed,
            conclusion: Some(Conclusion::Success),
            created_at: datetime!(2026-12-01 00:00 UTC),
            started_at: Some(datetime!(2026-12-01 00:00 UTC)),
            completed_at: Some(completed_at),
            runner: Some("GitHub Actions 1".into()),
            steps: Vec::new(),
        }
    }

    #[test]
    fn ends_when_its_last_job_ends() {
        let jobs = [
            job(datetime!(2026-12-01 00:07 UTC)),
            job(datetime!(2026-12-01 00:03 UTC)),
        ];
        let done = attempt(Status::Completed);
        assert_eq!(done.ended_at(&jobs), jobs[0].completed_at);
        assert_eq!(done.ended_at(&[]), Some(done.updated_at));
        assert_eq!(attempt(Status::InProgress).ended_at(&jobs), None);
    }
}
