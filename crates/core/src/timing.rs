//! job の時刻を、runner を待った時間と動いていた時間に分ける。
//!
//! GitHub の API が返す時刻の意味（実物の応答で見た）:
//!
//! - `created_at` は job が runner を待ち始めた時刻。`needs` で前の job を待つ job は、**前の job が終わった時**に作られるので、
//!   前の job を待った時間は入らない。
//! - `started_at` は runner の上で動き始めた時刻。**動いていない job にも、作られた時刻が入っている**ので、
//!   動いたかどうかは時刻ではなく状態（[`Job::phase`]）で見る。
//! - 落ちた job だけを流し直すと、通っていた job が新しい試みに引き継がれて並ぶ。引き継がれた job は、
//!   `created_at` が新しく、`started_at` と `completed_at` は前の試みのまま。
//! - 動いている途中で job が取り消されると、その時の step は `in_progress`・終わりの時刻なしのまま残る。

use time::{Duration, OffsetDateTime};

/// 時刻の区間。終わりが始まりより前になることは無い（作る時に始まりへ寄せる）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    start: OffsetDateTime,
    end: OffsetDateTime,
}

impl Span {
    /// GitHub の時刻は秒までで、終わりが始まりの 1 秒前に書かれることがある。その時は長さ 0 にする。
    pub fn new(start: OffsetDateTime, end: OffsetDateTime) -> Self {
        Self {
            start,
            end: end.max(start),
        }
    }

    pub fn start(&self) -> OffsetDateTime {
        self.start
    }

    pub fn end(&self) -> OffsetDateTime {
        self.end
    }

    pub fn duration(&self) -> Duration {
        self.end - self.start
    }
}

/// run・job・step の状態（GitHub の `status`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// runner を待っている。
    Queued,
    InProgress,
    Completed,
    /// 承認待ち（環境の保護）。
    Waiting,
    /// `concurrency` の順番待ち。
    Pending,
    Requested,
    /// GitHub が後から足した状態。
    Unknown,
}

impl Status {
    const ALL: [Self; 7] = [
        Self::Queued,
        Self::InProgress,
        Self::Completed,
        Self::Waiting,
        Self::Pending,
        Self::Requested,
        Self::Unknown,
    ];

    /// GitHub の語。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Waiting => "waiting",
            Self::Pending => "pending",
            Self::Requested => "requested",
            Self::Unknown => "unknown",
        }
    }

    /// GitHub の語から。知らない語は [`Status::Unknown`] にして、読むのを止めない。
    pub fn from_word(word: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.as_str() == word)
            .unwrap_or(Self::Unknown)
    }
}

/// 終わり方（GitHub の `conclusion`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// GitHub が後から足した終わり方。
    Unknown,
}

impl Conclusion {
    const ALL: [Self; 10] = [
        Self::Success,
        Self::Failure,
        Self::Cancelled,
        Self::Skipped,
        Self::TimedOut,
        Self::ActionRequired,
        Self::Neutral,
        Self::Stale,
        Self::StartupFailure,
        Self::Unknown,
    ];

    /// GitHub の語。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
            Self::TimedOut => "timed_out",
            Self::ActionRequired => "action_required",
            Self::Neutral => "neutral",
            Self::Stale => "stale",
            Self::StartupFailure => "startup_failure",
            Self::Unknown => "unknown",
        }
    }

    /// GitHub の語から。知らない語は [`Conclusion::Unknown`]。
    pub fn from_word(word: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|c| c.as_str() == word)
            .unwrap_or(Self::Unknown)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub name: String,
    /// この job を返した試みの番号（1 から）。
    pub attempt: u32,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    pub created_at: OffsetDateTime,
    pub started_at: Option<OffsetDateTime>,
    pub completed_at: Option<OffsetDateTime>,
    /// 付いた runner の名。付かなかった job では `None`。
    pub runner: Option<String>,
    /// 数か月前の run では、動いた job でも空のことがある。
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub number: u32,
    pub name: String,
    pub status: Status,
    pub conclusion: Option<Conclusion>,
    pub started_at: Option<OffsetDateTime>,
    pub completed_at: Option<OffsetDateTime>,
}

