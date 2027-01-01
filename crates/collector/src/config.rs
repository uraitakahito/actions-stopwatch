//! 環境変数から読む設定。誤りの文には、値を出さない（鍵や token を取り違えて渡しても、記録に残らない）。

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use actions_stopwatch_core::pace::{WINDOWS, Window};
use actions_stopwatch_github::auth::{App, AppKey, Auth, BadKey, Secret};
use actions_stopwatch_github::client::Error;
use time::Duration;

const DB: &str = "ACTIONS_STOPWATCH_DB";
const APP_ID: &str = "ACTIONS_STOPWATCH_APP_ID";
const APP_KEY_FILE: &str = "ACTIONS_STOPWATCH_APP_KEY_FILE";
const TOKEN: &str = "ACTIONS_STOPWATCH_TOKEN";
const CALLS: &str = "ACTIONS_STOPWATCH_CALLS";
const INTERVAL: &str = "ACTIONS_STOPWATCH_INTERVAL";
const IDLE_INTERVAL: &str = "ACTIONS_STOPWATCH_IDLE_INTERVAL";

const GITHUB: &str = "https://api.github.com";
const DEFAULT_INTERVAL: Duration = Duration::minutes(2);
const DEFAULT_IDLE_INTERVAL: Duration = Duration::minutes(15);
/// 一覧を聞く間。1 時間より空けると、その間に流し直された run を落としうる。
const INTERVALS: std::ops::RangeInclusive<i64> = 10..=3600;
/// GitHub が App に許す、1 時間の数。
const MOST_CALLS: usize = 5000;

#[derive(Debug)]
pub struct Config {
    pub db: PathBuf,
    pub credentials: Credentials,
    pub windows: [Window; 4],
    /// 動いている repo（1 時間の内に試みが動いた repo）の一覧を聞く間。
    pub interval: Duration,
    /// 静かな repo の一覧を聞く間。`interval` より短くしない。
    pub idle_interval: Duration,
    /// GitHub の API の頭。
    pub github: String,
}

#[derive(Debug)]
pub enum Credentials {
    App {
        id: u64,
        key_file: PathBuf,
    },
    /// 手元で試すため。
    Token(Secret),
}

impl Credentials {
    /// 鍵の file は、そのたびに読み直す（置き直せば、起こし直さずに通る）。
    pub(crate) async fn auth(&self) -> Result<Auth, Error> {
        match self {
            Self::Token(token) => Ok(Auth::Token(token.clone())),
            Self::App { id, key_file } => {
                let pem = tokio::fs::read(key_file).await.map_err(|e| {
                    tracing::warn!("{APP_KEY_FILE} の file を読めない: {e}");
                    Error::BadKey(BadKey)
                })?;
                let key = AppKey::from_pem(&pem).map_err(Error::BadKey)?;
                Ok(Auth::App(App::new(*id, key)))
            }
        }
    }
}

/// 設定の誤り。
#[derive(Debug, PartialEq, Eq)]
pub struct Invalid(String);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

impl Config {
    pub fn from_env() -> Result<Self, Invalid> {
        Self::read(|name| std::env::var_os(name))
    }

