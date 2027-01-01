//! `actions-stopwatch` の命令の中身。出す字を返し、print は main.rs がする。

mod api;
mod check_app;
mod private;
mod probe;
mod sync;

use std::path::{Path, PathBuf};

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::auth::{App, Auth};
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
    /// 直近の run をその場で GitHub に聞き、待ちと実行に分けて出す（認証なしで測れるのは公開の repo だけ。--app で GitHub App として認証すると、App を入れた公開でない repo も測れる）
    Probe {
        /// 測る repo（owner/name）
        repo: RepoName,
        /// 新しい方から何本の run を測るか。認証なしで GitHub に聞けるのは 1 時間に 60 回（App なら 5000 回）で、run 1 本に 1 回（再実行した分は、別に 2 回ずつ足す）使う
        #[arg(short = 'L', long, default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=50))]
        limit: u8,
        /// `--limit` の前の名。当分は受け、替わったことを伝える（help には出さない）
        #[arg(long, hide = true, conflicts_with = "limit", value_parser = clap::value_parser!(u8).range(1..=50))]
        runs: Option<u8>,
        /// step ごとの時間も出す
        #[arg(long)]
        steps: bool,
        /// 測った run を、この SQLite の DB にも残す（file が無ければ作る）
        #[arg(long, value_name = "FILE")]
        save: Option<PathBuf>,
        #[command(flatten)]
        app: ProbeAppArgs,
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
        /// 新しい方から何本まで（同じ run でも、再実行した分は別の 1 本と数える）
        #[arg(short = 'L', long, default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=1000))]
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
    /// GitHub App を入れた repo のうち、期間の内に run のあった物を、測る repo に足す（測っている repo は飛ばし、外しはしない）。App を入れていない repo は見ない
    Sync {
        #[command(flatten)]
        api: ApiArgs,
        #[command(flatten)]
        app: AppArgs,
        /// run を探す期間（今から遡る）。repo ごとに、いちばん新しい run の作られた時か始まった時で見る
        #[arg(long, value_enum, value_name = "PERIOD")]
        active: sync::Active,
        /// 足す repo を出すだけで、足さない
        #[arg(long)]
        dry_run: bool,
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

/// probe で GitHub App として名乗る旗。`--app` が無ければ、ほかの 2 つ（環境変数も）は見ない。
#[derive(Debug, Args)]
struct ProbeAppArgs {
    /// GitHub App として認証する（App を入れた、公開でない repo も読める）。App ID と鍵の file は、下の 2 つか環境変数で渡す
    #[arg(long)]
    app: bool,
    /// GitHub App の App ID（--app の時）
    #[arg(
        long,
        env = "ACTIONS_STOPWATCH_APP_ID",
        hide_env_values = true,
        allow_hyphen_values = true
    )]
    app_id: Option<String>,
    /// GitHub App の秘密鍵（GitHub が落とす .pem）の file（--app の時）
    #[arg(
        long,
        value_name = "FILE",
        env = "ACTIONS_STOPWATCH_APP_KEY_FILE",
        hide_env_values = true,
        allow_hyphen_values = true
    )]
    app_key_file: Option<PathBuf>,
}

const RUNS_RENAMED: &str = "--runs は --limit に替わった（このまま動くが、--runs は後のバージョンで外す。これからは --limit を使う）";

