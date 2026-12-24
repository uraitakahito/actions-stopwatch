//! GitHub への名乗り方。鍵と token は、記録にも誤りの文にも出ない（`Debug` は伏せ字にする）。

use std::collections::BTreeMap;
use std::fmt;

use actions_stopwatch_core::repo::RepoName;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::rsa::KeyPair;
use ring::signature::RSA_PKCS1_SHA256;
use rustls_pki_types::PrivateKeyDer;
use rustls_pki_types::pem::PemObject;
use serde::Deserialize;
use time::{Duration, OffsetDateTime};

use crate::api::Installation;

/// JWT の長さ。GitHub が許すのは 10 分まで。
const JWT_LIFE: Duration = Duration::minutes(9);
/// GitHub の時計が遅れていても断られないように、始まりを前にずらす。
const CLOCK_SKEW: Duration = Duration::minutes(1);
/// installation token は 1 時間で切れる。切れる前に取り直す。
const RENEW_BEFORE: Duration = Duration::minutes(5);
/// token に頼む権限。測るのに読むのはこれだけ。入れた所で許されている物だけを、読み取りで頼む。
/// `checks` は、公開でない repo の注記（取り消された訳）に要る。無くても run と job は読める。
pub const READS: [&str; 3] = ["actions", "checks", "metadata"];

/// 人にも記録にも見せない字。
#[derive(Clone, Deserialize)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("（秘密）")
    }
}

/// 要求に付ける名乗り。
#[derive(Debug, Default)]
pub enum Auth {
    /// 名乗らない。公開の repo を、1 時間に 60 回まで読める。
    #[default]
    Anonymous,
    /// 決まった token。手元で試すため。
    Token(Secret),
    App(App),
}

/// GitHub App。秘密鍵から短い間の token を作って使う。
#[derive(Debug)]
pub struct App {
    id: u64,
    key: AppKey,
    /// 入っている所。
    installation: Option<Installation>,
    /// token を使える repo を、この名（owner の無い名）だけに絞る。空なら、入れた repo のみな。
    only: Vec<String>,
    token: Option<InstallationToken>,
}

/// GitHub が installation に出した token（`POST /app/installations/{id}/access_tokens`）。
#[derive(Debug, Deserialize)]
pub(crate) struct InstallationToken {
    token: Secret,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
    /// 権限の名と、`read` か `write`。
    #[serde(default)]
    permissions: BTreeMap<String, String>,
}

impl App {
    pub fn new(id: u64, key: AppKey) -> Self {
        Self {
            id,
            key,
            installation: None,
            only: Vec::new(),
            token: None,
        }
    }

    /// token を `repo` だけに使えるように絞って取る（漏れても広がらない）。
    #[must_use]
    pub fn only(mut self, repo: &RepoName) -> Self {
        self.only = vec![repo.name().to_owned()];
        self
    }

    pub(crate) fn installation(&self) -> Option<&Installation> {
        self.installation.as_ref()
    }

    pub(crate) fn installed(&mut self, installation: Option<Installation>) {
        self.installation = installation;
    }

    /// token を頼む本文: 入れた所で許された [`READS`] を読み取りだけで、repo を絞るなら `repositories` も。
    pub(crate) fn token_request(&self) -> String {
        let granted = self.installation.as_ref().map(|i| &i.permissions);
        let permissions: BTreeMap<&str, &str> = READS
            .into_iter()
            .filter(|name| granted.is_some_and(|g| g.contains_key(*name)))
            .map(|name| (name, "read"))
            .collect();
        // 許された権限が分からない時は、絞らずに頼む（空の permissions は送らない）。答えの権限は keep が見る。
        let mut request = serde_json::json!({});
        if !permissions.is_empty() {
            request["permissions"] = serde_json::json!(permissions);
        }
        if !self.only.is_empty() {
            request["repositories"] = serde_json::json!(self.only);
        }
        request.to_string()
    }

    /// 持っていた token が切れかけで、取り直す時か。取り直す時は、入れた所（許された権限）も読み直す
    /// （App に Checks を後から足して承認したら、次の取り直しから頼む）。
    pub(crate) fn renewing(&self, now: OffsetDateTime) -> bool {
        self.token
            .as_ref()
            .is_some_and(|kept| kept.expires_at - RENEW_BEFORE <= now)
    }

    /// まだ使える installation token。無ければ取り直す。
    pub(crate) fn token(&self, now: OffsetDateTime) -> Option<Secret> {
        let kept = self.token.as_ref()?;
        (kept.expires_at - RENEW_BEFORE > now).then(|| kept.token.clone())
    }

