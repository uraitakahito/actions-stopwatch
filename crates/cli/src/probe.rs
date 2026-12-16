//! `probe` — 直近の run を GitHub に聞き、待ちと実行に分けた表にする。

use std::fmt::Write;

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{AttemptTiming, Conclusion, Job, Phase, Span, Status, total};
use actions_stopwatch_github::client::{Client, Error};
use actions_stopwatch_store::{self as store, Store};
use time::macros::format_description;
use time::{Duration, OffsetDateTime, UtcOffset};

/// 測った試み 1 つと、その job。
pub type Measured = (Attempt, Vec<Job>);

/// 途中で止まった訳。
pub enum Stopped {
    GitHub(Error),
    Db(store::Error),
}

/// 直近の run を `limit` 本。流し直した run は、前の試みもみな聞く。
///
/// 試みを 1 つ聞くたびに `measured` に足し、`store` があればそこにも残す。途中で止まっても、聞けた分は残る。
pub async fn measure(
    client: &mut Client,
    repo: &RepoName,
    limit: u8,
    store: Option<&Store>,
    measured: &mut Vec<Measured>,
) -> Result<(), Stopped> {
    let latest = client.recent_runs(repo, limit).await;
    for mut run in latest.map_err(Stopped::GitHub)? {
        loop {
            let (id, number) = (run.id, run.run_attempt);
            let jobs = client.jobs(repo, id, number).await;
            let jobs = jobs.map_err(Stopped::GitHub)?.into_iter().map(Into::into);
            let (attempt, jobs): Measured = (run.into(), jobs.collect());
            let seen = OffsetDateTime::now_utc();
            let saved = match store {
                Some(store) => store.save(repo, &attempt, &jobs, seen).await,
                None => Ok(()),
            };
            measured.push((attempt, jobs));
            saved.map_err(Stopped::Db)?;
            if number <= 1 {
                break;
            }
            let earlier = client.run_attempt(repo, id, number - 1).await;
            run = earlier.map_err(Stopped::GitHub)?;
        }
    }
    Ok(())
}

pub fn render(
    attempts: &[Measured],
    with_steps: bool,
    now: OffsetDateTime,
    offset: UtcOffset,
) -> String {
    if attempts.is_empty() {
        return "run が無い\n".to_owned();
    }
    let mut out = String::new();
    for attempt in attempts {
        render_attempt(&mut out, attempt, with_steps, now, offset);
    }
    out
}

fn render_attempt(
    out: &mut String,
    (attempt, jobs): &Measured,
    with_steps: bool,
    now: OffsetDateTime,
    offset: UtcOffset,
) {
    let sum = AttemptTiming::of(jobs, now);
    // String への write! は落ちない。
    let _ = writeln!(
        out,
        "{workflow} #{number} 試み {attempt}  {state}  {start} から  待ち {waiting}  実行 {running}  （{event}・{branch}）",
        number = attempt.run_number,
        attempt = attempt.number,
        state = run_state(attempt.status, attempt.conclusion),
        start = clock(attempt.started_at, offset),
        waiting = minutes(total(&sum.waiting)),
        running = minutes(total(&sum.running)),
        workflow = printable(workflow_name(&attempt.workflow)),
        event = printable(&attempt.event),
        branch = printable(attempt.branch.as_deref().unwrap_or("-")),
    );
    for job in jobs {
        let t = job.timing(now);
        let _ = writeln!(
            out,
            "  待ち {}  実行 {}  {}{}",
            column(t.waiting),
            column(t.running),
            printable(&job.name),
            note(t.phase),
        );
        if with_steps && t.running.is_some() {
            for step in &job.steps {
                let _ = writeln!(
                    out,
                    "                    {}  {}",
                    column(job.step_running(step, now)),
                    printable(&step.name)
                );
            }
        }
    }
    let _ = writeln!(out, "  {}/attempts/{}\n", attempt.url, attempt.number);
}

/// `.github/workflows/ci.yml` の `ci.yml`。
pub fn workflow_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn run_state(status: Status, conclusion: Option<Conclusion>) -> &'static str {
    match (status, conclusion) {
        (Status::Queued, _) => "待っている",
        (Status::InProgress, _) => "動いている",
        (Status::Completed, Some(Conclusion::Success)) => "通った",
        (Status::Completed, Some(Conclusion::Cancelled)) => "取り消し",
        (Status::Completed, Some(Conclusion::Skipped)) => "飛ばした",
        (Status::Completed, Some(Conclusion::Failure | Conclusion::TimedOut)) => "落ちた",
        (Status::Completed, _) => "終わった",
        _ => "止まっている",
    }
}

fn note(phase: Phase) -> &'static str {
    match phase {
        Phase::Finished => "",
        Phase::Running => "（動いている）",
        Phase::WaitingForRunner => "（runner を待っている）",
        Phase::NeverStarted => "（runner が付かずに取り消し）",
        Phase::CarriedOver => "（前の試みの物）",
        Phase::Skipped => "（飛ばした）",
        Phase::Held => "（runner の前で止まっている）",
    }
}

fn column(span: Option<Span>) -> String {
    let text = span.map_or_else(|| "-".to_owned(), |s| minutes(s.duration()));
    format!("{text:>7}")
}

/// GitHub から来た名を端末に出す前に、制御の字を別の字にする（どの公開の repo も測れるので、名に何が入っているか分からない）。
pub fn printable(text: &str) -> String {
    text.replace(char::is_control, "\u{fffd}")
}

/// `分:秒`。1 時間を越えても分のまま（`75:03`）。
pub fn minutes(d: Duration) -> String {
    let seconds = d.whole_seconds();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn clock(at: OffsetDateTime, offset: UtcOffset) -> String {
    at.to_offset(offset)
        .format(format_description!(
            "[month]-[day] [hour]:[minute]:[second]"
        ))
        .unwrap_or_else(|_| at.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use actions_stopwatch_github::api::{JobPage, Run};
    use serde::Deserialize;
    use time::macros::{datetime, offset};

    #[derive(Deserialize)]
    struct Recorded {
        run: Run,
        jobs: JobPage,
    }

    #[test]
    fn names_cannot_move_the_cursor() {
        assert_eq!(printable("test (日本)"), "test (日本)");
        assert_eq!(printable("a\u{1b}[2Jb\n"), "a\u{fffd}[2Jb\u{fffd}");
    }

    #[test]
    fn shows_waiting_and_running_of_a_rerun() {
        let Recorded { run, jobs } = serde_json::from_str(include_str!(
            "../../github/tests/fixtures/runner-lost-attempt-3.json"
        ))
        .unwrap();
        let attempt = (
            run.into(),
            jobs.jobs.read.into_iter().map(Into::into).collect(),
        );
        let out = render(
            &[attempt],
            false,
            datetime!(2026-12-17 00:00 UTC),
            offset!(+9),
        );
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines[0].contains("試み 3  通った  12-11 03:55:13 から  待ち 5:04  実行 1:46"),
            "{out}"
        );
        assert_eq!(lines[1], "  待ち    5:04  実行    1:46  cli");
        assert_eq!(
            lines[2],
            "  待ち       -  実行       -  model（前の試みの物）"
        );
    }
}
