//! The Leq history strip looked back at: per SPL pane, a span of the meter's log that the
//! mouse and the navigation keys move (the wheel zooms time about the pointer, a drag pans,
//! I / O zoom, ← / → pan, Home returns to live), the spans of each meter's log fetched at
//! the strip's resolution (`spl.history_get` with a range), and each strip's cursor: a
//! time a click or the cursor keys put it at, as on every plot. The strip under the band
//! meter's bars is the same strip over one of its windows ([`super::band`]). The values are the
//! daemon's: this only picks which span to ask for and where the cursor reads it.

use crate::state::*;
use ac2_proto::model::{BandWindowId, HistorySpan, SplHistory};
use ac2_proto::units::WallNs;
use ac2_scene::leq::{LeqHistory, LeqStripView, StripSpan};

/// Shortest span a strip shows, s.
pub const STRIP_MIN_S: f64 = 30.0;
/// Fetched spans kept per meter: a few zoom levels to go back to without asking again.
const SPANS_KEPT: usize = 4;
/// Seconds per point a fetch asks for: steps the clock's minutes and hours divide into, so
/// buckets stay put as the strip pans.
const STEPS: [u32; 16] = [
    1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 14_400, 28_800,
];
/// Widest strip a fetch's resolution follows, px: the view at its step stays well within
/// a reply's [`SplHistory::MAX_POINTS`], leaving room for a span either side.
const RESOLUTION_PX: f32 = 1200.0;

/// What a strip draws the history of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StripSource {
    pub meas: MeasId,
    /// The window of its band meter; `None`: its Leq windows.
    pub band: Option<BandWindowId>,
}

impl StripSource {
    pub fn leq(meas: MeasId) -> Self {
        Self { meas, band: None }
    }
}

/// A span of a meter's log fetched at a resolution.
#[derive(Clone, Debug)]
pub struct LeqSpan {
    /// The band window it is of; `None`: the Leq windows.
    pub band: Option<BandWindowId>,
    /// Daemon wall clock, s.
    pub from: f64,
    pub to: f64,
    /// Seconds per point.
    pub step: u32,
    pub points: LeqHistory,
}

impl LeqSpan {
    /// Whether it holds `[from, to]` (each end within a point's time).
    fn covers(&self, from: f64, to: f64) -> bool {
        let slack = f64::from(self.step);
        self.from <= from + slack && self.to >= to - slack
    }
}

/// A fetch under way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SpanAsk {
    pub(super) of: StripSource,
    from: f64,
    to: f64,
    step: u32,
    ask: u64,
}

impl SpanAsk {
    /// Whether its answer draws `[from, to]` of `of` at `step` or finer.
    pub(super) fn serves(&self, of: StripSource, (from, to, step): (f64, f64, u32)) -> bool {
        let slack = f64::from(self.step);
        self.of == of && self.step <= step && self.from <= from + slack && self.to >= to - slack
    }
}

/// The mouse on an SPL pane's history strip. `shown` is the span the strip was drawn with
/// (daemon wall clock, s) and `width_px` its plot's width: the reducer moves from what the
/// operator saw, at what the screen resolves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StripMsg {
    /// Wheel: time zooms by `factor` (> 1 in) about `about` (s).
    Zoom {
        shown: (f64, f64),
        about: f64,
        factor: f64,
        width_px: f32,
    },
    /// Drag: the span moves by `by` s (positive: later).
    Pan {
        shown: (f64, f64),
        by: f64,
        width_px: f32,
    },
    /// Click: the cursor goes to a time (s).
    Cursor(f64),
    /// Click on a band's bar: its strip shows that window; again, the worst band.
    Band(BandWindowId),
}

/// The commands that move a strip when its pane is focused.
pub(in crate::state) fn is_strip_nav(c: CommandId) -> bool {
    use CommandId as C;
    matches!(
        c,
        C::ZoomIn
            | C::ZoomOut
            | C::PanLeft
            | C::PanRight
            | C::ResetView
            | C::ToggleCursor
            | C::CursorLeft
            | C::CursorRight
    )
}

