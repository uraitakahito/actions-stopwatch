//! 測る repo の run・試み・job を、GitHub に聞いて DB に集める。
//!
//! 1 歩（[`Collector::step`]）で送る要求は 1 つ。順は、歩きかけの一覧 → 番の来た一覧 → 後で聞く物（試み・job・注記）。
//! 何を取り終えたかは DB にだけ残すので、いつ止めても、次に起きた時に続きから始まる。
//! GitHub の側の失敗では終わらず、間を空けて聞き直す。動いているか・待っているか（その訳）も、1 歩ごとに DB に残す。

mod config;

pub use config::{Config, Credentials};

use std::collections::HashMap;
use std::time::Duration as Sleep;

use actions_stopwatch_core::cancel::CancelReason;
use actions_stopwatch_core::collector::{Pause, Reason};
use actions_stopwatch_core::pace::{Window, backoff};
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{self, Job};
use actions_stopwatch_github::api::{Run, Unreadable};
use actions_stopwatch_github::client::{Answer, Client, Clock, Error, PER_PAGE};
use actions_stopwatch_store::{self as store, CallId, DueList, Failure, Fetch, Kind, Seen, Store};
use time::{Duration, OffsetDateTime};

/// 一覧に出るのが遅れた run を落とさないよう、前に聞き始めた時より、これだけ前まで見る。
const OVERLAP: Duration = Duration::minutes(10);
/// 流し直した run は、一覧では初めに作られた所に並ぶ。起きた時と 1 時間に 1 度は、ここまで遡って見る。
const REVIEW_EVERY: Duration = Duration::hours(1);
const REVIEW_BACK: Duration = Duration::days(1);
/// この間に試みが動いた repo は、一覧を `interval` ごとに聞く。ほかは `idle_interval` ごと。
const ACTIVE_FOR: Duration = Duration::hours(1);
/// 終わっていない試みで動いているとみなすのは、始まりからこの間だけ（終わりが届かないまま残った試みで、
/// 静かな repo を聞き続けない）。
const OPEN_FOR: Duration = Duration::days(1);
/// 届かない・認証が通らない間の、聞き直しの間の上限。
const LONGEST_HOLD: Duration = Duration::minutes(10);
/// 同じ物でこれだけ続けて届かなければ、その物のせいかもしれないので、後ろに回す。
const STUCK: u32 = 3;
/// することが無い時に、DB を見直す間（足された repo に気づくまでの長さ）。
const LOOK_AGAIN: Duration = Duration::seconds(5);
/// 寝過ごさないよう、長い待ちも、これごとに時計を見直す。
const LONGEST_SLEEP: Duration = Duration::minutes(1);
/// App 自身として聞く path の頭。token を取る時だけ使う。
const APP_ITSELF: &str = "/app/";

/// [`Collector::step`] の結び。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 1 つ進んだ。続けて呼ぶ。
    Moved,
    /// 今は、することが無い。
    Idle,
    /// この時刻まで、何も送れない。
    Wait(Pause),
}

/// 歩きかけの一覧。
struct Walk {
    due: DueList,
    started: OffsetDateTime,
    /// ここより前に作られた run が出たら、終わる。
    since: OffsetDateTime,
    /// 遡って見る回か。
    review: bool,
    page: u32,
    seen: Seen,
    first: FirstPage,
}

/// 一覧の 1 ページ目。次に変わっていなければ、応答に中身が無いので、載っていた run を覚えておく。
#[derive(Clone, Default)]
struct FirstPage {
    etag: Option<String>,
    runs: Seen,
}

#[derive(Default)]
struct Known {
    first: FirstPage,
    reviewed_at: Option<OffsetDateTime>,
    /// 前に一覧を取り終えた時、動いていたか。
    active: bool,
}

