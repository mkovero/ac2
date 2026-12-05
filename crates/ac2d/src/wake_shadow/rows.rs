//! The shadow's journal rows. Every number is printed through a bounded form, so no input
//! can make a row longer than its budget.

use std::fmt::{self, Write as _};

use super::stats::{HourFigures, fit, median, spread};
use super::{End, Frozen, Line, MINUTE_S, Sec, Series};

/// What the shadow fitter is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Fit {
    #[default]
    Gathering,
    Opening,
    Settled,
    Gliding,
}

impl fmt::Display for Fit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gathering => "Gathering",
            Self::Opening => "Opening",
            Self::Settled => "Settled",
            Self::Gliding => "Gliding",
        })
    }
}

/// `v` with `decimals` when finite and under `limit` in size; `over` past it, `-` for none.
fn bounded(f: &mut fmt::Formatter<'_>, v: f64, limit: f64, decimals: usize) -> fmt::Result {
    if !v.is_finite() {
        f.write_str("-")
    } else if v.abs() >= limit {
        f.write_str(if v < 0.0 { "-over" } else { "over" })
    } else {
        // Rounded first, and a zero written without its sign: `-0.0` reads as a direction.
        let scale = 10f64.powi(decimals as i32);
        let r = (v * scale).round() / scale + 0.0;
        write!(f, "{r:.decimals$}")
    }
}

/// ns shown as µs with one decimal; `-` where there is no value; `over` from 10 s.
#[derive(Debug, Clone, Copy)]
pub(super) struct Us(pub(super) f64);

impl fmt::Display for Us {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        bounded(f, self.0 / 1e3, 1e7, 1)
    }
}

/// A signed whole ns, up to a day.
#[derive(Debug, Clone, Copy)]
struct Ns(f64);

impl fmt::Display for Ns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_finite() && self.0.round() >= 0.0 {
            f.write_str("+")?;
        }
        bounded(f, self.0, 1e14, 0)
    }
}

/// Whole seconds with their sign.
#[derive(Debug, Clone, Copy)]
pub(super) struct Signed(pub(super) f64);

impl fmt::Display for Signed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_finite() && self.0.round() > 0.0 {
            f.write_str("+")?;
        }
        bounded(f, self.0, 1e15, 0)
    }
}

/// A rate in ppm, signed, three decimals.
#[derive(Debug, Clone, Copy)]
struct Ppm(f64);

impl fmt::Display for Ppm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_finite() && (self.0 * 1e3).round() >= 0.0 {
            f.write_str("+")?;
        }
        bounded(f, self.0, 1e4, 3)
    }
}

/// Whole seconds.
#[derive(Debug, Clone, Copy)]
pub(super) struct Secs(pub(super) f64);

impl fmt::Display for Secs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        bounded(f, self.0, 1e15, 0)
    }
}

/// Unix ns as seconds and milliseconds.
#[derive(Debug, Clone, Copy)]
pub(super) struct At(pub(super) u64);

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}.{:03}",
            self.0 / 1_000_000_000,
            self.0 % 1_000_000_000 / 1_000_000
        )
    }
}

fn tri(out: &mut String, name: &str, (lo, m, hi): (f64, f64, f64)) {
    let _ = write!(out, " {name} {}/{}/{}", Us(lo), Us(m), Us(hi));
}

/// A line's epoch: its origin's frame and integer stamp-clock ns, the frozen line's offset
/// from that origin, and its rate against nominal. The frozen line's time at frame `F` is
/// `host + offset + (F − frame) · nominal period · (1 + ppm·10⁻⁶)`; the origin stays an
/// integer since on a Unix-sized clock an f64 would drop its last digits.
pub(super) fn epoch(out: &mut String, line: &Line, f: &Frozen, nom_ns: f64) {
    let _ = write!(
        out,
        "epoch frame {} host {} ns {} ns, {} ppm",
        line.frame,
        line.ns,
        Ns(f.at(line.frame)),
        Ppm(f.b / nom_ns * 1e6),
    );
}

