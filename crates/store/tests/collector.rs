//! 収集の状態が、変わった所だけ残るか。
use actions_stopwatch_core::collector::{Event, Pause, Reason, State};
use actions_stopwatch_store::Store;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const NOW: OffsetDateTime = datetime!(2026-12-01 12:00 UTC);
const MINUTE: Duration = Duration::MINUTE;

/// 残っている物を、古い順に。時刻は `NOW` からの長さ。
async fn events(store: &Store) -> Vec<(Duration, State, Option<Reason>)> {
    let events = store.collector_events(None, 100).await.unwrap();
    let mut events: Vec<_> = events
        .into_iter()
        .map(|e| (e.event.at - NOW, e.event.state, e.event.reason))
        .collect();
    events.reverse();
    events
}

fn pause(until: OffsetDateTime, reason: Reason) -> Pause {
    Pause {
        until,
        reason,
        window: None,
    }
}

#[tokio::test]
async fn keeps_only_the_changes_of_state() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    assert_eq!(store.collector(NOW).await.unwrap(), None);
    // 起きる前に届いた合図では、何も残さない。
    store.collector_signalled(NOW).await.unwrap();
    assert!(events(&store).await.is_empty());

    store.collector_started(NOW).await.unwrap();
    store.collector_beat(NOW + MINUTE).await.unwrap();
    store.collector_resumed(NOW + MINUTE).await.unwrap();
    let held = [
        (2, Reason::GithubFailing, 3),
        (3, Reason::GithubFailing, 5),
        (5, Reason::RetryAfter, 6),
    ];
    for (at, reason, until) in held {
        let pause = pause(NOW + until * MINUTE, reason);
        store
            .collector_held(pause, NOW + at * MINUTE)
            .await
            .unwrap();
        store.collector_beat(NOW + at * MINUTE).await.unwrap();
    }
    store.collector_resumed(NOW + 6 * MINUTE).await.unwrap();
    store.collector_signalled(NOW + 7 * MINUTE).await.unwrap();
    let expected = [
        (Duration::ZERO, State::Running, None),
        (2 * MINUTE, State::Waiting, Some(Reason::GithubFailing)),
        (5 * MINUTE, State::Waiting, Some(Reason::RetryAfter)),
        (6 * MINUTE, State::Running, None),
        (7 * MINUTE, State::Stopped, Some(Reason::Signal)),
    ];
    assert_eq!(events(&store).await, expected);

    // 同じ訳で延びた待ちは、また送れる時刻だけが替わる。
    let newest = store.collector_events(None, 2).await.unwrap();
    let rest = store.collector_events(Some(newest[1].id), 2).await.unwrap();
    assert_eq!(rest[1].event.resumes_at, Some(NOW + 5 * MINUTE));
}

#[tokio::test]
async fn a_collector_that_vanished_is_stopped_from_its_last_beat() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    store.collector_started(NOW).await.unwrap();
    store.collector_beat(NOW + MINUTE).await.unwrap();

    let fresh = store.collector(NOW + 5 * MINUTE).await.unwrap().unwrap();
    assert_eq!(fresh.event, Event::new(NOW, State::Running, None));
    let lost = Event::new(NOW + MINUTE, State::Stopped, Some(Reason::HeartbeatLost));
    let late = store.collector(NOW + 10 * MINUTE).await.unwrap().unwrap();
    assert_eq!((late.event, late.heartbeat), (lost, NOW + MINUTE));

    // すぐ起き直しても、その間に 1 度止まったことは残る。眠っていた計算機が起きた時も同じ。
    store.collector_started(NOW + 2 * MINUTE).await.unwrap();
    store.collector_beat(NOW + 60 * MINUTE).await.unwrap();
    let vanished = Some(Reason::HeartbeatLost);
    let expected = [
        (Duration::ZERO, State::Running, None),
        (MINUTE, State::Stopped, vanished),
        (2 * MINUTE, State::Running, None),
        (2 * MINUTE, State::Stopped, vanished),
        (60 * MINUTE, State::Running, None),
    ];
    assert_eq!(events(&store).await, expected);
}

#[tokio::test]
async fn a_wait_kept_after_another_collector_stopped_starts_again_first() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    store.collector_started(NOW).await.unwrap();
    // 入れ替えで、前の収集が後から「止まった」と残した。
    store.collector_signalled(NOW + MINUTE).await.unwrap();
    let held = pause(NOW + 5 * MINUTE, Reason::RetryAfter);
    store.collector_held(held, NOW + 2 * MINUTE).await.unwrap();
    let expected = [
        (Duration::ZERO, State::Running, None),
        (MINUTE, State::Stopped, Some(Reason::Signal)),
        (2 * MINUTE, State::Running, None),
        (2 * MINUTE, State::Waiting, Some(Reason::RetryAfter)),
    ];
    assert_eq!(events(&store).await, expected);
}
