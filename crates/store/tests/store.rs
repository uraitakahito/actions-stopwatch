//! 残した物が、そのまま読めるか。2 つの process が同じ file を使えるか。
use std::path::Path;
use std::process::{Child, Command};

use actions_stopwatch_core::pace::{Limit, Reply, WINDOWS};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{Conclusion, Job, Status, Step};
use actions_stopwatch_store::{Error, Kept, Place, Repo, Store};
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

/// run の試みと job。
async fn kept(store: &Store, run_id: u64) -> Vec<(Attempt, Vec<Job>)> {
    let read = store.attempts(run_id).await.unwrap();
    read.into_iter().map(|k| (k.attempt, k.jobs)).collect()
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
        store.save(&repo(), &first, &jobs, START).await.unwrap();
        assert_eq!(
            kept(&store, first.run_id).await,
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
        store.save(&repo(), attempt, jobs, START).await.unwrap();
    }
    assert_eq!(kept(&store, expected[0].0.run_id).await, expected);
}

#[tokio::test]
async fn running_attempt_is_replaced_when_it_ends_but_not_the_other_way() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    let before = running(1);
    let after = (attempt(1), vec![job(1, 1), job(2, 1)]);
    for (next, expected) in [(&before, &before), (&after, &after), (&before, &after)] {
        store.save(&repo(), &next.0, &next.1, START).await.unwrap();
        let read = kept(&store, before.0.run_id).await;
        assert_eq!(read, std::slice::from_ref(expected));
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
        store.save(&repo(), &done, &answer, START).await.unwrap();
        let read = store.attempts(done.run_id).await.unwrap();
        // 終わりの時刻も、job が無い答えの updated_at に替わらない。
        let expected = Kept {
            repo: repo(),
            attempt: done.clone(),
            ended_at: jobs[0].completed_at,
            seen_at: START,
            jobs_known: true,
            hit_time_limit: false,
            jobs: jobs.clone(),
        };
        assert_eq!(read, [expected]);
    }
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
            .save(
                &repo(),
                &attempt(number),
                &[job(1, number), job(2, number)],
                START,
            )
            .await
            .unwrap();
        let read = store.attempts(attempt(1).run_id).await.unwrap();
        assert!(read.iter().all(|kept| kept.jobs.len() == 2));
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
        .map(|kept| kept.attempt.number)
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
    // 10 秒の窓の数の倍を、2 つから同時に頼む。
    let mut admitted = 0;
    for _ in 0..WINDOWS[0].calls {
        let (x, y) = tokio::join!(a.admit_call(START), b.admit_call(START));
        admitted += usize::from(x.unwrap().is_ok()) + usize::from(y.unwrap().is_ok());
    }
    assert_eq!(admitted, WINDOWS[0].calls);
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

#[tokio::test]
async fn a_repo_is_measured_from_when_it_was_first_added() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db")).await.unwrap();
    // run を残しただけの repo には、測り始めた時が無い。
    store.save(&repo(), &attempt(1), &[], START).await.unwrap();
    let saved_only = Repo {
        name: repo(),
        recorded_since: None,
    };
    assert_eq!(store.repos().await.unwrap(), [saved_only]);
    let measured = Repo {
        name: repo(),
        recorded_since: Some(START),
    };
    let other_case: RepoName = "Octo/Hello".parse().unwrap();
    for (name, at) in [(&repo(), START), (&other_case, START + Duration::days(1))] {
        assert_eq!(store.add_repo(name, at).await.unwrap(), measured);
    }
    assert_eq!(store.repos().await.unwrap(), [measured]);
    assert!(store.has_repo(&other_case).await.unwrap());
}

#[tokio::test]
async fn removing_a_repo_removes_only_its_records() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db")).await.unwrap();
    let other: RepoName = "octo/other".parse().unwrap();
    let elsewhere = Attempt {
        run_id: 1,
        ..attempt(1)
    };
    store
        .save(&repo(), &attempt(1), &[job(1, 1)], START)
        .await
        .unwrap();
    store
        .save(&other, &elsewhere, &[job(1, 1)], START)
        .await
        .unwrap();
    assert!(store.remove_repo(&repo()).await.unwrap());
    assert!(!store.remove_repo(&repo()).await.unwrap());
    assert!(kept(&store, attempt(1).run_id).await.is_empty());
    assert_eq!(kept(&store, 1).await, [(elsewhere, vec![job(1, 1)])]);
}

/// 始まりと終わり（`None` は走っている）の違う run を 1 つずつ残す。run の id は、並べた順に 1 から。
async fn save_runs(store: &Store, spans: &[(Duration, Option<Duration>)]) {
    for (id, (start, end)) in (1..).zip(spans) {
        let like = if end.is_some() {
            attempt(1)
        } else {
            running(1).0
        };
        let attempt = Attempt {
            run_id: id,
            started_at: START + *start,
            updated_at: START + end.unwrap_or(*start),
            ..like
        };
        store.save(&repo(), &attempt, &[], START).await.unwrap();
    }
}

