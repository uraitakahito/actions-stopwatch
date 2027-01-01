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
        let mut db = self.pool.acquire().await?;
        Ok(fetch(&mut db, latest_query(repo, after, limit)).await?)
    }

    /// `open_since` 以後に始まった試みのうち、`since` 以後に始まったか終わった物か、まだ終わっていない物が、
    /// repo に残っているか。収集が止まった間に終わった試みは、終わりが届かないまま残りうるので、
    /// 終わっていない試みは `open_since` で区切る。始まりで区切るので、問いは index で始まりの範囲を引く
    /// （試みの表は伸び続けるので、repo ごとに表を端から読まない）。`open_since` より前に始まって `since` 以後に
    /// 終わった長い試みは数えない。
    pub async fn active(
        &self,
        repo: &RepoName,
        since: OffsetDateTime,
        open_since: OffsetDateTime,
    ) -> Result<bool, Error> {
        let mut db = self.pool.acquire().await?;
        let active: bool = sqlx::query_scalar(ACTIVE)
            .bind(repo.to_string())
            .bind(seconds(since))
            .bind(seconds(open_since))
            .fetch_one(&mut *db)
            .await?;
        Ok(active)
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
        let query = overlapping_query(from, to, repo, after, limit);
        let mut attempts = fetch(&mut tx, query).await?;
        for kept in &mut attempts {
            kept.jobs = jobs(&mut tx, &kept.attempt, HashMap::new()).await?;
        }
        Ok(attempts)
    }
}

/// [`Store::latest`] の問い。index `attempts_started` を後ろから読む。
fn latest_query(repo: Option<&RepoName>, after: Option<Place>, limit: u32) -> QueryBuilder<Sqlite> {
    let mut query = QueryBuilder::new(SELECT);
    query.push("true");
    only(&mut query, repo);
    follow(&mut query, "<", after);
    query
        .push(" order by started_at desc, run_id desc, number desc limit ")
        .push_bind(limit);
    query
}

/// [`Store::overlapping`] の問い。index `attempts_started` を始まりの順に読む。
fn overlapping_query(
    from: OffsetDateTime,
    to: OffsetDateTime,
    repo: Option<&RepoName>,
    after: Option<Place>,
    limit: u32,
) -> QueryBuilder<Sqlite> {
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
    if after.is_none() {
        // 始まりの下限。無いと、初めの頁は index を、残したいちばん古い試みから読み進める（期間が短くても、記録の多さに沿って遅い）。
        // 期間の前に始まって重なる試みは、`from` より後に終わるか、終わっていない物なので、その中のいちばん早い始まりから読む。
        // 副問いは終わりの index（attempts_period）だけで引く。`+started_at` は、attempts_started を前から歩かせないため。
        // 2 つに分けるのは、or でつなぐと index だけで引けず、表を引き直すため。
        // 表のどこかに古い終わっていない試みがあると、下限はその始まりまで下がる（repo を絞っても、副問いは repo をまたぐ）。
        // 答えは変わらず、初めの頁が、そこから読み進めるだけ。
        // 続きの頁は、前の頁の最後の場所から読むので要らない。
        let start = seconds(from);
        query
            .push(" and started_at >= min(")
            .push_bind(start)
            .push(", coalesce((select min(+started_at) from attempts where ended_at > ")
            .push_bind(start)
            .push("), ")
            .push_bind(start)
            .push("), coalesce((select min(+started_at) from attempts where ended_at is null), ")
            .push_bind(start)
            .push("))");
    }
    only(&mut query, repo);
    follow(&mut query, ">", after);
    query
        .push(" order by started_at, run_id, number limit ")
        .push_bind(limit);
    query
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

/// `Store::active` の問い。?1 が repo の名、?2 が `since`、?3 が `open_since`。
const ACTIVE: &str = "select exists(select 1 from attempts join repos on repos.id = attempts.repo
   where repos.name = ?1 and started_at >= ?3
     and (started_at >= ?2 or ended_at >= ?2 or ended_at is null))";

