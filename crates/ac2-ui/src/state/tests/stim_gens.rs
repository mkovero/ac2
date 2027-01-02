//! Several generators at once: the bar shows the focused measurement's, Space and Enter
//! act on that one alone, and the others play on.

use super::stim_live::stim;
use super::stim_meas::pink;
use super::*;
use crate::conn::GenRef;
use ac2_proto::model::{GenKey, GenKind, GenState, Route};

/// Measurement `id`'s generator, pink at `db` on `outputs`, armed (playing with `firing`).
pub(super) fn meas_gen(id: u32, db: f64, outputs: &[u16], firing: bool) -> GenState {
    GenState {
        key: GenKey::Meas { meas: MeasId(id) },
        kind: GenKind::Live {
            spec: Some(pink(db, outputs)),
        },
        outputs: outputs.iter().copied().map(Route::unity).collect(),
        played: None,
        armed: true,
        firing,
        detached: None,
    }
}

/// The mirror with exactly `gens` on the rig.
pub(super) fn gens(t: &mut T, gens: Vec<GenState>) -> Vec<Request> {
    t.remirror(|s| s.generator.generators = gens)
}

pub(super) fn stops(r: &[Request]) -> Vec<GenRef> {
    r.iter()
        .filter_map(|x| match x {
            Request::StimStopGen(g) => Some(*g),
            _ => None,
        })
        .collect()
}

#[test]
fn focus_moves_while_one_plays_and_the_bar_shows_the_other() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(&mut t, vec![meas_gen(1, -30.0, &[0], true)]);
    assert_eq!(t.st.bar_gen(), GenRef::meas(MeasId(1)));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    t.go(PaneKind::Spectrum);
    assert_eq!(t.st.bar_gen(), GenRef::meas(MeasId(2)));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    let b = t.st.stim_bar();
    assert_eq!(b.source.map(|f| f.text).as_deref(), Some("Sub · defaults"));
    assert_eq!(b.gen_chips.len(), 1, "{:?}", b.gen_chips);
    assert_eq!(b.gen_chips[0].name, "Main L");
    // Back: the bar shows the one playing again.
    t.go(PaneKind::Transfer);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
}

#[test]
fn space_and_enter_act_on_another_clients_generator() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(&mut t, vec![meas_gen(1, -30.0, &[0], false)]);
    let r = t.key("Enter");
    assert!(
        matches!(r.as_slice(), [Request::StimFire(g)] if *g == GenRef::meas(MeasId(1))),
        "{r:?}"
    );
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(&mut t, vec![meas_gen(1, -30.0, &[0], true)]);
    assert_eq!(stops(&t.key("Space")), [GenRef::meas(MeasId(1))]);
}

#[test]
fn the_badge_stop_stops_one_generator() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(
        &mut t,
        vec![
            meas_gen(1, -30.0, &[0], true),
            meas_gen(2, -40.0, &[1], true),
        ],
    );
    let r = super::stim_live::bar(&mut t, BarMsg::Badge);
    assert_eq!(stops(&r), [GenRef::meas(MeasId(1))]);
    assert!(!r.iter().any(|x| matches!(x, Request::StimStop)), "{r:?}");
}

#[test]
fn esc_stops_every_generator_of_the_shown_rig() {
    let mut t = T::new();
    gens(
        &mut t,
        vec![
            meas_gen(1, -30.0, &[0], true),
            meas_gen(2, -40.0, &[1], false),
        ],
    );
    let r = t.key("Escape");
    assert!(matches!(r.as_slice(), [Request::StimStop]), "{r:?}");
}

#[test]
fn shift_esc_stops_every_rig() {
    let mut t = T::new();
    gens(&mut t, vec![meas_gen(2, -40.0, &[1], true)]);
    let r = t.key("Shift+Escape");
    assert!(r.iter().any(|x| matches!(x, Request::StimStop)), "{r:?}");
}

