//! 起こし口と止まり方。
#![allow(clippy::disallowed_methods)]

use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::Command;

#[tokio::test]
async fn stops_even_while_a_request_is_left_half_sent() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_actions-stopwatch-server"))
        .env_clear()
        .env("ACTIONS_STOPWATCH_DB", dir.path().join("a.db"))
        .env("ACTIONS_STOPWATCH_LISTEN", "127.0.0.1:0")
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let started = lines.next_line().await.unwrap().unwrap();
    let address = started
        .split_whitespace()
        .find_map(|word| word.strip_prefix("listen="))
        .unwrap();

    // 本文の長さだけ告げて、本文を送らない。server が受けたことは、続けてよいという答えで分かる。
    let mut asking = TcpStream::connect(address).await.unwrap();
    let head = "PUT /api/repos/a/b HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
                Content-Length: 10\r\nExpect: 100-continue\r\n\r\n";
    asking.write_all(head.as_bytes()).await.unwrap();
    let mut answer = String::new();
    let waited = BufReader::new(&mut asking);
    tokio::time::timeout(Duration::from_secs(10), { waited }.read_line(&mut answer))
        .await
        .unwrap()
        .unwrap();
    assert!(answer.starts_with("HTTP/1.1 100"), "{answer}");

    let asked = Instant::now();
    let pid = child.id().unwrap().to_string();
    assert!(
        Command::new("kill")
            .arg(pid)
            .status()
            .await
            .unwrap()
            .success()
    );
    let ended = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
    assert!(ended.unwrap().unwrap().success());
    // 待ちきってから閉じる。起動役は 4 秒で落とす。
    let took = asked.elapsed();
    assert!(
        took > Duration::from_secs(2) && took < Duration::from_secs(4),
        "{took:?}"
    );
}
