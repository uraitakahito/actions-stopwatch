//! repo ごとの、run の一覧の取り進み。

use actions_stopwatch_core::pace::backoff;
use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_core::run::Attempt;
use actions_stopwatch_core::timing::Conclusion;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};
use time::{Duration, OffsetDateTime};

use crate::queue::{Kind, enqueue};
use crate::{CLOCK_SLACK, Error, Store, instant, maybe_instant, repo_name, seconds, write_attempt};

/// 測り始めた時より、どれだけ前の run から集めるか。
const PAST: Duration = Duration::days(1);
/// これより前に動きの止まった試みは、窓に余りがある時に聞く。
const RECENT: Duration = Duration::hours(1);

/// 一覧に載っていた run の番号。
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub runs: Vec<u64>,
    /// 読めない形だった物。今の様子は分からないが、番号で聞いても読めないので、聞き直さない。
    pub unreadable: Vec<u64>,
}

/// 一覧を聞く番の来た repo。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueList {
    pub repo: RepoName,
    /// これより後に始まった試みを残す。
    pub record_from: OffsetDateTime,
    /// 前に取り終わった一覧の、聞き始めの時刻。まだ 1 度も取り終わっていなければ `None`。
    pub listed_at: Option<OffsetDateTime>,
    recorded_since: OffsetDateTime,
}

/// 測っている repo の、一覧の取れ具合。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub repo: RepoName,
    /// 最後に取り終わった一覧の、聞き始めの時刻。
    pub listed_at: Option<OffsetDateTime>,
    /// 次に聞く時刻。まだ 1 度も聞いていなければ `None`。
    pub next_at: Option<OffsetDateTime>,
    /// 続けて断られた数。
    pub failures: u32,
    pub error: Option<String>,
}

impl Store {
    /// 測っている repo の一覧の取れ具合を、名の順に。
    pub async fn listings(&self) -> Result<Vec<Listing>, Error> {
        let rows = sqlx::query(
            "select name, listed_at, next_list_at, list_failures, list_error from repos
             where recorded_since is not null order by name",
        )
        .fetch_all(&self.pool)
        .await?;
        let read = |row: &SqliteRow| {
            Ok(Listing {
                repo: repo_name(row.try_get("name")?)?,
                listed_at: maybe_instant(row, "listed_at")?,
                next_at: maybe_instant(row, "next_list_at")?,
                failures: row.try_get("list_failures")?,
                error: row.try_get("list_error")?,
            })
        };
        rows.iter()
            .map(read)
            .collect::<Result<_, _>>()
            .map_err(Error::Db)
    }

    /// 一覧を聞く番の来た、測っている repo を 1 つ。
    pub async fn next_list(&self, now: OffsetDateTime) -> Result<Option<DueList>, Error> {
        let row = sqlx::query(
            "select name, recorded_since, listed_at from repos
             where recorded_since is not null
               and (next_list_at is null or next_list_at <= ?1 or next_list_at > ?2)
             order by next_list_at limit 1",
        )
        .bind(seconds(now))
        .bind(seconds(now + CLOCK_SLACK))
        .fetch_optional(&self.pool)
        .await?;
        let read = |row| {
            let since = instant(&row, "recorded_since")?;
            let listed_at = maybe_instant(&row, "listed_at")?;
            Ok(DueList {
                repo: repo_name(row.try_get("name")?)?,
                record_from: listed_at.map_or(since - PAST, |_| since),
                listed_at,
                recorded_since: since,
            })
        };
        row.map(read).transpose().map_err(Error::Db)
    }

