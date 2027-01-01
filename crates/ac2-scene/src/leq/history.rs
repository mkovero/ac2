//! The history strip: each window's value against its limit over the last hours.

use super::*;

/// Longest history kept, s.
pub const HISTORY_S: f64 = 4.0 * 3600.0;

/// One second of a window's history, or the highest of several.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HistoryPoint {
    /// The end of the newest second it holds, daemon wall clock, s.
    pub t: f64,
    /// The seconds up to `t` it stands for.
    pub length_s: f64,
    /// Leq (NaN: nothing measured).
    pub leq: f32,
    pub over: bool,
    /// The limit it was judged against, where that changes over time (a band window's steps
    /// between day and night); `None`: the strip's window has the one limit, or none.
    pub limit: Option<f32>,
}

impl HistoryPoint {
    /// Where it is drawn: what raised it was heard anywhere in its seconds, so their middle
    /// is the nearest one place can be.
    fn middle(&self) -> f64 {
        self.t - self.length_s / 2.0
    }
}

/// A window as a strip draws it, of a Leq or a band meter.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StripWindow {
    pub(crate) key: SeriesKey,
    pub(crate) name: String,
    /// Its one judged limit over the whole strip, if it has one.
    pub(crate) limit: Option<f64>,
}

/// A series' window: its length (s) and weighting.
pub(crate) type SeriesKey = (u64, Weighting);

/// The windows of a Leq meter as its strip draws them; `judged`: the limits are in force (a
/// calibrated meter).
pub(super) fn leq_windows(cfg: &LeqConfig, judged: bool) -> Vec<StripWindow> {
    cfg.windows
        .iter()
        .map(|w| StripWindow {
            key: key(w),
            name: window_name(w),
            limit: w.limit.filter(|_| judged).map(|l| l.0),
        })
        .collect()
}

/// Each window's value over time, as received (one point per `leq` frame), keyed by the
/// window's length and weighting so a changed configuration keeps the windows it kept.
#[derive(Clone, Debug, Default)]
pub struct LeqHistory {
    series: Vec<(SeriesKey, VecDeque<HistoryPoint>)>,
    scale: Option<LevelScale>,
    /// The columns' scale as of the newest frame ([`column_range`] keeps it while the
    /// levels allow).
    range: Option<Range>,
    /// Seconds per point: 1 for what was received, more for a span of the log fetched in
    /// buckets ([`LeqHistory::from_span`]); 0 reads as 1.
    step: u32,
    /// Bumped by every change of the points, so a laid-out strip is reused until the next
    /// frame arrives however often the view is rebuilt.
    generation: u64,
    strip: StripCache,
}

impl PartialEq for LeqHistory {
    fn eq(&self, o: &Self) -> bool {
        self.series == o.series && self.scale == o.scale && self.range == o.range
    }
}

/// What a laid-out strip was made from.
#[derive(Clone, Debug, PartialEq)]
struct StripKey {
    generation: u64,
    span: Option<(f64, f64)>,
    utc_offset_s: i32,
    windows: Vec<StripWindow>,
    live_s: f64,
    plot: Rect,
    theme: Theme,
}

/// The last strip laid out from a history. A clone starts empty: it belongs to the
/// instance whose points it was made from.
#[derive(Default)]
struct StripCache(std::sync::Mutex<Option<(StripKey, HistoryStrip)>>);

impl Clone for StripCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for StripCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StripCache")
    }
}

fn key(w: &LeqWindow) -> SeriesKey {
    series_key(w.duration, w.weighting)
}

pub(crate) fn series_key(duration: Seconds, w: Weighting) -> SeriesKey {
    (duration.0.round() as u64, w)
}

