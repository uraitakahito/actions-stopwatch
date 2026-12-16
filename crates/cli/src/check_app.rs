//! `check-app` — GitHub App の鍵と install が使えるかを確かめる。

use std::fmt::Write;

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::api::RateLimit;
use actions_stopwatch_github::auth::{App, AppKey, Auth};
use actions_stopwatch_github::client::Client;
use time::UtcOffset;

use crate::{AppArgs, Outcome, describe, probe};

/// 入っているかを見る repo（`repos`）のうち 1 つでも入っていなければ、失敗で終わる。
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
    /// `名:read` の形。
    permissions: Vec<String>,
    installed: Vec<String>,
}

async fn ask(args: &AppArgs, client: Client, offset: UtcOffset) -> Result<Answer, String> {
    let file = args.app_key_file.display();
    let pem = tokio::fs::read(&args.app_key_file)
        .await
        .map_err(|e| format!("鍵の file を読めない: {file}: {e}"))?;
    let key = AppKey::from_pem(&pem).map_err(|e| format!("{file}: {e}"))?;
    let mut client = client.authenticated(Auth::App(App::new(args.app_id, key)));
    let left = client
        .rate_limit()
        .await
        .map_err(|e| describe(&e, offset))?;
    let installed = client
        .installed_repos()
        .await
        .map_err(|e| describe(&e, offset))?;
    let permissions: Vec<String> = client
        .permissions()
        .into_iter()
        .flatten()
        .map(|(name, level)| probe::printable(&format!("{name}:{level}")))
        .collect();
    Ok(Answer {
        left,
        permissions,
        installed,
    })
}

impl Answer {
    fn report(&self, repos: &[RepoName], offset: UtcOffset) -> Outcome {
        let mut out = format!(
            "App の認証が通った\n残りの回数: {} / {}（{} に戻る）\n権限: {}\nApp を入れた repo: {}\n",
            self.left.remaining,
            self.left.limit,
            probe::clock(self.left.reset, offset),
            self.permissions.join(" "),
            self.installed.len(),
        );
        let mut missing = Vec::new();
        for repo in repos.iter().map(RepoName::to_string) {
            // GitHub の名は、大文字と小文字を分けない。
            let found = self
                .installed
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&repo));
            // String への write! は落ちない。
            let _ = writeln!(out, "  {} {repo}", if found { "○" } else { "×" });
            if !found {
                missing.push(repo);
            }
        }
        Outcome {
            shown: out,
            error: (!missing.is_empty())
                .then(|| format!("App が入っていない repo: {}", missing.join(" "))),
        }
    }
}
