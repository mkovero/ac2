//! Which measurement streams the link receives and how often it hands new frames over:
//! what the visible panes draw and what the reducer folds, at the rate they can show.
//!
//! Every stream costs the daemon a send, the link a decode and the UI a redraw; some cost
//! the daemon work of their own (an IR is derived only while someone subscribes to it). So
//! the app subscribes per topic, following the layout, the panes' measurements and the
//! daemon's measurement list.

use std::collections::HashSet;
use std::time::Duration;

use ac2_proto::model::{MathDomain, MeasKind};
use ac2_proto::topic::{HoldKind, Stream, Topic};
use ac2_proto::units::{MeasId, RigId};
use ac2_scene::trace::TraceKey;
use ac2_scene::view::PhaseView;

use crate::conn::{DISPLAY_PERIOD, Request, TracePeaksWanted};
use crate::state::{AppState, PaneId, PaneKind, RigState};

/// Display period when only the SPL pane is in view: its readout is held for at least a
/// tenth of a second and its Leq windows move once a second, so faster shows nothing new.
pub const SPL_ONLY_PERIOD: Duration = Duration::from_millis(100);

/// What the link was last asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sent {
    topics: Option<HashSet<Topic>>,
    trace_peaks: Option<TracePeaksWanted>,
    period: Option<Duration>,
}

impl AppState {
    /// The streams the rig in `rig` should send now, for its panes on screen:
    /// - each transfer measurement's TF while a transfer pane draws its response, and the
    ///   IR and TF of the one a transfer pane in its IR view shows;
    /// - each spectrum / RTA while the spectrum pane is in view or the spectrograph is on (it
    ///   folds every frame, so a hidden pane keeps its history);
    /// - each peak hold that is on while a pane in view draws its curve, and each min / max
    ///   band a pane has on, in view or not: the daemon keeps a band while an app receives
    ///   it, so it goes on behind a hidden pane;
    /// - the group delay of each curve a transfer pane in its group delay view draws, and the
    ///   phase turns of each one in its unwrapped view;
    /// - the median coherence of each running transfer measurement whose TF comes, while
    ///   headroom advice, which reads it, is on;
    /// - the peaks of the curve a pane in view marks them on (P);
    /// - the goniometer's points while a pane in view draws one;
    /// - each SPL meter's readout and Leq windows always: the held reading, the Leq history
    ///   and its alarms follow every frame, shown or not;
    /// - each running math trace's result while the measurement list is on screen: its row
    ///   says which of its operands are missing, which only its frames state.
    ///
    /// Per-measurement input levels are never drawn, so never received.
    pub fn wanted_topics(&self) -> HashSet<Topic> {
        let mut out = self.drawn_topics();
        out.extend(self.listed_math_topics());
        out
    }

    /// The results of the running math traces the measurement list shows a row of.
    fn listed_math_topics(&self) -> Vec<Topic> {
        if self.stage_view() || !self.lists_rows_of(self.rig.id) {
            return Vec::new();
        }
        self.measurements()
            .into_iter()
            .filter(|m| m.running && matches!(m.config.kind, MeasKind::Math { .. }))
            .filter_map(|m| {
                Some(Topic::Data {
                    meas: m.id,
                    stream: m.config.kind.stream()?,
                })
            })
            .collect()
    }

    /// [`Self::wanted_topics`] of what the panes draw and what is folded.
    fn drawn_topics(&self) -> HashSet<Topic> {
        let visible = self.own_visible_panes();
        // A walk pane reads its measurement's readiness from the transfer frames.
        let shows = |p: PaneKind| {
            visible
                .iter()
                .filter_map(|id| self.layout.view(*id))
                .any(|v| {
                    (v.kind == p || (p == PaneKind::Transfer && v.kind == PaneKind::Walk))
                        && !v.shows_ir()
                })
        };
        let ir_of: Vec<MeasId> = visible
            .iter()
            .filter(|id| self.layout.view(**id).is_some_and(|v| v.shows_ir()))
            .filter_map(|id| self.pane_meas(*id).map(|m| m.id))
            .collect();
        let spectrum = shows(PaneKind::Spectrum) || self.spectrograph_shown();
        let mut out = topics_of(&self.rig, shows, &ir_of, spectrum);
        out.extend(self.bin_topics(&visible));
        out.extend(self.hold_topics(&visible));
        out.extend(self.phase_topics(&visible));
        out.extend(self.peak_topics(&visible));
        let coherence = self.coherence_topics(&out);
        out.extend(coherence);
        if !self.goniometer_pairs_shown().is_empty() {
            out.insert(Topic::StreamGonio);
        }
        out
    }