    /// 一覧で見た試みを残し、足りない物（job・前の試み）を、後で聞く物に足す。もう外された repo なら、何もしない。
    pub async fn record(
        &self,
        repo: &RepoName,
        attempts: &[Attempt],
        now: OffsetDateTime,
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        if let Some(repo) = measured(&mut tx, repo).await? {
            for attempt in attempts {
                record_attempt(&mut tx, repo, attempt, now).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// `due` の一覧を取り終わった。`started` は聞き始めた時刻、`seen` は載っていた run。
    ///
    /// 聞いている間に repo が外されたか、足し直されていれば、何もしない（足し直された物は、初めから聞く）。
    /// 終わっていないのに一覧に出なかった run は、番号で聞く物に足す（後から来た run に押し出された物）。
    pub async fn listed(
        &self,
        due: &DueList,
        seen: &Seen,
        started: OffsetDateTime,
        next: OffsetDateTime,
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let repo: Option<i64> =
            sqlx::query_scalar("select id from repos where name = ?1 and recorded_since = ?2")
                .bind(due.repo.to_string())
                .bind(seconds(due.recorded_since))
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(repo) = repo {
            sqlx::query(
                "update repos set
                   recorded_since = iif(listed_at is null, recorded_since - ?2, recorded_since),
                   listed_at = ?3, next_list_at = ?4, list_failures = 0, list_error = null
                 where id = ?1",
            )
            .bind(repo)
            .bind(PAST.whole_seconds())
            .bind(seconds(started))
            .bind(seconds(next))
            .execute(&mut *tx)
            .await?;
            let unfinished: Vec<i64> = sqlx::query_scalar(
                "select run_id from attempts a
                 where repo = ?1 and ended_at is null
                   and not exists(select 1 from attempts b where b.run_id = a.run_id and b.number > a.number)",
            )
            .bind(repo)
            .fetch_all(&mut *tx)
            .await?;
            for run in unfinished.into_iter().map(i64::cast_unsigned) {
                if seen.runs.contains(&run) {
                    // 一覧が前と同じなら答えに中身が無く、`record` は呼ばれない。一覧に載るのは最後の試みだけ。
                    sqlx::query(
                        "update attempts set seen_at = max(seen_at, ?2)
                         where run_id = ?1
                           and number = (select max(number) from attempts where run_id = ?1)",
                    )
                    .bind(run.cast_signed())
                    .bind(seconds(started))
                    .execute(&mut *tx)
                    .await?;
                } else if !seen.unreadable.contains(&run) {
                    enqueue(&mut tx, repo, Kind::Run, (run, 0, 0), false, started).await?;
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// 一覧が取れなかった。次に聞く時刻を、続くほど遠くする。
    pub async fn list_failed(
        &self,
        repo: &RepoName,
        error: &str,
        now: OffsetDateTime,
    ) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let failures: Option<u32> =
            sqlx::query_scalar("select list_failures from repos where name = ?1")
                .bind(repo.to_string())
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(failures) = failures {
            sqlx::query(
                "update repos set list_failures = ?2, list_error = ?3, next_list_at = ?4 where name = ?1",
            )
            .bind(repo.to_string())
            .bind(failures.saturating_add(1))
            .bind(error)
            .bind(seconds(now + backoff(failures)))
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// GitHub で名の変わった repo の記録を、新しい名に移す。新しい名でも測っていれば、1 つに合わせる。
    pub async fn rename_repo(&self, old: &RepoName, new: &RepoName) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let (Some(from), into) = (find(&mut tx, old).await?, find(&mut tx, new).await?) else {
            return Ok(());
        };
        match into {
            Some(into) if into == from => return Ok(()),
            None => {
                sqlx::query("update repos set name = ?2 where id = ?1")
                    .bind(from)
                    .bind(new.to_string())
                    .execute(&mut *tx)
                    .await?;
            }
            Some(into) => {
                // 片方だけが取り終わっている所を、取り直す（早い方に寄せ、次の一覧をすぐ聞く）。
                sqlx::query(
                    "update repos set
                       recorded_since = min(coalesce(recorded_since, o.since), coalesce(o.since, recorded_since)),
                       listed_at = min(listed_at, o.listed), next_list_at = null
                     from (select recorded_since as since, listed_at as listed from repos where id = ?1) as o
                     where id = ?2",
                )
                .bind(from)
                .bind(into)
                .execute(&mut *tx)
                .await?;
                for table in ["attempts", "fetch_queue"] {
                    let moved = format!("update {table} set repo = ?2 where repo = ?1");
                    sqlx::query(sqlx::AssertSqlSafe(moved))
                        .bind(from)
                        .bind(into)
                        .execute(&mut *tx)
                        .await?;
                }
                sqlx::query("delete from repos where id = ?1")
                    .bind(from)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

/// 試み 1 つを残し、足りない物を後で聞く物に足す。
pub(crate) async fn record_attempt(
    db: &mut SqliteConnection,
    repo: i64,
    attempt: &Attempt,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    let run = attempt.run_id;
    let ended: Vec<u32> = sqlx::query_scalar(
        "select number from attempts where run_id = ?1 and number <= ?2 and ended_at is not null
           and not (number = ?2 and conclusion = 'action_required' and ?3)",
    )
    .bind(run.cast_signed())
    .bind(attempt.number)
    // 承認待ちで終わった試みが、承認されて動いた。
    .bind(attempt.conclusion != Some(Conclusion::ActionRequired))
    .fetch_all(&mut *db)
    .await?;
    write_attempt(db, repo, attempt, None, now).await?;
    let later = attempt.updated_at < now - RECENT;
    // 一覧に出るのは、いちばん新しい試みだけ。前の試みは、終わりまで見ていなければ番号で聞く。
    for number in (1..attempt.number).filter(|n| !ended.contains(n)) {
        enqueue(db, repo, Kind::Attempt, (run, number, 0), later, now).await?;
    }
    if attempt.ended_at(&[]).is_some() && !ended.contains(&attempt.number) {
        enqueue(db, repo, Kind::Jobs, (run, attempt.number, 0), later, now).await?;
    }
    Ok(())
}

async fn find(db: &mut SqliteConnection, repo: &RepoName) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("select id from repos where name = ?1")
        .bind(repo.to_string())
        .fetch_optional(db)
        .await
}

/// 測っている repo の番号。
async fn measured(db: &mut SqliteConnection, repo: &RepoName) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("select id from repos where name = ?1 and recorded_since is not null")
        .bind(repo.to_string())
        .fetch_optional(db)
        .await
}