    fn read(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, Invalid> {
        // 空の字は、渡していないのと同じ。
        let var = |name: &str| var(name).filter(|value| !value.is_empty());
        let text = |name: &str| match var(name).map(OsString::into_string) {
            Some(Ok(value)) => Ok(Some(value)),
            Some(Err(_)) => Err(Invalid(format!("{name} が UTF-8 でない"))),
            None => Ok(None),
        };
        let db = var(DB).ok_or_else(|| Invalid(format!("{DB} に DB の path を渡す")))?;
        let credentials = match (text(APP_ID)?, var(APP_KEY_FILE), text(TOKEN)?) {
            (Some(id), Some(key_file), None) => Credentials::App {
                id: id
                    .parse()
                    .map_err(|_| Invalid(format!("{APP_ID} は数字で渡す")))?,
                key_file: key_file.into(),
            },
            (None, None, Some(token)) => Credentials::Token(Secret::new(token)),
            _ => {
                return Err(Invalid(format!(
                    "{APP_ID} と {APP_KEY_FILE} の 2 つか、{TOKEN} だけを渡す"
                )));
            }
        };
        let busy =
            text(INTERVAL)?.map_or(Ok(DEFAULT_INTERVAL), |text| interval(INTERVAL, &text))?;
        let idle = match text(IDLE_INTERVAL)? {
            Some(text) => interval(IDLE_INTERVAL, &text)?,
            None => DEFAULT_IDLE_INTERVAL.max(busy),
        };
        if idle < busy {
            return Err(Invalid(format!(
                "{IDLE_INTERVAL} は {INTERVAL} より短くしない"
            )));
        }
        Ok(Self {
            db: db.into(),
            credentials,
            windows: text(CALLS)?.map_or(Ok(WINDOWS), |calls| windows(&calls))?,
            interval: busy,
            idle_interval: idle,
            github: GITHUB.to_owned(),
        })
    }
}

/// 10 秒・1 分・10 分・1 時間に送ってよい数。`10,40,350,2000` の形。
fn windows(text: &str) -> Result<[Window; 4], Invalid> {
    let invalid = || {
        Invalid(format!(
            "{CALLS} は、10 秒・1 分・10 分・1 時間に送ってよい数を、小さい順に 10,40,350,2000 の形で渡す（1 から {MOST_CALLS} まで）"
        ))
    };
    let calls: Result<Vec<usize>, _> = text.split(',').map(|n| n.trim().parse()).collect();
    let calls: [usize; 4] = calls
        .map_err(|_| invalid())?
        .try_into()
        .map_err(|_| invalid())?;
    if !calls.is_sorted() || calls[0] == 0 || calls[3] > MOST_CALLS {
        return Err(invalid());
    }
    let mut windows = WINDOWS;
    for (window, calls) in windows.iter_mut().zip(calls) {
        window.calls = calls;
    }
    Ok(windows)
}

fn interval(name: &str, text: &str) -> Result<Duration, Invalid> {
    match text.trim().parse() {
        Ok(seconds) if INTERVALS.contains(&seconds) => Ok(Duration::seconds(seconds)),
        _ => Err(Invalid(format!(
            "{name} は、一覧を聞く間を秒で渡す（{} から {} まで）",
            INTERVALS.start(),
            INTERVALS.end()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: [(&str, &str); 3] = [(DB, "db"), (APP_ID, "42"), (APP_KEY_FILE, "app.pem")];

    fn read(vars: &[(&str, &str)]) -> Result<Config, Invalid> {
        Config::read(|name| {
            let mut vars = vars.iter().rev();
            vars.find(|(n, _)| *n == name).map(|(_, v)| v.into())
        })
    }

    fn with(name: &str, value: &str) -> Result<Config, Invalid> {
        read(&[&APP[..], &[(name, value)]].concat())
    }

    #[test]
    fn needs_a_db_and_one_way_to_sign_in() {
        let config = read(&APP).unwrap();
        assert!(matches!(
            config.credentials,
            Credentials::App { id: 42, .. }
        ));
        assert_eq!(config.windows, WINDOWS);
        assert_eq!(config.interval, DEFAULT_INTERVAL);
        assert_eq!(config.idle_interval, DEFAULT_IDLE_INTERVAL);

        let config = read(&[(DB, "db"), (TOKEN, "ghs_x"), (APP_ID, "")]).unwrap();
        assert!(matches!(config.credentials, Credentials::Token(_)));

        for (name, value) in [(DB, ""), (APP_ID, ""), (APP_KEY_FILE, ""), (TOKEN, "ghs_x")] {
            assert!(with(name, value).is_err(), "{name}={value}");
        }
    }

    #[test]
    fn reads_the_pace() {
        let calls = |text| with(CALLS, text).map(|c| c.windows.map(|w| w.calls));
        assert_eq!(calls("1, 2,30,400"), Ok([1, 2, 30, 400]));
        for text in [
            "5",
            "5,20,120",
            "0,20,120,500",
            "20,5,120,500",
            "5,20,120,5001",
            "a,b,c,d",
        ] {
            assert!(calls(text).is_err(), "{text}");
        }
        assert_eq!(with(INTERVAL, "60").unwrap().interval, Duration::MINUTE);
        for text in ["9", "3601", "1m", "-60"] {
            assert!(with(INTERVAL, text).is_err(), "{text}");
            assert!(with(IDLE_INTERVAL, text).is_err(), "{text}");
        }
        let idle =
            |vars: &[(&str, &str)]| read(&[&APP[..], vars].concat()).map(|c| c.idle_interval);
        assert_eq!(idle(&[(IDLE_INTERVAL, "600")]), Ok(Duration::minutes(10)));
        // 渡さなければ 15 分。動いている repo の間より短くはしない。
        assert_eq!(idle(&[(INTERVAL, "1800")]), Ok(Duration::minutes(30)));
        assert!(idle(&[(INTERVAL, "600"), (IDLE_INTERVAL, "300")]).is_err());
    }

    #[test]
    fn errors_do_not_repeat_the_value() {
        for name in [APP_ID, CALLS, INTERVAL, IDLE_INTERVAL] {
            let error = with(name, "ghs_secret").unwrap_err().to_string();
            assert!(error.contains(name) && !error.contains("ghs_secret"));
        }
        let config = read(&[(DB, "db"), (TOKEN, "ghs_secret")]).unwrap();
        assert!(!format!("{config:?}").contains("ghs_secret"));
    }
}
