//! Inputs of the stream as typed: this rig's by number, another rig's (a remote input) by
//! its rig and that rig's input, in the words the CLI prints it: `ketunkolo:2` or
//! `ketunkolo in 2`; an output opened as a source by its output, `out6` or `out 6` on this
//! rig, `ketunkolo:out6` or `ketunkolo out 6` on another. Parsing is pure; the CLI resolves
//! a name against the open stream.

use std::fmt;
use std::str::FromStr;

use super::{Channel, Channels, UnitError, channel_number, fail};

/// One input of the stream as typed, unresolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputChannel {
    /// This rig's input, zero-based.
    Local(u16),
    /// This rig's output opened as a source, zero-based.
    Output(u16),
    /// Another rig's input: the rig as named, and its stream channel as that rig numbers
    /// it, the channel a remote input holds: its input zero-based, or `OUT_BASE + n` for
    /// its output `n` opened as a source.
    Remote {
        /// The rig's name.
        rig: String,
        /// Its stream channel.
        channel: u16,
    },
}

impl InputChannel {
    /// The same input: a rig name matches whatever its case.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local(a), Self::Local(b)) | (Self::Output(a), Self::Output(b)) => a == b,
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
            Self::Output(n) => f.write_str(&crate::meter::output_source_name(*n)),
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

const EXPECTED: &str = "expected an input number like 1, an output opened as a source like \
                        out6, or another rig's input like ketunkolo:2, \"ketunkolo in 2\" or \
                        ketunkolo:out6";

/// The output number of `outN` (`out6`), zero-based; `None` when `w` is not one.
fn out_word(s: &str, w: &str) -> Option<Result<u16, UnitError>> {
    let rest = w.get(..3).filter(|p| p.eq_ignore_ascii_case("out"))?;
    let digits = &w[rest.len()..];
    (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
        .then(|| channel_number(s, digits))
}

/// Whether `words[j]` ends a rig's name begun at `words[i]`: a word with `:` (`rig:2`,
/// `rig:out6`), or, after at least one word of the name, `in` or `out` before a number. A
/// rig's name may itself hold those words (`front out`, `rack out2`), so only a word
/// followed by its number ends it.
fn ends_rig_name(words: &[&str], i: usize, j: usize) -> bool {
    let x = words[j];
    if x.contains(':') {
        return true;
    }
    j > i
        && (x.eq_ignore_ascii_case("in") || x.eq_ignore_ascii_case("out"))
        && words.get(j + 1).is_some_and(|n| is_digits(n))
}

/// Whether `w` is a whole number word.
fn is_digits(w: &str) -> bool {
    !w.is_empty() && w.chars().all(|c| c.is_ascii_digit())
}

/// Whether `words[i]` begins one of this rig's outputs: `out5`, or `out` before a number.
fn is_output_word(words: &[&str], i: usize) -> bool {
    let w = words[i];
    let out = w.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("out"));
    (out && is_digits(&w[3..]))
        || (w.eq_ignore_ascii_case("out") && words.get(i + 1).is_some_and(|n| is_digits(n)))
}

/// Whether the words from `words[i]` name another rig's input: a word ending a rig's name
/// comes before the next number, and `words[i]` does not begin one of this rig's outputs.
/// An item that begins with `outN` or `out N` is always this rig's output, so `out2 pupu:3`
/// is output 2 and pupu's input 3, `out 2 3` output 2 and input 3. A rig whose name begins
/// so is written quoted, as an item of its own ([`quoted_rig`]).
fn starts_rig_name(words: &[&str], i: usize) -> bool {
    if is_output_word(words, i) {
        return false;
    }
    for j in i..words.len() {
        if j > i && is_number_word(words[j]) {
            return false;
        }
        if ends_rig_name(words, i, j) {
            return true;
        }
    }
    false
}

/// A comma-separated item that is a quoted rig's name and its input: `"out2 pupu":3`,
/// `"out2 pupu" in 3`, `"out2 pupu":out6` or `"out2 pupu" out 6`; `None` when `part` does
/// not begin with a quote.
fn quoted_rig(s: &str, part: &str) -> Option<Result<InputChannel, UnitError>> {
    let inner = part.trim().strip_prefix('"')?;
    let Some((rig, rest)) = inner.split_once('"') else {
        return Some(fail(format!(
            "{s:?}: a rig's name opened with \" is not closed"
        )));
    };
    let rig = rig.trim();
    let rest = rest.trim();
    let number = match rest.strip_prefix(':') {
        Some(n) => Some(n.trim().to_owned()),
        None => match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            [w, n] if w.eq_ignore_ascii_case("in") => Some((*n).to_owned()),
            [w, n] if w.eq_ignore_ascii_case("out") => Some(format!("out{n}")),
            _ => None,
        },
    };
    Some(match number {
        Some(n) if !rig.is_empty() && !n.is_empty() => {
            remote_number(s, &n).map(|channel| InputChannel::Remote {
                rig: rig.to_owned(),
                channel,
            })
        }
        _ => fail(format!("{s:?}: {EXPECTED}")),
    })
}

