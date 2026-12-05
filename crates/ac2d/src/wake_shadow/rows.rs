//! The shadow's journal rows. Every number is printed through a bounded form, so no input
//! can make a row longer than its budget.

use std::fmt::{self, Write as _};

use super::stats::{fit, spread};
use super::{End, Frozen, Line, Sec};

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

/// A second row, `offset` seconds from its event's trigger.
pub(super) fn second(out: &mut String, offset: i64, s: &Sec, f: &Frozen) {
    let _ = write!(
        out,
        "wake shadow, second: t{offset:+} wall {} frame {} floor {} wake {} stamp {} srv-cb {} \
         fit {} lag {} unc {} {} blocks {}",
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
    /// Floor, stamp, fitter line: (robust spread, peak-to-peak), ns.
    pub(super) spreads: [(f64, f64); 3],
    pub(super) events: u32,
    pub(super) shown: u32,
    pub(super) breaks: u32,
    pub(super) settled_share: f64,
    pub(super) cost_mean_ns: u64,
    pub(super) cost_max_ns: u64,
    pub(super) rows: u32,
    pub(super) rows_max_ns: u64,
    pub(super) bytes: u64,
    pub(super) end: End,
}

pub(super) fn hour(out: &mut String, h: &HourIn) {
    let _ = write!(
        out,
        "wake shadow, hour: at {} ({} s); µs 1.48·MAD/peak-to-peak less a line per 10 min \
         per frozen line:",
        At(h.at_ns),
        h.seconds
    );
    for (name, (mad, pp)) in ["floor", "stamp", "fit"].iter().zip(h.spreads) {
        let _ = write!(out, " {name} {}/{}", Us(mad), Us(pp));
    }
    let _ = write!(
        out,
        "; events {} ({} shown); breaks {}; settled {:.0}%; cost per block mean {} ns max {} \
         ns; rows {} longest write {} µs; journal {} B{}",
        h.events,
        h.shown,
        h.breaks,
        100.0 * h.settled_share.clamp(0.0, 1.0),
        h.cost_mean_ns,
        h.cost_max_ns,
        h.rows,
        h.rows_max_ns / 1_000,
        h.bytes,
        h.end,
    );
}