pub struct Collector {
    config: Config,
    store: Store,
    clock: Clock,
    /// 認証が通らなければ捨て、鍵の file から作り直す。
    client: Option<Client>,
    known: HashMap<RepoName, Known>,
    walk: Option<Walk>,
    /// 今の一覧の試み（1 ページ）で送った一覧の要求。送らずに落ちた試みでは `None`。試みごとに入れ直し、
    /// 待ちを越えて持ち越さない。
    list_call: Option<CallId>,
    reading: Option<Reading>,
    /// 物ごとの、続けて届かなかった数。ほかの物が取れても 0 に戻さない。
    stuck: HashMap<Target, u32>,
    /// 続けて、届かないか認証の通らなかった数。
    failures: u32,
    hold: Option<Pause>,
    /// 起きたことを、もう残したか。
    started: bool,
}

/// 読みかけの job。ページの途中で待ちになっても、続きから読む。
struct Reading {
    fetch: Fetch,
    page: u32,
    jobs: Vec<Job>,
    /// 読めない形だった job の数。
    unreadable: usize,
}

/// 聞いていた物。
#[derive(Clone, PartialEq, Eq, Hash)]
enum Target {
    List(RepoName),
    Fetch(Fetch),
}

impl Collector {
    pub fn new(config: Config, store: Store, clock: Clock) -> Self {
        Self {
            store: store.with_windows(config.windows),
            config,
            clock,
            client: None,
            known: HashMap::new(),
            walk: None,
            list_call: None,
            reading: None,
            stuck: HashMap::new(),
            failures: 0,
            hold: None,
            started: false,
        }
    }

    /// 止められるまで集め続ける。DB が読み書きできなければ、誤りで終わる。
    pub async fn run(mut self) -> Result<(), store::Error> {
        loop {
            let wait = match self.step().await {
                Ok(Step::Moved) => continue,
                Ok(Step::Idle) => LOOK_AGAIN,
                Ok(Step::Wait(pause)) => pause.until - (self.clock)(),
                Err(e) if e.is_busy() => Duration::SECOND,
                Err(e) => return Err(e),
            };
            let wait = wait.clamp(Duration::milliseconds(100), LONGEST_SLEEP);
            tokio::time::sleep(Sleep::try_from(wait).unwrap_or_default()).await;
        }
    }

    /// 要求を 1 つまで送り、答えと、収集の状態を残す。
    pub async fn step(&mut self) -> Result<Step, store::Error> {
        if !self.started {
            self.store.collector_started((self.clock)()).await?;
            self.started = true;
        }
        let step = self.advance().await?;
        let now = (self.clock)();
        // 答えを待つ間に計算機が眠っていたら、状態より先に、止まっていた間を残す。
        self.store.collector_beat(now).await?;
        match step {
            // 聞く番の物が無いだけでは、また送れるようになったとは言えない。
            Step::Idle if self.failures > 0 => {}
            Step::Moved | Step::Idle => self.store.collector_resumed(now).await?,
            Step::Wait(pause) if pause.is_short(now) => {}
            Step::Wait(pause) => self.store.collector_held(pause, now).await?,
        }
        Ok(step)
    }

    async fn advance(&mut self) -> Result<Step, store::Error> {
        let now = (self.clock)();
        // 時計が戻されていれば、置いた待ちは長すぎる。
        if let Some(pause) = self.hold
            && now < pause.until
            && pause.until <= now + LONGEST_HOLD
        {
            return Ok(Step::Wait(pause));
        }
        self.hold = None;

        if self.walk.is_none()
            && let Some(due) = self.store.next_list(now).await?
        {
            self.walk = Some(self.start(due, now));
        }
        let (target, result) = if let Some(walk) = self.walk.take() {
            let target = Target::List(walk.due.repo.clone());
            (target, self.list(walk).await)
        } else if let Some(fetch) = self.store.next_fetch(now).await? {
            let result = self.fetch(&fetch).await;
            (Target::Fetch(fetch), result)
        } else {
            return Ok(Step::Idle);
        };
        match result {
            Ok(()) => {
                self.failures = 0;
                self.stuck.remove(&target);
                Ok(Step::Moved)
            }
            Err(e) => self.failed(target, e).await,
        }
    }

