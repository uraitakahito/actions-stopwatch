//! 測る repo の run・試み・job を、GitHub に聞いて DB に集める。
//!
//! 1 歩（[`Collector::step`]）で送る要求は 1 つ。順は、歩きかけの一覧 → 番の来た一覧 → 後で聞く物（試み・job・注記）。
//! 何を取り終えたかは DB にだけ残すので、いつ止めても、次に起きた時に続きから始まる。
//! GitHub の側の失敗では終わらず、間を空けて聞き直す。

mod config;

pub use config::{Config, Credentials};

use std::collections::HashMap;
use std::time::Duration as Sleep;

use actions_stopwatch_core::cancel::CancelReason;
use actions_stopwatch_core::pace::backoff;
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{self, Job};
use actions_stopwatch_github::api::Run;
use actions_stopwatch_github::client::{Answer, Client, Clock, Error, PER_PAGE};
use actions_stopwatch_store::{self as store, DueList, Fetch, Kind, Store};
use time::{Duration, OffsetDateTime};

/// 一覧に出るのが遅れた run を落とさないよう、前に聞き始めた時より、これだけ前まで見る。
const OVERLAP: Duration = Duration::minutes(10);
/// 流し直した run は、一覧では初めに作られた所に並ぶ。起きた時と 1 時間に 1 度は、ここまで遡って見る。
const REVIEW_EVERY: Duration = Duration::hours(1);
const REVIEW_BACK: Duration = Duration::days(1);
/// 届かない・認証が通らない間の、聞き直しの間の上限。
const LONGEST_HOLD: Duration = Duration::minutes(10);
/// 同じ物でこれだけ続けて届かなければ、その物のせいかもしれないので、後ろに回す。
const STUCK: u32 = 3;
/// することが無い時に、DB を見直す間（足された repo に気づくまでの長さ）。
const LOOK_AGAIN: Duration = Duration::seconds(5);
/// 寝過ごさないよう、長い待ちも、これごとに時計を見直す。
const LONGEST_SLEEP: Duration = Duration::minutes(1);

/// [`Collector::step`] の結び。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 1 つ進んだ。続けて呼ぶ。
    Moved,
    /// 今は、することが無い。
    Idle,
    /// この時刻まで、何も送れない。
    Wait(OffsetDateTime),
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
    seen: Vec<u64>,
    first: FirstPage,
}

/// 一覧の 1 ページ目。次に変わっていなければ、応答に中身が無いので、載っていた run を覚えておく。
#[derive(Clone, Default)]
struct FirstPage {
    etag: Option<String>,
    runs: Vec<u64>,
}

#[derive(Default)]
struct Known {
    first: FirstPage,
    reviewed_at: Option<OffsetDateTime>,
}

pub struct Collector {
    config: Config,
    store: Store,
    clock: Clock,
    /// 認証が通らなければ捨て、鍵の file から作り直す。
    client: Option<Client>,
    known: HashMap<RepoName, Known>,
    walk: Option<Walk>,
    /// 読みかけの job。ページの途中で待ちになっても、続きから読む。
    jobs: Option<(Fetch, u32, Vec<Job>)>,
    /// 続けて、届かないか認証の通らなかった数。
    failures: u32,
    hold: Option<OffsetDateTime>,
}