/// The points of a series the daemon rebuilt, of the seconds `second` ending `at`: each the
/// last second of a bucket of `step_s` indices that begins on a multiple of it. `limit` per
/// point where it changes over time.
fn rebuilt<'a>(
    (second, at, step_s): (&'a [u64], &'a [WallNs], u32),
    leq: &'a [f32],
    over: &'a [bool],
    limit: Option<&'a [f32]>,
) -> impl Iterator<Item = HistoryPoint> + 'a {
    second
        .iter()
        .zip(at)
        .zip(leq.iter().zip(over))
        .enumerate()
        .map(move |(i, ((s, t), (l, o)))| HistoryPoint {
            t: t.0 as f64 / 1e9,
            length_s: (s % u64::from(step_s.max(1)) + 1) as f64,
            leq: *l,
            over: *o,
            limit: limit
                .and_then(|l| l.get(i))
                .copied()
                .filter(|l| l.is_finite()),
        })
}

impl LeqHistory {
    /// Adds the frame received at daemon wall time `t` (s). A frame of another
    /// configuration than `cfg` is ignored; a change of unit (a calibration) starts over.
    pub fn push(&mut self, cfg: &LeqConfig, f: &LeqFrame, t: f64) {
        if f.leq.len() != cfg.windows.len() || f.flags.len() != cfg.windows.len() {
            return;
        }
        self.in_unit(f.meta.scale);
        let (limits, values) = scale_inputs(cfg, f);
        self.range = Some(column_range(&limits, &values, f.meta.scale, self.range));
        for (i, w) in cfg.windows.iter().enumerate() {
            let p = HistoryPoint {
                t,
                length_s: 1.0,
                leq: f.leq[i],
                over: f.flags[i].contains(LeqFlags::OVER),
                limit: None,
            };
            self.add(key(w), p);
        }
    }

    /// Adds window `k` of a `band_leq` frame received at daemon wall time `t` (s), the one
    /// window of this history.
    pub fn push_band(&mut self, f: &BandLeqFrame, k: usize, t: f64) {
        let (Some(w), Some(leq), Some(limit), Some(flags)) = (
            f.meta.windows.get(k),
            f.leq.get(k),
            f.limit.get(k),
            f.flags.get(k),
        ) else {
            return;
        };
        self.in_unit(f.meta.scale);
        let p = HistoryPoint {
            t,
            length_s: 1.0,
            leq: *leq,
            over: flags.contains(LeqFlags::OVER),
            limit: Some(*limit).filter(|_| flags.contains(LeqFlags::JUDGED)),
        };
        self.add(series_key(w.duration, w.weighting), p);
    }

    /// The next points are in `scale`: another unit starts over.
    fn in_unit(&mut self, scale: LevelScale) {
        if self.scale != Some(scale) {
            self.series.clear();
            self.scale = Some(scale);
            self.range = None;
        }
        self.generation += 1;
    }

    /// Adds a received point to series `k`.
    fn add(&mut self, k: SeriesKey, p: HistoryPoint) {
        let at = match self.series.iter().position(|(sk, _)| *sk == k) {
            Some(p) => p,
            None => {
                self.series.push((k, VecDeque::new()));
                self.series.len() - 1
            }
        };
        let (s, t) = (&mut self.series[at].1, p.t);
        if s.back().is_some_and(|b| b.t >= t) {
            return;
        }
        // Frames come a second apart: one within half a second of the newest point is
        // of the same second (that point rebuilt from the log, stamped at the second's
        // end, or a frame sent again after a change of windows).
        match s.back_mut() {
            Some(b) if t - b.t < 0.5 => *b = p,
            _ => s.push_back(p),
        }
        while s.front().is_some_and(|p| p.t < t - HISTORY_S) {
            s.pop_front();
        }
    }

    /// Forgets every point (a new log).
    pub fn clear(&mut self) {
        self.generation += 1;
        self.series.clear();
    }

