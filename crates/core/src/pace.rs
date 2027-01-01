//! GitHub に聞く間の置き方。自分で決めた 4 つの窓と、GitHub に断られた後の待ち方。

use time::{Duration, OffsetDateTime};

/// 長さ `length` の間に送ってよい数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub length: Duration,
    pub calls: usize,
}

/// 初めの値。全ての窓が許す時だけ送る。1 時間の 2000 回は、GitHub が App に許す 5000 回の 4 割。どの窓も
/// 決めた数まで使えるよう、短い窓を長い窓よりゆるくする（10 分の 350 回を 6 つ並べると、1 時間の数を越える）。
/// 動いている repo を 2 分ごと、静かな repo を 15 分ごとに読んで 60 repo ほどを測っても、一覧と job で
/// 急がない要求の分（窓ごとに 7 割）に収まる。
pub const WINDOWS: [Window; 4] = [
    window(10, 10),
    window(60, 40),
    window(600, 350),
    window(3600, 2000),
];

const fn window(seconds: i64, calls: usize) -> Window {
    Window {
        length: Duration::seconds(seconds),
        calls,
    }
}

/// GitHub の残りの回数がこれを切ったら、戻るまで送らない（使い切って断られる前に止まる）。
/// 認証がある時の値（1 時間に 5,000 回から）。認証無しは 60 回なので、1 回で止まる。
const REMAINING_FLOOR: i64 = 100;
/// 待つ長さを GitHub が言わない時の、初めの待ち。だめな間は、聞くたびに倍にする。
const FIRST_BACKOFF: Duration = Duration::minutes(1);
const MAX_BACKOFF: Duration = Duration::hours(1);
/// GitHub の言う待ちを信じる上限。残りの回数は 1 時間で戻るので、これを越える待ちは、言い違いか、時計が戻された後の物。
pub const MAX_HOLD: Duration = Duration::days(1);

/// 今は送れない。`until` から送ってよい。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    pub until: OffsetDateTime,
    pub reason: WaitReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitReason {
    /// 自分で決めた窓（その長さ）を使い切った。
    Window(Duration),
    GitHub(Limit),
}

/// GitHub の答えで決まった待ち。窓と違い、数え直せないので残しておく。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hold {
    pub until: OffsetDateTime,
    pub limit: Limit,
}

