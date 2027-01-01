//! 収集の起こし口。設定は環境変数だけで渡す。

use std::process::ExitCode;
use std::sync::Arc;

use actions_stopwatch_collector::{Collector, Config};
use actions_stopwatch_store::Store;
use time::OffsetDateTime;
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> ExitCode {
    if std::env::args_os().len() > 1 {
        eprintln!("使い方: actions-stopwatch-collector（引数は取らない。環境変数で決める）");
        return ExitCode::from(2);
    }
    // 色の制御字は付けない（container の log を grep で読むため）。
    tracing_subscriber::fmt()
        .with_target(false)
        .with_ansi(false)
        .init();
    match collect().await {
        Ok(()) => {
            tracing::info!("stopped");
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn collect() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    // DB を開く前に受け始める。
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let store = Store::open(&config.db).await?;
    tracing::info!(
        "actions-stopwatch-collector {} db={} interval={} idle_interval={}",
        env!("CARGO_PKG_VERSION"),
        config.db.display(),
        config.interval,
        config.idle_interval,
    );
    let collector = Collector::new(config, store.clone(), Arc::new(OffsetDateTime::now_utc));
    // どこで止めても、取り終えた所までは DB に残っている。
    let signal = tokio::select! {
        ended = collector.run() => {
            store.close().await;
            return Ok(ended?);
        }
        _ = terminate.recv() => "SIGTERM",
        _ = interrupt.recv() => "SIGINT",
    };
    tracing::info!("signal {signal}");
    // 残せなくても止まる。次に起きた時に、途絶えた物として残る。
    if let Err(e) = store.collector_signalled(OffsetDateTime::now_utc()).await {
        tracing::warn!("止まったことを残せない: {e}");
    }
    store.close().await;
    Ok(())
}