    /// Puts the history the daemon rebuilt from the meter's log (`spl.history_get`) under
    /// what was received live: each of its windows' points replace the series up to the
    /// newest of them, and the frames received after that second continue it. Ignored when
    /// the frames received since are in another unit (the meter's calibration changed
    /// meanwhile).
    pub fn backfill(&mut self, h: &SplHistory) {
        for (i, w) in h.windows.iter().enumerate() {
            let (Some(leq), Some(over)) = (h.leq.get(i), h.over.get(i)) else {
                continue;
            };
            self.put_under(
                key(w),
                h.scale,
                rebuilt((&h.second, &h.at, h.step_s), leq, over, None),
            );
        }
    }

    /// Puts window `i` of a band history the daemon rebuilt (`spl.band_history_get`) under
    /// what was received live, as [`Self::backfill`].
    pub fn backfill_band(&mut self, h: &SplBandHistory, i: usize) {
        let (Some(w), Some(leq), Some(over)) = (h.windows.get(i), h.leq.get(i), h.over.get(i))
        else {
            return;
        };
        let limit = h.limit.get(i).map(Vec::as_slice);
        let k = series_key(w.duration, w.weighting);
        self.put_under(
            k,
            h.scale,
            rebuilt((&h.second, &h.at, h.step_s), leq, over, limit),
        );
    }

    fn put_under(
        &mut self,
        k: SeriesKey,
        scale: LevelScale,
        rebuilt: impl Iterator<Item = HistoryPoint>,
    ) {
        let mut s: VecDeque<HistoryPoint> = rebuilt.collect();
        let Some(newest) = s.back().map(|p| p.t) else {
            return;
        };
        if self.scale.is_some_and(|s| s != scale) && !self.is_empty() {
            return;
        }
        self.scale = Some(scale);
        self.generation += 1;
        let live: Vec<HistoryPoint> = match self.series.iter().find(|(sk, _)| *sk == k) {
            // A frame is stamped a little after the end of its second: one within half
            // a second of the newest rebuilt point is that point.
            Some((_, s)) => s.iter().filter(|p| p.t > newest + 0.5).copied().collect(),
            None => Vec::new(),
        };
        s.extend(live);
        if let Some(n) = s.back().map(|p| p.t) {
            while s.front().is_some_and(|p| p.t < n - HISTORY_S) {
                s.pop_front();
            }
        }
        match self.series.iter_mut().find(|(sk, _)| *sk == k) {
            Some((_, old)) => *old = s,
            None => self.series.push((k, s)),
        }
    }

    /// Points of window `w`, oldest first.
    pub fn points(&self, w: &LeqWindow) -> Option<&VecDeque<HistoryPoint>> {
        self.series_of(key(w))
    }

    fn series_of(&self, k: SeriesKey) -> Option<&VecDeque<HistoryPoint>> {
        self.series.iter().find(|(sk, _)| *sk == k).map(|(_, s)| s)
    }

