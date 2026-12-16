//! GitHub に送った要求の記録と、次に送ってよい時。

use actions_stopwatch_core::pace::{Hold, Limit, Reply, WINDOWS, Wait, reply_hold, window_wait};
use sqlx::Row;
use time::{Duration, OffsetDateTime};

use crate::{Error, Store};

impl Store {
    /// 今送ってよければ、送ったと残す。だめなら、残さずに待ちを返す。
    ///
    /// 送る前に残すので、送った直後に落ちても数は少なくならない。見るのと残すのは 1 つの鍵の中なので、
    /// 2 つの process が同時に聞いても越えない。
    pub async fn admit_call(&self, now: OffsetDateTime) -> Result<Result<(), Wait>, Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        if let Some(row) = sqlx::query("select until, reason from api_hold")
            .fetch_optional(&mut *tx)
            .await?
        {
            let until = from_millis(row.try_get("until")?)?;
            if until > now {
                let limit = limit_from_word(row.try_get("reason")?);
                return Ok(Err(Hold { until, limit }.into()));
            }
        }
        let longest = WINDOWS.iter().map(|w| w.length).max().unwrap_or_default();
        sqlx::query("delete from api_calls where at <= ?1")
            .bind(millis(now - longest))
            .execute(&mut *tx)
            .await?;
        let sent = sqlx::query_scalar("select at from api_calls order by at")
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .map(from_millis)
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(wait) = window_wait(&WINDOWS, &sent, now) {
            return Ok(Err(wait));
        }
        sqlx::query("insert into api_calls(at) values (?1)")
            .bind(millis(now))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Ok(()))
    }

    /// GitHub の答えを受け取る。次に送るまで待つなら、残して返す。
    pub async fn settle_call(
        &self,
        reply: &Reply,
        now: OffsetDateTime,
    ) -> Result<Option<Hold>, Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let refusals: u32 = sqlx::query_scalar("select refusals from api_hold")
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or(0);
        let hold = reply_hold(reply, refusals, now);
        match hold {
            Some(Hold { until, limit }) => {
                let refusals = match limit {
                    Limit::Refused => refusals.saturating_add(1),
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
fn millis(at: OffsetDateTime) -> i64 {
    at.unix_timestamp() * 1000 + i64::from(at.millisecond())
}

fn from_millis(at: i64) -> Result<OffsetDateTime, sqlx::Error> {
    OffsetDateTime::from_unix_timestamp(at.div_euclid(1000))
        .map(|t| t + Duration::milliseconds(at.rem_euclid(1000)))
        .map_err(|e| sqlx::Error::Decode(e.into()))
}
