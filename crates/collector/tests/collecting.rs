//! 偽の GitHub から集める。時計は手で進める。

#[path = "../../github/tests/fake/mod.rs"]
mod fake;
#[path = "../../github/tests/fake/key.rs"]
mod fake_key;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard};

use actions_stopwatch_collector::{Collector, Config, Credentials, Step};
use actions_stopwatch_core::collector::{Reason, State};
use actions_stopwatch_core::pace::WINDOWS;
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::timing::Conclusion;
use actions_stopwatch_github::auth::Secret;
use actions_stopwatch_store::Store;
use fake::{Fake, Reply};
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const START: OffsetDateTime = datetime!(2026-12-01 12:00 UTC);
const MINUTE: Duration = Duration::MINUTE;

/// 試み 1 つ。job も 1 つ（番号は run の番号 × 10 ＋ 試みの番号）。
struct Try {
    started: OffsetDateTime,
    /// 終わり方と、終わった時刻。
    ended: Option<(&'static str, OffsetDateTime)>,
}

/// GitHub の側にある物。
struct Hub {
    name: &'static str,
    runs: HashMap<u64, Vec<Try>>,
    /// job に付いた注記。
    notes: HashMap<u64, &'static str>,
    /// この字を含む path には、この番号で断る。
    broken: Option<(&'static str, u16)>,
    /// この秒だけ待てと、何にも断る。
    retry_after: Option<u32>,
    /// この字を含む path の答えは、途中で切れる。
    cut: Option<&'static str>,
    /// この run とその job は、状態が空で読めない。
    odd: Option<u64>,
    /// 次の 1 回は、答えを待つ間に計算機がこれだけ眠る。
    asleep: Option<Duration>,
}

impl Hub {
    /// `at` に始まり、1 分で通った run。
    fn passed(&mut self, id: u64, at: OffsetDateTime) {
        self.attempt(id, at, Some("success"));
    }

    fn attempt(&mut self, id: u64, at: OffsetDateTime, conclusion: Option<&'static str>) {
        self.runs.entry(id).or_default().push(Try {
            started: at,
            ended: conclusion.map(|word| (word, at + MINUTE)),
        });
    }

    fn finish(&mut self, id: u64, at: OffsetDateTime) {
        self.runs.get_mut(&id).unwrap().last_mut().unwrap().ended = Some(("success", at));
    }

    /// 一覧では `created_at` は初めの試みの、`/attempts/{n}` ではその試みの始まり。
    fn run(&self, id: u64, number: usize, created: OffsetDateTime) -> Value {
        let attempt = &self.runs[&id][number - 1];
        json!({
            "id": id, "path": ".github/workflows/ci.yml", "run_number": id, "run_attempt": number,
            "event": "push", "head_branch": "main", "head_commit": {"message": "x"},
            "status": self.status(id, attempt),
            "conclusion": attempt.ended.map(|(word, _)| word),
            "html_url": "https://github.com/x", "repository": {"full_name": self.name},
            "created_at": text(created), "run_started_at": text(attempt.started),
            "updated_at": text(attempt.ended.map_or(attempt.started, |(_, at)| at)),
        })
    }

    fn status(&self, id: u64, attempt: &Try) -> Option<&'static str> {
        let word = attempt.ended.map_or("in_progress", |_| "completed");
        (self.odd != Some(id)).then_some(word)
    }

    fn job(&self, id: u64, number: usize) -> Value {
        let attempt = &self.runs[&id][number - 1];
        json!({
            "id": id * 10 + number as u64, "run_attempt": number, "name": "test",
            "status": self.status(id, attempt),
            "conclusion": attempt.ended.map(|(word, _)| word),
            "created_at": text(attempt.started), "started_at": text(attempt.started),
            "completed_at": attempt.ended.map(|(_, at)| text(at)),
        })
    }

    /// 新しい順の 1 ページ。
    fn page(&self, page: usize) -> Value {
        let mut ids: Vec<u64> = self.runs.keys().copied().collect();
        ids.sort_by_key(|id| std::cmp::Reverse((self.runs[id][0].started, *id)));
        let runs: Vec<Value> = ids
            .chunks(100)
            .nth(page - 1)
            .unwrap_or_default()
            .iter()
            .map(|id| self.run(*id, self.runs[id].len(), self.runs[id][0].started))
            .collect();
        json!({"total_count": ids.len(), "workflow_runs": runs})
    }

