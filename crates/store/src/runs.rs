//! 残した run を読む。

use std::collections::HashMap;

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{Job, Step};
use sqlx::sqlite::{Sqlite, SqliteRow};
use sqlx::{QueryBuilder, Row, SqliteConnection};
use time::OffsetDateTime;

use crate::{Error, Store, attempt, instant, job, maybe_instant, repo_name, seconds, step};

/// 残してある試み。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub repo: RepoName,
    pub attempt: Attempt,
    /// 試みの終わり。終わっていなければ `None`。
    pub ended_at: Option<OffsetDateTime>,
    /// GitHub から最後に受け取った時刻。終わっていない試みは、この時までは動いていたと分かっている。
    pub seen_at: OffsetDateTime,
    /// 今の姿になってから、job を聞いたか。
    pub jobs_known: bool,
    /// 時間の上限で切れた job がある。GitHub の終わり方は「取り消し」だが、落ちて終わった物。
    pub hit_time_limit: bool,
    pub jobs: Vec<Job>,
}

/// 並びの中の、試みの場所。ページの続きは、前のページの最後の試みの場所から始める。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub started_at: OffsetDateTime,
    pub run_id: u64,
    pub number: u32,
}

impl Kept {
    pub fn place(&self) -> Place {
        Place {
            started_at: self.attempt.started_at,
            run_id: self.attempt.run_id,
            number: self.attempt.number,
        }
    }
}

const SELECT: &str = "select attempts.*, repos.name as repo_name,
     exists(select 1 from jobs where jobs.run_id = attempts.run_id and jobs.attempt = attempts.number
       and cancel_reason = 'time_limit') as hit_time_limit
   from attempts join repos on repos.id = attempts.repo where ";

impl Store {
    /// run の試みをみな、番号の順に。job と step も付ける。
    pub async fn attempts(&self, run_id: u64) -> Result<Vec<Kept>, Error> {
        // いくつもの表を、同じ時の中身で読む。
        let mut tx = self.pool.begin().await?;
        let mut query = QueryBuilder::new(SELECT);
        query
            .push("run_id = ")
            .push_bind(run_id.cast_signed())
            .push(" order by number");
        let mut attempts = fetch(&mut tx, query).await?;
        for kept in &mut attempts {
            let steps = steps(&mut tx, &kept.attempt).await?;
            kept.jobs = jobs(&mut tx, &kept.attempt, steps).await?;
        }
        Ok(attempts)
    }

    /// 試みを、始まりの新しい順に `limit` まで。job は付けない。
    pub async fn latest(
        &self,
        repo: Option<&RepoName>,
        after: Option<Place>,
        limit: u32,
    ) -> Result<Vec<Kept>, Error> {
        let mut query = QueryBuilder::new(SELECT);
        query.push("true");
        only(&mut query, repo);
        follow(&mut query, "<", after);
        query
            .push(" order by started_at desc, run_id desc, number desc limit ")
            .push_bind(limit);
        let mut db = self.pool.acquire().await?;
        Ok(fetch(&mut db, query).await?)
    }

    /// 期間（`from` 以後、`to` より前）に重なる試みを、始まりの順に `limit` まで。job も付ける（step は付けない）。
    ///
    /// 終わっていない試みは、今も続いている物として見る。
    pub async fn overlapping(
        &self,
        from: OffsetDateTime,
        to: OffsetDateTime,
        repo: Option<&RepoName>,
        after: Option<Place>,
        limit: u32,
    ) -> Result<Vec<Kept>, Error> {
        let mut tx = self.pool.begin().await?;
        let mut query = QueryBuilder::new(SELECT);
        // 最後の or は、長さ 0 の試みのため（終わりが `from` ちょうどでも、始まりが期間の中なら入る）。
        query
            .push("started_at < ")
            .push_bind(seconds_up(to))
            .push(" and (ended_at is null or ended_at > ")
            .push_bind(seconds(from))
            .push(" or started_at >= ")
            .push_bind(seconds_up(from))
            .push(")");
        only(&mut query, repo);
        follow(&mut query, ">", after);
        query
            .push(" order by started_at, run_id, number limit ")
            .push_bind(limit);
        let mut attempts = fetch(&mut tx, query).await?;
        for kept in &mut attempts {
            kept.jobs = jobs(&mut tx, &kept.attempt, HashMap::new()).await?;
        }
        Ok(attempts)
    }
}

fn only(query: &mut QueryBuilder<Sqlite>, repo: Option<&RepoName>) {
    if let Some(repo) = repo {
        query.push(" and repos.name = ").push_bind(repo.to_string());
    }
}

fn follow(query: &mut QueryBuilder<Sqlite>, side: &str, after: Option<Place>) {
    if let Some(place) = after {
        query
            .push(" and (started_at, run_id, number) ")
            .push(side)
            .push(" (")
            .push_bind(seconds(place.started_at))
            .push(", ")
            .push_bind(place.run_id.cast_signed())
            .push(", ")
            .push_bind(place.number)
            .push(")");
    }
}

async fn fetch(
    db: &mut SqliteConnection,
    mut query: QueryBuilder<Sqlite>,
) -> Result<Vec<Kept>, sqlx::Error> {
    let rows = query.build().fetch_all(db).await?;
    rows.iter().map(kept).collect()
}

async fn jobs(
    db: &mut SqliteConnection,
    attempt: &Attempt,
    mut steps: HashMap<i64, Vec<Step>>,
) -> Result<Vec<Job>, sqlx::Error> {
    let rows = sqlx::query("select * from jobs where run_id = ?1 and attempt = ?2 order by id")
        .bind(attempt.run_id.cast_signed())
        .bind(attempt.number)
        .fetch_all(db)
        .await?;
    rows.iter()
        .map(|row| job(row, steps.remove(&row.try_get("id")?).unwrap_or_default()))
        .collect()
}

/// job の id ごとの step。
async fn steps(
    db: &mut SqliteConnection,
    attempt: &Attempt,
) -> Result<HashMap<i64, Vec<Step>>, sqlx::Error> {
    let mut steps: HashMap<i64, Vec<Step>> = HashMap::new();
    for row in sqlx::query("select * from steps where run_id = ?1 and attempt = ?2 order by number")
        .bind(attempt.run_id.cast_signed())
        .bind(attempt.number)
        .fetch_all(db)
        .await?
    {
        steps
            .entry(row.try_get("job")?)
            .or_default()
            .push(step(&row)?);
    }
    Ok(steps)
}

fn kept(row: &SqliteRow) -> Result<Kept, sqlx::Error> {
    Ok(Kept {
        repo: repo_name(row.try_get("repo_name")?)?,
        attempt: attempt(row)?,
        ended_at: maybe_instant(row, "ended_at")?,
        seen_at: instant(row, "seen_at")?,
        jobs_known: row.try_get("jobs_known")?,
        hit_time_limit: row.try_get("hit_time_limit")?,
        jobs: Vec::new(),
    })
}

/// 秒より細かい端を、次の秒に上げる。
fn seconds_up(at: OffsetDateTime) -> i64 {
    seconds(at) + i64::from(at.nanosecond() > 0)
}
