//! Where the last block the servo handed out ended, so the next one continues from there.

#[derive(Clone, Debug, Default)]
pub(super) struct Handed {
    /// The output index the next contiguous block starts at, and its device position, 64.64.
    next: Option<(u64, i128)>,
    /// Whether the last block's step was clamped.
    pub clamped: bool,
    /// The step's correction on top of the rate (a deviation from 1), low-passed.
    pub correction: f64,
}

impl Handed {
    /// Forgets everything handed: the device positions no longer mean the same samples.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The device position a block starting at `first` continues from, if it continues the
    /// last one.
    pub fn continuing(&self, first: u64) -> Option<i128> {
        self.next.filter(|&(i, _)| i == first).map(|(_, p)| p)
    }

    /// Records a block of `len` handed out at `first`; `next` is the position after it.
    pub fn record(&mut self, first: u64, len: usize, next: i128) {
        self.next = Some((first.saturating_add(len as u64), next));
    }
}
