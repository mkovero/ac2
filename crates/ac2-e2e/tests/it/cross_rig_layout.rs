//! A measurement of the rig not shown keeps its panes: two paired network-mode daemons, one
//! app holding both, the rows clicked as the list sends them.

use crate::cross_rig::{config, device, net_endpoints, rig, stream};
use crate::harness::{NAME, R};
use ac2_client::Client;
use ac2_proto::model::{
    MeasConfig, MeasKind, MeasScope, PaneLayout, RigPeer, SpectrumConfig, SpectrumDisplay,
};
use ac2_proto::units::{MeasId, RigId};
use ac2_proto::{Command, ReplyBody};
use ac2_scene::meas_list::TreeKey;
use ac2_ui::conn::{Conn, Target};
use ac2_ui::keys::{Chord, Keymap};
use ac2_ui::state::{AppState, DragItem, DragMsg, DropTarget, Msg, PaneId};
use ac2_zmq::KeyPair;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The app on both rigs, one link each, by slot.
struct App {
    st: AppState,
    keys: Keymap,
    links: Vec<(u32, Conn)>,
    now_s: f64,
}

/// Both rigs paired, two spectra on each, and the app on them, kettu shown.
struct Two {
    app: App,
    kettu: RigId,
    pupu: RigId,
    /// Kettu's and pupu's two measurements.
    kettus: [MeasId; 2],
    pupus: [MeasId; 2],
    _daemons: [ac2d::Handle; 2],
    _dir: tempfile::TempDir,
}

impl App {
    fn send(&mut self, m: Msg) {
        let mut reqs = self.st.update(m, &self.keys);
        reqs.extend(self.st.sync_link());
        for (rig, r) in reqs {
            let slot = self.st.find_rig(rig).expect("a rig held").slot;
            let (_, c) = self
                .links
                .iter()
                .find(|(s, _)| *s == slot)
                .expect("its link");
            c.send(r);
        }
    }

    fn key(&mut self, chord: &str) {
        self.send(Msg::Key(Chord::parse(chord).expect("a chord")));
    }

    /// A click on `meas`'s row in `rig`'s part of the list.
    fn click(&mut self, rig: RigId, meas: MeasId) {
        self.send(Msg::OnRig(rig, Box::new(Msg::SelectMeas(meas))));
        assert_eq!(self.st.active(), rig, "the row's rig is shown");
        assert_eq!(self.st.rig.selected, Some(meas));
    }

    fn drop_row(&mut self, rig: RigId, meas: MeasId, pane: PaneId) {
        let key = TreeKey::Meas(meas);
        self.send(Msg::RowDrag(DragMsg::Start(DragItem::Row { rig, key })));
        let over = DropTarget { pane, edge: None };
        self.send(Msg::RowDrag(DragMsg::Over(Some(over))));
        self.send(Msg::RowDrag(DragMsg::Drop));
    }

    /// One pass of the window: what the links brought, then a frame's tick.
    fn pump(&mut self) {
        for i in 0..self.links.len() {
            let slot = self.links[i].0;
            for e in self.links[i].1.drain() {
                let id = self.st.rig_in_slot(slot).expect("the slot's rig").id;
                self.send(Msg::Conn(id, Box::new(e)));
            }
        }
        self.now_s += 0.02;
        self.send(Msg::Tick {
            now_s: self.now_s,
            dt_s: 0.02,
        });
        std::thread::sleep(Duration::from_millis(20));
    }

    fn until(&mut self, what: &str, cond: impl Fn(&AppState) -> bool) -> R {
        let end = Instant::now() + Duration::from_secs(20);
        while !cond(&self.st) {
            if Instant::now() > end {
                let toasts: Vec<_> = self.st.toasts.list.iter().map(|t| &t.text).collect();
                return Err(format!("timed out waiting for {what}; toasts {toasts:?}").into());
            }
            self.pump();
        }
        Ok(())
    }

    /// Passes for `s` seconds: a gesture rests and what was sent is answered.
    fn rest(&mut self, s: f64) {
        let end = self.now_s + s;
        while self.now_s < end {
            self.pump();
        }
    }
}

/// `meas`'s layout as `rig`'s daemon has it.
fn stored(s: &AppState, rig: RigId, meas: MeasId) -> Option<PaneLayout> {
    let d = s.find_rig(rig)?.daemon()?;
    d.measurements.iter().find(|m| m.id == meas)?.layout.clone()
}

