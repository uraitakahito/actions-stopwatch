//! GitHub に後で聞く物の並び。

use actions_stopwatch_core::cancel::CancelReason;
use actions_stopwatch_core::fetch::{self, Input, State};
use actions_stopwatch_core::pace::backoff;
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::{Conclusion, Job, Status};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};
use time::{Duration, OffsetDateTime};

use crate::calls::spare;
use crate::listing::{failed_since_listed, record_attempt};
use crate::{CLOCK_SLACK, Error, Store, attempt, repo_name, seconds, write_attempt};

/// 終わっていない物を、次に聞くまでの間。長く動いている物ほど、間を空ける。
const SHORTEST_LOOK: Duration = Duration::minutes(2);
const LONGEST_LOOK: Duration = Duration::hours(1);
/// 試みが終わっても、job の終わりが一覧に出るのは少し遅れる。この間は、揃うまで聞き直す。
const SETTLING: Duration = Duration::minutes(10);
/// GitHub に断られ続けた物を、あきらめるまで。在る物でも、数分の間だけ「無い」と言われることがある。
const PATIENCE: Duration = Duration::days(1);

/// 聞く物の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// run のいちばん新しい試み。
    Run,
    /// 番号で名指した試み。
    Attempt,
    /// 終わった試みの job。
    Jobs,
    /// 取り消された job の注記。
    Annotations,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Run, Self::Attempt, Self::Jobs, Self::Annotations];

    fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Attempt => "attempt",
            Self::Jobs => "jobs",
            Self::Annotations => "annotations",
        }
    }
}

/// 聞く物 1 件。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Fetch {
    id: i64,
    pub repo: RepoName,
    pub kind: Kind,
    pub run_id: u64,
    /// 試みの番号（[`Kind::Run`] では 0）。
    pub number: u32,
    /// [`Kind::Annotations`] だけ。ほかは 0。
    pub job: u64,
}

/// 聞く物の、今の行。
struct Standing {
    repo: i64,
    state: State,
    tries: u32,
    refused_since: Option<i64>,
}

/// 取れなかった訳。
pub struct Failure<'a> {
    pub error: &'a str,
    /// GitHub が、この物だけを断った（無い・形が違うなど）。届かない・GitHub の側の失敗なら `false`。
    pub refused: bool,
}

