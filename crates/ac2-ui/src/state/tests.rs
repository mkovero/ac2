//! Reducer tests: keyboard flows without a window or a daemon. This file holds the shared
//! helpers; the tests live in one `state_<area>_tests.rs` file per area.

use std::sync::Arc;
use std::time::Instant;

use ac2_client::{MirrorView, Phase};
use ac2_proto::Command;
use ac2_proto::model::*;
use ac2_proto::units::*;

use super::*;
use crate::conn::{ConnEvent, Request, StimCall, StimEvent, StimRefusal};
use crate::keys::{Chord, Keymap};
use crate::prefs::KindPref;
use crate::stream_dialog::{RoleKey, Row, StreamDialog};

#[path = "../../tests/it/recorded.rs"]
mod recorded;
use recorded::empty_state;

/// The delay a transfer measurement of these tests has: 12.5 ms, at the arrival.
fn tf_delay(id: MeasId) -> Delay {
    Delay {
        meas: id,
        rev: Rev(1),
        applied: Seconds(0.0125),
        applied_samples: 600.0,
        nudged: Seconds(0.0),
        nudged_samples: 0.0,
        tracking: false,
        awaiting_pick: false,
        without_stated_latency: None,
    }
}

/// `s` with [`tf_delay`] for each transfer measurement that has no delay.
fn with_delays(mut s: State) -> State {
    for m in &s.measurements {
        if matches!(m.config.kind, MeasKind::Transfer { .. }) && s.delay(m.id).is_none() {
            let i = s.delays.partition_point(|d| d.meas < m.id);
            s.delays.insert(i, tf_delay(m.id));
        }
    }
    s
}

fn meas(id: u32, name: &str, kind: MeasKind) -> Measurement {
    Measurement {
        id: MeasId(id),
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: name.into(),
            kind,
            stimulus: None,
        },
        config_rev: Rev(1),
        edit_rev: Rev(1),
        rev: Rev(1),
        running: true,
        grid_id: None,
        colour: None,
        layout: None,
        offset: ac2_proto::units::Db(0.0),
        polarity: ac2_proto::model::Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
    }
}

fn transfer() -> MeasKind {
    MeasKind::Transfer {
        config: TransferConfig {
            reference_input: 0,
            measurement_input: 1,
            averaging: TfAveraging::Fifo { blocks: 8 },
            resolution: Resolution::FortyEighth.into(),
            smoothing: None,
            depth: ac2_proto::model::DepthPolicy::EqualConfidence,
            lf_window: ac2_proto::model::LfWindow::Standard,
            peak: ac2_proto::model::PeakMode::Off,
        },
    }
}

fn spectrum() -> MeasKind {
    MeasKind::Spectrum {
        config: SpectrumConfig {
            input: 1,
            resolution: ac2_proto::model::SpecResolution::Fixed { fft_len: 8192 },
            window: Window::Hann,
            averaging: SpecAveraging::Off,
            smoothing: None,
            level: ac2_proto::model::SpecLevel::Tone,
            display: Default::default(),
        },
    }
}

fn daemon_state() -> State {
    let mut s = empty_state();
    s.measurements = vec![meas(2, "Sub", spectrum()), meas(1, "Main L", transfer())];
    s.stream.open = Some(OpenStream {
        config: StreamConfig {
            backend: None,
            input_device: DeviceSelector::Default,
            output_device: DeviceSelector::Default,
            input_channels: vec![0, 1],
            spare_inputs: 0,
            output_channels: 2,
            sample_rate_hz: Some(48_000),
            buffer_frames: Some(256),
            loopback: None,
            remote_inputs: Vec::new(),
            link_offset: None,
            stimulus_outputs: Vec::new(),
        },
        backend: BackendKind::CoreAudio,
        input_device: DeviceId("fake:loop".into()),
        output_device: DeviceId("fake:loop".into()),
        sample_rate_hz: 48_000,
        buffer_frames: 256,
        clock: ClockRelation::SingleCallback,
        opened_at: WallNs(0),
        replay: None,
        clock_source: None,
        driver_change: None,
        driver_reset: None,
        stated_latency: None,
        spare_ports: vec![],
    });
    s
}