fn two() -> R<Two> {
    let dir = tempfile::tempdir()?;
    let app = KeyPair::generate()?;
    let keys = [KeyPair::generate()?, KeyPair::generate()?];
    let kettu = rig(dir.path(), "kettu", device(0.0)?, &app, &keys[0])?;
    let pupu = rig(dir.path(), "pupu", device(0.0)?, &app, &keys[1])?;
    let rt = tokio::runtime::Runtime::new()?;
    let mut clients = Vec::new();
    for h in [&kettu, &pupu] {
        let c = rt.block_on(Client::connect(config(h, &app, "e2e setup")?))?;
        rt.block_on(c.wait_synced(Duration::from_secs(10)))?;
        clients.push(c);
    }
    let ids = [clients[0].welcome().rig_id, clients[1].welcome().rig_id];
    let names = ["kettu", "pupu"];
    let mut made = Vec::new();
    for (i, c) in clients.iter().enumerate() {
        let other = 1 - i;
        let call = |cmd: Command| -> R<ReplyBody> { Ok(rt.block_on(c.call(cmd))?) };
        call(Command::AuthAdmitRig {
            key: keys[other].public.to_z85(),
            rig_id: ids[other],
            name: names[other].into(),
        })?;
        call(Command::RigPair {
            peer: RigPeer {
                rig: ids[other],
                name: names[other].into(),
                ctrl: net_endpoints([&kettu, &pupu][other]).0,
                key: keys[other].public.to_z85(),
                shared_clock: false,
            },
        })?;
        call(Command::StreamOpen {
            config: stream(vec![0, 1], Vec::new()),
        })?;
        for input in [0, 1] {
            let ReplyBody::Measurement(m) = call(Command::MeasCreate {
                config: MeasConfig {
                    scope: MeasScope::Session,
                    name: format!("Spectrum {}", input + 1),
                    kind: MeasKind::Spectrum {
                        config: SpectrumConfig::on_input(input),
                    },
                    stimulus: None,
                },
            })?
            else {
                return Err("no measurement".into());
            };
            call(Command::MeasStart { meas: m.id })?;
            made.push(m.id);
        }
    }
    let mut st = AppState::default();
    let slots = [
        st.rig.slot,
        st.add_rig("pupu".into(), Some((ids[1], "pupu".into())), None),
    ];
    let mut links = Vec::new();
    for (slot, h) in slots.into_iter().zip([&kettu, &pupu]) {
        let target = Target {
            config: config(h, &app, NAME)?,
            describe: "a rig".into(),
        };
        links.push((slot, Conn::start(target, Arc::new(|| {}))?));
    }
    let mut app = App {
        st,
        keys: Keymap::default(),
        links,
        now_s: 0.0,
    };
    let [k, p] = ids;
    app.until("both rigs' measurements, paired", |s| {
        [k, p].iter().all(|r| {
            s.rig_in_reach(*r)
                && s.find_rig(*r)
                    .and_then(|r| r.daemon())
                    .is_some_and(|d| d.measurements.len() == 2 && d.stream.open.is_some())
        })
    })?;
    Ok(Two {
        app,
        kettu: k,
        pupu: p,
        kettus: [made[0], made[1]],
        pupus: [made[2], made[3]],
        _daemons: [kettu, pupu],
        _dir: dir,
    })
}

/// `x`'s row chosen, its screen two panes: its own and, below, one showing `y`, focused.
fn two_panes(t: &mut Two, rig: RigId, x: MeasId, y: MeasId) -> R {
    t.app.click(rig, x);
    t.app.rest(0.5);
    t.app.key("N");
    let below = *t.app.st.visible_panes().last().ok_or("a pane")?;
    t.app.drop_row(rig, y, below);
    t.app.send(Msg::FocusPane(below));
    t.app.rest(0.5);
    assert_eq!(t.app.st.visible_panes().len(), 2);
    Ok(())
}

/// Another row clicked, then `meas`'s again: its panes are as they were left, on screen and
/// on its daemon.
fn comes_back(t: &mut Two, rig: RigId, meas: MeasId, away: (RigId, MeasId), what: &str) {
    let left = t.app.st.pane_layout();
    t.app.click(away.0, away.1);
    t.app.rest(1.0);
    t.app.click(rig, meas);
    t.app.rest(1.0);
    assert!(t.app.st.pane_layout() == left, "{what}: on screen as left");
    assert!(
        stored(&t.app.st, rig, meas) == Some(left),
        "{what}: stored as left"
    );
}

/// Each rig's measurement in turn, left for its neighbour and for the other rig.
fn each_rig(t: &Two) -> [(RigId, [MeasId; 2], (RigId, MeasId)); 2] {
    [
        (t.pupu, t.pupus, (t.kettu, t.kettus[0])),
        (t.kettu, t.kettus, (t.pupu, t.pupus[0])),
    ]
}

