//! 収集の状態を返す操作。
use actions_stopwatch_core::collector::{Event, State, word};
use actions_stopwatch_sdk::error::{GetCollectorStateError, ListCollectorEventsError};
use actions_stopwatch_sdk::input::{GetCollectorStateInput, ListCollectorEventsInput};
use actions_stopwatch_sdk::model;
use actions_stopwatch_sdk::output::{GetCollectorStateOutput, ListCollectorEventsOutput};
use actions_stopwatch_store::{Listing, Store};
use time::OffsetDateTime;

use crate::datetime;
use crate::errors::Failure;
use crate::runs::{limit, unknown_token};

/// 収集が 1 度も起きていない DB の、止まっている訳。
const NEVER_STARTED: &str = "never_started";

pub async fn get_collector_state(
    store: Store,
    _: GetCollectorStateInput,
) -> Result<GetCollectorStateOutput, GetCollectorStateError> {
    let standing = store
        .collector(OffsetDateTime::now_utc())
        .await
        .map_err(Failure::from)?;
    let repos = store.listings().await.map_err(Failure::from)?;
    let repos = repos.into_iter().map(listing).collect();
    let Some(standing) = standing else {
        return Ok(GetCollectorStateOutput {
            state: word(State::Stopped).to_owned(),
            since: None,
            reason: Some(NEVER_STARTED.to_owned()),
            window_seconds: None,
            resumes_at: None,
            heartbeat_at: None,
            repos,
        });
    };
    let event = shown(&standing.event);
    Ok(GetCollectorStateOutput {
        state: event.state,
        since: event.since,
        reason: event.reason,
        window_seconds: event.window_seconds,
        resumes_at: event.resumes_at,
        heartbeat_at: Some(datetime(standing.heartbeat)),
        repos,
    })
}

pub async fn list_collector_events(
    store: Store,
    input: ListCollectorEventsInput,
) -> Result<ListCollectorEventsOutput, ListCollectorEventsError> {
    let before = input
        .next_token
        .map(|token| token.parse().map_err(|_| unknown_token()))
        .transpose()?;
    let limit = limit(input.max_results);
    let mut found = store
        .collector_events(before, limit + 1)
        .await
        .map_err(Failure::from)?;
    let more = found.len() > limit as usize;
    found.truncate(limit as usize);
    Ok(ListCollectorEventsOutput {
        next_token: found.last().filter(|_| more).map(|e| e.id.to_string()),
        events: found.iter().map(|e| shown(&e.event)).collect(),
    })
}

fn shown(event: &Event) -> model::CollectorEvent {
    model::CollectorEvent {
        state: word(event.state).to_owned(),
        since: Some(datetime(event.at)),
        reason: event.reason.map(|reason| reason.as_str().to_owned()),
        window_seconds: event.window.map(time::Duration::whole_seconds),
        resumes_at: event.resumes_at.map(datetime),
    }
}

fn listing(listing: Listing) -> model::RepoListing {
    model::RepoListing {
        name: listing.repo.to_string(),
        listed_at: listing.listed_at.map(datetime),
        next_at: listing.next_at.map(datetime),
        failures: listing.failures.cast_signed(),
        error: listing.error,
    }
}
