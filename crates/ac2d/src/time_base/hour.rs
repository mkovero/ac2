//! One journal row an hour with the figures a bound on D's moves is set from: how far the
//! line of the seconds before a sample misses it when nothing moved, how much D's rate
//! wanders, how many reads were refused, and how many moves there were. Beside them, the
//! scatter of this rig's block stamps against their own recent line as they came and with
//! D's moves taken out: where the second is much the smaller, the stamps' scatter is the
//! time base's, and D accounts for it.

use std::fmt::Write as _;

use ac2_proto::model::SystemClock;

use super::detect::TimeBaseState;
use super::runs::StampClockRuns;

/// An hour of samples, ns of raw time.
pub(crate) const HOUR_NS: u64 = 3_600_000_000_000;

/// The seconds of block stamps an hour holds at most: one a second, with room for a
/// sampler running a little fast.
const STAMP_SECONDS: usize = 3_700;
/// A normal sd from a median absolute value.
const MAD_SD: f64 = 1.4826;

/// One second's mean of this rig's block stamps less the line of the [`STAMP_LINE_S`]
/// before it, ns: as they came, and with D taken out, both against their own lines
/// (`None`: D did not cover the seconds); and the second's mean itself.
///
/// [`STAMP_LINE_S`]: crate::stamp_trace::STAMP_LINE_S
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StampMiss {
    pub(crate) raw_ns: f64,
    pub(crate) less_d_ns: Option<f64>,
    pub(crate) mean: Option<SecondMean>,
}

/// One second's block stamps: the stamp clock at their middle, ns; their mean of capture
/// stamp less index time (index · 10⁹ / rate), ns; and D as read there, ns (`None`: not
/// read near it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SecondMean {
    pub(crate) stamp_ns: u64,
    pub(crate) y_ns: f64,
    pub(crate) d_ns: Option<f64>,
}

/// The hour's figures of this rig's block stamps.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Stamps {
    pub(crate) scatter: StampScatter,
    pub(crate) minutes: super::minutes::Minutes,
}

/// The hour's one-second stamp misses, in storage taken once.
#[derive(Debug)]
pub(crate) struct StampHour {
    raw: Vec<f32>,
    less: Vec<f32>,
}

/// The hour's stamp scatter: the median |miss| × 1.48 (a normal sd from a median), ns, as
/// they came and with D taken out, and how many seconds each rests on.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct StampScatter {
    pub(crate) raw: Option<(f64, usize)>,
    pub(crate) less_d: Option<(f64, usize)>,
}

impl StampHour {
    pub(crate) fn new() -> Self {
        Self {
            raw: Vec::with_capacity(STAMP_SECONDS),
            less: Vec::with_capacity(STAMP_SECONDS),
        }
    }

    pub(crate) fn push(&mut self, m: StampMiss) {
        if self.raw.len() < STAMP_SECONDS {
            self.raw.push(m.raw_ns.abs() as f32);
        }
        if let Some(l) = m.less_d_ns
            && self.less.len() < STAMP_SECONDS
        {
            self.less.push(l.abs() as f32);
        }
    }

    /// The hour's scatter; the next hour starts empty.
    pub(crate) fn take(&mut self) -> StampScatter {
        let sd = |v: &mut Vec<f32>| {
            let n = v.len();
            let out = (n > 0).then(|| {
                v.sort_by(f32::total_cmp);
                let m = if n % 2 == 1 {
                    f64::from(v[n / 2])
                } else {
                    (f64::from(v[n / 2 - 1]) + f64::from(v[n / 2])) / 2.0
                };
                (MAD_SD * m, n)
            });
            v.clear();
            out
        };
        StampScatter {
            raw: sd(&mut self.raw),
            less_d: sd(&mut self.less),
        }
    }
}

/// The hour being counted.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Hour {
    from: Option<u64>,
    samples: u32,
    refused: u32,
    worst_miss_ns: Option<f64>,
}

/// A finished hour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HourFigures {
    /// Samples read, refused ones with them.
    pub(crate) samples: u32,
    pub(crate) refused: u32,
    /// The largest distance of a sample from the line of the seconds before it, ns, among
    /// samples that did not open a move (`None`: no sample had a line to be judged by).
    pub(crate) worst_miss_ns: Option<f64>,
}

