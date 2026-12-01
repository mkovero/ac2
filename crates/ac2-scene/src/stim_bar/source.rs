//! Whose stimulus settings the bar shows: the rig's own, or a measurement's, which it is
//! measured with (stored with it, so it plays the same on any client and after a restart).

use super::Field;

/// Where the bar's settings come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarSource<'a> {
    /// The rig's own (no live measurement focused or selected, a run set up, another
    /// client's stimulus): nothing to name.
    Rig,
    /// The measurement's stored stimulus: bar edits are stored with it, Space arms it.
    Meas(&'a str),
    /// A measurement that keeps no stimulus yet: the bar shows the rig's own, which Space
    /// (or a bar edit) stores with it.
    Unset(&'a str),
    /// The measurement the generator was armed from, deleted since: edits go to the
    /// generator only.
    Gone(&'a str),
}

/// The measurement the source names; `None` for the rig's own.
pub fn source_name(s: BarSource<'_>) -> Option<&str> {
    match s {
        BarSource::Rig => None,
        BarSource::Meas(n) | BarSource::Unset(n) | BarSource::Gone(n) => Some(n),
    }
}

/// The source as drawn beside the badge; `None` for the rig's own.
pub fn source(s: BarSource<'_>) -> Option<Field> {
    let (text, tip) = match s {
        BarSource::Rig => return None,
        BarSource::Meas(n) => (
            n.to_owned(),
            format!(
                "{n}'s stimulus: an edit here is stored with {n}, and Space arms it. Armed or \
                 playing, the bar stays with it whatever pane is focused."
            ),
        ),
        BarSource::Unset(n) => (
            format!("{n} · rig settings"),
            format!(
                "{n} keeps no stimulus yet: these are the rig's own settings. Space arms \
                 them and stores them with {n}, as an edit here does."
            ),
        ),
        BarSource::Gone(n) => (
            format!("{n} · deleted"),
            format!(
                "{n}, which this stimulus was armed from, was deleted: an edit changes the \
                 generator only."
            ),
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
