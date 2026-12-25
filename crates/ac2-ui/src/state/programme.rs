//! Programme panes: what each meters, the app-side flying peaks and goniometer rings fed
//! from the stream's levels and gonio frames, the loudness column's source, and the reset of
//! max, overs and loudness.
//!
//! The daemon computes every number (ballistics, true peak, max, overs, correlation,
//! loudness, the gonio points); the app only holds what is a matter of display: the flying
//! peak above a bar and the embers' ages.

use std::collections::BTreeMap;

use ac2_proto::FrameData;
use ac2_proto::frame::RemoteLevelState;
use ac2_proto::model::layout::{PaneContent, RigRef};
use ac2_proto::topic::Topic;
use ac2_proto::units::RigId;
use ac2_scene::gonio::EmberRing;
use ac2_scene::programme::loudness::{LoudnessFacts, NamedPair, plate_readout};
use ac2_scene::programme::{
    Ballistic, Correlation, FlyingPeak, ProgrammeInput, ProgrammePair, ProgrammePane, Scale, Side,
    bars_of, peak_bars, sources,
};
use ac2_scene::view::ProgrammeMode;

use crate::conn::{DataSnapshot, Request};
use crate::keys::{CommandId, Scope};
use crate::state::{AppState, Folding, PaneId, PaneKind, RigState};

/// Bars a Programme pane shows at most (the wire's limit).
pub const MAX_METERED: usize = PaneContent::MAX_INPUTS;

/// What a Programme pane meters: up to [`MAX_METERED`] inputs side by side, or a stereo
/// pair. Zero-based device inputs, as the stream names them. A fixed array, so a pane's
/// view stays a plain value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Metered {
    Inputs { n: u8, inputs: [u16; MAX_METERED] },
    Pair { left: u16, right: u16 },
}

impl Metered {
    /// One to [`MAX_METERED`] distinct inputs; `None` otherwise.
    pub fn inputs_of(list: &[u16]) -> Option<Self> {
        let content = PaneContent::Inputs {
            rig: RigRef::ThisRig,
            inputs: list.to_vec(),
        };
        content.check().ok()?;
        let mut inputs = [0; MAX_METERED];
        inputs[..list.len()].copy_from_slice(list);
        Some(Self::Inputs {
            n: list.len() as u8,
            inputs,
        })
    }

    /// The inputs metered, left to right.
    pub fn inputs(&self) -> Vec<u16> {
        match self {
            Self::Inputs { n, inputs } => inputs[..usize::from(*n)].to_vec(),
            Self::Pair { left, right } => vec![*left, *right],
        }
    }

    pub fn pair(&self) -> Option<(u16, u16)> {
        match self {
            Self::Pair { left, right } => Some((*left, *right)),
            Self::Inputs { .. } => None,
        }
    }

    /// As a layout's content naming rig `rig`'s inputs.
    pub fn wire(&self, rig: RigRef) -> PaneContent {
        match self {
            Self::Inputs { .. } => PaneContent::Inputs {
                rig,
                inputs: self.inputs(),
            },
            Self::Pair { left, right } => PaneContent::Pair {
                rig,
                left: *left,
                right: *right,
            },
        }
    }

    /// The meters a layout's content names; `None` for a measurement or content the wire
    /// check refuses.
    pub fn from_wire(c: &PaneContent) -> Option<Self> {
        c.check().ok()?;
        match c {
            PaneContent::Nothing
            | PaneContent::Curves { .. }
            | PaneContent::Meter { .. }
            | PaneContent::Walk { .. } => None,
            PaneContent::Inputs { inputs, .. } => Self::inputs_of(inputs),
            PaneContent::Pair { left, right, .. } => Some(Self::Pair {
                left: *left,
                right: *right,
            }),
        }
    }
}

/// What the app keeps for the Programme panes between frames.
#[derive(Clone, Debug, Default)]
pub struct ProgrammeUi {
    /// The flying peak per input, fed from every levels frame.
    pub flying: BTreeMap<u16, FlyingPeak>,
    /// What each remote input's flying peak is of.
    remote_reads: BTreeMap<u16, (Option<(RigId, u16)>, ac2_proto::model::Detector)>,
    /// The embers of each pair a visible pane shows.
    pub rings: BTreeMap<(u16, u16), EmberRing>,
    /// The last levels and gonio frames folded (their sequence numbers).
    levels_seq: Option<u64>,
    gonio_seq: Option<u64>,
}

