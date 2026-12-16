//! API の server を起こす binary。
//! - DB の path は `ACTIONS_STOPWATCH_DB`（必ず渡す）、待ち受ける所は `ACTIONS_STOPWATCH_LISTEN`（既定 `127.0.0.1:8809`）。
//! - 止める合図（SIGTERM・SIGINT）で新しい要求を断り、走っている物を終えてから閉じる（3 秒まで待つ）。
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use actions_stopwatch_server::app;
use actions_stopwatch_store::Store;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::oneshot;

const DB: &str = "ACTIONS_STOPWATCH_DB";
const LISTEN: &str = "ACTIONS_STOPWATCH_LISTEN";
/// 走っている要求を待つ長さ。起動役（crates/launcher）が待つ長さより短くする。
const DRAIN: Duration = Duration::from_secs(3);

#[tokio::main]
async fn main() -> ExitCode {
    if std::env::args_os().len() > 1 {
        eprintln!("使い方: actions-stopwatch-server（引数は取らない。{DB}・{LISTEN} で決める）");
        return ExitCode::from(2);
    }
    // 色の制御字は付けない（container の log を grep で読むため）。
    tracing_subscriber::fmt()
        .with_target(false)
        .with_ansi(false)
        .init();
    match serve().await {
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

/// 起きて、止める合図まで受け続ける。
async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    // 空の字は、渡していないのと同じに扱う（渡す側の変数が空だった時に、こうなる）。
    let path = std::env::var_os(DB)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| format!("{DB} に DB の path を渡す"))?;
    let listen = std::env::var(LISTEN).unwrap_or_else(|_| "127.0.0.1:8809".to_owned());
    // DB を開いている間に届いた合図も取りこぼさないよう、受け口を先に作る。
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let store = Store::open(Path::new(&path)).await?;
    let listener = tokio::net::TcpListener::bind(&listen).await?;
    // port を 0 にして空いた port を取らせた時も、取れた port が読める。
    tracing::info!(
        "actions-stopwatch {} listen={} db={}",
        env!("CARGO_PKG_VERSION"),
        listener.local_addr()?,
        path.display()
    );
    let (signalled, draining) = oneshot::channel();
    let serving = axum::serve(listener, app(store.clone())).with_graceful_shutdown(async move {
        let name = tokio::select! {
            _ = term.recv() => "SIGTERM",
            _ = int.recv() => "SIGINT",
        };
        tracing::info!("signal {name}");
        let _ = signalled.send(());
    });
    tokio::select! {
        served = async { serving.await } => served?,
        // 送りかけのまま黙った要求が 1 つあるだけで、止まれなくなる。
        () = async {
            let _ = draining.await;
            tokio::time::sleep(DRAIN).await;
        } => tracing::warn!("走っている要求が {} 秒で終わらないので、閉じる", DRAIN.as_secs()),
    }
    store.close().await;
    Ok(())
}