    fn answer(&self, request: &str) -> Reply {
        let path = request.split(' ').nth(1).unwrap();
        if let Some((part, status)) = self.broken
            && path.contains(part)
        {
            return Reply::new(status, "{}");
        }
        if let Some(wait) = self.retry_after {
            return Reply::new(429, "{}").header("retry-after", wait);
        }
        if self.cut.is_some_and(|part| path.contains(part)) {
            return Reply::new(200, r#"{"total_count":1}"#).cut();
        }
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let parts: Vec<&str> = path.split('/').skip(4).collect();
        let id = |text: &str| text.parse::<u64>().unwrap();
        let body = match parts[..] {
            ["actions", "runs"] => {
                let page = query.rsplit_once("page=").unwrap().1;
                self.page(page.parse().unwrap())
            }
            ["actions", "runs", run] => {
                let tries = &self.runs[&id(run)];
                self.run(id(run), tries.len(), tries[0].started)
            }
            ["actions", "runs", run, "attempts", n] => {
                let n = id(n) as usize;
                self.run(id(run), n, self.runs[&id(run)][n - 1].started)
            }
            ["actions", "runs", run, "attempts", n, "jobs"] => {
                json!({"total_count": 1, "jobs": [self.job(id(run), id(n) as usize)]})
            }
            ["check-runs", job, "annotations"] => {
                let notes = self.notes.get(&id(job)).into_iter();
                notes.map(|note| json!({"message": note})).collect()
            }
            _ => return Reply::new(404, "{}"),
        };
        let body = body.to_string();
        let mut hasher = DefaultHasher::new();
        body.hash(&mut hasher);
        let etag = format!("\"{:x}\"", hasher.finish());
        if request.contains(&format!("if-none-match: {etag}")) {
            return Reply::new(304, "");
        }
        Reply::new(200, body).header("etag", etag)
    }
}

fn text(at: OffsetDateTime) -> String {
    at.format(&Rfc3339).unwrap()
}

/// 偽の GitHub と、DB と、手で進める時計。
struct World {
    hub: Arc<Mutex<Hub>>,
    fake: Fake,
    now: Arc<Mutex<OffsetDateTime>>,
    dir: tempfile::TempDir,
    store: Store,
}

impl World {
    /// `octo/hello` を測り始めた所。
    async fn new() -> Self {
        let hub = Arc::new(Mutex::new(Hub {
            name: "octo/hello",
            runs: HashMap::new(),
            notes: HashMap::new(),
            broken: None,
            retry_after: None,
            cut: None,
            odd: None,
            asleep: None,
        }));
        let answering = hub.clone();
        let now = Arc::new(Mutex::new(START));
        let clock = now.clone();
        let fake = Fake::answering(move |request| {
            let mut hub = answering.lock().unwrap();
            if let Some(asleep) = hub.asleep.take() {
                *clock.lock().unwrap() += asleep;
            }
            hub.answer(request)
        })
        .await;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("a.db")).await.unwrap();
        store.add_repo(&hello(), START).await.unwrap();
        Self {
            hub,
            fake,
            now,
            dir,
            store,
        }
    }

    fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap()
    }

    fn now(&self) -> OffsetDateTime {
        *self.now.lock().unwrap()
    }

    fn set(&self, now: OffsetDateTime) {
        *self.now.lock().unwrap() = now;
    }

    /// 収集の状態の移り変わりを、古い順に。
    async fn states(&self) -> Vec<(State, Option<Reason>)> {
        let events = self.store.collector_events(None, 100).await.unwrap();
        let events = events.into_iter().rev();
        events.map(|e| (e.event.state, e.event.reason)).collect()
    }

    /// 起きたばかりの収集。
    fn collector(&self) -> Collector {
        self.collector_as(Credentials::Token(Secret::new("ghs_x")))
    }

    fn collector_as(&self, credentials: Credentials) -> Collector {
        self.collector_with(credentials, 2 * MINUTE)
    }

    /// 静かな repo の一覧を `idle` ごとに聞く収集（動いている repo は 2 分ごと）。
    fn collector_with(&self, credentials: Credentials, idle: Duration) -> Collector {
        let config = Config {
            db: self.dir.path().join("a.db"),
            credentials,
            windows: WINDOWS,
            interval: 2 * MINUTE,
            idle_interval: idle,
            github: self.fake.base.clone(),
        };
        let now = self.now.clone();
        Collector::new(
            config,
            self.store.clone(),
            Arc::new(move || *now.lock().unwrap()),
        )
    }

