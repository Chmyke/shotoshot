//! ROLE: The rules by which the Microsoft Store package takes the bare Print Screen key from the
//! Windows Snipping Tool and gives it back, and the file that remembers them. Pure: the Windows
//! crate reads and writes the option and the file (`shotoshot-app`, `print_screen.rs`).
//! INVARIANTS: Nothing is changed without the user's consent, the original value is saved before
//! the change, and an option the user turned on again is left alone.
use std::path::{Path, PathBuf};

const HEADER: &str = "shotoshot-print-screen 1";

/// The Windows option as it was before Shotoshot turned it off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Before {
    /// The value did not exist: Windows 11 then gives the key to the Snipping Tool.
    Absent,
    Value(u32),
}

/// What the package remembers between two runs. `before` is there only while the option is, or
/// is about to be, turned off by this package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub allowed: bool,
    pub before: Option<Before>,
}
impl State {
    pub fn encode(&self) -> String {
        let before = match self.before {
            None => "none".to_string(),
            Some(Before::Absent) => "absent".to_string(),
            Some(Before::Value(value)) => value.to_string(),
        };
        format!(
            "{HEADER}\nallowed {}\nbefore {before}\n",
            u8::from(self.allowed)
        )
    }
    /// None for anything but what `encode` writes: a damaged file is never taken for consent.
    pub fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let allowed = match lines.next()? {
            "allowed 0" => false,
            "allowed 1" => true,
            _ => return None,
        };
        let before = match lines.next()?.strip_prefix("before ")? {
            "none" => None,
            "absent" => Some(Before::Absent),
            value => Some(Before::Value(value.parse().ok()?)),
        };
        lines.next().is_none().then_some(Self { allowed, before })
    }
}

/// The state file of the package `family`; `local` is %LOCALAPPDATA%. Windows removes it with the
/// package.
/// PITFALL: never in `LocalCache\Local\Shotoshot`: creating that folder would change the one
/// `store::data_folder` picks, and hide the shared settings and board.
pub fn state_path(local: &Path, family: &str) -> PathBuf {
    local
        .join("Packages")
        .join(family)
        .join("LocalState")
        .join("print-screen.txt")
}

/// What to do before registering a bare Print Screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    /// The user must agree first; nothing may change.
    Ask,
    /// The option is already off: the key can be registered without changing Windows.
    Free,
    /// Save this state, then turn the option off.
    Change(State),
    /// The user turned the option on again: save a state without consent and leave it on.
    Withdraw,
}

/// `option` is the Windows option now, None when the value does not exist.
pub fn take(option: Option<u32>, state: State) -> Take {
    if option == Some(0) {
        Take::Free
    } else if state.before.is_some() {
        Take::Withdraw
    } else if state.allowed {
        Take::Change(State {
            before: Some(option.map_or(Before::Absent, Before::Value)),
            ..state
        })
    } else {
        Take::Ask
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GiveBack {
    /// Quit, update or removal: the consent stays for the next start.
    Pause,
    /// No Shotoshot shortcut uses the key any more: the consent ends.
    Unused,
}

/// How to give the key back: write `write` to the option if there is one, then save `state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Return {
    pub write: Option<Before>,
    pub state: State,
}

pub fn give_back(option: Option<u32>, state: State, why: GiveBack) -> Return {
    // Taken by Shotoshot but no longer off: the user's own choice since then wins.
    let overruled = state.before.is_some() && option != Some(0);
    Return {
        write: state.before.filter(|_| !overruled),
        state: State {
            allowed: state.allowed && !overruled && why == GiveBack::Pause,
            before: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Before::{Absent, Value as V};

    fn st(allowed: bool, before: Option<Before>) -> State {
        State { allowed, before }
    }

    #[test]
    fn states_survive_a_round_trip() {
        for allowed in [false, true] {
            for before in [
                None,
                Some(Absent),
                Some(V(0)),
                Some(V(1)),
                Some(V(u32::MAX)),
            ] {
                let state = st(allowed, before);
                assert_eq!(State::decode(&state.encode()), Some(state));
            }
        }
        assert_eq!(
            st(true, Some(V(1))).encode(),
            "shotoshot-print-screen 1\nallowed 1\nbefore 1\n"
        );
    }

    #[test]
    fn a_damaged_file_gives_no_state() {
        for text in [
            "",
            "shotoshot-print-screen 2\nallowed 1\nbefore none\n",
            "shotoshot-print-screen 1\nallowed 1\n",
            "shotoshot-print-screen 1\nallowed 1\nbefore none\nmore\n",
            "shotoshot-print-screen 1\nallowed yes\nbefore none\n",
            "shotoshot-print-screen 1\nallowed 1\nbefore -1\n",
        ] {
            assert_eq!(State::decode(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_state_never_makes_a_data_folder() {
        let local = Path::new("local");
        let path = state_path(local, "F");
        let expected = local
            .join("Packages")
            .join("F")
            .join("LocalState")
            .join("print-screen.txt");
        assert_eq!(path, expected);
        assert!(path.components().all(|c| c.as_os_str() != "LocalCache"));
    }

    #[test]
    fn nothing_changes_without_consent() {
        assert_eq!(take(None, st(false, None)), Take::Ask);
        assert_eq!(take(Some(1), st(false, None)), Take::Ask);
        assert_eq!(take(Some(0), st(false, None)), Take::Free);
    }

    #[test]
    fn consent_keeps_the_original_value() {
        let allowed = st(true, None);
        assert_eq!(take(None, allowed), Take::Change(st(true, Some(Absent))));
        assert_eq!(take(Some(1), allowed), Take::Change(st(true, Some(V(1)))));
        assert_eq!(take(Some(0), allowed), Take::Free);
        assert_eq!(take(Some(0), st(true, Some(V(1)))), Take::Free);
    }

    #[test]
    fn an_option_turned_on_again_after_a_crash_wins() {
        let taken = st(true, Some(V(1)));
        assert_eq!(take(Some(1), taken), Take::Withdraw);
        assert_eq!(take(None, taken), Take::Withdraw);
    }

    #[test]
    fn quit_gives_back_and_keeps_consent() {
        let back = give_back(Some(0), st(true, Some(Absent)), GiveBack::Pause);
        assert_eq!(back.write, Some(Absent));
        assert_eq!(back.state, st(true, None));
    }

    #[test]
    fn an_unused_key_gives_back_and_withdraws() {
        let back = give_back(Some(0), st(true, Some(Absent)), GiveBack::Unused);
        assert_eq!(back.write, Some(Absent));
        assert_eq!(back.state, st(false, None));
    }

    #[test]
    fn the_users_choice_wins_when_giving_back() {
        for option in [Some(1), None] {
            for why in [GiveBack::Pause, GiveBack::Unused] {
                let back = give_back(option, st(true, Some(V(1))), why);
                assert_eq!(back.write, None);
                assert_eq!(back.state, st(false, None));
            }
        }
    }

    #[test]
    fn what_was_not_taken_is_not_given_back() {
        for option in [None, Some(0), Some(1)] {
            let pause = give_back(option, st(true, None), GiveBack::Pause);
            assert_eq!((pause.write, pause.state), (None, st(true, None)));
            let unused = give_back(option, st(true, None), GiveBack::Unused);
            assert_eq!((unused.write, unused.state), (None, st(false, None)));
        }
    }
}
