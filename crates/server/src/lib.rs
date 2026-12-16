//! actions-stopwatch の API の server。
//!
//! 定義（model/）から作った骨（crates/actions-stopwatch-sdk/）に処理を入れ、守りの層（`guard`）を前に掛ける。
//! 読み書きするのは DB だけで、GitHub には聞かない。
mod collector;
mod errors;
mod generated;
mod guard;
mod repos;
mod runs;

use std::time::Duration;

use actions_stopwatch_sdk::error::GetHealthError;
use actions_stopwatch_sdk::input::GetHealthInput;
use actions_stopwatch_sdk::output::GetHealthOutput;
use actions_stopwatch_sdk::{ActionsStopwatch, ActionsStopwatchConfig};
use actions_stopwatch_store::Store;
use axum::Router;
use axum::middleware;
use time::OffsetDateTime;
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;

use crate::generated::Generated;

/// 1 つの要求にかけてよい長さ。過ぎれば 503 `Unavailable` で返す。
/// repo を消すのも、この中で終える（試み 3 万・step 96 万行で 1 秒ほど）。終わらなければ、消しは元に戻る。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// 本文の上限。本文のある操作は無いので小さい。超えれば 413 `PayloadTooLarge` で返す。
pub const BODY_LIMIT: usize = 64 * 1024;

/// 動かす Router。
pub fn app(store: Store) -> Router {
    // 操作ごとに、同じ DB を渡す。
    macro_rules! with_store {
        ($handler:path) => {{
            let store = store.clone();
            move |input| $handler(store.clone(), input)
        }};
    }
    let generated = ActionsStopwatch::builder(ActionsStopwatchConfig::builder().build())
        .get_health(get_health)
        .put_repo(with_store!(repos::put_repo))
        .list_repos(with_store!(repos::list_repos))
        .remove_repo(with_store!(repos::remove_repo))
        .list_runs(with_store!(runs::list_runs))
        .get_run(with_store!(runs::get_run))
        .list_run_timelines(with_store!(runs::list_run_timelines))
        .get_collector_state(with_store!(collector::get_collector_state))
        .list_collector_events(with_store!(collector::list_collector_events))
        .build()
        .expect("どの操作にも handler がある");
    Router::new()
        .fallback_service(Generated::new(generated))
        .layer(middleware::from_fn(guard::limit))
        .layer(middleware::from_fn_with_state(
            REQUEST_TIMEOUT,
            guard::timeout,
        ))
        .layer(middleware::from_fn(guard::guard))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        // 一番外に置く。guard が断った答えにも付く。
        .layer(middleware::from_fn(guard::stamp))
}

async fn get_health(_: GetHealthInput) -> Result<GetHealthOutput, GetHealthError> {
    Ok(GetHealthOutput {
        status: "ok".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        now: datetime(OffsetDateTime::now_utc()),
    })
}

fn datetime(at: OffsetDateTime) -> aws_smithy_types::DateTime {
    aws_smithy_types::DateTime::from_secs_and_nanos(at.unix_timestamp(), at.nanosecond())
}
