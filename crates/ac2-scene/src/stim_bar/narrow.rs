//! The bar for less room: what gives way first.

use super::{SHORT_STOP, Second, StimBar, more_chip};

impl StimBar {
    /// The steps [`Self::narrowed`] takes.
    pub const STEPS: usize = 7;

    /// The bar for less room, `step` 0 being all of it: the other generators' chips
    /// collapse to one `+N` first (its hover names them), then the key hint goes, then the
    /// outputs' names give way to their numbers, then the band; past those the max level
    /// goes (the + still stops at it), the source shortens to the measurement's name,
    /// and the stop to `■ Stop` (its hover has the key). The badge, the signal, a sine's
    /// frequency and the level never go: they are what sounds.
    pub fn narrowed(&self, step: usize) -> StimBar {
        let mut n = self.clone();
        if step >= 1 && !n.gen_chips.is_empty() {
            n.gen_more = more_chip(&n.gen_chips);
            n.gen_chips.clear();
        }
        if step >= 2 {
            n.hint = None;
        }
        if step >= 3 {
            n.outputs.tip = format!("{} · {}", n.outputs.text, n.outputs.tip);
            n.outputs.text = n.outputs_short.clone();
        }
        if step >= 4 && matches!(n.second, Some((Second::Band, _))) && n.typing_none() {
            n.second = None;
        }
        if step >= 5 {
            n.max = None;
            if let (Some(f), Some(short)) = (&mut n.source, &n.source_short) {
                f.tip = format!("{} · {}", f.text, f.tip);
                f.text.clone_from(short);
                n.source_chars = super::SOURCE_SHORT_CHARS;
            }
        }
        if step >= 6 && n.stop.is_some() {
            n.stop = Some(SHORT_STOP.into());
        }
        n
    }

    fn typing_none(&self) -> bool {
        self.second.as_ref().is_none_or(|(_, f)| f.typing.is_none())
    }
}
