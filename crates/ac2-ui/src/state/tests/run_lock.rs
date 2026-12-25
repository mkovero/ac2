//! While a run of any kind is armed, asked for or playing, nothing of the stimulus bar can be
//! changed, by any way in, and one text says so: what the bar shows is what Enter plays.

use super::run_refused::{show, shown, starts};
use super::stim_meas::{pink, stored};
use super::*;
use crate::conn::GenRef;
use ac2_proto::model::{GenKey, GenKind, GenState, NoiseColour, Route, StimSignal, StimSpec};
use ac2_proto::samples::OneGen;
use ac2_scene::stim_bar::{BarField, BarMenu, Locked};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Sweep,
    /// A sweep of several levels.
    Sweeps,
    Dynamics,
    LevelSteps,
}

impl Kind {
    pub(super) const ALL: [Self; 4] = [Self::Sweep, Self::Sweeps, Self::Dynamics, Self::LevelSteps];

    fn call(self) -> StimCall {
        match self {
            Self::Sweep | Self::Sweeps => StimCall::SweepRun,
            Self::Dynamics => StimCall::DynamicsRun,
            Self::LevelSteps => StimCall::LevelStepsRun,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Phase {
    Arming,
    Armed,
    FireRequested,
    Playing,
}

/// A run of `kind` in `phase`; the generator's own sine −30 dBFS on output 2 waits aside.
pub(super) fn run(kind: Kind, phase: Phase) -> T {
    let (mut t, _, id) = shown(kind.call());
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == id);
        if let MeasKind::Sweep { config } = &mut m.expect("it").config.kind
            && kind == Kind::Sweeps
        {
            config.levels = vec![Dbfs(-50.0), Dbfs(-40.0)];
        }
    });
    t.pink_on(-30.0, &[1]);
    if phase == Phase::Playing {
        starts(&mut t, kind.call(), id, 3);
        return t;
    }
    t.key("Space");
    if phase != Phase::Arming {
        t.conn(ConnEvent::StimFor {
            r#gen: GenRef::meas(id),
            ev: StimEvent::Armed(armed_reply()),
        });
        let level = t.st.rig.level_now();
        t.remirror(|s| {
            s.generator.set_run(id, level, &[0]);
            s.generator.set_armed(true);
        });
    }
    if phase == Phase::FireRequested {
        assert_eq!(t.key("Enter").len(), 1, "{kind:?}");
    }
    t
}

type Way = fn(&mut T) -> Vec<Request>;

fn bar(t: &mut T, m: BarMsg) -> Vec<Request> {
    t.st.apply(Msg::Bar(m), &t.keys.clone())
}

fn command(t: &mut T, c: CommandId) -> Vec<Request> {
    t.st.apply(Msg::Command(c), &t.keys.clone())
}

/// `text` typed into `field`, left open from before the run was armed, then Enter.
fn typed(t: &mut T, field: BarField, text: &str) -> Vec<Request> {
    t.st.overlay = Overlay::Bar(BarEdit::Typing {
        field,
        text: String::new(),
        error: None,
    });
    t.text(text);
    let r = t.key("Enter");
    assert_eq!(t.st.overlay, Overlay::None);
    r
}

/// Row `index` of `menu`, left open from before the run was armed, picked with `key`.
fn picked(t: &mut T, menu: BarMenu, index: usize, key: &str) -> Vec<Request> {
    t.st.overlay = Overlay::Bar(BarEdit::Menu { menu, index });
    t.key(key)
}