#[test]
fn rows_are_orange_armed_and_red_firing() {
    use ac2_scene::top_bar::Tone;
    let mut t = T::new();
    gens(
        &mut t,
        vec![
            meas_gen(1, -30.0, &[0], false),
            meas_gen(2, -40.0, &[1], true),
        ],
    );
    let tone = |t: &T, id: u32| {
        t.st.meas_rows()
            .into_iter()
            .find(|r| r.id == MeasId(id))
            .and_then(|r| r.gen_tone)
    };
    assert_eq!(tone(&t, 1), Some(Tone::Warn));
    assert_eq!(tone(&t, 2), Some(Tone::Fault));
}

#[test]
fn a_listening_measurement_row_is_plain() {
    let mut t = T::new();
    gens(&mut t, vec![meas_gen(1, -30.0, &[0], true)]);
    let row = t.st.meas_rows().into_iter().find(|r| r.id == MeasId(2));
    assert_eq!(row.expect("Sub's row").gen_tone, None);
}

#[test]
fn output_owned_refusal_names_output_and_owner() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    t.key("Space");
    t.conn(ConnEvent::StimFor {
        r#gen: GenRef::meas(MeasId(1)),
        ev: StimEvent::Failed {
            why: StimRefusal::OutputOwned {
                output: 1,
                owner: GenKey::Meas { meas: MeasId(2) },
            },
            call: StimCall::Arm,
            msg: "owned".into(),
        },
    });
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_bar::output_owned("output 2", Some("Sub"))
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
}

#[test]
fn a_late_stop_reply_of_one_key_leaves_anothers_arm() {
    let mut t = T::new();
    t.go(PaneKind::Spectrum);
    gens(&mut t, vec![meas_gen(2, -40.0, &[1], true)]);
    // Sub's stopped from its chip-less bar, then focus on Main L, which arms.
    assert_eq!(stops(&t.key("Space")), [GenRef::meas(MeasId(2))]);
    t.go(PaneKind::Transfer);
    assert!(
        t.key("Space")
            .iter()
            .any(|x| matches!(x, Request::StimArm { .. })),
    );
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Arming);
    // Sub's stop answers late: Main L's arm is still on its way.
    t.conn(ConnEvent::StimFor {
        r#gen: GenRef::meas(MeasId(2)),
        ev: StimEvent::Stopped(None),
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Arming);
    t.conn(ConnEvent::StimFor {
        r#gen: GenRef::meas(MeasId(1)),
        ev: StimEvent::Armed(armed_reply()),
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
}

#[test]
fn after_reconnect_an_armed_measurement_fires_under_the_new_lease() {
    let mut t = T::new();
    t.go(PaneKind::Transfer);
    gens(&mut t, vec![meas_gen(1, -30.0, &[0], false)]);
    // A new link: nothing of the old one's is answered; the mirror still shows it armed.
    let s = t.st.daemon().cloned().expect("a daemon state");
    t.connect(s);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    let r = t.key("Enter");
    assert!(
        matches!(r.as_slice(), [Request::StimFire(g)] if *g == GenRef::meas(MeasId(1))),
        "{r:?}"
    );
}

#[test]
fn a_run_starts_beside_a_playing_generator_and_space_does_not_stop_the_other() {
    let mut t = T::new();
    super::sweep::sweep_once(&mut t);
    t.go(PaneKind::Transfer);
    gens(&mut t, vec![meas_gen(1, -30.0, &[0], true)]);
    t.go(PaneKind::Distortion);
    assert!(t.st.sweep_view());
    let r = t.key("Space");
    assert!(stops(&r).is_empty(), "{r:?}");
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::StimArm { meas: Some(_), .. })),
        "{r:?}"
    );
    // The second Space disarms the sweep's alone.
    stim(&mut t, StimEvent::Armed(armed_reply()));
    let r = t.key("Space");
    assert!(!stops(&r).contains(&GenRef::meas(MeasId(1))), "{r:?}");
}

