//! `actions-stopwatch` の命令の中身。出す字を返し、print は main.rs がする。

mod probe;

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::client::{Client, Error};
use clap::{Parser, Subcommand};
use time::{OffsetDateTime, UtcOffset};

/// GitHub Actions の待ちと実行の時間を測る。
#[derive(Debug, Parser)]
#[command(name = "actions-stopwatch", version)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// 直近の run をその場で GitHub に聞き、待ちと実行に分けて出す（保存しない。公開の repo だけ）
    Probe {
        /// 測る repo（owner/name）
        repo: RepoName,
        /// 新しい方から何本の run を測るか。認証無しで GitHub に聞けるのは 1 時間に 60 回で、run 1 本に 1 回（流し直しがあれば、前の試みごとに 2 回ずつ足す）使う
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=50))]
        runs: u8,
        /// step ごとの時間も出す
        #[arg(long)]
        steps: bool,
    },
}

pub async fn run(cli: Cli, now: OffsetDateTime, offset: UtcOffset) -> Result<String, String> {
    match cli.command {
        Command::Probe { repo, runs, steps } => {
            let attempts = probe::fetch(&Client::new(), &repo, runs)
                .await
                .map_err(|e| describe(&e, offset))?;
            Ok(probe::render(&attempts, steps, now, offset))
        }
    }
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