#[test]
fn slow_a_pane_closed_stays_closed_on_either_rig() -> R {
    let mut t = two()?;
    for (rig, [x, y], other) in each_rig(&t) {
        for away in [(rig, y), other] {
            two_panes(&mut t, rig, x, y)?;
            comes_back(&mut t, rig, x, away, "split");
            let theirs = stored(&t.app.st, other.0, other.1);
            let below = *t.app.st.visible_panes().last().ok_or("a pane")?;
            t.app.send(Msg::FocusPane(below));
            t.app.key("Q");
            assert_eq!(t.app.st.visible_panes().len(), 1);
            comes_back(&mut t, rig, x, away, "closed");
            assert_eq!(t.app.st.visible_panes().len(), 1);
            if theirs.is_some() {
                assert!(
                    stored(&t.app.st, other.0, other.1) == theirs,
                    "the other rig's layout is its own"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn slow_a_level_range_stays_on_either_rig() -> R {
    let mut t = two()?;
    for (rig, [x, y], other) in each_rig(&t) {
        two_panes(&mut t, rig, x, y)?;
        for away in [(rig, y), other] {
            let below = *t.app.st.visible_panes().last().ok_or("a pane")?;
            t.app.send(Msg::FocusPane(below));
            t.app.key("Ctrl+I");
            t.app.rest(1.0);
            comes_back(&mut t, rig, x, away, "level range");
        }
    }
    Ok(())
}

/// The chosen measurement's own pane closed beside one showing its neighbour: the
/// neighbour's pane alone comes back, and so does a level range set on it after.
#[test]
fn slow_a_closed_own_pane_stays_closed_on_either_rig() -> R {
    let mut t = two()?;
    for (rig, [x, y], other) in each_rig(&t) {
        two_panes(&mut t, rig, x, y)?;
        let theirs = stored(&t.app.st, other.0, other.1);
        let own = t.app.st.visible_panes()[0];
        t.app.send(Msg::FocusPane(own));
        t.app.key("Q");
        for away in [(rig, y), other] {
            comes_back(&mut t, rig, x, away, "own pane closed");
            let panes = t.app.st.visible_panes();
            assert_eq!(panes.len(), 1);
            assert_eq!(t.app.st.pane_meas(panes[0]).map(|m| m.id), Some(y));
            t.app.key("Ctrl+I");
            t.app.rest(1.0);
            comes_back(&mut t, rig, x, away, "level range on what is left");
        }
        if theirs.is_some() {
            assert!(
                stored(&t.app.st, other.0, other.1) == theirs,
                "the other rig's layout is its own"
            );
        }
    }
    Ok(())
}

/// `meas`'s display settings as `rig`'s daemon has them.
fn display(s: &AppState, rig: RigId, meas: MeasId) -> Option<SpectrumDisplay> {
    let d = s.find_rig(rig)?.daemon()?;
    let m = d.measurements.iter().find(|m| m.id == meas)?;
    m.config.kind.display().copied()
}

/// The colour map set on a spectrograph of the rig not shown is that measurement's: other
/// settings, another row and its own rig shown leave it, and no other measurement takes it.
#[test]
fn a_spectrographs_colours_stay_on_the_rig_not_shown() -> R {
    let mut t = two()?;
    let (rig, [x, y], away, z) = (t.pupu, t.pupus, t.kettu, t.kettus[0]);
    let was = [(rig, y), (away, z)].map(|(r, m)| display(&t.app.st, r, m));
    t.app.click(away, z);
    t.app.key("N");
    let below = *t.app.st.visible_panes().last().ok_or("a pane")?;
    t.app.drop_row(rig, x, below);
    t.app.send(Msg::FocusPane(below));
    assert_eq!(t.app.st.active(), away, "the other rig stays shown");
    t.app.key("G");
    assert!(t.app.st.layout.focused().shows_spectrograph());
    let plain = SpectrumDisplay::default();
    t.app.key("Shift+C");
    t.app.until("its colour map", |s| {
        display(s, rig, x).is_some_and(|d| d.spectrograph_colours != plain.spectrograph_colours)
    })?;
    let set = display(&t.app.st, rig, x).ok_or("its display")?;
    t.app.key("Shift+B");
    t.app.until("its time span", |s| {
        display(s, rig, x).is_some_and(|d| d.spectrograph_span_s != plain.spectrograph_span_s)
    })?;
    let now = display(&t.app.st, rig, x).ok_or("its display")?;
    assert_eq!(now.spectrograph_colours, set.spectrograph_colours);
    for (r, m) in [(rig, y), (rig, x), (away, z), (rig, x)] {
        t.app.click(r, m);
        t.app.rest(0.2);
        assert_eq!(display(&t.app.st, rig, x), Some(now));
    }
    let others = [(rig, y), (away, z)].map(|(r, m)| display(&t.app.st, r, m));
    assert_eq!(others, was, "the others keep theirs");
    Ok(())
}