    fn start(&mut self, due: DueList, now: OffsetDateTime) -> Walk {
        if !self.known.contains_key(&due.repo) {
            self.warn_of_the_lists();
        }
        let known = match due.listed_at {
            Some(_) => self.known.entry(due.repo.clone()).or_default(),
            // 初めてか、外して足し直した repo。前に覚えた物は使えない。
            None => {
                let known = self.known.entry(due.repo.clone()).or_default();
                *known = Known::default();
                known
            }
        };
        let review = known
            .reviewed_at
            .is_none_or(|at| now < at || now >= at + REVIEW_EVERY);
        let since = match due.listed_at {
            Some(at) if review => (at - OVERLAP).min(now - REVIEW_BACK),
            Some(at) => at.min(now) - OVERLAP,
            None => due.record_from,
        };
        Walk {
            due,
            started: now,
            since,
            review,
            page: 1,
            seen: Seen::default(),
            first: if review {
                FirstPage::default()
            } else {
                known.first.clone()
            },
        }
    }

    /// 一覧を 1 ページ聞く。
    async fn list(&mut self, mut walk: Walk) -> Result<(), Error> {
        let repo = walk.due.repo.clone();
        // 2 ページ目からは、1 ページ目の物を次の回のために持ったまま聞く。
        let etag = match walk.page {
            1 => walk.first.etag.take(),
            _ => None,
        };
        let (answer, call) = match self.client().await {
            Ok(client) => {
                client.take_call();
                let answer = client.runs(&repo, walk.page, etag.as_deref()).await;
                (answer, client.take_call())
            }
            Err(e) => (Err(e), None),
        };
        self.list_call = call;
        let (page, new_etag) = match answer {
            Ok(Answer::New { value, etag }) => (value, etag),
            Ok(Answer::Unchanged) => {
                walk.first.etag = etag;
                walk.seen.clone_from(&walk.first.runs);
                return self.listed(walk).await;
            }
            Err(e) => {
                // 途中から続ける。repo のせいで取れない時は、failed が捨てる。
                if walk.page == 1 {
                    walk.first.etag = etag;
                }
                self.walk = Some(walk);
                return Err(e);
            }
        };
        let count = page.count();
        skipped(&format!("{repo} の run"), &page.unreadable);
        let runs = page.read;
        if let Some(name) = moved(&repo, &runs) {
            tracing::info!("{repo} の名が {name} に変わった");
            self.known.remove(&repo);
            return self
                .store
                .rename_repo(&repo, &name)
                .await
                .map_err(Error::Store);
        }
        let seen = Seen {
            runs: runs.iter().map(|run| run.id).collect(),
            unreadable: page.unreadable.iter().filter_map(|run| run.id).collect(),
        };
        if walk.page == 1 {
            walk.first = FirstPage {
                etag: new_etag,
                runs: seen.clone(),
            };
        }
        walk.seen.runs.extend(seen.runs);
        walk.seen.unreadable.extend(seen.unreadable);
        let last = count < PER_PAGE || runs.iter().any(|run| run.created_at < walk.since);
        let attempts: Vec<Attempt> = runs
            .into_iter()
            .filter(|run| run.run_started_at >= walk.due.record_from)
            .map(Attempt::from)
            .collect();
        let now = (self.clock)();
        if let Err(e) = self.store.record(&repo, &attempts, now).await {
            // 残せなかったページから、聞き直す。
            walk.first.etag = None;
            self.walk = Some(walk);
            return Err(Error::Store(e));
        }
        if last {
            return self.listed(walk).await;
        }
        walk.page += 1;
        self.walk = Some(walk);
        Ok(())
    }

