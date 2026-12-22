//! Whose stimulus settings the bar shows: the rig's own, or a measurement's, which it is
//! measured with (stored with it, so it plays the same on any client and after a restart).

use super::Field;

/// Where the bar's settings come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarSource<'a> {
    /// The rig's own (no measurement focused or selected): nothing to name.
    Rig,
    /// The measurement's stored stimulus: bar edits are stored with it, Space arms it.
    Meas(&'a str),
    /// A measurement that keeps no stimulus yet: the bar shows the rig's own, which Space
    /// (or a bar edit) stores with it.
    Unset(&'a str),
    /// A sweep, dynamics or level-steps measurement: the bar shows its run's settings.
    Run(&'a str),
    /// The measurement of the run set up, deleted since.
    Gone(&'a str),
}

/// The measurement the source names; `None` for the rig's own.
pub fn source_name(s: BarSource<'_>) -> Option<&str> {
    match s {
        BarSource::Rig => None,
        BarSource::Meas(n) | BarSource::Unset(n) | BarSource::Run(n) | BarSource::Gone(n) => {
            Some(n)
        }
    }
}

/// The characters the source's cell holds: the fields after it stay where they are
/// whatever the measurement's name, a longer one elided (its hover has all of it).
pub const SOURCE_CHARS: usize = 24;
/// The cell of a narrow bar, which shows the name alone: narrow enough that the narrowest
/// bar still holds the other generators' `+N`.
pub const SOURCE_SHORT_CHARS: usize = 12;

/// `text` in `max` characters: past them cut, and `…` says so.
pub fn elide(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut s: String = text.chars().take(max.saturating_sub(1)).collect();
    s.push('…');
    s
}

/// The source as drawn beside the badge, in [`SOURCE_CHARS`]; `None` for the rig's own.
pub fn source(s: BarSource<'_>) -> Option<Field> {
    // The name gives way so that what follows it fits the cell.
    let name = |n: &str, after: &str| {
        let room = SOURCE_CHARS.saturating_sub(after.chars().count());
        format!("{}{after}", elide(n, room))
    };
    let (text, tip) = match s {
        BarSource::Rig => return None,
        BarSource::Meas(n) => (
            name(n, ""),
            format!("{n}'s stimulus: an edit here is stored with it, and Space arms it"),
        ),
        BarSource::Unset(n) => (
            name(n, " · rig settings"),
            format!(
                "{n} keeps no stimulus yet: these are the rig's own settings. Space arms \
                 them and stores them with {n}, as an edit here does."
            ),
        ),
        BarSource::Run(n) => (name(n, ""), format!("{n}: what its run plays")),
        BarSource::Gone(n) => (
            name(n, " · deleted"),
            format!("{n}, whose run this is, was deleted"),
        ),
    };
    Some(Field {
        text,
        tip,
        editable: false,
        typing: None,
    })
}

/// The arm of a measurement's stored level above the max level in force: refused, never
/// lowered under the operator.
pub fn stored_above_max(
    name: &str,
    level: ac2_proto::units::Dbfs,
    max: ac2_proto::units::Dbfs,
) -> String {
    format!(
        "{name}'s level {} is above the max level {}: lower it in the stimulus bar",
        crate::format::dbfs(level.0),
        crate::format::dbfs(max.0)
    )
}

/// The arm of a measurement's stored sine or band that the stream's rate cannot carry
/// (at or past half of it): refused, never refitted under the operator.
pub fn stored_misfits(name: &str, rate_hz: u32) -> String {
    format!(
        "{name}'s sine or band does not fit the {} rate: change it in the stimulus bar",
        crate::audio::rate_text(rate_hz)
    )
}

/// The arm of a measurement's stored outputs when one is past the open stream's `outputs`
/// channels: refused, never dropped under the operator.
pub fn stored_outputs_missing(name: &str, outputs: u16) -> String {
    let plural = if outputs == 1 { "" } else { "s" };
    format!(
        "{name}'s outputs are not all on the open audio I/O ({outputs} output{plural}): \
         change them in the stimulus bar"
    )
}

/// What the `meas.update` storing the bar's settings with `name` is called when it is
/// refused (done, it says nothing: the bar shows what was stored).
pub fn stored_with(name: &str) -> String {
    format!("{name}: stimulus")
}
