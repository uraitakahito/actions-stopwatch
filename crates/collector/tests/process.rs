//! 起こし口。測る repo が無いので、GitHub には聞かない。
#![allow(clippy::disallowed_methods)]

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

fn collector(db: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_actions-stopwatch-collector"));
    command
        .env_clear()
        .env("ACTIONS_STOPWATCH_DB", db)
        .env("ACTIONS_STOPWATCH_TOKEN", "ghs_secret")
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    command
}

#[tokio::test]
async fn stops_at_a_signal() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = collector(&dir.path().join("a.db")).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let started = lines.next_line().await.unwrap().unwrap();
    assert!(started.contains("actions-stopwatch-collector"), "{started}");

    let pid = child.id().unwrap().to_string();
    let sent = Command::new("kill").arg(pid).status().await.unwrap();
    assert!(sent.success());
    let ended = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
    assert!(ended.unwrap().unwrap().success());
    let mut rest = started;
    while let Some(line) = lines.next_line().await.unwrap() {
        rest.push_str(&line);
    }
    assert!(rest.contains("signal SIGTERM") && rest.contains("stopped"));
    assert!(!rest.contains("ghs_secret"));
}

#[tokio::test]
async fn refuses_to_start_without_a_db_or_with_arguments() {
    let output = collector(Path::new("")).output().await.unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stdout).contains("ACTIONS_STOPWATCH_DB"));
    let output = collector(Path::new("a.db"))
        .arg("x")
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}