const WAYS: [(&str, Way); 34] = [
    ("level: click", |t| bar(t, BarMsg::Type(BarField::Level))),
    ("level: +", |t| bar(t, BarMsg::Level(1))),
    ("level: −", |t| bar(t, BarMsg::Level(-1))),
    ("level: wheel up", |t| {
        bar(t, BarMsg::Wheel(BarField::Level, 2))
    }),
    ("level: wheel down", |t| {
        bar(t, BarMsg::Wheel(BarField::Level, -2))
    }),
    ("level: L", |t| t.key("L")),
    ("level: Up", |t| t.key("Up")),
    ("level: Down", |t| t.key("Down")),
    ("level: Shift+Up", |t| t.key("Shift+Up")),
    ("level: Shift+Down", |t| t.key("Shift+Down")),
    ("level: palette, type", |t| {
        command(t, CommandId::StimulusLevel)
    }),
    ("level: palette, up", |t| command(t, CommandId::LevelUp)),
    ("level: palette, down", |t| command(t, CommandId::LevelDown)),
    ("level: palette, 3 dB up", |t| {
        command(t, CommandId::LevelUpCoarse)
    }),
    ("level: palette, 3 dB down", |t| {
        command(t, CommandId::LevelDownCoarse)
    }),
    ("level: typed", |t| typed(t, BarField::Level, "-60")),
    ("signal: click", |t| bar(t, BarMsg::Menu(BarMenu::Signal))),
    ("signal: 0", |t| t.key("0")),
    ("signal: palette", |t| command(t, CommandId::StimulusSignal)),
    ("signal: row clicked", |t| {
        bar(t, BarMsg::Signal(SignalKind::White))
    }),
    ("signal: Enter in the menu", |t| {
        picked(t, BarMenu::Signal, 1, "Enter")
    }),
    ("frequency: click", |t| bar(t, BarMsg::Type(BarField::Freq))),
    ("frequency: wheel", |t| {
        bar(t, BarMsg::Wheel(BarField::Freq, 1))
    }),
    ("frequency: typed", |t| typed(t, BarField::Freq, "997")),
    ("bin lock: click", |t| bar(t, BarMsg::Lock)),
    ("bin lock: palette", |t| command(t, CommandId::SineLock)),
    ("band: click", |t| bar(t, BarMsg::Type(BarField::Band))),
    ("band: typed", |t| typed(t, BarField::Band, "100-10k")),
    ("period: click", |t| bar(t, BarMsg::Type(BarField::Period))),
    ("period: wheel", |t| {
        bar(t, BarMsg::Wheel(BarField::Period, 1))
    }),
    ("outputs: click", |t| bar(t, BarMsg::Menu(BarMenu::Outputs))),
    ("outputs: palette", |t| {
        command(t, CommandId::StimulusOutputs)
    }),
    ("outputs: row ticked", |t| bar(t, BarMsg::Output(1))),
    ("outputs: Space in the menu", |t| {
        picked(t, BarMenu::Outputs, 1, "Space")
    }),
];

/// All a setting could be kept in, and what the bar says of it.
fn kept(t: &T) -> String {
    let b = t.st.stim_bar();
    let s = &t.st.rig.stimulus;
    let own = (s.own_now().prefs(), &s.outputs, s.signal);
    let stored = (&t.st.prefs.stimulus, &t.st.prefs.outputs);
    let run = (&t.st.rig.armed_run, s.phase, t.st.measurements());
    format!("{own:?} {stored:?} {run:?} {b:?}")
}

#[test]
fn nothing_changes_a_run_armed_or_playing_whatever_kind_it_is() {
    for kind in Kind::ALL {
        for phase in [
            Phase::Arming,
            Phase::Armed,
            Phase::FireRequested,
            Phase::Playing,
        ] {
            for (way, act) in WAYS {
                let what = format!("{kind:?}, {phase:?}, {way}");
                let mut t = run(kind, phase);
                let before = kept(&t);
                t.st.toasts.list.clear();
                let r = act(&mut t);
                assert!(r.is_empty(), "{what}: {r:?}");
                assert_eq!(t.last_toast(), Locked::Run.text(), "{what}");
                assert_eq!(t.st.overlay, Overlay::None, "{what}");
                assert_eq!(kept(&t), before, "{what}");
            }
            let b = run(kind, phase).st.stim_bar();
            let (_, second) = b.second.expect("a second field");
            assert!(!b.minus && !b.plus, "{kind:?}, {phase:?}");
            for f in [b.signal, second, b.level, b.outputs] {
                assert!(!f.editable, "{kind:?}, {phase:?}: {f:?}");
                assert_eq!(f.tip, Locked::Run.text(), "{kind:?}, {phase:?}");
            }
        }
    }
}

/// Measurement 1's generator with `signal` on output 1, armed (playing with `firing`) and
/// shown in the bar, while a run of `kind` plays on output 3: another client's, or this
/// app's own (`own`), followed on since the link came back.
fn beside_a_run(kind: Kind, own: bool, signal: StimSignal, firing: bool) -> T {
    let mut t = run(kind, Phase::Playing);
    let run_meas = t.st.planned_meas().expect("the run's measurement");
    t.st.end_any_plan();
    if !own {
        t.st.rig.sweep.run = None;
        t.st.rig.dynamics_run.run = None;
        t.st.rig.steps_run.run = None;
    }
    let spec = StimSpec {
        signal,
        routes: vec![Route::unity(0)],
    };
    let r#gen = |meas, kind, output, firing| GenState {
        key: GenKey::Meas { meas },
        kind,
        outputs: vec![Route::unity(output)],
        played: None,
        armed: true,
        firing,
        detached: None,
    };
    let owner = ClientId(if own { "c1" } else { "c2" }.into());
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == MeasId(1));
        m.expect("measurement 1").config.stimulus = Some(spec);
        let runs = [
            s.sweep.as_mut().map(|r| &mut r.owner),
            s.dynamics.as_mut().map(|r| &mut r.owner),
            s.level_steps.as_mut().map(|r| &mut r.owner),
        ];
        for o in runs.into_iter().flatten() {
            o.clone_from(&owner);
        }
        let level = Dbfs(-20.0);
        s.generator.generators = vec![
            r#gen(run_meas, GenKind::Run { level }, 2, true),
            r#gen(MeasId(1), GenKind::Live { spec: None }, 0, firing),
        ];
    });
    let p = t.st.layout.focus;
    show(&mut t, p, PaneKind::Transfer, MeasId(1));
    t.tick(0.1);
    t
}

