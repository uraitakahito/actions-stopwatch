//! 一覧が続けて取れなかった数を、送った要求の記録（api_calls）の印から数える。
use std::path::Path;

use actions_stopwatch_core::pace::{WINDOWS, Window};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_store::{CallId, Listing, Seen, Store};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const NOW: OffsetDateTime = datetime!(2026-12-01 12:00 UTC);

fn hello() -> RepoName {
    "octo/hello".parse().unwrap()
}

async fn measuring(db: &Path) -> Store {
    let store = Store::open(db).await.unwrap();
    store.add_repo(&hello(), NOW).await.unwrap();
    store
}

async fn admit(store: &Store, now: OffsetDateTime) -> CallId {
    store.admit_call(now).await.unwrap().unwrap()
}

async fn fail(store: &Store, error: &str, now: OffsetDateTime) {
    let call = admit(store, now).await;
    let counted = store.list_failed(&hello(), error, now, Some(call)).await;
    assert!(counted.unwrap());
}

/// 一覧を取り終わる。印を付けられたかを返す。
async fn list(store: &Store, call: Option<CallId>, now: OffsetDateTime) -> bool {
    let due = store.next_list(now + Duration::DAY).await.unwrap().unwrap();
    store
        .listed(&due, &Seen::default(), now, now, call)
        .await
        .unwrap()
}

async fn listing(store: &Store) -> Listing {
    store.listings().await.unwrap().remove(0)
}

/// 続けて取れなかった数と、その訳。
async fn failures(store: &Store) -> (u32, Option<String>) {
    let listing = listing(store).await;
    (listing.failures, listing.error)
}

/// DB をじかに読む（store の外から、残った行を見る）。
async fn raw(db: &Path) -> SqlitePool {
    SqlitePool::connect_with(SqliteConnectOptions::new().filename(db))
        .await
        .unwrap()
}

/// api_calls の行の数（印の行・みな）。
async fn rows(db: &Path) -> (i64, i64) {
    let pool = raw(db).await;
    let marked = sqlx::query_scalar("select count(*) from api_calls where repo is not null")
        .fetch_one(&pool)
        .await
        .unwrap();
    let all = sqlx::query_scalar("select count(*) from api_calls")
        .fetch_one(&pool)
        .await
        .unwrap();
    pool.close().await;
    (marked, all)
}

#[tokio::test]
async fn failures_are_counted_from_the_marks_and_go_back_to_zero() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir.path().join("db")).await;
    assert_eq!(failures(&store).await, (0, None));
    // 1 度も取れていなくても、取れなかった回をみな数える。
    for (n, error) in [(1, "だめ"), (2, "404"), (3, "503")] {
        fail(&store, error, NOW).await;
        assert_eq!(failures(&store).await, (n, Some(error.to_owned())));
    }
    let call = admit(&store, NOW).await;
    assert!(list(&store, Some(call), NOW).await);
    assert_eq!(failures(&store).await, (0, None));
    // 取れた後の、取れなかった回だけを数える。
    fail(&store, "また", NOW).await;
    assert_eq!(failures(&store).await, (1, Some("また".to_owned())));
}

#[tokio::test]
async fn a_list_without_a_call_is_not_counted() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir.path().join("db")).await;
    fail(&store, "だめ", NOW).await;
    // 一覧の要求を送らずに落ちた。
    assert!(
        !store
            .list_failed(&hello(), "token", NOW, None)
            .await
            .unwrap()
    );
    assert_eq!(failures(&store).await, (1, Some("だめ".to_owned())));
    // 印を付ける要求が無ければ、取れても数は戻らない。
    assert!(!list(&store, None, NOW).await);
    assert_eq!(failures(&store).await.0, 1);
}

#[tokio::test]
async fn a_call_is_marked_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir.path().join("db")).await;
    let call = admit(&store, NOW).await;
    assert!(
        store
            .list_failed(&hello(), "だめ", NOW, Some(call))
            .await
            .unwrap()
    );
    assert!(
        !store
            .list_failed(&hello(), "だめ", NOW, Some(call))
            .await
            .unwrap()
    );
    assert!(!list(&store, Some(call), NOW).await);
    assert_eq!(failures(&store).await.0, 1);
}

#[tokio::test]
async fn the_wait_grows_with_the_counted_failures() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir.path().join("db")).await;
    for minutes in [1, 2, 4] {
        fail(&store, "だめ", NOW).await;
        let due = NOW + Duration::minutes(minutes);
        assert_eq!(store.next_list(due - Duration::SECOND).await.unwrap(), None);
        assert!(store.next_list(due).await.unwrap().is_some());
    }
    // 数えなかった回は、待ちを延ばさない（今の数 3 の待ちのまま）。
    assert!(
        !store
            .list_failed(&hello(), "token", NOW, None)
            .await
            .unwrap()
    );
    let due = NOW + Duration::minutes(8);
    assert_eq!(store.next_list(due - Duration::SECOND).await.unwrap(), None);
    assert!(store.next_list(due).await.unwrap().is_some());
}

#[tokio::test]
async fn marks_outlive_the_window_and_plain_calls_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let store = measuring(&db).await;
    let call = admit(&store, NOW).await;
    assert!(list(&store, Some(call), NOW).await);
    fail(&store, "だめ", NOW).await;
    admit(&store, NOW).await;
    assert_eq!(rows(&db).await, (2, 3));
    // いちばん長い窓（1 時間）より後に送ると、印の無い行だけが消える。
    admit(&store, NOW + Duration::hours(2)).await;
    assert_eq!(rows(&db).await, (2, 3));
    assert_eq!(failures(&store).await, (1, Some("だめ".to_owned())));
}