impl Cli {
    /// 前の名の旗を使った時の知らせ（命令は、そのまま動く）。
    pub fn warnings(&self) -> Vec<&'static str> {
        match self.command {
            Command::Probe { runs: Some(_), .. } => vec![RUNS_RENAMED],
            _ => Vec::new(),
        }
    }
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
        Command::Repo { command } => repo(command, client, now, offset).await,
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
            limit,
            runs,
            steps,
            save,
            app,
        } => {
            let limit = runs.unwrap_or(limit);
            let named = app.app;
            if named {
                match probe_app(&app).await {
                    Ok(app) => client = client.authenticated(Auth::App(app.only(&repo))),
                    Err(e) => {
                        return Outcome {
                            error: Some(e),
                            ..Outcome::default()
                        };
                    }
                }
            }
            // 名乗って測った run には、公開でない repo の名が入りうる。DB を自分だけが読める形にしてから開く。
            if let (true, Some(file)) = (named, &save)
                && let Err(e) = private::prepare(file).await
            {
                return Outcome {
                    error: Some(e),
                    ..Outcome::default()
                };
            }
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
            let stopped = match client.check_owner(&repo).await {
                Ok(()) => {
                    probe::measure(&mut client, &repo, limit, store.as_ref(), &mut measured).await
                }
                Err(e) => Err(Stopped::GitHub(e)),
            };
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

/// `--app` の App。App ID と鍵の file のどちらかが無ければ、GitHub に聞く前に終わる。
async fn probe_app(args: &ProbeAppArgs) -> Result<App, String> {
    let (Some(id), Some(key_file)) = (&args.app_id, &args.app_key_file) else {
        return Err("--app には App ID と鍵の file が要る（--app-id と --app-key-file か、環境変数 ACTIONS_STOPWATCH_APP_ID と ACTIONS_STOPWATCH_APP_KEY_FILE）".to_owned());
    };
    check_app::app(id, key_file).await
}

async fn repo(
    command: RepoCommand,
    client: Client,
    now: OffsetDateTime,
    offset: UtcOffset,
) -> Outcome {
    if let RepoCommand::Sync {
        api,
        app,
        active,
        dry_run,
    } = command
    {
        return sync::run(&app, &api.url, active, dry_run, client, now, offset).await;
    }
    ask_server(command, offset).await.into()
}

/// API の server に頼むだけの `repo` の命令。
async fn ask_server(command: RepoCommand, offset: UtcOffset) -> Result<String, String> {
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
        RepoCommand::Sync { .. } => unreachable!("repo が先に受ける"),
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

    /// probe を打ち、GitHub に一覧を何本で頼んだかと、知らせを返す。
    async fn probe_limit(flags: &[&str]) -> (Vec<String>, Vec<&'static str>) {
        let fake = Fake::start().await;
        fake.will(Reply::new(200, r#"{"workflow_runs":[]}"#));
        let args = ["actions-stopwatch", "probe", "octo/hello"];
        let cli = Cli::parse_from(args.iter().chain(flags));
        let warnings = cli.warnings();
        let now = datetime!(2026-12-17 00:02 UTC);
        let out = run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await;
        assert_eq!(out.error, None);
        (fake.paths(), warnings)
    }

    #[tokio::test]
    async fn probe_takes_limit_and_the_old_runs_with_a_warning() {
        let asked = |n: u8| vec![format!("/repos/octo/hello/actions/runs?per_page={n}")];
        assert_eq!(probe_limit(&[]).await, (asked(5), vec![]));
        assert_eq!(probe_limit(&["--limit", "2"]).await, (asked(2), vec![]));
        assert_eq!(probe_limit(&["-L", "3"]).await, (asked(3), vec![]));
        let (paths, warnings) = probe_limit(&["--runs", "4"]).await;
        assert_eq!(paths, asked(4));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("--limit に替わった"), "{warnings:?}");
    }

    #[test]
    fn the_old_runs_is_checked_like_limit_and_not_with_it() {
        let probe = |flags: &[&str]| {
            let args = ["actions-stopwatch", "probe", "octo/hello"];
            Cli::try_parse_from(args.iter().chain(flags)).map(|_| ())
        };
        assert!(probe(&["--runs", "51"]).is_err());
        assert!(probe(&["--limit", "51"]).is_err());
        let both = probe(&["--runs", "2", "--limit", "3"]).unwrap_err();
        assert_eq!(both.kind(), clap::error::ErrorKind::ArgumentConflict);
        let help = Cli::try_parse_from(["actions-stopwatch", "probe", "--help"]).unwrap_err();
        let help = help.to_string();
        assert!(
            help.contains("-L, --limit") && !help.contains("--runs"),
            "{help}"
        );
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

        fake.will(Reply::new(
            200,
            r#"[{"id":5,"account":{"login":"octo"},"permissions":{"actions":"read","contents":"write","metadata":"read"}}]"#,
        ));
        fake.will(Reply::new(
            201,
            r#"{"token":"ghs_himitsu","expires_at":"2099-01-01T00:00:00Z","permissions":{"actions":"read","metadata":"read"}}"#,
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
        // 権限は、token でなく入れた所の物を見る（token は読み取りだけに絞って頼む）。
        assert!(
            out.shown.contains(
                "権限: actions:read contents:write metadata:read\n  Checks の読み取りが無い"
            ),
            "{}",
            out.shown
        );
        assert!(
            out.shown.contains("App を入れた account: octo\n"),
            "{}",
            out.shown
        );
        assert!(out.shown.ends_with("  ○ octo/Hello\n  × octo/other\n"));
        assert!(!out.shown.contains("himitsu"));
        let asked = fake.heard();
        let token = asked.iter().find(|r| r.starts_with("POST ")).unwrap();
        assert!(
            token.ends_with(r#"{"permissions":{"actions":"read","metadata":"read"}}"#),
            "{token}"
        );
    }

    #[tokio::test]
    async fn checks_read_is_allowed_and_an_app_without_actions_fails() {
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join("app.pem");
        tokio::fs::write(&key_file, fake_key::pem(&["2048"]).await)
            .await
            .unwrap();
        for (granted, error) in [
            (
                r#"{"actions":"read","checks":"read","metadata":"read"}"#,
                None,
            ),
            (
                r#"{"metadata":"read"}"#,
                Some("App に要る権限が無い: actions:read"),
            ),
        ] {
            let fake = Fake::start().await;
            fake.will(Reply::new(
                200,
                format!(r#"[{{"id":5,"account":{{"login":"octo"}},"permissions":{granted}}}]"#),
            ));
            fake.will(Reply::new(
                201,
                r#"{"token":"t","expires_at":"2099-01-01T00:00:00Z","permissions":{}}"#,
            ));
            fake.will(Reply::new(
                200,
                r#"{"resources":{"core":{"limit":5000,"remaining":4990,"reset":1797469200}}}"#,
            ));
            fake.will(Reply::new(
                200,
                r#"{"total_count":1,"repositories":[{"full_name":"octo/hello"}]}"#,
            ));
            let cli = Cli::parse_from([
                "actions-stopwatch",
                "check-app",
                "--app-id=42",
                "--app-key-file",
                key_file.to_str().unwrap(),
                "octo/hello",
            ]);
            let out = run_with(
                cli,
                Client::at(&fake.base),
                OffsetDateTime::now_utc(),
                UtcOffset::UTC,
            )
            .await;
            assert_eq!(out.error.as_deref(), error, "{out:?}");
            assert_eq!(
                out.shown.contains("Checks の読み取りが無い"),
                error.is_some()
            );
        }
    }

    /// `--app` で probe する。
    fn probe_app(key_file: &Path, repo: &str, save: Option<&Path>) -> Cli {
        let mut args = vec![
            "actions-stopwatch".to_owned(),
            "probe".to_owned(),
            repo.to_owned(),
            "--app".to_owned(),
            "--app-id=42".to_owned(),
            format!("--app-key-file={}", key_file.display()),
        ];
        if let Some(save) = save {
            args.extend(["--save".to_owned(), save.display().to_string()]);
        }
        Cli::parse_from(args)
    }

    #[tokio::test]
    async fn probe_with_the_app_reads_with_a_token_only_for_that_repo() {
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join("app.pem");
        tokio::fs::write(&key_file, fake_key::pem(&["2048"]).await)
            .await
            .unwrap();
        let db = dir.path().join("db");
        let fake = Fake::start().await;
        fake.will(Reply::new(
            200,
            r#"[{"id":5,"account":{"login":"octo"},"permissions":{"actions":"read","checks":"read","metadata":"read","contents":"write"}}]"#,
        ));
        fake.will(Reply::new(
            201,
            r#"{"token":"ghs_himitsu","expires_at":"2099-01-01T00:00:00Z","permissions":{"actions":"read","checks":"read","metadata":"read"}}"#,
        ));
        fake.will(Reply::new(200, r#"{"workflow_runs":[]}"#));
        let cli = probe_app(&key_file, "octo/hello", Some(&db));
        let now = datetime!(2026-12-17 00:02 UTC);
        let out = run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await;
        assert_eq!(
            out,
            Outcome {
                shown: "run が無い\n".to_owned(),
                error: None
            }
        );
        let asked = fake.heard();
        assert!(
            asked[1].ends_with(
                r#"{"permissions":{"actions":"read","checks":"read","metadata":"read"},"repositories":["hello"]}"#
            ),
            "{}",
            asked[1]
        );
        assert!(asked[2].contains("authorization: Bearer ghs_himitsu"));
        use std::os::unix::fs::PermissionsExt;
        let mode = tokio::fs::metadata(&db).await.unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[tokio::test]
    async fn probe_with_the_app_stops_before_measuring_what_it_cannot_read() {
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join("app.pem");
        let now = datetime!(2026-12-17 00:02 UTC);
        // 鍵が無い・App ID が無い: GitHub に聞かずに終わる。
        let cli = Cli::parse_from(["actions-stopwatch", "probe", "octo/hello", "--app"]);
        let out = run_with(cli, Client::at("http://127.0.0.1:1"), now, UtcOffset::UTC).await;
        if std::env::var_os("ACTIONS_STOPWATCH_APP_ID").is_none() {
            assert!(
                out.error
                    .unwrap()
                    .contains("--app には App ID と鍵の file が要る")
            );
        }
        tokio::fs::write(&key_file, fake_key::pem(&["2048"]).await)
            .await
            .unwrap();

        // 組織の repo: App を入れた account の外。token を取らずに終わる。
        let fake = Fake::start().await;
        fake.will(Reply::new(
            200,
            r#"[{"id":5,"account":{"login":"octo"},"permissions":{"actions":"read"}}]"#,
        ));
        let cli = probe_app(&key_file, "some-org/hello", None);
        let out = run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await;
        let error = out.error.unwrap();
        assert!(
            error.contains("App を作った account の repo だけ"),
            "{error}"
        );
        assert_eq!(fake.paths(), ["/app/installations?per_page=1"]);

        // write の付いた token は使わない。
        let fake = Fake::start().await;
        fake.will(Reply::new(
            200,
            r#"[{"id":5,"account":{"login":"octo"},"permissions":{"actions":"read"}}]"#,
        ));
        fake.will(Reply::new(
            201,
            r#"{"token":"ghs_himitsu","expires_at":"2099-01-01T00:00:00Z","permissions":{"actions":"read","contents":"write"}}"#,
        ));
        fake.will(Reply::new(204, ""));
        let cli = probe_app(&key_file, "octo/hello", None);
        let out = run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await;
        let error = out.error.unwrap();
        assert!(
            error.contains("contents:write") && !error.contains("himitsu"),
            "{error}"
        );
        // 取り消しのほかに、その token で聞いた物は無い。
        assert_eq!(fake.paths()[2..], ["/installation/token"]);

        // 他の人も読める DB には書き足さない。
        let db = dir.path().join("loose.db");
        tokio::fs::write(&db, "").await.unwrap();
        use std::os::unix::fs::PermissionsExt;
        let loose = std::fs::Permissions::from_mode(0o644);
        tokio::fs::set_permissions(&db, loose).await.unwrap();
        let fake = Fake::start().await;
        let cli = probe_app(&key_file, "octo/hello", Some(&db));
        let out = run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await;
        assert!(out.error.unwrap().contains("chmod 600"));
        assert!(fake.heard().is_empty());
    }

    #[tokio::test]
    async fn without_the_app_flag_probe_stays_anonymous_and_says_how_to_read_private_repos() {
        let fake = Fake::start().await;
        fake.will(Reply::new(404, "{}"));
        let cli = Cli::parse_from(["actions-stopwatch", "probe", "octo/secret"]);
        let now = datetime!(2026-12-17 00:02 UTC);
        let out = run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await;
        assert!(
            out.error
                .unwrap()
                .contains("--app で GitHub App として認証すると読める")
        );
        assert!(!fake.heard()[0].contains("authorization:"));
    }

    /// 偽の GitHub。App を入れた repo は 6 つ。`limited` の間は、run の一覧を回数の使い切りで断る。
    async fn github(limited: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Fake {
        use std::sync::atomic::Ordering;
        let run = |created: &str, started: &str| {
            format!(
                r#"{{"workflow_runs":[{{"id":9,"path":".github/workflows/ci.yml","run_number":7,"run_attempt":1,
                "event":"push","head_branch":"main","head_commit":null,"status":"completed","conclusion":"success",
                "html_url":"https://github.com/x","created_at":"{created}","run_started_at":"{started}",
                "updated_at":"{started}"}}]}}"#
            )
        };
        Fake::answering(move |request| {
            let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
            if path.ends_with("/access_tokens") {
                return Reply::new(
                    201,
                    r#"{"token":"ghs_x","expires_at":"2099-01-01T00:00:00Z","permissions":{"actions":"read","metadata":"read"}}"#,
                );
            }
            if path.starts_with("/app/installations") {
                return Reply::new(200, r#"[{"id":5,"account":{"login":"octo"},"permissions":{"actions":"read","metadata":"read"}}]"#);
            }
            if path.starts_with("/installation/repositories") {
                let names = ["octo/rerun", "octo/Hello", "octo/busy", "octo/quiet", "octo/empty", "octo/broken", "octo/kept"];
                let repos: Vec<String> = names.iter().map(|n| format!(r#"{{"full_name":"{n}"}}"#)).collect();
                return Reply::new(200, format!(r#"{{"total_count":7,"repositories":[{}]}}"#, repos.join(",")));
            }
            if limited.load(Ordering::SeqCst) {
                // 二次の制限。残りの回数は在るが、待てと言われる。
                return Reply::new(403, r#"{"message":"You have exceeded a secondary rate limit"}"#)
                    .header("x-ratelimit-remaining", 4000)
                    .header("retry-after", 60);
            }
            match path.as_str() {
                "/repos/octo/busy/actions/runs?per_page=1" => Reply::new(200, run("2026-12-16T23:00:00Z", "2026-12-16T23:00:00Z")),
                "/repos/octo/kept/actions/runs?per_page=1" => Reply::new(200, run("2026-12-16T20:00:00Z", "2026-12-16T20:00:00Z")),
                // 作られたのは前だが、期間の内に再実行された。
                "/repos/octo/rerun/actions/runs?per_page=1" => Reply::new(200, run("2026-12-01T00:00:00Z", "2026-12-16T12:00:00Z")),
                "/repos/octo/quiet/actions/runs?per_page=1" => Reply::new(200, run("2026-12-10T00:00:00Z", "2026-12-10T00:00:00Z")),
                "/repos/octo/empty/actions/runs?per_page=1" => Reply::new(200, r#"{"workflow_runs":[]}"#),
                _ => Reply::new(404, r#"{"message":"Not Found"}"#),
            }
        })
        .await
    }

    #[tokio::test]
    async fn sync_adds_the_repos_that_ran_within_the_period() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join("app.pem");
        tokio::fs::write(&key_file, fake_key::pem(&["2048"]).await)
            .await
            .unwrap();
        let store = Store::open(&dir.path().join("db")).await.unwrap();
        let hello: RepoName = "octo/hello".parse().unwrap();
        store
            .add_repo(&hello, datetime!(2026-12-01 00:00 UTC))
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let router = actions_stopwatch_server::app(store.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        // run を残しただけで、測っていない repo。
        let kept: RepoName = "octo/kept".parse().unwrap();
        let attempt = actions_stopwatch_core::run::Attempt {
            run_id: 1,
            number: 1,
            run_number: 1,
            workflow: ".github/workflows/ci.yml".into(),
            event: "push".into(),
            branch: None,
            commit_title: None,
            status: actions_stopwatch_core::timing::Status::InProgress,
            conclusion: None,
            url: "https://github.com/octo/kept/actions/runs/1".into(),
            started_at: datetime!(2026-12-10 00:00 UTC),
            updated_at: datetime!(2026-12-10 00:01 UTC),
        };
        let seen = datetime!(2026-12-10 00:02 UTC);
        store.save(&kept, &attempt, &[], seen).await.unwrap();
        let limited = Arc::new(AtomicBool::new(false));
        let fake = github(limited.clone()).await;
        let sync = async |flags: &[&str]| {
            let key = key_file.to_str().unwrap();
            let args = [
                "actions-stopwatch",
                "repo",
                "sync",
                "--active",
                "24h",
                "--api",
                &api,
            ];
            let app = ["--app-id=42", "--app-key-file", key];
            let cli = Cli::parse_from(args.iter().chain(&app).chain(flags));
            let now = datetime!(2026-12-17 00:10 UTC);
            run_with(cli, Client::at(&fake.base), now, UtcOffset::UTC).await
        };
        let names = async || -> Vec<String> {
            let repos = store.repos().await.unwrap();
            repos
                .into_iter()
                .map(|repo| repo.name.to_string())
                .collect()
        };

        let tried = sync(&["--dry-run"]).await;
        let lines: Vec<&str> = tried.shown.lines().collect();
        assert_eq!(lines.len(), 5, "{}", tried.shown);
        assert!(
            lines[0].starts_with("読めない  octo/broken  "),
            "{}",
            tried.shown
        );
        assert_eq!(lines[1], "足す予定  octo/busy  最後の run 12-16 23:00:00");
        // 測っていない repo も、期間の内なら足す。
        assert_eq!(lines[2], "足す予定  octo/kept  最後の run 12-16 20:00:00");
        assert_eq!(lines[3], "足す予定  octo/rerun  最後の run 12-16 12:00:00");
        assert_eq!(
            lines[4],
            "足す予定 3・測っている 1・期間の外 2・読めない 1（--dry-run なので足していない）"
        );
        assert_eq!(
            tried.error.unwrap(),
            "1 個の repo を読めなかったか、足せなかった"
        );
        assert_eq!(names().await, ["octo/hello", "octo/kept"]);
        assert!(store.repos().await.unwrap()[1].recorded_since.is_none());

        let added = sync(&[]).await;
        assert!(
            added.shown.contains("足した  octo/busy  "),
            "{}",
            added.shown
        );
        assert!(
            added
                .shown
                .ends_with("足した 3・測っている 1・期間の外 2・読めない 1\n")
        );
        let names_now = names().await;
        assert_eq!(
            names_now,
            ["octo/busy", "octo/hello", "octo/kept", "octo/rerun"]
        );
        let repos = store.repos().await.unwrap();
        assert!(repos.iter().all(|repo| repo.recorded_since.is_some()));
        // 測っている repo には、run を聞かない。
        let asked = fake.paths();
        assert!(
            !asked
                .iter()
                .any(|p| p.contains("/octo/Hello/") || p.contains("/octo/hello/"))
        );

        // GitHub に待てと言われたら（二次の制限でも）、残りは聞かずに止まる。
        limited.store(true, Ordering::SeqCst);
        let before = fake.paths().len();
        let stopped = sync(&[]).await;
        let error = stopped.error.unwrap();
        assert!(
            error.starts_with("途中で止めた（残りの repo は見ていない）: "),
            "{error}"
        );
        assert!(
            error.contains("二次の制限") && error.ends_with(" に戻る"),
            "{error}"
        );
        // 名の順で初めの octo/broken で止まる。
        assert_eq!(
            stopped.shown,
            "足した 0・測っている 0・期間の外 0・読めない 0\n"
        );
        let runs = fake.paths()[before..]
            .iter()
            .filter(|p| p.contains("/actions/runs"))
            .count();
        assert_eq!(runs, 1);
    }
}