impl ProgrammeUi {
    /// Whether an ember is still cooling somewhere: the panes then redraw every frame.
    pub fn glowing(&self) -> bool {
        self.rings.values().any(|r| !r.is_empty())
    }
}

/// The scene's ballistic for the wire's.
pub fn ballistic(b: ac2_proto::model::Ballistic) -> Ballistic {
    use ac2_proto::model::Ballistic as W;
    match b {
        W::TruePeak => Ballistic::TruePeak,
        W::Type1 => Ballistic::Type1,
        W::Type2 => Ballistic::Type2,
        W::Vu => Ballistic::Vu,
        W::Momentary => Ballistic::Momentary,
        W::ShortTerm => Ballistic::ShortTerm,
    }
}

/// A pair's correlation as its levels frame carries it.
pub fn correlation(p: Option<&ac2_proto::frame::PairLevels>) -> Correlation {
    use ac2_proto::frame::QuietSide;
    match p {
        None => Correlation::NoData,
        Some(p) => match (p.correlation, p.quiet) {
            (_, Some(QuietSide::Left)) => Correlation::Quiet(Side::Left),
            (_, Some(QuietSide::Right)) => Correlation::Quiet(Side::Right),
            (_, Some(QuietSide::Both)) => Correlation::Quiet(Side::Both),
            (Some(r), None) => Correlation::Value(r),
            (None, None) => Correlation::NoData,
        },
    }
}

impl AppState {
    /// The name in pane `id`'s title: a Programme pane says what it meters (`true peak ·
    /// Main L + Main R · 1 s`), the other views their kind.
    pub fn pane_title(&self, id: PaneId) -> String {
        let Some(view) = self.layout.view(id) else {
            return self.layout.kind(id).title().to_owned();
        };
        let title = if view.kind == PaneKind::Programme
            && let Some((p, missing)) = self.programme_pane(id)
            && missing.is_empty()
        {
            p.title()
        } else {
            view.title().to_owned()
        };
        // A pane of a rig not shown says whose it is: its ids are that rig's.
        match self.pane_rig(view) {
            r if r == self.active() => title,
            r => ac2_scene::chrome::rig_pane_title(&self.rig_name(r), &title),
        }
    }

    /// The stage view's caption of pane `id`: `Transfer · Main L`; none for the SPL pane,
    /// whose meter and Leq windows name themselves, nor at traces only (T), where the
    /// picture is alone. Made of [`Self::pane_title`], never the strip's
    /// [`Self::pane_heading`]: the stage says nothing but what the measurement is.
    pub fn stage_caption(&self, id: PaneId) -> Option<String> {
        let view = self.layout.view(id)?;
        // At traces only (T) the stage is the picture alone: the line naming it goes with
        // every other word that is not the measurement.
        if view.kind == PaneKind::Spl || !self.pane_modes(id).chrome.caption() {
            return None;
        }
        let parts: Vec<String> = [
            Some(self.pane_title(id)),
            self.pane_meas(id).map(|m| m.config.name.clone()),
            self.pane_caption(id),
        ]
        .into_iter()
        .flatten()
        .collect();
        Some(parts.join(" · "))
    }

