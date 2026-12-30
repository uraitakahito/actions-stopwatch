//! `repo`・`runs`・`status` を、本物の server に頼んで見る。DB と port は試験ごとに新しい。
use actions_stopwatch_cli::{Cli, Outcome, run};
use actions_stopwatch_core::collector::{Pause, Reason};
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{Conclusion, Status};
use actions_stopwatch_server::app;
use actions_stopwatch_store::Store;
use clap::Parser;
use time::macros::datetime;
use time::{Duration, OffsetDateTime, UtcOffset};
use tokio::net::TcpListener;

struct Server {
    url: String,
    store: Store,
    _dir: tempfile::TempDir,
}

impl Server {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).await.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = app(store.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self {
            url,
            store,
            _dir: dir,
        }
    }

    async fn run(&self, args: &[&str]) -> Outcome {
        ask(&self.url, args).await
    }
}

async fn ask(url: &str, args: &[&str]) -> Outcome {
    let api = ["--api", url];
    let args = ["actions-stopwatch"].iter().chain(args).chain(&api);
    let now = datetime!(2026-12-17 00:10 UTC);
    run(Cli::parse_from(args), now, UtcOffset::UTC).await
}

fn attempt(run_id: u64, status: Status, conclusion: Option<Conclusion>) -> Attempt {
    Attempt {
        run_id,
        number: 2,
        run_number: run_id,
        workflow: ".github/workflows/ci.yml".into(),
        event: "push".into(),
        branch: Some("ma\u{1b}in".into()),
        commit_title: None,
        status,
        conclusion,
        url: "https://github.com/octo/hello/actions/runs/1".into(),
        started_at: datetime!(2026-12-17 00:00 UTC),
        updated_at: datetime!(2026-12-17 00:01:30 UTC),
    }
}

#[tokio::test]
async fn a_repo_is_added_listed_and_removed_with_its_runs() {
    let server = Server::start().await;
    let none = server.run(&["repo", "list"]).await;
    assert_eq!(none.shown, "repo が無い（repo add で足す）\n");

    let added = server.run(&["repo", "add", "octo/hello"]).await;
    assert!(added.shown.starts_with("octo/hello  "), "{added:?}");
    assert!(added.shown.ends_with(" から測っている\n"), "{added:?}");
    assert_eq!(server.run(&["repo", "list"]).await, added);

    let unsure = server.run(&["repo", "remove", "octo/hello"]).await;
    let error = unsure.error.unwrap();
    assert!(error.contains("octo/hello") && error.contains("--yes"));
    assert_eq!(server.run(&["repo", "list"]).await, added);

    let remove = ["repo", "remove", "octo/hello", "--yes"];
    let removed = server.run(&remove).await;
    assert_eq!(removed.shown, "octo/hello を外し、記録も消した\n");
    assert_eq!(server.run(&["repo", "list"]).await, none);
    let again = server.run(&remove).await;
    assert_eq!(again.error.unwrap(), "記録の無い repo: octo/hello");
}

#[tokio::test]
async fn kept_runs_are_listed_newest_first() {
    let server = Server::start().await;
    assert_eq!(server.run(&["runs"]).await.shown, "run が無い\n");
    let repo = "octo/hello".parse().unwrap();
    for attempt in [
        attempt(1, Status::Completed, Some(Conclusion::Failure)),
        attempt(2, Status::InProgress, None),
    ] {
        let seen = datetime!(2026-12-17 00:08 UTC);
        server.store.save(&repo, &attempt, &[], seen).await.unwrap();
    }
    let going = "octo/hello  ci.yml #2 試み 2  動いている  12-17 00:00:00 から  8:00  （push・ma\u{fffd}in）\n";
    let failed =
        "octo/hello  ci.yml #1 試み 2  落ちた  12-17 00:00:00 から  1:30  （push・ma\u{fffd}in）\n";
    let all = server.run(&["runs", "--repo", "octo/hello"]).await;
    assert_eq!(all.shown, format!("{going}{failed}"));
    assert_eq!(server.run(&["runs", "--limit", "1"]).await.shown, going);
    assert_eq!(server.run(&["runs", "-L", "1"]).await.shown, going);
    let other = server.run(&["runs", "--repo", "octo/other"]).await;
    assert_eq!(other.error.unwrap(), "記録の無い repo: octo/other");
}

#[tokio::test]
async fn status_tells_how_the_collector_is_doing() {
    let server = Server::start().await;
    let never = server.run(&["status"]).await;
    assert_eq!(
        never.shown,
        "収集は止まっている（まだ 1 度も起きていない）\n"
    );

    let now = OffsetDateTime::now_utc();
    let repo = "octo/hello".parse().unwrap();
    server.store.add_repo(&repo, now).await.unwrap();
    server.store.collector_started(now).await.unwrap();
    let running = server.run(&["status"]).await.shown;
    let lines: Vec<_> = running.lines().collect();
    assert!(lines[0].starts_with("収集は動いている  "), "{running}");
    assert_eq!(lines[1..], ["octo/hello  一覧はまだ取れていない"]);

    let pause = Pause {
        until: now + Duration::minutes(20),
        reason: Reason::CallLimit,
        window: Some(Duration::minutes(10)),
    };
    server.store.collector_held(pause, now).await.unwrap();
    let call = server.store.admit_call(now).await.unwrap().unwrap();
    let counted = server
        .store
        .list_failed(&repo, "だめ\u{1b}", now, Some(call));
    assert!(counted.await.unwrap());
    let waiting = server.run(&["status"]).await.shown;
    assert!(
        waiting.starts_with("収集は待っている（10 分に送る回数を使い切った）  ")
            && waiting.contains(" に続ける  最後に動いたのは "),
        "{waiting}"
    );
    assert!(
        waiting.contains(
            "\nocto/hello  一覧はまだ取れていない  続けて 1 回取れなかった: だめ\u{fffd}（次は "
        ),
        "{waiting}"
    );

    server.store.collector_signalled(now).await.unwrap();
    let stopped = server.run(&["status"]).await.shown;
    assert!(
        stopped.starts_with("収集は止まっている（止められた）  "),
        "{stopped}"
    );
}

#[tokio::test]
async fn an_unreachable_server_is_named() {
    // 取ってすぐ放した port には、誰も居ない。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let error = ask(&url, &["runs"]).await.error.unwrap();
    assert!(
        error.contains(&url) && error.contains("届かない"),
        "{error}"
    );
    assert!(
        error.contains("refused") && !error.contains("DispatchFailure"),
        "{error}"
    );
    let error = ask("https://example.test", &["runs"]).await.error.unwrap();
    assert_eq!(error, "API の URL は http:// で始める");
}

// 時計を止めてあるので、待つ長さは実際には過ぎない。
#[tokio::test(start_paused = true)]
async fn a_server_that_does_not_answer_may_have_done_it() {
    // つながるが、誰も読まない。
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let remove = ["repo", "remove", "octo/hello", "--yes"];
    let error = ask(&url, &remove).await.error.unwrap();
    assert!(
        error.contains("答えない") && error.contains("repo list"),
        "{error}"
    );
}