fn mirror(state: State) -> ConnEvent {
    mirror_of(state, 1, Some("c1"))
}

/// The reply to `meas.create` with `m`, made by the commit after the state of [`mirror_of`]
/// (as a daemon's creation always comes after every state mirrored before it was asked).
fn creation(m: Box<Measurement>) -> ConnEvent {
    ConnEvent::MeasCreated(Box::new(Measurement { rev: Rev(11), ..*m }))
}

/// The mirror holding `state`, its transfer measurements given [`tf_delay`] when it holds
/// no delay at all.
fn mirror_of(state: State, incarnation: u64, me: Option<&str>) -> ConnEvent {
    let state = if state.delays.is_empty() {
        with_delays(state)
    } else {
        state
    };
    ConnEvent::Mirror(Arc::new(MirrorView {
        client_id: me.map(|m| ClientId(m.into())),
        role: me.map(|_| ac2_proto::model::ClientRole::Operator),
        phase: Phase::Live,
        incarnation: Some(DaemonIncarnation(incarnation)),
        stream_epoch: Some(StreamEpoch(2)),
        rev: Rev(10),
        state: Some(Arc::new(state)),
        restoring: false,
        last_ka: Some(Instant::now()),
        connected: Instant::now(),
        generator: None,
        timing: None,
        health: None,
        ka_rev: Some(Rev(10)),
        clock_offset_ns: Some(0),
        snapshots: 1,
        since_requests: 0,
        incarnation_changes: 0,
    }))
}

struct T {
    st: AppState,
    keys: Keymap,
    /// Each mirror received fills the panes nothing was dropped on ([`T::pick_panes`]): the
    /// panes most tests read stand for a layout the operator filled. Off for the tests of
    /// what an unpicked pane does.
    fill: bool,
    /// The groups [`T::unfold_new`] has unfolded.
    unfolded: BTreeSet<(RigId, TraceOwner)>,
}

/// The tests' daemon, as its hello reply names it.
const RIG: RigId = RigId(0x7e57);

impl AppState {
    /// [`AppState::update`] in an app of one rig: every request it makes is for that rig.
    fn apply(&mut self, msg: Msg, keys: &Keymap) -> Vec<Request> {
        let before = self.active();
        let out = self.update(msg, keys);
        // A hello renames the rig: its requests go on its link either way.
        let active = self.active();
        out.into_iter()
            .map(|(rig, r)| {
                assert!(rig == active || rig == before, "{r:?} for another rig");
                r
            })
            .collect()
    }
}

/// Four panes the way most tests want them: transfer across the top, spectrum, a transfer
/// pane in its impulse-response view and SPL side by side below it; Alt+1..4 focus them in
/// that order.
fn grid() -> Layout {
    let leaf = |n| Box::new(PaneNode::Leaf(PaneId(n)));
    let root = PaneNode::Split {
        axis: Axis::Column,
        ratio: 0.62,
        a: leaf(1),
        b: Box::new(PaneNode::Split {
            axis: Axis::Row,
            ratio: 1.0 / 3.0,
            a: leaf(2),
            b: Box::new(PaneNode::Split {
                axis: Axis::Row,
                ratio: 0.5,
                a: leaf(3),
                b: leaf(4),
            }),
        }),
    };
    let mut ir = View::of(PaneKind::Transfer);
    ir.modes.transfer = TransferView::Ir(IrMode::Linear);
    let views = [
        View::of(PaneKind::Transfer),
        View::of(PaneKind::Spectrum),
        ir,
        View::of(PaneKind::Spl),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, v)| (PaneId(i as u32 + 1), v))
    .collect();
    Layout::of(root, views, PaneId(1))
}

impl T {
    /// The four-pane grid on the test daemon.
    fn new() -> Self {
        let mut t = Self::fresh();
        t.st.layout = grid();
        t.st.pane_auto = false;
        t.fill = true;
        t.connect(daemon_state());
        t
    }