/// 聞いていた物。
#[derive(Clone)]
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
            jobs: None,
            failures: 0,
            hold: None,
        }
    }

    /// 止められるまで集め続ける。DB が読み書きできなければ、誤りで終わる。
    pub async fn run(mut self) -> Result<(), store::Error> {
        loop {
            let wait = match self.step().await {
                Ok(Step::Moved) => continue,
                Ok(Step::Idle) => LOOK_AGAIN,
                Ok(Step::Wait(until)) => until - (self.clock)(),
                Err(e) if e.is_busy() => Duration::SECOND,
                Err(e) => return Err(e),
            };
            let wait = wait.clamp(Duration::milliseconds(100), LONGEST_SLEEP);
            tokio::time::sleep(Sleep::try_from(wait).unwrap_or_default()).await;
        }
    }

    /// 要求を 1 つまで送り、答えを残す。
    pub async fn step(&mut self) -> Result<Step, store::Error> {
        let now = (self.clock)();
        // 時計が戻されていれば、置いた待ちは長すぎる。
        if let Some(until) = self.hold
            && now < until
            && until <= now + LONGEST_HOLD
        {
            return Ok(Step::Wait(until));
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
                Ok(Step::Moved)
            }
            Err(e) => self.failed(target, e).await,
        }
    }

    fn start(&mut self, due: DueList, now: OffsetDateTime) -> Walk {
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
            seen: Vec::new(),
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
        let answer = match self.client().await {
            Ok(client) => client.runs(&repo, walk.page, etag.as_deref()).await,
            Err(e) => Err(e),
        };
        let (runs, new_etag) = match answer {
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
        if let Some(name) = moved(&repo, &runs) {
            tracing::info!("{repo} の名が {name} に変わった");
            self.known.remove(&repo);
            return self
                .store
                .rename_repo(&repo, &name)
                .await
                .map_err(Error::Store);
        }
        let ids = runs.iter().map(|run| run.id);
        if walk.page == 1 {
            walk.first = FirstPage {
                etag: new_etag,
                runs: ids.clone().collect(),
            };
        }
        walk.seen.extend(ids);
        let last = runs.len() < PER_PAGE || runs.iter().any(|run| run.created_at < walk.since);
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

    /// 一覧を終わりまで見た。
    async fn listed(&mut self, walk: Walk) -> Result<(), Error> {
        let next = (self.clock)() + self.config.interval;
        self.store
            .listed(&walk.due, &walk.seen, walk.started, next)
            .await
            .map_err(Error::Store)?;
        let known = self.known.entry(walk.due.repo).or_default();
        known.first = walk.first;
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
                let (page, mut jobs) = match self.jobs.take() {
                    Some((reading, page, jobs)) if reading == *fetch => (page, jobs),
                    _ => (1, Vec::new()),
                };
                let client = self.client().await?;
                let next = match client.job_page(repo, *run_id, *number, page).await {
                    Ok(next) => next,
                    Err(e) => {
                        self.jobs = Some((fetch.clone(), page, jobs));
                        return Err(e);
                    }
                };
                let last = next.jobs.len() < PER_PAGE;
                for job in next.jobs.into_iter().map(timing::Job::from) {
                    // 聞いている間に job が増えると、同じ job が次のページにも出る。
                    if jobs.iter().all(|seen| seen.id != job.id) {
                        jobs.push(job);
                    }
                }
                if !last && jobs.len() < next.total_count {
                    self.jobs = Some((fetch.clone(), page + 1, jobs));
                    return Ok(());
                }
                let now = (self.clock)();
                self.store.fetched_jobs(fetch, &jobs, now).await
            }
            Kind::Annotations => {
                let notes = self.client().await?.annotations(repo, *job).await?;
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
        let limit = match e {
            Error::Store(e) => return Err(e),
            Error::Waiting(wait) => {
                if wait.until > now + LONGEST_SLEEP {
                    tracing::info!("{}", Error::Waiting(wait));
                }
                return Ok(Step::Wait(wait.until));
            }
            Error::Transport(_) | Error::TimedOut => {
                let until = self.hold(now, &e);
                if self.failures.is_multiple_of(STUCK) {
                    self.put_off(target, &e, None, now).await?;
                }
                return Ok(Step::Wait(until));
            }
            Error::BadKey(_) | Error::NotInstalled | Error::MalformedToken => {
                self.client = None;
                return Ok(Step::Wait(self.hold(now, &e)));
            }
            Error::Rejected { status, .. } => match status.as_u16() {
                401 => {
                    self.client = None;
                    return Ok(Step::Wait(self.hold(now, &e)));
                }
                404 | 410 => Some(3),
                500.. => None,
                _ => Some(8),
            },
            Error::Malformed { .. } => Some(8),
        };
        // GitHub は答えた。だめなのは、この 1 件だけ。
        self.failures = 0;
        self.put_off(target, &e, limit, now).await?;
        Ok(Step::Moved)
    }

    /// 全体を、続くほど長く待たせる。
    fn hold(&mut self, now: OffsetDateTime, e: &Error) -> OffsetDateTime {
        let until = now + backoff(self.failures).min(LONGEST_HOLD);
        self.failures = self.failures.saturating_add(1);
        self.hold = Some(until);
        tracing::warn!("{e}（{until} に聞き直す）");
        until
    }

    /// 聞いていた物だけを、後に回す。
    async fn put_off(
        &mut self,
        target: Target,
        e: &Error,
        limit: Option<u32>,
        now: OffsetDateTime,
    ) -> Result<(), store::Error> {
        let error = e.to_string();
        match target {
            Target::List(repo) => {
                tracing::warn!("{repo} の一覧が取れない: {error}");
                self.walk = None;
                self.store.list_failed(&repo, &error, now).await
            }
            Target::Fetch(fetch) => {
                self.jobs = None;
                let gave_up = self.store.fetch_failed(&fetch, &error, limit, now).await?;
                let end = if gave_up { "（あきらめた）" } else { "" };
                tracing::warn!("{error}{end}");
                Ok(())
            }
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

/// 名の変わった repo なら、新しい名（GitHub は、古い名で聞いても答える）。
fn moved(repo: &RepoName, runs: &[Run]) -> Option<RepoName> {
    let name = &runs.first()?.repository.as_ref()?.full_name;
    let same = name.eq_ignore_ascii_case(&repo.to_string());
    (!same).then(|| name.parse().ok()).flatten()
}