/// Another rig's stream channel as typed after its name: its input `2`, or its output
/// `out6` opened as a source (`OUT_BASE + 5`).
fn remote_number(s: &str, n: &str) -> Result<u16, UnitError> {
    match out_word(s, n.trim()) {
        Some(o) => o.map(|o| ac2_proto::model::OUT_BASE + o),
        None => channel_number(s, n),
    }
}

/// `s` split at its commas; one inside a quoted name belongs to the name.
fn parts(s: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    s.split(move |c: char| {
        quoted ^= c == '"';
        c == ',' && !quoted
    })
}

/// The items of `s`: comma-separated parts, each a quoted rig's input ([`quoted_rig`]) or
/// numbers, runs and rig inputs separated by spaces. A rig's name may hold spaces, so it
/// runs up to the `:`, or the word `in` or `out` before a number, that ends it.
fn items(s: &str) -> Result<Vec<Item>, UnitError> {
    let mut out = Vec::new();
    for part in parts(s) {
        if let Some(c) = quoted_rig(s, part) {
            out.push(Item::One(c?));
            continue;
        }
        if part.contains('"') {
            return fail(format!(
                "{s:?}: a rig's name in quotes is an item of its own, between commas, like \
                 1,\"out2 rack\":3"
            ));
        }
        let words: Vec<&str> = part.split_whitespace().collect();
        if words.is_empty() {
            return fail(format!("{s:?}: empty input in list"));
        }
        let mut i = 0;
        while i < words.len() {
            let w = words[i];
            let rig_name = starts_rig_name(&words, i);
            if !rig_name && let Some(o) = out_word(s, w) {
                out.push(Item::One(InputChannel::Output(o?)));
                i += 1;
                continue;
            }
            if !rig_name
                && w.eq_ignore_ascii_case("out")
                && let Some(&n) = words.get(i + 1)
                && n.chars().all(|c| c.is_ascii_digit())
            {
                out.push(Item::One(InputChannel::Output(channel_number(s, n)?)));
                i += 2;
                continue;
            }
            if is_number_word(w) {
                out.push(match w.split_once('-') {
                    Some((a, b)) => Item::Run(channel_number(s, a)?, channel_number(s, b)?),
                    None => Item::One(InputChannel::Local(channel_number(s, w)?)),
                });
                i += 1;
                continue;
            }
            // A rig's name: up to a word with `:` (`rig:N`, `rig:outN`), or up to `in N` or
            // `out N`.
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
                if ends_rig_name(&words, i, j) {
                    let n = words[j + 1];
                    let name = words[i..j].join(" ");
                    i = j + 2;
                    let n = match x.eq_ignore_ascii_case("out") {
                        true => format!("out{n}"),
                        false => n.to_owned(),
                    };
                    break (name, n);
                }
                j += 1;
            };
            let rig = rig.trim().to_owned();
            if rig.is_empty() || number.trim().is_empty() {
                return fail(format!("{s:?}: {EXPECTED}"));
            }
            out.push(Item::One(InputChannel::Remote {
                rig,
                channel: remote_number(s, &number)?,
            }));
        }
    }
    Ok(out)
}

