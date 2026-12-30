//! 集める物の並び。何を聞き、何を聞かないか。
use std::collections::HashSet;

use actions_stopwatch_core::cancel::CancelReason;
use actions_stopwatch_core::pace::{WINDOWS, Window};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{Conclusion, Job, Status};
use actions_stopwatch_store::{Failure, Fetch, Kind, Seen, Store};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const NOW: OffsetDateTime = datetime!(2026-12-01 12:00 UTC);
const MINUTE: Duration = Duration::MINUTE;

/// GitHub が、その物だけを断った。
const REFUSED: Failure<'_> = Failure {
    error: "404",
    refused: true,
};
/// GitHub の側の失敗。
const DOWN: Failure<'_> = Failure {
    error: "503",
    refused: false,
};

fn name(name: &str) -> RepoName {
    name.parse().unwrap()
}

fn hello() -> RepoName {
    name("octo/hello")
}

/// `NOW` の 5 分前に始まり、1 分前に終わった試み。
fn finished(run_id: u64, number: u32, conclusion: Conclusion) -> Attempt {
    Attempt {
        run_id,
        number,
        run_number: 7,
        workflow: ".github/workflows/ci.yml".into(),
        event: "push".into(),
        branch: Some("main".into()),
        commit_title: None,
        status: Status::Completed,
        conclusion: Some(conclusion),
        url: format!("https://github.com/octo/hello/actions/runs/{run_id}"),
        started_at: NOW - 5 * MINUTE,
        updated_at: NOW - MINUTE,
    }
}

fn running(run_id: u64, number: u32) -> Attempt {
    Attempt {
        status: Status::InProgress,
        conclusion: None,
        ..finished(run_id, number, Conclusion::Success)
    }
}

fn job(id: u64, conclusion: Conclusion) -> Job {
    Job {
        id,
        name: "test".into(),
        attempt: 1,
        status: Status::Completed,
        conclusion: Some(conclusion),
        created_at: NOW - 5 * MINUTE,
        started_at: Some(NOW - 4 * MINUTE),
        completed_at: Some(NOW - MINUTE),
        runner: None,
        steps: Vec::new(),
    }
}

/// `octo/hello` を測り始めた DB。
async fn measuring(dir: &tempfile::TempDir) -> Store {
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    store.add_repo(&hello(), NOW).await.unwrap();
    store
}

/// 次に聞く物の、種類・run・番号・job。
async fn next(store: &Store, now: OffsetDateTime) -> Option<(Kind, u64, u32, u64)> {
    let fetch = store.next_fetch(now).await.unwrap()?;
    Some((fetch.kind, fetch.run_id, fetch.number, fetch.job))
}

/// 一覧を取り終わる。
async fn list(store: &Store, seen: &[u64]) {
    let due = store
        .next_list(NOW + Duration::HOUR)
        .await
        .unwrap()
        .unwrap();
    store
        .listed(&due, &on_list(seen), NOW, NOW, None)
        .await
        .unwrap();
}

fn on_list(runs: &[u64]) -> Seen {
    Seen {
        runs: runs.to_vec(),
        ..Seen::default()
    }
}

async fn take(store: &Store, now: OffsetDateTime) -> Fetch {
    store.next_fetch(now).await.unwrap().unwrap()
}

#[tokio::test]
async fn a_new_repo_is_listed_at_once_and_a_day_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("a.db")).await.unwrap();
    // run を残しただけの repo は、集めない。
    let saved = finished(1, 1, Conclusion::Success);
    store
        .save(&name("octo/saved"), &saved, &[], NOW)
        .await
        .unwrap();
    assert_eq!(store.next_list(NOW).await.unwrap(), None);

    store.add_repo(&hello(), NOW).await.unwrap();
    let due = store.next_list(NOW).await.unwrap().unwrap();
    assert_eq!((&due.repo, due.listed_at), (&hello(), None));
    assert_eq!(due.record_from, NOW - Duration::DAY);

    let next = NOW + 2 * MINUTE;
    store
        .listed(&due, &Seen::default(), NOW, next, None)
        .await
        .unwrap();
    assert_eq!(store.next_list(next - MINUTE).await.unwrap(), None);
    let due = store.next_list(next).await.unwrap().unwrap();
    assert_eq!(due.listed_at, Some(NOW));
    // 1 日前から残っていると言えるのは、取り終わってから。
    assert_eq!(due.record_from, NOW - Duration::DAY);
    let repos = store.repos().await.unwrap();
    assert_eq!(repos[0].recorded_since, Some(NOW - Duration::DAY));

    // 時計が戻されても、戻った分を待たない。
    let due = store.next_list(NOW - 3 * Duration::HOUR).await.unwrap();
    assert!(due.is_some());
}

