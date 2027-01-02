//! The history strip under the band meter's bars: which of its windows it shows (the one a
//! click on its bar picked, else the worst), and that window over time — rebuilt by the
//! daemon from the band log (`spl.band_history_get`) and continued by the `band_leq` frames.
//! Looking back over it is the Leq strip's ([`super::strip`]).

use super::strip::StripSource;
use crate::state::*;
use ac2_proto::model::{BandWindowId, HistorySpan, SplBandHistory};
use ac2_scene::band_leq::{BandLeqText, ShownBand, shown_band};
use ac2_scene::leq::{HISTORY_S, LeqHistory};

/// One window of a band meter over time.
#[derive(Clone, Debug)]
pub(crate) struct BandHistory {
    pub(crate) meas: MeasId,
    pub(crate) window: BandWindowId,
    /// The frames received (with the last one folded in) over what was rebuilt.
    pub(crate) points: LeqHistory,
    folded: Option<FoldedAt>,
    /// The rebuild asked for (`None`: to be asked, once a strip shows it).
    pub(super) ask: Option<u64>,
    /// The band log as the newest reply named it.
    pub(super) log: Option<BandLogAt>,
}

/// Where a band log lies: a span looked at by time is asked for by index.
#[derive(Clone, Copy, Debug)]
pub(super) struct BandLogAt {
    /// Its oldest kept second's start and newest's end (daemon wall clock, s).
    pub(super) from: f64,
    pub(super) until: f64,
    /// The newest second's index.
    last: u64,
}

/// The window a pane's strip shows when it is not the worst of the moment.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct BandShown {
    /// Picked by the operator.
    pick: Option<BandWindowId>,
    /// The worst when looking back began: the past stays that of one band.
    held: Option<BandWindowId>,
}

impl LeqUi {
    /// Window `id` of meter `meas` over time, once a strip showed it.
    pub(crate) fn band(&self, meas: MeasId, id: BandWindowId) -> Option<&BandHistory> {
        self.bands.iter().find(|b| b.meas == meas && b.window == id)
    }

    fn band_mut(&mut self, meas: MeasId, id: BandWindowId) -> Option<&mut BandHistory> {
        self.bands
            .iter_mut()
            .find(|b| b.meas == meas && b.window == id)
    }

    /// Window `id` of meter `meas` is asked for again when a strip next shows it.
    pub(super) fn ask_band_again(&mut self, meas: MeasId, id: BandWindowId) {
        if let Some(b) = self.band_mut(meas, id) {
            b.ask = None;
        }
    }

    /// The newest second index of the log `of` is computed from, with that second's end.
    pub(super) fn index_at(&self, of: StripSource) -> Option<(u64, f64)> {
        match of.band {
            None => self.index_at.get(&of.meas).copied(),
            Some(id) => self
                .band(of.meas, id)
                .and_then(|b| b.log)
                .map(|l| (l.last, l.until)),
        }
    }
}

impl AppState {
    /// The band window pane `pane`'s strip shows of a meter reading `text`.
    pub(crate) fn band_shown(&self, pane: PaneId, text: &BandLeqText) -> Option<ShownBand> {
        let b = self.leq_panes.bands.get(&pane).copied().unwrap_or_default();
        shown_band(text, b.pick, b.held)
    }

    /// [`AppState::strip_source`] of a pane on the band view.
    pub(super) fn band_strip_source(&self, pane: PaneId) -> Option<(StripSource, f64)> {
        let (meas, cfg, text) = crate::scenes::band_text(self, pane)?;
        let shown = self.band_shown(pane, &text)?;
        Some((
            StripSource {
                meas,
                band: Some(shown.id),
            },
            ac2_scene::leq::band_history_span(cfg),
        ))
    }

    /// A click on a band's bar: the strip shows it until it is clicked again.
    pub(super) fn pick_band(&mut self, pane: PaneId, id: BandWindowId) {
        let b = self.leq_panes.bands.entry(pane).or_default();
        *b = BandShown {
            pick: (b.pick != Some(id)).then_some(id),
            held: None,
        };
    }