    /// 一覧を終わりまで見た。取れた印は、今の試みの要求に付ける。次に聞くのは、repo が動いていれば
    /// `interval` 後、静かなら `idle_interval` 後。動いたかは DB で見る（一覧が変わらなかった回は、
    /// 答えに run が無いため）。
    async fn listed(&mut self, walk: Walk) -> Result<(), Error> {
        let now = (self.clock)();
        let active = self
            .store
            .active(&walk.due.repo, now - ACTIVE_FOR, now - OPEN_FOR)
            .await
            .map_err(Error::Store)?;
        let every = if active {
            self.config.interval
        } else {
            self.config.idle_interval
        };
        let next = now + every;
        let call = self.list_call.take();
        let marked = self
            .store
            .listed(&walk.due, &walk.seen, walk.started, next, call)
            .await
            .map_err(Error::Store)?;
        if !marked {
            tracing::warn!(
                "{} の一覧は取れたが、取れた印を付ける要求の記録が無い（続けて取れなかった数は戻らない）",
                walk.due.repo
            );
        }
        let known = self.known.entry(walk.due.repo).or_default();
        known.first = walk.first;
        known.active = active;
        if walk.review {
            known.reviewed_at = Some(walk.started);
        }
        Ok(())
    }

    /// 後で聞く物を 1 つ聞く（job は 1 ページずつ）。
    async fn fetch(&mut self, fetch: &Fetch) -> Result<(), Error> {
        let Fetch {
            repo,
            run_id,
            number,
            job,
            ..
        } = fetch;
        match fetch.kind {
            Kind::Run | Kind::Attempt => {
                let client = self.client().await?;
                let run = match fetch.kind {
                    Kind::Run => client.run(repo, *run_id).await?,
                    _ => client.run_attempt(repo, *run_id, *number).await?,
                };
                let now = (self.clock)();
                self.store.fetched_attempt(fetch, &run.into(), now).await
            }
            Kind::Jobs => {
                let mut reading = match self.reading.take() {
                    Some(reading) if reading.fetch == *fetch => reading,
                    _ => Reading {
                        fetch: fetch.clone(),
                        page: 1,
                        jobs: Vec::new(),
                        unreadable: 0,
                    },
                };
                let client = self.client().await?;
                let next = match client.job_page(repo, *run_id, *number, reading.page).await {
                    Ok(next) => next,
                    Err(e) => {
                        self.reading = Some(reading);
                        return Err(e);
                    }
                };
                let last = next.jobs.count() < PER_PAGE;
                skipped(
                    &format!("{repo} の run {run_id} の job"),
                    &next.jobs.unreadable,
                );
                reading.unreadable += next.jobs.unreadable.len();
                for job in next.jobs.read.into_iter().map(timing::Job::from) {
                    // 聞いている間に job が増えると、同じ job が次のページにも出る。
                    if reading.jobs.iter().all(|seen| seen.id != job.id) {
                        reading.jobs.push(job);
                    }
                }
                if !last && reading.jobs.len() + reading.unreadable < next.total_count {
                    reading.page += 1;
                    self.reading = Some(reading);
                    return Ok(());
                }
                let now = (self.clock)();
                let whole = reading.unreadable == 0;
                self.store
                    .fetched_jobs(fetch, &reading.jobs, whole, now)
                    .await
            }
            Kind::Annotations => {
                let notes = match self.client().await?.annotations(repo, *job).await {
                    // 読む権限が無い。聞き直しても変わらないので、見分けられない物とする。
                    Err(Error::Rejected { status, path, .. })
                        if status.as_u16() == 403 && !path.starts_with(APP_ITSELF) =>
                    {
                        tracing::warn!("job {job} の注記を読む権限が無い（Checks の読み取り）");
                        Vec::new()
                    }
                    notes => notes?,
                };
                let messages = notes.iter().filter_map(|note| note.message.as_deref());
                let reason = CancelReason::from_messages(messages);
                if reason == CancelReason::Unclear {
                    tracing::warn!(
                        "{repo} の run {run_id} の job {job} が取り消された訳を、見分けられない"
                    );
                }
                let now = (self.clock)();
                self.store.fetched_cancel_reason(fetch, reason, now).await
            }
        }
        .map_err(Error::Store)
    }

