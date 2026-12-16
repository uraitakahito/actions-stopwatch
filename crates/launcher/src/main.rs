//! container の起動役。隣に置いた server と収集を起こし、どちらかが落ちたら起こし直す。
//! 止める合図（SIGTERM・SIGINT）は 2 つに渡し、終わるのを待って自分も終わる。
//! 2 つを 1 つの container に入れるのは、SQLite の WAL を container をまたいで使えないため。

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;
use tokio::time::{Instant, sleep, timeout};

const SERVER: &str = "actions-stopwatch-server";
const COLLECTOR: &str = "actions-stopwatch-collector";

/// 起こし直すまでの間。続けて落ちる間は、倍ずつ延ばす。
const SHORTEST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(60);
/// これだけ動いていたら、続けて落ちているとは見ない。
const STEADY: Duration = Duration::from_secs(60);
/// 合図を渡してから、終わるのを待つ長さ。`container stop` が待つ 5 秒より短くする。
const GRACE: Duration = Duration::from_secs(4);

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    if std::env::args_os().len() > 1 {
        eprintln!(
            "使い方: actions-stopwatch-launcher（引数は取らない。環境変数は 2 つにそのまま渡る）"
        );
        return ExitCode::from(2);
    }
    // 色の制御字は付けない（container の log を grep で読むため）。
    tracing_subscriber::fmt()
        .with_target(false)
        .with_ansi(false)
        .init();
    match launch().await {
        Ok(()) => {
            tracing::info!("launcher stopped");
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn launch() -> std::io::Result<()> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let me = std::env::current_exe()?;
    let (stop, stopping) = watch::channel(false);
    let signalled = async {
        let name = tokio::select! {
            _ = terminate.recv() => "SIGTERM",
            _ = interrupt.recv() => "SIGINT",
        };
        tracing::info!("signal {name}");
        stop.send_replace(true);
    };
    tokio::join!(
        signalled,
        keep(me.with_file_name(SERVER), stopping.clone()),
        keep(me.with_file_name(COLLECTOR), stopping),
    );
    Ok(())
}

/// 止める合図まで、`program` を動かし続ける。
async fn keep(program: PathBuf, mut stopping: watch::Receiver<bool>) {
    let name = program.file_name().unwrap_or_default().display();
    let mut pause = SHORTEST;
    loop {
        let started = Instant::now();
        match Command::new(&program).kill_on_drop(true).spawn() {
            Ok(mut child) => {
                tracing::info!(
                    "{name} を起こした（pid {}）",
                    child.id().unwrap_or_default()
                );
                tokio::select! {
                    ended = child.wait() => match ended {
                        Ok(status) => tracing::warn!("{name} が終わった（{status}）"),
                        Err(e) => tracing::warn!("{name} の終わりを読めない: {e}"),
                    },
                    _ = stopping.wait_for(|stop| *stop) => return end(child, &program).await,
                }
            }
            Err(e) => tracing::error!("{name} を起こせない: {e}"),
        }
        if started.elapsed() >= STEADY {
            pause = SHORTEST;
        }
        tracing::info!("{name} を {} 秒後に起こし直す", pause.as_secs());
        tokio::select! {
            () = sleep(pause) => {}
            _ = stopping.wait_for(|stop| *stop) => return,
        }
        pause = (pause * 2).min(LONGEST);
    }
}

async fn end(mut child: Child, program: &std::path::Path) {
    let name = program.file_name().unwrap_or_default().display();
    // 番号が無いのは、もう終わっている時だけ。
    let pid = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
    if let Some(pid) = pid
        && let Err(e) = kill_process(pid, Signal::TERM)
    {
        tracing::warn!("{name} に合図を渡せない: {e}");
    }
    match timeout(GRACE, child.wait()).await {
        Ok(Ok(status)) => tracing::info!("{name} が終わった（{status}）"),
        Ok(Err(e)) => tracing::warn!("{name} の終わりを読めない: {e}"),
        Err(_) => {
            tracing::warn!("{name} が {} 秒で終わらないので、落とす", GRACE.as_secs());
            if let Err(e) = child.kill().await {
                tracing::warn!("{name} を落とせない: {e}");
            }
        }
    }
}
