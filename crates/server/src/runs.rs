//! 残した run を返す操作。
use actions_stopwatch_core::timing::{AttemptTiming, Conclusion, Job, Phase, Span, Status};
use actions_stopwatch_sdk::error::{GetRunError, ListRunTimelinesError, ListRunsError};
use actions_stopwatch_sdk::input::{GetRunInput, ListRunTimelinesInput, ListRunsInput};
use actions_stopwatch_sdk::model;
use actions_stopwatch_sdk::output::{GetRunOutput, ListRunTimelinesOutput, ListRunsOutput};
use actions_stopwatch_store::{Kept, Place, Store};
use time::OffsetDateTime;

use crate::datetime;
use crate::errors::Failure;
use crate::repos::named;

const PAGE: u32 = 100;

pub async fn list_runs(
    store: Store,
    input: ListRunsInput,
) -> Result<ListRunsOutput, ListRunsError> {
    let repo = named(&store, input.repo.as_deref()).await?;
    let after = place(input.next_token.as_deref())?;
    let limit = limit(input.max_results);
    let found = store
        .latest(repo.as_ref(), after, limit + 1)
        .await
        .map_err(Failure::from)?;
    let (page, next_token) = cut(found, limit);
    Ok(ListRunsOutput {
        attempts: page.into_iter().map(summary).collect(),
        next_token,
    })
}

pub async fn get_run(store: Store, input: GetRunInput) -> Result<GetRunOutput, GetRunError> {
    let found = store
        .attempts(input.run_id.cast_unsigned())
        .await
        .map_err(Failure::from)?;
    if found.is_empty() {
        return Err(Failure::NotFound(format!("残していない run: {}", input.run_id)).into());
    }
    Ok(GetRunOutput {
        attempts: found.into_iter().map(detail).collect(),
    })
}

pub async fn list_run_timelines(
    store: Store,
    input: ListRunTimelinesInput,
) -> Result<ListRunTimelinesOutput, ListRunTimelinesError> {
    let from = instant("from", input.from)?;
    let to = instant("to", input.to)?;
    if from >= to {
        return Err(Failure::Invalid("to は from より後にする".to_owned()).into());
    }
    let repo = named(&store, input.repo.as_deref()).await?;
    let after = place(input.next_token.as_deref())?;
    let limit = limit(input.max_results);
    let found = store
        .overlapping(from, to, repo.as_ref(), after, limit + 1)
        .await
        .map_err(Failure::from)?;
    let (page, next_token) = cut(found, limit);
    Ok(ListRunTimelinesOutput {
        timelines: page.into_iter().map(timeline).collect(),
        next_token,
    })
}

// ---- ページ ----

pub fn limit(asked: Option<i32>) -> u32 {
    asked.map_or(PAGE, i32::unsigned_abs)
}

/// 1 つ多く引いた並びをページに切り、続きがあれば、その印を作る。
fn cut(mut found: Vec<Kept>, limit: u32) -> (Vec<Kept>, Option<String>) {
    let limit = limit as usize;
    let more = found.len() > limit;
    found.truncate(limit);
    let next = found.last().filter(|_| more).map(|last| {
        let Place {
            started_at,
            run_id,
            number,
        } = last.place();
        format!("{}.{run_id}.{number}", started_at.unix_timestamp())
    });
    (found, next)
}

fn place(token: Option<&str>) -> Result<Option<Place>, Failure> {
    let Some(token) = token else { return Ok(None) };
    let read = || {
        let mut parts = token.split('.');
        let place = Place {
            started_at: OffsetDateTime::from_unix_timestamp(parts.next()?.parse().ok()?).ok()?,
            run_id: parts.next()?.parse().ok()?,
            number: parts.next()?.parse().ok()?,
        };
        parts.next().is_none().then_some(place)
    };
    read().map(Some).ok_or_else(unknown_token)
}

pub fn unknown_token() -> Failure {
    Failure::Invalid("nextToken は、前の答えの物をそのまま渡す".to_owned())
}

// ---- 答えの形 ----

fn instant(name: &str, at: aws_smithy_types::DateTime) -> Result<OffsetDateTime, Failure> {
    OffsetDateTime::from_unix_timestamp_nanos(at.as_nanos())
        .map_err(|_| Failure::Invalid(format!("{name} の時刻が扱える幅の外")))
}

/// 区間の終わりを、時刻で言うか、まだ続いているので言わないかを決める。
#[derive(Clone, Copy)]
struct Clock {
    /// 終わっていない job を、ここまでとして数える。終わっていない試みでは、GitHub から最後に受け取った時刻
    /// （収集が止まっていても、動いていた時間が延び続けないように）。
    until: OffsetDateTime,
    going: bool,
}

