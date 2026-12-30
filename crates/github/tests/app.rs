//! 偽の GitHub に App として名乗り、token の取り直しと、秘密が字に出ないことを確かめる。

mod fake;
#[path = "fake/key.rs"]
mod fake_key;

use std::sync::{Arc, Mutex};

use actions_stopwatch_core::repo::RepoName;
use actions_stopwatch_github::auth::{App, AppKey, Auth, Secret};
use actions_stopwatch_github::client::{Client, Error};
use actions_stopwatch_store::Store;
use fake::{Fake, Reply};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const START: OffsetDateTime = datetime!(2026-12-17 00:00 UTC);
const NO_RUNS: &str = r#"{"workflow_runs":[]}"#;

async fn app() -> Auth {
    let pem = fake_key::pem(&["2048"]).await;
    Auth::App(App::new(42, AppKey::from_pem(&pem).unwrap()))
}

async fn ask(client: &mut Client) -> Result<(), Error> {
    let repo: RepoName = "octo/hello".parse().unwrap();
    client.recent_runs(&repo, 1).await.map(|_| ())
}

/// 進められる時計と、それを見て間を置く client。
async fn paced(fake: &Fake, dir: &tempfile::TempDir) -> (Arc<Mutex<OffsetDateTime>>, Client) {
    let store = Store::open(&dir.path().join("db")).await.unwrap();
    let time = Arc::new(Mutex::new(START));
    let clock = {
        let time = time.clone();
        Arc::new(move || *time.lock().unwrap())
    };
    let client = Client::at(&fake.base).paced(store, clock);
    (time, client.authenticated(app().await))
}