    /// Newest time of any point.
    pub fn newest(&self) -> Option<f64> {
        self.series
            .iter()
            .filter_map(|(_, s)| s.back().map(|p| p.t))
            .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.max(t))))
    }

    /// Whether anything was received.
    pub fn is_empty(&self) -> bool {
        self.series.iter().all(|(_, s)| s.is_empty())
    }

    /// Oldest time of any point.
    pub fn oldest(&self) -> Option<f64> {
        self.series
            .iter()
            .filter_map(|(_, s)| s.front().map(|p| p.t))
            .fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.min(t))))
    }

    /// Seconds per point.
    pub fn step(&self) -> u32 {
        self.step.max(1)
    }

    /// A span of the log as the daemon computed it (`spl.history_get` with a range), every
    /// point kept: what a strip looking back draws. Each point stands for the `step_s`
    /// seconds up to it.
    pub fn from_span(h: &SplHistory) -> Self {
        let series = h
            .windows
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let (leq, over) = (h.leq.get(i), h.over.get(i));
                let pts = rebuilt(
                    (&h.second, &h.at, h.step_s),
                    leq.map_or(&[], Vec::as_slice),
                    over.map_or(&[], Vec::as_slice),
                    None,
                );
                (key(w), pts.collect())
            })
            .collect();
        Self::fetched(series, h.scale, h.step_s)
    }

    /// Window `i` of a span of the band log as the daemon computed it, as
    /// [`Self::from_span`].
    pub fn from_band_span(h: &SplBandHistory, i: usize) -> Self {
        let mut s = Self::fetched(Vec::new(), h.scale, h.step_s);
        if let (Some(w), Some(leq), Some(over)) = (h.windows.get(i), h.leq.get(i), h.over.get(i)) {
            let limit = h.limit.get(i).map(Vec::as_slice);
            let pts = rebuilt((&h.second, &h.at, h.step_s), leq, over, limit).collect();
            s.series.push((series_key(w.duration, w.weighting), pts));
        }
        s
    }

    fn fetched(
        series: Vec<(SeriesKey, VecDeque<HistoryPoint>)>,
        scale: LevelScale,
        step_s: u32,
    ) -> Self {
        Self {
            series,
            scale: Some(scale),
            range: None,
            step: step_s.max(1),
            generation: 1,
            strip: StripCache::default(),
        }
    }

    /// The columns' scale as of the newest frame.
    pub fn range(&self) -> Option<Range> {
        self.range
    }
}

/// What the columns' scale follows: the limits of the windows the daemon judges, and every
/// window's value.
fn scale_inputs(cfg: &LeqConfig, f: &LeqFrame) -> (Vec<f64>, Vec<f64>) {
    let limits = cfg
        .windows
        .iter()
        .zip(&f.flags)
        .filter(|(_, fl)| fl.contains(LeqFlags::JUDGED))
        .filter_map(|(w, _)| w.limit.map(|l| l.0))
        .collect();
    let values = f.leq.iter().map(|v| f64::from(*v)).collect();
    (limits, values)
}

/// Time span the strip shows: twice the longest window, between 2 min and 2 h.
pub fn history_span(cfg: &LeqConfig) -> f64 {
    span_of(cfg.windows.iter().map(|w| w.duration))
}

/// [`history_span`] of a band meter's windows.
pub fn band_history_span(cfg: &BandLeqConfig) -> f64 {
    span_of(cfg.windows.iter().map(|w| w.duration))
}

fn span_of(windows: impl Iterator<Item = Seconds>) -> f64 {
    let longest = windows.map(|d| d.0).fold(0.0, f64::max);
    (2.0 * longest).clamp(120.0, 7200.0)
}

/// Time label of the strip: `now`, `−30 s`, `−10 min`, `−1 h 30 min`.
fn ago_label(v: f64, in_minutes: bool) -> String {
    if v.abs() < 1e-9 {
        return "now".into();
    }
    let s = if in_minutes { -v * 60.0 } else { -v };
    let t = length(s);
    format!("{}{t}", format::MINUS)
}

/// One window's line in the strip: the points as drawn and the over-limit runs.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryLine {
    pub name: String,
    pub color: Color,
    /// x, y in pixels; NaN breaks.
    pub points: Vec<[f32; 2]>,
    /// The parts drawn red: each run of points over the limit.
    pub over: Vec<Vec<[f32; 2]>>,
    /// y of the limit line, when the window has a judged limit in view.
    pub limit_y: Option<f32>,
    /// The limit line of a window whose limit changes over time: level while one is in
    /// force, NaN where none was.
    pub limits: Vec<[f32; 2]>,
}

/// The history strip as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryStrip {
    pub plot: Rect,
    /// The time shown, daemon wall clock s: from the plot's left edge to its right.
    pub from: f64,
    pub to: f64,
    pub x: Axis,
    pub y: Axis,
    pub lines: Vec<HistoryLine>,
}