impl From<Hold> for Wait {
    fn from(hold: Hold) -> Self {
        Self {
            until: hold.until,
            reason: WaitReason::GitHub(hold.limit),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// GitHub が、待つ長さ（Retry-After）を付けて断った。
    RetryAfter,
    /// GitHub の残りの回数が、ほとんど無い。
    NearlySpent,
    /// GitHub が、待つ長さを言わずに、聞きすぎだと断った。
    Refused,
}

/// GitHub の答えのうち、次に送ってよい時を決める物。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    /// 聞きすぎだと断られた（403 か 429）。権限が無くて断られた時は入れない。
    pub over_limit: bool,
    pub retry_after: Option<Duration>,
    pub remaining: Option<i64>,
    /// 残りの回数が戻る時刻。
    pub reset: Option<OffsetDateTime>,
}

/// 窓が許すまでの待ち。`sent` は、送った時刻を古い順に（`now` より先の物は入れない）。
pub fn window_wait(
    windows: &[Window],
    sent: &[OffsetDateTime],
    now: OffsetDateTime,
) -> Option<Wait> {
    windows
        .iter()
        .filter_map(|w| {
            let oldest = sent[sent.len().checked_sub(w.calls)?];
            Some(Wait {
                until: oldest + w.length,
                reason: WaitReason::Window(w.length),
            })
        })
        .filter(|wait| wait.until > now)
        .max_by_key(|wait| wait.until)
}

/// 窓に余りがあるか。急がない要求は余りがある時だけ送り、急ぐ物の分（窓ごとに 3 割ほど）を残す。
pub fn has_spare(windows: &[Window], sent: &[OffsetDateTime], now: OffsetDateTime) -> bool {
    windows.iter().all(|w| {
        let used = sent.iter().filter(|&&at| at > now - w.length).count();
        used < (w.calls * 7 / 10).max(1)
    })
}

/// `failures` 回続けてだめだった後の待ち（初めてだめだった時は 0 を渡す）。
pub fn backoff(failures: u32) -> Duration {
    (FIRST_BACKOFF * 2_i32.pow(failures.min(10))).min(MAX_BACKOFF)
}

/// 答えを受けた後の待ち。`refusals` は、この答えの前に、待つ長さを言われずに続けて断られた数。
pub fn reply_hold(reply: &Reply, refusals: u32, now: OffsetDateTime) -> Option<Hold> {
    let told = reply
        .retry_after
        .filter(|_| reply.over_limit)
        .map(|after| Hold {
            until: now.saturating_add(after),
            limit: Limit::RetryAfter,
        });
    let spent = reply
        .reset
        .filter(|_| reply.remaining.is_some_and(|left| left < REMAINING_FLOOR))
        .map(|until| Hold {
            until,
            limit: Limit::NearlySpent,
        });
    let told = told
        .into_iter()
        .chain(spent)
        .filter(|hold| hold.until > now)
        .max_by_key(|hold| hold.until)
        .map(|hold| Hold {
            until: hold.until.min(now + MAX_HOLD),
            ..hold
        });
    told.or_else(|| {
        reply.over_limit.then(|| Hold {
            until: now + backoff(refusals),
            limit: Limit::Refused,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const NOW: OffsetDateTime = datetime!(2026-12-17 00:00 UTC);

    fn seconds(n: i64) -> Duration {
        Duration::seconds(n)
    }

    /// 数を数えやすい小さな窓（0.4.0 までの初めの値）。
    const SMALL: [Window; 4] = [
        window(10, 5),
        window(60, 20),
        window(600, 120),
        window(3600, 500),
    ];

    /// 送れるだけ送り続けても、どの窓の中の数も、決めた数を越えない。
    #[test]
    fn never_exceeds_any_window() {
        let mut sent: Vec<OffsetDateTime> = Vec::new();
        let mut now = NOW;
        while now < NOW + Duration::hours(3) {
            match window_wait(&WINDOWS, &sent, now) {
                Some(wait) => now = wait.until,
                None => {
                    sent.push(now);
                    now += Duration::milliseconds(300);
                }
            }
        }
        for w in WINDOWS {
            let most = sent
                .iter()
                .map(|&end| {
                    sent.iter()
                        .filter(|&&t| t <= end && t > end - w.length)
                        .count()
                })
                .max();
            // 決めた数ちょうどまでは使う。
            assert_eq!(most, Some(w.calls), "{:?}", w.length);
        }
    }

    #[test]
    fn spare_runs_out_before_the_window_does() {
        // 10 秒の窓は 5 件。3 件で、急がない物は止まる。
        let sent = [NOW, NOW, NOW];
        assert!(has_spare(&SMALL, &sent[..2], NOW + seconds(1)));
        assert!(!has_spare(&SMALL, &sent, NOW + seconds(1)));
        assert_eq!(window_wait(&SMALL, &sent, NOW + seconds(1)), None);
        assert!(has_spare(&SMALL, &sent, NOW + seconds(10)));
        // 1 件しか通さない窓でも、空いていれば送る。
        let narrow = [window(10, 1)];
        assert!(has_spare(&narrow, &[], NOW));
        assert!(!has_spare(&narrow, &[NOW], NOW + seconds(1)));
    }

    #[test]
    fn waits_for_the_window_that_opens_last() {
        // 10 秒の窓（5 件）と、1 分の窓（20 件）の両方が閉じている。
        let sent: Vec<_> = (0..20).map(|n| NOW + seconds(n)).collect();
        assert_eq!(
            window_wait(&SMALL, &sent, NOW + seconds(20)),
            Some(Wait {
                until: NOW + seconds(60),
                reason: WaitReason::Window(seconds(60)),
            })
        );
    }

    #[test]
    fn obeys_what_github_says_before_guessing() {
        let refused = Reply {
            over_limit: true,
            ..Reply::default()
        };
        let hold = |reply: Reply, refusals| {
            reply_hold(&reply, refusals, NOW).map(|h| ((h.until - NOW).whole_seconds(), h.limit))
        };
        let told = Reply {
            retry_after: Some(seconds(45)),
            ..refused
        };
        assert_eq!(hold(told, 3), Some((45, Limit::RetryAfter)));
        // 両方を言われたら、長い方。
        let both = Reply {
            remaining: Some(0),
            reset: Some(NOW + seconds(900)),
            ..told
        };
        assert_eq!(hold(both, 0), Some((900, Limit::NearlySpent)));
        // 遠すぎる時刻は信じない。
        let far = Reply {
            reset: Some(NOW + Duration::days(400)),
            ..both
        };
        assert_eq!(hold(far, 0), Some((86_400, Limit::NearlySpent)));
        let forever = Reply {
            retry_after: Some(Duration::MAX),
            ..refused
        };
        assert_eq!(hold(forever, 0), Some((86_400, Limit::RetryAfter)));
        // 何も言われなければ、1 分から倍々に、1 時間まで。
        let guessed: Vec<_> = (0..8).map(|n| hold(refused, n).unwrap().0 / 60).collect();
        assert_eq!(guessed, [1, 2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(hold(refused, u32::MAX), Some((3600, Limit::Refused)));
    }

    #[test]
    fn stops_before_the_last_call_is_spent() {
        let left = |remaining| {
            let reply = Reply {
                remaining: Some(remaining),
                reset: Some(NOW + seconds(900)),
                ..Reply::default()
            };
            reply_hold(&reply, 0, NOW).map(|h| h.limit)
        };
        assert_eq!(left(REMAINING_FLOOR), None);
        assert_eq!(left(REMAINING_FLOOR - 1), Some(Limit::NearlySpent));
        assert_eq!(reply_hold(&Reply::default(), 5, NOW), None);
    }
}
