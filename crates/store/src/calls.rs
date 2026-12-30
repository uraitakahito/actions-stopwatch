//! GitHub に送った要求の記録と、次に送ってよい時。
//!
//! 一覧の回の終わりになった要求の行には、[`listing`](crate::listing) が repo と取れたかの印を付ける。
//! 印の無い行は窓の数えにだけ使い、いちばん長い窓より古くなったら消す。印の行は、一覧が続けて取れなかった数を数えるために残す。

use actions_stopwatch_core::pace::{
    Hold, Limit, MAX_HOLD, Reply, Wait, Window, has_spare, reply_hold, window_wait,
};
use sqlx::{Row, SqliteConnection};
use time::{Duration, OffsetDateTime};

use crate::{Error, Store};

/// 送った要求の行。一覧の回の終わりに、この行へ印を付ける。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallId(pub(crate) i64);

impl Store {
    /// 今送ってよければ、送ったと残し、残した行を返す。だめなら、残さずに待ちを返す。
    ///
    /// 送る前に残すので、送った直後に落ちても数は少なくならない。見るのと残すのは 1 つの鍵の中なので、
    /// 2 つの process が同時に聞いても越えない。窓より古い行は、印の無い物だけを消す。
    pub async fn admit_call(&self, now: OffsetDateTime) -> Result<Result<CallId, Wait>, Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        pull_back_to(&mut tx, now).await?;
        if let Some((hold, _)) = kept_hold(&mut tx).await?
            && hold.until > now
        {
            tx.commit().await?;
            return Ok(Err(hold.into()));
        }
        let longest = self
            .windows
            .iter()
            .map(|w| w.length)
            .max()
            .unwrap_or_default();
        sqlx::query("delete from api_calls where at <= ?1 and repo is null")
            .bind(millis(now - longest))
            .execute(&mut *tx)
            .await?;
        let sent = sent(&mut tx, &self.windows, now).await?;
        if let Some(wait) = window_wait(&self.windows, &sent, now) {
            tx.commit().await?;
            return Ok(Err(wait));
        }
        let id = sqlx::query_scalar("insert into api_calls(at) values (?1) returning id")
            .bind(millis(now))
            .fetch_one(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Ok(CallId(id)))
    }

    /// GitHub の答えを受け取る。次に送るまで待つなら、残して返す。
    /// ほかの要求への答えで、もっと長い待ちが決まっていれば、そちらを残す。
    pub async fn settle_call(
        &self,
        reply: &Reply,
        now: OffsetDateTime,
    ) -> Result<Option<Hold>, Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        pull_back_to(&mut tx, now).await?;
        let (kept, refusals) = kept_hold(&mut tx).await?.unzip();
        let refusals = refusals.unwrap_or(0);
        let told = reply_hold(reply, refusals, now);
        let hold = told.map(|told| kept.filter(|kept| kept.until > told.until).unwrap_or(told));
        match hold {
            Some(Hold { until, limit }) => {
                let refusals = match told.map(|told| told.limit) {
                    Some(Limit::Refused) => refusals.saturating_add(1),
                    _ => 0,
                };
                sqlx::query(
                    "insert into api_hold(id, until, reason, refusals) values (1, ?1, ?2, ?3)
                     on conflict do update set
                       until = excluded.until, reason = excluded.reason, refusals = excluded.refusals",
                )
                .bind(millis(until))
                .bind(limit_word(limit))
                .bind(refusals)
                .execute(&mut *tx)
                .await?;
            }
            None => {
                // ほかの要求が断られて決まった、まだ先の待ちは消さない。
                sqlx::query("delete from api_hold where until <= ?1")
                    .bind(millis(now))
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(hold)
    }
}

/// いちばん長い窓の中で送った時刻を、古い順に。一覧の数えのために残した、窓より古い行は読まない。
async fn sent(
    db: &mut SqliteConnection,
    windows: &[Window],
    now: OffsetDateTime,
) -> Result<Vec<OffsetDateTime>, sqlx::Error> {
    let longest = windows.iter().map(|w| w.length).max().unwrap_or_default();
    sqlx::query_scalar("select at from api_calls where at > ?1 order by at")
        .bind(millis(now - longest))
        .fetch_all(db)
        .await?
        .into_iter()
        .map(from_millis)
        .collect()
}

/// 急がない物を、今送ってよいか。
pub(crate) async fn spare(
    db: &mut SqliteConnection,
    windows: &[Window],
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    Ok(has_spare(windows, &sent(db, windows, now).await?, now))
}

/// 時計が戻されると、残した時刻が今より先になる。そのままでは、戻った分が過ぎるまで送れないので、今に寄せる。
async fn pull_back_to(db: &mut SqliteConnection, now: OffsetDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("update api_calls set at = ?1 where at > ?1")
        .bind(millis(now))
        .execute(&mut *db)
        .await?;
    sqlx::query("update api_hold set until = ?1 where until > ?1")
        .bind(millis(now + MAX_HOLD))
        .execute(db)
        .await?;
    Ok(())
}

/// 残してある待ち（過ぎた物も）と、待つ長さを言われずに続けて断られた数。
async fn kept_hold(db: &mut SqliteConnection) -> Result<Option<(Hold, u32)>, sqlx::Error> {
    let row = sqlx::query("select until, reason, refusals from api_hold")
        .fetch_optional(db)
        .await?;
    row.map(|row| {
        let hold = Hold {
            until: from_millis(row.try_get("until")?)?,
            limit: limit_from_word(row.try_get("reason")?),
        };
        Ok((hold, row.try_get("refusals")?))
    })
    .transpose()
}

const RETRY_AFTER: &str = "retry_after";
const NEARLY_SPENT: &str = "nearly_spent";
const REFUSED: &str = "refused";

fn limit_word(limit: Limit) -> &'static str {
    match limit {
        Limit::RetryAfter => RETRY_AFTER,
        Limit::NearlySpent => NEARLY_SPENT,
        Limit::Refused => REFUSED,
    }
}

fn limit_from_word(word: &str) -> Limit {
    match word {
        RETRY_AFTER => Limit::RetryAfter,
        NEARLY_SPENT => Limit::NearlySpent,
        _ => Limit::Refused,
    }
}

/// 10 秒の窓を数えるので、秒より細かく残す。
pub(crate) fn millis(at: OffsetDateTime) -> i64 {
    at.unix_timestamp() * 1000 + i64::from(at.millisecond())
}

fn from_millis(at: i64) -> Result<OffsetDateTime, sqlx::Error> {
    OffsetDateTime::from_unix_timestamp(at.div_euclid(1000))
        .map(|t| t + Duration::milliseconds(at.rem_euclid(1000)))
        .map_err(|e| sqlx::Error::Decode(e.into()))
}
