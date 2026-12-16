//! 測った run を残す SQLite の DB。
//!
//! server と収集の 2 つの process が同じ file を開く。書く時は、初めから書く鍵を取る（`begin immediate`）。
//! 読んでから書く鍵に上げると、その間にほかの process が書いていれば、待たずに断られるため。

mod calls;

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{Conclusion, Job, Status, Step};
use sqlx::migrate::{MigrateError, Migrator};
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteRow,
};
use sqlx::{Row, SqliteConnection};
use time::OffsetDateTime;
use tokio::time::{Instant, sleep};

/// ほかの process が書き終わるのを待つ長さ。書くのは 1 つの試みごとなので、ふつうは 1 秒も掛からない。
const BUSY_WAIT: Duration = Duration::from_secs(5);
const BUSY_RETRY: Duration = Duration::from_millis(20);
const CONNECTIONS: u32 = 4;

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

#[derive(Debug)]
pub enum Error {
    Db(sqlx::Error),
    Migrate(MigrateError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(e) => write!(f, "DB を読み書きできない: {e}"),
            Self::Migrate(e) => write!(f, "DB の表を新しくできない: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

impl Store {
    /// DB を開く。file が無ければ作り、表が古ければ新しくする。
    pub async fn open(path: &Path) -> Result<Self, Error> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(BUSY_WAIT);
        let pool = connect(options).await?;
        // 2 つの process が同時に起きても、表を作るのは片方だけにする。
        let mut tx = pool.begin_with("begin immediate").await?;
        MIGRATOR.run(&mut *tx).await.map_err(Error::Migrate)?;
        tx.commit().await?;
        Ok(Self { pool })
    }

    pub async fn close(self) {
        self.pool.close().await;
    }

    /// 試み 1 つと、その job をみな残す。何度残しても同じ結果になる。
    ///
    /// 欠けた答えで、前に残した物を消さない（GitHub は、古い run の step を先に消す）。終わった試みは、
    /// 終わっていない頃の答えでも、job の無い答えでも書き替えない。
    pub async fn save(
        &self,
        repo: &RepoName,
        attempt: &Attempt,
        jobs: &[Job],
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let repo = repo_id(&mut tx, repo).await?;
        let written = sqlx::query(
            "insert into attempts(run_id, number, repo, run_number, workflow, event, branch, commit_title,
                                  status, conclusion, url, started_at, updated_at, ended_at)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
             on conflict do update set
               status = excluded.status, conclusion = excluded.conclusion,
               started_at = excluded.started_at, updated_at = excluded.updated_at, ended_at = excluded.ended_at
             where attempts.ended_at is null or (excluded.ended_at is not null and ?15)",
        )
        .bind(attempt.run_id.cast_signed())
        .bind(attempt.number)
        .bind(repo)
        .bind(attempt.run_number.cast_signed())
        .bind(&attempt.workflow)
        .bind(&attempt.event)
        .bind(&attempt.branch)
        .bind(&attempt.commit_title)
        .bind(attempt.status.as_str())
        .bind(attempt.conclusion.map(Conclusion::as_str))
        .bind(&attempt.url)
        .bind(seconds(attempt.started_at))
        .bind(seconds(attempt.updated_at))
        .bind(attempt.ended_at(jobs).map(seconds))
        .bind(!jobs.is_empty())
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if written > 0 {
            save_jobs(&mut tx, attempt, jobs).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// run の試みをみな、番号の順に。
    pub async fn attempts(&self, run_id: u64) -> Result<Vec<(Attempt, Vec<Job>)>, Error> {
        // 3 つの表を、同じ時の中身で読む。
        let mut tx = self.pool.begin().await?;
        let run = run_id.cast_signed();
        let mut steps: HashMap<(i64, i64), Vec<Step>> = HashMap::new();
        for row in sqlx::query("select * from steps where run_id = ?1 order by number")
            .bind(run)
            .fetch_all(&mut *tx)
            .await?
        {
            let key = (row.try_get("attempt")?, row.try_get("job")?);
            steps.entry(key).or_default().push(step(&row)?);
        }
        let mut jobs: HashMap<i64, Vec<Job>> = HashMap::new();
        for row in sqlx::query("select * from jobs where run_id = ?1 order by id")
            .bind(run)
            .fetch_all(&mut *tx)
            .await?
        {
            let number = row.try_get("attempt")?;
            let steps = steps
                .remove(&(number, row.try_get("id")?))
                .unwrap_or_default();
            jobs.entry(number).or_default().push(job(&row, steps)?);
        }
        let mut attempts = Vec::new();
        for row in sqlx::query("select * from attempts where run_id = ?1 order by number")
            .bind(run)
            .fetch_all(&mut *tx)
            .await?
        {
            let jobs = jobs.remove(&row.try_get("number")?).unwrap_or_default();
            attempts.push((attempt(&row)?, jobs));
        }
        Ok(attempts)
    }
}

/// 新しい file を WAL に切り替える時だけ、SQLite は `busy_timeout` を待たずに断る。2 つの process が初めて一緒に起きた時は、
/// 片方が切り替え終わるまで、ここで待ち直す。
async fn connect(options: SqliteConnectOptions) -> Result<SqlitePool, sqlx::Error> {
    let deadline = Instant::now() + BUSY_WAIT;
    loop {
        match SqlitePoolOptions::new()
            .max_connections(CONNECTIONS)
            .connect_with(options.clone())
            .await
        {
            Err(e) if is_busy(&e) && Instant::now() < deadline => sleep(BUSY_RETRY).await,
            done => return done,
        }
    }
}

fn is_busy(error: &sqlx::Error) -> bool {
    const SQLITE_BUSY: i32 = 5;
    error
        .as_database_error()
        .and_then(|e| e.code()?.parse::<i32>().ok())
        // 下の 8 bit が誤りの種類で、上は細かい訳。
        .is_some_and(|code| code & 0xff == SQLITE_BUSY)
}

async fn repo_id(db: &mut SqliteConnection, repo: &RepoName) -> Result<i64, sqlx::Error> {
    let name = repo.to_string();
    sqlx::query("insert into repos(name) values (?1) on conflict do nothing")
        .bind(&name)
        .execute(&mut *db)
        .await?;
    sqlx::query_scalar("select id from repos where name = ?1")
        .bind(&name)
        .fetch_one(db)
        .await
}

async fn save_jobs(
    db: &mut SqliteConnection,
    attempt: &Attempt,
    jobs: &[Job],
) -> Result<(), sqlx::Error> {
    let run = attempt.run_id.cast_signed();
    for job in jobs {
        sqlx::query(
            "insert into jobs(run_id, attempt, id, name, status, conclusion, created_at, started_at, completed_at, runner)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             on conflict do update set
               name = excluded.name, status = excluded.status, conclusion = excluded.conclusion,
               created_at = excluded.created_at, started_at = excluded.started_at,
               completed_at = excluded.completed_at, runner = excluded.runner",
        )
        .bind(run)
        .bind(attempt.number)
        .bind(job.id.cast_signed())
        .bind(&job.name)
        .bind(job.status.as_str())
        .bind(job.conclusion.map(Conclusion::as_str))
        .bind(seconds(job.created_at))
        .bind(job.started_at.map(seconds))
        .bind(job.completed_at.map(seconds))
        .bind(&job.runner)
        .execute(&mut *db)
        .await?;
        if job.steps.is_empty() {
            continue;
        }
        sqlx::query("delete from steps where run_id = ?1 and attempt = ?2 and job = ?3")
            .bind(run)
            .bind(attempt.number)
            .bind(job.id.cast_signed())
            .execute(&mut *db)
            .await?;
        for step in &job.steps {
            sqlx::query(
                "insert into steps(run_id, attempt, job, number, name, status, conclusion, started_at, completed_at)
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .bind(run)
            .bind(attempt.number)
            .bind(job.id.cast_signed())
            .bind(step.number)
            .bind(&step.name)
            .bind(step.status.as_str())
            .bind(step.conclusion.map(Conclusion::as_str))
            .bind(step.started_at.map(seconds))
            .bind(step.completed_at.map(seconds))
            .execute(&mut *db)
            .await?;
        }
    }
    Ok(())
}

fn attempt(row: &SqliteRow) -> Result<Attempt, sqlx::Error> {
    Ok(Attempt {
        run_id: row.try_get::<i64, _>("run_id")?.cast_unsigned(),
        number: row.try_get("number")?,
        run_number: row.try_get::<i64, _>("run_number")?.cast_unsigned(),
        workflow: row.try_get("workflow")?,
        event: row.try_get("event")?,
        branch: row.try_get("branch")?,
        commit_title: row.try_get("commit_title")?,
        status: status(row)?,
        conclusion: conclusion(row)?,
        url: row.try_get("url")?,
        started_at: instant(row, "started_at")?,
        updated_at: instant(row, "updated_at")?,
    })
}

fn job(row: &SqliteRow, steps: Vec<Step>) -> Result<Job, sqlx::Error> {
    Ok(Job {
        id: row.try_get::<i64, _>("id")?.cast_unsigned(),
        name: row.try_get("name")?,
        attempt: row.try_get("attempt")?,
        status: status(row)?,
        conclusion: conclusion(row)?,
        created_at: instant(row, "created_at")?,
        started_at: maybe_instant(row, "started_at")?,
        completed_at: maybe_instant(row, "completed_at")?,
        runner: row.try_get("runner")?,
        steps,
    })
}

fn step(row: &SqliteRow) -> Result<Step, sqlx::Error> {
    Ok(Step {
        number: row.try_get("number")?,
        name: row.try_get("name")?,
        status: status(row)?,
        conclusion: conclusion(row)?,
        started_at: maybe_instant(row, "started_at")?,
        completed_at: maybe_instant(row, "completed_at")?,
    })
}

fn status(row: &SqliteRow) -> Result<Status, sqlx::Error> {
    Ok(Status::from_word(row.try_get("status")?))
}

fn conclusion(row: &SqliteRow) -> Result<Option<Conclusion>, sqlx::Error> {
    let word: Option<&str> = row.try_get("conclusion")?;
    Ok(word.map(Conclusion::from_word))
}

fn seconds(at: OffsetDateTime) -> i64 {
    at.unix_timestamp()
}

fn instant(row: &SqliteRow, column: &str) -> Result<OffsetDateTime, sqlx::Error> {
    from_seconds(row.try_get(column)?)
}

fn maybe_instant(row: &SqliteRow, column: &str) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    row.try_get::<Option<i64>, _>(column)?
        .map(from_seconds)
        .transpose()
}

fn from_seconds(at: i64) -> Result<OffsetDateTime, sqlx::Error> {
    OffsetDateTime::from_unix_timestamp(at).map_err(|e| sqlx::Error::Decode(e.into()))
}