/// Noise or a sine the bar shows, armed or playing, is not the run's: beside a run of any
/// kind, another client's or this app's own, every way into the bar works as without one.
#[test]
fn a_run_locks_no_other_generator() {
    let noise = |colour| StimSignal::Noise {
        colour,
        band: None,
        level: Dbfs(-30.0),
    };
    let signals = [
        noise(NoiseColour::Pink),
        noise(NoiseColour::PeriodicPink {
            period: ac2_proto::units::Samples(65_536),
        }),
        StimSignal::Sine {
            freq: Hz(1000.0),
            on_bin: false,
            level: Dbfs(-30.0),
        },
    ];
    for kind in Kind::ALL {
        for (own, firing) in [(false, false), (false, true), (true, false), (true, true)] {
            let what = format!("{kind:?}, own {own}, playing {firing}");
            for (way, act) in WAYS {
                let mut acted = false;
                for signal in signals {
                    let mut t = beside_a_run(kind, own, signal, firing);
                    t.st.toasts.list.clear();
                    let r = act(&mut t);
                    let said = t.st.toasts.list.iter().map(|t| t.text.as_str());
                    let locked = said.into_iter().any(|s| s == Locked::Run.text());
                    assert!(!locked, "{what}, {way}");
                    acted |= !r.is_empty() || t.st.overlay != Overlay::None;
                }
                assert!(acted, "{what}, {way}: nothing");
            }
            let mut t = beside_a_run(kind, own, signals[0], firing);
            let b = t.st.stim_bar();
            assert_eq!(b.level.text, "−30.0 dBFS", "{what}");
            let (_, second) = b.second.expect("a band");
            assert!(b.minus && b.plus, "{what}");
            for f in [b.signal, second, b.level, b.outputs] {
                assert!(f.editable, "{what}: {f:?}");
                assert_ne!(f.tip, Locked::Run.text(), "{what}");
            }
            let r = t.key("Down");
            assert_eq!(stored(&r), [(MeasId(1), Some(pink(-31.0, &[0])))], "{what}");

            // The run's own generator shown: locked, whoever plays it.
            let run_meas = match kind {
                Kind::Sweep | Kind::Sweeps => {
                    t.st.daemon().and_then(|d| d.sweep.as_ref()).map(|r| r.meas)
                }
                Kind::Dynamics => {
                    t.st.daemon()
                        .and_then(|d| d.dynamics.as_ref())
                        .map(|r| r.meas)
                }
                Kind::LevelSteps => {
                    t.st.daemon()
                        .and_then(|d| d.level_steps.as_ref())
                        .map(|r| r.meas)
                }
            };
            let pane = match kind {
                Kind::Dynamics => PaneKind::Dynamics,
                _ => PaneKind::Distortion,
            };
            let p = t.st.layout.focus;
            show(&mut t, p, pane, run_meas.expect("the run"));
            t.tick(0.1);
            assert_eq!(t.st.bar_locked(false), Some(Locked::Run), "{what}");
            assert_eq!(t.st.stim_bar().level.tip, Locked::Run.text(), "{what}");
        }
    }
}

/// What Enter plays, as its measurement is stored, is what the bar and its hint name.
#[test]
fn an_armed_run_shows_what_enter_plays() {
    for (kind, level, outputs) in [
        (Kind::Sweep, "−50.0 dBFS", "out 1"),
        (Kind::Sweeps, "−50.0, −40.0 dBFS", "out 1"),
        (Kind::Dynamics, "−14.0 dBFS", "out 1"),
        (Kind::LevelSteps, "−40.0, −20.0, −12.0 dBFS", "out 1"),
    ] {
        let mut t = run(kind, Phase::Armed);
        let b = t.st.stim_bar();
        assert_eq!(b.level.text, level, "{kind:?}");
        assert_eq!(b.outputs.text, outputs, "{kind:?}");
        let top = level.rsplit(", ").next().expect("a level");
        let top = top.trim_end_matches(" dBFS").trim_end_matches(".0");
        assert!(b.hint_tip.contains(top), "{kind:?}: {}", b.hint_tip);
        let r = t.key("Enter");
        assert!(
            matches!(
                r.as_slice(),
                [Request::Sweep { .. }
                    | Request::DynamicsRun { .. }
                    | Request::LevelStepsRun { .. }]
            ),
            "{kind:?}: {r:?}"
        );
    }
}