fn ids(read: &[Kept]) -> Vec<u64> {
    read.iter().map(|kept| kept.attempt.run_id).collect()
}

#[tokio::test]
async fn a_period_takes_in_whatever_overlaps_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db")).await.unwrap();
    let minute = Duration::minutes;
    save_runs(
        &store,
        &[
            (minute(0), Some(minute(10))),  // 期間の始まりちょうどに終わる
            (minute(5), Some(minute(15))),  // 期間の始まりをまたぐ
            (minute(1), None),              // 前から走っている
            (minute(10), Some(minute(10))), // 期間の始まりちょうどの、長さ 0
            (minute(12), Some(minute(13))), // 期間の中
            (minute(19), Some(minute(30))), // 期間の終わりをまたぐ
            (minute(20), Some(minute(21))), // 期間の終わりちょうどに始まる
            (minute(0), Some(minute(60))),  // 期間を覆う
        ],
    )
    .await;
    let (from, to) = (START + minute(10), START + minute(20));
    let read = store.overlapping(from, to, None, None, 100).await.unwrap();
    assert_eq!(ids(&read), [8, 3, 2, 4, 5, 6]);

    // 秒より細かい端。
    let half = Duration::milliseconds(500);
    let read = store
        .overlapping(from + half, to + half, None, None, 100)
        .await
        .unwrap();
    assert_eq!(ids(&read), [8, 3, 2, 5, 6, 7]);
}

#[tokio::test]
async fn pages_join_without_a_gap_or_a_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db")).await.unwrap();
    // 同じ秒に始まった run が、ページの境をまたぐ。
    let same = (Duration::ZERO, Some(Duration::minutes(1)));
    let later = (Duration::seconds(1), Some(Duration::minutes(1)));
    save_runs(&store, &[same, same, same, later, later]).await;
    let (from, to) = (START, START + Duration::hours(1));
    let (mut forward, mut backward) = (Vec::new(), Vec::new());
    let (mut next, mut previous): (Option<Place>, Option<Place>) = (None, None);
    for _ in 0..3 {
        let page = store.overlapping(from, to, None, next, 2).await.unwrap();
        next = page.last().map(Kept::place);
        forward.extend(ids(&page));
        let page = store.latest(None, previous, 2).await.unwrap();
        previous = page.last().map(Kept::place);
        backward.extend(ids(&page));
    }
    assert_eq!(forward, [1, 2, 3, 4, 5]);
    assert_eq!(backward, [5, 4, 3, 2, 1]);
}

#[tokio::test]
async fn a_repo_is_active_while_its_attempts_move() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db")).await.unwrap();
    // 10 分で終わった試みと、終わりが届かないままの試み。
    save_runs(
        &store,
        &[
            (Duration::ZERO, Some(Duration::minutes(10))),
            (Duration::ZERO, None),
        ],
    )
    .await;
    let active = async |repo: &RepoName, now: OffsetDateTime| {
        let (since, open_since) = (now - Duration::hours(1), now - Duration::days(1));
        store.active(repo, since, open_since).await.unwrap()
    };
    let other: RepoName = "octo/other".parse().unwrap();
    // 1 時間の内に終わった。
    assert!(active(&repo(), START + Duration::minutes(30)).await);
    assert!(!active(&other, START + Duration::minutes(30)).await);
    // 終わっていない試みは、始まりから 1 日の内だけ数える。
    assert!(active(&repo(), START + Duration::hours(5)).await);
    let later = START + Duration::hours(30);
    assert!(!active(&repo(), later).await);
    // 1 時間の内に始まった。
    let attempt = Attempt {
        run_id: 3,
        started_at: later - Duration::minutes(20),
        updated_at: later - Duration::minutes(19),
        ..attempt(1)
    };
    store.save(&repo(), &attempt, &[], later).await.unwrap();
    assert!(active(&"Octo/Hello".parse().unwrap(), later).await);
}

#[tokio::test]
async fn lists_can_be_limited_to_one_repo() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("db")).await.unwrap();
    save_runs(&store, &[(Duration::ZERO, Some(Duration::minutes(1)))]).await;
    let to = START + Duration::hours(1);
    for (name, found) in [("Octo/Hello", 1), ("octo/other", 0)] {
        let name: RepoName = name.parse().unwrap();
        let latest = store.latest(Some(&name), None, 9).await.unwrap();
        let overlapping = store
            .overlapping(START, to, Some(&name), None, 9)
            .await
            .unwrap();
        assert_eq!((latest.len(), overlapping.len()), (found, found));
    }
}

/// SQLite は、空の path を接続ごとに別の、閉じると消える DB として開く。
#[tokio::test]
async fn an_empty_path_is_refused() {
    let opened = Store::open(Path::new("")).await;
    assert!(matches!(opened, Err(Error::EmptyPath)));
}
