//! Which clock the block stamps run with, measured: the stamp clock read once a second
//! between two reads of the steered clock (`CLOCK_MONOTONIC`) and, separately, between two
//! reads of the free-running one (`CLOCK_MONOTONIC_RAW`). The stamp clock runs with the one
//! its offset holds constant against; told apart only while the two clocks themselves run
//! apart, which is D's rate. No I/O: the sampler feeds it.

use std::collections::VecDeque;

/// The offsets' drift is fitted over the same minute the stamp map uses.
pub(crate) const WINDOW_S: f64 = crate::capture_clock::WINDOW_S;
/// A window's drift is fitted from at least this many reads of each.
pub(crate) const MIN_READS: usize = 30;
/// An offset drifting less than this, ppm, holds constant. A read is good to its bracket
/// (refused past 20 µs, half of that at worst at the midpoint, a few hundred ns as a rule)
/// and a JACK stamp is whole µs: over a minute of reads the drift of a constant offset fits
/// to a few hundredths of a ppm at the worst bracket kept.
pub(crate) const CONSTANT_PPM: f64 = 0.1;
/// A class of the stamp clock's run is told, and used, only once it has held this long: the
/// drift fit's own window, so a host whose D rate sits by the threshold, or whose reads are
/// sometimes too few, is not told a change each second.
pub(crate) const HOLD_NS: u64 = WINDOW_S as u64 * 1_000_000_000;
/// D must run at least this fast, ppm, to tell the clocks apart: five times
/// [`CONSTANT_PPM`], so an offset constant against one clock drifts against the other at
/// four times what still counts as constant, and neither reading can pass for the other.
pub(crate) const D_RATE_MIN_PPM: f64 = 0.5;

/// The clock the block stamps run with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum StampClockRuns {
    /// With the steered time base: a move of the time base moves the stamps.
    Steered,
    /// With the free-running clock: the stamps never see the time base move.
    Free,
    NotMeasured(RunsNotMeasured),
}

/// Why the stamp clock's run is not measured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum RunsNotMeasured {
    /// The backend gives no stamp clock to read outside its callback.
    NoStampClock,
    /// The OS gives no free-running clock beside the steered one.
    NoFreeRunningClock,
    /// Too few good reads in the window yet.
    FewReads { held: usize, need: usize },
    /// The two clocks run too close together over the window to tell (D's rate, ppm).
    ClocksTooClose { d_ppm: f64 },
    /// Its offset drifts against both (ppm against the steered and the free-running clock):
    /// a third clock, such as a counter of its own.
    Neither { steered_ppm: f64, free_ppm: f64 },
    /// Measured for `held_s` of the [`HOLD_NS`] a class must hold before it is told.
    Holding { held_s: u32, need_s: u32 },
}

impl StampClockRuns {
    /// In plain words, for the journal and the trace.
    pub(crate) fn words(&self) -> String {
        match self {
            Self::Steered => "run with the steered clock".to_owned(),
            Self::Free => "run with the free-running clock".to_owned(),
            Self::NotMeasured(why) => format!("on a clock not measured: {}", why.words()),
        }
    }
}

impl RunsNotMeasured {
    pub(crate) fn words(&self) -> String {
        match self {
            Self::NoStampClock => "the backend gives no stamp clock to read".to_owned(),
            Self::NoFreeRunningClock => "the OS gives no free-running clock".to_owned(),
            Self::FewReads { held, need } => format!("{held} good reads of the {need} needed"),
            Self::ClocksTooClose { d_ppm } => format!(
                "the steered and free-running clocks run {d_ppm:+.2} ppm apart, under the {D_RATE_MIN_PPM} ppm that tells them apart"
            ),
            Self::Neither {
                steered_ppm,
                free_ppm,
            } => format!(
                "a clock of its own, drifting {steered_ppm:+.2} ppm against the steered and {free_ppm:+.2} ppm against the free-running"
            ),
            Self::Holding { held_s, need_s } => {
                format!("measured for {held_s} s of the {need_s} s a reading must hold")
            }
        }
    }
}

/// The class of the stamp clock's run that has held for [`HOLD_NS`]: told once on a change
/// of class, and the one used meanwhile.
#[derive(Debug, Default)]
pub(crate) struct Held {
    told: Option<StampClockRuns>,
    /// The newest reading, and since when its class has held, raw ns.
    candidate: Option<(StampClockRuns, u64)>,
}

