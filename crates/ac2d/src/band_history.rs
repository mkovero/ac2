//! `spl.band_history_get`: chosen band windows of a meter second by second, rebuilt from its
//! band log as the band meter's job computed and judged them
//! ([`ac2_core::band_leq::BandReplay`]), on the spans and points of `spl.history_get`
//! ([`crate::leq_history`]).

use ac2_core::band_leq::{BandHistoryWindow, BandReplay, LoggedBand};
use ac2_proto::model::{
    BandLeqConfig, BandWindowId, HistorySpan, LevelScale, LogGap, SplBandHistory,
};
use ac2_proto::units::{MeasId, WallNs};
use ac2_traces::band_log::BandLogRow;

use crate::conv;
use crate::jobs::spl::limits_at_mic;
use crate::leq_history::{buckets, newest_from};
use crate::leq_log::conv_period;

const NS: u64 = 1_000_000_000;

/// The windows of `cfg` named by `ids`, as the core replays them; why they are refused.
pub(crate) fn chosen(
    cfg: &BandLeqConfig,
    ids: &[BandWindowId],
) -> Result<Vec<BandHistoryWindow>, String> {
    if ids.is_empty() || ids.len() > SplBandHistory::MAX_WINDOWS {
        return Err(format!(
            "spl.band_history_get: {} windows, 1 to {} a request",
            ids.len(),
            SplBandHistory::MAX_WINDOWS
        ));
    }
    let transfer = cfg.transfer.as_ref().map(conv::band_transfer);
    ids.iter()
        .enumerate()
        .map(|(i, id)| {
            let what = || {
                format!(
                    "{} Hz over {} s, {:?}",
                    id.band.0, id.duration.0, id.weighting
                )
            };
            if ids[..i].contains(id) {
                return Err(format!(
                    "spl.band_history_get: window {} named twice",
                    what()
                ));
            }
            let window = cfg.windows.iter().find(|w| w.id() == *id);
            let (w, band, seconds) = window
                .and_then(|w| Some((w, w.index()?, w.seconds()?)))
                .ok_or_else(|| {
                    format!(
                        "spl.band_history_get: the meter has no band window {}",
                        what()
                    )
                })?;
            let limits = limits_at_mic(w, band, transfer.as_ref());
            Ok(BandHistoryWindow {
                band,
                seconds,
                weighting: conv::weighting(w.weighting),
                day: limits.day[band],
                night: limits.night[band],
                day_night: w.day_offset.is_some(),
                margin_db: w.warn_margin.0,
            })
        })
        .collect()
}

/// Local time of day of `at` in a zone `offset_s` east of UTC, s after midnight.
fn local_s(at: WallNs, offset_s: i32) -> u32 {
    let s = (at.0 / NS) as i64 + i64::from(offset_s);
    s.rem_euclid(86_400) as u32
}

/// `windows` (of the names `ids`) over `span` of the meter's band log. `rows`: its rows of
/// the span and of the longest window before it, oldest first; `from_log_start` when the
/// first of them is the log's. The points, and what is left out, are as in
/// [`crate::leq_history::history`] and [`crate::leq_history::range_history`]; the limit of a
/// bucket is that of the second with the highest Leq.
pub(crate) fn history(
    meas: MeasId,
    ids: &[BandWindowId],
    windows: &[BandHistoryWindow],
    rows: &[BandLogRow],
    from_log_start: bool,
    span: HistorySpan,
) -> SplBandHistory {
    let n = windows.len();
    // The windows share the reply's seconds: none before every one of them is settled, nor
    // before the last change of unit.
    let first = first_point(windows, rows, from_log_start);
    let shown = &rows[first..];
    let second: Vec<u64> = shown.iter().map(|r| r.second).collect();
    let (within, step_s) = match span {
        HistorySpan::Newest { seconds } => {
            let from = second
                .last()
                .map_or(0, |l| newest_from(&second, *l, seconds));
            (from..second.len(), 1)
        }
        HistorySpan::Range { from, to, step_s } => {
            let lo = second.partition_point(|s| *s < from);
            (lo..second.partition_point(|s| *s <= to).max(lo), step_s)
        }
    };
    let points = buckets(&second, within, step_s);
    let newest = |b: &std::ops::Range<usize>| &shown[b.end - 1];
    let mut h = SplBandHistory {
        meas,
        windows: ids.to_vec(),
        scale: rows.last().map_or(LevelScale::Dbfs, scale_of),
        step_s: step_s.max(1),
        first_second: None,
        last_second: None,
        log_start: None,
        log_until: None,
        second: points.iter().map(|b| newest(b).second).collect(),
        at: points
            .iter()
            .map(|b| WallNs(newest(b).start.0 + NS))
            .collect(),
        leq: Vec::with_capacity(n),
        limit: Vec::with_capacity(n),
        over: Vec::with_capacity(n),
    };
    for w in windows {
        let mut replay = BandReplay::new(*w, from_log_start);
        let mut leq = vec![f32::NAN; points.len()];
        let mut limit = vec![f32::NAN; points.len()];
        let mut over = vec![false; points.len()];
        let mut k = 0;
        for (i, r) in rows.iter().enumerate() {
            let p = replay.push(&logged(r, i.checked_sub(1).map(|j| &rows[j]), w.band));
            let Some(at) = i.checked_sub(first) else {
                continue;
            };
            while k < points.len() && points[k].end <= at {
                k += 1;
            }
            let Some(b) = points.get(k) else { break };
            if at < b.start {
                continue;
            }
            // As the job puts it in the frame: f64 levels, sent as f32.
            let level = p.level_db as f32;
            let first_of_bucket = at == b.start;
            if first_of_bucket || leq[k].is_nan() || level > leq[k] {
                leq[k] = level;
                limit[k] = p.limit_db.map_or(f32::NAN, |l| l as f32);
            }
            over[k] |= p.over;
        }
        h.leq.push(leq);
        h.limit.push(limit);
        h.over.push(over);
    }
    h
}

fn scale_of(r: &BandLogRow) -> LevelScale {
    match r.sensitivity {
        Some(_) => LevelScale::DbSpl,
        None => LevelScale::Dbfs,
    }
}

/// Row `r` of the band log, the row `before` it, as a window of `band` reads it.
fn logged(r: &BandLogRow, before: Option<&BandLogRow>, band: usize) -> LoggedBand {
    LoggedBand {
        second: r.second,
        restarted: before.is_none_or(|b| b.run != r.run),
        apart: r.gap == Some(LogGap::Unknown),
        level_dbfs: f64::from(r.levels[band]),
        measured: r.measured.0,
        correction_db: r.correction.0,
        local_s: local_s(r.start, r.utc_offset_s),
        period: r.period.map(conv_period),
        sensitivity_db: r.sensitivity.map(|s| s.0),
    }
}

/// The first of `rows` with a point.
fn first_point(windows: &[BandHistoryWindow], rows: &[BandLogRow], from_log_start: bool) -> usize {
    // Settling only hangs on the window's length, so the longest settles last.
    let longest = windows.iter().max_by_key(|w| w.seconds);
    let mut settled = 0;
    if let Some(w) = longest
        && !from_log_start
    {
        let mut replay = BandReplay::new(*w, false);
        settled = rows.len();
        for (i, r) in rows.iter().enumerate() {
            replay.push(&logged(r, i.checked_sub(1).map(|j| &rows[j]), w.band));
            if replay.settled() {
                settled = i;
                break;
            }
        }
    }
    let unit = rows
        .windows(2)
        .rposition(|p| scale_of(&p[0]) != scale_of(&p[1]))
        .map_or(0, |i| i + 1);
    settled.max(unit)
}