fn will_give_token(fake: &Fake, name: &str, expires: &str) {
    fake.will(Reply::new(200, r#"[{"id":5}]"#));
    fake.will(token(name, expires));
}

fn token(name: &str, expires: &str) -> Reply {
    Reply::new(
        201,
        format!(r#"{{"token":"{name}","expires_at":"{expires}"}}"#),
    )
}

/// 届いた要求の（method と path, 名乗り）。
fn heard(fake: &Fake) -> Vec<(String, String)> {
    let bearer = |r: &str| {
        let line = r.lines().find_map(|l| l.strip_prefix("authorization: "));
        line.unwrap_or("-").to_owned()
    };
    fake.heard()
        .iter()
        .map(|r| (r.rsplit_once(" HTTP").unwrap().0.to_owned(), bearer(r)))
        .collect()
}

#[tokio::test]
async fn one_token_is_used_until_shortly_before_it_expires() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start().await;
    let (time, mut client) = paced(&fake, &dir).await;

    will_give_token(&fake, "first", "2026-12-17T01:00:00Z");
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    *time.lock().unwrap() = START + Duration::minutes(54);
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();

    let first = heard(&fake);
    assert_eq!(first[0].0, "GET /app/installations?per_page=1");
    assert!(first[0].1.starts_with("Bearer ey"));
    assert_eq!(first[1].0, "POST /app/installations/5/access_tokens");
    assert_eq!(first[2].1, "Bearer first");
    assert_eq!(first[3].1, "Bearer first");

    *time.lock().unwrap() = START + Duration::minutes(55);
    fake.will(Reply::new(200, r#"[{"id":5}]"#));
    fake.will(token("second", "2026-12-17T01:55:00Z"));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    // 切れた token の取り直しでは、許された権限が増えていないかを見るため、入っている所も聞き直す。
    assert_eq!(heard(&fake)[4].0, "GET /app/installations?per_page=1");
    assert_eq!(heard(&fake)[5].0, "POST /app/installations/5/access_tokens");
    assert_eq!(heard(&fake)[6].1, "Bearer second");
}

#[tokio::test]
async fn getting_a_token_goes_on_from_where_it_stopped() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base).authenticated(app().await);
    fake.will(Reply::new(200, r#"[{"id":5}]"#));
    fake.will(Reply::new(500, "{}"));
    ask(&mut client).await.unwrap_err();
    // App を入れ直して、番号が変わった。
    fake.will(Reply::new(404, "{}"));
    ask(&mut client).await.unwrap_err();
    fake.will(Reply::new(200, r#"[{"id":6}]"#));
    fake.will(token("token", "2099-01-01T00:00:00Z"));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    let asked: Vec<_> = heard(&fake).into_iter().map(|(what, _)| what).collect();
    assert_eq!(
        asked[..5],
        [
            "GET /app/installations?per_page=1",
            "POST /app/installations/5/access_tokens",
            "POST /app/installations/5/access_tokens",
            "GET /app/installations?per_page=1",
            "POST /app/installations/6/access_tokens",
        ]
    );
}

#[tokio::test]
async fn only_what_is_left_for_measuring_makes_it_wait() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start().await;
    let (_, mut client) = paced(&fake, &dir).await;
    let reset = (START + Duration::hours(1)).unix_timestamp();
    let little = |reply: Reply| {
        reply
            .header("x-ratelimit-remaining", 59)
            .header("x-ratelimit-reset", reset)
    };
    // 認証を断った答えと、App 自身への答えの残りでは、止まらない。
    fake.will(little(Reply::new(200, r#"[{"id":5}]"#)));
    fake.will(little(token("revoked", "2099-01-01T00:00:00Z")));
    fake.will(little(Reply::new(401, "{}")));
    assert!(matches!(
        ask(&mut client).await,
        Err(Error::Rejected { .. })
    ));
    fake.will(little(token("fresh", "2099-01-01T00:00:00Z")));
    fake.will(little(Reply::new(200, NO_RUNS)));
    ask(&mut client).await.unwrap();
    assert_eq!(heard(&fake).last().unwrap().1, "Bearer fresh");
    // 測った答えの残りでは、止まる。
    assert!(matches!(ask(&mut client).await, Err(Error::Waiting(_))));
}

#[tokio::test]
async fn nothing_is_sent_in_the_clear_to_another_host() {
    let fake = Fake::start().await;
    let port = fake.base.rsplit_once(':').unwrap().1;
    for base in [
        format!("http://localhost:{port}"),
        format!("http://127.0.0.1:1@localhost:{port}"),
    ] {
        let auth = Auth::Token(Secret::new("fixed"));
        let mut client = Client::at(&base).authenticated(auth);
        assert!(matches!(ask(&mut client).await, Err(Error::Transport(_))));
    }
    assert!(fake.heard().is_empty());
}

#[tokio::test]
async fn a_revoked_token_is_replaced_at_the_next_request() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base).authenticated(app().await);
    will_give_token(&fake, "revoked", "2099-01-01T00:00:00Z");
    fake.will(Reply::new(401, "{}"));
    assert!(matches!(
        ask(&mut client).await,
        Err(Error::Rejected { .. })
    ));
    fake.will(token("fresh", "2099-01-01T00:00:00Z"));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    assert_eq!(heard(&fake).last().unwrap().1, "Bearer fresh");
}

#[tokio::test]
async fn an_app_installed_nowhere_is_told_apart() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base).authenticated(app().await);
    fake.will(Reply::new(200, "[]"));
    assert!(matches!(ask(&mut client).await, Err(Error::NotInstalled)));
}

#[tokio::test]
async fn a_fixed_token_is_sent_as_it_is() {
    let fake = Fake::start().await;
    let auth = Auth::Token(Secret::new("fixed"));
    let mut client = Client::at(&fake.base).authenticated(auth);
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    assert_eq!(heard(&fake)[0].1, "Bearer fixed");
}

#[tokio::test]
async fn keys_and_tokens_never_become_text() {
    let auth = app().await;
    assert_eq!(
        format!("{auth:?}"),
        "App(App { id: 42, key: （秘密鍵）, installation: None, only: [], token: None })"
    );
    let fixed = Auth::Token(Secret::new("ghs_himitsu\n"));
    assert_eq!(format!("{fixed:?}"), "Token(（秘密）)");

    let fake = Fake::start().await;
    let mut errors = vec![
        // header に入れられない字のある token。
        ask(&mut Client::at(&fake.base).authenticated(fixed)).await,
    ];
    let mut client = Client::at(&fake.base).authenticated(auth);
    // 形の違う token の答え・断り・届かない。
    fake.will(Reply::new(200, r#"[{"id":5}]"#));
    fake.will(Reply::new(
        201,
        r#"{"token":"ghs_himitsu","expires_at":"x"}"#,
    ));
    errors.push(ask(&mut client).await);
    fake.will(Reply::new(201, r#""ghs_himitsu""#));
    errors.push(ask(&mut client).await);
    fake.will(token("ghs_himitsu", "2099-01-01T00:00:00Z"));
    for status in [401, 403, 500] {
        fake.will(Reply::new(status, "ghs_himitsu"));
        errors.push(ask(&mut client).await);
        if status == 401 {
            fake.will(token("ghs_himitsu", "2099-01-01T00:00:00Z"));
        }
    }
    for error in errors {
        let error = error.unwrap_err();
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains("himitsu") && !text.contains("ey"), "{text}");
        }
    }
}

#[tokio::test]
async fn a_token_is_asked_only_for_reading_what_the_installation_allows() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base).authenticated(app().await);
    fake.will(Reply::new(
        200,
        r#"[{"id":5,"account":{"login":"octo"},"permissions":{"actions":"read","contents":"write","metadata":"read"}}]"#,
    ));
    fake.will(token("token", "2099-01-01T00:00:00Z"));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    let asked = fake.heard();
    // Checks が許されていなければ頼まない（run と job は読める）。repo は絞らない（収集は repo をいくつも読む）。
    assert!(
        asked[1].ends_with(r#"{"permissions":{"actions":"read","metadata":"read"}}"#),
        "{}",
        asked[1]
    );
    assert!(asked[1].contains("content-type: application/json"));
    assert_eq!(client.granted().unwrap().1, Some("octo"));
}

#[tokio::test]
async fn a_token_that_can_write_is_not_used() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base).authenticated(app().await);
    fake.will(Reply::new(200, r#"[{"id":5}]"#));
    fake.will(Reply::new(
        201,
        r#"{"token":"ghs_himitsu","expires_at":"2099-01-01T00:00:00Z","permissions":{"actions":"read","contents":"write"}}"#,
    ));
    fake.will(Reply::new(204, ""));
    let error = ask(&mut client).await.unwrap_err();
    assert!(matches!(error, Error::NotReadOnly(ref beyond) if beyond == &["contents:write"]));
    assert!(!error.to_string().contains("himitsu"));
    // 持たないので、次も取り直す。
    fake.will(token("fresh", "2099-01-01T00:00:00Z"));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    let asked = heard(&fake);
    // 使わない token は、取り消すのにだけ使う。
    assert_eq!(asked[2].0, "DELETE /installation/token");
    assert_eq!(asked[2].1, "Bearer ghs_himitsu");
    assert_eq!(asked[3].0, "POST /app/installations/5/access_tokens");
    assert!(
        asked[3..]
            .iter()
            .all(|(_, bearer)| bearer != "Bearer ghs_himitsu")
    );
}

#[tokio::test]
async fn permissions_granted_later_are_asked_for_when_the_token_is_renewed() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start().await;
    let (time, mut client) = paced(&fake, &dir).await;
    let installation = |granted: &str| {
        Reply::new(
            200,
            format!(r#"[{{"id":5,"account":{{"login":"octo"}},"permissions":{granted}}}]"#),
        )
    };
    fake.will(installation(r#"{"actions":"read","metadata":"read"}"#));
    fake.will(token("first", "2026-12-17T01:00:00Z"));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    // Checks を足して承認した後、token が切れかけた。
    *time.lock().unwrap() = START + Duration::minutes(55);
    fake.will(installation(
        r#"{"actions":"read","checks":"read","metadata":"read"}"#,
    ));
    fake.will(token("second", "2026-12-17T01:55:00Z"));
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    let asked = fake.heard();
    assert!(asked[1].ends_with(r#"{"permissions":{"actions":"read","metadata":"read"}}"#));
    assert!(asked[3].starts_with("GET /app/installations?per_page=1"));
    assert!(
        asked[4]
            .ends_with(r#"{"permissions":{"actions":"read","checks":"read","metadata":"read"}}"#),
        "{}",
        asked[4]
    );
}

#[tokio::test]
async fn a_refusal_says_which_way_of_naming_was_refused() {
    let fake = Fake::start().await;
    let fixed = Auth::Token(Secret::new("fixed"));
    let mut by_token = Client::at(&fake.base).authenticated(fixed);
    fake.will(Reply::new(401, "{}"));
    let error = ask(&mut by_token).await.unwrap_err().to_string();
    assert!(
        error.contains("token を断った（切れたか、取り消された）"),
        "{error}"
    );
    fake.will(Reply::new(404, "{}"));
    let error = ask(&mut by_token).await.unwrap_err().to_string();
    assert!(error.contains("token で読めない repo"), "{error}");

    let mut by_app = Client::at(&fake.base).authenticated(app().await);
    will_give_token(&fake, "token", "2099-01-01T00:00:00Z");
    fake.will(Reply::new(401, "{}"));
    let error = ask(&mut by_app).await.unwrap_err().to_string();
    assert!(error.contains("App ID か鍵の誤り"), "{error}");
    fake.will(Reply::new(422, "{}"));
    let error = ask(&mut by_app).await.unwrap_err().to_string();
    assert!(error.contains("token を出さなかった"), "{error}");
}

#[tokio::test]
async fn installed_repos_are_read_to_the_last_page() {
    let fake = Fake::start().await;
    let mut client = Client::at(&fake.base).authenticated(app().await);
    will_give_token(&fake, "token", "2099-01-01T00:00:00Z");
    for name in ["octo/one", "octo/two"] {
        fake.will(Reply::new(
            200,
            format!(r#"{{"total_count":2,"repositories":[{{"full_name":"{name}"}}]}}"#),
        ));
    }
    let repos = client.installed_repos().await.unwrap();
    assert_eq!(repos, ["octo/one", "octo/two"]);
    assert!(heard(&fake)[3].0.ends_with("&page=2"));
}

#[tokio::test]
async fn only_the_reading_call_is_taken_and_not_the_token_call() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::start().await;
    let (_, mut client) = paced(&fake, &dir).await;
    // token を取りに行って断られた。読む要求は送っていない。
    fake.will(Reply::new(200, r#"[{"id":5}]"#));
    fake.will(Reply::new(503, "{}"));
    ask(&mut client).await.unwrap_err();
    assert_eq!(heard(&fake).len(), 2);
    assert_eq!(client.take_call(), None);
    // token は取れ（入っている所の番号は覚えている）、読む要求が断られた。
    fake.will(token("first", "2026-12-17T01:00:00Z"));
    fake.will(Reply::new(503, "{}"));
    ask(&mut client).await.unwrap_err();
    assert_eq!(heard(&fake).len(), 4);
    assert!(client.take_call().is_some());
    assert_eq!(client.take_call(), None);
    // token を持っていれば、読む要求だけ。
    fake.will(Reply::new(200, NO_RUNS));
    ask(&mut client).await.unwrap();
    assert!(client.take_call().is_some());
}
