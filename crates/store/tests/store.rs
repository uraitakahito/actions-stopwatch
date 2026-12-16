//! 残した物が、そのまま読めるか。2 つの process が同じ file を使えるか。
use std::path::Path;
use std::process::{Child, Command};

use actions_stopwatch_core::pace::{Limit, Reply};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{Conclusion, Job, Status, Step};
use actions_stopwatch_store::Store;
use sqlx::Connection;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const START: OffsetDateTime = datetime!(2026-12-01 00:00 UTC);

fn repo() -> RepoName {
    "octo/hello".parse().unwrap()
}

fn attempt(number: u32) -> Attempt {
    Attempt {
        run_id: 49_000_000_000,
        number,
        run_number: 7,
        workflow: ".github/workflows/ci.yml".into(),
        event: "push".into(),
        branch: Some("main".into()),
        commit_title: Some("字を直す".into()),
        status: Status::Completed,
        conclusion: Some(Conclusion::Success),
        url: "https://github.com/octo/hello/actions/runs/49000000000".into(),
        started_at: START,
        updated_at: START + Duration::minutes(5),
    }
}

fn job(id: u64, attempt: u32) -> Job {
    Job {
        id,
        name: format!("test {id}"),
        attempt,
        status: Status::Completed,
        conclusion: Some(Conclusion::Success),
        created_at: START,
        started_at: Some(START + Duration::seconds(4)),
        completed_at: Some(START + Duration::minutes(4)),
        runner: Some("GitHub Actions 1".into()),
        steps: (1..=2)
            .map(|number| Step {
                number,
                name: format!("step {number}"),
                status: Status::Completed,
                conclusion: Some(Conclusion::Skipped),
                started_at: None,
                completed_at: Some(START + Duration::minutes(4)),
            })
            .collect(),
    }
}

/// 終わる前の姿。
fn running(number: u32) -> (Attempt, Vec<Job>) {
    let attempt = Attempt {
        status: Status::InProgress,
        conclusion: None,
        ..attempt(number)
    };
    let job = Job {
        status: Status::InProgress,
        conclusion: None,
        completed_at: None,
        steps: Vec::new(),
        ..job(1, number)
    };
    (attempt, vec![job])
}

#[tokio::test]
async fn saving_twice_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    let (first, jobs) = (attempt(1), vec![job(1, 1), job(2, 1)]);
    for _ in 0..2 {
        store.save(&repo(), &first, &jobs).await.unwrap();
        assert_eq!(
            store.attempts(first.run_id).await.unwrap(),
            [(first.clone(), jobs.clone())]
        );
    }
}

#[tokio::test]
async fn every_attempt_of_a_rerun_stays() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    // 新しい試みから届く（一覧に並ぶのは、いちばん新しい試みだけ）。
    let expected = [
        (attempt(1), vec![job(1, 1)]),
        (attempt(2), vec![job(1, 2), job(3, 2)]),
    ];
    for (attempt, jobs) in expected.iter().rev() {
        store.save(&repo(), attempt, jobs).await.unwrap();
    }
    assert_eq!(
        store.attempts(expected[0].0.run_id).await.unwrap(),
        expected
    );
}

#[tokio::test]
async fn running_attempt_is_replaced_when_it_ends_but_not_the_other_way() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    let before = running(1);
    let after = (attempt(1), vec![job(1, 1), job(2, 1)]);
    for (next, kept) in [(&before, &before), (&after, &after), (&before, &after)] {
        store.save(&repo(), &next.0, &next.1).await.unwrap();
        let read = store.attempts(before.0.run_id).await.unwrap();
        assert_eq!(read, std::slice::from_ref(kept));
    }
}

