//! 定義のとおりに答えるか。DB は試験ごとに新しい file。
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{Conclusion, Job, Status, Step};
use actions_stopwatch_server::{BODY_LIMIT, app};
use actions_stopwatch_store::Store;
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use tower::ServiceExt;

/// 走っている物は今まで続くと見るので、過ぎた日にする。
const START: OffsetDateTime = datetime!(2026-12-01 00:00 UTC);

struct App {
    router: Router,
    store: Store,
    _dir: tempfile::TempDir,
}

struct Reply {
    status: StatusCode,
    error: Option<String>,
    body: Value,
}

impl App {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).await.unwrap();
        Self {
            router: app(store.clone()),
            store,
            _dir: dir,
        }
    }

    async fn ask(&self, request: Request<Body>) -> Reply {
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        let error = response.headers().get("x-amzn-errortype");
        let error = error.map(|v| v.to_str().unwrap().to_owned());
        let body = response.into_body().collect().await.unwrap().to_bytes();
        Reply {
            status,
            error,
            body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        }
    }

    async fn send(&self, method: &str, uri: &str) -> Reply {
        self.ask(request(method, uri).body(Body::empty()).unwrap())
            .await
    }

    /// 通るはずの GET。
    async fn get(&self, uri: &str) -> Value {
        let reply = self.send("GET", uri).await;
        assert_eq!(reply.status, StatusCode::OK, "{uri}: {}", reply.body);
        reply.body
    }

    async fn save(&self, attempt: &Attempt, jobs: &[Job]) {
        self.store.save(&repo(), attempt, jobs).await.unwrap();
    }
}

fn request(method: &str, uri: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "127.0.0.1:8809")
}

fn repo() -> RepoName {
    "octo/hello".parse().unwrap()
}

/// START から `seconds` 秒後の、API の時刻。
fn at(seconds: i64) -> String {
    let at = START + Duration::seconds(seconds);
    let (hour, minute, second) = at.to_hms();
    format!("{}T{hour:02}:{minute:02}:{second:02}Z", at.date())
}

fn attempt(run_id: u64, number: u32, started_at: OffsetDateTime) -> Attempt {
    Attempt {
        run_id,
        number,
        run_number: 7,
        workflow: ".github/workflows/ci.yml".into(),
        event: "push".into(),
        branch: Some("main".into()),
        commit_title: None,
        status: Status::Completed,
        conclusion: Some(Conclusion::Success),
        url: format!("https://github.com/octo/hello/actions/runs/{run_id}"),
        started_at,
        updated_at: started_at + Duration::minutes(5),
    }
}

/// 10 秒待って 60 秒動いた job。
fn job(id: u64, attempt: &Attempt) -> Job {
    let started_at = attempt.started_at + Duration::seconds(10);
    let completed_at = Some(started_at + Duration::seconds(60));
    Job {
        id,
        name: "test".into(),
        attempt: attempt.number,
        status: Status::Completed,
        conclusion: Some(Conclusion::Success),
        created_at: attempt.started_at,
        started_at: Some(started_at),
        completed_at,
        runner: Some("GitHub Actions 1".into()),
        steps: vec![Step {
            number: 1,
            name: "build".into(),
            status: Status::Completed,
            conclusion: Some(Conclusion::Success),
            started_at: Some(started_at),
            completed_at,
        }],
    }
}