    /// 取れなかった時に、何を待つかを決める。
    async fn failed(&mut self, target: Target, e: Error) -> Result<Step, store::Error> {
        let now = (self.clock)();
        let refused = match e {
            Error::Store(e) => return Err(e),
            Error::Waiting(wait) => {
                if wait.until > now + LONGEST_SLEEP {
                    tracing::info!("{}", Error::Waiting(wait));
                }
                return Ok(Step::Wait(wait.into()));
            }
            Error::Transport(_) | Error::TimedOut => {
                let pause = self.hold(now, &e, Reason::GithubFailing);
                let stuck = self.stuck.entry(target.clone()).or_default();
                *stuck += 1;
                if stuck.is_multiple_of(STUCK) {
                    self.put_off(target, &e, false, now).await?;
                }
                return Ok(Step::Wait(pause));
            }
            Error::BadKey(_)
            | Error::NotInstalled
            | Error::MalformedToken
            | Error::NotReadOnly(_) => {
                self.client = None;
                return Ok(Step::Wait(self.hold(now, &e, Reason::Unauthorized)));
            }
            // token を取れなかった。聞いていた物のせいではない。
            Error::Rejected {
                status, ref path, ..
            } if path.starts_with(APP_ITSELF) => {
                self.client = None;
                let reason = if status.is_server_error() {
                    Reason::GithubFailing
                } else {
                    Reason::Unauthorized
                };
                return Ok(Step::Wait(self.hold(now, &e, reason)));
            }
            Error::Rejected { status, .. } => match status.as_u16() {
                401 => {
                    self.client = None;
                    return Ok(Step::Wait(self.hold(now, &e, Reason::Unauthorized)));
                }
                status => status < 500,
            },
            // OutsideAccount は probe の check_owner からだけ来る（収集では、組織の repo は 404 の字で訳を出す）。
            Error::Malformed { .. } | Error::OutsideAccount { .. } => true,
        };
        // GitHub は答えた。だめなのは、この 1 件だけ。
        self.failures = 0;
        self.put_off(target, &e, refused, now).await?;
        Ok(Step::Moved)
    }

    /// 全体を、続くほど長く待たせる。
    fn hold(&mut self, now: OffsetDateTime, e: &Error, reason: Reason) -> Pause {
        let until = now + backoff(self.failures).min(LONGEST_HOLD);
        self.failures = self.failures.saturating_add(1);
        tracing::warn!("{e}（{until} に聞き直す）");
        let pause = Pause {
            until,
            reason,
            window: None,
        };
        self.hold = Some(pause);
        pause
    }

    /// 聞いていた物だけを、後に回す。
    async fn put_off(
        &mut self,
        target: Target,
        e: &Error,
        refused: bool,
        now: OffsetDateTime,
    ) -> Result<(), store::Error> {
        let error = e.to_string();
        match target {
            Target::List(repo) => {
                tracing::warn!("{repo} の一覧が取れない: {error}");
                self.walk = None;
                let call = self.list_call.take();
                let counted = self.store.list_failed(&repo, &error, now, call).await?;
                if !counted {
                    tracing::warn!(
                        "{repo} の一覧の要求を送っていないので、取れなかった数に入れない"
                    );
                }
                Ok(())
            }
            Target::Fetch(fetch) => {
                self.reading = None;
                let failure = Failure {
                    error: &error,
                    refused,
                };
                let gave_up = self.store.fetch_failed(&fetch, failure, now).await?;
                let end = if gave_up { "（あきらめた）" } else { "" };
                tracing::warn!("{error}{end}");
                Ok(())
            }
        }
    }

    /// 一覧だけで、どれかの窓の半分を越えるなら、知らせる。残りで job を聞くので、run の多い日に
    /// 追いつかなくなる。前に動いていた repo と、これから聞く repo は動いている、として見積もる。
    fn warn_of_the_lists(&self) {
        let busy = self.known.values().filter(|known| known.active).count() + 1;
        let idle = self.known.len() + 1 - busy;
        if let Some((lists, window)) = crowded(&self.config, busy, idle) {
            tracing::warn!(
                "一覧だけで 1 時間に {lists} 回ほど聞き、{} 秒の窓（{} 回）の半分を越える。\
                 ACTIONS_STOPWATCH_INTERVAL・ACTIONS_STOPWATCH_IDLE_INTERVAL を長くするか、ACTIONS_STOPWATCH_CALLS を上げる",
                window.length.whole_seconds(),
                window.calls
            );
        }
    }

