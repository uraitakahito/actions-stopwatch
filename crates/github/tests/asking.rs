//! 偽の GitHub に聞き、間の置き方・断られた後の待ち・移った repo を確かめる。

mod fake;

use std::path::Path;
use std::sync::{Arc, Mutex};

use actions_stopwatch_core::pace::{Limit, MAX_HOLD, WINDOWS, Wait, WaitReason};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::client::{Answer, Client, Error};
use actions_stopwatch_store::Store;
use fake::{Fake, Reply};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const START: OffsetDateTime = datetime!(2026-12-17 00:00 UTC);
const NO_RUNS: &str = r#"{"workflow_runs":[]}"#;

/// 手で進める時計。
#[derive(Clone)]
struct Time(Arc<Mutex<OffsetDateTime>>);

impl Time {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(START)))
    }

    fn set(&self, at: OffsetDateTime) {
        *self.0.lock().unwrap() = at;
    }

    async fn client(&self, fake: &Fake, db: &Path) -> Client {
        let time = self.0.clone();
        let clock = Arc::new(move || *time.lock().unwrap());
        Client::at(&fake.base).paced(Store::open(db).await.unwrap(), clock)
    }
}

fn repo() -> RepoName {
    "octo/hello".parse().unwrap()
}

async fn ask(client: &mut Client) -> Result<(), Error> {
    client.recent_runs(&repo(), 1).await.map(|_| ())
}

fn waiting(result: Result<(), Error>) -> Wait {
    match result {
        Err(Error::Waiting(wait)) => wait,
        other => panic!("待っていない: {other:?}"),
    }
}

#[tokio::test]
async fn a_closed_window_sends_nothing_even_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let (fake, time) = (Fake::start().await, Time::new());
    let first = WINDOWS[0];
    let mut client = time.client(&fake, &db).await;
    for _ in 0..first.calls {
        fake.will(Reply::new(200, NO_RUNS));
        ask(&mut client).await.unwrap();
    }
    let closed = Wait {
        until: START + first.length,
        reason: WaitReason::Window(first.length),
    };
    assert_eq!(waiting(ask(&mut client).await), closed);
    drop(client);

    let mut client = time.client(&fake, &db).await;
    time.set(closed.until - Duration::milliseconds(1));
    assert_eq!(waiting(ask(&mut client).await), closed);
    assert_eq!(fake.heard().len(), first.calls);

    time.set(closed.until);
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
}

#[tokio::test]
async fn nothing_is_sent_until_retry_after_has_passed() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let (fake, time) = (Fake::start().await, Time::new());
    let mut client = time.client(&fake, &db).await;
    fake.will(Reply::new(403, "{}").header("retry-after", 90));
    let told = Wait {
        until: START + Duration::seconds(90),
        reason: WaitReason::GitHub(Limit::RetryAfter),
    };
    assert_eq!(waiting(ask(&mut client).await), told);
    time.set(START + Duration::seconds(89));
    assert_eq!(waiting(ask(&mut client).await), told);
    drop(client);
    let mut client = time.client(&fake, &db).await;
    assert_eq!(waiting(ask(&mut client).await), told);
    assert_eq!(fake.heard().len(), 1);

    time.set(told.until);
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
}

#[tokio::test]
async fn a_refusal_cut_off_halfway_still_counts() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, time) = (Fake::start().await, Time::new());
    let mut client = time.client(&fake, &dir.path().join("db")).await;
    fake.will(Reply::new(403, "{").header("retry-after", 90).cut());
    let wait = waiting(ask(&mut client).await);
    assert_eq!(wait.until, START + Duration::seconds(90));
    assert_eq!(waiting(ask(&mut client).await), wait);
    assert_eq!(fake.heard().len(), 1);
}

#[tokio::test]
async fn a_clock_set_back_does_not_stop_it_for_good() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, time) = (Fake::start().await, Time::new());
    let mut client = time.client(&fake, &dir.path().join("db")).await;
    for _ in 0..WINDOWS[0].calls {
        fake.will(Reply::new(200, NO_RUNS));
        ask(&mut client).await.unwrap();
    }
    // 言われた時刻まで待てば送れる。
    let back = START - Duration::days(30);
    time.set(back);
    let wait = waiting(ask(&mut client).await);
    assert_eq!(wait.until, back + WINDOWS[0].length);
    time.set(wait.until);
    fake.will(Reply::new(429, "{}").header("retry-after", 90));
    waiting(ask(&mut client).await);

    let back = back - Duration::days(30);
    time.set(back);
    let wait = waiting(ask(&mut client).await);
    assert_eq!(wait.until, back + MAX_HOLD);
    time.set(wait.until);
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
}

#[tokio::test]
async fn unexplained_refusals_back_off_until_one_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, time) = (Fake::start().await, Time::new());
    let mut client = time.client(&fake, &dir.path().join("db")).await;
    let refused = Reply::new(
        403,
        r#"{"message":"You have exceeded a secondary rate limit"}"#,
    );
    let mut now = START;
    for minutes in [1, 2, 4] {
        fake.will(refused.clone());
        let wait = waiting(ask(&mut client).await);
        assert_eq!(wait.until - now, Duration::minutes(minutes));
        assert_eq!(wait.reason, WaitReason::GitHub(Limit::Refused));
        now = wait.until;
        time.set(now);
    }
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    fake.will(refused);
    let wait = waiting(ask(&mut client).await);
    assert_eq!(wait.until - now, Duration::minutes(1));
}

