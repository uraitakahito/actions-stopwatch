//! `actions-stopwatch` の命令の中身。出す字を返し、print は main.rs がする。

mod api;
mod check_app;
mod probe;

use std::path::{Path, PathBuf};

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::client::{Client, Error};
use actions_stopwatch_store::Store;
use clap::{Args, Parser, Subcommand};
use time::{OffsetDateTime, UtcOffset};

use api::Api;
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
    /// GitHub App の認証を確かめ、残りの回数と権限を出す
    CheckApp {
        #[command(flatten)]
        app: AppArgs,
        /// App が入っているかを見る repo（owner/name）。1 つでも入っていなければ、失敗で終わる
        repos: Vec<RepoName>,
    },
    /// 測る repo を足す・並べる・外す（API の server に頼む）
    Repo {
        #[command(subcommand)]
        command: RepoCommand,
    },
    /// 残した run を、新しい順に並べる（API の server に聞く）
    Runs {
        #[command(flatten)]
        api: ApiArgs,
        /// この repo の run だけ（owner/name）
        #[arg(long)]
        repo: Option<RepoName>,
        /// 新しい方から何本まで（流し直した run は、試みごとに 1 本）
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=1000))]
        limit: u16,
    },
    /// 収集が動いているか・待っているか・止まっているかと、repo ごとの一覧の取れ具合を出す（API の server に聞く）
    Status {
        #[command(flatten)]
        api: ApiArgs,
    },
}

#[derive(Debug, Subcommand)]
enum RepoCommand {
    /// 測る repo を足す（もう足してあれば、何も変わらない）
    Add {
        #[command(flatten)]
        api: ApiArgs,
        /// 足す repo（owner/name）
        repo: RepoName,
    },
    /// 記録のある repo を並べる
    List {
        #[command(flatten)]
        api: ApiArgs,
    },
    /// 測るのをやめ、その repo の記録もみな消す（戻せない）
    Remove {
        #[command(flatten)]
        api: ApiArgs,
        /// 外す repo（owner/name）
        repo: RepoName,
        /// 記録もみな消してよい（付けなければ、何もせずに終わる）
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Args)]
struct ApiArgs {
    /// API の server の URL
    #[arg(
        long = "api",
        value_name = "URL",
        env = "ACTIONS_STOPWATCH_URL",
        default_value = "http://127.0.0.1:8809"
    )]
    url: String,
}

#[derive(Debug, Args)]
struct AppArgs {
    /// GitHub App の App ID
    // 数にするのは check_app。ここで数にすると、間違えて渡された鍵の中身を clap が誤りの文に出す。
    #[arg(
        long,
        env = "ACTIONS_STOPWATCH_APP_ID",
        hide_env_values = true,
        allow_hyphen_values = true
    )]
    app_id: String,
    /// GitHub App の秘密鍵（GitHub が落とす .pem）の file
    // 間違えて鍵の中身を渡されても、clap に出させない（環境変数の値も、`-` で始まる「知らない引数」も）。
    #[arg(
        long,
        value_name = "FILE",
        env = "ACTIONS_STOPWATCH_APP_KEY_FILE",
        hide_env_values = true,
        allow_hyphen_values = true
    )]
    app_key_file: PathBuf,
}

/// 命令の終わり方。途中で止まっても、そこまでに分かった分を出す。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub shown: String,
    pub error: Option<String>,
}

impl From<Result<String, String>> for Outcome {
    fn from(result: Result<String, String>) -> Self {
        match result {
            Ok(shown) => Self { shown, error: None },
            Err(e) => Self {
                error: Some(e),
                ..Self::default()
            },
        }
    }
}

pub async fn run(cli: Cli, now: OffsetDateTime, offset: UtcOffset) -> Outcome {
    run_with(cli, Client::new(), now, offset).await
}

