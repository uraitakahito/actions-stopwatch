//! 収集が「動いている・待っている・止まっている」の、どれなのか。
//!
//! 移り変わりは下の表だけ。訳と、また送れるようになる時刻は、状態の隣に置く。

use time::{Duration, OffsetDateTime};

use crate::pace::{Limit, Wait, WaitReason};

rust_fsm::state_machine! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    /// - `Running` 集めている。
    /// - `Waiting` 送れない。訳が無くなれば、自分で続ける。
    /// - `Stopped` 起きていない。
    pub machine(Stopped)

    Stopped => { Started => Running, },
    Running => { Held => Waiting, Signalled => Stopped, Lost => Stopped, },
    Waiting => { Held => Waiting, Resumed => Running, Signalled => Stopped, Lost => Stopped, }
}

pub use machine::{Input, State};

/// 息の届く間は、長くても 1 分と要求 1 つ分。これだけ途絶えたら、止まったとみなす。
pub const LOST_AFTER: Duration = Duration::minutes(5);
/// 自分で決めた窓の待ちは、これより長い物だけを「待っている」とする（短い待ちは、ふだんの間の置き方）。
const SHORT_WAIT: Duration = Duration::minutes(1);

/// 状態の訳。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// 自分で決めた窓を使い切った。
    CallLimit,
    /// GitHub が、待つ長さを言って断った。
    RetryAfter,
    /// GitHub の残りの回数が少ない。
    NearlySpent,
    /// GitHub が、待つ長さを言わずに断った。
    Refused,
    /// GitHub に届かない。
    GithubFailing,
    /// 認証が通らない。
    Unauthorized,
    /// 止める合図で終わった。
    Signal,
    /// 合図が無いまま、息が途絶えた。
    HeartbeatLost,
}

impl Reason {
    const ALL: [Self; 8] = [
        Self::CallLimit,
        Self::RetryAfter,
        Self::NearlySpent,
        Self::Refused,
        Self::GithubFailing,
        Self::Unauthorized,
        Self::Signal,
        Self::HeartbeatLost,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CallLimit => "call_limit",
            Self::RetryAfter => "retry_after",
            Self::NearlySpent => "nearly_spent",
            Self::Refused => "refused",
            Self::GithubFailing => "github_failing",
            Self::Unauthorized => "unauthorized",
            Self::Signal => "signal",
            Self::HeartbeatLost => "heartbeat_lost",
        }
    }

    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|known| known.as_str() == word)
    }
}

impl From<Limit> for Reason {
    fn from(limit: Limit) -> Self {
        match limit {
            Limit::RetryAfter => Self::RetryAfter,
            Limit::NearlySpent => Self::NearlySpent,
            Limit::Refused => Self::Refused,
        }
    }
}

/// 送れない間。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pause {
    pub until: OffsetDateTime,
    pub reason: Reason,
    /// [`Reason::CallLimit`] の時の、使い切った窓の長さ。
    pub window: Option<Duration>,
}

impl From<Wait> for Pause {
    fn from(Wait { until, reason }: Wait) -> Self {
        let (reason, window) = match reason {
            WaitReason::Window(length) => (Reason::CallLimit, Some(length)),
            WaitReason::GitHub(limit) => (limit.into(), None),
        };
        Self {
            until,
            reason,
            window,
        }
    }
}

impl Pause {
    /// ふだんの間の置き方で、「待っている」と言うほどではないか。
    pub fn is_short(&self, now: OffsetDateTime) -> bool {
        self.window.is_some() && self.until <= now + SHORT_WAIT
    }
}

/// 状態が変わった所。いちばん新しい物が、今の状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub at: OffsetDateTime,
    pub state: State,
    pub reason: Option<Reason>,
    pub window: Option<Duration>,
    /// 待っている時の、また送れるようになる時刻。
    pub resumes_at: Option<OffsetDateTime>,
}

impl Event {
    pub fn new(at: OffsetDateTime, state: State, reason: Option<Reason>) -> Self {
        Self {
            at,
            state,
            reason,
            window: None,
            resumes_at: None,
        }
    }