/// 秒より細かい端を、次の秒に上げる。
fn seconds_up(at: OffsetDateTime) -> i64 {
    seconds(at) + i64::from(at.nanosecond() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 問いの計画（`explain query plan` の行）。値は計画に効かないので、みな 0 を渡す。
    async fn plan(store: &Store, query: &QueryBuilder<Sqlite>) -> Vec<String> {
        let sql = format!("explain query plan {}", query.sql().as_str());
        let binds = sql.matches('?').count();
        let mut ask = sqlx::query(sqlx::AssertSqlSafe(sql));
        for _ in 0..binds {
            ask = ask.bind(0_i64);
        }
        let rows = ask.fetch_all(&store.pool).await.unwrap();
        rows.iter().map(|row| row.get("detail")).collect()
    }

    /// 計画の行が、表 attempts を読む行か（表を端から読む `SCAN` も、範囲や index で引く `SEARCH` も）。
    fn reads_attempts(line: &str) -> bool {
        line.starts_with("SCAN attempts") || line.starts_with("SEARCH attempts")
    }

    #[tokio::test]
    async fn activity_is_read_within_a_range_of_starts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).await.unwrap();
        let mut ask = sqlx::query(sqlx::AssertSqlSafe(format!("explain query plan {ACTIVE}")));
        ask = ask.bind("octo/hello").bind(0_i64).bind(0_i64);
        let rows = ask.fetch_all(&store.pool).await.unwrap();
        let plan: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
        let lines: Vec<&String> = plan.iter().filter(|line| reads_attempts(line)).collect();
        assert!(!lines.is_empty(), "{plan:?}");
        assert!(
            lines
                .iter()
                .all(|line| line.starts_with("SEARCH attempts") && line.contains("started_at>?")),
            "{plan:?}"
        );
    }

    #[tokio::test]
    async fn pages_are_read_along_an_index() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("db")).await.unwrap();
        let from = OffsetDateTime::UNIX_EPOCH;
        let to = from + time::Duration::days(90);
        let place = Place {
            started_at: from,
            run_id: 1,
            number: 1,
        };
        let repo: RepoName = "octo/hello".parse().unwrap();
        let sorted = |plan: &[String]| plan.iter().all(|line| !line.contains("TEMP B-TREE"));

        // 期間に重なる試み: 表も index も端から読まず、どれも範囲を決めて引く（頁ごとの重さが、記録の多さに沿わない）。
        // 数は attempts を引く行の数（初めの頁は、本の問いと下限の副問い 2 つ）。行の形が変わって 1 つも当たらない時に、黙って通さない。
        for (what, query, reads) in [
            ("初めの頁", overlapping_query(from, to, None, None, 100), 3),
            (
                "続きの頁",
                overlapping_query(from, to, None, Some(place), 100),
                1,
            ),
            (
                "repo を絞る",
                overlapping_query(from, to, Some(&repo), None, 100),
                3,
            ),
        ] {
            let plan = plan(&store, &query).await;
            let attempts: Vec<_> = plan.iter().filter(|line| reads_attempts(line)).collect();
            let ranged = attempts
                .iter()
                .all(|line| line.starts_with("SEARCH attempts") && line.contains('('));
            assert!(
                attempts.len() == reads && ranged && sorted(&plan),
                "{what}: {plan:?}"
            );
        }
        // 新しい順の一覧: attempts を 1 度、index を後ろから読み、limit で止める（並べ直さない）。
        for (what, query) in [
            ("初めの頁", latest_query(None, None, 100)),
            ("続きの頁", latest_query(None, Some(place), 100)),
        ] {
            let plan = plan(&store, &query).await;
            let attempts: Vec<_> = plan.iter().filter(|line| reads_attempts(line)).collect();
            let along = attempts
                .iter()
                .all(|line| line.contains("USING INDEX attempts_started"));
            assert!(
                attempts.len() == 1 && along && sorted(&plan),
                "{what}: {plan:?}"
            );
        }
    }
}