    /// A pane's title as its strip shows it: [`Self::pane_title`] and the measurement it
    /// shows (`SPL · FOH SPL`, `pupu · Transfer · TF 1`); a pane with nothing picked is
    /// named by its kind alone.
    pub fn pane_heading(&self, id: PaneId, now: std::time::Instant) -> String {
        let title = self.pane_title(id);
        let name = self.layout.view(id).and_then(|v| {
            let rig = self.pane_rig(v);
            let m = if self.ours(v) {
                self.pane_meas(id)?
            } else {
                let m = self.find_rig(rig)?.meas(v.meas?)?;
                v.kind.shows(&m.config.kind).then_some(m)?
            };
            // A transfer function across two rigs names the remote side.
            Some(match self.cross_rig_of(rig, m.id) {
                Some((x, r, _)) => ac2_scene::cross_rig::pane_title(&m.config.name, x, r),
                None => m.config.name.clone(),
            })
        });
        let heading = match name {
            Some(n) => format!("{title} \u{b7} {n}"),
            None => title,
        };
        let heading = match self.run_text(id) {
            Some(p) => format!("{heading} \u{b7} {p}"),
            None => heading,
        };
        // Another rig's pane says that rig's system time not corrected on its strip; the rig
        // shown has the top bar and its heading for it. Not on [`Self::pane_title`], which
        // also captions the stage view, where nothing but the measurement is said.
        let other = self
            .layout
            .view(id)
            .map(|v| self.pane_rig(v))
            .filter(|r| *r != self.active());
        ac2_scene::system_time::with_note(&heading, other.and_then(|r| self.system_time_of(r, now)))
    }

    /// Whether a visible goniometer has embers still cooling: it redraws every frame.
    pub fn embers_glowing(&self) -> bool {
        self.rig.programme.glowing()
    }

