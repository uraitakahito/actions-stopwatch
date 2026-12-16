//! 取り消された job の、取り消しの訳。
//!
//! 時間の上限（`timeout-minutes`）で切れた job も、人が止めた job も、後の run に場所を譲った job も、GitHub は同じ
//! `cancelled` で返す。違いは、job に付く注記（annotation）の文にだけ出る。GitHub が文を変えたら、直すのはここだけ。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    /// 時間の上限で切れた。落ちて終わった物の 1 つ。
    TimeLimit,
    /// 人が止めたか、後の run に場所を譲った。
    Other,
    /// 知っている文が無く、見分けられない。
    Unclear,
}

const TIME_LIMIT: &str = "The job has exceeded the maximum execution time of ";
const OTHER: [&str; 2] = [
    "Canceling since a higher priority waiting request for ",
    "The run was canceled by ",
];

impl CancelReason {
    const ALL: [Self; 3] = [Self::TimeLimit, Self::Other, Self::Unclear];

    /// 注記の文の並びから判じる。どの取り消しにも付く「The operation was canceled.」だけなら、見分けられない。
    pub fn from_messages<'a>(messages: impl IntoIterator<Item = &'a str>) -> Self {
        let mut reason = Self::Unclear;
        for message in messages {
            if message.starts_with(TIME_LIMIT) {
                return Self::TimeLimit;
            }
            if OTHER.iter().any(|known| message.starts_with(known)) {
                reason = Self::Other;
            }
        }
        reason
    }

    /// DB に残す語。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TimeLimit => "time_limit",
            Self::Other => "other",
            Self::Unclear => "unclear",
        }
    }

    pub fn from_word(word: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == word)
            .unwrap_or(Self::Unclear)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALWAYS: &str = "The operation was canceled.";

    /// 文は、実物の job に付いていた物。
    #[test]
    fn tells_a_time_limit_from_other_cancellations() {
        let read = |first: &str| CancelReason::from_messages([first, ALWAYS]);
        assert_eq!(
            read("The job has exceeded the maximum execution time of 55m0s"),
            CancelReason::TimeLimit
        );
        assert_eq!(
            read(
                "Canceling since a higher priority waiting request for site-refs/pull/279/merge exists"
            ),
            CancelReason::Other
        );
        assert_eq!(
            read("The run was canceled by @octocat."),
            CancelReason::Other
        );
    }

    #[test]
    fn does_not_guess_from_an_unknown_text() {
        assert_eq!(
            CancelReason::from_messages([ALWAYS, "Something new"]),
            CancelReason::Unclear
        );
        assert_eq!(CancelReason::from_messages([]), CancelReason::Unclear);
    }

    #[test]
    fn words_come_back() {
        for reason in CancelReason::ALL {
            assert_eq!(CancelReason::from_word(reason.as_str()), reason);
        }
    }
}