    /// Pink at `db` whatever the bar shows: the rig's own generator, and the defaults a
    /// measurement keeping no stimulus shows.
    fn pink_at(&mut self, db: f64) {
        let p = crate::prefs::StimPrefs {
            level: Dbfs(db),
            ..Default::default()
        };
        self.st.prefs.stimulus_defaults.insert(self.st.rig.id, p);
        let outputs = self.st.default_outputs();
        let s = &mut self.st.rig.stimulus;
        s.generator = SignalKind::Pink;
        s.level = Dbfs(db);
        s.level_set = true;
        if s.stash.is_some() {
            s.stash = Some(OwnStimulus::of(p, outputs));
        }
    }

    /// [`T::pink_at`] on `outputs`.
    fn pink_on(&mut self, db: f64, outputs: &[u16]) {
        let dev = self.st.open_stream().map(|o| o.output_device.0.clone());
        let key = (self.st.rig.id, dev.expect("a stream open"));
        self.st.prefs.default_outputs.insert(key, outputs.to_vec());
        self.st.rig.stimulus.outputs = outputs.to_vec();
        self.pink_at(db);
    }

    /// No measurement listed: the bar shows this client's own ad-hoc generator, the rig's
    /// settings, which `gen.settings` changes while armed or playing.
    fn adhoc(&mut self) {
        self.remirror(|s| s.measurements.clear());
    }

    /// Every pane with nothing picked given a measurement it draws, as a layout the operator
    /// filled by dropping rows (not while a measurement's own panes are on screen): the selected measurement where the pane draws it, else the
    /// first in the list it draws.
    fn pick_panes(&mut self) {
        // A measurement's own panes on screen are its layout as stored, not the operator's.
        if self.st.rig.choice.own_panes.is_some() {
            return;
        }
        for p in self.st.layout.root.leaves() {
            self.pick_pane(p);
        }
    }

    /// [`T::pick_panes`] for pane `p` alone.
    fn pick_pane(&mut self, p: PaneId) {
        let Some(v) = self.st.layout.view(p) else {
            return;
        };
        if v.meas.is_some()
            || v.rig != PaneRig::Active
            || matches!(
                v.kind,
                PaneKind::Programme | PaneKind::Walk | PaneKind::Dynamics
            )
        {
            return;
        }
        let kind = v.kind;
        let ms = self.st.measurements();
        let id = self
            .st
            .rig
            .selected
            .filter(|id| ms.iter().any(|m| m.id == *id && kind.shows(&m.config.kind)))
            .or_else(|| {
                self.st
                    .tree_meas_order()
                    .into_iter()
                    .find(|id| ms.iter().any(|m| m.id == *id && kind.shows(&m.config.kind)))
            });
        if let (Some(id), Some(v)) = (id, self.st.layout.view_mut(p)) {
            v.meas = Some(id);
        }
    }

    /// The app as first started, with no layout saved, before a daemon is known.
    fn fresh() -> Self {
        // Texts the tests compare name keys the PC way on every OS (macOS would print `⇧H`).
        crate::keys::set_label_style(crate::keys::LabelStyle::Pc);
        Self {
            st: AppState::default(),
            keys: Keymap::default(),
            fill: false,
            unfolded: BTreeSet::new(),
        }
    }

    fn connect(&mut self, state: State) {
        self.conn(ConnEvent::Connected {
            target: "local daemon".into(),
            server: "ac2d test".into(),
            client_id: ClientId("c1".into()),
            rig_id: RIG,
            name: "test rig".into(),
        });
        self.conn(mirror(state));
    }

    /// The pane showing `kind` (the lead one when several do).
    fn pane(&self, kind: PaneKind) -> PaneId {
        self.st.layout.lead(kind).expect("a pane of the kind")
    }