impl Held {
    /// The reading `now` at raw time `at`: the class newly held, if one is.
    pub(crate) fn push(&mut self, now: StampClockRuns, at: u64) -> Option<StampClockRuns> {
        let kind = std::mem::discriminant(&now);
        let since = match self.candidate {
            Some((c, since)) if std::mem::discriminant(&c) == kind => since,
            _ => at,
        };
        self.candidate = Some((now, since));
        if at.saturating_sub(since) < HOLD_NS {
            return None;
        }
        let changed = self.told.is_none_or(|t| std::mem::discriminant(&t) != kind);
        self.told = Some(now);
        changed.then_some(now)
    }

    /// The class held, or how long the newest has held so far.
    pub(crate) fn runs(&self, at: Option<u64>) -> StampClockRuns {
        self.told.unwrap_or_else(|| {
            let held = self.candidate.zip(at).map_or(0, |((_, since), at)| {
                at.saturating_sub(since) / 1_000_000_000
            });
            StampClockRuns::NotMeasured(RunsNotMeasured::Holding {
                held_s: held as u32,
                need_s: (HOLD_NS / 1_000_000_000) as u32,
            })
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct Read {
    at: u64,
    /// Stamp less the steered clock and less the free-running one, ns; `None`: refused.
    steered: Option<i64>,
    free: Option<i64>,
    /// D, ns.
    d: Option<i64>,
}

/// The reads of the window.
#[derive(Debug)]
pub(crate) struct Runs {
    reads: VecDeque<Read>,
}

impl Default for Runs {
    fn default() -> Self {
        Self::new()
    }
}

/// The drift of `pts` against raw time, ppm, from at least [`MIN_READS`] of them.
fn drift(pts: impl Iterator<Item = (u64, i64)> + Clone) -> Result<f64, usize> {
    let held = pts.clone().count();
    let (t0, y0) = pts.clone().next().ok_or(0usize)?;
    if held < MIN_READS {
        return Err(held);
    }
    let (mut n, mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (t, y) in pts {
        let x = (i128::from(t) - i128::from(t0)) as f64 * 1e-9;
        let y = (i128::from(y) - i128::from(y0)) as f64;
        (n, sx, sy, sxx, sxy) = (n + 1.0, sx + x, sy + y, sxx + x * x, sxy + x * y);
    }
    let den = n * sxx - sx * sx;
    if den <= 0.0 {
        return Err(held);
    }
    // ns per s is ppm × 1000.
    Ok((n * sxy - sx * sy) / den * 1e-3)
}

impl Runs {
    pub(crate) fn new() -> Self {
        Self {
            reads: VecDeque::with_capacity(2 * WINDOW_S as usize),
        }
    }

    /// One second's reads at raw time `at`: the stamp clock's offsets from the steered and
    /// the free-running clock, and D, ns; each `None` where its read was refused.
    pub(crate) fn push(
        &mut self,
        at: u64,
        steered: Option<i64>,
        free: Option<i64>,
        d: Option<i64>,
    ) {
        while self
            .reads
            .front()
            .is_some_and(|r| (at.saturating_sub(r.at)) as f64 * 1e-9 > WINDOW_S)
        {
            self.reads.pop_front();
        }
        self.reads.push_back(Read {
            at,
            steered,
            free,
            d,
        });
    }

    /// The stamp clock's offset's drift over the window against the steered and against
    /// the free-running clock, ppm; `None` from too few reads.
    pub(crate) fn drifts(&self) -> (Option<f64>, Option<f64>) {
        let of = |f: fn(&Read) -> Option<i64>| {
            self.reads
                .iter()
                .filter_map(move |r| f(r).map(|v| (r.at, v)))
        };
        (drift(of(|r| r.steered)).ok(), drift(of(|r| r.free)).ok())
    }

    /// The clock the stamps run with over the window.
    pub(crate) fn runs(&self) -> StampClockRuns {
        let of = |f: fn(&Read) -> Option<i64>| {
            self.reads
                .iter()
                .filter_map(move |r| f(r).map(|v| (r.at, v)))
        };
        let few = |held| {
            StampClockRuns::NotMeasured(RunsNotMeasured::FewReads {
                held,
                need: MIN_READS,
            })
        };
        let (d, steered, free) = match (
            drift(of(|r| r.d)),
            drift(of(|r| r.steered)),
            drift(of(|r| r.free)),
        ) {
            (Ok(d), Ok(s), Ok(f)) => (d, s, f),
            (d, s, f) => {
                let held = [d, s, f]
                    .iter()
                    .map(|r| r.err().unwrap_or(usize::MAX))
                    .min();
                return few(held.unwrap_or(0));
            }
        };
        if d.abs() < D_RATE_MIN_PPM {
            return StampClockRuns::NotMeasured(RunsNotMeasured::ClocksTooClose { d_ppm: d });
        }
        match (steered.abs() <= CONSTANT_PPM, free.abs() <= CONSTANT_PPM) {
            (true, false) => StampClockRuns::Steered,
            (false, true) => StampClockRuns::Free,
            // Both constant cannot be while D runs this fast; neither is a third clock.
            _ => StampClockRuns::NotMeasured(RunsNotMeasured::Neither {
                steered_ppm: steered,
                free_ppm: free,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000_000;

    /// A minute of reads of a stamp clock whose offset drifts `steered` ppm against the
    /// steered clock, D running at `d` ppm; a read refused every seventh second.
    fn window(steered: f64, d: f64) -> Runs {
        let mut r = Runs::new();
        for k in 0..61u64 {
            let t = 1_000 * S + k * S + (k * 7_919 % 400);
            let x = k as f64;
            let jitter = ((k * 31) % 7) as f64 * 60.0;
            let s = (steered * 1e3 * x + jitter) as i64 + 5_000_000_000;
            // Stamp − raw = (stamp − mono) + (mono − raw) = steered offset + D.
            let dd = (d * 1e3 * x) as i64 - 77_000;
            let refused = k % 7 == 3;
            r.push(
                t,
                (!refused).then_some(s),
                (!refused).then_some(s + dd),
                Some(dd),
            );
        }
        r
    }

    #[test]
    fn the_stamps_run_with_the_clock_their_offset_holds_constant_against() {
        assert_eq!(window(0.0, 8.4).runs(), StampClockRuns::Steered);
        // Constant against raw: drifting −D against the steered clock.
        assert_eq!(window(-8.4, 8.4).runs(), StampClockRuns::Free);
        assert_eq!(window(3.0, -3.0).runs(), StampClockRuns::Free);
        assert!(matches!(
            window(3.0, 8.4).runs(),
            StampClockRuns::NotMeasured(RunsNotMeasured::Neither { .. })
        ));
    }

    /// A reading flapping each second between two classes is never told; one that holds a
    /// minute is told once, and its class used.
    #[test]
    fn a_class_is_told_once_it_has_held_a_minute() {
        let mut h = Held::default();
        let near = StampClockRuns::NotMeasured(RunsNotMeasured::ClocksTooClose { d_ppm: 0.49 });
        let mut told = 0;
        for k in 0..600u64 {
            let now = if k % 2 == 0 {
                StampClockRuns::Steered
            } else {
                near
            };
            told += usize::from(h.push(now, k * S).is_some());
        }
        assert_eq!(told, 0);
        assert!(matches!(
            h.runs(Some(599 * S)),
            StampClockRuns::NotMeasured(RunsNotMeasured::Holding {
                held_s: 0,
                need_s: 60
            })
        ));
        for k in 600..800u64 {
            told += usize::from(h.push(StampClockRuns::Steered, k * S).is_some());
        }
        assert_eq!((told, h.runs(None)), (1, StampClockRuns::Steered));
        // Back to flapping: the held class stays.
        for k in 800..900u64 {
            let now = if k % 2 == 0 {
                near
            } else {
                StampClockRuns::Steered
            };
            told += usize::from(h.push(now, k * S).is_some());
        }
        assert_eq!((told, h.runs(None)), (1, StampClockRuns::Steered));
    }

    #[test]
    fn clocks_running_together_or_too_few_reads_tell_nothing() {
        assert!(matches!(
            window(0.0, 0.3).runs(),
            StampClockRuns::NotMeasured(RunsNotMeasured::ClocksTooClose { .. })
        ));
        let mut r = Runs::new();
        for k in 0..20u64 {
            r.push(k * S, Some(0), Some(0), Some(0));
        }
        assert_eq!(
            r.runs(),
            StampClockRuns::NotMeasured(RunsNotMeasured::FewReads {
                held: 20,
                need: MIN_READS
            })
        );
    }
}
