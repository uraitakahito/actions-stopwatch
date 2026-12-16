//! 起動役を、server と収集の代わりの script の隣に置いて起こす。

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::process::{Child, Command};
use tokio::time::sleep;

/// 起きたことを書き、合図を受けたらそう書いて終わる。
const OBEYS: &str = "obeys.sh";
/// 合図を受けても終わらない。
const STUBBORN: &str = "stubborn.sh";
/// 起きてすぐ落ちる。
const DIES: &str = "dies.sh";

/// 起こす物は、試験の中で書かない。書いている間に並んで走る試験が fork すると、書き込みの fd が
/// 子に残り、Linux では起こせなくなる（Text file busy）。
async fn launch(server: &str, collector: &str) -> (TempDir, Child) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let programs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs");
    for (name, program) in [
        ("actions-stopwatch-server", server),
        ("actions-stopwatch-collector", collector),
    ] {
        tokio::fs::symlink(programs.join(program), dir.path().join(name))
            .await
            .unwrap();
    }
    // 起動役は自分の隣の 2 つを起こす。symlink では元の場所の隣を見るので、hard link にする。
    let launcher = dir.path().join("launcher");
    tokio::fs::hard_link(env!("CARGO_BIN_EXE_actions-stopwatch-launcher"), &launcher)
        .await
        .unwrap();
    let child = Command::new(launcher)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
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
    let (dir, mut launcher) = launch(OBEYS, DIES).await;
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
