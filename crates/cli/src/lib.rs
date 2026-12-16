//! `actions-stopwatch` の命令の中身。出す字を返し、print は main.rs がする。

mod probe;

use std::path::{Path, PathBuf};

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::client::{Client, Error};
use actions_stopwatch_store::Store;
use clap::{Parser, Subcommand};
use time::{OffsetDateTime, UtcOffset};

use probe::Stopped;

/// GitHub Actions の待ちと実行の時間を測る。
#[derive(Debug, Parser)]
#[command(name = "actions-stopwatch", version)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// 直近の run をその場で GitHub に聞き、待ちと実行に分けて出す（公開の repo だけ）
    Probe {
        /// 測る repo（owner/name）
        repo: RepoName,
        /// 新しい方から何本の run を測るか。認証無しで GitHub に聞けるのは 1 時間に 60 回で、run 1 本に 1 回（流し直しがあれば、前の試みごとに 2 回ずつ足す）使う
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=50))]
        runs: u8,
        /// step ごとの時間も出す
        #[arg(long)]
        steps: bool,
        /// 測った run を、この SQLite の DB にも残す（file が無ければ作る）
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
    },
}

/// 命令の終わり方。途中で止まっても、そこまでに分かった分を出す。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub shown: String,
    pub error: Option<String>,
}

pub async fn run(cli: Cli, now: OffsetDateTime, offset: UtcOffset) -> Outcome {
    run_with(cli, &mut Client::new(), now, offset).await
}

/// `client` に聞く。試験では、偽の GitHub に聞く物を渡す。
pub async fn run_with(
    cli: Cli,
    client: &mut Client,
    now: OffsetDateTime,
    offset: UtcOffset,
) -> Outcome {
    match cli.command {
        Command::Probe {
            repo,
            runs,
            steps,
            save,
        } => {
            // 開けない file なら、GitHub に聞く回数を使う前に終わる。
            let store = match &save {
                Some(file) => match Store::open(file).await {
                    Ok(store) => Some(store),
                    Err(e) => {
                        return Outcome {
                            error: Some(in_file(file, &e)),
                            ..Outcome::default()
                        };
                    }
                },
                None => None,
            };
            let mut measured = Vec::new();
            let stopped = probe::measure(client, &repo, runs, store.as_ref(), &mut measured).await;
            if let Some(store) = store {
                store.close().await;
            }
            let error = stopped.err().map(|stopped| match stopped {
                Stopped::GitHub(e) => describe(&e, offset),
                Stopped::Db(e) => in_file(save.as_deref().unwrap_or(Path::new("")), &e),
            });
            let shown = if measured.is_empty() && error.is_some() {
                String::new()
            } else {
                probe::render(&measured, steps, now, offset)
            };
            Outcome { shown, error }
        }
    }
}

fn in_file(file: &Path, error: &actions_stopwatch_store::Error) -> String {
    format!("{}: {error}", file.display())
}

fn describe(error: &Error, offset: UtcOffset) -> String {
    match error
        .rate_limited_until()
        .and_then(|t| OffsetDateTime::from_unix_timestamp(t).ok())
    {
        Some(until) => format!("{error}。{} に戻る", probe::clock(until, offset)),
        None => error.to_string(),
    }
}

#[cfg(test)]
#[path = "../../github/tests/fake/mod.rs"]
mod fake;

#[cfg(test)]
mod tests {
    use super::*;
    use fake::{Fake, Reply};
    use time::macros::datetime;

    const RUNS: &str = r#"{"workflow_runs":[{
        "id":9,"path":".github/workflows/ci.yml","run_number":7,"run_attempt":2,"event":"push",
        "head_branch":"main","head_commit":null,"status":"completed","conclusion":"success",
        "html_url":"https://github.com/octo/hello/actions/runs/9",
        "created_at":"2026-12-17T00:00:00Z","run_started_at":"2026-12-17T00:00:00Z",
        "updated_at":"2026-12-17T00:01:00Z"}]}"#;

    #[tokio::test]
    async fn what_was_measured_before_a_refusal_is_shown_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db");
        let fake = Fake::start().await;
        fake.will(Reply::new(200, RUNS));
        fake.will(Reply::new(200, r#"{"total_count":0,"jobs":[]}"#));
        // 前の試みを聞く所で、使い切る。
        fake.will(
            Reply::new(403, "{}")
                .header("x-ratelimit-remaining", 0)
                .header("x-ratelimit-reset", 1_797_469_200),
        );
        let file = db.to_str().unwrap();
        let cli = Cli::parse_from(["actions-stopwatch", "probe", "octo/hello", "--save", file]);
        let now = datetime!(2026-12-17 00:02 UTC);
        let out = run_with(cli, &mut Client::at(&fake.base), now, UtcOffset::UTC).await;
        assert!(out.shown.contains("ci.yml #7 試み 2  通った"), "{out:?}");
        assert!(out.error.unwrap().contains("に戻る"));
        let runs = "/repos/octo/hello/actions/runs";
        let asked = [
            format!("{runs}?per_page=5"),
            format!("{runs}/9/attempts/2/jobs?per_page=100&page=1"),
            format!("{runs}/9/attempts/1"),
        ];
        assert_eq!(fake.paths(), asked);
        let kept = Store::open(&db).await.unwrap().attempts(9).await.unwrap();
        assert_eq!(kept.len(), 1);
    }
}