    /// What the phase view of each transfer pane needs beside the phase, for every live curve
    /// it draws: the group delay, or the turns that unwrap it.
    fn phase_topics(&self, visible: &[PaneId]) -> HashSet<Topic> {
        let mut out = HashSet::new();
        for &pane in visible {
            if self.layout.kind(pane) != PaneKind::Transfer
                || self.layout.view(pane).is_some_and(|v| v.shows_ir())
            {
                continue;
            }
            let topic: fn(MeasId) -> Topic = match self.view_for(pane).tf.phase {
                PhaseView::GroupDelay { .. } => |meas| Topic::GroupDelay { meas },
                PhaseView::Unwrapped { .. } => |meas| Topic::PhaseTurns { meas },
                PhaseView::Wrapped => continue,
            };
            let shows = self.pane_meas(pane);
            out.extend(
                self.measurements()
                    .into_iter()
                    .filter(|m| {
                        self.live_on_pane(PaneKind::Transfer, m, shows)
                            || self.live_compared_on(PaneKind::Transfer, m, pane)
                    })
                    .map(|m| topic(m.id)),
            );
        }
        out
    }

    /// The median coherence of the running transfer measurements whose TF is among `topics`,
    /// for their headroom advice.
    fn coherence_topics(&self, topics: &HashSet<Topic>) -> Vec<Topic> {
        if !self.prefs.advice.on {
            return Vec::new();
        }
        self.measurements()
            .into_iter()
            .filter(|m| m.running && matches!(m.config.kind, MeasKind::Transfer { .. }))
            .filter(|m| {
                topics.contains(&Topic::Data {
                    meas: m.id,
                    stream: Stream::Tf,
                })
            })
            .map(|m| Topic::MedianCoherence { meas: m.id })
            .collect()
    }

    /// The peaks of each live curve a pane in view marks them on.
    fn peak_topics(&self, visible: &[PaneId]) -> HashSet<Topic> {
        visible
            .iter()
            .filter_map(|&pane| match self.layout.kind(pane) {
                PaneKind::Spectrum => crate::scenes::spectrum_marks_shown(self, pane),
                PaneKind::Transfer => match self.transfer_marks(pane)? {
                    (TraceKey::Live(m), _) => Some(m),
                    (TraceKey::Stored(_), _) => None,
                },
                _ => None,
            })
            .map(|meas| Topic::Peaks { meas })
            .collect()
    }

    /// The stored traces a pane in view marks peaks on, with the coherence masks: a capture
    /// a transfer pane follows, and the run whose response a sweep pane marks.
    pub fn wanted_trace_peaks(&self) -> TracePeaksWanted {
        let mut out = TracePeaksWanted::new();
        for pane in self.own_visible_panes() {
            let (id, mask) = match self.layout.kind(pane) {
                PaneKind::Transfer => match self.transfer_marks(pane) {
                    Some((TraceKey::Stored(id), mask)) => (id, mask),
                    _ => continue,
                },
                PaneKind::Distortion if self.view_for(pane).distortion.peaks => {
                    match self.pane_sweep(pane) {
                        Some((d, _)) => (d.meta.id, None),
                        None => continue,
                    }
                }
                _ => continue,
            };
            let masks = out.entry(id).or_default();
            if !masks.contains(&mask) {
                masks.push(mask);
            }
        }
        out
    }

    /// The curve transfer pane `pane` marks peaks on; none in its IR view.
    fn transfer_marks(&self, pane: PaneId) -> Option<(TraceKey, Option<f32>)> {
        if self.layout.view(pane).is_some_and(|v| v.shows_ir()) {
            return None;
        }
        crate::scenes::transfer_marks_shown(self, pane)
    }

    fn hold_topics(&self, visible: &[PaneId]) -> HashSet<Topic> {
        let hold = |meas, hold| Topic::Hold { meas, hold };
        let mut out: HashSet<Topic> = self
            .min_max_wanted()
            .into_iter()
            .map(|m| hold(m, HoldKind::MinMax))
            .collect();
        let curves = |p: &&PaneId| self.layout.view(**p).is_some_and(|v| !v.shows_ir());
        for &pane in visible.iter().filter(curves) {
            out.extend(
                self.min_max_curves(pane)
                    .into_iter()
                    .filter(|&id| {
                        self.rig
                            .meas(id)
                            .is_some_and(|m| self.rig.peak_of(m).holds())
                    })
                    .map(|m| hold(m, HoldKind::Peak)),
            );
        }
        out
    }