    /// 今の token に付いている権限（名と、`read` か `write`）。
    pub(crate) fn permissions(&self) -> Option<&BTreeMap<String, String>> {
        Some(&self.token.as_ref()?.permissions)
    }

    /// 読み取りのほかの権限が付いた token は持たず、その権限の名（`名:段`）と、取り消すための token を返す。
    pub(crate) fn keep(
        &mut self,
        token: InstallationToken,
    ) -> Result<Secret, (Vec<String>, Secret)> {
        let beyond: Vec<String> = token
            .permissions
            .iter()
            .filter(|(_, level)| level.as_str() != "read")
            .map(|(name, level)| format!("{name}:{level}"))
            .collect();
        if !beyond.is_empty() {
            return Err((beyond, token.token));
        }
        Ok(self.token.insert(token).token.clone())
    }

    pub(crate) fn forget(&mut self) {
        self.token = None;
    }

    /// App 自身としての名乗り（RS256 の JWT）。installation token を取る時だけ使う。
    pub(crate) fn jwt(&self, now: OffsetDateTime) -> Result<Secret, BadKey> {
        let claims = format!(
            r#"{{"iat":{},"exp":{},"iss":"{}"}}"#,
            (now - CLOCK_SKEW).unix_timestamp(),
            (now + JWT_LIFE).unix_timestamp(),
            self.id,
        );
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#),
            URL_SAFE_NO_PAD.encode(claims),
        );
        let key = &self.key.0;
        let mut signature = vec![0; key.public().modulus_len()];
        key.sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            signed.as_bytes(),
            &mut signature,
        )
        .map_err(|_| BadKey)?;
        Ok(Secret(format!(
            "{signed}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        )))
    }
}

/// App の秘密鍵。
pub struct AppKey(Box<KeyPair>);

impl fmt::Debug for AppKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("（秘密鍵）")
    }
}

impl AppKey {
    /// GitHub が落とす `.pem`（RSA）を読む。
    pub fn from_pem(pem: &[u8]) -> Result<Self, BadKey> {
        let key = match PrivateKeyDer::from_pem_slice(pem) {
            Ok(PrivateKeyDer::Pkcs1(der)) => KeyPair::from_der(der.secret_pkcs1_der()),
            Ok(PrivateKeyDer::Pkcs8(der)) => KeyPair::from_pkcs8(der.secret_pkcs8_der()),
            _ => return Err(BadKey),
        };
        key.map(|key| Self(Box::new(key))).map_err(|_| BadKey)
    }
}

/// 鍵として使えない。訳に鍵の中身が混ざらないように、元の誤りは持たない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadKey;

impl fmt::Display for BadKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GitHub App の秘密鍵（RSA の PEM）として読めない")
    }
}

impl std::error::Error for BadKey {}

#[cfg(test)]
#[path = "../tests/fake/key.rs"]
mod fake_key;

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
    use time::macros::datetime;

    #[tokio::test]
    async fn signs_a_short_lived_jwt_with_either_form_of_the_key() {
        let now = datetime!(2026-12-17 00:00 UTC);
        for args in [&["2048"][..], &["-traditional", "2048"]] {
            let key = AppKey::from_pem(&fake_key::pem(args).await).unwrap();
            let public = RsaPublicKeyComponents::<Vec<u8>>::from(key.0.public());
            let jwt = App::new(42, key).jwt(now).unwrap();
            let (signed, signature) = jwt.expose().rsplit_once('.').unwrap();
            let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
            public
                .verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &signature)
                .unwrap();
            let claims = URL_SAFE_NO_PAD
                .decode(signed.split_once('.').unwrap().1)
                .unwrap();
            let claims: serde_json::Value = serde_json::from_slice(&claims).unwrap();
            let at = now.unix_timestamp();
            assert_eq!(
                claims,
                serde_json::json!({"iat": at - 60, "exp": at + 540, "iss": "42"})
            );
        }
    }

    #[test]
    fn a_broken_key_is_refused_without_showing_it() {
        let broken = "-----BEGIN RSA PRIVATE KEY-----\nc2VjcmV0\n-----END RSA PRIVATE KEY-----\n";
        for pem in ["", "secret", broken] {
            let error = AppKey::from_pem(pem.as_bytes()).unwrap_err();
            assert_eq!(error, BadKey);
        }
    }
}