impl Clock {
    fn of(kept: &Kept) -> Self {
        Self {
            until: kept.ended_at.unwrap_or(kept.seen_at),
            going: kept.ended_at.is_none(),
        }
    }

    /// 終わった job（か step）の区間なら、時計が GitHub より遅れていても、終わりの時刻で閉じる。
    fn when(self, status: Status) -> Self {
        Self {
            going: self.going && status != Status::Completed,
            ..self
        }
    }

    fn span(self, span: Span) -> model::Span {
        let going = self.going && span.end() >= self.until;
        model::Span {
            start: datetime(span.start()),
            end: (!going).then(|| datetime(span.end())),
        }
    }

    fn spans(self, spans: Vec<Span>) -> Vec<model::Span> {
        spans.into_iter().map(|span| self.span(span)).collect()
    }
}

fn summary(kept: Kept) -> model::RunAttempt {
    let attempt = kept.attempt;
    model::RunAttempt {
        repo: kept.repo.to_string(),
        run_id: attempt.run_id.cast_signed(),
        attempt: attempt.number.cast_signed(),
        run_number: attempt.run_number.cast_signed(),
        workflow: attempt.workflow,
        event: attempt.event,
        branch: attempt.branch,
        commit_title: attempt.commit_title,
        status: attempt.status.as_str().to_owned(),
        conclusion: word(attempt.conclusion),
        url: attempt.url,
        started_at: datetime(attempt.started_at),
        ended_at: kept.ended_at.map(datetime),
        hit_time_limit: kept.hit_time_limit,
        jobs_known: kept.jobs_known,
        seen_at: datetime(kept.seen_at),
    }
}

fn timeline(kept: Kept) -> model::RunTimeline {
    let clock = Clock::of(&kept);
    let timing = AttemptTiming::of(&kept.jobs, clock.until);
    // job がみな終わっていれば、試みの終わりがまだ届いていなくても、続いている区間は無い。
    let clock = if kept.jobs.iter().all(|j| j.status == Status::Completed) {
        clock.when(Status::Completed)
    } else {
        clock
    };
    let attempt = summary(kept);
    model::RunTimeline {
        repo: attempt.repo,
        run_id: attempt.run_id,
        attempt: attempt.attempt,
        run_number: attempt.run_number,
        workflow: attempt.workflow,
        event: attempt.event,
        branch: attempt.branch,
        commit_title: attempt.commit_title,
        status: attempt.status,
        conclusion: attempt.conclusion,
        url: attempt.url,
        started_at: attempt.started_at,
        ended_at: attempt.ended_at,
        hit_time_limit: attempt.hit_time_limit,
        jobs_known: attempt.jobs_known,
        seen_at: attempt.seen_at,
        waiting: clock.spans(timing.waiting),
        running: clock.spans(timing.running),
    }
}

fn detail(kept: Kept) -> model::RunDetail {
    let clock = Clock::of(&kept);
    let jobs = kept.jobs.iter().map(|j| job(j, clock)).collect();
    let timeline = timeline(kept);
    model::RunDetail {
        repo: timeline.repo,
        run_id: timeline.run_id,
        attempt: timeline.attempt,
        run_number: timeline.run_number,
        workflow: timeline.workflow,
        event: timeline.event,
        branch: timeline.branch,
        commit_title: timeline.commit_title,
        status: timeline.status,
        conclusion: timeline.conclusion,
        url: timeline.url,
        started_at: timeline.started_at,
        ended_at: timeline.ended_at,
        hit_time_limit: timeline.hit_time_limit,
        jobs_known: timeline.jobs_known,
        seen_at: timeline.seen_at,
        waiting: timeline.waiting,
        running: timeline.running,
        jobs,
    }
}

fn job(job: &Job, clock: Clock) -> model::Job {
    let clock = clock.when(job.status);
    let timing = job.timing(clock.until);
    let carried_over = timing.phase == Phase::CarriedOver;
    let steps = job
        .steps
        .iter()
        .map(|step| model::Step {
            number: step.number.cast_signed(),
            name: step.name.clone(),
            status: step.status.as_str().to_owned(),
            conclusion: word(step.conclusion),
            // 引き継がれた job の step が動いたのは、前の試み。
            running: job
                .step_running(step, clock.until)
                .filter(|_| !carried_over)
                .map(|span| clock.when(step.status).span(span)),
        })
        .collect();
    model::Job {
        id: job.id.cast_signed(),
        name: job.name.clone(),
        status: job.status.as_str().to_owned(),
        conclusion: word(job.conclusion),
        carried_over,
        runner: job.runner.clone(),
        waiting: timing.waiting.map(|span| clock.span(span)),
        running: timing.running.map(|span| clock.span(span)),
        steps,
    }
}

fn word(conclusion: Option<Conclusion>) -> Option<String> {
    conclusion.map(|c| c.as_str().to_owned())
}
