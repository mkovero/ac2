//! `spl.history_get`: each Leq window of a meter second by second, rebuilt from its log as
//! the meter's job computed it ([`ac2_core::leq::LogReplay`]), so a client that was not
//! connected (an app restarted, another machine) gets what the `leq` frames it missed
//! carried (`docs/design/leq.md`, *The history strip*).

use std::ops::Range;

use ac2_core::leq::{Judgement, Latch, LogReplay, WindowSpec, judge_window};
use ac2_proto::model::{HistorySpan, LeqConfig, LevelScale, LogGap, SplHistory, SplLogRow};
use ac2_proto::units::{MeasId, WallNs};

use crate::conv;
use crate::leq_log::row_second;

const NS: u64 = 1_000_000_000;

/// Rows the history of the newest `seconds` needs: those seconds, and before them the
/// longest window of `cfg`, whose seconds the first of them is computed over. A log has at
/// most a row a second, so as many rows cover at least as much time.
pub(crate) fn rows_needed(cfg: &LeqConfig, seconds: u32) -> usize {
    let longest = cfg
        .windows
        .iter()
        .filter_map(|w| w.seconds())
        .max()
        .unwrap_or(1);
    seconds as usize + longest as usize
}

/// Each window of `cfg` second by second over `rows` (the newest of the meter's current
/// log, oldest first; `from_log_start` when the first of them is the log's first row), as
/// the `leq` frames carried them: the Leq in the meter's unit then (dB SPL with the row's
/// sensitivity, or dBFS) as f32, and whether the window was over its limit, judged as the
/// job judges (a filling window on its budget, with the job's hysteresis: the latches run
/// over every row given, so begun part way through the log a state the job held from
/// before the first row can be released up to `RELEASE_HOLD_S` seconds early). A point is
/// keyed by its second's index, its wall time the second's end; a second without a row gets
/// none (no frame was sent for it). Seconds before the replay is settled (begun part way
/// through the log, the longest window not yet holding only replayed rows) are left out, as
/// are those before the last change of unit and those not among the newest `seconds`
/// indices: at most `seconds` points.
pub(crate) fn history(
    meas: MeasId,
    cfg: &LeqConfig,
    rows: &[SplLogRow],
    from_log_start: bool,
    seconds: u32,
) -> SplHistory {
    let mut h = replay(meas, cfg, rows, from_log_start);
    if let Some(newest) = h.second.last().copied() {
        let from = newest_from(&h.second, newest, seconds);
        h.second.drain(..from);
        h.at.drain(..from);
        h.leq.iter_mut().for_each(|v| drop(v.drain(..from)));
        h.over.iter_mut().for_each(|v| drop(v.drain(..from)));
    }
    h
}

/// Each window of `cfg` over the seconds of `rows` (as [`history`]) whose index lies in
/// `from..=to`: with `step_s` 1 each second as the frames carried it, else a point per
/// bucket of `step_s` indices on whole multiples of it (`second / step_s`), keyed by the
/// bucket's newest second (its index and wall time), with each window's highest Leq in the
/// bucket and over when any second of it was. A bucket without a second has no point.
/// `rows` must begin the longest window before `from` (or at the log's start) for the first
/// seconds to be what the job computed; the seconds before the replay settles are left out.
pub(crate) fn range_history(
    meas: MeasId,
    cfg: &LeqConfig,
    rows: &[SplLogRow],
    from_log_start: bool,
    (from, to, step_s): (u64, u64, u32),
) -> SplHistory {
    let full = replay(meas, cfg, rows, from_log_start);
    let lo = full.second.partition_point(|s| *s < from);
    let hi = full.second.partition_point(|s| *s <= to);
    let n = full.windows.len();
    let mut h = SplHistory {
        meas,
        windows: full.windows.clone(),
        scale: full.scale,
        step_s: step_s.max(1),
        first_second: None,
        last_second: None,
        log_start: None,
        log_until: None,
        second: Vec::new(),
        at: Vec::new(),
        leq: vec![Vec::new(); n],
        over: vec![Vec::new(); n],
    };
    if step_s <= 1 {
        h.second = full.second[lo..hi].to_vec();
        h.at = full.at[lo..hi].to_vec();
        for i in 0..n {
            h.leq[i] = full.leq[i][lo..hi].to_vec();
            h.over[i] = full.over[i][lo..hi].to_vec();
        }
        return h;
    }
    for Range { start: k, end: j } in buckets(&full.second, lo..hi, step_s) {
        h.second.push(full.second[j - 1]);
        h.at.push(full.at[j - 1]);
        for i in 0..n {
            let worst = full.leq[i][k..j]
                .iter()
                .copied()
                .filter(|v| !v.is_nan())
                .fold(f32::NAN, f32::max);
            h.leq[i].push(worst);
            h.over[i].push(full.over[i][k..j].iter().any(|o| *o));
        }
    }
    h
}