    async fn client(&mut self) -> Result<&mut Client, Error> {
        let client = match self.client.take() {
            Some(client) => client,
            None => Client::at(&self.config.github)
                .paced(self.store.clone(), self.clock.clone())
                .authenticated(self.config.credentials.auth().await?),
        };
        Ok(self.client.insert(client))
    }
}

/// 動いている repo `busy` と静かな repo `idle` の一覧で、1 時間に聞く数と、その数が半分を越える窓のうち、
/// いちばん越えている窓。
fn crowded(config: &Config, busy: usize, idle: usize) -> Option<(i64, Window)> {
    let per_hour = |count: usize, every: Duration| {
        count as i64 * Duration::HOUR.whole_seconds() / every.whole_seconds().max(1)
    };
    let lists = per_hour(busy, config.interval) + per_hour(idle, config.idle_interval);
    let hour = Duration::HOUR.whole_seconds();
    // 窓の半分に対する一覧の割合（lists × 長さ ÷ 数）で比べる。割らずに、掛けて比べる。
    let load = |window: &Window| lists * window.length.whole_seconds();
    config
        .windows
        .into_iter()
        .filter(|window| load(window) * 2 > window.calls as i64 * hour)
        .max_by(|a, b| (load(a) * b.calls as i64).cmp(&(load(b) * a.calls as i64)))
        .map(|window| (lists, window))
}

/// 読めずに飛ばした物を、記録に残す。
fn skipped(what: &str, unreadable: &[Unreadable]) {
    if let Some(Unreadable { id, error }) = unreadable.first() {
        let count = unreadable.len();
        let id = id.map_or_else(|| "番号も読めない".to_owned(), |id| format!("{id} など"));
        tracing::warn!("{what}を {count} 件、読めずに飛ばした（{id}）: {error}");
    }
}

/// 名の変わった repo なら、新しい名（GitHub は、古い名で聞いても答える）。
fn moved(repo: &RepoName, runs: &[Run]) -> Option<RepoName> {
    let name = &runs.first()?.repository.as_ref()?.full_name;
    let same = name.eq_ignore_ascii_case(&repo.to_string());
    (!same).then(|| name.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use actions_stopwatch_core::pace::WINDOWS;
    use actions_stopwatch_github::auth::Secret;

    fn config(windows: [Window; 4]) -> Config {
        Config {
            db: "db".into(),
            credentials: config::Credentials::Token(Secret::new("ghs_x")),
            windows,
            interval: Duration::minutes(2),
            idle_interval: Duration::minutes(15),
            github: String::new(),
        }
    }

    #[test]
    fn warns_when_the_lists_take_half_of_a_window() {
        let config = config(WINDOWS);
        // 動いている 17 と静かな 44 で 686 回。どの窓の半分にも届かない。
        assert_eq!(crowded(&config, 17, 44), None);
        // 全て動いていれば 1830 回で、4 つの窓の半分を全て越える。いちばん越えるのは 1 時間の窓（2000 回）。
        let (lists, window) = crowded(&config, 61, 0).unwrap();
        assert_eq!((lists, window.length), (1830, Duration::HOUR));

        // 0.4.0 の窓では、2 分ごとの 9 repo（270 回）で 1 時間の窓（500 回）の半分を越える。
        let mut small = WINDOWS;
        for (window, calls) in small.iter_mut().zip([5, 20, 120, 500]) {
            window.calls = calls;
        }
        let config = Config {
            windows: small,
            ..config
        };
        assert_eq!(crowded(&config, 8, 0), None);
        let (lists, window) = crowded(&config, 9, 0).unwrap();
        assert_eq!((lists, window.length), (270, Duration::HOUR));
    }
}