/// Lays the history out in `plot`. The strip is kept with the history and laid out again
/// only when a frame arrives or the inputs change.
pub fn history_strip(
    cfg: &LeqConfig,
    h: &LeqHistory,
    judged: bool,
    plot: Rect,
    theme: &Theme,
    look: StripSpan,
) -> HistoryStrip {
    let windows = leq_windows(cfg, judged);
    strip_of(&windows, history_span(cfg), h, plot, theme, look)
}

/// [`history_strip`] of `windows`, `live_s` seconds long while live.
pub(crate) fn strip_of(
    windows: &[StripWindow],
    live_s: f64,
    h: &LeqHistory,
    plot: Rect,
    theme: &Theme,
    look: StripSpan,
) -> HistoryStrip {
    let key = StripKey {
        generation: h.generation,
        span: look.span,
        utc_offset_s: look.utc_offset_s,
        windows: windows.to_vec(),
        live_s,
        plot,
        theme: theme.clone(),
    };
    let mut cache = h.strip.0.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, s)) = cache.as_ref()
        && *k == key
    {
        return s.clone();
    }
    let s = lay_out_strip(windows, live_s, h, plot, theme, look);
    *cache = Some((key, s.clone()));
    s
}

/// The points of `ps` from time `from` on (they are in time order).
fn since(ps: &VecDeque<HistoryPoint>, from: f64) -> impl Iterator<Item = &HistoryPoint> {
    ps.range(ps.partition_point(|p| p.t < from)..)
}

/// `points` (NaN breaks between runs) thinned to what a stroke wider than a pixel shows:
/// within each pixel column of a run only its lowest and highest point, in time order, plus
/// each run's ends. The line still reaches every peak and dip and every column's whole
/// vertical extent, while hours of one-second points draw as a few points per column.
pub(super) fn decimate(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut out = Vec::with_capacity(points.len().min(4096));
    for run in points.split(|p| !p[0].is_finite() || !p[1].is_finite()) {
        if run.is_empty() {
            continue;
        }
        if out.last().is_some_and(|q: &[f32; 2]| q[0].is_finite()) {
            out.push([f32::NAN, f32::NAN]);
        }
        let last = run.len() - 1;
        let mut i = 0;
        while i < run.len() {
            let col = run[i][0].floor();
            let mut j = i;
            let (mut lo, mut hi) = (i, i);
            while j < run.len() && run[j][0].floor() == col {
                if run[j][1] < run[lo][1] {
                    lo = j;
                }
                if run[j][1] > run[hi][1] {
                    hi = j;
                }
                j += 1;
            }
            // Beyond the extremes only a run's own ends are needed.
            let first = if i == 0 { i } else { lo.min(hi) };
            let end = if j - 1 == last { j - 1 } else { lo.max(hi) };
            let keep = [first, lo.min(hi), lo.max(hi), end];
            let mut prev = usize::MAX;
            for k in keep {
                if k != prev {
                    out.push(run[k]);
                    prev = k;
                }
            }
            i = j;
        }
    }
    out
}

