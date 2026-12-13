//! A measurement's row coloured by its generator: the same tone the stimulus bar's badge
//! and edge take for that state, so a playing measurement is found in the list at a glance.

use super::MeasItem;
use crate::top_bar::Tone;

/// The row's background: playing red, armed orange, listening none.
pub(super) fn row_tone(item: &MeasItem<'_>) -> Option<Tone> {
    let (armed, firing) = item.generator;
    crate::stim_bar::gen_tone(armed, firing)
}