#[tokio::test]
async fn failing_lists_are_asked_less_often() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    let attempt = finished(1, 1, Conclusion::Success);
    store.record(&hello(), &[attempt], NOW).await.unwrap();
    for (failures, minutes) in [(1, 1), (2, 2), (3, 4)] {
        let call = store.admit_call(NOW).await.unwrap().unwrap();
        assert!(
            store
                .list_failed(&hello(), "だめ", NOW, Some(call))
                .await
                .unwrap()
        );
        let due = NOW + minutes * MINUTE;
        assert_eq!(store.next_list(due - Duration::SECOND).await.unwrap(), None);
        assert!(store.next_list(due).await.unwrap().is_some(), "{failures}");
    }
    // 読めない repo の物を、1 件ずつ聞いて確かめない。
    assert_eq!(next(&store, NOW).await, None);
    let due = store
        .next_list(NOW + Duration::HOUR)
        .await
        .unwrap()
        .unwrap();
    let call = store.admit_call(NOW).await.unwrap().unwrap();
    let marked = store
        .listed(&due, &on_list(&[1]), NOW, NOW, Some(call))
        .await;
    assert!(marked.unwrap());
    assert_eq!(next(&store, NOW).await, Some((Kind::Jobs, 1, 1, 0)));
}

#[tokio::test]
async fn a_finished_attempt_is_asked_for_jobs_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    store.record(&hello(), &[running(1, 1)], NOW).await.unwrap();
    assert_eq!(next(&store, NOW).await, None);

    let done = finished(1, 1, Conclusion::Success);
    for _ in 0..2 {
        store
            .record(&hello(), std::slice::from_ref(&done), NOW)
            .await
            .unwrap();
    }
    let fetch = take(&store, NOW).await;
    assert_eq!((fetch.kind, fetch.run_id, fetch.number), (Kind::Jobs, 1, 1));
    let jobs = [job(10, Conclusion::Success)];
    store.fetched_jobs(&fetch, &jobs, true, NOW).await.unwrap();
    assert_eq!(next(&store, NOW).await, None);
    assert_eq!(store.attempts(1).await.unwrap()[0].jobs, jobs);

    store.record(&hello(), &[done], NOW).await.unwrap();
    assert_eq!(next(&store, NOW).await, None);
}

#[tokio::test]
async fn jobs_are_asked_again_until_they_settle() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    let done = finished(1, 1, Conclusion::Success);
    store.record(&hello(), &[done], NOW).await.unwrap();
    let half = Job {
        status: Status::InProgress,
        conclusion: None,
        completed_at: None,
        ..job(10, Conclusion::Success)
    };
    let fetch = take(&store, NOW).await;
    store
        .fetched_jobs(&fetch, std::slice::from_ref(&half), true, NOW)
        .await
        .unwrap();
    assert_eq!(next(&store, NOW).await, None);
    let later = NOW + 2 * MINUTE;
    let fetch = take(&store, later).await;
    // 読めた job がみな終わっていても、読めない job が残っている。
    let read = [job(11, Conclusion::Success)];
    store
        .fetched_jobs(&fetch, &read, false, later)
        .await
        .unwrap();
    assert_eq!(next(&store, later).await, None);
    let later = later + 2 * MINUTE;
    let fetch = take(&store, later).await;
    // 終わってから長く経っても揃わない物は、その姿のまま受け取る。
    let late = later + 10 * MINUTE;
    store
        .fetched_jobs(&fetch, &[half], true, late)
        .await
        .unwrap();
    assert_eq!(next(&store, late + Duration::HOUR).await, None);
}

#[tokio::test]
async fn earlier_attempts_are_asked_by_number() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    store.record(&hello(), &[running(1, 3)], NOW).await.unwrap();
    for number in [2, 1] {
        let fetch = take(&store, NOW).await;
        assert_eq!((fetch.kind, fetch.number), (Kind::Attempt, number));
        let earlier = finished(1, number, Conclusion::Failure);
        store.fetched_attempt(&fetch, &earlier, NOW).await.unwrap();
        let fetch = take(&store, NOW).await;
        assert_eq!((fetch.kind, fetch.number), (Kind::Jobs, number));
        let jobs = [job(u64::from(number), Conclusion::Failure)];
        store.fetched_jobs(&fetch, &jobs, true, NOW).await.unwrap();
    }
    assert_eq!(next(&store, NOW).await, None);
    assert_eq!(store.attempts(1).await.unwrap().len(), 3);
}

