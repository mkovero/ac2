//! What the journal tells of a tracked rig's step of its capture stamps: the stamps that made
//! it, against the line put back, and the stamps set aside through its hold, against the line
//! the servo coasts on. Their size says how far the stamps moved and their run how long:
//! a step of system time stays put for the whole hold, stamps late under load come back.
//!
//! Every value is as how much later than the line the capture lies on this rig's timeline
//! (the servo's innovation negated): a stamp late on the remote rig's clock places the
//! capture later here, as does one early on this rig's, through its stamp line.

use std::fmt::Write as _;

use ac2_resampler::servo::{Innovation, MediaTime, Servo};

use super::Second;
use super::parts::{FrameParts, HoldSplit};

/// Seconds of the hold given one by one; the rest as min, max and mean.
pub(super) const HOLD_EACH: usize = 10;

/// A stamp of the step rule's window: where it was fed, what the servo found against the
/// line as it then stood, and whether the rule counted it beyond the gate.
#[derive(Debug, Clone, Copy)]
pub(super) struct Kept {
    pub(super) index: u64,
    pub(super) at: MediaTime,
    pub(super) judged: Option<Innovation>,
    pub(super) beyond: bool,
}

/// The step's stamps as its journal line gives them, oldest first.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct StepStamps {
    /// Each against the line put back, from before all of them; `None` for a slot with no
    /// stamp kept (the step came within a few stamps of acquisition) or one the line does
    /// not predict.
    pub(super) against: [Option<Innovation>; super::STEP_OF as usize],
    pub(super) kept: [Option<Kept>; super::STEP_OF as usize],
}

/// The step rule on a window of stamps, the newest in bit 0, each set when beyond the gate:
/// the newest beyond and [`STEP_STAMPS`](super::STEP_STAMPS) of the last
/// [`STEP_OF`](super::STEP_OF). A ramp's stamps that are back inside are no step yet.
pub(super) fn is_step(bits: u8) -> bool {
    let window = (1u8 << super::STEP_OF) - 1;
    bits & 1 != 0 && (bits & window).count_ones() >= super::STEP_STAMPS
}

fn later_us(i: &Innovation) -> f64 {
    (-i.ahead_s * 1e6).round() + 0.0
}

fn gate_range(gates: impl Iterator<Item = f64>) -> String {
    let (lo, hi) = gates.fold((f64::INFINITY, 0.0f64), |(l, h), g| {
        (l.min((g * 1e6).round()), h.max((g * 1e6).round()))
    });
    match (lo, hi) {
        (l, _) if l.is_infinite() => "gate unknown".to_owned(),
        (l, h) if l == h => format!("gate ±{l:.0} µs"),
        (l, h) => format!("gate ±{l:.0}–{h:.0} µs"),
    }
}

impl StepStamps {
    /// The step's stamps: `kept` in the rule's window, judged again against `servo` once
    /// the line from before them is put back.
    pub(super) fn new(servo: &Servo, kept: [Option<Kept>; super::STEP_OF as usize]) -> Self {
        Self {
            against: kept.map(|k| k.and_then(|k| servo.innovation_of(k.index, k.at))),
            kept,
        }
    }

    /// The journal's text: each stamp against the line from before them all (a steady offset
    /// reads as itself), then as judged when it came (each against a line the ones before
    /// it had already pulled, so a steady offset reads smaller and falling).
    pub(super) fn text(&self) -> String {
        let mut each = String::new();
        for (a, k) in self.against.iter().zip(&self.kept) {
            if !each.is_empty() {
                each.push_str(", ");
            }
            let star = if k.is_some_and(|k| k.beyond) { "*" } else { "" };
            match a {
                Some(i) => _ = write!(each, "{:+.0} µs{star}", later_us(i)),
                None => _ = write!(each, "none{star}"),
            }
        }
        let mut judged = String::new();
        for k in &self.kept {
            if !judged.is_empty() {
                judged.push_str(", ");
            }
            match k.and_then(|k| k.judged) {
                Some(i) => _ = write!(judged, "{:+.0}", later_us(&i)),
                None => judged.push_str("none"),
            }
        }
        format!(
            "the last {} stamps against the line from before them, oldest first: {each} ({}; * beyond the gate when it came; + = the capture placed later on this rig's timeline than the line predicts: the rig's stamps late, or this rig's early); as judged when each came, against the line the ones before it had pulled: {judged} µs",
            self.kept.len(),
            gate_range(self.against.iter().flatten().map(|i| i.gate_s)),
        )
    }
}

