//! The clocks D and the stamp clock's run are read from: the kernel's on Linux, a script in
//! tests. Other OSes give no free-running clock beside the steered one, so there is no
//! reader there and the time base says it is not measured.

use ac2_audio::StampClock;

/// What the time base reads, each read bracketed so a preempted one is refused.
pub(crate) trait Clocks: std::fmt::Debug + Send {
    /// The free-running clock now, ns.
    fn free_now(&self) -> u64;
    /// Raw time (midpoint of the raw reads) and D, ns; D `None` when refused.
    fn d(&self) -> (u64, Option<i64>);
    /// The stamp clock less the steered clock and less the free-running one, ns, each read
    /// between two reads of its clock; `None` when refused or the stream is gone.
    fn stamp_less(&self, stamps: &dyn StampClock) -> (Option<i64>, Option<i64>);
}

/// The kernel's clocks, where they give a free-running one.
pub(super) fn kernel() -> Option<Box<dyn Clocks>> {
    #[cfg(target_os = "linux")]
    {
        Some(Box::new(linux::Kernel))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

#[cfg(target_os = "linux")]
pub(super) mod linux {
    use ac2_audio::{MAX_BRACKET_NS, StampClock};

    /// D = `CLOCK_MONOTONIC` − `CLOCK_MONOTONIC_RAW`. A slow read (a busy core, a slow
    /// clock source) is refused by its bracket, and the hourly row counts the refusals.
    #[derive(Debug)]
    pub(crate) struct Kernel;

    impl super::Clocks for Kernel {
        fn free_now(&self) -> u64 {
            clock_ns(libc::CLOCK_MONOTONIC_RAW)
        }

        fn d(&self) -> (u64, Option<i64>) {
            read_d()
        }

        fn stamp_less(&self, stamps: &dyn StampClock) -> (Option<i64>, Option<i64>) {
            (
                stamp_less(stamps, libc::CLOCK_MONOTONIC),
                stamp_less(stamps, libc::CLOCK_MONOTONIC_RAW),
            )
        }
    }

    /// `clock` now, ns.
    pub(crate) fn clock_ns(clock: libc::clockid_t) -> u64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: writes one timespec through a valid pointer; a vDSO read, no syscall.
        #[allow(unsafe_code)]
        unsafe {
            libc::clock_gettime(clock, &mut ts)
        };
        (ts.tv_sec.max(0) as u64) * 1_000_000_000 + ts.tv_nsec.max(0) as u64
    }

    /// Raw time (midpoint of the raw reads) and D, ns. Refused (`None`) when the raw reads
    /// lie farther apart than the stamp map's pairs may: the thread was preempted between
    /// them, and the midpoint no longer says when the steered clock was read, so the reading
    /// would carry the preemption as a move.
    pub(crate) fn read_d() -> (u64, Option<i64>) {
        let a = clock_ns(libc::CLOCK_MONOTONIC_RAW);
        let m = clock_ns(libc::CLOCK_MONOTONIC);
        let b = clock_ns(libc::CLOCK_MONOTONIC_RAW);
        let mid = a + b.saturating_sub(a) / 2;
        let d = (b >= a && b - a <= MAX_BRACKET_NS).then(|| m as i64 - mid as i64);
        (mid, d)
    }

    /// The stamp clock less `clock`, ns, read between two reads of `clock`; refused as
    /// [`read_d`] is, or when the stream is gone.
    pub(crate) fn stamp_less(stamps: &dyn StampClock, clock: libc::clockid_t) -> Option<i64> {
        let a = clock_ns(clock);
        let s = stamps.now_ns()?;
        let b = clock_ns(clock);
        (b >= a && b - a <= MAX_BRACKET_NS).then(|| s as i64 - (a + (b - a) / 2) as i64)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A stamp clock on the free-running clock, as JACK2's is with its default source.
        #[derive(Debug)]
        struct Raw;

        impl StampClock for Raw {
            fn pair(&self) -> Option<ac2_audio::ClockPair> {
                None
            }
            fn now_ns(&self) -> Option<u64> {
                Some(clock_ns(libc::CLOCK_MONOTONIC_RAW))
            }
            fn system_pair(&self) -> ac2_audio::SystemRead {
                ac2_audio::SystemRead::Gone
            }
            fn refuses_late_reads(&self) -> bool {
                true
            }
        }

        /// What the brackets guarantee, and no more: a kept read of the stamp clock between
        /// its own clock lies on it to the bracket's half; against the steered clock it is
        /// D's opposite to a bracket; some reads are kept. How many, and how far apart kept
        /// reads lie, depend on the host's load.
        #[test]
        fn kept_reads_lie_within_their_brackets() {
            let half = MAX_BRACKET_NS / 2;
            let kept: Vec<_> = (0..200)
                .filter_map(|_| {
                    let free = stamp_less(&Raw, libc::CLOCK_MONOTONIC_RAW)?;
                    // The steered read and D's bracketed together: a preemption between
                    // them would put the time it took into their sum.
                    let from = clock_ns(libc::CLOCK_MONOTONIC_RAW);
                    let steered = stamp_less(&Raw, libc::CLOCK_MONOTONIC)?;
                    let d = read_d().1?;
                    let to = clock_ns(libc::CLOCK_MONOTONIC_RAW);
                    (to.saturating_sub(from) <= MAX_BRACKET_NS).then_some((free, steered, d))
                })
                .collect();
            assert!(!kept.is_empty(), "no read of 200 kept");
            for (free, steered, d) in kept {
                assert!(free.unsigned_abs() <= half, "{free}");
                // Each read is good to half its bracket, the two within one bracket of
                // each other, and D moves by nanoseconds between them at the steered rate.
                assert!(
                    (steered + d).unsigned_abs() <= MAX_BRACKET_NS + 2 * half,
                    "{steered} {d}"
                );
            }
        }
    }
}