impl Step {
    /// 動いていた区間。終わっていない step は `until` まで。始まっていない step と飛ばした step は `None`。
    fn running(&self, until: OffsetDateTime) -> Option<Span> {
        if self.conclusion == Some(Conclusion::Skipped) {
            return None;
        }
        match self.status {
            Status::Completed => Some(Span::new(self.started_at?, self.completed_at?)),
            Status::InProgress => Some(Span::new(self.started_at?, until)),
            _ => None,
        }
    }
}

/// job が今どこに居るか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// 前の試みから引き継がれた。この試みでは動いていないので数えない。
    CarriedOver,
    /// `if` や、前の job の落ちで飛ばされた。数えない。
    Skipped,
    /// runner より前で止まっている（承認待ち・`concurrency` の順番待ちなど）か、止まったまま終わったか、知らない状態。
    /// runner を待っているのではないので数えない。
    Held,
    /// runner を待っている。
    WaitingForRunner,
    Running,
    /// runner が付かないまま取り消された。作られてから終わるまでが、みな runner 待ち。
    NeverStarted,
    Finished,
}

/// job 1 つの、待ちと実行の区間。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobTiming {
    pub phase: Phase,
    /// runner を待った区間。
    pub waiting: Option<Span>,
    /// 動いていた区間。
    pub running: Option<Span>,
}

impl Job {
    pub fn phase(&self) -> Phase {
        if self.conclusion == Some(Conclusion::Skipped) {
            return Phase::Skipped;
        }
        if self.is_carried_over() {
            return Phase::CarriedOver;
        }
        match self.status {
            Status::Queued => Phase::WaitingForRunner,
            Status::InProgress => Phase::Running,
            Status::Completed
                if self.conclusion == Some(Conclusion::Cancelled) && self.runner.is_none() =>
            {
                Phase::NeverStarted
            }
            // 承認を断られた job など。動いていないので、実行に数えない。
            Status::Completed if self.runner.is_none() => Phase::Held,
            Status::Completed => Phase::Finished,
            Status::Waiting | Status::Pending | Status::Requested | Status::Unknown => Phase::Held,
        }
    }

    /// 前の試みから引き継がれた job は、この試みで作られた時には、もう終わっている。初めの試みには引き継ぐ元が無い。
    ///
    /// 始まりで見分けないのは、動いた job の始まりが、作られた時刻の 1 秒前に書かれることがあるため。
    pub fn is_carried_over(&self) -> bool {
        self.attempt > 1
            && self.status == Status::Completed
            && self.completed_at.is_some_and(|c| c <= self.created_at)
    }

    /// この job の step が動いていた区間。job が終わっていれば、終わりの時刻の無い step も job の終わりで閉じる。
    pub fn step_running(&self, step: &Step, now: OffsetDateTime) -> Option<Span> {
        step.running(self.completed_at.unwrap_or(now))
    }

    /// 待ちと実行に分ける。終わっていない job は `now` まで。
    pub fn timing(&self, now: OffsetDateTime) -> JobTiming {
        let phase = self.phase();
        let started = self.started_at.unwrap_or(self.created_at);
        let completed = self.completed_at.unwrap_or(now);
        let (waiting, running) = match phase {
            Phase::CarriedOver | Phase::Skipped | Phase::Held => (None, None),
            Phase::WaitingForRunner => (Some(Span::new(self.created_at, now)), None),
            Phase::NeverStarted => (Some(Span::new(self.created_at, completed)), None),
            Phase::Running => (
                Some(Span::new(self.created_at, started)),
                Some(Span::new(started, now)),
            ),
            Phase::Finished => (
                Some(Span::new(self.created_at, started)),
                Some(Span::new(started, completed)),
            ),
        };
        JobTiming {
            phase,
            waiting,
            running,
        }
    }
}

/// 試み 1 つの、待ちと実行の区間。並んで動いた job の重なりは 1 つにまとめてある（始まりの順）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttemptTiming {
    pub waiting: Vec<Span>,
    pub running: Vec<Span>,
}

impl AttemptTiming {
    pub fn of(jobs: &[Job], now: OffsetDateTime) -> Self {
        let timings: Vec<JobTiming> = jobs.iter().map(|j| j.timing(now)).collect();
        Self {
            waiting: merge(timings.iter().filter_map(|t| t.waiting)),
            running: merge(timings.iter().filter_map(|t| t.running)),
        }
    }
}

