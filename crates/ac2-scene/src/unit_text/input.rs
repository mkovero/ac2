//! Inputs of the stream as typed: this rig's by number, another rig's (a remote input) by
//! its rig and that rig's input, in the words the CLI prints it: `ketunkolo:2` or
//! `ketunkolo in 2`. Parsing is pure; the CLI resolves a name against the open stream.

use std::fmt;
use std::str::FromStr;

use super::{Channel, Channels, UnitError, channel_number, fail};

/// One input of the stream as typed, unresolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputChannel {
    /// This rig's input, zero-based.
    Local(u16),
    /// Another rig's input: the rig as named, and its input as that rig numbers it,
    /// zero-based.
    Remote {
        /// The rig's name.
        rig: String,
        /// Its input, zero-based.
        channel: u16,
    },
}

impl InputChannel {
    /// The same input: a rig name matches whatever its case.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local(a), Self::Local(b)) => a == b,
            (Self::Remote { rig: a, channel: x }, Self::Remote { rig: b, channel: y }) => {
                x == y && a.eq_ignore_ascii_case(b)
            }
            _ => false,
        }
    }
}

impl fmt::Display for InputChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(c) => write!(f, "{}", u32::from(*c) + 1),
            Self::Remote { rig, channel } => {
                f.write_str(&crate::remote_inputs::remote_name(rig, *channel, None))
            }
        }
    }
}

/// One item of an input list: an input, or a run of this rig's inputs.
enum Item {
    One(InputChannel),
    Run(u16, u16),
}

/// A word that is a local number or run (`3`, `3-6`); anything else starts a rig's name.
fn is_number_word(w: &str) -> bool {
    w.chars().all(|c| c.is_ascii_digit() || c == '-')
}

const EXPECTED: &str = "expected an input number like 1, or another rig's input like \
                        ketunkolo:2 or \"ketunkolo in 2\"";

/// The items of `s`: comma-separated parts, each holding numbers, runs and rig inputs
/// separated by spaces. A rig's name may hold spaces, so it runs up to the `:` or the word
/// `in` that ends it.
fn items(s: &str) -> Result<Vec<Item>, UnitError> {
    let mut out = Vec::new();
    for part in s.split(',') {
        let words: Vec<&str> = part.split_whitespace().collect();
        if words.is_empty() {
            return fail(format!("{s:?}: empty input in list"));
        }
        let mut i = 0;
        while i < words.len() {
            let w = words[i];
            if is_number_word(w) {
                out.push(match w.split_once('-') {
                    Some((a, b)) => Item::Run(channel_number(s, a)?, channel_number(s, b)?),
                    None => Item::One(InputChannel::Local(channel_number(s, w)?)),
                });
                i += 1;
                continue;
            }
            // A rig's name: up to a word with `:` (`rig:N`) or up to `in N`.
            let mut j = i;
            let (rig, number) = loop {
                let Some(&x) = words.get(j) else {
                    return fail(format!("{s:?}: {EXPECTED}"));
                };
                if let Some((last, n)) = x.rsplit_once(':') {
                    let mut name = words[i..j].to_vec();
                    name.push(last);
                    i = j + 1;
                    break (name.join(" "), n.to_owned());
                }
                if j > i && x.eq_ignore_ascii_case("in") {
                    let Some(&n) = words.get(j + 1) else {
                        return fail(format!("{s:?}: {EXPECTED}"));
                    };
                    let name = words[i..j].join(" ");
                    i = j + 2;
                    break (name, n.to_owned());
                }
                j += 1;
            };
            let rig = rig.trim().to_owned();
            if rig.is_empty() || number.trim().is_empty() {
                return fail(format!("{s:?}: {EXPECTED}"));
            }
            out.push(Item::One(InputChannel::Remote {
                rig,
                channel: channel_number(s, &number)?,
            }));
        }
    }
    Ok(out)
}

impl FromStr for InputChannel {
    type Err = UnitError;
    fn from_str(s: &str) -> Result<Self, UnitError> {
        match items(s)?.as_mut_slice() {
            [Item::One(c)] if !s.contains(',') => Ok(std::mem::replace(c, Self::Local(0))),
            _ => fail(format!("{s:?}: one input, {EXPECTED}")),
        }
    }
}

/// A list of inputs: this rig's by number and run, other rigs' by name, mixed:
/// `1,2`, `1 2`, `3-6`, `1,ketunkolo:11`. Unique, in the order given; an input listed
/// twice is refused (likely a typo for another one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputChannels(pub Vec<InputChannel>);

impl InputChannels {
    /// Whether any input is another rig's, so the stream must be asked to resolve it.
    pub fn has_remote(&self) -> bool {
        self.0
            .iter()
            .any(|c| matches!(c, InputChannel::Remote { .. }))
    }
}

impl FromStr for InputChannels {
    type Err = UnitError;
    fn from_str(s: &str) -> Result<Self, UnitError> {
        let mut out: Vec<InputChannel> = Vec::new();
        let mut push = |c: InputChannel| {
            if out.iter().any(|x| x.same(&c)) {
                return fail(format!("{s:?}: input {c} listed twice"));
            }
            out.push(c);
            Ok(())
        };
        for item in items(s)? {
            match item {
                Item::One(c) => push(c)?,
                Item::Run(a, b) if b < a => {
                    return fail(format!("{s:?}: range {}-{} runs backwards", a + 1, b + 1));
                }
                Item::Run(a, b) => {
                    for c in a..=b {
                        push(InputChannel::Local(c))?;
                    }
                }
            }
        }
        Ok(Self(out))
    }
}

