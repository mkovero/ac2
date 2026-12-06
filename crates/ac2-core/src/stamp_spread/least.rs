//! The least spread read over the last seconds, for a rule judged over a window of them.

/// The spread as it stood at the end of each of the last `N` seconds, and the least of it over
/// any span up to that.
///
/// A rule that judges a window of stamps (a rate fitted over the last minute, say) must read
/// the spread from before the window, not as it is now. A block's figure follows anything the
/// stamps hold for a few seconds: a real rate difference's growing residuals raise the open
/// block's figure as fast as the window's fitted rate grows, so a bound read from the spread
/// now would widen with the very thing it is to tell and never tell it. The least spread over
/// the window's span is the spread from before the window's own stamps. Fixed size: nothing
/// allocates after [`LeastSpread::new`].
#[derive(Debug, Clone)]
pub struct LeastSpread<const N: usize> {
    /// The spread at the end of each second, s, by second modulo `N`; infinite where not
    /// written since the last reset.
    ring: [f64; N],
    /// The newest second pushed and its spread.
    last: Option<(u64, f64)>,
}

impl<const N: usize> Default for LeastSpread<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> LeastSpread<N> {
    pub fn new() -> Self {
        Self {
            ring: [f64::INFINITY; N],
            last: None,
        }
    }

    /// Forget every second.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// The spread `spread_s` at the end of second `second` (any count of whole seconds that
    /// rises by one a second). Seconds passed over since the last push held the spread as it
    /// was then: nothing was pushed to change it.
    pub fn push(&mut self, second: u64, spread_s: f64) {
        if let Some((prev, was)) = self.last {
            let gap = second.saturating_sub(prev).max(1);
            for k in 1..gap.min(N as u64) {
                self.ring[((second - k) % N as u64) as usize] = was;
            }
        }
        self.ring[(second % N as u64) as usize] = spread_s;
        self.last = Some((second, spread_s));
    }

    /// The least spread over the `span_s` seconds up to the newest pushed and that second
    /// itself (the span is capped at `N − 1`); `None` before the first push.
    pub fn over(&self, span_s: f64) -> Option<f64> {
        let (second, _) = self.last?;
        let back = (span_s.ceil().max(0.0) as u64 + 1).min(N as u64);
        Some(
            (0..back)
                .filter_map(|k| second.checked_sub(k))
                .map(|j| self.ring[(j % N as u64) as usize])
                .fold(f64::INFINITY, f64::min),
        )
    }
}

#[cfg(test)]
#[path = "least_tests.rs"]
mod tests;