/// 重なる区間と、すき間なく続く区間を 1 つにまとめる。長さ 0 の区間は落とす。
pub fn merge(spans: impl IntoIterator<Item = Span>) -> Vec<Span> {
    let mut spans: Vec<Span> = spans
        .into_iter()
        .filter(|s| s.duration().is_positive())
        .collect();
    spans.sort_by_key(|s| s.start);
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
            _ => merged.push(span),
        }
    }
    merged
}

/// 区間の長さの合計。重なりは 2 度数えるので、[`merge`] した物を渡す。
pub fn total(spans: &[Span]) -> Duration {
    spans.iter().map(Span::duration).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const T0: OffsetDateTime = datetime!(2026-12-01 00:00 UTC);

    fn at(seconds: i64) -> OffsetDateTime {
        T0 + Duration::seconds(seconds)
    }

    fn span(start: i64, end: i64) -> Span {
        Span::new(at(start), at(end))
    }

    fn job(status: Status, conclusion: Option<Conclusion>) -> Job {
        Job {
            id: 1,
            name: "test".into(),
            attempt: 1,
            status,
            conclusion,
            created_at: at(0),
            started_at: Some(at(10)),
            completed_at: None,
            runner: Some("GitHub Actions 1".into()),
            steps: vec![step()],
        }
    }

    fn step() -> Step {
        Step {
            number: 1,
            name: "Set up job".into(),
            status: Status::Completed,
            conclusion: Some(Conclusion::Success),
            started_at: Some(at(10)),
            completed_at: Some(at(12)),
        }
    }

    #[test]
    fn finished_job_waits_until_it_starts() {
        let mut j = job(Status::Completed, Some(Conclusion::Failure));
        j.completed_at = Some(at(70));
        let t = j.timing(at(1000));
        assert_eq!(t.phase, Phase::Finished);
        assert_eq!(t.waiting, Some(span(0, 10)));
        assert_eq!(t.running, Some(span(10, 70)));
    }

    #[test]
    fn unfinished_jobs_are_measured_until_now() {
        let mut queued = job(Status::Queued, None);
        // 待っている job の started_at には、作られた時刻が入っている。
        queued.started_at = Some(at(0));
        queued.runner = None;
        queued.steps.clear();
        let t = queued.timing(at(300));
        assert_eq!(t.phase, Phase::WaitingForRunner);
        assert_eq!((t.waiting, t.running), (Some(span(0, 300)), None));

        let t = job(Status::InProgress, None).timing(at(300));
        assert_eq!(t.phase, Phase::Running);
        assert_eq!(t.waiting, Some(span(0, 10)));
        assert_eq!(t.running, Some(span(10, 300)));
    }

    #[test]
    fn job_cancelled_without_a_runner_is_all_waiting() {
        let mut j = job(Status::Completed, Some(Conclusion::Cancelled));
        j.started_at = Some(at(0));
        j.completed_at = Some(at(900));
        j.runner = None;
        j.steps.clear();
        let t = j.timing(at(1000));
        assert_eq!(t.phase, Phase::NeverStarted);
        assert_eq!((t.waiting, t.running), (Some(span(0, 900)), None));
    }

    #[test]
    fn job_cancelled_while_running_is_split_like_any_other() {
        let mut j = job(Status::Completed, Some(Conclusion::Cancelled));
        j.completed_at = Some(at(60));
        // 取り消しの時に動いていた step は、終わらないまま残る。
        j.steps.push(Step {
            status: Status::InProgress,
            conclusion: None,
            started_at: Some(at(12)),
            completed_at: None,
            ..step()
        });
        for now in [at(1000), at(100_000)] {
            let t = j.timing(now);
            assert_eq!(t.phase, Phase::Finished);
            assert_eq!(t.running, Some(span(10, 60)));
            assert_eq!(j.step_running(&j.steps[1], now), Some(span(12, 60)));
        }
    }

    #[test]
    fn job_that_ended_without_a_runner_did_not_run() {
        let mut j = job(Status::Completed, Some(Conclusion::Failure));
        j.completed_at = Some(at(900));
        j.runner = None;
        j.steps.clear();
        let t = j.timing(at(1000));
        assert_eq!(t.phase, Phase::Held);
        assert_eq!((t.waiting, t.running), (None, None));
    }

    #[test]
    fn job_whose_steps_are_missing_still_ran() {
        for conclusion in [Conclusion::Success, Conclusion::Cancelled] {
            let mut j = job(Status::Completed, Some(conclusion));
            j.completed_at = Some(at(70));
            j.steps.clear();
            let t = j.timing(at(1000));
            assert_eq!(t.phase, Phase::Finished);
            assert_eq!(t.waiting, Some(span(0, 10)));
            assert_eq!(t.running, Some(span(10, 70)));
        }
    }

    #[test]
    fn rerun_job_that_started_a_second_early_is_not_carried_over() {
        let mut j = job(Status::Completed, Some(Conclusion::Success));
        j.attempt = 2;
        j.started_at = Some(at(-1));
        j.completed_at = Some(at(60));
        assert_eq!(j.timing(at(1000)).running, Some(span(-1, 60)));
    }

    #[test]
    fn carried_over_job_is_not_counted() {
        let mut j = job(Status::Completed, Some(Conclusion::Success));
        j.attempt = 2;
        j.created_at = at(500);
        j.completed_at = Some(at(70));
        let t = j.timing(at(1000));
        assert_eq!(t.phase, Phase::CarriedOver);
        assert_eq!((t.waiting, t.running), (None, None));
    }

    #[test]
    fn first_attempt_never_carries_over() {
        let mut j = job(Status::Completed, Some(Conclusion::Success));
        j.started_at = Some(at(-1));
        j.completed_at = Some(at(60));
        let t = j.timing(at(1000));
        assert_eq!(t.phase, Phase::Finished);
        assert_eq!(t.waiting.unwrap().duration(), Duration::ZERO);
    }

    #[test]
    fn skipped_and_held_jobs_are_not_counted() {
        for j in [
            job(Status::Completed, Some(Conclusion::Skipped)),
            job(Status::Waiting, None),
            job(Status::Pending, None),
            job(Status::Unknown, None),
        ] {
            let t = j.timing(at(1000));
            assert_eq!((t.waiting, t.running), (None, None));
        }
    }

    #[test]
    fn attempt_merges_jobs_that_ran_side_by_side() {
        let finished = |created, started, completed| Job {
            created_at: at(created),
            started_at: Some(at(started)),
            completed_at: Some(at(completed)),
            ..job(Status::Completed, Some(Conclusion::Success))
        };
        let t = AttemptTiming::of(
            &[
                finished(0, 5, 100),
                finished(0, 20, 60),
                // 前の job の後に作られた job（needs）
                finished(100, 130, 160),
            ],
            at(1000),
        );
        assert_eq!(t.waiting, [span(0, 20), span(100, 130)]);
        assert_eq!(t.running, [span(5, 100), span(130, 160)]);
        assert_eq!(total(&t.running), Duration::seconds(125));
    }

    #[test]
    fn merge_joins_touching_spans_and_drops_empty_ones() {
        assert_eq!(
            merge([span(30, 40), span(0, 10), span(10, 20), span(25, 25)]),
            [span(0, 20), span(30, 40)]
        );
    }

    #[test]
    fn step_duration() {
        let mut s = step();
        assert_eq!(s.running(at(100)), Some(span(10, 12)));
        s.status = Status::InProgress;
        s.conclusion = None;
        s.completed_at = None;
        assert_eq!(s.running(at(100)), Some(span(10, 100)));
        s.status = Status::Completed;
        s.conclusion = Some(Conclusion::Skipped);
        assert_eq!(s.running(at(100)), None);
    }

    #[test]
    fn github_words_come_back_the_same() {
        for s in Status::ALL {
            assert_eq!(Status::from_word(s.as_str()), s);
        }
        for c in Conclusion::ALL {
            assert_eq!(Conclusion::from_word(c.as_str()), c);
        }
        assert_eq!(Status::from_word("something_new"), Status::Unknown);
        assert_eq!(Conclusion::from_word("something_new"), Conclusion::Unknown);
    }
}