/// What a minute row reads.
pub(super) struct MinuteIn<'a> {
    pub(super) secs: &'a [Sec],
    pub(super) line: &'a Line,
    pub(super) frozen: &'a Frozen,
    pub(super) nom_ns: f64,
    pub(super) at_ns: u64,
    pub(super) blocks: u32,
    pub(super) breaks: u32,
    pub(super) no_wake: u32,
    pub(super) end: End,
}

/// The minute row; `m.secs` is not empty and holds at most a minute.
pub(super) fn minute(out: &mut String, m: &MinuteIn<'_>) {
    let f = m.frozen;
    let (first, last) = (m.secs[0], m.secs[m.secs.len() - 1]);
    let _ = write!(
        out,
        "wake shadow, minute: at {} ({} s) frame {} line {} (",
        At(m.at_ns),
        m.secs.len(),
        first.frame,
        m.line.id,
    );
    epoch(out, m.line, f, m.nom_ns);
    out.push_str("); µs lo/med/hi:");
    tri(out, "floor", spread(m.secs, |s| s.floor_r(f)));
    tri(out, "wake", spread(m.secs, |s| s.wake_r(f)));
    tri(out, "stamp", spread(m.secs, |s| s.stamp_r(f)));
    tri(out, "srv-cb", spread(m.secs, |s| s.srv_cb));
    tri(out, "fit", spread(m.secs, |s| s.fit_r(f)));
    let (lag_lo, _, lag_hi) = spread(m.secs, |s| s.lag);
    let (_, _, unc_hi) = spread(m.secs, |s| s.unc);
    let settled = m.secs.iter().filter(|s| s.mode == Fit::Settled).count();
    let slope = fit(m.secs.iter().map(|s| {
        (
            s.frame.wrapping_sub(first.frame) as i64 as f64 + s.floor_x,
            s.floor_r(f),
        )
    }))
    .map_or(f64::NAN, |(_, b)| b / m.nom_ns * 1e6);
    let _ = write!(
        out,
        "; lag {}/{} unc max {}; {} (settled {settled}/{} s); floor slope {} ppm; blocks {} \
         breaks {}",
        Us(lag_lo),
        Us(lag_hi),
        Us(unc_hi),
        last.mode,
        m.secs.len(),
        Ppm(slope),
        m.blocks,
        m.breaks,
    );
    if m.no_wake > 0 {
        let _ = write!(out, " no-wake blocks {}", m.no_wake);
    }
    let _ = write!(out, "{}", m.end);
}

/// Largest median and difference in tenths of a µs the seconds row writes as numbers: a
/// second, and a millisecond, 25 times the step rule's gate; a second past it fails any
/// gate here whatever its exact value.
const SECONDS_MEDIAN: f64 = 9_999_999.0;
const SECONDS_DIFF: f64 = 9_999.0;

/// What a seconds row reads.
pub(super) struct SecondsIn<'a> {
    /// The wall minute's first second.
    pub(super) first_s: u64,
    /// The line's counter and the Unix second its stream opened: the counter starts again
    /// at every open, so only both name one frozen line.
    pub(super) line: u32,
    pub(super) opened_s: u64,
    /// At most a minute, one second per wall second.
    pub(super) secs: &'a [Sec],
    pub(super) frozen: &'a Frozen,
    pub(super) end: End,
}

