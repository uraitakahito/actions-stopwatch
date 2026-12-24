//! 収集の状態を残し、読む。

use actions_stopwatch_core::collector::{
    self, Event, Input, LOST_AFTER, Pause, Reason, State, from_word, word,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};
use time::{Duration, OffsetDateTime};

use crate::{Error, Store, instant, maybe_instant, seconds};

/// 収集の今の様子。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    pub event: Event,
    pub heartbeat: OffsetDateTime,
}

/// 状態の変わった所と、その番号（ページの続きは、番号の小さい方へ）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Numbered {
    pub id: i64,
    pub event: Event,
}

impl Store {
    /// 収集が起きた。前の収集が合図なしに止まっていれば、それも残す。
    pub async fn collector_started(&self, now: OffsetDateTime) -> Result<(), Error> {
        self.alive(now, true).await
    }

    /// 収集が動いている。長く途絶えた後（計算機が眠っていた など）なら、止まっていた間も残す。
    pub async fn collector_beat(&self, now: OffsetDateTime) -> Result<(), Error> {
        self.alive(now, false).await
    }

    /// 送れないので待つ。同じ訳で待ちが延びただけなら、また送れる時刻だけを書き替える。
    pub async fn collector_held(&self, pause: Pause, now: OffsetDateTime) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let event = Event::waiting(now, pause);
        match latest(&mut tx).await? {
            Some(Numbered { id, event: last })
                if (last.state, last.reason, last.window)
                    == (event.state, event.reason, event.window) =>
            {
                sqlx::query("update collector_events set resumes_at = ?2 where id = ?1")
                    .bind(id)
                    .bind(seconds(pause.until))
                    .execute(&mut *tx)
                    .await?;
            }
            last => {
                let mut state = state_of(last);
                // 入れ替えで、前の収集が後から「止まった」と残した。
                if state == State::Stopped {
                    let running = Event::new(now, State::Running, None);
                    push(&mut tx, state, Input::Started, running).await?;
                    state = State::Running;
                }
                push(&mut tx, state, Input::Held, event).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// 送れるようになった。待っていなければ、何もしない。
    pub async fn collector_resumed(&self, now: OffsetDateTime) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let state = state_of(latest(&mut tx).await?);
        if state == State::Waiting {
            let event = Event::new(now, State::Running, None);
            push(&mut tx, state, Input::Resumed, event).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// 止める合図で終わる。
    pub async fn collector_signalled(&self, now: OffsetDateTime) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let state = state_of(latest(&mut tx).await?);
        // 起きたことを残す前に、合図が来た。
        if state != State::Stopped {
            let event = Event::new(now, State::Stopped, Some(Reason::Signal));
            push(&mut tx, state, Input::Signalled, event).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// 収集の、`now` の様子。1 度も起きていなければ `None`。
    pub async fn collector(&self, now: OffsetDateTime) -> Result<Option<Standing>, Error> {
        let mut tx = self.pool.begin().await?;
        let (Some(last), Some(heartbeat)) = (latest(&mut tx).await?, heartbeat(&mut tx).await?)
        else {
            return Ok(None);
        };
        Ok(Some(Standing {
            event: last.event.seen_at(heartbeat, now),
            heartbeat,
        }))
    }

    /// 状態の変わった所を、新しい順に `limit` 件まで。`before` を渡すと、その番号より前から。
    pub async fn collector_events(
        &self,
        before: Option<i64>,
        limit: u32,
    ) -> Result<Vec<Numbered>, Error> {
        let rows = sqlx::query(
            "select * from collector_events where ?1 is null or id < ?1 order by id desc limit ?2",
        )
        .bind(before)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(read).collect::<Result<_, _>>()?)
    }

    async fn alive(&self, now: OffsetDateTime, starting: bool) -> Result<(), Error> {
        let mut tx = self.pool.begin_with("begin immediate").await?;
        let mut state = state_of(latest(&mut tx).await?);
        if let Some(heartbeat) = heartbeat(&mut tx).await?
            && state != State::Stopped
            && (starting || now - heartbeat > LOST_AFTER)
        {
            let lost = Event::new(heartbeat, State::Stopped, Some(Reason::HeartbeatLost));
            push(&mut tx, state, Input::Lost, lost).await?;
            state = State::Stopped;
        }
        sqlx::query(
            "insert into collector_heartbeat(id, at) values (1, ?1)
             on conflict do update set at = excluded.at",
        )
        .bind(seconds(now))
        .execute(&mut *tx)
        .await?;
        if state == State::Stopped {
            let running = Event::new(now, State::Running, None);
            push(&mut tx, state, Input::Started, running).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// 1 度も起きていなければ、止まっている。
fn state_of(last: Option<Numbered>) -> State {
    last.map_or(State::Stopped, |last| last.event.state)
}

/// `from` から `input` で移った先を残す。表に無い移り変わりは、誤り。
async fn push(
    db: &mut SqliteConnection,
    from: State,
    input: Input,
    event: Event,
) -> Result<(), sqlx::Error> {
    let state = collector::next(from, input).map_err(|e| sqlx::Error::Encode(e.into()))?;
    sqlx::query(
        "insert into collector_events(at, state, reason, window, resumes_at) values (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(seconds(event.at))
    .bind(word(state))
    .bind(event.reason.map(Reason::as_str))
    .bind(event.window.map(Duration::whole_seconds))
    .bind(event.resumes_at.map(seconds))
    .execute(db)
    .await?;
    Ok(())
}

async fn latest(db: &mut SqliteConnection) -> Result<Option<Numbered>, sqlx::Error> {
    sqlx::query("select * from collector_events order by id desc limit 1")
        .fetch_optional(db)
        .await?
        .as_ref()
        .map(read)
        .transpose()
}

async fn heartbeat(db: &mut SqliteConnection) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query("select at from collector_heartbeat")
        .fetch_optional(db)
        .await?
        .map(|row| instant(&row, "at"))
        .transpose()
}

fn read(row: &SqliteRow) -> Result<Numbered, sqlx::Error> {
    let unknown = |word: &str| sqlx::Error::Decode(format!("知らない語: {word}").into());
    let state: &str = row.try_get("state")?;
    let reason: Option<&str> = row.try_get("reason")?;
    Ok(Numbered {
        id: row.try_get("id")?,
        event: Event {
            at: instant(row, "at")?,
            state: from_word(state).ok_or_else(|| unknown(state))?,
            reason: reason
                .map(|word| Reason::from_word(word).ok_or_else(|| unknown(word)))
                .transpose()?,
            window: row
                .try_get::<Option<i64>, _>("window")?
                .map(Duration::seconds),
            resumes_at: maybe_instant(row, "resumes_at")?,
        },
    })
}