#[tokio::test]
async fn a_running_run_missing_from_the_list_is_asked_by_number() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    let runs = [running(1, 1), running(2, 1)];
    store.record(&hello(), &runs, NOW).await.unwrap();
    list(&store, &[2]).await;
    let fetch = take(&store, NOW).await;
    assert_eq!((fetch.kind, fetch.run_id), (Kind::Run, 1));
    // まだ動いていれば、間を空けて聞く。
    store
        .fetched_attempt(&fetch, &running(1, 1), NOW)
        .await
        .unwrap();
    assert_eq!(next(&store, NOW + MINUTE).await, None);
    let later = NOW + 2 * MINUTE;
    let fetch = take(&store, later).await;
    let done = finished(1, 1, Conclusion::Success);
    store.fetched_attempt(&fetch, &done, later).await.unwrap();
    assert_eq!(next(&store, later).await, Some((Kind::Jobs, 1, 1, 0)));
}

#[tokio::test]
async fn gives_up_only_after_a_day_of_refusals() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    let done = finished(1, 1, Conclusion::Success);
    store
        .record(&hello(), &[done.clone(), running(2, 1)], NOW)
        .await
        .unwrap();
    let fetch = take(&store, NOW).await;
    // GitHub の側の失敗なら、どれだけ続いても聞く。
    for day in 0..20 {
        let at = NOW + Duration::days(day);
        assert!(!store.fetch_failed(&fetch, DOWN, at).await.unwrap());
    }
    let start = NOW + Duration::days(20);
    for _ in 0..20 {
        assert!(!store.fetch_failed(&fetch, REFUSED, start).await.unwrap());
    }
    assert_eq!(next(&store, start + 59 * MINUTE).await, None);
    assert!(next(&store, start + 60 * MINUTE).await.is_some());
    let almost = start + Duration::DAY - MINUTE;
    assert!(!store.fetch_failed(&fetch, REFUSED, almost).await.unwrap());
    // 間に別の失敗が挟まれば、断られ始めた時から数え直す。
    assert!(!store.fetch_failed(&fetch, DOWN, almost).await.unwrap());
    let again = start + Duration::DAY;
    assert!(!store.fetch_failed(&fetch, REFUSED, again).await.unwrap());
    let end = again + Duration::DAY;
    assert!(store.fetch_failed(&fetch, REFUSED, end).await.unwrap());
    // あきらめた物は、一覧にまた出ても聞かない。
    store.record(&hello(), &[done], end).await.unwrap();
    assert_eq!(next(&store, end + Duration::HOUR).await, None);

    // 番号で聞いても無い run は、動いているように見せない。
    list(&store, &[]).await;
    let fetch = take(&store, NOW).await;
    assert_eq!((fetch.kind, fetch.run_id), (Kind::Run, 2));
    assert!(!store.fetch_failed(&fetch, REFUSED, NOW).await.unwrap());
    let gave_up = store.fetch_failed(&fetch, REFUSED, NOW + Duration::DAY);
    assert!(gave_up.await.unwrap());
    assert!(store.attempts(2).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_run_approved_after_it_ended_is_followed_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    let held = finished(1, 1, Conclusion::ActionRequired);
    store.record(&hello(), &[held], NOW).await.unwrap();
    let fetch = take(&store, NOW).await;
    // 承認されるまで job は無い。
    let late = NOW + 20 * MINUTE;
    store.fetched_jobs(&fetch, &[], true, late).await.unwrap();
    assert_eq!(next(&store, late).await, None);

    store
        .record(&hello(), &[running(1, 1)], late)
        .await
        .unwrap();
    let kept = &store.attempts(1).await.unwrap()[0];
    assert_eq!(kept.attempt.conclusion, None);
    let done = finished(1, 1, Conclusion::Success);
    store.record(&hello(), &[done], late).await.unwrap();
    assert_eq!(next(&store, late).await, Some((Kind::Jobs, 1, 1, 0)));
}