    /// `length` の間、動かす。
    async fn drive(&self, collector: &mut Collector, length: Duration) {
        let end = self.now() + length;
        while self.now() < end {
            match collector.step().await.unwrap() {
                Step::Moved => {}
                Step::Idle => self.set(self.now() + Duration::seconds(5)),
                Step::Wait(pause) => {
                    assert!(pause.until > self.now());
                    // `run` と同じく、長い待ちは 1 分ごとに見直す。
                    self.set(pause.until.min(self.now() + MINUTE));
                }
            }
        }
    }

    /// run の、残っている試みの番号と終わり方。終わった試みの job が、みな残っていることも見る。
    async fn kept(&self, run: u64) -> Vec<(u32, Option<Conclusion>)> {
        let kept = self.store.attempts(run).await.unwrap();
        for k in &kept {
            let jobs = usize::from(k.attempt.conclusion.is_some());
            assert_eq!(k.jobs.len(), jobs, "{k:?}");
        }
        kept.into_iter()
            .map(|k| (k.attempt.number, k.attempt.conclusion))
            .collect()
    }

    /// 一覧の回の印の付いた要求の数（`listed`・`failed`）。
    async fn marks(&self) -> (i64, i64) {
        let options =
            sqlx::sqlite::SqliteConnectOptions::new().filename(self.dir.path().join("a.db"));
        let pool = sqlx::SqlitePool::connect_with(options).await.unwrap();
        let count = |listing: &'static str| {
            sqlx::query_scalar(
                "select count(*) from api_calls where repo is not null and listing = ?1",
            )
            .bind(listing)
            .fetch_one(&pool)
        };
        let marks = (
            count("listed").await.unwrap(),
            count("failed").await.unwrap(),
        );
        pool.close().await;
        marks
    }

    /// 続けて取れなかった数と、その訳。
    async fn failures(&self) -> (u32, Option<String>) {
        let listing = self.store.listings().await.unwrap().remove(0);
        (listing.failures, listing.error)
    }

    /// 届いた要求のうち、path がこの字で終わる物の数。
    fn asked(&self, end: &str) -> usize {
        let paths = self.fake.paths();
        paths.iter().filter(|path| path.ends_with(end)).count()
    }
}

fn hello() -> RepoName {
    "octo/hello".parse().unwrap()
}

const PASSED: Option<Conclusion> = Some(Conclusion::Success);

#[tokio::test]
async fn keeps_every_attempt_made_while_it_was_not_looking() {
    let world = World::new().await;
    world.hub().attempt(1, START - 20 * MINUTE, Some("failure"));
    world.drive(&mut world.collector(), 5 * MINUTE).await;
    assert_eq!(world.kept(1).await, [(1, Some(Conclusion::Failure))]);

    // 止まっている間に 2 回流し直され、その後に別の run が並んだ。
    let at = world.now() + 30 * MINUTE;
    world.hub().attempt(1, at, Some("failure"));
    world.hub().attempt(1, at + 5 * MINUTE, Some("success"));
    world.hub().passed(2, at + 6 * MINUTE);
    world.set(at + 60 * MINUTE);
    world.drive(&mut world.collector(), 5 * MINUTE).await;
    let failed = Some(Conclusion::Failure);
    assert_eq!(world.kept(1).await, [(1, failed), (2, failed), (3, PASSED)]);
    assert_eq!(world.kept(2).await, [(1, PASSED)]);
}

#[tokio::test]
async fn keeps_more_than_a_page_of_runs_made_while_it_was_stopped() {
    let world = World::new().await;
    world.hub().passed(1, START - 20 * MINUTE);
    let mut collector = world.collector();
    world.drive(&mut collector, 5 * MINUTE).await;

    let at = world.now();
    for id in 2..=250 {
        world.hub().passed(id, at + Duration::seconds(id as i64));
    }
    world.set(at + 10 * MINUTE);
    // 一覧の 1 ページ目を読んだ所で落ちる。
    assert_eq!(collector.step().await.unwrap(), Step::Moved);
    assert_eq!(world.asked("&page=2"), 0);
    drop(collector);
    world.set(at + 12 * MINUTE);
    world.drive(&mut world.collector(), 40 * MINUTE).await;
    for id in 1..=250 {
        assert_eq!(world.kept(id).await, [(1, PASSED)], "run {id}");
    }
}