    /// Asks for the history of each band window a strip on screen shows and that is not
    /// held yet: rebuilt over the span kept while live, and the span looked back at.
    pub(in crate::state) fn want_band_history(&mut self, out: &mut Vec<Request>) {
        if self.rig.daemon().is_none() {
            return;
        }
        for pane in self.own_visible_panes() {
            let m = self.pane_modes(pane);
            if self.layout.kind(pane) != PaneKind::Spl || m.spl != SplMode::Bands || !m.leq.history
            {
                continue;
            }
            let back = self.leq_panes.strips.contains_key(&pane);
            if !back && let Some(b) = self.leq_panes.bands.get_mut(&pane) {
                b.held = None;
            }
            let Some((of, _)) = self.band_strip_source(pane) else {
                continue;
            };
            let Some(id) = of.band else {
                continue;
            };
            if back {
                let b = self.leq_panes.bands.entry(pane).or_default();
                if b.pick.is_none() {
                    b.held = Some(id);
                }
            }
            self.want_band(of.meas, id, out);
            // One fetch at a time, and none that did not come: that has its own time.
            if back
                && self.rig.leq.span_pending.is_none()
                && let Some(need) = self.strip_need(pane, of)
                && self.rig.leq.span_unread(of, need).is_none()
            {
                self.want_span(pane, of, out);
            }
        }
    }

    fn want_band(&mut self, meas: MeasId, id: BandWindowId, out: &mut Vec<Request>) {
        let leq = &mut self.rig.leq;
        if leq.band(meas, id).is_none() {
            leq.bands.push(BandHistory {
                meas,
                window: id,
                points: LeqHistory::default(),
                folded: None,
                ask: None,
                log: None,
            });
        }
        leq.span_ask += 1;
        let ask = leq.span_ask;
        let Some(b) = leq.band_mut(meas, id).filter(|b| b.ask.is_none()) else {
            return;
        };
        b.ask = Some(ask);
        out.push(Request::BandHistory {
            meas,
            window: id,
            span: HistorySpan::Newest {
                seconds: HISTORY_S as u32,
            },
            ask,
        });
    }

    /// A band window's history as the daemon computed it: the rebuild under what was
    /// received, or a span looked back at. An answer to an earlier request is dropped.
    pub(in crate::state) fn band_history_fetched(
        &mut self,
        meas: MeasId,
        id: BandWindowId,
        ask: u64,
        result: Result<Box<SplBandHistory>, String>,
    ) {
        let span = self.span_answered(ask);
        let rebuild = self
            .rig
            .leq
            .band(meas, id)
            .is_some_and(|b| b.ask == Some(ask));
        if span.is_none() && !rebuild {
            return;
        }
        let of = StripSource {
            meas,
            band: Some(id),
        };
        let h = match result {
            Ok(h) => h,
            Err(e) => {
                if !self.rig.leq.read_failed(of, span, &e, self.now_s) {
                    return;
                }
                let name = self
                    .meas(meas)
                    .map(|m| m.config.name.clone())
                    .unwrap_or_default();
                self.fault(format!("{name}: band history from the log: {e}"));
                return;
            }
        };
        let Some(i) = h.windows.iter().position(|w| *w == id) else {
            return;
        };
        self.rig.leq.read(of, span.is_some());
        if let Some(b) = self.rig.leq.band_mut(meas, id) {
            if let (Some(from), Some(until), Some(last)) = (h.log_start, h.log_until, h.last_second)
            {
                b.log = Some(BandLogAt {
                    from: from.0 as f64 / 1e9,
                    until: until.0 as f64 / 1e9,
                    last,
                });
            }
            if rebuild {
                b.points.backfill_band(&h, i);
            }
        }
        if let Some(a) = span {
            self.keep_span(a, h.step_s, LeqHistory::from_band_span(&h, i));
        }
    }
}

impl RigState {
    /// Folds the newest `band_leq` frame of each meter into the windows kept of it.
    pub(super) fn fold_bands(&mut self, d: &DataSnapshot) {
        for tf in d.latest.frames.values() {
            let ac2_proto::FrameData::BandLeq(f) = &tf.frame.data else {
                continue;
            };
            let t = tf.frame.stamp.capture_wall_ns.0 as f64 / 1e9;
            for b in self.leq.bands.iter_mut().filter(|b| b.meas == f.meas) {
                if FoldedAt::next(b.folded, &tf.frame) == NextFrame::Seen {
                    continue;
                }
                b.folded = Some(FoldedAt::of(&tf.frame));
                let id = b.window;
                if let Some(k) = f.meta.windows.iter().position(|w| {
                    (w.band, w.duration, w.weighting) == (id.band, id.duration, id.weighting)
                }) {
                    b.points.push_band(f, k, t);
                }
            }
        }
    }
}