    /// The pane in a transfer pane's IR view (the grid's third).
    fn ir_pane(&self) -> PaneId {
        let l = &self.st.layout;
        l.panes()
            .into_iter()
            .find(|id| l.view(*id).is_some_and(|v| v.shows_ir()))
            .expect("a transfer pane in its IR view")
    }

    /// The focus on the grid's IR view without a message.
    fn put_ir(&mut self) {
        let id = self.ir_pane();
        self.st.layout.set_focus(id);
    }

    /// What the focused pane shows.
    fn focus_kind(&self) -> PaneKind {
        self.st.layout.focus_kind()
    }

    /// The focused pane turned into `kind`, given a measurement of that kind as
    /// [`T::pick_pane`] does (a row of that kind dropped on it).
    fn show(&mut self, kind: PaneKind) {
        let f = self.st.layout.focus;
        self.st.set_pane_kind(f, kind);
        self.pick_pane(f);
    }

    /// `item` dragged and dropped on pane `pane` (near `edge`), as the pointer does it.
    fn drag_drop(
        &mut self,
        item: DragItem,
        pane: PaneId,
        edge: Option<ac2_scene::pane_edit::Edge>,
    ) -> Vec<Request> {
        let mut r = self
            .st
            .apply(Msg::RowDrag(DragMsg::Start(item)), &self.keys);
        r.extend(self.st.apply(
            Msg::RowDrag(DragMsg::Over(Some(DropTarget { pane, edge }))),
            &self.keys,
        ));
        r.extend(self.st.apply(Msg::RowDrag(DragMsg::Drop), &self.keys));
        r
    }

    /// Row `key` of the shown rig's list dropped in the middle of pane `pane`.
    fn drop_row(&mut self, pane: PaneId, key: ac2_scene::meas_list::TreeKey) -> Vec<Request> {
        let rig = self.st.active();
        self.drag_drop(DragItem::Row { rig, key }, pane, None)
    }

    /// Measurement `id`'s row dropped in the middle of pane `pane`.
    fn drop_meas(&mut self, pane: PaneId, id: MeasId) -> Vec<Request> {
        self.drop_row(pane, ac2_scene::meas_list::TreeKey::Meas(id))
    }

    /// The focus set on the pane of `kind` without a message; with none, one added as
    /// [`T::go`] does.
    fn put(&mut self, kind: PaneKind) {
        match self.st.layout.lead(kind) {
            Some(id) => self.st.layout.set_focus(id),
            None => self.go(kind),
        }
    }

    /// What the panes drawn now show, in reading order.
    fn visible(&self) -> Vec<PaneKind> {
        let l = &self.st.layout;
        self.st
            .visible_panes()
            .into_iter()
            .map(|id| l.kind(id))
            .collect()
    }

    /// Whether a pane shows `kind`.
    fn shown(&self, kind: PaneKind) -> bool {
        self.st.layout.lead(kind).is_some()
    }

    /// The level range the pane of `kind` the keys mean draws on: with none of that kind,
    /// the focused pane's own range for it.
    fn level(&self, kind: PaneKind) -> ac2_scene::axis::Range {
        let pane = self.st.layout.lead(kind).unwrap_or(self.st.layout.focus);
        self.st
            .pane_levels(pane)
            .range(kind, crate::scenes::spectrum_scale(&self.st, pane))
            .expect("level axis")
    }

    /// The pane of `kind` focused as a click would; with none, the last pane in reading
    /// order split and the new half turned into it (so on the grid Alt+5 reaches it).
    fn go(&mut self, kind: PaneKind) {
        if let Some(id) = self.st.layout.lead(kind) {
            self.st.apply(Msg::FocusPane(id), &self.keys);
            return;
        }
        let last = *self.st.layout.root.reading_order().last().expect("a pane");
        self.st.apply(Msg::FocusPane(last), &self.keys);
        self.key("N");
        self.show(kind);
    }

    fn disconnected() -> Self {
        let mut t = Self::fresh();
        t.st.layout = grid();
        t.st.pane_auto = false;
        t.fill = true;
        t
    }