pub(super) fn lay_out_strip(
    windows: &[StripWindow],
    live_s: f64,
    h: &LeqHistory,
    plot: Rect,
    theme: &Theme,
    look: StripSpan,
) -> HistoryStrip {
    let step = f64::from(h.step());
    let (from, to, x, to_x): (f64, f64, Axis, Box<dyn Fn(f64) -> f64>) = match look.span {
        None => {
            let span = live_s;
            let now = h.newest().unwrap_or(0.0);
            let in_minutes = span > 180.0;
            let unit = if in_minutes { 60.0 } else { 1.0 };
            let xm = Mapping::new(
                Range::new(-span / unit, 0.0),
                Scale::Linear,
                plot.x,
                plot.right(),
            );
            let x = Axis {
                ticks: axis::linear_ticks(&xm, Steps::Decimal, 70.0, 12.0, |v, _| {
                    ago_label(v, in_minutes)
                }),
                mapping: xm,
                title: String::new(),
            };
            (now - span, now, x, Box::new(move |t| (t - now) / unit))
        }
        Some((from, to)) => {
            // Looking back: local clock time along the axis.
            let off = f64::from(look.utc_offset_s);
            let xm = Mapping::new(
                Range::new(from + off, to + off),
                Scale::Linear,
                plot.x,
                plot.right(),
            );
            let x = Axis {
                ticks: clock_ticks(&xm, 70.0),
                mapping: xm,
                title: String::new(),
            };
            (from, to, x, Box::new(move |t| t + off))
        }
    };
    // y from what is in view: values and limits, at least 20 dB, on 5 dB steps.
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for w in windows {
        if let Some(ps) = h.series_of(w.key) {
            for p in since(ps, from).take_while(|p| p.t <= to + step) {
                let v = f64::from(p.leq);
                if v.is_finite() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                if let Some(l) = p.limit.map(f64::from) {
                    lo = lo.min(l);
                    hi = hi.max(l);
                }
            }
        }
        if let Some(l) = w.limit {
            lo = lo.min(l);
            hi = hi.max(l);
        }
    }
    if !lo.is_finite() {
        (lo, hi) = (60.0, 100.0);
    }
    let mut ylo = (lo / 5.0).floor() * 5.0 - 5.0;
    let mut yhi = (hi / 5.0).ceil() * 5.0 + 5.0;
    if yhi - ylo < 20.0 {
        let mid = (ylo + yhi) / 2.0;
        ylo = (mid - 10.0).floor();
        yhi = ylo + 20.0;
    }
    // The axis reads absolute levels, so its title is their unit (`dB SPL`, `dBFS`), never
    // a bare dB, which is a difference. The windows' weightings may differ: their names
    // carry them.
    let unit = h.scale.map_or("", LevelScale::unit);
    let y = axis::linear_axis(Range::new(ylo, yhi), plot.bottom(), plot.y, unit);
    let lines = windows
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let color = theme.trace_color(i);
            let mut pts: Vec<[f32; 2]> = Vec::new();
            let mut over: Vec<Vec<[f32; 2]>> = Vec::new();
            let mut run: Vec<[f32; 2]> = Vec::new();
            let mut last_t: Option<f64> = None;
            let mut limits: Vec<[f32; 2]> = Vec::new();
            for p in h
                .series_of(w.key)
                .into_iter()
                .flat_map(|ps| since(ps, from - step))
                .take_while(|p| p.t <= to + 2.0 * step)
            {
                // More than two points' time without one: a break, not a line across.
                if last_t.is_some_and(|lt| p.t - lt > 2.5 * step)
                    && pts.last().is_some_and(|q| q[0].is_finite())
                {
                    pts.push([f32::NAN, f32::NAN]);
                    if run.len() > 1 {
                        over.push(std::mem::take(&mut run));
                    }
                    run.clear();
                }
                let x_of = |t: f64| x.mapping.to_px(to_x(t));
                let since = last_t.filter(|lt| p.t - lt <= 2.5 * step);
                step_limit(
                    &mut limits,
                    [x_of(since.unwrap_or(p.t)), x_of(p.t)],
                    p.limit.map(|l| y.mapping.to_px(f64::from(l))),
                );
                last_t = Some(p.t);
                let v = f64::from(p.leq);
                if !v.is_finite() {
                    if pts.last().is_some_and(|q| q[0].is_finite()) {
                        pts.push([f32::NAN, f32::NAN]);
                    }
                    if run.len() > 1 {
                        over.push(std::mem::take(&mut run));
                    }
                    run.clear();
                    continue;
                }
                let xy = [x_of(p.middle()), y.mapping.to_px(v)];
                pts.push(xy);
                if p.over {
                    run.push(xy);
                } else if !run.is_empty() {
                    // The run ends where the line comes back under.
                    run.push(xy);
                    if run.len() > 1 {
                        over.push(std::mem::take(&mut run));
                    }
                    run.clear();
                }
            }
            if run.len() == 1 {
                // A single over second still shows: a short tick back to its left.
                let p = run[0];
                run.insert(0, [p[0] - 2.0, p[1]]);
            }
            if run.len() > 1 {
                over.push(run);
            }
            while pts.last().is_some_and(|q| !q[0].is_finite()) {
                pts.pop();
            }
            HistoryLine {
                name: w.name.clone(),
                color,
                points: decimate(&pts),
                over: over.iter().map(|r| decimate(r)).collect(),
                limit_y: w.limit.map(|l| y.mapping.to_px(l)),
                limits,
            }
        })
        .collect();
    HistoryStrip {
        plot,
        from,
        to,
        x,
        y,
        lines,
    }
}

