//! 測る repo。

use actions_stopwatch_core::repo::RepoName;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use time::OffsetDateTime;

use crate::{Error, Store, maybe_instant, repo_name, seconds};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub name: RepoName,
    /// 残す run の始まりの境（足した時。初めの一覧が済むと、その 1 日前に戻す）。`None` は、run を残しただけで測っていない repo。
    pub recorded_since: Option<OffsetDateTime>,
}

impl Store {
    /// 測る repo に足す。もう測っていれば、何も変えない。名の字は、初めに残した物のまま。
    pub async fn add_repo(&self, repo: &RepoName, now: OffsetDateTime) -> Result<Repo, Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let row = sqlx::query(
            "insert into repos(name, recorded_since) values (?1, ?2)
             on conflict do update set recorded_since = coalesce(recorded_since, excluded.recorded_since)
             returning name, recorded_since",
        )
        .bind(repo.to_string())
        .bind(seconds(now))
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(read(&row)?)
    }

    /// 記録のある repo をみな、名の順に。
    pub async fn repos(&self) -> Result<Vec<Repo>, Error> {
        let rows = sqlx::query("select name, recorded_since from repos order by name")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.iter().map(read).collect::<Result<_, _>>()?)
    }

    pub async fn has_repo(&self, repo: &RepoName) -> Result<bool, Error> {
        let found = sqlx::query_scalar("select exists(select 1 from repos where name = ?1)")
            .bind(repo.to_string())
            .fetch_one(&self.pool)
            .await?;
        Ok(found)
    }

    /// repo と、その記録をみな消す。在ったかを返す。
    pub async fn remove_repo(&self, repo: &RepoName) -> Result<bool, Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        // run・job・step は、表のつながり（on delete cascade）で消える。
        let removed = sqlx::query("delete from repos where name = ?1")
            .bind(repo.to_string())
            .execute(&mut *tx)
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(removed > 0)
    }
}

fn read(row: &SqliteRow) -> Result<Repo, sqlx::Error> {
    Ok(Repo {
        name: repo_name(row.try_get("name")?)?,
        recorded_since: maybe_instant(row, "recorded_since")?,
    })
}