#[tokio::test]
async fn health_tells_the_version() {
    let app = App::start().await;
    let body = app.get("/healthz").await;
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn repos_are_added_listed_and_removed() {
    let app = App::start().await;
    let added = app.send("PUT", "/api/repos/octo/hello").await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    assert!(added.body["repo"]["recordedSince"].is_string());
    let again = app.send("PUT", "/api/repos/Octo/Hello").await;
    assert_eq!(again.body, added.body);
    let listed = app.get("/api/repos").await;
    assert_eq!(listed, json!({ "repos": [added.body["repo"]] }));
    let removed = app.send("DELETE", "/api/repos/octo/hello").await;
    assert_eq!(removed.status, StatusCode::OK);
    let again = app.send("DELETE", "/api/repos/octo/hello").await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert_eq!(again.error.as_deref(), Some("NotFound"));
    // 定義の形は通るが、名に使えない。
    let dots = app.send("PUT", "/api/repos/octo/..").await;
    assert_eq!(dots.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_run_is_shown_with_waiting_and_running_apart() {
    let app = App::start().await;
    let first = attempt(9, 1, START);
    let second = attempt(9, 2, START + Duration::hours(1));
    app.save(&first, &[job(1, &first)]).await;
    // 2 つ目の試みに並ぶ、1 つ目から引き継がれた job。
    let carried = Job {
        id: 2,
        attempt: 2,
        created_at: second.started_at,
        ..job(1, &first)
    };
    app.save(&second, &[carried, job(3, &second)]).await;

    let body = app.get("/api/runs/9").await;
    let attempts = body["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 2);
    let waiting = json!({ "start": at(0), "end": at(10) });
    let running = json!({ "start": at(10), "end": at(70) });
    assert_eq!(attempts[0]["waiting"], json!([waiting]));
    assert_eq!(attempts[0]["running"], json!([running]));
    assert_eq!(attempts[0]["endedAt"], at(70));
    let test = &attempts[0]["jobs"][0];
    assert_eq!((&test["waiting"], &test["running"]), (&waiting, &running));
    assert_eq!(test["steps"][0]["running"], running);
    let carried = &attempts[1]["jobs"][0];
    assert_eq!(carried["carriedOver"], true);
    assert!(carried["running"].is_null());
    assert!(carried["steps"][0]["running"].is_null());

    let missing = app.send("GET", "/api/runs/10").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn what_is_still_going_has_no_end() {
    let app = App::start().await;
    let unfinished = Attempt {
        status: Status::InProgress,
        conclusion: None,
        ..attempt(9, 1, START)
    };
    let done = job(1, &unfinished);
    let going = Job {
        status: Status::InProgress,
        conclusion: None,
        created_at: START + Duration::seconds(290),
        started_at: Some(START + Duration::seconds(300)),
        completed_at: None,
        steps: Vec::new(),
        ..job(2, &unfinished)
    };
    app.save(&unfinished, &[done, going]).await;
    let uri = format!("/api/run-timelines?from={}&to={}", at(3600), at(7200));
    let body = app.get(&uri).await;
    let timeline = &body["timelines"][0];
    assert!(timeline["endedAt"].is_null());
    assert_eq!(
        timeline["running"],
        json!([{ "start": at(10), "end": at(70) }, { "start": at(300) }])
    );
}

/// 手元の時計が GitHub より遅れていると、終わった job の終わりが今より後になる。
#[tokio::test]
async fn a_finished_job_is_closed_even_when_the_clock_is_behind() {
    let app = App::start().await;
    let start = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap() + Duration::minutes(10);
    let unfinished = Attempt {
        status: Status::InProgress,
        conclusion: None,
        ..attempt(9, 1, start)
    };
    app.save(&unfinished, &[job(1, &unfinished)]).await;
    let body = app.get("/api/runs/9").await;
    let run = &body["attempts"][0];
    assert!(run["endedAt"].is_null());
    assert!(run["running"][0]["end"].is_string(), "{run}");
    let job = &run["jobs"][0];
    assert!(job["running"]["end"].is_string(), "{job}");
    assert!(job["steps"][0]["running"]["end"].is_string(), "{job}");
}

#[tokio::test]
async fn a_period_returns_the_runs_that_cross_its_edges() {
    let app = App::start().await;
    // 1 つの run の長さは 70 秒。
    for (id, start) in [(1, 0), (2, 3550), (3, 3600), (4, 7190), (5, 7200)] {
        let attempt = attempt(id, 1, START + Duration::seconds(start));
        app.save(&attempt, &[job(id, &attempt)]).await;
    }
    let period = format!("/api/run-timelines?from={}&to={}", at(3600), at(7200));
    let ids = |body: &Value| -> Vec<i64> {
        let list = body["timelines"].as_array().unwrap();
        list.iter().map(|t| t["runId"].as_i64().unwrap()).collect()
    };
    let whole = app.get(&period).await;
    assert_eq!(ids(&whole), [2, 3, 4]);
    assert!(whole["nextToken"].is_null());

    let first = app.get(&format!("{period}&maxResults=2")).await;
    assert_eq!(ids(&first), [2, 3]);
    let token = first["nextToken"].as_str().unwrap();
    let rest = app
        .get(&format!("{period}&maxResults=2&nextToken={token}"))
        .await;
    assert_eq!(ids(&rest), [4]);
    assert!(rest["nextToken"].is_null());
}

#[tokio::test]
async fn runs_are_listed_from_the_newest() {
    let app = App::start().await;
    for (id, start) in [(1, 0), (2, 60), (3, 120)] {
        app.save(&attempt(id, 1, START + Duration::seconds(start)), &[])
            .await;
    }
    let first = app.get("/api/runs?repo=octo/hello&maxResults=2").await;
    let token = first["nextToken"].as_str().unwrap();
    let rest = app
        .get(&format!("/api/runs?maxResults=2&nextToken={token}"))
        .await;
    let ids: Vec<_> = [&first, &rest]
        .iter()
        .flat_map(|body| body["attempts"].as_array().unwrap())
        .map(|a| a["runId"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [3, 2, 1]);
}

#[tokio::test]
async fn bad_questions_are_refused_with_a_reason() {
    let app = App::start().await;
    let (from, to) = (at(0), at(60));
    for (uri, status) in [
        (format!("/api/run-timelines?from={to}&to={from}"), 400),
        (format!("/api/run-timelines?from={from}"), 400),
        (
            format!("/api/run-timelines?from={from}&to={to}&repo=octo/none"),
            404,
        ),
        ("/api/runs?nextToken=1.2".to_owned(), 400),
        ("/api/runs?nextToken=1.2.3.4".to_owned(), 400),
        ("/api/runs?nextToken=99999999999999999.2.3".to_owned(), 400),
        ("/api/runs?maxResults=0".to_owned(), 400),
        ("/api/runs?maxResults=1001".to_owned(), 400),
        ("/api/runs?repo=octo/none".to_owned(), 404),
        ("/api/nothing".to_owned(), 404),
    ] {
        let reply = app.send("GET", &uri).await;
        assert_eq!(reply.status, status, "{uri}: {}", reply.body);
        assert!(reply.error.is_some(), "{uri}");
    }
}

#[tokio::test]
async fn only_this_machine_is_served() {
    let app = App::start().await;
    for (host, status) in [("localhost", 200), ("evil.example:8809", 403)] {
        let health = Request::builder()
            .uri("/healthz")
            .header("host", host)
            .body(Body::empty())
            .unwrap();
        assert_eq!(app.ask(health).await.status, status, "{host}");
    }
    let from_a_page = request("PUT", "/api/repos/octo/hello")
        .header("origin", "http://127.0.0.1:8809")
        .body(Body::empty())
        .unwrap();
    let reply = app.ask(from_a_page).await;
    assert_eq!(reply.error.as_deref(), Some("Forbidden"));
    assert!(app.store.repos().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_large_body_is_refused() {
    let app = App::start().await;
    let large = request("PUT", "/api/repos/octo/hello")
        .body(Body::from(vec![b' '; BODY_LIMIT + 1]))
        .unwrap();
    let reply = app.ask(large).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(reply.error.as_deref(), Some("PayloadTooLarge"));
}
