//! 実際にあった流し直しの応答（fixtures/）を、待ちと実行に分けて確かめる。

use actions_stopwatch_core::timing::{self, AttemptTiming, Phase, total};
use actions_stopwatch_github::api::{Job, JobPage, Run};
use serde::Deserialize;
use time::OffsetDateTime;
use time::macros::datetime;

/// 記録はみな終わった run なので、今の時刻は答えに効かない。
const NOW: OffsetDateTime = datetime!(2026-12-17 00:00 UTC);

#[derive(Deserialize)]
struct Recorded {
    run: Run,
    jobs: JobPage,
}

impl Recorded {
    fn parse(json: &str) -> (Run, Vec<timing::Job>) {
        let Recorded { run, jobs } = serde_json::from_str(json).unwrap();
        assert_eq!(jobs.total_count, jobs.jobs.read.len());
        (run, jobs.jobs.read.into_iter().map(Job::into).collect())
    }
}

/// 数える job だけを、（名, 段階, 待ちの秒, 実行の秒）で、名の順に。
fn counted(jobs: &[timing::Job]) -> Vec<(&str, Phase, i64, i64)> {
    let mut rows: Vec<_> = jobs
        .iter()
        .map(|j| (j, j.timing(NOW)))
        .filter(|(_, t)| t.waiting.is_some() || t.running.is_some())
        .map(|(j, t)| {
            let seconds = |s: Option<timing::Span>| s.map_or(0, |s| s.duration().whole_seconds());
            (
                j.name.as_str(),
                t.phase,
                seconds(t.waiting),
                seconds(t.running),
            )
        })
        .collect();
    rows.sort_by_key(|r| r.0);
    rows
}

fn totals(jobs: &[timing::Job]) -> (i64, i64) {
    let t = AttemptTiming::of(jobs, NOW);
    (
        total(&t.waiting).whole_seconds(),
        total(&t.running).whole_seconds(),
    )
}

#[test]
fn runner_that_never_came_counts_as_waiting() {
    let (run, jobs) = Recorded::parse(include_str!("fixtures/runner-lost-attempt-1.json"));
    assert_eq!(run.run_attempt, 1);
    assert_eq!(
        counted(&jobs),
        [
            ("advisories", Phase::Finished, 1, 54),
            ("cli", Phase::NeverStarted, 900, 0),
            ("image", Phase::Finished, 5, 207),
            ("model", Phase::Finished, 2, 54),
            ("test", Phase::Finished, 2, 127),
        ]
    );
    assert_eq!(totals(&jobs), (900, 211));
}

#[test]
fn rerun_counts_only_the_job_that_ran_again() {
    let (run, jobs) = Recorded::parse(include_str!("fixtures/runner-lost-attempt-2.json"));
    assert_eq!(run.run_attempt, 2);
    // 流し直した試みの始まりは、run が作られた時刻ではない。
    assert_eq!(run.run_started_at, datetime!(2026-12-10 18:39:32 UTC));
    assert_eq!(counted(&jobs), [("cli", Phase::NeverStarted, 900, 0)]);
    assert_eq!(totals(&jobs), (900, 0));

    let (_, jobs) = Recorded::parse(include_str!("fixtures/runner-lost-attempt-3.json"));
    assert_eq!(counted(&jobs), [("cli", Phase::Finished, 304, 106)]);
    assert_eq!(totals(&jobs), (304, 106));
}

#[test]
fn rerun_of_a_failed_job_leaves_the_others_out() {
    let (_, jobs) = Recorded::parse(include_str!("fixtures/rerun-failed-attempt-1.json"));
    assert_eq!(counted(&jobs).len(), 6);
    assert_eq!(totals(&jobs), (4, 344));
    for json in [
        include_str!("fixtures/rerun-failed-attempt-2.json"),
        include_str!("fixtures/rerun-failed-attempt-3.json"),
    ] {
        let (_, jobs) = Recorded::parse(json);
        let names: Vec<_> = counted(&jobs).iter().map(|r| r.0).collect();
        assert_eq!(names, ["web"]);
    }
}

#[test]
fn jobs_skipped_after_a_lost_runner_are_not_counted() {
    for json in [
        include_str!("fixtures/needs-skipped-attempt-1.json"),
        include_str!("fixtures/needs-skipped-attempt-2.json"),
    ] {
        let (_, jobs) = Recorded::parse(json);
        for name in ["push", "docs"] {
            let job = jobs.iter().find(|j| j.name == name).unwrap();
            assert_eq!(job.phase(), Phase::Skipped);
        }
        let lost = jobs.iter().find(|j| j.name == "check-cli").unwrap();
        assert_eq!(lost.phase(), Phase::NeverStarted);
    }
}

#[test]
fn unknown_status_does_not_stop_reading() {
    let json = include_str!("fixtures/rerun-failed-attempt-1.json")
        .replace("\"completed\"", "\"something_new\"")
        .replace("\"failure\"", "\"something_new\"");
    let (_, jobs) = Recorded::parse(&json);
    assert!(jobs.iter().all(|j| j.phase() == Phase::Held));
}