impl FromStr for InputChannel {
    type Err = UnitError;
    fn from_str(s: &str) -> Result<Self, UnitError> {
        match items(s)?.as_mut_slice() {
            [Item::One(c)] => Ok(std::mem::replace(c, Self::Local(0))),
            _ => fail(format!("{s:?}: one input, {EXPECTED}")),
        }
    }
}

/// A list of inputs: this rig's by number and run, outputs opened as sources, other rigs'
/// by name, mixed: `1,2`, `1 2`, `3-6`, `1,ketunkolo:11`, `out5,out6`. Unique, in the order given; an input listed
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
/// carries, its mic, calibration and pairs belong to the rig the input is on. An output
/// opened as a source has none of them: it carries the samples written to the output.
fn on_its_rig(s: &str, c: &InputChannel) -> UnitError {
    let rig = match c {
        InputChannel::Remote { rig, .. } => rig.as_str(),
        InputChannel::Output(_) => {
            return UnitError(format!(
                "{s:?}: {c} is an output opened as a source: it has no input setup or \
                 calibration"
            ));
        }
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
    fn an_output_source_is_typed_by_its_output() {
        use ac2_proto::model::OUT_BASE;
        let one = |s: &str| {
            s.parse::<InputChannel>()
                .unwrap_or_else(|e| panic!("{s}: {e}"))
        };
        let remote_out = |rig: &str, n: u16| InputChannel::Remote {
            rig: rig.into(),
            channel: OUT_BASE + n - 1,
        };
        assert_eq!(one("out6"), InputChannel::Output(5));
        assert_eq!(one("out 6"), InputChannel::Output(5));
        assert_eq!(one(" OUT6 "), InputChannel::Output(5));
        assert_eq!(one("pupu:out6"), remote_out("pupu", 6));
        assert_eq!(one("pupu out 6"), remote_out("pupu", 6));
        assert_eq!(one("my rig:out2"), remote_out("my rig", 2));
        // A rig whose name starts with the word is still a rig.
        assert_eq!(one("outback:2"), remote("outback", 2));
        // Read back as the CLI names it.
        for s in ["out 6", "pupu out 6"] {
            assert_eq!(one(s).to_string(), s);
        }
        assert_eq!(
            list("1,out5 out 6, ketunkolo:out1"),
            [
                InputChannel::Local(0),
                InputChannel::Output(4),
                InputChannel::Output(5),
                remote_out("ketunkolo", 1)
            ]
        );
        let err = |s: &str| s.parse::<InputChannels>().expect_err(s).0;
        assert!(err("out0").contains("numbered from 1"), "{}", err("out0"));
        assert!(err("out6,out 6").contains("listed twice"));
        assert!(
            err("pupu:out").contains("channel number"),
            "{}",
            err("pupu:out")
        );
        let e = this_rig_input("out6").expect_err("an output").0;
        assert!(e.contains("out 6 is an output opened as a source"), "{e}");
        assert!(this_rig_inputs("1,out6").is_err());
    }

    #[test]
    fn a_rig_name_may_hold_the_word_out() {
        use ac2_proto::model::OUT_BASE;
        let one = |s: &str| {
            s.parse::<InputChannel>()
                .unwrap_or_else(|e| panic!("{s}: {e}"))
        };
        let remote_out = |rig: &str, n: u16| InputChannel::Remote {
            rig: rig.into(),
            channel: OUT_BASE + n - 1,
        };
        assert_eq!(one("front out in 2"), remote("front out", 2));
        assert_eq!(one("front out:2"), remote("front out", 2));
        assert_eq!(one("front out out 2"), remote_out("front out", 2));
        assert_eq!(one("rack out2 in 3"), remote("rack out2", 3));
        assert_eq!(one("rack out2:out3"), remote_out("rack out2", 3));
        // An item that begins with outN is this rig's output; a rig whose name begins so
        // is quoted, as an item of its own.
        assert_eq!(
            list("out2 pupu:3"),
            [InputChannel::Output(1), remote("pupu", 3)]
        );
        assert_eq!(
            list("out2 pupu in 3"),
            [InputChannel::Output(1), remote("pupu", 3)]
        );
        assert_eq!(one("\"out2 rack\":3"), remote("out2 rack", 3));
        assert_eq!(one(" \"out2 rack\" in 3"), remote("out2 rack", 3));
        assert_eq!(one("\"out2 rack\":out3"), remote_out("out2 rack", 3));
        assert_eq!(one("\"out2 rack\" out 3"), remote_out("out2 rack", 3));
        assert_eq!(
            list("1,\"out2 rack\":3, out 4"),
            [
                InputChannel::Local(0),
                remote("out2 rack", 3),
                InputChannel::Output(3)
            ]
        );
        let err = |s: &str| s.parse::<InputChannels>().expect_err(s).0;
        assert!(err("\"out2 rack:3").contains("not closed"));
        assert!(err("\"out2 rack\" 3").contains("expected"));
        assert_eq!(
            list("out 2 3, out5 out 6"),
            [
                InputChannel::Output(1),
                InputChannel::Local(2),
                InputChannel::Output(4),
                InputChannel::Output(5)
            ]
        );
        // Every name the CLI prints reads back as the same input.
        for c in [
            remote("front out", 2),
            remote_out("front out", 2),
            remote("rack out2", 3),
            remote_out("rack out2", 3),
            remote("my out rig", 1),
            InputChannel::Output(5),
            InputChannel::Local(4),
        ] {
            let s = c.to_string();
            assert_eq!(one(&s), c, "{s}");
            let at = match &c {
                InputChannel::Remote { rig, channel } => {
                    match ac2_proto::model::output_source(*channel) {
                        Some(n) => format!("{rig}:out{}", n + 1),
                        None => format!("{rig}:{}", channel + 1),
                    }
                }
                _ => continue,
            };
            assert_eq!(one(&at), c, "{at}");
        }
    }

    #[test]
    fn a_printed_name_reads_back_as_the_same_input() {
        use ac2_proto::model::{OUT_BASE, rig_as_typed};
        assert_eq!(remote("out2 rack", 3).to_string(), "\"out2 rack\" in 3");
        for rig in [
            "ketunkolo",
            "ac2 on pupu",
            "my rig",
            "front out",
            "rack out2",
            "rack 2",
            "2nd-rig",
            "outback",
            "out",
            "in",
            "out rack 2",
            "out2 rack",
            "OUT2",
            "out 2",
            "out 2 rack",
            "4 way",
            "4",
            "3-6",
            "hall in 2",
            "hall in 2 b",
            "hall Out 2",
            "a:b",
            "a, b",
            "ä out3",
        ] {
            for channel in [2, OUT_BASE + 1] {
                let c = InputChannel::Remote {
                    rig: rig.into(),
                    channel,
                };
                let n = ac2_proto::model::output_source(channel)
                    .map_or_else(|| "3".to_owned(), |_| "out2".to_owned());
                for s in [c.to_string(), format!("{}:{n}", rig_as_typed(rig))] {
                    assert_eq!(s.parse::<InputChannel>().as_ref(), Ok(&c), "{s}");
                    // In a list too, where a word of the name could be an input of its own.
                    let l = format!("1,{s},9");
                    assert_eq!(
                        list(&l),
                        [InputChannel::Local(0), c.clone(), InputChannel::Local(8)],
                        "{l}"
                    );
                }
            }
        }
        for plain in ["ac2 on pupu", "my rig", "front out", "rack out2", "rack 2"] {
            assert_eq!(rig_as_typed(plain), plain);
        }
    }

    #[test]
    fn a_stray_quote_is_refused() {
        let err = |s: &str| s.parse::<InputChannels>().expect_err(s).0;
        for s in ["1 \"out2 rack\":3", "my\"rig:3", "1 my rig\" in 3", "1\""] {
            assert!(
                err(s).contains("in quotes is an item of its own"),
                "{}",
                err(s)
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