/// The seconds row: from the wall second `first_s` on, each of the minute's 60 seconds per
/// series in tenths of a µs against the frozen line, as the minute's median and each
/// second's difference from it; `-` for a second with no value. A minute cut short ends
/// with what cut it, as its minute row does: its first and last seconds hold fewer blocks.
pub(super) fn seconds(out: &mut String, r: &SecondsIn<'_>) {
    let (first_s, f) = (r.first_s, r.frozen);
    let _ = write!(
        out,
        "wake shadow, seconds: {first_s} line {}/{} in 0.1 µs:",
        r.line, r.opened_s
    );
    for s in Series::ALL {
        let mut tenths = [f64::NAN; MINUTE_S];
        for sec in r.secs {
            let k = sec.wall_s.wrapping_sub(first_s);
            if k < MINUTE_S as u64 {
                tenths[k as usize] = (s.of(sec, f) / 100.0).round();
            }
        }
        let mut buf = [0.0; MINUTE_S];
        let mut n = 0;
        for v in tenths.iter().filter(|v| v.is_finite()) {
            buf[n] = *v;
            n += 1;
        }
        let m = median(&mut buf[..n]).map_or(f64::NAN, f64::round);
        let _ = write!(out, " {} ", s.name());
        if !m.is_finite() {
            out.push('-');
        } else if m.abs() > SECONDS_MEDIAN {
            out.push_str("over");
        } else {
            let _ = write!(out, "{}", m as i64);
        }
        for v in tenths {
            let d = v - m;
            if v.is_nan() || m.is_nan() {
                out.push_str(" -");
            } else if d.abs() <= SECONDS_DIFF {
                let _ = write!(out, " {}", d as i64);
            } else {
                out.push_str(" over");
            }
        }
    }
    let _ = write!(out, "{}", r.end);
}

/// A second row, `offset` seconds from its event's trigger.
pub(super) fn second(out: &mut String, line: u32, offset: i64, s: &Sec, f: &Frozen) {
    let _ = write!(
        out,
        "wake shadow, second: line {line} t{offset:+} wall {} frame {} floor {} wake {} stamp {} \
         srv-cb {} fit {} lag {} unc {} {} blocks {}",
        s.wall_s,
        s.frame,
        Us(s.floor_r(f)),
        Us(s.wake_r(f)),
        Us(s.stamp_r(f)),
        Us(s.srv_cb),
        Us(s.fit_r(f)),
        Us(s.lag),
        Us(s.unc),
        s.mode,
        s.blocks,
    );
}

/// What an hourly row reads.
pub(super) struct HourIn {
    pub(super) at_ns: u64,
    pub(super) seconds: usize,
    /// Seconds past what the hour's store holds.
    pub(super) lost: u32,
    /// Floor, stamp, fitter line.
    pub(super) figures: [HourFigures; 3],
    pub(super) events: u32,
    /// Per series, events in which it stood beyond the gate.
    pub(super) series_events: [u32; 3],
    pub(super) shown: u32,
    pub(super) withheld: u32,
    pub(super) breaks: u32,
    pub(super) settled_share: f64,
    pub(super) cost_mean_ns: u64,
    pub(super) cost_max_ns: u64,
    pub(super) close_ns: u64,
    pub(super) rows: u32,
    pub(super) rows_max_ns: u64,
    pub(super) bytes: u64,
    pub(super) end: End,
}

pub(super) fn hour(out: &mut String, h: &HourIn) {
    let _ = write!(
        out,
        "wake shadow, hour: at {} ({} s",
        At(h.at_ns),
        h.seconds
    );
    if h.lost > 0 {
        let _ = write!(out, ", {} more not kept", h.lost);
    }
    out.push_str(
        "); µs less a line per 10 min per frozen line, the larger of pieces on and 5 min off \
         the wall's 10 min (off ones span the hour's edge: every edge mid-piece once); \
         1.48·MAD/peak-to-peak, least, most, longest run beyond ±40:",
    );
    for s in Series::ALL {
        let g = &h.figures[s as usize];
        let _ = write!(
            out,
            " {} {}/{} lo {} hi {} run {} s",
            s.name(),
            Us(g.mad),
            Us(g.pp),
            Us(g.lo),
            Us(g.hi),
            g.run,
        );
    }
    let [floor, stamp, fit] = h.series_events;
    let _ = write!(
        out,
        "; events {} (floor {floor} stamp {stamp} fit {fit} beyond the gate; {} shown); \
         withheld {}; breaks {}; settled {:.0}%; cost per block mean {} ns max {} ns, hour \
         close {} µs; rows {} longest write {} µs; journal {} B{}",
        h.events,
        h.shown,
        h.withheld,
        h.breaks,
        100.0 * h.settled_share.clamp(0.0, 1.0),
        h.cost_mean_ns,
        h.cost_max_ns,
        h.close_ns / 1_000,
        h.rows,
        h.rows_max_ns / 1_000,
        h.bytes,
        h.end,
    );
}