#[tokio::test]
async fn a_missing_permission_does_not_stop_other_requests() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, time) = (Fake::start().await, Time::new());
    let mut client = time.client(&fake, &dir.path().join("db")).await;
    fake.will(
        Reply::new(
            403,
            r#"{"message":"Resource not accessible by integration"}"#,
        )
        .header("x-ratelimit-remaining", 4000),
    );
    assert!(matches!(
        ask(&mut client).await,
        Err(Error::Rejected { .. })
    ));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
}

#[tokio::test]
async fn stops_after_the_answer_that_leaves_little() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, time) = (Fake::start().await, Time::new());
    let mut client = time.client(&fake, &dir.path().join("db")).await;
    let reset = START + Duration::minutes(20);
    fake.will(
        Reply::new(200, NO_RUNS)
            .header("x-ratelimit-remaining", 3)
            .header("x-ratelimit-reset", reset.unix_timestamp()),
    );
    // 貰えた答えは使う。待つのは次から。
    ask(&mut client).await.unwrap();
    let wait = waiting(ask(&mut client).await);
    assert_eq!(wait.until, reset);
    assert_eq!(wait.reason, WaitReason::GitHub(Limit::NearlySpent));
    assert_eq!(fake.heard().len(), 1);
}

#[tokio::test]
async fn an_unchanged_list_is_told_by_its_etag() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base);
    fake.will(Reply::new(200, NO_RUNS).header("etag", r#"W/"abc""#));
    fake.will(Reply::new(304, ""));
    let Answer::New { etag, .. } = client.runs(&repo(), 1, None).await.unwrap() else {
        panic!("初めての答えが無い");
    };
    assert_eq!(etag.as_deref(), Some(r#"W/"abc""#));
    let again = client.runs(&repo(), 1, etag.as_deref()).await.unwrap();
    assert!(matches!(again, Answer::Unchanged));
    let heard = fake.heard();
    assert!(!heard[0].contains("if-none-match"));
    assert!(heard[1].contains(r#"if-none-match: W/"abc""#), "{heard:?}");
}

#[tokio::test]
async fn follows_a_renamed_repo_once_and_only_on_the_same_host() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base);
    let moved = |to: String| Reply::new(301, "{}").header("location", to);
    fake.will(moved(format!("{}/repositories/1/actions/runs", fake.base)));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    assert_eq!(fake.paths()[1], "/repositories/1/actions/runs");

    // ほかの host と、2 度目の移り先はたどらない。
    for moves in [
        vec![moved("https://example.com/x".into())],
        vec![moved(format!("{}.example.com/x", fake.base))],
        vec![
            moved(format!("{}/a", fake.base)),
            moved(format!("{}/b", fake.base)),
        ],
    ] {
        let before = fake.heard().len() + moves.len();
        for reply in moves {
            fake.will(reply);
        }
        assert!(matches!(
            ask(&mut client).await,
            Err(Error::Rejected { .. })
        ));
        assert_eq!(fake.heard().len(), before);
    }
}

#[tokio::test]
async fn a_job_on_two_pages_is_counted_once() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base);
    let page = |ids: &[u64]| {
        let jobs: Vec<String> = ids
            .iter()
            .map(|id| {
                format!(
                    r#"{{"id":{id},"run_attempt":1,"name":"test","status":"queued","created_at":"2026-12-17T00:00:00Z"}}"#
                )
            })
            .collect();
        Reply::new(
            200,
            format!(r#"{{"total_count":3,"jobs":[{}]}}"#, jobs.join(",")),
        )
    };
    fake.will(page(&[3, 2]));
    fake.will(page(&[2, 1]));
    let jobs = client.jobs(&repo(), 9, 1).await.unwrap();
    assert_eq!(jobs.iter().map(|j| j.id).collect::<Vec<_>>(), [3, 2, 1]);
}

#[tokio::test]
async fn an_unreadable_item_is_set_apart() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base);
    let good = r#"{"id":1,"run_attempt":1,"name":"a","status":"queued","created_at":"2026-12-17T00:00:00Z"}"#;
    let bad = good
        .replace(r#""queued""#, "null")
        .replace(r#""id":1"#, r#""id":2"#);
    let page = |jobs: &str| Reply::new(200, format!(r#"{{"total_count":2,"jobs":[{jobs}]}}"#));
    fake.will(page(&format!("{bad},{good}")));
    let jobs = client.job_page(&repo(), 9, 1, 1).await.unwrap().jobs;
    assert_eq!(jobs.count(), 2);
    assert_eq!(jobs.read[0].id, 1);
    assert_eq!(jobs.unreadable[0].id, Some(2));

    // みな読めなければ、応答の形が変わっている。
    fake.will(page(&bad));
    let error = client.job_page(&repo(), 9, 1, 1).await.unwrap_err();
    assert!(matches!(error, Error::Malformed { .. }), "{error:?}");
    // 手で 1 度測る時は、欠けたまま見せない。
    fake.will(page(&format!("{bad},{good}")));
    let error = client.jobs(&repo(), 9, 1).await.unwrap_err();
    assert!(matches!(error, Error::Malformed { .. }), "{error:?}");
}