/// The stamps set aside through a step's hold, each second's against the line the servo
/// coasts on: fixed storage, nothing allocated per second.
#[derive(Debug, Clone, Copy)]
pub(super) struct HoldTally {
    /// This rig's index at the step.
    from: u64,
    rate: u32,
    pub(super) second: Option<Second>,
    /// The first seconds: the second since the step and its innovation.
    pub(super) each: [Option<(u32, Innovation)>; HOLD_EACH],
    n: usize,
    /// The rest, seconds later: least, most, sum and count.
    pub(super) rest: Option<(f64, f64, f64, u32)>,
    /// The first second back inside the gate, and the seconds beyond it after that.
    pub(super) back: Option<u32>,
    beyond_after: u32,
    /// The least and largest gate.
    gates: Option<(f64, f64)>,
    /// The seconds' parts against the lines from before the step.
    pub(super) split: Option<HoldSplit>,
    /// The step's split, as its journal line gave it.
    #[cfg(test)]
    pub(super) step: super::Split,
}

impl HoldTally {
    pub(super) fn new(from: u64, rate: u32, split: &super::Split) -> Self {
        Self {
            from,
            rate,
            second: None,
            each: [None; HOLD_EACH],
            n: 0,
            rest: None,
            back: None,
            beyond_after: 0,
            gates: None,
            split: HoldSplit::of(split),
            #[cfg(test)]
            step: *split,
        }
    }

    /// A frame set aside, its capture placed at this rig's `local`, its clocks `f`: a second
    /// it closes is judged against `servo`'s line, which is only read.
    pub(super) fn frame(
        &mut self,
        servo: &Servo,
        start: u64,
        frames: u32,
        local: f64,
        f: Option<&FrameParts>,
    ) {
        let (rate, second) = (self.rate, &mut self.second);
        let closed = match &mut self.split {
            Some(h) => h.add(second, rate, start, frames, local, f),
            None => Second::add(second, rate, start, frames, local).map(|s| (s, None)),
        };
        let Some((s, means)) = closed else {
            return;
        };
        if !s.full(self.rate) {
            return;
        }
        let (stamped, local) = s.stamp();
        if let Some(i) = servo.innovation_of(stamped, super::media_of_local(local, self.rate)) {
            let t = ((s.reach() - self.from as f64) / f64::from(self.rate))
                .ceil()
                .max(0.0) as u32;
            self.add(t, i);
            if let Some(h) = &mut self.split {
                h.second(means, &i);
            }
        }
    }

    pub(super) fn add(&mut self, t: u32, i: Innovation) {
        let inside = i.ahead_s.abs() <= i.gate_s;
        match self.back {
            None if inside => self.back = Some(t),
            Some(_) if !inside => self.beyond_after += 1,
            _ => {}
        }
        let g = self.gates.get_or_insert((i.gate_s, i.gate_s));
        *g = (g.0.min(i.gate_s), g.1.max(i.gate_s));
        if self.n < HOLD_EACH {
            self.each[self.n] = Some((t, i));
            self.n += 1;
            return;
        }
        let v = -i.ahead_s;
        let r = self.rest.get_or_insert((v, v, 0.0, 0));
        *r = (r.0.min(v), r.1.max(v), r.2 + v, r.3 + 1);
    }

    /// The journal's text, the same sign as the step's line.
    pub(super) fn text(&self) -> String {
        if self.n == 0 {
            return "no full second of stamps came while set aside".to_owned();
        }
        let mut out = String::from(
            "the stamps set aside against the line the servo coasted on, by second since the step: ",
        );
        for (j, (t, i)) in self.each.iter().flatten().enumerate() {
            if j > 0 {
                out.push_str(", ");
            }
            let star = if i.ahead_s.abs() > i.gate_s { "*" } else { "" };
            _ = write!(out, "{t} s {:+.0} µs{star}", later_us(i));
        }
        if let Some((lo, hi, sum, n)) = self.rest {
            let us = |s: f64| (s * 1e6).round() + 0.0;
            _ = write!(
                out,
                "; the {n} s after: min {:+.0}, max {:+.0}, mean {:+.0} µs",
                us(lo),
                us(hi),
                us(sum / f64::from(n))
            );
        }
        match self.back {
            Some(t) => {
                _ = write!(
                    out,
                    "; back inside the gate from {t} s, {} s beyond it after",
                    self.beyond_after
                )
            }
            None => out.push_str("; never back inside the gate"),
        }
        let gates = self.gates.into_iter().flat_map(|(l, h)| [l, h]);
        _ = write!(
            out,
            " ({}, widening as the line coasts; * beyond it)",
            gate_range(gates)
        );
        if let Some(h) = &self.split {
            _ = write!(out, "; {}", h.text());
        }
        out
    }
}