/// Where the newest `seconds` indices up to `newest` begin in `second`.
pub(crate) fn newest_from(second: &[u64], newest: u64, seconds: u32) -> usize {
    second.partition_point(|s| s + u64::from(seconds) <= newest)
}

/// The buckets of `within` (positions in `second`): runs of indices with the same
/// `second / step_s`. On whole multiples of the step they stay put as a client pans.
pub(crate) fn buckets(second: &[u64], within: Range<usize>, step_s: u32) -> Vec<Range<usize>> {
    let step = u64::from(step_s.max(1));
    let mut out = Vec::new();
    let mut k = within.start;
    while k < within.end {
        let bucket = second[k] / step;
        let n = second[k..within.end].partition_point(|s| s / step == bucket);
        out.push(k..k + n);
        k += n;
    }
    out
}

/// Refuses a span that is not one or has more points than a reply carries; `command` names
/// the request.
pub(crate) fn check_span(command: &str, span: &HistorySpan) -> Result<(), String> {
    const MAX: u32 = SplHistory::MAX_POINTS;
    match *span {
        HistorySpan::Newest { seconds } if seconds > MAX => Err(format!(
            "{command} newest: {seconds} s, at most {MAX}: take a range with a larger step_s"
        )),
        HistorySpan::Newest { .. } => Ok(()),
        HistorySpan::Range { from, to, step_s } => {
            if step_s == 0 || to < from {
                return Err(format!(
                    "{command} range: `to` must not be before `from` and `step_s` at least 1"
                ));
            }
            let step = u64::from(step_s);
            let points = (to / step - from / step).saturating_add(1);
            if points > u64::from(MAX) {
                return Err(format!(
                    "{command} range: {points} points of {step_s} s, at most {MAX}: take a \
                     larger step_s"
                ));
            }
            Ok(())
        }
    }
}

