//! The wall clock and the boot clock read together.
//!
//! A step is the wall clock moving against the boot clock, so the two must be read at one
//! moment: a thread stalled between the two reads (an SD card that blocks the process for
//! seconds, a SIGSTOP) would see the boot clock run on without the wall clock, which reads
//! as a step and costs the RTC's vouch until the next boot. So the boot clock is read on
//! both sides of the wall clock, and a pair whose boot readings lie apart is read again.

/// Most the boot clock may run between its two reads for the wall clock between them to
/// count as read at their middle, ms: a pair read without a stall lies well within it,
/// and it is far below the step bound.
pub(super) const TOGETHER_MS: u64 = 5;

/// How often a stalled pair is read again before the closest one is taken: a stall long
/// enough to matter is rare, several in a row rarer still.
const TRIES: usize = 4;

/// The wall clock (ns) and the boot clock (ms) as read together from `wall` and `boot`:
/// the first pair whose boot readings lie within [`TOGETHER_MS`], else the closest of
/// [`TRIES`].
pub(super) fn together(mut wall: impl FnMut() -> u64, mut boot: impl FnMut() -> u64) -> (u64, u64) {
    let mut read = || {
        let before = boot();
        let w = wall();
        let after = boot();
        let apart = after.saturating_sub(before);
        (apart, (w, before + apart / 2))
    };
    let mut best = read();
    for _ in 1..TRIES {
        if best.0 <= TOGETHER_MS {
            break;
        }
        let next = read();
        if next.0 < best.0 {
            best = next;
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// [`together`] from a wall clock that keeps its time and a boot clock that starts at
    /// 1 s and runs by `stalls` in turn before each read (0 when they run out); the pair
    /// read and how often the boot clock was read.
    fn read(stalls: &[u64]) -> ((u64, u64), usize) {
        let boot = Cell::new(1_000);
        let n = Cell::new(0);
        let wall_ns = 5_000_000_000;
        let r = together(
            || wall_ns,
            || {
                let i = n.get();
                n.set(i + 1);
                boot.set(boot.get() + stalls.get(i).copied().unwrap_or(0));
                boot.get()
            },
        );
        (r, n.get())
    }

    #[test]
    fn a_pair_read_without_a_stall_is_taken_at_once() {
        assert_eq!(read(&[0, 1]), ((5_000_000_000, 1_000), 2));
    }

    #[test]
    fn a_stall_between_the_reads_is_read_again() {
        // 3 s stall between the first boot read and the second: read again, taken whole.
        assert_eq!(read(&[0, 3_000, 0, 2]), ((5_000_000_000, 4_001), 4));
    }

    #[test]
    fn stalls_every_time_take_the_closest_pair() {
        let (r, n) = read(&[0, 3_000, 0, 900, 0, 2_000, 0, 1_500]);
        assert_eq!(n, 2 * TRIES);
        // The second pair: 3000 then 3900 ms, apart 900, its middle 3450 past 1000.
        assert_eq!(r, (5_000_000_000, 1_000 + 3_000 + 450));
    }
}