#[tokio::test]
async fn asks_by_number_for_a_run_that_left_the_list() {
    let world = World::new().await;
    world.hub().attempt(1, START, None);
    let mut collector = world.collector();
    world.drive(&mut collector, 5 * MINUTE).await;
    assert_eq!(world.kept(1).await, [(1, None)]);
    for id in 2..=150 {
        world.hub().passed(id, world.now());
    }
    world.drive(&mut collector, 25 * MINUTE).await;
    world.hub().finish(1, world.now());
    world.drive(&mut collector, 10 * MINUTE).await;
    assert_eq!(world.kept(1).await, [(1, PASSED)]);
    assert!(world.asked("/actions/runs/1") > 0);
}

#[tokio::test]
async fn sees_the_end_of_a_run_that_was_going_when_the_repo_was_added() {
    let world = World::new().await;
    world.hub().attempt(1, START - 20 * MINUTE, None);
    let mut collector = world.collector();
    world.drive(&mut collector, 5 * MINUTE).await;
    assert_eq!(world.kept(1).await, [(1, None)]);
    world.hub().finish(1, world.now());
    world.drive(&mut collector, 5 * MINUTE).await;
    assert_eq!(world.kept(1).await, [(1, PASSED)]);
}

#[tokio::test]
async fn an_unchanged_list_costs_one_call_without_a_body() {
    let world = World::new().await;
    world.hub().passed(1, START - 20 * MINUTE);
    world.hub().attempt(2, START - MINUTE, None);
    let mut collector = world.collector();
    world.drive(&mut collector, 30 * MINUTE).await;
    let heard = world.fake.heard();
    let lists = || heard.iter().filter(|r| r.contains("/actions/runs?"));
    assert!((14..=16).contains(&lists().count()));
    // 初めの 1 回のほかは、前と同じかを聞く。
    let asked = lists().filter(|r| r.contains("if-none-match")).count();
    assert_eq!(asked, lists().count() - 1);
    // 走っている run は一覧に見えているので、番号では聞かない。
    assert_eq!(world.asked("/actions/runs/2"), 0);
    assert_eq!(
        world.asked("/runs/1/attempts/1/jobs?per_page=100&page=1"),
        1
    );
}

#[tokio::test]
async fn a_rerun_of_an_older_run_is_found_by_the_hourly_review() {
    let world = World::new().await;
    world.hub().attempt(1, START - 60 * MINUTE, Some("failure"));
    for id in 2..=120 {
        world.hub().passed(id, START - 30 * MINUTE);
    }
    let mut collector = world.collector();
    world.drive(&mut collector, 30 * MINUTE).await;
    world.hub().passed(1, world.now());
    world.drive(&mut collector, 50 * MINUTE).await;
    let failed = Some(Conclusion::Failure);
    assert_eq!(world.kept(1).await, [(1, failed), (2, PASSED)]);
}

#[tokio::test]
async fn tells_a_time_limit_from_other_cancellations() {
    let world = World::new().await;
    {
        let mut hub = world.hub();
        for id in 1..=3 {
            hub.attempt(id, START - 20 * MINUTE, Some("cancelled"));
        }
        hub.notes.insert(
            11,
            "The job has exceeded the maximum execution time of 20m0s",
        );
        hub.notes.insert(21, "The run was canceled by @octo.");
    }
    world.drive(&mut world.collector(), 10 * MINUTE).await;
    for (id, hit) in [(1, true), (2, false), (3, false)] {
        assert_eq!(
            world.store.attempts(id).await.unwrap()[0].hit_time_limit,
            hit
        );
        assert_eq!(
            world.asked(&format!("/check-runs/{id}1/annotations?per_page=100")),
            1
        );
    }
}

#[tokio::test]
async fn follows_a_renamed_repo() {
    let world = World::new().await;
    world.hub().passed(1, START - 20 * MINUTE);
    let mut collector = world.collector();
    world.drive(&mut collector, 5 * MINUTE).await;
    world.hub().name = "octo/hi";
    world.hub().passed(2, world.now());
    world.drive(&mut collector, 5 * MINUTE).await;

    let repos = world.store.repos().await.unwrap();
    let names: Vec<String> = repos.iter().map(|r| r.name.to_string()).collect();
    assert_eq!(names, ["octo/hi"]);
    for id in [1, 2] {
        assert_eq!(world.kept(id).await, [(1, PASSED)]);
    }
}