/// Each window of `cfg` second by second over every row of `rows` (see [`history`]), the
/// seconds before the replay settles and before the last change of unit left out.
fn replay(meas: MeasId, cfg: &LeqConfig, rows: &[SplLogRow], from_log_start: bool) -> SplHistory {
    let specs: Vec<WindowSpec> = cfg
        .windows
        .iter()
        .map(|w| WindowSpec {
            seconds: w.seconds().unwrap_or(1),
            weighting: conv::weighting(w.weighting),
        })
        .collect();
    let mut replay = LogReplay::new(&specs, cfg.horizon_seconds().unwrap_or(60), from_log_start);
    let n = cfg.windows.len();
    let mut h = SplHistory {
        meas,
        windows: cfg.windows.clone(),
        scale: LevelScale::Dbfs,
        step_s: 1,
        first_second: None,
        last_second: None,
        log_start: None,
        log_until: None,
        second: Vec::new(),
        at: Vec::new(),
        leq: vec![Vec::new(); n],
        over: vec![Vec::new(); n],
    };
    let mut scale = None;
    let mut latches = vec![Latch::default(); n];
    let horizon = cfg.horizon_seconds().unwrap_or(60);
    for r in rows {
        if r.gap == Some(LogGap::Unknown) {
            // The job never carries its windows across an unknown gap: they start over here.
            replay = LogReplay::new(&specs, horizon, true);
        }
        replay.push(r.second * NS, row_second(r));
        // In the unit the frames carried: the sensitivity and the position correction in
        // force then.
        let offset = r
            .sensitivity
            .map(|s| s.0 + r.position.map_or(0.0, |p| p.level.0));
        let windows = replay.windows();
        let over: Vec<bool> = cfg
            .windows
            .iter()
            .zip(&mut latches)
            .enumerate()
            .map(|(i, (w, latch))| match (w.limit, offset) {
                (Some(limit), Some(o)) => {
                    let v = windows.value(i);
                    latch
                        .judge(
                            judge_window(&v, o, limit.0, w.warn_margin.0),
                            v.leq_dbfs + o,
                            limit.0,
                            w.warn_margin.0,
                        )
                        .is_some_and(|x| x.judgement == Judgement::Over)
                }
                _ => {
                    *latch = Latch::default();
                    false
                }
            })
            .collect();
        if !replay.settled() {
            continue;
        }
        let s = (
            if offset.is_some() {
                LevelScale::DbSpl
            } else {
                LevelScale::Dbfs
            },
            r.position.filter(|_| offset.is_some()),
        );
        if scale != Some(s) {
            // A change of unit starts the history over, as it does for a client live.
            h.second.clear();
            h.at.clear();
            h.leq.iter_mut().for_each(Vec::clear);
            h.over.iter_mut().for_each(Vec::clear);
            scale = Some(s);
        }
        h.second.push(r.second);
        h.at.push(WallNs(r.start.0 + NS));
        for (i, over) in over.into_iter().enumerate() {
            let v = windows.value(i);
            // As the job puts it in the frame: f64 levels, sent as f32.
            h.leq[i].push((v.leq_dbfs + offset.unwrap_or(0.0)) as f32);
            h.over[i].push(over);
        }
    }
    h.scale = scale.map_or(LevelScale::Dbfs, |s| s.0);
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_core::leq::{RollingLeq, Second};
    use ac2_proto::model::{LeqWindow, Weighting};
    use ac2_proto::units::{Db, DbSpl, Dbfs, Seconds};

    const T0: u64 = 1_790_000_000 * NS;

    fn cfg() -> LeqConfig {
        let w = |seconds: f64, weighting, limit: Option<f64>| LeqWindow {
            cue: None,
            duration: Seconds(seconds),
            weighting,
            limit: limit.map(DbSpl),
            warn_margin: Db(3.0),
        };
        LeqConfig {
            windows: vec![
                w(10.0, Weighting::A, Some(90.0)),
                w(60.0, Weighting::A, Some(88.0)),
                w(60.0, Weighting::C, None),
                w(300.0, Weighting::A, Some(85.0)),
            ],
            horizon: Seconds(30.0),
            peaks: Default::default(),
        }
    }

    /// A calibrated meter (120 dB SPL at 0 dBFS): 10 min at 80 dB(A), 3 min at 95, the
    /// meter stopped for 2 min, 5 min at 84; a lost second now and then, a partial one,
    /// wall times a little late.
    fn rows() -> Vec<SplLogRow> {
        let mut v = Vec::new();
        let mut t = T0;
        for k in 0..1080u64 {
            t += match k {
                0 => 0,
                780 => 121 * NS,
                _ if k % 97 == 0 => 2 * NS,
                _ => NS,
            };
            let a = match k {
                ..600 => -40.0 + (k % 7) as f64 * 0.3,
                600..780 => -25.0,
                _ => -36.0,
            };
            v.push(SplLogRow {
                second: t / NS,
                run: 0,
                start: WallNs(t + (k % 5) * 3_000_000),
                clock: ac2_proto::model::LogClock::CORRECTED,
                gap: None,
                measured: Seconds(if k % 41 == 0 { 0.6 } else { 1.0 }),
                laeq: Dbfs(a),
                lceq: Dbfs(a + 4.0),
                lzeq: Dbfs(a + 6.0),
                lcpeak: Dbfs(a + 15.0),
                lafmax: Dbfs(a + 3.0),
                sensitivity: Some(Db(120.0)),
                position: None,
            });
        }
        v
    }

    /// One second of a frame: its time (ns), and per window the Leq and over flag.
    type Live = Vec<(u64, Vec<(f32, bool)>)>;

    /// What the job's `leq` frames carry while it logs `rows`: windows refilled from the
    /// log whenever it starts (the first row and after the pause), a lost second pushed as
    /// a gap, a frame after every logged second, judged as the job judges.
    fn live(cfg: &LeqConfig, rows: &[SplLogRow]) -> Live {
        let specs: Vec<WindowSpec> = cfg
            .windows
            .iter()
            .map(|w| WindowSpec {
                seconds: w.seconds().expect("whole"),
                weighting: conv::weighting(w.weighting),
            })
            .collect();
        let mut ring = RollingLeq::new(&specs, 30);
        let mut latches = vec![Latch::default(); cfg.windows.len()];
        let mut out = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let step = (i > 0).then(|| (r.start.0 - rows[i - 1].start.0 + NS / 2) / NS);
            match step {
                // The job runs on; a second it lost (nothing measured, no row) is a gap.
                Some(s) if s <= 2 => {
                    for _ in 1..s {
                        ring.push(Second::GAP);
                    }
                }
                _ => ring.refill(
                    rows[..i].iter().rev().map(|r| (r.start.0, row_second(r))),
                    r.start.0,
                ),
            }
            ring.push(row_second(r));
            let o = 120.0;
            let vals = cfg
                .windows
                .iter()
                .enumerate()
                .zip(&mut latches)
                .map(|((k, w), latch)| {
                    let v = ring.value(k);
                    let over = w.limit.is_some_and(|l| {
                        latch
                            .judge(
                                judge_window(&v, o, l.0, w.warn_margin.0),
                                v.leq_dbfs + o,
                                l.0,
                                w.warn_margin.0,
                            )
                            .is_some_and(|j| j.judgement == Judgement::Over)
                    });
                    ((v.leq_dbfs + o) as f32, over)
                })
                .collect();
            out.push((r.start.0 + NS, vals));
        }
        out
    }

    fn assert_same(live: &[(u64, Vec<(f32, bool)>)], h: &SplHistory) {
        assert_eq!(live.len(), h.at.len());
        for (k, (t, vals)) in live.iter().enumerate() {
            assert_eq!(h.at[k].0, *t);
            for (w, (leq, over)) in vals.iter().enumerate() {
                assert_eq!(
                    h.leq[w][k].to_bits(),
                    leq.to_bits(),
                    "second {k} window {w}"
                );
                assert_eq!(h.over[w][k], *over, "second {k} window {w}");
            }
        }
    }

    /// Rebuilt from the log, every window's series is what the live frames carried over
    /// the same seconds, to the bit: through the loud stretch (over its limits), lost
    /// seconds and the pause.
    #[test]
    fn history_equals_the_live_frames() {
        let (c, rows) = (cfg(), rows());
        let live = live(&c, &rows);
        let h = history(MeasId(4), &c, &rows, true, SplHistory::MAX_POINTS);
        assert_eq!(h.scale, LevelScale::DbSpl);
        assert_eq!(h.windows, c.windows);
        assert_same(&live, &h);
        let overs: usize = h.over.iter().flatten().filter(|o| **o).count();
        assert!(overs > 100, "the loud stretch is over the limits: {overs}");
        // The newest 300 s only.
        let h = history(MeasId(4), &c, &rows, true, 300);
        let newest = h.at.last().expect("seconds").0;
        assert!(h.at.iter().all(|t| t.0 + 300 * NS > newest));
        assert!(h.at.len() > 290 && h.at.len() <= 300, "{}", h.at.len());
        assert_same(&live[live.len() - h.at.len()..], &h);
    }

    /// Begun part way through the log (the rows before not read), the history starts
    /// where the longest window holds only rows read, and is the live one from there.
    #[test]
    fn history_from_part_way_starts_once_settled() {
        let (c, rows) = (cfg(), rows());
        let live = live(&c, &rows);
        let h = history(MeasId(4), &c, &rows[200..], false, SplHistory::MAX_POINTS);
        assert!(
            h.at.len() < rows.len() - 200 && h.at.len() > 400,
            "{}",
            h.at.len()
        );
        assert_same(&live[live.len() - h.at.len()..], &h);
        assert_eq!(rows_needed(&c, 3600), 3900);
    }

    /// Only the seconds after the last change of unit: the meter calibrated part way.
    #[test]
    fn history_starts_over_at_a_change_of_unit() {
        let (c, mut rows) = (cfg(), rows());
        for r in &mut rows[..500] {
            r.sensitivity = None;
        }
        let h = history(MeasId(4), &c, &rows, true, SplHistory::MAX_POINTS);
        assert_eq!(h.scale, LevelScale::DbSpl);
        assert_eq!(h.at.len(), rows.len() - 500);
        let h = history(MeasId(4), &c, &[], true, SplHistory::MAX_POINTS);
        assert!(h.at.is_empty() && h.leq.iter().all(Vec::is_empty));
    }

    /// After a gap of unknown length (a power cut without a usable mark, a clock that
    /// cannot say how long it was off) the windows start over: the history from there is
    /// what a log beginning there gives, whatever the seconds before held.
    #[test]
    fn history_starts_over_at_an_unknown_gap() {
        let (c, mut rows) = (cfg(), rows());
        for r in &mut rows[600..] {
            r.second += 10_000;
            r.run = 1;
        }
        rows[600].gap = Some(LogGap::Unknown);
        let whole = history(MeasId(4), &c, &rows, true, SplHistory::MAX_POINTS);
        let after = history(MeasId(4), &c, &rows[600..], true, SplHistory::MAX_POINTS);
        let k = whole.at.len() - after.at.len();
        assert_eq!(whole.second[k..], after.second[..]);
        for w in 0..c.windows.len() {
            let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&whole.leq[w][k..]), bits(&after.leq[w]), "window {w}");
        }
        assert_eq!(after.second[0], rows[600].second);
    }

    /// A range at one second is the live seconds within it; in buckets of whole multiples
    /// of the step on the index, each point is the bucket's highest Leq per window and
    /// over when any second of it was, keyed by the bucket's newest second.
    #[test]
    fn range_buckets_take_the_worst_second() {
        let (c, rows) = (cfg(), rows());
        let full = history(MeasId(4), &c, &rows, true, u32::MAX);
        let (from, to) = (full.second[101], full.second[900]);
        let one = range_history(MeasId(4), &c, &rows, true, (from, to, 1));
        assert_eq!(one.step_s, 1);
        assert_eq!(one.at, full.at[101..=900].to_vec());
        assert_eq!(one.leq[1], full.leq[1][101..=900].to_vec());
        let step = 60u32;
        let b = range_history(MeasId(4), &c, &rows, true, (from, to, step));
        assert_eq!(b.step_s, step);
        assert!(b.at.len() >= 13 && b.at.len() <= 15, "{}", b.at.len());
        let mut overs = 0;
        assert_eq!(b.second.len(), b.at.len());
        for (k, newest) in b.second.iter().enumerate() {
            let bucket = newest / u64::from(step);
            let inside: Vec<usize> = (101..=900)
                .filter(|&j| full.second[j] / u64::from(step) == bucket)
                .collect();
            assert_eq!(inside.last().map(|&j| full.second[j]), Some(*newest));
            assert_eq!(inside.last().map(|&j| full.at[j]), Some(b.at[k]));
            for w in 0..c.windows.len() {
                let max = inside
                    .iter()
                    .map(|&j| full.leq[w][j])
                    .fold(f32::NAN, f32::max);
                assert_eq!(
                    b.leq[w][k].to_bits(),
                    max.to_bits(),
                    "bucket {k} window {w}"
                );
                let over = inside.iter().any(|&j| full.over[w][j]);
                assert_eq!(b.over[w][k], over, "bucket {k} window {w}");
                overs += usize::from(over);
            }
        }
        assert!(
            overs > 3,
            "the loud stretch is over in some buckets: {overs}"
        );
        // Nothing logged in the range: no points.
        let late = full.second.last().expect("seconds") + 3600;
        let none = range_history(MeasId(4), &c, &rows, true, (late, late + 1, 1));
        assert!(none.at.is_empty() && none.leq.iter().all(Vec::is_empty));
    }
}