    /// How often new frames may reach the UI: [`DISPLAY_PERIOD`], or [`SPL_ONLY_PERIOD`]
    /// when the SPL pane is all there is to see.
    pub fn display_period(&self) -> Duration {
        let kinds: Vec<PaneKind> = self
            .own_visible_panes()
            .into_iter()
            .map(|id| self.layout.kind(id))
            .collect();
        if kinds.is_empty() {
            // No pane shows this rig: what it folds sets the pace. A spectrograph folds every
            // frame; SPL readings and Leq windows move slower.
            let spectra = self.drawn_topics().iter().any(|t| {
                matches!(
                    t,
                    Topic::Data {
                        stream: Stream::Spec | Stream::Rta | Stream::Tf,
                        ..
                    }
                )
            });
            if spectra {
                DISPLAY_PERIOD
            } else {
                SPL_ONLY_PERIOD
            }
        } else if kinds == [PaneKind::Spl] {
            SPL_ONLY_PERIOD
        } else {
            DISPLAY_PERIOD
        }
    }

    /// The requests that bring each rig's link in line with what it should receive; nothing
    /// for a link that already is. Each follows its own panes on screen
    /// ([`Self::wanted_topics`], [`Self::display_period`]) and what it folds whether shown
    /// or not. The app calls it after every message it feeds the reducer.
    pub fn sync_link(&mut self) -> Vec<(RigId, Request)> {
        let mut out = Vec::new();
        let ids: Vec<RigId> = self.rigs().map(|r| r.id).collect();
        for id in ids {
            self.visit(id, |st| {
                let (topics, period) = (st.wanted_topics(), st.display_period());
                let peaks = st.wanted_trace_peaks();
                sync(&mut st.rig, topics, peaks, period, &mut out);
            });
        }
        out
    }
}

mod bins;

/// The requests that bring `rig`'s link to `topics` at `period`, with the peaks of
/// `trace_peaks`.
fn sync(
    rig: &mut RigState,
    topics: HashSet<Topic>,
    trace_peaks: TracePeaksWanted,
    period: Duration,
    out: &mut Vec<(RigId, Request)>,
) {
    if rig.asked.link_wants.topics.as_ref() != Some(&topics) {
        rig.asked.link_wants.topics = Some(topics.clone());
        out.push((rig.id, Request::Topics(topics)));
    }
    let peaks = &mut rig.asked.link_wants.trace_peaks;
    if peaks
        .as_ref()
        .map_or(!trace_peaks.is_empty(), |p| *p != trace_peaks)
    {
        *peaks = Some(trace_peaks.clone());
        out.push((rig.id, Request::TracePeaks(trace_peaks)));
    }
    if rig.asked.link_wants.period != Some(period) {
        rig.asked.link_wants.period = Some(period);
        out.push((rig.id, Request::DisplayPeriod(period)));
    }
}

/// The streams `rig` should send: those of the measurements a pane draws (`shows` a pane
/// kind outside an IR view, `ir_of` the measurements an IR view shows, `spectrum` a
/// spectrum pane or spectrograph), and those folded whether shown or not (every SPL meter).
fn topics_of(
    rig: &RigState,
    shows: impl Fn(PaneKind) -> bool,
    ir_of: &[MeasId],
    spectrum: bool,
) -> HashSet<Topic> {
    let mut out = HashSet::new();
    for m in rig.measurements() {
        let streams: &[Stream] = match &m.config.kind {
            MeasKind::Transfer { .. } => {
                match (shows(PaneKind::Transfer), ir_of.contains(&m.id)) {
                    (true, true) => &[Stream::Tf, Stream::Ir],
                    (true, false) => &[Stream::Tf],
                    // The IR view carries its transfer stream's banners (no reference, no
                    // signal), which only the transfer frames say.
                    (false, true) => &[Stream::Tf, Stream::Ir],
                    (false, false) => &[],
                }
            }
            MeasKind::Spectrum { .. } if spectrum => &[Stream::Spec],
            MeasKind::Rta { .. } if spectrum => &[Stream::Rta],
            MeasKind::Spectrum { .. } | MeasKind::Rta { .. } => &[],
            // The band frames only while the meter has a band meter: none come otherwise.
            MeasKind::Spl { config } if config.bands.is_some() => {
                &[Stream::Spl, Stream::Leq, Stream::BandLeq]
            }
            MeasKind::Spl { .. } => &[Stream::Spl, Stream::Leq],
            MeasKind::Math { config } => match config.domain {
                MathDomain::Transfer if shows(PaneKind::Transfer) => &[Stream::Tf],
                MathDomain::Spectrum if spectrum => &[Stream::Spec],
                MathDomain::Rta if spectrum => &[Stream::Rta],
                _ => &[],
            },
            // Its results are stored traces, fetched as traces.
            MeasKind::Sweep { .. } | MeasKind::Dynamics { .. } | MeasKind::LevelSteps { .. } => &[],
        };
        out.extend(
            streams
                .iter()
                .map(|&stream| Topic::Data { meas: m.id, stream }),
        );
    }
    out
}