/// 終わった試みを後から取り直した時、GitHub がもう持っていない物は、前に残した物を残す。
#[tokio::test]
async fn an_answer_with_less_does_not_erase_what_was_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    let (done, jobs) = (attempt(1), vec![job(1, 1), job(2, 1)]);
    let without_steps = jobs
        .iter()
        .cloned()
        .map(|job| Job {
            steps: Vec::new(),
            ..job
        })
        .collect();
    for answer in [jobs.clone(), without_steps, Vec::new()] {
        store.save(&repo(), &done, &answer).await.unwrap();
        let read = store.attempts(done.run_id).await.unwrap();
        assert_eq!(read, [(done.clone(), jobs.clone())]);
    }
    // 終わりの時刻は読み返す型に無いので、表で見る（job が無い答えの updated_at に替わっていないか）。
    store.close().await;
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(dir.path().join("a.db")),
    )
    .await
    .unwrap();
    let ended: i64 = sqlx::query_scalar("select ended_at from attempts")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(
        Some(ended),
        jobs[0].completed_at.map(|t| t.unix_timestamp())
    );
}

/// 新しい file を、いくつもの接続が同時に開く（server と収集が、初めて一緒に起きた時）。
#[tokio::test]
async fn a_new_file_can_be_opened_by_many_at_once() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..20 {
        let db = dir.path().join(format!("{n}.db"));
        let opened = tokio::join!(Store::open(&db), Store::open(&db), Store::open(&db));
        for store in [opened.0, opened.1, opened.2] {
            store.unwrap().close().await;
        }
    }
}

const DB: &str = "STORE_TEST_DB";
const FIRST: &str = "STORE_TEST_FIRST";
const ROUNDS: u32 = 100;

/// この試験の binary をもう 1 つ起こし、`writes_as_another_process` だけを流す。
fn another_process(db: &Path, first: u32) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "writes_as_another_process", "--ignored"])
        .env(DB, db)
        .env(FIRST, first.to_string())
        .spawn()
        .unwrap()
}

#[tokio::test]
#[ignore = "two_processes_share_a_new_file が別の process として起こす"]
async fn writes_as_another_process() {
    let db = std::env::var_os(DB).unwrap();
    let first: u32 = std::env::var(FIRST).unwrap().parse().unwrap();
    let store = Store::open(Path::new(&db)).await.unwrap();
    for n in 0..ROUNDS {
        let number = first + 2 * n;
        store
            .save(&repo(), &attempt(number), &[job(1, number), job(2, number)])
            .await
            .unwrap();
        let read = store.attempts(attempt(1).run_id).await.unwrap();
        assert!(read.iter().all(|(_, jobs)| jobs.len() == 2));
    }
}

/// 表を作る所から、書きと読みが重なっても、断られず、どちらの行も残る。
#[tokio::test]
async fn two_processes_share_a_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    // 片方が落ちても、もう片方が終わるまで folder を消さない。
    let ended = [another_process(&db, 1), another_process(&db, 2)]
        .map(|mut child| child.wait().unwrap().success());
    assert_eq!(ended, [true, true]);
    let store = Store::open(&db).await.unwrap();
    let numbers: Vec<u32> = store
        .attempts(attempt(1).run_id)
        .await
        .unwrap()
        .iter()
        .map(|(a, _)| a.number)
        .collect();
    assert_eq!(numbers, (1..=2 * ROUNDS).collect::<Vec<_>>());
}

#[tokio::test]
async fn calls_asked_at_once_do_not_pass_the_window_together() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let (a, b) = (
        Store::open(&db).await.unwrap(),
        Store::open(&db).await.unwrap(),
    );
    let mut admitted = 0;
    for _ in 0..4 {
        let (x, y) = tokio::join!(a.admit_call(START), b.admit_call(START));
        admitted += usize::from(x.unwrap().is_ok()) + usize::from(y.unwrap().is_ok());
    }
    assert_eq!(admitted, 5);
}

#[tokio::test]
async fn a_later_answer_does_not_shorten_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db")).await.unwrap();
    let refused = Reply {
        over_limit: true,
        ..Reply::default()
    };
    let an_hour = Reply {
        retry_after: Some(Duration::hours(1)),
        ..refused
    };
    let long = store.settle_call(&an_hour, START).await.unwrap().unwrap();
    assert_eq!(long.until, START + Duration::hours(1));
    // 並べて送った、ほかの要求への答え。
    for reply in [refused, Reply::default()] {
        store.settle_call(&reply, START).await.unwrap();
        let wait = store.admit_call(START).await.unwrap().unwrap_err();
        assert_eq!(wait, long.into());
    }
    assert_eq!(long.limit, Limit::RetryAfter);
}