/// A level step while a measurement's generator plays is stored with the measurement (the
/// daemon applies it to the generator), whether it kept a stimulus before or had the rig's
/// own stored with it at Space: the level the bar shows is the level played.
#[test]
fn a_level_step_while_playing_is_stored_with_the_measurement() {
    use super::stim_meas::{keeps, stored};
    for kept in [Some(pink(-30.0, &[0])), None] {
        let mut t = T::new();
        t.pink_at(-40.0);
        t.go(PaneKind::Transfer);
        keeps(&mut t, 1, kept.clone());
        let r = t.key("Space");
        let at = if kept.is_some() {
            assert!(stored(&r).is_empty(), "{r:?}");
            -30.0
        } else {
            // Stored before the arm, with it.
            let store = r.iter().find_map(|x| match x {
                Request::StimArm { store: Some(c), .. } => Some(stored(&[Request::Call {
                    cmd: (**c).clone(),
                    what: String::new(),
                }])),
                _ => None,
            });
            assert_eq!(store, Some(vec![(MeasId(1), Some(pink(-40.0, &[0])))]));
            -40.0
        };
        stim(&mut t, StimEvent::Armed(armed_reply()));
        keeps(&mut t, 1, Some(pink(at, &[0])));
        t.key("Enter");
        stim(&mut t, StimEvent::Fired(taken()));
        gens(&mut t, vec![meas_gen(1, at, &[0], true)]);
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
        let r = t.key("Down");
        assert_eq!(
            stored(&r),
            [(MeasId(1), Some(pink(at - 1.0, &[0])))],
            "kept {kept:?}: {r:?}"
        );
    }
}

/// Sweep 1 (measurement 5) under way with nothing set up any more, as after a link found
/// again: the bar shows Main L, whose generator plays, as Sub's does.
fn run_beside_playing() -> T {
    let mut t = T::new();
    super::sweep::sweep_once(&mut t);
    stim(&mut t, StimEvent::Stopped(None));
    t.go(PaneKind::Transfer);
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    gens(
        &mut t,
        vec![
            meas_gen(1, -30.0, &[0], true),
            meas_gen(2, -40.0, &[1], true),
        ],
    );
    assert_eq!(t.st.bar_gen(), GenRef::meas(MeasId(1)));
    t.st.rig.sweep.run = Some(SweepId(9));
    t
}

/// The daemon's word that run 9 failed.
fn run_fails(t: &mut T) -> Vec<Request> {
    t.remirror(|s| {
        let r = s.sweep.as_mut().expect("the last run");
        r.id = SweepId(9);
        r.status = ac2_proto::model::SweepStatus::Failed {
            reason: ac2_proto::model::SweepFailure::NoReference,
            msg: "no sweep".into(),
            traces: Vec::new(),
            missing: Vec::new(),
        };
    })
}

/// A run's end stops the run's own generator while the bar shows another, which plays on.
#[test]
fn a_runs_end_stops_its_own_generator_behind_the_bar() {
    let mut t = run_beside_playing();
    let r = run_fails(&mut t);
    assert_eq!(stops(&r), [GenRef::meas(MeasId(5))], "{r:?}");
    assert!(!r.iter().any(|x| matches!(x, Request::StimStop)), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    t.conn(ConnEvent::StimFor {
        r#gen: GenRef::meas(MeasId(5)),
        ev: StimEvent::Stopped(None),
    });
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    // Space still stops the shown one, and says so.
    assert_eq!(stops(&t.key("Space")), [GenRef::meas(MeasId(1))]);
}

/// Armed again behind the bar before the run's end was seen: that arm stays.
#[test]
fn a_runs_end_leaves_its_generator_armed_again_behind_the_bar() {
    let mut t = run_beside_playing();
    t.st.rig.due.gens.parked.insert(
        GenRef::meas(MeasId(5)),
        crate::state::stim_gens::KeyDue {
            phase: StimPhase::Arming,
            arms_due: 1,
            rev: None,
        },
    );
    let r = run_fails(&mut t);
    assert!(stops(&r).is_empty(), "{r:?}");
}