    fn conn(&mut self, e: ConnEvent) -> Vec<Request> {
        let mirrored = matches!(e, ConnEvent::Mirror(_));
        let r = self
            .st
            .apply(Msg::Conn(self.st.active(), Box::new(e)), &self.keys);
        // The event is all its pass brought.
        self.st.frame_arrived_traces(self.st.rig.slot);
        if mirrored && self.fill {
            self.pick_panes();
            self.unfold_new(self.st.active());
        }
        r
    }

    /// Rig `r`'s branch and every group of it not listed before unfolded, as by an operator
    /// who works on the rows (all starts folded, `rig_fold`).
    fn unfold_new(&mut self, r: RigId) {
        self.st.prefs.unfolded.entry(r).or_default().rig = true;
        let new = &mut self.unfolded;
        self.st.visit(r, |st| {
            let ids: Vec<MeasId> = st.measurements().iter().map(|m| m.id).collect();
            let groups = ids.into_iter().map(|meas| TraceOwner::Meas { meas });
            for g in groups.chain([TraceOwner::Imported]) {
                if new.insert((r, g)) {
                    st.rig.unfolded.insert(g);
                }
            }
        });
        self.st.others.rig_lists.outdated();
    }

    fn key(&mut self, s: &str) -> Vec<Request> {
        let c = Chord::parse(s).expect(s);
        self.st.apply(Msg::Key(c), &self.keys)
    }

    /// A key press followed by the text it types, as egui delivers it.
    fn type_key(&mut self, s: &str, text: &str) -> Vec<Request> {
        let mut r = self.key(s);
        r.extend(self.st.apply(Msg::Text(text.into()), &self.keys));
        r
    }

    fn text(&mut self, s: &str) {
        self.st.apply(Msg::Text(s.into()), &self.keys);
    }

    fn last_toast(&self) -> &str {
        self.st.toasts.list.last().map_or("", |t| t.text.as_str())
    }

    /// The daemon's state changed by `f`, as the next mirror shows it.
    fn remirror(&mut self, f: impl FnOnce(&mut State)) -> Vec<Request> {
        let mut s = self.st.daemon().cloned().expect("a daemon state");
        let before = s.generator.clone();
        f(&mut s);
        stamp(&before, &mut s);
        self.conn(mirror(s))
    }

    /// The coherence mask of measurement `id` set to `below`, as the next mirror shows it.
    fn set_mask(&mut self, id: MeasId, below: Option<f64>) {
        self.remirror(|s| {
            if let Some(m) = s.measurements.iter_mut().find(|m| m.id == id) {
                m.coherence_mask = below;
            }
        });
    }

    /// Measurement `id` shown or hidden, as the next mirror shows it.
    fn set_visible(&mut self, id: MeasId, visible: bool) {
        self.remirror(|s| {
            if let Some(m) = s.measurements.iter_mut().find(|m| m.id == id) {
                m.visible = visible;
            }
        });
    }

    /// The daemon's answers to a dialog's `config`: made, and started where making it does.
    fn created(&mut self, config: &MeasConfig) {
        let id = 100 + self.st.measurements().len() as u32;
        let m = meas(id, &config.name, config.kind.clone());
        self.conn(ConnEvent::MeasCreated(Box::new(m)));
        if config.kind.is_job() {
            self.conn(ConnEvent::Reply {
                what: crate::conn::words::made_started(&config.name),
                result: Ok(()),
            });
        }
    }