/// The largest step of [`STEPS`] at or under `raw` s a point (at least 1 s).
fn step_for(raw: f64) -> u32 {
    STEPS
        .iter()
        .copied()
        .take_while(|s| f64::from(*s) <= raw)
        .last()
        .unwrap_or(1)
}

/// The strip a zoom or pan moves: pane `pane`'s, of `of`, `live_s` long while live,
/// `width_px` wide (0 or less: the width last seen).
#[derive(Clone, Copy)]
struct StripTarget {
    pane: PaneId,
    of: StripSource,
    live_s: f64,
    width_px: f32,
}

impl AppState {
    /// What pane `pane`'s strip draws the history of, and its length while live, s.
    pub(crate) fn strip_source(&self, pane: PaneId) -> Option<(StripSource, f64)> {
        if self.pane_modes(pane).spl == SplMode::Bands {
            return self.band_strip_source(pane);
        }
        let id = crate::scenes::leq_meter(self, pane)?;
        self.measurements()
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| match &m.config.kind {
                MeasKind::Spl { config } => Some((
                    StripSource::leq(id),
                    ac2_scene::leq::history_span(&config.leq),
                )),
                _ => None,
            })
    }

    /// What was received live of `of`, over what was rebuilt from its log.
    fn strip_live(&self, of: StripSource) -> Option<&LeqHistory> {
        match of.band {
            None => self.rig.leq.history.get(&of.meas).map(|(_, h)| h),
            Some(id) => self.rig.leq.band(of.meas, id).map(|b| &b.points),
        }
    }

    /// The span a live strip of `of` shows: `live_s` up to the newest second received.
    fn strip_live_span(&self, of: StripSource, live_s: f64) -> Option<(f64, f64)> {
        let newest = self.strip_live(of)?.newest()?;
        Some((newest - live_s, newest))
    }

    /// What pane `pane`'s strip draws, its length while live and the span it shows.
    pub(crate) fn strip_shown(&self, pane: PaneId) -> Option<(StripSource, f64, (f64, f64))> {
        let (of, live_s) = self.strip_source(pane)?;
        let span = match self.leq_panes.strips.get(&pane) {
            Some(s) => *s,
            None => self.strip_live_span(of, live_s)?,
        };
        Some((of, live_s, span))
    }

    /// The whole log `of` is computed from: its oldest kept second's start to its newest's
    /// end (of the Leq windows the `leq` frame's run), else what was received.
    fn log_extent(&self, of: StripSource) -> Option<(f64, f64)> {
        let h = self.strip_live(of);
        match of.band {
            None => {
                if let Some(r) = self.leq_run(of.meas) {
                    return Some((r.started_at.0 as f64 / 1e9, r.until.0 as f64 / 1e9));
                }
            }
            Some(id) => {
                if let Some(l) = self.rig.leq.band(of.meas, id).and_then(|b| b.log) {
                    let newest = h.and_then(LeqHistory::newest).unwrap_or(l.until);
                    return Some((l.from, l.until.max(newest)));
                }
            }
        }
        let h = h?;
        Some((h.oldest()?, h.newest()?))
    }

    /// The focused pane, when it shows a history strip with something in it.
    pub(in crate::state) fn leq_strip_target(&self) -> Option<PaneId> {
        let pane = self.layout.focus;
        self.leq_strip_on(pane).then_some(pane)
    }

    /// Whether pane `pane` draws a Leq history strip.
    pub(in crate::state) fn leq_strip_on(&self, pane: PaneId) -> bool {
        self.layout.kind(pane) == PaneKind::Spl
            && self.pane_modes(pane).leq.history
            && matches!(
                self.pane_modes(pane).spl,
                SplMode::Leq | SplMode::MeterLeq | SplMode::Bands
            )
            && self.strip_shown(pane).is_some()
    }

    /// A navigation key ([`is_strip_nav`]) on the focused pane's strip.
    pub(in crate::state) fn leq_strip_key(
        &mut self,
        pane: PaneId,
        c: CommandId,
        out: &mut Vec<Request>,
    ) {
        use CommandId as C;
        let Some((of, live_s, (from, to))) = self.strip_shown(pane) else {
            return;
        };
        let span = to - from;
        let px = self.leq_panes.strip_px;
        match c {
            C::ZoomIn | C::ZoomOut => {
                // About the cursor while it is on the strip, else the middle.
                let about = self
                    .leq_panes
                    .cursors
                    .get(&pane)
                    .copied()
                    .filter(|t| *t > from && *t < to)
                    .unwrap_or((from + to) / 2.0);
                let f = if c == C::ZoomIn {
                    ZOOM_FACTOR
                } else {
                    1.0 / ZOOM_FACTOR
                };
                self.zoom_strip(
                    StripTarget {
                        pane,
                        of,
                        live_s,
                        width_px: px,
                    },
                    (from, to),
                    about,
                    f,
                    out,
                );
            }
            C::PanLeft => self.move_strip(
                StripTarget {
                    pane,
                    of,
                    live_s,
                    width_px: px,
                },
                from - span / 10.0,
                to - span / 10.0,
                out,
            ),
            C::PanRight => self.move_strip(
                StripTarget {
                    pane,
                    of,
                    live_s,
                    width_px: px,
                },
                from + span / 10.0,
                to + span / 10.0,
                out,
            ),
            C::ResetView if self.leq_panes.strips.remove(&pane).is_some() => {
                self.toast(match of.band {
                    None => "Leq history: live",
                    Some(_) => "Band history: live",
                });
            }
            C::ToggleCursor => match self.leq_panes.cursors.remove(&pane) {
                Some(_) => {}
                None => {
                    self.leq_panes.cursors.insert(pane, (from + to) / 2.0);
                }
            },
            C::CursorLeft | C::CursorRight => {
                // A hundredth of the span shown, on the steps the log's points come in: a
                // press moves the readout to other points at any zoom.
                let step = f64::from(step_for(span / 100.0));
                let k = if c == C::CursorLeft { -1.0 } else { 1.0 };
                let at = self
                    .leq_panes
                    .cursors
                    .get(&pane)
                    .map_or((from + to) / 2.0, |t| t + k * step);
                self.leq_panes.cursors.insert(pane, at.clamp(from, to));
            }
            _ => {}
        }
    }

    /// The mouse on pane `pane`'s strip.
    pub(in crate::state) fn leq_strip_msg(
        &mut self,
        pane: PaneId,
        m: StripMsg,
        out: &mut Vec<Request>,
    ) {
        match m {
            StripMsg::Band(id) => self.pick_band(pane, id),
            StripMsg::Cursor(t) => {
                if t.is_finite() {
                    self.leq_panes.cursors.insert(pane, t);
                }
            }
            StripMsg::Zoom {
                shown,
                about,
                factor,
                width_px,
            } => {
                if let Some((of, live_s)) = self.strip_source(pane) {
                    self.zoom_strip(
                        StripTarget {
                            pane,
                            of,
                            live_s,
                            width_px,
                        },
                        shown,
                        about,
                        factor,
                        out,
                    );
                }
            }
            StripMsg::Pan {
                shown,
                by,
                width_px,
            } => {
                if let Some((of, live_s)) = self.strip_source(pane) {
                    self.move_strip(
                        StripTarget {
                            pane,
                            of,
                            live_s,
                            width_px,
                        },
                        shown.0 + by,
                        shown.1 + by,
                        out,
                    );
                }
            }
        }
    }

    fn zoom_strip(
        &mut self,
        t: StripTarget,
        (from, to): (f64, f64),
        about: f64,
        factor: f64,
        out: &mut Vec<Request>,
    ) {
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        let about = about.clamp(from, to);
        let span = ((to - from) / factor).max(STRIP_MIN_S);
        let k = (about - from) / (to - from).max(1e-9);
        let from = about - k * span;
        self.move_strip(t, from, from + span, out);
    }

    /// Pane `pane`'s strip looks at `[from, to]`, kept within the log (a span no wider
    /// than the log or the live span, none of it after the newest second) and at least
    /// [`STRIP_MIN_S`]; then the span is fetched if what is held does not cover it.
    fn move_strip(&mut self, t: StripTarget, from: f64, to: f64, out: &mut Vec<Request>) {
        let StripTarget {
            pane,
            of,
            live_s,
            width_px,
        } = t;
        if !(from.is_finite() && to.is_finite()) {
            return;
        }
        let Some((lo, hi)) = self.log_extent(of) else {
            return;
        };
        let widest = (hi - lo).max(live_s);
        let span = (to - from).clamp(STRIP_MIN_S, widest * 1.05);
        // A little room before the log's first second shows where it starts.
        let to = to.min(hi).max(lo - 0.05 * span + span);
        self.leq_panes.strips.insert(pane, (to - span, to));
        if width_px > 1.0 {
            self.leq_panes.strip_px = width_px;
        }
        self.want_span(pane, of, out);
    }

    /// The step pane `pane`'s strip wants: about a point per pixel, on [`STEPS`].
    fn strip_step(&self, from: f64, to: f64) -> u32 {
        let px = f64::from(self.leq_panes.strip_px.clamp(100.0, RESOLUTION_PX));
        step_for((to - from) / px)
    }

    /// What pane `pane`'s strip looking back needs of `of`'s log, held: the span
    /// within the log, by the seconds received (a point a second, the newest hours) or by
    /// a span fetched at least as finely as the strip resolves.
    pub(super) fn strip_need(&self, pane: PaneId, of: StripSource) -> Option<(f64, f64, u32)> {
        let (from, to) = *self.leq_panes.strips.get(&pane)?;
        let (lo, hi) = self.log_extent(of)?;
        let (from, to) = (from.max(lo), to.min(hi));
        if to <= from {
            return None;
        }
        Some((from, to, self.strip_step(from, to)))
    }

    /// The fetched span that draws `[from, to]` at `step` or finer, the finest first.
    fn covering_span(&self, of: StripSource, from: f64, to: f64, step: u32) -> Option<&LeqSpan> {
        self.rig
            .leq
            .spans
            .get(&of.meas)?
            .iter()
            .filter(|s| s.band == of.band && s.step <= step && s.covers(from, to))
            .min_by_key(|s| s.step)
    }

    /// Whether the seconds received hold `[from, ...]` of `of`.
    fn live_covers(&self, of: StripSource, from: f64) -> bool {
        self.strip_live(of)
            .and_then(LeqHistory::oldest)
            .is_some_and(|o| o <= from + 1.0)
    }

    /// Asks for the span pane `pane`'s strip shows, at its resolution, with a span either
    /// side for panning, unless it is held or already asked for.
    pub(super) fn want_span(&mut self, pane: PaneId, of: StripSource, out: &mut Vec<Request>) {
        let Some((from, to, step)) = self.strip_need(pane, of) else {
            return;
        };
        if self.live_covers(of, from) || self.covering_span(of, from, to, step).is_some() {
            return;
        }
        if let Some(p) = self.rig.leq.span_pending
            && p.serves(of, (from, to, step))
        {
            return;
        }
        let Some((lo, hi)) = self.log_extent(of) else {
            return;
        };
        // The log is asked by second index, which keeps to the wall clock's distance
        // within a run and across a known gap: counted back from the newest index named.
        let Some((last, until)) = self.rig.leq.index_at(of) else {
            return;
        };
        let index = |t: f64| (last as f64 - (until - t)).max(0.0);
        let s = f64::from(step);
        let room = (f64::from(SplHistory::MAX_POINTS - 2) * s - (to - from)).max(0.0) / 2.0;
        let margin = (to - from).min(room);
        let a = ((from - margin).max(lo - s) / s).floor() * s;
        let b = ((to + margin).min(hi + s) / s).ceil() * s;
        self.rig.leq.span_ask += 1;
        let ask = self.rig.leq.span_ask;
        self.rig.leq.span_pending = Some(SpanAsk {
            of,
            from: a,
            to: b,
            step,
            ask,
        });
        let (from, to) = (index(a).floor() as u64, index(b).ceil() as u64);
        out.push(match of.band {
            None => Request::LeqSpan {
                meas: of.meas,
                from,
                to,
                step_s: step,
                ask,
            },
            Some(window) => Request::BandHistory {
                meas: of.meas,
                window,
                span: HistorySpan::Range {
                    from,
                    to,
                    step_s: step,
                },
                ask,
            },
        });
    }

    /// A span fetched: kept (the oldest beyond [`SPANS_KEPT`] dropped); an error is said.
    pub(in crate::state) fn leq_span_fetched(
        &mut self,
        meas: MeasId,
        ask: u64,
        result: Result<Box<SplHistory>, String>,
    ) {
        let asked = self.span_answered(ask);
        match result {
            Ok(h) => {
                self.rig.leq.note_index(meas, &h);
                if let Some(a) = asked {
                    self.rig.leq.read(a.of, true);
                    self.keep_span(a, h.step_s, LeqHistory::from_span(&h));
                }
            }
            Err(e) => {
                let of = asked.map(|a| a.of);
                let now = self.now_s;
                if of.is_some_and(|of| self.rig.leq.read_failed(of, asked, &e, now)) {
                    self.fault(format!("Leq history: {e}"));
                }
            }
        }
    }

    /// The fetch under way, when `ask` is its number: it is answered.
    pub(super) fn span_answered(&mut self, ask: u64) -> Option<SpanAsk> {
        self.rig.leq.span_pending.take_if(|p| p.ask == ask)
    }

    /// Keeps a span fetched, the oldest of its strip beyond [`SPANS_KEPT`] dropped.
    pub(super) fn keep_span(&mut self, a: SpanAsk, step_s: u32, points: LeqHistory) {
        let spans = self.rig.leq.spans.entry(a.of.meas).or_default();
        spans.push(LeqSpan {
            band: a.of.band,
            from: a.from,
            to: a.to,
            step: step_s.max(1),
            points,
        });
        let mut over = spans
            .iter()
            .filter(|s| s.band == a.of.band)
            .count()
            .saturating_sub(SPANS_KEPT);
        spans.retain(|s| {
            let drop = over > 0 && s.band == a.of.band;
            over -= usize::from(drop);
            !drop
        });
    }

    /// The strips on the active rig's meter `meas` that `gone` is about go back to live,
    /// their cursors with them: a cursor is a time in the log they looked at.
    pub(in crate::state) fn forget_leq_strips(&mut self, meas: MeasId, gone: SpansGone) {
        let panes: Vec<PaneId> = self
            .leq_panes
            .strips
            .keys()
            .chain(self.leq_panes.cursors.keys())
            .copied()
            .filter(|p| {
                let bands = self.pane_modes(*p).spl == SplMode::Bands;
                let of = |m: Option<MeasId>| m == Some(meas);
                match gone {
                    SpansGone::Log => {
                        of(crate::scenes::leq_meter(self, *p))
                            || of(crate::scenes::band_meter(self, *p))
                    }
                    SpansGone::Leq => !bands && of(crate::scenes::leq_meter(self, *p)),
                    SpansGone::Bands => bands && of(crate::scenes::band_meter(self, *p)),
                }
            })
            .collect();
        for p in panes {
            self.leq_panes.strips.remove(&p);
            self.leq_panes.cursors.remove(&p);
        }
    }

    /// How pane `pane`'s strip of `of` is drawn: live or the span it looks at, the
    /// points that cover it, its cursor and the cursor values' plate. `live_key` names the key back to live.
    pub(crate) fn strip_view(
        &self,
        pane: PaneId,
        of: StripSource,
        live_key: Option<String>,
    ) -> LeqStripView<'_> {
        let offset = |t: f64| self.local_zone.offset_s(WallNs((t.max(0.0) * 1e9) as u64));
        let cursor = self.leq_panes.cursors.get(&pane).copied();
        let plate = self
            .layout
            .view(pane)
            .map(|v| v.plates.readout)
            .unwrap_or_default();
        let plate_hover = self
            .pane_local
            .plate_hover
            .filter(|(p, _)| *p == pane)
            .map(|(_, h)| h);
        let Some(&(from, to)) = self.leq_panes.strips.get(&pane) else {
            let newest = self.strip_live(of).and_then(LeqHistory::newest);
            return LeqStripView {
                span: StripSpan {
                    span: None,
                    utc_offset_s: offset(newest.unwrap_or(0.0)),
                },
                unread: self.rig.leq.rebuild_unread(of).map(str::to_owned),
                cursor,
                plate,
                plate_hover,
                ..LeqStripView::default()
            };
        };
        let span = StripSpan {
            span: Some((from, to)),
            utc_offset_s: offset((from + to) / 2.0),
        };
        let need = self.strip_need(pane, of);
        let (points, loading) = match need {
            Some((a, _, _)) if self.live_covers(of, a) => (None, false),
            Some((a, b, step)) => match self.covering_span(of, a, b, step) {
                Some(s) => (Some(&s.points), false),
                None => {
                    // Meanwhile the newest span fetched that reaches into it, if any.
                    let near = self.rig.leq.spans.get(&of.meas).and_then(|v| {
                        v.iter()
                            .rev()
                            .find(|s| s.band == of.band && s.from < b && s.to > a)
                    });
                    (near.map(|s| &s.points), self.rig.leq.span_pending.is_some())
                }
            },
            None => (None, false),
        };
        let held = need.is_some_and(|(a, b, step)| {
            self.live_covers(of, a) || self.covering_span(of, a, b, step).is_some()
        });
        let leq = &self.rig.leq;
        let unread = (!held)
            .then(|| {
                need.and_then(|n| leq.span_unread(of, n))
                    .or_else(|| leq.rebuild_unread(of))
            })
            .flatten();
        LeqStripView {
            span,
            points,
            loading,
            unread: unread.map(str::to_owned),
            cursor,
            plate,
            plate_hover,
            live_key,
        }
    }
}

/// Which fetched spans of a meter are no longer of what it logs or computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) enum SpansGone {
    /// A new log, or one not yet asked about: all.
    Log,
    /// Its Leq windows changed.
    Leq,
    /// Its band meter changed.
    Bands,
}

impl SpansGone {
    fn takes(self, band: Option<BandWindowId>) -> bool {
        match self {
            Self::Log => true,
            Self::Leq => band.is_none(),
            Self::Bands => band.is_some(),
        }
    }
}

impl RigState {
    /// Forgets meter `meas`'s fetched spans that `gone` is about.
    pub(in crate::state) fn forget_leq_spans(&mut self, meas: MeasId, gone: SpansGone) {
        if let Some(v) = self.leq.spans.get_mut(&meas) {
            v.retain(|s| !gone.takes(s.band));
            if v.is_empty() {
                self.leq.spans.remove(&meas);
            }
        }
        if gone.takes(None) {
            self.leq.index_at.remove(&meas);
        }
        let hit = |p: &mut SpanAsk| p.of.meas == meas && gone.takes(p.of.band);
        self.leq.span_pending.take_if(hit);
        let hit = |of: StripSource| of.meas == meas && gone.takes(of.band);
        self.leq.unread.retain(|u| !hit(u.of()));
    }
}
