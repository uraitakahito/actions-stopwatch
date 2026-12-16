//! GitHub に後で聞く物 1 件の、状態の移り変わり。
//!
//! 表に無い移り変わりは、断られる（[`rust_fsm::TransitionImpossibleError`]）。DB には状態の語を残し、起き直した時は
//! [`item::StateMachine::from_state`] で続ける。

rust_fsm::state_machine! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    /// - `Queued` 聞く番を待っている。`Retrying` 前に聞いて、だめだった
    /// - `Done` 取れた。`GivenUp` もう聞かない
    /// - `StillRunning` は、取れたが、GitHub の側がまだ終わっていない
    pub item(Queued)

    Queued => {
        Got => Done,
        StillRunning => Queued,
        Failed => Retrying,
    },
    Retrying => {
        Got => Done,
        StillRunning => Queued,
        Failed => Retrying,
        Exhausted => GivenUp,
    }
}

pub use item::{Input, State};

const WORDS: [(State, &str); 4] = [
    (State::Queued, "queued"),
    (State::Retrying, "retrying"),
    (State::Done, "done"),
    (State::GivenUp, "given_up"),
];

/// DB に残す語。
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

/// `state` で `input` が起きた後の状態。
pub fn next(state: State, input: Input) -> Result<State, rust_fsm::TransitionImpossibleError> {
    let mut machine = item::StateMachine::from_state(state);
    machine.consume(&input)?;
    Ok(*machine.state())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_moves_are_possible() {
        use Input::{Exhausted, Failed, Got, StillRunning};
        use State::{Done, GivenUp, Queued, Retrying};
        let moves = [
            (Queued, [Some(Done), Some(Queued), Some(Retrying), None]),
            (
                Retrying,
                [Some(Done), Some(Queued), Some(Retrying), Some(GivenUp)],
            ),
            (Done, [None; 4]),
            (GivenUp, [None; 4]),
        ];
        for (from, to) in moves {
            for (input, to) in [Got, StillRunning, Failed, Exhausted].into_iter().zip(to) {
                assert_eq!(next(from, input).ok(), to, "{from:?} {input:?}");
            }
        }
    }

    #[test]
    fn words_come_back() {
        for (state, _) in WORDS {
            assert_eq!(from_word(word(state)), Some(state));
        }
        assert_eq!(from_word("other"), None);
    }
}