    /// What the daemon makes of the measurement calls in `r` (display, offset, curve
    /// settings, shown or hidden), as its mirror then shows: the success toast each names, as the reply brings it.
    fn answer(&mut self, r: &[Request]) {
        for r in r {
            let Request::Call { cmd, what } = r else {
                continue;
            };
            let what = what.clone();
            match cmd.clone() {
                Command::MeasUpdate { meas, config, .. } => {
                    self.remirror(|s| {
                        if let Some(m) = s.measurements.iter_mut().find(|m| m.id == meas) {
                            m.config = config;
                        }
                    });
                }
                Command::MeasOffset { meas, offset } => {
                    self.remirror(|s| {
                        if let Some(m) = s.measurements.iter_mut().find(|m| m.id == meas) {
                            m.offset = offset;
                        }
                    });
                }
                Command::MeasPolarity(ac2_proto::MeasPolarityArgs { meas, polarity }) => {
                    self.remirror(|s| {
                        if let Some(m) = s.measurements.iter_mut().find(|m| m.id == meas) {
                            m.polarity = polarity;
                        }
                    });
                }
                Command::MeasCoherenceMask(ac2_proto::MeasCoherenceMaskArgs { meas, below }) => {
                    self.remirror(|s| {
                        if let Some(m) = s.measurements.iter_mut().find(|m| m.id == meas) {
                            m.coherence_mask = below;
                        }
                    });
                }
                Command::MeasVisible(ac2_proto::MeasVisibleArgs { meas, visible }) => {
                    self.set_visible(meas, visible);
                }
                Command::MeasPhaseReference(ac2_proto::MeasPhaseReferenceArgs {
                    meas,
                    reference,
                }) => {
                    self.remirror(|s| {
                        if let Some(m) = s.measurements.iter_mut().find(|m| m.id == meas) {
                            m.phase_reference = reference;
                        }
                    });
                }
                _ => continue,
            }
            // As the connection answers an edit of a measurement: with it as committed.
            let event = match crate::conn::meas_edit_target(cmd) {
                Some(meas) => ConnEvent::MeasEdited {
                    meas,
                    what,
                    link: self.st.rig.meas_edits.link(),
                    result: Ok(self.st.meas(meas).cloned().map(Box::new)),
                },
                None => ConnEvent::Reply {
                    what,
                    result: Ok(()),
                },
            };
            self.conn(event);
        }
    }

    /// A key, and the connection's answer to each measurement edit it sent, with the
    /// mirror left as it is: the next edit of the measurement then goes at once.
    fn key_acked(&mut self, s: &str) -> Vec<Request> {
        let r = self.key(s);
        self.ack(&r);
        r
    }

    /// The connection's answer to each measurement edit in `r`, the mirror left as it is.
    fn ack(&mut self, r: &[Request]) {
        for (cmd, what) in calls(r) {
            if let Some(meas) = crate::conn::meas_edit_target(cmd) {
                self.conn(ConnEvent::MeasEdited {
                    meas,
                    what: what.to_owned(),
                    link: self.st.rig.meas_edits.link(),
                    result: Ok(None),
                });
            }
        }
    }

    /// A key, and the daemon's answer to what it asked.
    fn key_answered(&mut self, s: &str) -> Vec<Request> {
        let r = self.key(s);
        self.answer(&r);
        r
    }
}

/// The measurement calls in `r`, with their success toasts.
fn calls(r: &[Request]) -> Vec<(&Command, &str)> {
    r.iter()
        .filter_map(|r| match r {
            Request::Call { cmd, what } => Some((cmd, what.as_str())),
            _ => None,
        })
        .collect()
}

/// The level of a settings change in `r`.
fn set_level(r: &Request) -> Option<f64> {
    match r {
        Request::StimSettings(s) => Some(s.level.0),
        _ => None,
    }
}

fn rta() -> MeasKind {
    MeasKind::Rta {
        config: RtaConfig::on_input(1, BandFraction::Third),
    }
}

/// Two transfer measurements, a spectrum and an RTA.
fn four() -> State {
    let mut s = daemon_state();
    s.measurements.push(meas(3, "Delay tower", transfer()));
    s.measurements.push(meas(4, "Room", rta()));
    s
}

mod fixtures;
use fixtures::*;
mod gen_stamp;
use gen_stamp::*;

mod display;

mod cursor_jump;

mod pane_keys;

mod naked_keys;

mod overlay;

mod ir_nav_tests;

mod cam3d;

mod conn_focus;
mod gesture_merge;
mod settings;

mod eq_edits;

mod meas_chain;