/// `client` に聞く。試験では、偽の GitHub に聞く物を渡す。
pub async fn run_with(
    cli: Cli,
    mut client: Client,
    now: OffsetDateTime,
    offset: UtcOffset,
) -> Outcome {
    match cli.command {
        Command::CheckApp { app, repos } => check_app::run(&app, &repos, client, offset).await,
        Command::Repo { command } => repo(command, offset).await.into(),
        Command::Runs { api, repo, limit } => match Api::new(&api.url) {
            Ok(api) => api.runs(repo.as_ref(), limit, offset).await,
            Err(e) => Err(e),
        }
        .into(),
        Command::Status { api } => match Api::new(&api.url) {
            Ok(api) => api.status(offset).await,
            Err(e) => Err(e),
        }
        .into(),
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
            let stopped =
                probe::measure(&mut client, &repo, runs, store.as_ref(), &mut measured).await;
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

async fn repo(command: RepoCommand, offset: UtcOffset) -> Result<String, String> {
    match command {
        RepoCommand::Add { api, repo } => Api::new(&api.url)?.add_repo(&repo, offset).await,
        RepoCommand::List { api } => Api::new(&api.url)?.list_repos(offset).await,
        RepoCommand::Remove {
            repo, yes: false, ..
        } => Err(format!(
            "何も消していない。{repo} を外すと、残した run の記録もみな消え、戻せない。よければ --yes を付けて打ち直す"
        )),
        RepoCommand::Remove {
            api,
            repo,
            yes: true,
        } => Api::new(&api.url)?.remove_repo(&repo).await,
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
#[path = "../../github/tests/fake/key.rs"]
mod fake_key;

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
        let out = run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await;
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

    const PASTED: &str = "-----BEGIN RSA PRIVATE KEY-----\nhimitsu\n";

    #[tokio::test]
    async fn a_key_given_as_the_app_id_is_not_shown() {
        let args = [
            "actions-stopwatch",
            "check-app",
            "--app-key-file=x",
            "--app-id",
        ];
        let cli = Cli::try_parse_from(args.into_iter().chain([PASTED])).unwrap();
        let client = Client::at("http://127.0.0.1:1");
        let out = run_with(cli, client, OffsetDateTime::now_utc(), UtcOffset::UTC).await;
        let error = out.error.unwrap();
        assert!(
            error.contains("App ID は数字") && !error.contains("himitsu"),
            "{error}"
        );
    }

    async fn check_app(fake: &Fake, key_file: &Path) -> Outcome {
        let cli = Cli::parse_from([
            "actions-stopwatch",
            "check-app",
            "--app-id=42",
            "--app-key-file",
            key_file.to_str().unwrap(),
            "octo/Hello",
            "octo/other",
        ]);
        let now = OffsetDateTime::now_utc();
        run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await
    }

    #[tokio::test]
    async fn check_app_tells_how_far_it_went_without_showing_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join("app.pem");
        let fake = Fake::start().await;

        let out = check_app(&fake, &key_file).await;
        assert!(out.error.unwrap().contains("鍵の file を読めない"));
        // path の代わりに、鍵の中身を渡した。
        let pasted = Path::new(PASTED);
        let error = check_app(&fake, pasted).await.error.unwrap();
        assert!(error.contains("path を渡す") && !error.contains("himitsu"));
        tokio::fs::write(&key_file, "himitsu").await.unwrap();
        let error = check_app(&fake, &key_file).await.error.unwrap();
        assert!(error.contains("秘密鍵（RSA の PEM）として読めない") && !error.contains("himitsu"));
        assert!(fake.heard().is_empty());

        let pem = fake_key::pem(&["2048"]).await;
        tokio::fs::write(&key_file, pem).await.unwrap();
        fake.will(Reply::new(401, "{}"));
        let error = check_app(&fake, &key_file).await.error.unwrap();
        assert!(error.contains("認証を断った"), "{error}");

        fake.will(Reply::new(200, r#"[{"id":5}]"#));
        fake.will(Reply::new(
            201,
            r#"{"token":"ghs_himitsu","expires_at":"2099-01-01T00:00:00Z","permissions":{"actions":"read","contents":"write"}}"#,
        ));
        fake.will(Reply::new(
            200,
            r#"{"resources":{"core":{"limit":5000,"remaining":4990,"reset":1797469200}}}"#,
        ));
        fake.will(Reply::new(
            200,
            r#"{"total_count":1,"repositories":[{"full_name":"octo/hello"}]}"#,
        ));
        let out = check_app(&fake, &key_file).await;
        assert_eq!(
            out.error.unwrap(),
            "App に要らない権限: contents:write\nApp が入っていない repo: octo/other"
        );
        assert!(out.shown.contains("4990 / 5000"), "{}", out.shown);
        assert!(
            out.shown.contains("権限: actions:read contents:write\n"),
            "{}",
            out.shown
        );
        assert!(out.shown.ends_with("  ○ octo/Hello\n  × octo/other\n"));
        assert!(!out.shown.contains("himitsu"));
    }
}