#[tokio::test]
async fn a_removed_repo_does_not_come_back() {
    let world = World::new().await;
    for id in 1..=150 {
        world.hub().passed(id, START - 20 * MINUTE);
    }
    let mut collector = world.collector();
    // 一覧の途中。
    assert_eq!(collector.step().await.unwrap(), Step::Moved);
    world.store.remove_repo(&hello()).await.unwrap();
    world.drive(&mut collector, 10 * MINUTE).await;
    assert!(world.store.repos().await.unwrap().is_empty());
    assert!(world.store.attempts(1).await.unwrap().is_empty());
    assert_eq!(world.asked("/jobs?per_page=100&page=1"), 0);
}

#[tokio::test]
async fn recovers_by_itself_when_sign_in_works_again() {
    let world = World::new().await;
    world.hub().passed(1, START - 20 * MINUTE);
    world.hub().broken = Some(("/", 401));
    let mut collector = world.collector();
    world.drive(&mut collector, 60 * MINUTE).await;
    // 続くほど間を空け、10 分より長くは空けない。
    let calls = world.fake.heard().len();
    assert!((6..=12).contains(&calls), "{calls}");
    let running = (State::Running, None);
    let refused = (State::Waiting, Some(Reason::Unauthorized));
    assert_eq!(world.states().await, [running, refused]);

    world.hub().broken = None;
    world.drive(&mut collector, 15 * MINUTE).await;
    assert_eq!(world.kept(1).await, [(1, PASSED)]);
    assert_eq!(world.states().await, [running, refused, running]);
}

#[tokio::test]
async fn one_broken_run_does_not_hold_the_others() {
    let world = World::new().await;
    for id in 1..=3 {
        world.hub().passed(id, START - 20 * MINUTE);
    }
    world.hub().broken = Some(("/runs/2/", 404));
    let mut collector = world.collector();
    world.drive(&mut collector, 60 * MINUTE).await;
    for id in [1, 3] {
        assert_eq!(world.kept(id).await, [(1, PASSED)]);
    }
    // 在る物でも、しばらく「無い」と言われることがある。
    world.hub().broken = None;
    world.drive(&mut collector, 60 * MINUTE).await;
    assert_eq!(world.kept(2).await, [(1, PASSED)]);
}

#[tokio::test]
async fn an_answer_that_is_always_cut_does_not_hold_the_others() {
    let world = World::new().await;
    for id in 1..=3 {
        world.hub().passed(id, START - 20 * MINUTE);
    }
    // 先に聞くのは、新しい方。
    world.hub().cut = Some("/runs/3/");
    let mut collector = world.collector();
    world.drive(&mut collector, 60 * MINUTE).await;
    for id in [1, 2] {
        assert_eq!(world.kept(id).await, [(1, PASSED)]);
    }
    world.hub().cut = None;
    world.drive(&mut collector, 60 * MINUTE).await;
    assert_eq!(world.kept(3).await, [(1, PASSED)]);
}

#[tokio::test]
async fn skips_only_the_run_it_cannot_read() {
    let world = World::new().await;
    for id in 1..=101 {
        world.hub().passed(id, START - 20 * MINUTE);
    }
    // 2 ページ目に、この 1 件だけがある。
    world.hub().odd = Some(1);
    let mut collector = world.collector();
    world.drive(&mut collector, 30 * MINUTE).await;
    assert_eq!(world.kept(2).await, [(1, PASSED)]);
    assert!(world.store.attempts(1).await.unwrap().is_empty());
    // 2 ページ目も読めたことにする（誤りなら、すぐに何度も聞き直す）。
    assert_eq!(world.asked("/actions/runs?per_page=100&page=2"), 1);
}

#[tokio::test]
async fn asks_once_for_notes_it_may_not_read() {
    let world = World::new().await;
    world
        .hub()
        .attempt(1, START - 20 * MINUTE, Some("cancelled"));
    world.hub().broken = Some(("/check-runs/", 403));
    world.drive(&mut world.collector(), 60 * MINUTE).await;
    assert_eq!(world.asked("/check-runs/11/annotations?per_page=100"), 1);
    assert!(!world.store.attempts(1).await.unwrap()[0].hit_time_limit);
}