    /// The pairs whose goniometer a visible Programme pane draws.
    pub fn goniometer_pairs_shown(&self) -> Vec<(u16, u16)> {
        let mut v: Vec<(u16, u16)> = self
            .own_visible_panes()
            .into_iter()
            .filter_map(|id| self.layout.view(id))
            .filter(|v| {
                v.kind == PaneKind::Programme && v.modes.programme == ProgrammeMode::Goniometer
            })
            .filter_map(|v| v.meters.and_then(|m| m.pair()))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Lets the embers that no longer show go (every frame tick), and sizes each ring to
    /// the decay and glow set now (Settings › Display or the programme meter form), so
    /// every ember lives its whole ramp.
    pub(in crate::state) fn retire_embers(&mut self) {
        let (now, cooling) = (self.now_s, self.ember_cooling());
        let capacity = ac2_scene::gonio::ring_capacity(cooling);
        for r in self.rig.programme.rings.values_mut() {
            if r.capacity() != capacity {
                r.set_capacity(capacity);
            }
            r.retire(now, cooling);
        }
    }

    /// How the embers cool as the operator set it (Settings › Display): decay and glow.
    pub fn ember_cooling(&self) -> ac2_scene::gonio::Cooling {
        ac2_scene::gonio::Cooling::new(self.prefs.ember_decay_s, self.prefs.ember_glow)
    }

    /// What Programme pane `id` shows: its bars, its pair's chip, the ballistic in force;
    /// with the inputs it names that the open stream lacks (all of them with no stream).
    pub fn programme_pane(&self, id: PaneId) -> Option<(ProgrammePane, Vec<u16>)> {
        let v = self
            .layout
            .view(id)
            .filter(|v| v.kind == PaneKind::Programme)?;
        let metered = v.meters?;
        let captured = self
            .open_stream()
            .map(|o| o.config.input_channels.clone())
            .unwrap_or_default();
        let missing: Vec<u16> = metered
            .inputs()
            .into_iter()
            .filter(|c| !captured.contains(c))
            .collect();
        let mut p = self.programme_of(metered);
        p.view = v.modes.programme;
        Some((p, missing))
    }

    /// What `metered` reads in the latest levels frame: each input's bar and readouts, the
    /// pair's correlation. The Programme panes and the Inputs list read the same.
    pub fn programme_of(&self, metered: Metered) -> ProgrammePane {
        let st = self.daemon();
        let latest = self
            .rig
            .data
            .as_ref()
            .and_then(|d| d.latest.get(&Topic::StreamLevels))
            // The stream dialog's meters may be another device's preview.
            .filter(|f| !f.stale && self.overlay.stream().is_none());
        let frame = latest.and_then(|f| match &f.frame.data {
            FrameData::StreamLevels(l) => Some(l),
            _ => None,
        });
        let rig = st.map(|s| s.rig.levels);
        let b = frame
            .map(|f| f.meta.ballistic)
            .or(rig.map(|r| r.ballistic))
            .unwrap_or_default();
        let names: BTreeMap<u16, String> = self.stream_input_labels().into_iter().collect();
        let name = |c: u16| {
            names
                .get(&c)
                .cloned()
                .unwrap_or_else(|| ac2_scene::meter::input_name(c, None, None))
        };
        let input_of = |c: u16| {
            let at = frame.and_then(|f| f.meta.channels.iter().position(|x| *x == c));
            // NaN: no reading (a remote input whose rig sent no levels).
            let col = |v: &[f32]| at.and_then(|i| v.get(i).copied()).filter(|v| !v.is_nan());
            let device = st
                .and_then(|s| s.stream.open.as_ref())
                .map(|o| &o.input_device);
            let row = ProgrammeInput {
                label: name(c),
                scale: self.programme_scale(c),
                ppm: frame.and_then(|f| col(&f.ppm)),
                true_peak_dbtp: frame.and_then(|f| col(&f.true_peak)),
                max: frame.and_then(|f| col(&f.max)),
                overs: frame
                    .and_then(|f| at.and_then(|i| f.overs.get(i).copied()))
                    .unwrap_or(0),
                clipped: frame
                    .and_then(|f| at.and_then(|i| f.clip.get(i)))
                    .is_some_and(|k| *k != ac2_proto::frame::ClipFlags::NONE),
                flying_peak: self
                    .rig
                    .programme
                    .flying
                    .get(&c)
                    .and_then(FlyingPeak::value),
                offers_vu: match (st, device) {
                    (Some(s), Some(d)) => {
                        ac2_proto::cal::offers_vu(&s.inputs, &s.line_calibrations, d, c)
                    }
                    _ => false,
                },
                remote: None,
            };
            // A remote input's row is its rig's own meters, as the frame says they came.
            match frame.and_then(|f| f.meta.remote.iter().find(|r| r.channel == c)) {
                Some(r) => {
                    let rig = self
                        .open_stream()
                        .and_then(|o| {
                            o.config
                                .remote_inputs
                                .iter()
                                .find(|i| i.stream_channel() == c)
                        })
                        .map(|i| i.rig_name.clone());
                    row.of_rig(rig, r.state)
                }
                None => row,
            }
        };
        let inputs: Vec<ProgrammeInput> = metered.inputs().into_iter().map(input_of).collect();
        let ballistic = ballistic(b);
        let pair_title = |l: u16, r: u16| {
            st.and_then(|s| s.pairs.iter().find(|p| p.left == l && p.right == r))
                .and_then(|p| p.name.clone())
                .unwrap_or_else(|| ac2_scene::meter::pair_name(&name(l), &name(r)))
        };
        let loudness = self.open_stream().and_then(|o| {
            let s = st?;
            let pairs: Vec<NamedPair> = s
                .pairs
                .iter()
                .map(|p| NamedPair {
                    left: p.left,
                    right: p.right,
                    name: pair_title(p.left, p.right),
                })
                .collect();
            let captured_at = latest.map(|f| f.frame.stamp.capture_wall_ns);
            let reset_key = self
                .keys
                .first_chord(CommandId::LevelsReset, Scope::Programme)
                .map(|c| c.label());
            let captured = &crate::state::stream_order(&o.config, &o.config.input_channels);
            let input = |c: u16| captured.contains(&c).then(|| input_of(c));
            let f = LoudnessFacts {
                rate_hz: o.sample_rate_hz,
                pairs: &pairs,
                captured,
                sources: frame.map_or(&[], |f| f.meta.sources.as_slice()),
                loudness: frame.map_or(&[], |f| f.loudness.as_slice()),
                is_mic: &|c| {
                    matches!(
                        ac2_proto::cal::stream_input(s, c).kind(),
                        Some(ac2_proto::model::InputKind::Mic { .. })
                    )
                },
                label: &name,
                input: &input,
                own_name: &|c| self.input_own_name(c),
                clock: &|t| {
                    ac2_scene::time::local_clock(t, captured_at.unwrap_or(t), |w| {
                        self.local_zone.offset_s(w)
                    })
                },
                reset_key: reset_key.as_deref(),
            };
            let resolved = sources(&metered.inputs(), &f);
            Some((
                bars_of(&resolved, ballistic, &f),
                plate_readout(&resolved, &f),
            ))
        });
        let (bars, loudness) = loudness.unwrap_or_else(|| (peak_bars(&inputs, ballistic), None));
        let pair = metered.pair().map(|(l, r)| ProgrammePair {
            name: pair_title(l, r),
            correlation: correlation(frame.and_then(|f| {
                let i = f
                    .meta
                    .pairs
                    .iter()
                    .position(|p| p.left == l && p.right == r)?;
                f.pair_levels.get(i)
            })),
            window_s: rig.map_or(1.0, |r| r.correlation_window.seconds()),
        });
        ProgrammePane {
            inputs,
            bars,
            pair,
            ballistic,
            loudness_target: rig.map_or(-23.0, |r| r.loudness_target.0),
            loudness,
            plate: ac2_scene::plate::PlatePlace::default(),
            plate_hover: None,
            view: ac2_scene::view::ProgrammeMode::Meters,
        }
    }

    /// The scale input `c` reads on: dB SPL through a mic's calibration, dBu through a line
    /// calibration, dBFS otherwise; a remote input's as its own rig calibrates it.
    pub fn programme_scale(&self, c: u16) -> Scale {
        self.daemon().map_or(Scale::Dbfs, |s| {
            Scale::of(ac2_proto::cal::stream_input(s, c).face)
        })
    }

    /// What the Inputs-list row of input `c` meters: its pair when `c` is the left of one
    /// the stream captures, else `c` alone.
    pub fn row_meters(&self, c: u16) -> Option<Metered> {
        let o = self.open_stream()?;
        let captured = &o.config.input_channels;
        let pair = self.daemon().and_then(|s| {
            s.pairs
                .iter()
                .find(|p| p.left == c && captured.contains(&p.right))
        });
        match pair {
            Some(p) => Some(Metered::Pair {
                left: p.left,
                right: p.right,
            }),
            None => captured
                .contains(&c)
                .then(|| Metered::inputs_of(&[c]))
                .flatten(),
        }
    }

    /// What an Inputs row that meters `m` is called (its name in the list), for a drag label.
    pub(in crate::state) fn metered_name(&self, m: Metered) -> String {
        self.stream_inputs()
            .into_iter()
            .find(|r| self.row_meters(r.channel) == Some(m))
            .map_or_else(
                || ac2_scene::programme::inputs_text(&m.inputs()),
                |r| r.label,
            )
    }

    /// A Programme pane of `m` split off the focused pane (which keeps what it shows), with
    /// the focus; for a pair also its goniometer pane, split off the new pane to its left
    /// (the meters on the right, as on a hardware meter).
    pub(in crate::state) fn open_programme(&mut self, m: Metered) {
        use crate::state::panes::{Axis, Side};
        use ac2_scene::view::ProgrammeMode;
        let Some(meters) = self.split_for_new() else {
            let close = self.keys.reach(crate::keys::CommandId::ClosePane);
            self.warn(format!(
                "no room to split the pane for the meters: {close} closes one to make room"
            ));
            return;
        };
        self.set_pane_kind(meters, PaneKind::Programme);
        if let Some(v) = self.layout.view_mut(meters) {
            v.meas = None;
            v.meters = Some(m);
            v.modes.programme = ProgrammeMode::Meters;
        }
        if m.pair().is_some() {
            match self.split_pane_at(meters, Axis::Row, Side::A) {
                Some(gonio) => {
                    // Splitting fills both halves' measurement from what the pane showed:
                    // neither Programme pane belongs to one.
                    for p in [gonio, meters] {
                        if let Some(v) = self.layout.view_mut(p) {
                            v.meas = None;
                        }
                    }
                    if let Some(v) = self.layout.view_mut(gonio) {
                        v.modes.programme = ProgrammeMode::Goniometer;
                    }
                }
                None => {
                    let g = self
                        .keys
                        .chords(CommandId::NextView, Scope::Programme)
                        .first()
                        .map_or_else(|| self.keys.reach(CommandId::NextView), |k| k.label());
                    self.warn(format!(
                        "no room for the goniometer pane: {g} turns this pane to it"
                    ));
                }
            }
        }
        self.focus_pane(meters);
    }

    /// The inputs R resets: the picked Inputs row's, else the focused Programme pane's.
    pub(in crate::state) fn reset_target(&self) -> Option<Vec<u16>> {
        match self.rig.input_pick {
            Some(c) => self.row_meters(c).map(|m| m.inputs()),
            None => self
                .layout
                .view(self.layout.focus)
                .filter(|v| v.kind == PaneKind::Programme)
                .and_then(|v| v.meters)
                .map(|m| m.inputs()),
        }
    }

    /// `levels.reset` of `channels` (empty: every input), with what the toast says.
    pub(in crate::state) fn levels_reset(&mut self, channels: Vec<u16>, out: &mut Vec<Request>) {
        if self.open_stream().is_none() {
            self.fault("no stream is open: nothing to reset");
            return;
        }
        let what = if channels.is_empty() {
            "max, overs and loudness reset on every input".to_owned()
        } else {
            use ac2_scene::remote_inputs::StreamInputNames as Names;
            let names = self
                .daemon()
                .map_or_else(|| Names::new(&[], None), Names::of);
            format!(
                "max, overs and loudness reset on {}",
                names.sentence(&channels)
            )
        };
        out.push(Request::Call {
            cmd: ac2_proto::Command::LevelsReset { channels },
            what,
        });
    }
}

impl RigState {
    /// Feeds the flying peaks from a new levels frame and the shown pairs' rings from a new
    /// gonio frame, at display time `now_s`; drops the rings no visible pane draws.
    pub(in crate::state) fn fold_programme(&mut self, d: &DataSnapshot, fold: &Folding) {
        let now = fold.now_s;
        if let Some(tf) = d.latest.get(&Topic::StreamLevels)
            && let FrameData::StreamLevels(f) = &tf.frame.data
            && self.programme.levels_seq != Some(tf.frame.stamp.seq)
        {
            self.programme.levels_seq = Some(tf.frame.stamp.seq);
            // Which rig's input each remote slot is now: a reopened stream may point a slot
            // at another.
            let source = |c: u16| {
                self.daemon()
                    .and_then(|s| s.stream.open.as_ref())
                    .and_then(|o| {
                        o.config
                            .remote_inputs
                            .iter()
                            .find(|i| i.stream_channel() == c)
                    })
                    .map(|i| (i.rig, i.channel))
            };
            let sources: Vec<_> = f.meta.channels.iter().map(|&c| source(c)).collect();
            let p = &mut self.programme;
            for (i, c) in f.meta.channels.iter().enumerate() {
                // A remote row's marker is of the reading its rig's slot holds: gone with the
                // level, and begun again when that rig reads another detector or the slot is
                // another rig's input.
                match f
                    .meta
                    .remote
                    .iter()
                    .find(|r| r.channel == *c)
                    .map(|r| r.state)
                {
                    Some(RemoteLevelState::Absent { .. }) => {
                        p.flying.remove(c);
                        p.remote_reads.remove(c);
                        continue;
                    }
                    Some(RemoteLevelState::Live { reads, .. })
                        if p.remote_reads.insert(*c, (sources[i], reads))
                            != Some((sources[i], reads)) =>
                    {
                        p.flying.remove(c);
                    }
                    Some(RemoteLevelState::Live { .. }) | None => {}
                }
                let ppm = f.ppm.get(i).copied().filter(|v| !v.is_nan());
                p.flying.entry(*c).or_default().update(now, ppm);
            }
        }
        let shown = &fold.pairs_shown;
        self.programme.rings.retain(|k, _| shown.contains(k));
        let capacity = ac2_scene::gonio::ring_capacity(fold.cooling);
        if let Some(tf) = d.latest.get(&Topic::StreamGonio)
            && let FrameData::StreamGonio(g) = &tf.frame.data
            && self.programme.gonio_seq != Some(tf.frame.stamp.seq)
        {
            self.programme.gonio_seq = Some(tf.frame.stamp.seq);
            for p in &g.pairs {
                if shown.contains(&(p.left, p.right)) {
                    self.programme
                        .rings
                        .entry((p.left, p.right))
                        .or_insert_with(|| EmberRing::new(capacity))
                        .push_points(now, &p.points);
                }
            }
        }
    }
}