impl Hour {
    fn begin(&mut self, at: u64) {
        self.from.get_or_insert(at);
        self.samples += 1;
    }

    /// A read refused at `at`.
    pub(crate) fn refused(&mut self, at: u64) {
        self.begin(at);
        self.refused += 1;
    }

    /// A sample read at `at`, `miss_ns` from the line before it when it had one and moved
    /// nothing.
    pub(crate) fn read(&mut self, at: u64, miss_ns: Option<f64>) {
        self.begin(at);
        if let Some(m) = miss_ns {
            self.worst_miss_ns = Some(self.worst_miss_ns.map_or(m, |w| w.max(m)));
        }
    }

    /// The hour's figures once an hour has passed since its first sample; the next hour
    /// begins with the next sample.
    pub(crate) fn take(&mut self, at: u64) -> Option<HourFigures> {
        let from = self.from?;
        if at.saturating_sub(from) < HOUR_NS {
            return None;
        }
        let f = HourFigures {
            samples: self.samples,
            refused: self.refused,
            worst_miss_ns: self.worst_miss_ns,
        };
        *self = Self::default();
        Some(f)
    }
}

/// The largest error the kernel stated for the system clock over the hour, as the control
/// thread read it: the bound the system time was judged corrected by
/// ([`ac2_proto::model::MAX_CORRECTED_ERROR_US`]), so an hour's row shows how near it came.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SystemHour {
    /// Not read in the hour.
    #[default]
    NotRead,
    /// Read, and the kernel stated no error at any read.
    NotStated,
    /// The largest stated error, µs.
    Stated { max_us: u32 },
}

impl SystemHour {
    pub(crate) fn push(&mut self, c: SystemClock) {
        *self = match (c, *self) {
            (
                SystemClock::Synced { maxerror_us } | SystemClock::Unsynced { maxerror_us },
                Self::Stated { max_us },
            ) => Self::Stated {
                max_us: max_us.max(maxerror_us),
            },
            (SystemClock::Synced { maxerror_us } | SystemClock::Unsynced { maxerror_us }, _) => {
                Self::Stated {
                    max_us: maxerror_us,
                }
            }
            (SystemClock::NotStated, s @ Self::Stated { .. }) => s,
            (SystemClock::NotStated, _) => Self::NotStated,
        };
    }

    /// The row's words, after a `; `.
    pub(crate) fn words(self) -> String {
        match self {
            Self::NotRead => "system clock not read".to_owned(),
            Self::NotStated => "system clock's error not stated by this OS".to_owned(),
            Self::Stated { max_us } => format!(
                "system clock's largest stated error {:.1} ms",
                f64::from(max_us) / 1e3
            ),
        }
    }
}