#[tokio::test]
async fn waits_while_github_is_out_of_reach() {
    let mut world = World::new().await;
    world.hub().passed(1, START - 20 * MINUTE);
    // 誰も聞いていない口。
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let real = std::mem::replace(
        &mut world.fake.base,
        format!("http://{}", closed.local_addr().unwrap()),
    );
    drop(closed);
    let mut collector = world.collector();
    world.drive(&mut collector, 4 * Duration::HOUR).await;
    assert!(world.store.attempts(1).await.unwrap().is_empty());
    let standing = world.store.collector(world.now()).await.unwrap().unwrap();
    assert_eq!(standing.event.reason, Some(Reason::GithubFailing));
    // 聞く番を待つ間も、送れるようになったとは言わない。
    let failing = (State::Waiting, Some(Reason::GithubFailing));
    assert_eq!(world.states().await, [(State::Running, None), failing]);

    world.fake.base = real;
    world.drive(&mut world.collector(), Duration::HOUR).await;
    assert_eq!(world.kept(1).await, [(1, PASSED)]);
}

#[tokio::test]
async fn says_until_when_it_waits_and_goes_on_by_itself() {
    let world = World::new().await;
    world.hub().passed(1, START - 20 * MINUTE);
    world.hub().retry_after = Some(300);
    let mut collector = world.collector();
    world.drive(&mut collector, 4 * MINUTE).await;
    let standing = world.store.collector(world.now()).await.unwrap().unwrap();
    assert_eq!(standing.event.state, State::Waiting);
    assert_eq!(standing.event.reason, Some(Reason::RetryAfter));
    assert_eq!(standing.event.resumes_at, Some(START + 5 * MINUTE));
    assert_eq!(world.fake.heard().len(), 1);

    world.hub().retry_after = None;
    world.drive(&mut collector, 5 * MINUTE).await;
    assert_eq!(world.kept(1).await, [(1, PASSED)]);
    let standing = world.store.collector(world.now()).await.unwrap().unwrap();
    assert_eq!(standing.event.state, State::Running);
    assert_eq!(standing.event.at, START + 5 * MINUTE);
}

#[tokio::test]
async fn does_not_go_over_the_windows() {
    let world = World::new().await;
    for id in 1..=90 {
        world.hub().passed(id, START - 20 * MINUTE);
    }
    let mut collector = world.collector();
    let mut sent = Vec::new();
    while world.now() < START + 10 * MINUTE {
        let before = world.fake.heard().len();
        match collector.step().await.unwrap() {
            Step::Moved => sent.extend(vec![world.now(); world.fake.heard().len() - before]),
            Step::Idle => world.set(world.now() + Duration::seconds(5)),
            Step::Wait(pause) => world.set(pause.until),
        }
    }
    assert!(sent.len() > 90);
    // 窓が少し空くのを待つだけなら、状態は変わらない。
    assert_eq!(world.states().await, [(State::Running, None)]);
    for window in WINDOWS {
        for at in &sent {
            let until = *at + window.length;
            let count = sent.iter().filter(|t| *t >= at && **t < until).count();
            assert!(count <= window.calls, "{window:?}: {count}");
        }
    }
}

#[tokio::test]
async fn sleeping_while_it_waits_for_an_answer_is_kept_in_order() {
    let world = World::new().await;
    let mut collector = world.collector();
    world.drive(&mut collector, MINUTE).await;
    world.set(START + 2 * MINUTE);
    world.hub().asleep = Some(Duration::HOUR);
    world.hub().retry_after = Some(1800);
    let step = collector.step().await.unwrap();
    assert!(matches!(step, Step::Wait(_)), "{step:?}");

    let lost = (State::Stopped, Some(Reason::HeartbeatLost));
    let running = (State::Running, None);
    let held = (State::Waiting, Some(Reason::RetryAfter));
    assert_eq!(world.states().await, [running, lost, running, held]);
    let events = world.store.collector_events(None, 10).await.unwrap();
    assert!(events.is_sorted_by(|newer, older| newer.event.at >= older.event.at));
}