/// The refusal of another rig's input where only this rig's own is meant: what an input
/// carries, its mic, calibration and pairs belong to the rig the input is on.
fn on_its_rig(s: &str, c: &InputChannel) -> UnitError {
    let rig = match c {
        InputChannel::Remote { rig, .. } => rig.as_str(),
        InputChannel::Local(_) => "its rig",
    };
    // The app refuses a change on another rig's input in the same words.
    UnitError(format!(
        "{s:?}: {c} is {rig}'s input: {}",
        crate::remote_inputs::set_on_rig(rig)
    ))
}

/// This rig's input by number; another rig's is refused, naming the rig to set it on.
pub fn this_rig_input(s: &str) -> Result<Channel, UnitError> {
    match s.parse::<InputChannel>()? {
        InputChannel::Local(c) => Ok(Channel(c)),
        c => Err(on_its_rig(s, &c)),
    }
}

/// This rig's inputs, as [`Channels`]; another rig's is refused, naming the rig to set it on.
pub fn this_rig_inputs(s: &str) -> Result<Channels, UnitError> {
    let list = s.parse::<InputChannels>()?;
    list.0
        .iter()
        .map(|c| match c {
            InputChannel::Local(n) => Ok(*n),
            c => Err(on_its_rig(s, c)),
        })
        .collect::<Result<_, _>>()
        .map(Channels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(rig: &str, n: u16) -> InputChannel {
        InputChannel::Remote {
            rig: rig.into(),
            channel: n - 1,
        }
    }

    fn list(s: &str) -> Vec<InputChannel> {
        s.parse::<InputChannels>()
            .unwrap_or_else(|e| panic!("{s}: {e}"))
            .0
    }

    #[test]
    fn one_input_is_a_number_or_a_rigs_input() {
        let one = |s: &str| {
            s.parse::<InputChannel>()
                .unwrap_or_else(|e| panic!("{s}: {e}"))
        };
        assert_eq!(one("3"), InputChannel::Local(2));
        assert_eq!(one("ketunkolo:11"), remote("ketunkolo", 11));
        assert_eq!(one("ketunkolo in 11"), remote("ketunkolo", 11));
        assert_eq!(one(" Ketunkolo IN 11 "), remote("Ketunkolo", 11));
        assert_eq!(one("my rig in 2"), remote("my rig", 2));
        assert_eq!(one("my rig:2"), remote("my rig", 2));
        assert_eq!(one("ac2pi-0ab1c6:1"), remote("ac2pi-0ab1c6", 1));
        assert_eq!(one("2nd-rig in 1"), remote("2nd-rig", 1));
    }

    #[test]
    fn an_input_reads_back_as_the_cli_names_it() {
        assert_eq!(InputChannel::Local(2).to_string(), "3");
        assert_eq!(remote("ketunkolo", 11).to_string(), "ketunkolo in 11");
        for s in ["3", "ketunkolo in 11", "my rig in 2"] {
            assert_eq!(
                s.parse::<InputChannel>().map(|c| c.to_string()),
                Ok(s.into())
            );
        }
    }

    #[test]
    fn lists_mix_numbers_runs_and_names() {
        use InputChannel::Local;
        assert_eq!(list("1,ketunkolo:11"), [Local(0), remote("ketunkolo", 11)]);
        assert_eq!(
            list("1-2 ketunkolo in 3, 5"),
            [Local(0), Local(1), remote("ketunkolo", 3), Local(4)]
        );
        assert_eq!(
            list("ketunkolo in 1, ac2pi-0ab1c6:1 4"),
            [remote("ketunkolo", 1), remote("ac2pi-0ab1c6", 1), Local(3)]
        );
        assert_eq!(list("1 2"), [Local(0), Local(1)]);
        assert!(list("1,ketunkolo:2").len() == 2);
        assert!(InputChannels(list("1,ketunkolo:2")).has_remote());
        assert!(!InputChannels(list("1-3")).has_remote());
    }

    #[test]
    fn a_setting_of_another_rigs_input_is_sent_to_that_rig() {
        assert_eq!(this_rig_input("3"), Ok(Channel(2)));
        assert_eq!(this_rig_inputs("1-2,4"), Ok(Channels(vec![0, 1, 3])));
        let e = this_rig_input("ketunkolo:2").expect_err("remote").0;
        assert!(
            e.ends_with("ketunkolo in 2 is ketunkolo's input: set on ketunkolo"),
            "{e}"
        );
        assert!(this_rig_inputs("1,ketunkolo in 2").is_err());
        assert!(
            this_rig_input("300")
                .expect_err("too high")
                .0
                .contains("above 256")
        );
    }

    #[test]
    fn refusals_say_why() {
        let err = |s: &str| match s.parse::<InputChannels>() {
            Ok(v) => panic!("{s}: accepted {v:?}"),
            Err(e) => e.0,
        };
        assert!(err("32769").contains("channel above 256"));
        assert!(err("0").contains("numbered from 1"));
        assert!(err("ketunkolo").contains("ketunkolo:2"));
        assert!(err("ketunkolo in").contains("ketunkolo:2"));
        assert!(err("ketunkolo:").contains("ketunkolo:2"));
        assert!(err(":3").contains("ketunkolo:2"));
        assert!(err("ketunkolo:0").contains("numbered from 1"));
        assert!(err("ketunkolo:x").contains("channel number"));
        assert!(err("1,,2").contains("empty input"));
        assert!(err("3-1").contains("backwards"));
        assert!(err("1,1").contains("listed twice"));
        assert!(err("2,1-3").contains("listed twice"));
        assert!(err("ketunkolo:2, KETUNKOLO in 2").contains("listed twice"));
        assert!("1,2".parse::<InputChannel>().is_err());
        assert!("1-2".parse::<InputChannel>().is_err());
        assert!("1 ketunkolo:2".parse::<InputChannel>().is_err());
    }
}