/// The hour's row: `state` the time base now, `moves` begun in the hour and the largest of
/// them (ns), `runs` the clock the
/// block stamps run with and `drifts` their offset's drift against the steered and the
/// free-running clock, ppm.
pub(crate) fn text(
    f: &HourFigures,
    stamps: &Stamps,
    state: TimeBaseState,
    moves: (usize, Option<f64>),
    runs: StampClockRuns,
    drifts: (Option<f64>, Option<f64>),
    first_s: Option<u64>,
) -> String {
    let us = |ns: f64| ns / 1e3;
    let mut out = String::from("time base, last hour: ");
    match state {
        TimeBaseState::Steady {
            rate_ppm,
            scatter_ns,
            rate_change,
            ..
        } => {
            _ = write!(
                out,
                "D {rate_ppm:+.3} ppm, scatter {:.2} µs, ",
                us(scatter_ns)
            );
            match rate_change {
                Some(c) => {
                    _ = write!(
                        out,
                        "one-minute rates spread {:.3} ppm over {} minutes",
                        c.ppm, c.minutes
                    )
                }
                None => out.push_str("one-minute rates: fewer than two yet"),
            }
        }
        TimeBaseState::Unsteady {
            by_ns, unsettled_s, ..
        } => {
            _ = write!(
                out,
                "D moving now ({:+.0} µs), so no rate, scatter or spread",
                us(by_ns)
            );
            if let Some(u) = unsettled_s {
                _ = write!(out, ", still unsettled after {u} s");
            }
        }
        TimeBaseState::CannotTell(why) => _ = write!(out, "D's line: can't tell, {}", why.words()),
        TimeBaseState::NotMeasured(why) => _ = write!(out, "D not measured: {}", why.words()),
    }
    match f.worst_miss_ns {
        Some(m) => {
            _ = write!(
                out,
                ", worst miss of the 16 s line against the next sample {:.2} µs",
                us(m)
            )
        }
        None => out.push_str(", no sample judged against a line"),
    }
    _ = write!(out, ", {} refused read(s), {} move(s)", f.refused, moves.0);
    if let Some(by) = moves.1 {
        _ = write!(out, " (largest {:+.0} µs)", us(by).round() + 0.0);
    }
    _ = write!(out, "; block stamps {}", runs.words());
    let ppm = |v: Option<f64>| v.map_or_else(|| "–".to_owned(), |v| format!("{v:+.3} ppm"));
    _ = write!(
        out,
        " (drift {} against the steered, {} against the free-running); on {} sample(s)",
        ppm(drifts.0),
        ppm(drifts.1),
        f.samples
    );
    match stamps.scatter.raw {
        Some((raw, n)) => {
            _ = write!(
                out,
                "; one-second block stamp means against the {:.0} s line before them, median miss × 1.48: stamps {:.1} µs",
                crate::stamp_trace::STAMP_LINE_S,
                us(raw)
            );
            match stamps.scatter.less_d {
                Some((l, m)) => _ = write!(out, ", less D {:.1} µs (on {n} and {m} s)", us(l)),
                None => _ = write!(out, ", less D: no second D covered (on {n} s)"),
            }
        }
        None => out.push_str("; no second of block stamps against a line"),
    }
    let m = &stamps.minutes;
    match m.raw {
        Some(r) => {
            _ = write!(
                out,
                "; over one-minute lines: stamps {:.1} / worst {:.0} µs, rates spread {:.3} ppm",
                us(r.sd_ns),
                us(r.worst_ns),
                r.rate_spread_ppm
            );
            match m.less_d {
                Some(l) => {
                    _ = write!(
                        out,
                        ", less D against its 600 s line {:.1} / worst {:.0} µs, rates spread {:.3} ppm (on {} and {} minutes)",
                        us(l.sd_ns),
                        us(l.worst_ns),
                        l.rate_spread_ppm,
                        r.minutes,
                        l.minutes
                    )
                }
                None => {
                    _ = write!(
                        out,
                        ", less D: no minute with D and its 600 s line (on {} minutes)",
                        r.minutes
                    )
                }
            }
        }
        None => out.push_str("; no one-minute line of block stamps"),
    }
    if let Some(s) = first_s {
        _ = write!(out, "; the first row since the stream opened, {s} s ago");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::detect::{Detector, RateChange};
    use super::super::minutes::{MinuteFigures, Minutes};
    use super::*;

    const S: u64 = 1_000_000_000;

    #[test]
    fn an_hour_counts_its_samples_refusals_and_worst_miss_then_starts_over() {
        let mut h = Hour::default();
        assert_eq!(h.take(10 * HOUR_NS), None);
        h.read(S, Some(300.0));
        h.refused(2 * S);
        h.read(3 * S, None);
        h.read(4 * S, Some(6_200.0));
        h.read(5 * S, Some(400.0));
        assert_eq!(h.take(HOUR_NS), None);
        let f = h.take(S + HOUR_NS).expect("an hour");
        assert_eq!(
            f,
            HourFigures {
                samples: 5,
                refused: 1,
                worst_miss_ns: Some(6_200.0)
            }
        );
        assert_eq!(h.take(2 * HOUR_NS), None, "the next hour starts empty");
    }

    /// The detector feeds the hour: misses of samples that moved nothing, never the onset
    /// of a move nor the samples of one.
    #[test]
    fn the_detector_counts_misses_of_quiet_samples_only() {
        let mut det = Detector::new();
        let mut at = 0;
        for k in 0..3600u64 {
            at = 1_000 * S + k * S;
            let d = 8_400.0 * k as f64 + if k % 7 == 0 { 3_000.0 } else { 0.0 };
            let d = if k == 100 { None } else { Some(d) };
            // A lasting move of 120 µs at 2000 s.
            det.push(at, d.map(|d| d + if k >= 2000 { 120_000.0 } else { 0.0 }));
        }
        let f = det.take_hour(at + S).expect("an hour");
        assert_eq!((f.samples, f.refused), (3600, 1));
        let worst = f.worst_miss_ns.expect("judged");
        assert!((2_500.0..4_000.0).contains(&worst), "{worst}");
    }

    /// The hour's largest stated error, kept through reads that state none, and said as not
    /// stated only where no read stated one.
    #[test]
    fn the_hours_largest_stated_error_of_the_system_clock() {
        let mut s = SystemHour::default();
        assert_eq!(s.words(), "system clock not read");
        s.push(SystemClock::NotStated);
        assert_eq!(s.words(), "system clock's error not stated by this OS");
        s.push(SystemClock::Synced { maxerror_us: 3_027 });
        s.push(SystemClock::Unsynced {
            maxerror_us: 1_600_000,
        });
        s.push(SystemClock::Synced { maxerror_us: 504 });
        s.push(SystemClock::NotStated);
        assert_eq!(s, SystemHour::Stated { max_us: 1_600_000 });
        assert_eq!(s.words(), "system clock's largest stated error 1600.0 ms");
        assert_eq!(
            std::mem::take(&mut s),
            SystemHour::Stated { max_us: 1_600_000 }
        );
        assert_eq!(s, SystemHour::NotRead, "the next hour starts empty");
    }

    #[test]
    fn the_row_names_every_figure() {
        let f = HourFigures {
            samples: 3598,
            refused: 2,
            worst_miss_ns: Some(6_240.0),
        };
        let steady = TimeBaseState::Steady {
            rate_ppm: 8.4,
            scatter_ns: 260.0,
            bound_ns: 10_000.0,
            rate_change: Some(RateChange {
                ppm: 0.42,
                minutes: 10,
            }),
        };
        let mut h = StampHour::new();
        for (k, raw) in [11_000.0, -9_000.0, 12_500.0, -10_000.0]
            .into_iter()
            .enumerate()
        {
            h.push(StampMiss {
                raw_ns: raw,
                less_d_ns: (k < 3).then_some(raw / 4.0),
                mean: None,
            });
        }
        let fig = |sd: f64, worst: f64, rate: f64, n| MinuteFigures {
            sd_ns: sd,
            worst_ns: worst,
            rate_spread_ppm: rate,
            minutes: n,
        };
        let stamps = Stamps {
            scatter: h.take(),
            minutes: Minutes {
                raw: Some(fig(14_200.0, 96_000.0, 0.31, 60)),
                less_d: Some(fig(3_900.0, 9_000.0, 0.05, 58)),
            },
        };
        let t = text(
            &f,
            &stamps,
            steady,
            (3, Some(-215_000.0)),
            StampClockRuns::Steered,
            (Some(0.01), Some(-8.39)),
            Some(3_612),
        );
        assert_eq!(
            t,
            "time base, last hour: D +8.400 ppm, scatter 0.26 µs, one-minute rates spread 0.420 ppm over 10 minutes, worst miss of the 16 s line against the next sample 6.24 µs, 2 refused read(s), 3 move(s) (largest -215 µs); block stamps run with the steered clock (drift +0.010 ppm against the steered, -8.390 ppm against the free-running); on 3598 sample(s); one-second block stamp means against the 16 s line before them, median miss × 1.48: stamps 15.6 µs, less D 4.1 µs (on 4 and 3 s); over one-minute lines: stamps 14.2 / worst 96 µs, rates spread 0.310 ppm, less D against its 600 s line 3.9 / worst 9 µs, rates spread 0.050 ppm (on 60 and 58 minutes); the first row since the stream opened, 3612 s ago"
        );
    }
}