#[tokio::test]
async fn a_token_github_could_not_give_is_not_a_sign_in_that_failed() {
    let world = World::new().await;
    let key_file = world.dir.path().join("app.pem");
    let pem = fake_key::pem(&["2048"]).await;
    tokio::fs::write(&key_file, pem).await.unwrap();
    for (status, reason) in [(503, Reason::GithubFailing), (404, Reason::Unauthorized)] {
        world.hub().broken = Some(("/app/", status));
        let key_file = key_file.clone();
        let mut collector = world.collector_as(Credentials::App { id: 42, key_file });
        world.drive(&mut collector, MINUTE).await;
        let last = world.states().await.pop();
        assert_eq!(last, Some((State::Waiting, Some(reason))), "{status}");
    }
}

#[tokio::test]
async fn a_list_of_many_pages_is_marked_once_on_its_last_call() {
    let world = World::new().await;
    for id in 1..=150 {
        world.hub().passed(id, START - Duration::seconds(id as i64));
    }
    let mut collector = world.collector();
    // 1 回目の一覧（2 ページ）を取り終えるまで。
    while world.asked("&page=2") == 0 {
        assert_ne!(collector.step().await.unwrap(), Step::Idle);
    }
    assert_eq!(world.marks().await, (1, 0));
    assert_eq!(world.failures().await, (0, None));
}

#[tokio::test]
async fn a_refused_second_page_is_marked_on_its_own_call() {
    let world = World::new().await;
    for id in 1..=150 {
        world.hub().passed(id, START - Duration::seconds(id as i64));
    }
    world.hub().broken = Some(("&page=2", 404));
    let mut collector = world.collector();
    while world.asked("&page=2") == 0 {
        collector.step().await.unwrap();
    }
    // 1 ページ目の要求には、取れた印も取れなかった印も付かない。
    assert_eq!(world.marks().await, (0, 1));
    let (failures, error) = world.failures().await;
    assert_eq!(failures, 1);
    // 訳は、断られた 2 ページ目の要求の物。
    let error = error.unwrap();
    assert!(error.contains("&page=2"), "{error}");

    world.hub().broken = None;
    world.drive(&mut collector, 10 * MINUTE).await;
    assert_eq!(world.failures().await, (0, None));
    assert_eq!(world.marks().await.1, 1);
}

#[tokio::test]
async fn an_unchanged_list_is_marked_as_listed() {
    let world = World::new().await;
    world.hub().passed(1, START - 20 * MINUTE);
    let mut collector = world.collector();
    world.drive(&mut collector, 30 * MINUTE).await;
    let lists = world
        .fake
        .heard()
        .iter()
        .filter(|r| r.contains("/actions/runs?"))
        .count();
    // 304 の回も、取れた回として 1 つずつ印が付く。
    assert_eq!(world.marks().await, (lists as i64, 0));
    assert_eq!(world.failures().await, (0, None));
}

#[tokio::test]
async fn lists_that_did_not_reach_github_are_counted_every_third_time() {
    let mut world = World::new().await;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    world.fake.base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let mut collector = world.collector();
    // 届かない回を 3 回まで。間は 1 分・2 分（全体の待ち）。
    for _ in 0..3 {
        assert!(matches!(collector.step().await.unwrap(), Step::Wait(_)));
        world.set(world.now() + 10 * MINUTE);
    }
    assert_eq!(world.failures().await.0, 1);
    assert_eq!(world.marks().await, (0, 1));
}

#[tokio::test]
async fn a_quiet_repo_is_listed_less_often_until_a_run_moves() {
    let world = World::new().await;
    world.hub().passed(1, START - 3 * Duration::HOUR);
    let mut collector = world.collector_with(Credentials::Token(Secret::new("ghs_x")), 15 * MINUTE);
    let lists = || world.asked("/actions/runs?per_page=100&page=1");
    world.drive(&mut collector, MINUTE).await;
    assert_eq!(lists(), 1);
    // 1 時間の内に動いた試みが無いので、次は 15 分後。
    world.drive(&mut collector, 13 * MINUTE).await;
    assert_eq!(lists(), 1);
    world.drive(&mut collector, 2 * MINUTE).await;
    assert_eq!(lists(), 2);

    // run が動くと、見つけた次から 2 分ごと。
    world.hub().passed(2, world.now());
    world.drive(&mut collector, 15 * MINUTE).await;
    assert_eq!(world.kept(2).await, [(1, PASSED)]);
    let found = lists();
    world.drive(&mut collector, 5 * MINUTE).await;
    assert_eq!(lists(), found + 2);
}