/// Continues the limit line of a window over a point's time, from `x[0]` to `x[1]`, at `y`
/// (`None`: no limit in force, the line breaks). A changed limit steps straight up or down;
/// an unchanged one lengthens the segment it is on.
fn step_limit(line: &mut Vec<[f32; 2]>, [from, to]: [f32; 2], y: Option<f32>) {
    let Some(y) = y else {
        if line.last().is_some_and(|q| q[0].is_finite()) {
            line.push([f32::NAN, f32::NAN]);
        }
        return;
    };
    match line.last_mut() {
        Some(q) if q[1] == y && q[0] >= from => q[0] = to,
        last => {
            // After lost time the line breaks, as the level's does.
            if last.is_some_and(|q| q[0].is_finite() && q[0] < from) {
                line.push([f32::NAN, f32::NAN]);
            }
            line.extend([[from, y], [to, y]]);
        }
    }
}

/// Which time a history strip shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StripSpan {
    /// From and to, daemon wall clock s; `None`: live, the newest [`history_span`]
    /// following each new second.
    pub span: Option<(f64, f64)>,
    /// Local time's offset from UTC, s: the clock labels of a span looked back at.
    pub utc_offset_s: i32,
}

/// Local `HH:MM` (`HH:MM:SS` with `seconds`) of local seconds `v`.
fn hms(v: f64, seconds: bool) -> String {
    let s = v.floor().rem_euclid(86_400.0) as u64;
    if seconds {
        format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 3600, (s % 3600) / 60)
    }
}

/// Clock ticks along `m` (local seconds): the finest of whole seconds, minutes and hours
/// that leaves `min_label_px` between labels, labelled `14:30` (`14:30:15` under a minute).
fn clock_ticks(m: &Mapping, min_label_px: f32) -> Vec<axis::Tick> {
    const STEPS: [f64; 17] = [
        1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0,
        10_800.0, 21_600.0, 43_200.0,
    ];
    let span = m.range.span().abs().max(1e-9);
    let px_per_s = m.len_px() / span as f32;
    let step = STEPS
        .iter()
        .copied()
        .find(|s| *s as f32 * px_per_s >= min_label_px)
        .unwrap_or(86_400.0);
    let mut out = Vec::new();
    let mut v = (m.range.lo / step).ceil() * step;
    while v <= m.range.hi + 1e-6 {
        out.push(axis::Tick {
            value: v,
            pos: m.to_px(v),
            kind: axis::TickKind::Major,
            label: Some(hms(v, step < 60.0)),
        });
        v += step;
    }
    out
}

/// What the caption of a strip looking back says: `history · 14:02–15:10 · Home: live`
/// (`loading` while its span is fetched).
pub fn history_caption(
    from: f64,
    to: f64,
    utc_offset_s: i32,
    live_key: Option<&str>,
    loading: bool,
) -> String {
    let off = f64::from(utc_offset_s);
    let fine = to - from < 600.0;
    let mut s = format!(
        "history · {}–{}",
        hms(from + off, fine),
        hms(to + off, fine)
    );
    if loading {
        s.push_str(" · loading");
    }
    if let Some(k) = live_key {
        s.push_str(&format!(" · {k}: live"));
    }
    s
}

