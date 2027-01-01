//! `repo sync` — GitHub App を入れた repo のうち、期間の内に run のあった物を、測る repo に足す。

use std::collections::HashSet;
use std::fmt::Write;

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::auth::Auth;
use actions_stopwatch_github::client::Client;
use clap::ValueEnum;
use time::{Duration, OffsetDateTime, UtcOffset};

use crate::api::Api;
use crate::probe::{clock, printable};
use crate::{AppArgs, Outcome, check_app, describe};

/// run を探す期間。
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Active {
    #[value(name = "1h")]
    Hour,
    #[value(name = "24h")]
    Day,
    #[value(name = "7d")]
    Week,
    #[value(name = "30d")]
    Month,
}

impl Active {
    fn length(self) -> Duration {
        match self {
            Self::Hour => Duration::HOUR,
            Self::Day => Duration::DAY,
            Self::Week => Duration::WEEK,
            Self::Month => Duration::days(30),
        }
    }
}

/// 数えた物。
#[derive(Default)]
struct Tally {
    added: usize,
    measured: usize,
    outside: usize,
    failed: usize,
}

/// App を入れた repo を読み、測っていない repo ごとに、いちばん新しい run を 1 本だけ聞く（順に 1 つずつ）。
/// その run の作られた時か始まった時（流し直した時）が期間の内なら、server に足す（`dry_run` なら出すだけ）。
/// 読めない repo があってもほかは続け、終わりに失敗で終わる。GitHub に待てと言われたら、そこで止まる。
pub async fn run(
    app: &AppArgs,
    api: &str,
    active: Active,
    dry_run: bool,
    client: Client,
    now: OffsetDateTime,
    offset: UtcOffset,
) -> Outcome {
    // 届かない server や使えない鍵なら、GitHub に聞く回数を使う前に終わる。
    let ready = async {
        let api = Api::new(api)?;
        let measured = api.measured().await?;
        let app = check_app::app(&app.app_id, &app.app_key_file).await?;
        Ok::<_, String>((api, measured, app))
    };
    let (api, measured, app) = match ready.await {
        Ok(ready) => ready,
        Err(e) => return Outcome::from(Err(e)),
    };
    let mut client = client.authenticated(Auth::App(app));
    let mut installed = match client.installed_repos().await {
        Ok(installed) => installed,
        Err(e) => return Outcome::from(Err(describe(&e, offset))),
    };
    installed.sort_by_key(|name| name.to_ascii_lowercase());
    // GitHub の名は、大文字と小文字を分けない。
    // run を残しただけで測っていない repo は、ほかと同じく期間で見て足す（足すと測り始める）。
    let measured: HashSet<String> = measured.iter().map(|n| n.to_ascii_lowercase()).collect();
    let since = now - active.length();
    let did = if dry_run { "足す予定" } else { "足した" };
    let (mut shown, mut tally, mut stopped) = (String::new(), Tally::default(), None);
    for name in installed {
        if measured.contains(&name.to_ascii_lowercase()) {
            tally.measured += 1;
            continue;
        }
        let shown_name = printable(&name);
        let Ok(repo) = name.parse::<RepoName>() else {
            let _ = writeln!(shown, "読めない  {shown_name}  repo の名として読めない");
            tally.failed += 1;
            continue;
        };
        let latest = match client.recent_runs(&repo, 1).await {
            Ok(runs) => runs
                .first()
                .map(|run| run.created_at.max(run.run_started_at)),
            Err(e) if e.rate_limited_until().is_some() => {
                stopped = Some(describe(&e, offset));
                break;
            }
            Err(e) => {
                let _ = writeln!(shown, "読めない  {shown_name}  {}", describe(&e, offset));
                tally.failed += 1;
                continue;
            }
        };
        let Some(latest) = latest.filter(|at| *at >= since) else {
            tally.outside += 1;
            continue;
        };
        let last = format!("最後の run {}", clock(latest, offset));
        if !dry_run && let Err(e) = api.add_repo(&repo, offset).await {
            let _ = writeln!(shown, "足せない  {shown_name}  {last}  {e}");
            tally.failed += 1;
            continue;
        }
        let _ = writeln!(shown, "{did}  {shown_name}  {last}");
        tally.added += 1;
    }
    let _ = write!(
        shown,
        "{did} {}・測っている {}・期間の外 {}・読めない {}",
        tally.added, tally.measured, tally.outside, tally.failed
    );
    shown.push_str(if dry_run {
        "（--dry-run なので足していない）\n"
    } else {
        "\n"
    });
    let error = match (stopped, tally.failed) {
        (Some(stopped), _) => Some(format!(
            "途中で止めた（残りの repo は見ていない）: {stopped}"
        )),
        (None, 0) => None,
        (None, failed) => Some(format!("{failed} 個の repo を読めなかったか、足せなかった")),
    };
    Outcome { shown, error }
}