#[tokio::test]
async fn asks_why_only_jobs_cancelled_in_this_attempt_were_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    let cut = finished(1, 2, Conclusion::Cancelled);
    store
        .save(
            &hello(),
            &finished(1, 1, Conclusion::Cancelled),
            &[job(9, Conclusion::Cancelled)],
            NOW,
        )
        .await
        .unwrap();
    store.record(&hello(), &[cut], NOW).await.unwrap();
    let carried_over = Job {
        attempt: 2,
        created_at: NOW - MINUTE,
        ..job(11, Conclusion::Cancelled)
    };
    let jobs = [
        Job {
            attempt: 2,
            ..job(10, Conclusion::Cancelled)
        },
        carried_over,
        job(12, Conclusion::Success),
    ];
    let fetch = take(&store, NOW).await;
    store.fetched_jobs(&fetch, &jobs, true, NOW).await.unwrap();
    let fetch = take(&store, NOW).await;
    assert_eq!(
        (fetch.kind, fetch.number, fetch.job),
        (Kind::Annotations, 2, 10)
    );
    store
        .fetched_cancel_reason(&fetch, CancelReason::TimeLimit, NOW)
        .await
        .unwrap();
    assert_eq!(next(&store, NOW).await, None);
    let hit: Vec<_> = store.attempts(1).await.unwrap();
    assert_eq!(
        hit.iter().map(|k| k.hit_time_limit).collect::<Vec<_>>(),
        [false, true]
    );
}

#[tokio::test]
async fn old_runs_wait_for_room_in_the_windows() {
    let dir = tempfile::tempdir().unwrap();
    let narrow = [Window {
        length: Duration::minutes(10),
        calls: 2,
    }; 4];
    assert_ne!(narrow, WINDOWS);
    let store = measuring(&dir).await.with_windows(narrow);
    let old = Attempt {
        updated_at: NOW - 2 * Duration::HOUR,
        started_at: NOW - 3 * Duration::HOUR,
        ..finished(9, 1, Conclusion::Success)
    };
    store.record(&hello(), &[old], NOW).await.unwrap();
    assert_eq!(next(&store, NOW).await, Some((Kind::Jobs, 9, 1, 0)));
    store.admit_call(NOW).await.unwrap().unwrap();
    assert_eq!(next(&store, NOW).await, None);
    // 新しい run は、窓が閉じるまで聞く。run の番号が小さくても、古い物より先。
    let new = finished(1, 1, Conclusion::Success);
    store.record(&hello(), &[new], NOW).await.unwrap();
    assert_eq!(next(&store, NOW).await, Some((Kind::Jobs, 1, 1, 0)));
    store.admit_call(NOW).await.unwrap().unwrap();
    store.admit_call(NOW).await.unwrap().unwrap_err();
}

#[tokio::test]
async fn a_removed_repo_does_not_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    let done = finished(1, 1, Conclusion::Success);
    store
        .record(&hello(), std::slice::from_ref(&done), NOW)
        .await
        .unwrap();
    let due = store.next_list(NOW).await.unwrap().unwrap();
    let fetch = take(&store, NOW).await;
    assert!(store.remove_repo(&hello()).await.unwrap());
    // 聞いている間に外された。
    store
        .fetched_jobs(&fetch, &[job(10, Conclusion::Success)], true, NOW)
        .await
        .unwrap();
    store.record(&hello(), &[done], NOW).await.unwrap();
    store
        .listed(&due, &Seen::default(), NOW, NOW, None)
        .await
        .unwrap();
    assert!(!store.list_failed(&hello(), "404", NOW, None).await.unwrap());
    assert!(!store.fetch_failed(&fetch, REFUSED, NOW).await.unwrap());
    assert!(store.repos().await.unwrap().is_empty());
    assert!(store.attempts(1).await.unwrap().is_empty());

    // 足し直した後に、外す前の一覧が取り終わっても、1 日前から残っていることにしない。
    store.add_repo(&hello(), NOW + MINUTE).await.unwrap();
    store
        .listed(&due, &Seen::default(), NOW, NOW, None)
        .await
        .unwrap();
    let due = store.next_list(NOW + MINUTE).await.unwrap().unwrap();
    assert_eq!(due.listed_at, None);
}