/// What a strip says over what is missing of it, when the log could not be read: without
/// it the gap reads as nothing logged.
pub fn history_unread(why: &str) -> String {
    format!("history could not be read from the log: {why}")
}

/// One window's line of a strip's cursor readout.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadoutRow {
    /// Its index in the configuration (its colour).
    pub window: usize,
    /// `LAeq 15 min  97.3 dB SPL · limit 99.0 dB SPL · over`: the window's name, then its
    /// level in the meter's unit as the columns say it (the name carries the weighting).
    pub text: String,
    pub over: bool,
}

/// The cursor readout of a strip at daemon wall time `t`: the local time (of the bucket,
/// with points of more than a second), and per window its Leq there with its limit and
/// whether it was over. `None` with no point near `t`.
#[derive(Clone, Debug, PartialEq)]
pub struct StripReadout {
    /// `14:32:05`, or `14:31:30–14:32:00 · highest` for a bucket.
    pub time: String,
    pub rows: Vec<ReadoutRow>,
}

/// The readout at `t` (s) of history `h` drawn for `cfg`: each window's point nearest `t`
/// within a point's time. `judged`: the limits are in force (a calibrated meter).
pub fn strip_readout(
    cfg: &LeqConfig,
    h: &LeqHistory,
    judged: bool,
    t: f64,
    utc_offset_s: i32,
) -> Option<StripReadout> {
    readout_of(&leq_windows(cfg, judged), h, t, utc_offset_s)
}

/// [`strip_readout`] of `windows`.
pub(crate) fn readout_of(
    windows: &[StripWindow],
    h: &LeqHistory,
    t: f64,
    utc_offset_s: i32,
) -> Option<StripReadout> {
    let step = f64::from(h.step());
    let scale = h.scale?;
    let mut at = None;
    let mut rows = Vec::new();
    for (i, w) in windows.iter().enumerate() {
        let Some(ps) = h.series_of(w.key) else {
            continue;
        };
        // A point stands for the time up to it: the first at or after `t`.
        let k = ps.partition_point(|p| p.t < t);
        let Some(p) = ps.get(k).filter(|p| p.t - t < step + 0.5) else {
            continue;
        };
        at.get_or_insert((p.t - p.length_s, p.t));
        let v = f64::from(p.leq);
        let mut value = format::scaled_level(v, scale);
        if let Some(l) = p.limit.map(f64::from).or(w.limit) {
            value.push_str(&format!(" · limit {}", format::spl(l)));
            if p.over {
                value.push_str(" · over");
            }
        }
        let text = crate::readout::row(&[w.name.clone(), value]);
        rows.push(ReadoutRow {
            window: i,
            text,
            over: p.over,
        });
    }
    let (start, end) = at?;
    let local = |t: f64| hms(t + f64::from(utc_offset_s), true);
    let time = if step > 1.0 {
        format!("{}–{} · highest", local(start), local(end))
    } else {
        local(start)
    };
    Some(StripReadout { time, rows })
}

/// How the Leq view's history strip looks: live or back at a span, with what it draws
/// then, its cursor and the cursor values' plate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LeqStripView<'a> {
    pub span: StripSpan,
    /// The points of a span looked back at, fetched from the log; `None`: the history
    /// received (it covers the span, or nothing better arrived yet).
    pub points: Option<&'a LeqHistory>,
    /// A fetch of the span is under way.
    pub loading: bool,
    /// Why what is missing of the history could not be read from the log.
    pub unread: Option<String>,
    /// The cursor, where a click put it: daemon wall clock s.
    pub cursor: Option<f64>,
    /// Where the operator put the cursor values' plate, and the pointer on it.
    pub plate: crate::plate::PlatePlace,
    pub plate_hover: Option<crate::plate::PlateHover>,
    /// The key that returns the strip to live (`Home`).
    pub live_key: Option<String>,
}
