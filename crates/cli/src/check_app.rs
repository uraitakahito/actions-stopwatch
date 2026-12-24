//! `check-app` — GitHub App の鍵と install が使えるかを確かめる。

use std::fmt::Write;
use std::path::Path;

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::api::RateLimit;
use actions_stopwatch_github::auth::{App, AppKey, Auth};
use actions_stopwatch_github::client::Client;
use time::UtcOffset;

use crate::{AppArgs, Outcome, describe, probe};

/// App に付けてよい権限。これより多ければ、失敗で終わる。
const ALLOWED: [&str; 3] = ["actions:read", "checks:read", "metadata:read"];
/// 無ければ測れない権限。
const NEEDED: &str = "actions:read";
/// 無くても測れるが、公開でない repo の取り消された訳が読めない権限。
const CHECKS: &str = "checks:read";

/// App ID と鍵の file から、App を作る。誤りの文に、渡された値も鍵の中身も出さない。
pub async fn app(id: &str, key_file: &Path) -> Result<App, String> {
    let id = id.parse().map_err(|_| "App ID は数字で渡す")?;
    // 渡された path は、誤りの文に出さない。path の代わりに、鍵の中身を渡す間違いがあるため。
    let pem = tokio::fs::read(key_file).await.map_err(|e| {
        format!("鍵の file を読めない（鍵の中身ではなく、file の path を渡す）: {e}")
    })?;
    let key = AppKey::from_pem(&pem).map_err(|e| e.to_string())?;
    Ok(App::new(id, key))
}

/// 入っているかを見る repo（`repos`）のうち 1 つでも入っていないか、要らない権限が付いていれば、失敗で終わる。
pub async fn run(args: &AppArgs, repos: &[RepoName], client: Client, offset: UtcOffset) -> Outcome {
    match ask(args, client, offset).await {
        Ok(answer) => answer.report(repos, offset),
        Err(e) => Outcome {
            error: Some(e),
            ..Outcome::default()
        },
    }
}

struct Answer {
    left: RateLimit,
    /// App を入れた所で許された権限。`名:段` の形。
    permissions: Vec<String>,
    /// App を入れた account。
    account: Option<String>,
    installed: Vec<String>,
}

async fn ask(args: &AppArgs, client: Client, offset: UtcOffset) -> Result<Answer, String> {
    let app = app(&args.app_id, &args.app_key_file).await?;
    let mut client = client.authenticated(Auth::App(app));
    let left = client
        .rate_limit()
        .await
        .map_err(|e| describe(&e, offset))?;
    let installed = client
        .installed_repos()
        .await
        .map_err(|e| describe(&e, offset))?;
    // token は読み取りだけに絞って頼むので、App に付いた権限は、入れた所の答えで見る。
    let (granted, account) = client.granted().unzip();
    let permissions: Vec<String> = granted
        .into_iter()
        .flatten()
        .map(|(name, level)| probe::printable(&format!("{name}:{level}")))
        .collect();
    let account = account.flatten().map(probe::printable);
    Ok(Answer {
        left,
        permissions,
        account,
        installed,
    })
}

impl Answer {
    fn report(&self, repos: &[RepoName], offset: UtcOffset) -> Outcome {
        let mut out = format!(
            "App の認証が通った\n残りの回数: {} / {}（{} に戻る）\n権限: {}\n",
            self.left.remaining,
            self.left.limit,
            probe::clock(self.left.reset, offset),
            self.permissions.join(" "),
        );
        if !self.permissions.iter().any(|name| name == CHECKS) {
            out.push_str(
                "  Checks の読み取りが無い: 公開でない repo では、取り消された job が時間の上限で切れたかを見分けられない（run と job は測れる）\n",
            );
        }
        if let Some(account) = &self.account {
            // String への write! は落ちない。
            let _ = writeln!(out, "App を入れた account: {account}");
        }
        let _ = writeln!(out, "App を入れた repo: {}", self.installed.len());
        let mut missing = Vec::new();
        for repo in repos {
            let name = repo.to_string();
            // GitHub の名は、大文字と小文字を分けない。
            let found = self
                .installed
                .iter()
                .any(|installed| installed.eq_ignore_ascii_case(&name));
            let outside = self
                .account
                .as_ref()
                .is_some_and(|account| !account.eq_ignore_ascii_case(repo.owner()));
            let note = if outside {
                "（App を入れた account の外。App で測れるのは、App を作った account の repo だけ）"
            } else {
                ""
            };
            let _ = writeln!(out, "  {} {name}{note}", if found { "○" } else { "×" });
            if !found {
                missing.push(name);
            }
        }
        let extra: Vec<&str> = self
            .permissions
            .iter()
            .map(String::as_str)
            .filter(|name| !ALLOWED.contains(name))
            .collect();
        let mut errors = Vec::new();
        if !extra.is_empty() {
            errors.push(format!("App に要らない権限: {}", extra.join(" ")));
        }
        if !self.permissions.iter().any(|name| name == NEEDED) {
            errors.push(format!("App に要る権限が無い: {NEEDED}"));
        }
        if !missing.is_empty() {
            errors.push(format!("App が入っていない repo: {}", missing.join(" ")));
        }
        Outcome {
            shown: out,
            error: (!errors.is_empty()).then(|| errors.join("\n")),
        }
    }
}