#[tokio::test]
async fn a_renamed_repo_keeps_its_runs() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    store
        .record(&hello(), &[finished(1, 1, Conclusion::Success)], NOW)
        .await
        .unwrap();
    let names = async |store: &Store| -> Vec<String> {
        let repos = store.repos().await.unwrap();
        repos.iter().map(|repo| repo.name.to_string()).collect()
    };
    store
        .rename_repo(&hello(), &name("octo/world"))
        .await
        .unwrap();
    assert_eq!(names(&store).await, ["octo/world"]);

    // 新しい名も、もう足してあった。
    store.add_repo(&hello(), NOW + MINUTE).await.unwrap();
    store
        .record(&hello(), &[finished(2, 1, Conclusion::Success)], NOW)
        .await
        .unwrap();
    store
        .rename_repo(&name("octo/world"), &hello())
        .await
        .unwrap();
    assert_eq!(names(&store).await, ["octo/hello"]);
    assert_eq!(store.repos().await.unwrap()[0].recorded_since, Some(NOW));
    let mut runs = HashSet::new();
    for _ in 0..2 {
        let fetch = take(&store, NOW).await;
        assert_eq!(fetch.repo, hello());
        runs.insert(fetch.run_id);
        store
            .fetched_jobs(&fetch, &[job(fetch.run_id, Conclusion::Success)], true, NOW)
            .await
            .unwrap();
        assert_eq!(store.attempts(fetch.run_id).await.unwrap()[0].repo, hello());
    }
    assert_eq!(runs, HashSet::from([1, 2]));
    // 大文字と小文字だけの違いは、同じ repo。
    store
        .rename_repo(&hello(), &name("Octo/Hello"))
        .await
        .unwrap();
    assert_eq!(names(&store).await, ["octo/hello"]);
}

/// 残してある試みの、確かめた時刻と、job を聞いたか。
async fn seen(store: &Store, run_id: u64) -> (OffsetDateTime, bool) {
    let kept = store.attempts(run_id).await.unwrap().pop().unwrap();
    (kept.seen_at, kept.jobs_known)
}

#[tokio::test]
async fn knows_when_a_run_was_last_seen_and_whether_its_jobs_were_asked() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    let going = running(1, 1);
    store
        .record(&hello(), std::slice::from_ref(&going), NOW)
        .await
        .unwrap();
    assert_eq!(seen(&store, 1).await, (NOW, false));

    // 一覧が前と同じで、中身が届かなくても、まだ動いていると分かる。
    let later = NOW + 2 * MINUTE;
    let due = store.next_list(later).await.unwrap().unwrap();
    store
        .listed(&due, &on_list(&[1]), later, later, None)
        .await
        .unwrap();
    assert_eq!(seen(&store, 1).await, (later, false));

    // 走っている間に聞いた job は、終わった後の姿ではない。
    store.save(&hello(), &going, &[], later).await.unwrap();
    assert_eq!(seen(&store, 1).await, (later, true));
    let done = finished(1, 1, Conclusion::Success);
    store
        .record(&hello(), std::slice::from_ref(&done), later + MINUTE)
        .await
        .unwrap();
    assert_eq!(seen(&store, 1).await, (later + MINUTE, false));
    // job が 1 つも無いという答えでも、聞いたことになる。
    store
        .save(&hello(), &done, &[], later + 2 * MINUTE)
        .await
        .unwrap();
    assert!(seen(&store, 1).await.1);
}

#[tokio::test]
async fn only_what_the_list_tells_about_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir).await;
    // run 1 は、1 回目の終わりを取る前に流し直された。run 2 は、次の一覧では読めない形になった。
    let attempts = [running(1, 1), running(1, 2), running(2, 1)];
    store.record(&hello(), &attempts, NOW).await.unwrap();
    while let Some(fetch) = store.next_fetch(NOW).await.unwrap() {
        store.fetch_failed(&fetch, REFUSED, NOW).await.unwrap();
    }

    let later = NOW + 2 * MINUTE;
    let due = store.next_list(later).await.unwrap().unwrap();
    let on_list = Seen {
        runs: vec![1],
        unreadable: vec![2],
    };
    store
        .listed(&due, &on_list, later, later, None)
        .await
        .unwrap();
    let kept = store.attempts(1).await.unwrap();
    let seen_at: Vec<_> = kept.iter().map(|k| (k.attempt.number, k.seen_at)).collect();
    assert_eq!(seen_at, [(1, NOW), (2, later)]);
    assert_eq!(seen(&store, 2).await.0, NOW);
    // 読めない run を、番号で聞き直さない。
    assert!(
        next(&store, later)
            .await
            .is_none_or(|(_, run, ..)| run != 2)
    );
}