impl Store {
    /// 次に聞く物。新しい run から先に、急がない物は窓に余りがある時だけ。一覧の取れない repo（最後に取れた回より後に、取れなかった回がある）の物は出さない。
    pub async fn next_fetch(&self, now: OffsetDateTime) -> Result<Option<Fetch>, Error> {
        let mut tx = self.pool.begin().await?;
        let spare = spare(&mut tx, &self.windows, now).await?;
        let failed = failed_since_listed("r.id");
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "select q.id, r.name, q.kind, q.run_id, q.number, q.job
             from fetch_queue q join repos r on r.id = q.repo
             where q.state in ('queued', 'retrying') and (q.due_at <= ?1 or q.due_at > ?2)
               and r.recorded_since is not null and (q.later = 0 or ?3)
               and not exists(select 1 from {failed})
             order by q.later, q.kind = 'annotations', q.run_id desc, q.number desc limit 1"
        )))
        .bind(seconds(now))
        .bind(seconds(now + CLOCK_SLACK))
        .bind(spare)
        .fetch_optional(&mut *tx)
        .await?;
        Ok(row.as_ref().map(read).transpose()?)
    }

    /// 試みが取れた（[`Kind::Run`]・[`Kind::Attempt`]）。まだ終わっていなければ、間を空けてまた聞く。
    pub async fn fetched_attempt(
        &self,
        fetch: &Fetch,
        attempt: &Attempt,
        now: OffsetDateTime,
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        if let Some(row) = row(&mut tx, fetch).await? {
            record_attempt(&mut tx, row.repo, attempt, now).await?;
            let input = match attempt.status {
                Status::Completed => Input::Got,
                _ => Input::StillRunning,
            };
            let wait = ((now - attempt.started_at) / 10_i32).clamp(SHORTEST_LOOK, LONGEST_LOOK);
            settle(&mut tx, fetch, &row, input, now + wait, None).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// 試みの job が取れた。`whole` は、読めない形の job が無かったか。あれば、少しの間は聞き直す。
    ///
    /// 時間の上限で切れたかを見るため、取り消された job の注記を、聞く物に足す。
    pub async fn fetched_jobs(
        &self,
        fetch: &Fetch,
        jobs: &[Job],
        whole: bool,
        now: OffsetDateTime,
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        if let Some(row) = row(&mut tx, fetch).await? {
            let input = match kept_attempt(&mut tx, fetch).await? {
                Some(attempt) => {
                    save_fetched(&mut tx, row.repo, &attempt, jobs, whole, now).await?
                }
                None => Input::Got,
            };
            settle(&mut tx, fetch, &row, input, now + SHORTEST_LOOK, None).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// 取り消された訳が分かった。
    pub async fn fetched_cancel_reason(
        &self,
        fetch: &Fetch,
        reason: CancelReason,
        now: OffsetDateTime,
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        if let Some(row) = row(&mut tx, fetch).await? {
            sqlx::query(
                "update jobs set cancel_reason = ?4 where run_id = ?1 and attempt = ?2 and id = ?3",
            )
            .bind(fetch.run_id.cast_signed())
            .bind(fetch.number)
            .bind(fetch.job.cast_signed())
            .bind(reason.as_str())
            .execute(&mut *tx)
            .await?;
            settle(&mut tx, fetch, &row, Input::Got, now, None).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// 取れなかった。続くほど間を空ける。GitHub が 1 日断り続けたら、あきらめる。あきらめたかを返す。
    pub async fn fetch_failed(
        &self,
        fetch: &Fetch,
        Failure { error, refused }: Failure<'_>,
        now: OffsetDateTime,
    ) -> Result<bool, Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let Some(row) = row(&mut tx, fetch).await? else {
            return Ok(false);
        };
        let refused_since = refused.then(|| row.refused_since.unwrap_or(seconds(now)));
        let exhausted = row.state == State::Retrying
            && refused_since.is_some_and(|since| since <= seconds(now - PATIENCE));
        let input = if exhausted {
            Input::Exhausted
        } else {
            Input::Failed
        };
        settle(
            &mut tx,
            fetch,
            &row,
            input,
            now + backoff(row.tries),
            Some(error),
        )
        .await?;
        sqlx::query("update fetch_queue set refused_since = ?2 where id = ?1")
            .bind(fetch.id)
            .bind(refused_since)
            .execute(&mut *tx)
            .await?;
        if exhausted && matches!(fetch.kind, Kind::Run | Kind::Attempt) {
            // 終わりの分からない試みを残すと、ずっと動いているように見える。
            sqlx::query(
                "delete from attempts where run_id = ?1 and (?2 = 0 or number = ?2) and ended_at is null",
            )
            .bind(fetch.run_id.cast_signed())
            .bind(fetch.number)
            .execute(&mut *tx)
            .await?;
        }
        if exhausted && fetch.kind == Kind::Run {
            // 一覧にまた出たら、初めから聞く。
            remove(&mut tx, fetch).await?;
        }
        tx.commit().await?;
        Ok(exhausted)
    }
}

/// 聞く物に足す。もう並んでいるか、あきらめた物なら、何も変えない。
pub(crate) async fn enqueue(
    db: &mut SqliteConnection,
    repo: i64,
    kind: Kind,
    (run, number, job): (u64, u32, u64),
    later: bool,
    due: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "insert into fetch_queue(repo, kind, run_id, number, job, later, due_at, state)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) on conflict do nothing",
    )
    .bind(repo)
    .bind(kind.as_str())
    .bind(run.cast_signed())
    .bind(number)
    .bind(job.cast_signed())
    .bind(later)
    .bind(seconds(due))
    .bind(fetch::word(State::Queued))
    .execute(db)
    .await?;
    Ok(())
}

async fn save_fetched(
    db: &mut SqliteConnection,
    repo: i64,
    attempt: &Attempt,
    jobs: &[Job],
    whole: bool,
    now: OffsetDateTime,
) -> Result<Input, sqlx::Error> {
    write_attempt(db, repo, attempt, Some(jobs), now).await?;
    let settled =
        whole && !jobs.is_empty() && jobs.iter().all(|job| job.status == Status::Completed);
    if !settled && now < attempt.updated_at + SETTLING {
        return Ok(Input::StillRunning);
    }
    // ほかの job が落ちていれば、run は落ちで終わっている。取り消しで終わった試みだけ、訳を聞く。
    if attempt.conclusion == Some(Conclusion::Cancelled) {
        for job in jobs {
            if job.conclusion == Some(Conclusion::Cancelled) && !job.is_carried_over() {
                let at = (attempt.run_id, attempt.number, job.id);
                enqueue(db, repo, Kind::Annotations, at, true, now).await?;
            }
        }
    }
    Ok(Input::Got)
}

/// 1 件を、次の状態へ移す。表に無い移り変わりは、誤り。
async fn settle(
    db: &mut SqliteConnection,
    fetch: &Fetch,
    row: &Standing,
    input: Input,
    due: OffsetDateTime,
    error: Option<&str>,
) -> Result<(), sqlx::Error> {
    let state = fetch::next(row.state, input).map_err(|e| sqlx::Error::Encode(e.into()))?;
    if state == State::Done {
        return remove(db, fetch).await;
    }
    let tries = if error.is_some() { row.tries + 1 } else { 0 };
    sqlx::query(
        "update fetch_queue
         set state = ?2, due_at = ?3, tries = ?4, error = ?5, refused_since = null where id = ?1",
    )
    .bind(fetch.id)
    .bind(fetch::word(state))
    .bind(seconds(due))
    .bind(tries)
    .bind(error)
    .execute(db)
    .await?;
    Ok(())
}

async fn remove(db: &mut SqliteConnection, fetch: &Fetch) -> Result<(), sqlx::Error> {
    sqlx::query("delete from fetch_queue where id = ?1")
        .bind(fetch.id)
        .execute(db)
        .await?;
    Ok(())
}

/// 今の行。聞いている間に repo が外されていれば、無い。
async fn row(db: &mut SqliteConnection, fetch: &Fetch) -> Result<Option<Standing>, sqlx::Error> {
    // 番号は使い回されうるので、中身も見る。
    let row = sqlx::query(
        "select repo, state, tries, refused_since from fetch_queue
         where id = ?1 and kind = ?2 and run_id = ?3 and number = ?4 and job = ?5",
    )
    .bind(fetch.id)
    .bind(fetch.kind.as_str())
    .bind(fetch.run_id.cast_signed())
    .bind(fetch.number)
    .bind(fetch.job.cast_signed())
    .fetch_optional(db)
    .await?;
    row.map(|row| {
        let word = row.try_get("state")?;
        Ok(Standing {
            repo: row.try_get("repo")?,
            state: fetch::from_word(word).ok_or_else(|| unknown("state", word))?,
            tries: row.try_get("tries")?,
            refused_since: row.try_get("refused_since")?,
        })
    })
    .transpose()
}

async fn kept_attempt(
    db: &mut SqliteConnection,
    fetch: &Fetch,
) -> Result<Option<Attempt>, sqlx::Error> {
    sqlx::query("select * from attempts where run_id = ?1 and number = ?2")
        .bind(fetch.run_id.cast_signed())
        .bind(fetch.number)
        .fetch_optional(db)
        .await?
        .as_ref()
        .map(attempt)
        .transpose()
}

fn read(row: &SqliteRow) -> Result<Fetch, sqlx::Error> {
    let word: &str = row.try_get("kind")?;
    Ok(Fetch {
        id: row.try_get("id")?,
        repo: repo_name(row.try_get("name")?)?,
        kind: Kind::ALL
            .into_iter()
            .find(|kind| kind.as_str() == word)
            .ok_or_else(|| unknown("kind", word))?,
        run_id: row.try_get::<i64, _>("run_id")?.cast_unsigned(),
        number: row.try_get("number")?,
        job: row.try_get::<i64, _>("job")?.cast_unsigned(),
    })
}

fn unknown(column: &str, word: &str) -> sqlx::Error {
    sqlx::Error::Decode(format!("fetch_queue の {column} が知らない語: {word}").into())
}
