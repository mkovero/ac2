//! The other generators of the rig shown: a chip each beside the focused one's fields, with
//! its own stop, and the one state-to-tone mapping the badge, the bar's edge and the
//! measurement list's rows share, so an armed or playing generator reads the same colour
//! wherever it is seen.

use ac2_proto::model::GenKey;
use ac2_proto::units::Dbfs;

use super::level_text;
use crate::top_bar::Tone;

/// A generator's colour: playing red, armed orange, else none.
pub fn gen_tone(armed: bool, firing: bool) -> Option<Tone> {
    if firing {
        Some(Tone::Fault)
    } else if armed {
        Some(Tone::Warn)
    } else {
        None
    }
}

/// An ad-hoc generator as a chip and a hover name it: it belongs to no measurement.
pub const ADHOC: &str = "ad-hoc generator";

/// Another armed or playing generator of the rig shown, in the measurement list's order
/// (ad-hoc ones after the measurements').
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OtherGen<'a> {
    /// The measurement's name as the list shows it; `None` for an ad-hoc generator.
    pub name: Option<&'a str>,
    pub key: GenKey,
    /// Playing (else armed).
    pub firing: bool,
    pub level: Dbfs,
}

/// A chip for another generator: a click on it shows that measurement, on its ■ stops it.
#[derive(Clone, Debug, PartialEq)]
pub struct GenChip {
    pub key: GenKey,
    /// The measurement's name, or [`ADHOC`].
    pub name: String,
    /// `▶ Pink PA −30.0 dBFS`, `Room RTA armed −40.0 dBFS`.
    pub text: String,
    pub tone: Tone,
    pub tip: String,
    /// The hover of its ■.
    pub stop_tip: String,
}

/// The generators' chips collapsed into one on a narrow bar: `+3`, its hover naming them.
#[derive(Clone, Debug, PartialEq)]
pub struct MoreChip {
    pub text: String,
    pub tone: Tone,
    pub tip: String,
}

/// The chips for `others`: the playing ones first, then the armed, each in the order given.
pub fn gen_chips(others: &[OtherGen<'_>]) -> Vec<GenChip> {
    let firing = others.iter().filter(|o| o.firing);
    let armed = others.iter().filter(|o| !o.firing);
    firing.chain(armed).map(chip).collect()
}

fn chip(o: &OtherGen<'_>) -> GenChip {
    let name = o.name.unwrap_or(ADHOC);
    let level = level_text(o.level);
    let (text, state) = if o.firing {
        (format!("▶ {name} {level}"), "plays")
    } else {
        (format!("{name} armed {level}"), "is armed")
    };
    let (tip, stop_tip) = match o.name {
        Some(n) => (
            format!("{n}'s generator {state} · click shows it in the bar"),
            format!("stops {n}'s generator"),
        ),
        None => (
            format!("an {ADHOC} {state}: no measurement's"),
            format!("stops this {ADHOC}"),
        ),
    };
    GenChip {
        key: o.key,
        name: name.to_owned(),
        text,
        tone: gen_tone(true, o.firing).unwrap_or(Tone::Warn),
        tip,
        stop_tip,
    }
}

/// The hover's longest line: past it the names left are counted, not named.
const MORE_TIP_CHARS: usize = 80;

/// `chips` as one `+N` chip, red if any plays; `None` with no chips.
pub fn more_chip(chips: &[GenChip]) -> Option<MoreChip> {
    if chips.is_empty() {
        return None;
    }
    let names: Vec<&str> = chips.iter().map(|c| c.name.as_str()).collect();
    Some(MoreChip {
        text: format!("+{}", chips.len()),
        tone: gen_tone(true, chips.iter().any(|c| c.tone == Tone::Fault)).unwrap_or(Tone::Warn),
        tip: names_within(&names, MORE_TIP_CHARS)
            .unwrap_or_else(|| format!("{} generators", names.len())),
    })
}

/// `Pink PA, Room RTA`, or within `max` characters `Pink PA and 4 more`; `None` when not
/// even that fits.
pub(crate) fn names_within(names: &[&str], max: usize) -> Option<String> {
    let all = names.join(", ");
    if all.chars().count() <= max {
        return Some(all);
    }
    for shown in (1..names.len()).rev() {
        let t = format!(
            "{} and {} more",
            names[..shown].join(", "),
            names.len() - shown
        );
        if t.chars().count() <= max {
            return Some(t);
        }
    }
    None
}