    pub fn waiting(at: OffsetDateTime, pause: Pause) -> Self {
        Self {
            window: pause.window,
            resumes_at: Some(pause.until),
            ..Self::new(at, State::Waiting, Some(pause.reason))
        }
    }

    /// 最後の息が `heartbeat` の収集が、`now` にはどうなっているか。息が途絶えていれば、止まっている。
    pub fn seen_at(self, heartbeat: OffsetDateTime, now: OffsetDateTime) -> Self {
        // 時計が戻されると、息は先の時刻になる。それも、今の収集の息ではない。
        if self.state != State::Stopped && (now - heartbeat).abs() > LOST_AFTER {
            return Self::new(heartbeat, State::Stopped, Some(Reason::HeartbeatLost));
        }
        self
    }
}

const WORDS: [(State, &str); 3] = [
    (State::Running, "running"),
    (State::Waiting, "waiting"),
    (State::Stopped, "stopped"),
];

/// DB と API に書く語。
pub fn word(state: State) -> &'static str {
    WORDS
        .iter()
        .find(|(known, _)| *known == state)
        .map_or("", |(_, word)| word)
}

pub fn from_word(word: &str) -> Option<State> {
    WORDS
        .iter()
        .find(|(_, known)| *known == word)
        .map(|(state, _)| *state)
}

/// 次の状態。表に無い移り変わりは誤り。
pub fn next(state: State, input: Input) -> Result<State, rust_fsm::TransitionImpossibleError> {
    let mut machine = machine::StateMachine::from_state(state);
    machine.consume(&input)?;
    Ok(*machine.state())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: OffsetDateTime = time::macros::datetime!(2026-12-17 00:00 UTC);

    #[test]
    fn only_the_listed_moves_are_possible() {
        use State::{Running, Stopped, Waiting};
        let inputs = [
            Input::Started,
            Input::Held,
            Input::Resumed,
            Input::Signalled,
            Input::Lost,
        ];
        let moves = [
            (Stopped, [Some(Running), None, None, None, None]),
            (
                Running,
                [None, Some(Waiting), None, Some(Stopped), Some(Stopped)],
            ),
            (
                Waiting,
                [
                    None,
                    Some(Waiting),
                    Some(Running),
                    Some(Stopped),
                    Some(Stopped),
                ],
            ),
        ];
        for (from, expected) in moves {
            for (input, to) in inputs.into_iter().zip(expected) {
                assert_eq!(next(from, input).ok(), to, "{from:?} {input:?}");
            }
        }
    }

    #[test]
    fn words_come_back() {
        for (state, name) in WORDS {
            assert_eq!(from_word(word(state)), Some(state));
            assert_eq!(word(state), name);
        }
        for reason in Reason::ALL {
            assert_eq!(Reason::from_word(reason.as_str()), Some(reason));
        }
        assert_eq!(from_word("asleep"), None);
        assert_eq!(Reason::from_word("asleep"), None);
    }

    #[test]
    fn only_a_short_wait_of_our_own_is_not_worth_telling() {
        let pause = |reason, seconds| {
            Pause::from(Wait {
                until: NOW + Duration::seconds(seconds),
                reason,
            })
        };
        let window = WaitReason::Window(Duration::HOUR);
        assert!(pause(window, 60).is_short(NOW));
        assert!(!pause(window, 61).is_short(NOW));
        assert!(!pause(WaitReason::GitHub(Limit::RetryAfter), 1).is_short(NOW));
    }

    #[test]
    fn is_stopped_once_the_heartbeat_is_lost() {
        let running = Event::new(NOW, State::Running, None);
        let lost = |heartbeat| Event::new(heartbeat, State::Stopped, Some(Reason::HeartbeatLost));
        assert_eq!(running.seen_at(NOW, NOW + LOST_AFTER), running);
        let late = NOW + LOST_AFTER + Duration::SECOND;
        assert_eq!(running.seen_at(NOW, late), lost(NOW));
        // 時計が戻された。
        assert_eq!(running.seen_at(late, NOW), lost(late));
        let signalled = Event::new(NOW, State::Stopped, Some(Reason::Signal));
        assert_eq!(signalled.seen_at(NOW, late), signalled);
    }
}
