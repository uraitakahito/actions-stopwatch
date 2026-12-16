//! 起動役を、server と収集の代わりの script の隣に置いて起こす。

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::process::{Child, Command};
use tokio::time::sleep;

/// 起きたことを書き、合図を受けたらそう書いて終わる。
const OBEYS: &str = r#"trap 'echo stopped >> "$0.log"; exit 0' TERM
echo "started $$" >> "$0.log"
while :; do sleep 0.05; done"#;
/// 合図を受けても終わらない。
const STUBBORN: &str = r#"trap '' TERM
echo "started $$" >> "$0.log"
while :; do sleep 0.05; done"#;

async fn script(dir: &TempDir, name: &str, body: &str) {
    let path = dir.path().join(name);
    tokio::fs::write(&path, format!("#!/bin/sh\n{body}\n"))
        .await
        .unwrap();
    let executable = std::fs::Permissions::from_mode(0o755);
    tokio::fs::set_permissions(&path, executable).await.unwrap();
}

async fn launch(server: &str, collector: &str) -> (TempDir, Child) {
    let dir = tempfile::tempdir().unwrap();
    script(&dir, "actions-stopwatch-server", server).await;
    script(&dir, "actions-stopwatch-collector", collector).await;
    let launcher = dir.path().join("launcher");
    tokio::fs::copy(env!("CARGO_BIN_EXE_actions-stopwatch-launcher"), &launcher)
        .await
        .unwrap();
    let child = Command::new(launcher)
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    (dir, child)
}

async fn lines(dir: &Path, name: &str) -> Vec<String> {
    let log = dir.join(format!("{name}.log"));
    let text = tokio::fs::read_to_string(log).await.unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

/// `name` が `count` 行書くまで待つ。
async fn wait_for(dir: &Path, name: &str, count: usize) -> Vec<String> {
    for _ in 0..200 {
        let lines = lines(dir, name).await;
        if lines.len() >= count {
            return lines;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("{name} が {count} 行書かない");
}

async fn kill(signal: &str, pid: &str) {
    let mut kill = Command::new("kill").args([signal, pid]).spawn().unwrap();
    assert!(kill.wait().await.unwrap().success());
}

#[tokio::test]
async fn starts_the_one_that_died_again_and_passes_the_signal_to_both() {
    let (dir, mut launcher) = launch(OBEYS, OBEYS).await;
    let server = wait_for(dir.path(), "actions-stopwatch-server", 1).await;
    let collector = wait_for(dir.path(), "actions-stopwatch-collector", 1).await;

    kill("-KILL", collector[0].strip_prefix("started ").unwrap()).await;
    let again = wait_for(dir.path(), "actions-stopwatch-collector", 2).await;
    assert!(
        again[1].starts_with("started ") && again[1] != again[0],
        "{again:?}"
    );
    // もう片方は、そのまま動いている。
    assert_eq!(lines(dir.path(), "actions-stopwatch-server").await, server);

    kill("-TERM", &launcher.id().unwrap().to_string()).await;
    assert!(launcher.wait().await.unwrap().success());
    for name in ["actions-stopwatch-server", "actions-stopwatch-collector"] {
        assert_eq!(
            lines(dir.path(), name).await.last().unwrap(),
            "stopped",
            "{name}"
        );
    }
}

#[tokio::test]
async fn does_not_wait_forever_for_one_that_ignores_the_signal() {
    let (dir, mut launcher) = launch(OBEYS, STUBBORN).await;
    wait_for(dir.path(), "actions-stopwatch-server", 1).await;
    wait_for(dir.path(), "actions-stopwatch-collector", 1).await;

    let asked = Instant::now();
    kill("-TERM", &launcher.id().unwrap().to_string()).await;
    assert!(launcher.wait().await.unwrap().success());
    // `container stop` は 5 秒で諦める。
    assert!(
        asked.elapsed() < Duration::from_secs(5),
        "{:?}",
        asked.elapsed()
    );
}

#[tokio::test]
async fn stops_at_once_while_it_waits_to_start_one_again() {
    let (dir, mut launcher) = launch(OBEYS, r#"echo started >> "$0.log"; exit 1"#).await;
    wait_for(dir.path(), "actions-stopwatch-server", 1).await;
    // 続けて落ちる間は、起こし直すまでの間が延びる（1 秒・2 秒・4 秒）。
    wait_for(dir.path(), "actions-stopwatch-collector", 3).await;

    let asked = Instant::now();
    kill("-TERM", &launcher.id().unwrap().to_string()).await;
    assert!(launcher.wait().await.unwrap().success());
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "{:?}",
        asked.elapsed()
    );
}