/// The measurement tree as the operator sees it: Main L with two captures and a math
/// trace made on it, the spectrum, an import; captures stay under Main L.
fn tree_state() -> State {
    let mut s = daemon_state();
    let main = TraceOwner::Meas { meas: MeasId(1) };
    let capture = |id: u32, name: &str| {
        let mut t = stored(id, None, 2);
        t.edit.name = name.into();
        t.edit.owner = main;
        t
    };
    let mut imported = stored(5, None, 2);
    imported.edit.name = "1083 94cm".into();
    s.traces = vec![capture(3, "pre-EQ"), capture(4, "post-EQ"), imported];
    s.measurements.push(meas(
        6,
        "pre ÷ post",
        MeasKind::Math {
            config: MathConfig::of(
                main,
                MathDomain::Transfer,
                MathExpr::Binary {
                    a: Operand::Trace { trace: TraceId(3) },
                    op: MathOp::Divide,
                    b: Operand::Trace { trace: TraceId(4) },
                },
            ),
        },
    ));
    s
}

/// The signal choice: pink, white or a sine, and its bin lock.
mod signal;
mod stim_bar;
mod stim_chips;
mod stim_defaults;
mod stim_gens;
mod stim_keys;
mod stim_lease;
mod stim_live;
mod stim_meas;
mod stim_meas_live;
mod stim_plans;
mod stim_review;
mod stim_revs;
mod stim_table;
mod stimulus;

mod traces;

mod inputs;
mod last_used;
mod reference_output;

mod stream;

mod sessions;

mod sweep;
mod sweep_curve;
mod sweep_levels;

mod armed_run;
mod dynamics;
mod level_steps;
mod run_lock;
mod run_refused;

mod new_meas;

mod default_inputs;
mod dialog_refused;
mod dialog_rows;
mod form_list;
mod freq_home;

mod meter_form;
mod programme_views;

mod leq;

mod leq_chrome;

mod history_unread;
mod leq_strip;

mod band_strip;

mod leq_scale;

mod pane_export;

mod layout;

mod tf_group;

mod bin_wants;

mod peak_wants;

mod panes;

mod meas_layout;
mod meas_layout_saved;

mod bar_random;
mod own_panes;

mod meter_pick;

mod rig;
mod rig_sacn;
// A stopped measurement's frames judged by their rev.
mod stopped_frames;

mod clocks_lost;
mod stale_marks;
// Two rigs in one app: their ids collide, their state never mixes.
mod rigs;

mod rig_names;

mod settings_mirror;

mod drag_undo;

mod plates;

mod sim;
mod view_only;
mod walk;

/// Shift+C steps the selected measurement's colour to one no other measurement has
/// (`meas.colour`); the palette's previous colour steps back, grey last.
#[test]
fn shift_c_steps_the_selected_measurements_colour() {
    use ac2_proto::model::ColourFamily;
    let mut t = T::new();
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    // Main L (1) has colour 1, Sub (2) colour 2: the next free one is colour 3.
    match t.key("Shift+C").as_slice() {
        [
            Request::Call {
                cmd: Command::MeasColour { meas, colour },
                what,
            },
        ] => {
            assert_eq!(*meas, MeasId(1));
            assert_eq!(*colour, Some(ColourFamily::Hue { index: 2 }));
            assert_eq!(what, "Main L: colour 3");
        }
        other => panic!("{other:?}"),
    }
    match t
        .st
        .apply(Msg::Command(CommandId::PrevColour), &t.keys)
        .as_slice()
    {
        [
            Request::Call {
                cmd: Command::MeasColour { colour, .. },
                what,
            },
        ] => {
            assert_eq!(*colour, Some(ColourFamily::Neutral));
            assert_eq!(what, "Main L: grey");
        }
        other => panic!("{other:?}"),
    }
}

mod freq_zoom;
mod meas_display;
mod min_max;
mod pane_display;
mod pane_extras;
mod settings_values;

mod acted_row;
mod compared_row;
mod edit_dialogs;
mod edit_row;
mod palette_rows;
mod pane_smoothing;
