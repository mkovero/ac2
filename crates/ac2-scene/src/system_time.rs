//! A rig whose system time is not corrected, where the app says so outside the Connection
//! page: its heading in the measurement list (in capitals, as the list marks a rig's
//! state), its row in the rigs drop-down, the titles of its panes shown beside another
//! rig's, and one note on the top bar while any rig held is in that state.
//!
//! The one judgement is [`SystemClock::correction`]. A system time not stated is no fault
//! of the rig (some OSes state nothing), so it is said in hovers only. The words are the
//! Connection page's (*system time not corrected*) and its reasons
//! ([`crate::clock::not_corrected_reason`], [`crate::clock::not_stated_reason`]).

use ac2_proto::model::{SystemClock, TimeCorrection};

use crate::clock::{TimeState, not_corrected_reason, not_stated_reason};
use crate::top_bar::{Note, Tone};

/// The state, as the drop-down, a pane's title and the top bar say it.
pub const NOT_CORRECTED: &str = "system time not corrected";

/// The state on a rig's heading in the measurement list, in the capitals the list gives a
/// rig's state.
pub const NOT_CORRECTED_TAG: &str = "SYSTEM TIME NOT CORRECTED";

/// Rigs the top bar note's hover names one a line before it counts the rest: a hover is a
/// few short lines.
const HOVER_RIGS: usize = 4;

/// Whether `s` reads not corrected: the only state said outside hovers.
pub fn not_corrected(s: &SystemClock) -> bool {
    s.correction() == TimeCorrection::NotCorrected
}

/// Why rig `name`'s system time is worth a hover line: `pupu's system time not corrected
/// (unsynchronised)`, `pupu's system time not stated by its OS`; `None` while it is
/// corrected.
pub fn reason(name: &str, s: &SystemClock) -> Option<String> {
    match TimeState::of(s) {
        TimeState::Corrected => None,
        TimeState::NotStated => Some(not_stated_reason(name)),
        TimeState::NotCorrected(why) => Some(not_corrected_reason(name, why)),
    }
}

/// `text` with the state after it when `s` (a rig read, `None` otherwise) reads not
/// corrected: `pupu · system time not corrected` in the drop-down, `pupu · Transfer · TF 1
/// · system time not corrected` on a pane's title.
pub fn with_note(text: &str, s: Option<&SystemClock>) -> String {
    match s.filter(|s| not_corrected(s)) {
        Some(_) => format!("{text} · {NOT_CORRECTED}"),
        None => text.to_owned(),
    }
}

/// The top bar's note, present only while some rig held (`rigs`: each read rig's name and
/// system time, each rig once) reads not corrected, whichever rig is shown and whatever its
/// link. The note itself is short; its hover names each rig and the reason.
pub fn bar_note<'a>(rigs: impl IntoIterator<Item = (&'a str, &'a SystemClock)>) -> Option<Note> {
    let lines: Vec<String> = rigs
        .into_iter()
        .filter(|(_, s)| not_corrected(s))
        .filter_map(|(name, s)| reason(name, s))
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut hover: Vec<String> = lines.iter().take(HOVER_RIGS).cloned().collect();
    if lines.len() > HOVER_RIGS {
        hover.pop();
        hover.push(format!("and {} more rigs", lines.len() - HOVER_RIGS + 1));
    }
    Some(Note {
        text: NOT_CORRECTED.to_owned(),
        tone: Tone::Warn,
        hover: Some(hover.join("\n")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAD: SystemClock = SystemClock::Unsynced {
        maxerror_us: 16_000_000,
    };
    const LATE: SystemClock = SystemClock::Synced {
        maxerror_us: 1_600_000,
    };
    const GOOD: SystemClock = SystemClock::Synced { maxerror_us: 504 };
    const QUIET: SystemClock = SystemClock::NotStated;

    #[test]
    fn hover_reasons_use_the_connection_pages_words() {
        assert_eq!(
            reason("pupu", &BAD).as_deref(),
            Some("pupu's system time unsynchronised")
        );
        assert_eq!(
            reason("pupu", &LATE).as_deref(),
            Some("pupu's system time stated ±1.6 s > 1.5 s")
        );
        assert_eq!(
            reason("pupu", &QUIET).as_deref(),
            Some("pupu's system time not stated by its OS")
        );
        assert_eq!(reason("pupu", &GOOD), None);
    }

    #[test]
    fn only_not_corrected_follows_a_row_or_title() {
        assert_eq!(
            with_note("pupu", Some(&BAD)),
            "pupu · system time not corrected"
        );
        assert_eq!(
            with_note("pupu · Transfer", Some(&LATE)),
            "pupu · Transfer · system time not corrected"
        );
        assert_eq!(with_note("pupu", Some(&QUIET)), "pupu");
        assert_eq!(with_note("pupu", Some(&GOOD)), "pupu");
        assert_eq!(with_note("pupu", None), "pupu");
    }

    #[test]
    fn the_bar_note_shows_only_while_a_rig_is_not_corrected() {
        assert_eq!(bar_note([("pupu", &GOOD)]), None);
        // Not stated is no alarm.
        assert_eq!(bar_note([("pupu", &QUIET), ("cm4", &GOOD)]), None);
        let n = bar_note([("pupu", &BAD)]).expect("a note");
        assert_eq!(n.text, "system time not corrected");
        assert_eq!(n.tone, Tone::Warn);
        assert_eq!(
            n.hover.as_deref(),
            Some("pupu's system time unsynchronised")
        );
        // Two rigs, one bad: the hover names only that one.
        let n = bar_note([("pupu", &GOOD), ("cm4", &LATE)]).expect("a note");
        assert_eq!(
            n.hover.as_deref(),
            Some("cm4's system time stated ±1.6 s > 1.5 s")
        );
        // The bad rig corrected: the note goes.
        assert_eq!(bar_note([("pupu", &GOOD), ("cm4", &GOOD)]), None);
    }

    #[test]
    fn the_bar_notes_hover_stays_a_few_lines() {
        let names = ["a", "b", "c", "d", "e", "f"];
        let hover = |n: usize| {
            bar_note(names[..n].iter().map(|n| (*n, &BAD)))
                .and_then(|n| n.hover)
                .expect("a hover")
        };
        let line = |n: &str| format!("{n}'s system time unsynchronised");
        assert_eq!(
            hover(6),
            [
                line("a"),
                line("b"),
                line("c"),
                "and 3 more rigs".to_owned()
            ]
            .join("\n")
        );
        // Five: four lines still, the fourth counting two.
        assert_eq!(
            hover(5),
            [
                line("a"),
                line("b"),
                line("c"),
                "and 2 more rigs".to_owned()
            ]
            .join("\n")
        );
        // Four fit whole.
        assert_eq!(
            hover(4),
            [line("a"), line("b"), line("c"), line("d")].join("\n")
        );
    }
}