#[tokio::test]
async fn marks_older_than_a_week_before_the_last_list_are_removed() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let store = measuring(&db).await;
    // 1 日前の取れた回から見れば 7 日の内、今から見れば 7 日より古い。
    let old = NOW - Duration::days(7) - Duration::hours(12);
    let call = admit(&store, old).await;
    assert!(list(&store, Some(call), old).await);
    fail(&store, "古い", old).await;
    let recent = NOW - Duration::days(1);
    let call = admit(&store, recent).await;
    assert!(list(&store, Some(call), recent).await);
    fail(&store, "近い", recent).await;
    assert_eq!(rows(&db).await.0, 4);
    // 取れた時に、それより前で 7 日より古い印を消す。1 日前の取れた回とその後は残る。
    let call = admit(&store, NOW).await;
    assert!(list(&store, Some(call), NOW).await);
    assert_eq!(rows(&db).await.0, 3);
    assert_eq!(failures(&store).await, (0, None));
}

#[tokio::test]
async fn failures_after_the_last_list_are_kept_however_old() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let store = measuring(&db).await;
    let old = NOW - Duration::days(30);
    let call = admit(&store, old).await;
    assert!(list(&store, Some(call), old).await);
    for days in [20, 10, 1] {
        fail(&store, "だめ", NOW - Duration::days(days)).await;
    }
    admit(&store, NOW).await;
    assert_eq!(failures(&store).await.0, 3);
    assert_eq!(rows(&db).await.0, 4);
}

#[tokio::test]
async fn marks_outside_the_window_do_not_change_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let narrow = [Window {
        length: Duration::minutes(10),
        calls: 2,
    }; 4];
    assert_ne!(narrow, WINDOWS);
    let store = measuring(&dir.path().join("db")).await.with_windows(narrow);
    for n in 0..3 {
        let at = NOW - Duration::hours(3) + n * Duration::minutes(11);
        let call = admit(&store, at).await;
        let counted = store.list_failed(&hello(), "だめ", at, Some(call)).await;
        assert!(counted.unwrap());
    }
    // 窓の外の印の行は、窓の数えに入らない。
    admit(&store, NOW).await;
    admit(&store, NOW).await;
    // 窓の中の印の行は数える。
    let wait = store.admit_call(NOW).await.unwrap().unwrap_err();
    assert_eq!(wait.until, NOW + Duration::minutes(10));
    assert_eq!(failures(&store).await.0, 3);
}

#[tokio::test]
async fn a_removed_repo_leaves_its_calls_in_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let narrow = [Window {
        length: Duration::minutes(10),
        calls: 2,
    }; 4];
    let db = dir.path().join("db");
    let store = measuring(&db).await.with_windows(narrow);
    fail(&store, "だめ", NOW).await;
    fail(&store, "だめ", NOW).await;
    assert!(store.remove_repo(&hello()).await.unwrap());
    // 外しても、送った要求は窓に残る。
    store.admit_call(NOW).await.unwrap().unwrap_err();
    assert_eq!(rows(&db).await, (0, 2));
    // 足し直すと、0 から数える。
    store.add_repo(&hello(), NOW).await.unwrap();
    assert_eq!(failures(&store).await, (0, None));
}

#[tokio::test]
async fn a_renamed_repo_keeps_the_count_of_the_new_name() {
    let dir = tempfile::tempdir().unwrap();
    let store = measuring(&dir.path().join("db")).await;
    let world: RepoName = "octo/world".parse().unwrap();
    store.add_repo(&world, NOW).await.unwrap();
    fail(&store, "古い名", NOW).await;
    fail(&store, "古い名", NOW).await;
    let call = admit(&store, NOW).await;
    let counted = store.list_failed(&world, "新しい名", NOW, Some(call)).await;
    assert!(counted.unwrap());
    store.rename_repo(&hello(), &world).await.unwrap();
    let listings = store.listings().await.unwrap();
    assert_eq!(listings.len(), 1);
    assert_eq!(
        (listings[0].failures, listings[0].error.as_deref()),
        (1, Some("新しい名"))
    );
}

#[tokio::test]
async fn the_old_count_is_not_carried_over_by_the_migration() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    // 0004 までの移行を当てた DB に、前のバージョンが数と訳を書いていた。
    let before = dir.path().join("migrations");
    tokio::fs::create_dir(&before).await.unwrap();
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for file in [
        "0001_init.sql",
        "0002_api_calls.sql",
        "0003_fetch.sql",
        "0004_collector.sql",
    ] {
        tokio::fs::copy(here.join(file), before.join(file))
            .await
            .unwrap();
    }
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&db)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::migrate::Migrator::new(before.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    sqlx::query(
        "insert into repos(name, recorded_since, list_failures, list_error) values ('octo/hello', ?1, 2, 'だめ')",
    )
    .bind(NOW.unix_timestamp())
    .execute(&pool)
    .await
    .unwrap();
    let at = NOW.unix_timestamp() * 1000;
    for _ in 0..2 {
        sqlx::query("insert into api_calls(at) values (?1)")
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
    }
    pool.close().await;

    let narrow = [Window {
        length: Duration::minutes(10),
        calls: 3,
    }; 4];
    let store = Store::open(&db).await.unwrap().with_windows(narrow);
    assert_eq!(failures(&store).await, (0, None));
    // 前に送った要求は残り、窓の数えは前と同じ。
    admit(&store, NOW).await;
    store.admit_call(NOW).await.unwrap().unwrap_err();
}
