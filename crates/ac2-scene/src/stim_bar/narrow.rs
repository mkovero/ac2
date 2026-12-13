//! The bar for less room: what gives way first.

use super::{SHORT_STOP, Second, StimBar};

impl StimBar {
    /// The steps [`Self::narrowed`] takes.
    pub const STEPS: usize = 6;

    /// The bar for less room, `step` 0 being all of it: the key hint goes first, then the
    /// outputs' names give way to their numbers, then the band; past those the max level
    /// goes (the + still stops at it), the source shortens to the measurement's name,
    /// and the stop to `■ Stop` (its hover has the key). The badge, the signal, a sine's
    /// frequency and the level never go: they are what sounds.
    pub fn narrowed(&self, step: usize) -> StimBar {
        let mut n = self.clone();
        if step >= 1 {
            n.hint = None;
        }
        if step >= 2 {
            n.outputs.tip = format!("{} · {}", n.outputs.text, n.outputs.tip);
            n.outputs.text = n.outputs_short.clone();
        }
        if step >= 3 && matches!(n.second, Some((Second::Band, _))) && n.typing_none() {
            n.second = None;
        }
        if step >= 4 {
            n.max = None;
            if let (Some(f), Some(short)) = (&mut n.source, &n.source_short) {
                f.tip = format!("{} · {}", f.text, f.tip);
                f.text.clone_from(short);
            }
        }
        if step >= 5 && n.stop.is_some() {
            n.stop = Some(SHORT_STOP.into());
        }
        n
    }

    fn typing_none(&self) -> bool {
        self.second.as_ref().is_none_or(|(_, f)| f.typing.is_none())
    }
}
