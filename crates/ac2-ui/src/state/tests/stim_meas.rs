//! A live measurement's stored stimulus in the bar: shown and edited at idle, frozen while
//! armed or playing, stored once the daemon takes it, the rig's own settings set aside.

use super::stim_live::{at, bar, daemon_holds, levels, stim};
use super::*;
use ac2_proto::model::{NoiseColour, Route, StimSignal, StimSpec};
use ac2_proto::samples::OneGen;

pub(super) fn pink(db: f64, outputs: &[u16]) -> StimSpec {
    StimSpec {
        signal: StimSignal::Noise {
            colour: NoiseColour::Pink,
            band: None,
            level: Dbfs(db),
        },
        routes: outputs.iter().copied().map(Route::unity).collect(),
    }
}

/// Measurement `id` keeping `st`, as the daemon's next mirror shows it.
pub(super) fn keeps(t: &mut T, id: u32, st: Option<StimSpec>) -> Vec<Request> {
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == MeasId(id));
        m.expect("measurement").config.stimulus = st;
    })
}

/// The stimulus each `meas.update` in `r` stores, by measurement.
pub(super) fn stored(r: &[Request]) -> Vec<(MeasId, Option<StimSpec>)> {
    calls(r)
        .into_iter()
        .filter_map(|(c, _)| match c {
            Command::MeasUpdate { meas, config, .. } => Some((*meas, config.stimulus.clone())),
            _ => None,
        })
        .collect()
}

pub(super) fn source(t: &T) -> Option<String> {
    t.st.stim_bar().source.map(|f| f.text)
}

pub(super) fn armed(t: &mut T) -> Vec<Request> {
    let r = t.key("Space");
    assert!(
        r.iter().any(|r| matches!(r, Request::StimArm { .. })),
        "{r:?}"
    );
    stim(t, StimEvent::Armed(armed_reply()))
}

/// Idle, the bar shows the focused pane's measurement's stimulus and names it; an edit is
/// stored with it by `meas.update`, and the rig's own settings stay as they were.
#[test]
fn idle_the_bar_shows_and_edits_the_focused_measurements_stimulus() {
    let mut t = T::new();
    t.pink_at(-40.0);
    keeps(&mut t, 1, Some(pink(-30.0, &[1])));
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    assert_eq!(t.st.rig.stimulus.outputs, vec![1]);
    let prefs = t.st.prefs.stimulus.get(&RIG).copied();
    let r = t.key("Up");
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-29.0, &[1])))]);
    assert!(!r.iter().any(|r| set_level(r).is_some()), "{r:?}");
    assert_eq!(t.st.prefs.stimulus.get(&RIG).copied(), prefs);
    // The selected measurement's, when the focused pane shows none that keeps one.
    t.go(PaneKind::Spl);
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys.clone());
    keeps(&mut t, 2, Some(pink(-35.0, &[0])));
    assert_eq!(source(&t).as_deref(), Some("Sub"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-35.0));
}

/// The bar shows no trims: an edit of the measurement's stimulus keeps the trim of each
/// output it still plays on, as the measurement stores it.
#[test]
fn an_edit_keeps_the_stored_trims() {
    let mut t = T::new();
    let mut st = pink(-30.0, &[0, 1]);
    st.routes[1].trim = ac2_proto::units::Db(-6.0);
    keeps(&mut t, 1, Some(st.clone()));
    assert_eq!(t.st.rig.stimulus.outputs, vec![0, 1]);
    let r = t.key("Up");
    let mut want = st;
    want.signal = StimSignal::Noise {
        colour: NoiseColour::Pink,
        band: None,
        level: Dbfs(-29.0),
    };
    assert_eq!(stored(&r), [(MeasId(1), Some(want))]);
}

/// A refused store says why, and the bar shows what the measurement still holds.
#[test]
fn a_refused_store_leaves_the_bar_on_the_measurements_value() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    let r = t.key("Up");
    let (cmd, what) = calls(&r)[0];
    let meas = crate::conn::meas_edit_target(cmd).expect("a meas edit");
    t.conn(ConnEvent::MeasEdited {
        meas,
        what: what.to_owned(),
        link: t.st.rig.meas_edits.link(),
        result: Err(crate::conn::MeasRefusal::Failed(
            "above the max level".into(),
        )),
    });
    t.tick(1.0);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    assert!(
        t.last_toast().contains("above the max level"),
        "{}",
        t.last_toast()
    );
}

/// A measurement keeping none shows the rig's own settings: an idle edit sends no
/// `meas.update` and is remembered as the rig's; Space arms them and, once the arm is
/// taken, stores them with the measurement.
#[test]
fn a_measurement_keeping_none_shows_the_rigs_own_until_an_arm_stores_them() {
    let mut t = T::new();
    t.pink_at(-40.0);
    assert_eq!(source(&t).as_deref(), Some("Main L · rig settings"));
    let r = t.key("Up");
    assert!(stored(&r).is_empty(), "{r:?}");
    assert_eq!(
        t.st.prefs.stimulus.get(&RIG).map(|p| p.level),
        Some(Dbfs(-39.0))
    );
    let r = armed(&mut t);
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-39.0, &[0])))]);
}

/// With no live measurement focused or selected, the bar is the rig's own and names none.
#[test]
fn with_no_live_measurement_the_bar_is_the_rigs_own() {
    let mut t = T::new();
    t.remirror(|s| s.measurements.clear());
    assert_eq!(source(&t), None);
    let r = t.key("Up");
    assert!(stored(&r).is_empty(), "{r:?}");
}

/// A stored level above the max level in force refuses the arm, never lowered.
#[test]
fn a_stored_level_above_the_max_refuses_the_arm() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-5.0, &[0])));
    let r = t.key("Space");
    assert!(
        !r.iter().any(|r| matches!(r, Request::StimArm { .. })),
        "{r:?}"
    );
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-5.0));
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_bar::stored_above_max("Main L", Dbfs(-5.0), Dbfs(-10.0))
    );
}

/// A stored sine the stream's rate cannot carry refuses the arm, never refitted.
#[test]
fn a_stored_sine_past_half_the_rate_refuses_the_arm() {
    let mut t = T::new();
    let st = StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(30_000.0),
            on_bin: false,
            level: Dbfs(-30.0),
        },
        ..pink(-30.0, &[0])
    };
    keeps(&mut t, 1, Some(st));
    let r = t.key("Space");
    assert!(
        !r.iter().any(|r| matches!(r, Request::StimArm { .. })),
        "{r:?}"
    );
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(30_000.0));
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_bar::stored_misfits("Main L", 48_000)
    );
}

/// Armed, focus and selection change nothing and send nothing; an edit goes to the
/// generator and, once taken, is stored with the armed-from measurement. Another client's
/// edit of it changes neither the generator nor the bar.
#[test]
fn armed_the_bar_stays_with_the_armed_from_measurement() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    keeps(&mut t, 2, Some(pink(-20.0, &[1])));
    assert!(stored(&armed(&mut t)).is_empty());
    let r = t.go_and(PaneKind::Spectrum);
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    let r = t.key("Down");
    assert_eq!(r.iter().filter_map(set_level).collect::<Vec<_>>(), [-31.0]);
    assert!(stored(&r).is_empty());
    let r = stim(&mut t, StimEvent::Set(taken()));
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-31.0, &[0])))]);
    // Another client's edit of it.
    let r = keeps(&mut t, 1, Some(pink(-12.0, &[0])));
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-31.0));
}

/// The armed-from measurement deleted: the bar says so and edits go to the generator only.
#[test]
fn a_deleted_armed_from_measurement_leaves_edits_to_the_generator() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    armed(&mut t);
    t.remirror(|s| s.measurements.retain(|m| m.id != MeasId(1)));
    assert_eq!(source(&t).as_deref(), Some("Main L · deleted"));
    t.key("Down");
    let r = stim(&mut t, StimEvent::Set(taken()));
    assert!(stored(&r).is_empty(), "{r:?}");
}

/// After a stop the bar follows the focused pane again; with none keeping a stimulus the
/// rig's own settings are back as they were before the arm.
#[test]
fn after_a_stop_the_bar_follows_focus_and_the_rigs_own_come_back() {
    let mut t = T::new();
    t.pink_at(-40.0);
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    keeps(&mut t, 2, Some(pink(-20.0, &[1])));
    armed(&mut t);
    t.go_and(PaneKind::Spectrum);
    t.key("Space");
    stim(&mut t, StimEvent::Stopped(None));
    t.tick(1.0);
    assert_eq!(source(&t).as_deref(), Some("Sub"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-20.0));
    t.remirror(|s| s.measurements.clear());
    assert_eq!(source(&t), None);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-40.0));
}

/// Bar messages edit the shown measurement the same way keys do.
#[test]
fn a_bar_step_is_stored_with_the_measurement() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    let r = bar(&mut t, BarMsg::Level(1));
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-29.0, &[0])))]);
}

/// A store that is done says nothing (the bar shows what was stored); one refused says
/// why, under the measurement's name.
#[test]
fn a_store_done_says_nothing_and_one_refused_says_why() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    let toasts = t.st.toasts.list.len();
    let refused = crate::conn::MeasRefusal::Failed("no".into());
    for result in [Ok(None), Err(refused)] {
        let r = bar(&mut t, BarMsg::Level(1));
        let what: Vec<_> = calls(&r).into_iter().map(|(_, w)| w.to_owned()).collect();
        assert_eq!(what.len(), 1, "{r:?}");
        let said = result.is_err();
        t.conn(ConnEvent::MeasEdited {
            meas: MeasId(1),
            what: what[0].clone(),
            link: t.st.rig.meas_edits.link(),
            result,
        });
        let texts: Vec<_> = t.st.toasts.list.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts.len(), toasts + usize::from(said), "{texts:?}");
    }
    assert!(t.st.rig.stimulus.stores_sent.is_empty());
}

/// The mirror showing a lease under this client's name that this run of the app did not
/// arm (an earlier connection's, a link blip while it played): the bar neither follows focus
/// nor takes an edit, so nothing moves a measurement's stored settings unseen, and names no
/// measurement, since it draws that lease's settings.
#[test]
fn a_lease_from_elsewhere_freezes_the_bar() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    keeps(&mut t, 2, Some(pink(-20.0, &[1])));
    t.remirror(|s| {
        s.generator.set_owner(Some(ClientId("c1".into())));
        s.generator.set_armed(true);
        s.generator.set_firing(true);
    });
    assert_eq!(t.st.own_stim(), crate::state::OwnStim::Elsewhere);
    let r = t.go_and(PaneKind::Spectrum);
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(source(&t), None);
    for key in ["Up", "Down"] {
        let r = t.key(key);
        assert!(stored(&r).is_empty() && levels(&r).is_empty(), "{r:?}");
        assert_eq!(
            t.last_toast(),
            ac2_scene::stim_bar::Locked::Elsewhere.text()
        );
    }
    let r = bar(&mut t, BarMsg::Level(1));
    assert!(stored(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    assert!(!t.st.rig.stimulus.write_due);
    // Space still stops it.
    assert!(matches!(t.key("Space").as_slice(), [Request::StimStop]));
}

/// Armed from a measurement keeping none, the accepted arm is stored with it and the rig's
/// own settings set aside as they were at Space: the live edits that follow are the
/// measurement's alone, and after the stop the rig's own are what they were.
#[test]
fn an_arm_from_none_hands_the_live_edits_to_the_measurement() {
    let mut t = T::new();
    t.pink_at(-40.0);
    t.st.remember_stimulus();
    let prefs = t.st.prefs.stimulus.get(&RIG).copied();
    assert_eq!(prefs.map(|p| p.level), Some(Dbfs(-40.0)));
    let outputs = t.st.prefs.outputs.clone();
    let r = armed(&mut t);
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-40.0, &[0])))]);
    t.answer(&r);
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    t.key("Down");
    let r = stim(&mut t, StimEvent::Set(taken()));
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-41.0, &[0])))]);
    // The daemon's state showing the change taken: still the measurement's alone.
    let g = at(&t, -41.0);
    daemon_holds(&mut t, false, g);
    assert_eq!(t.st.prefs.stimulus.get(&RIG).copied(), prefs);
    assert_eq!(t.st.prefs.outputs, outputs);
    t.answer(&r);
    t.key("Space");
    stim(&mut t, StimEvent::Stopped(None));
    t.remirror(|s| {
        s.generator.set_owner(None);
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
    t.tick(1.0);
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-41.0));
    t.remirror(|s| s.measurements.clear());
    assert_eq!(source(&t), None);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-40.0));
    assert_eq!(t.st.prefs.stimulus.get(&RIG).copied(), prefs);
}

/// A change whose answer lands only once the stop is on its way is neither stored nor
/// taken back: at idle the bar shows what the measurement holds, never that change.
#[test]
fn a_change_answered_after_the_stop_leaves_the_bar_on_the_stored_value() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    armed(&mut t);
    let r = t.key("Down");
    assert_eq!(levels(&r), [-31.0]);
    assert!(matches!(t.key("Space").as_slice(), [Request::StimStop]));
    let r = stim(&mut t, StimEvent::Set(taken()));
    assert!(stored(&r).is_empty(), "{r:?}");
    let r = stim(&mut t, StimEvent::Stopped(None));
    assert!(stored(&r).is_empty(), "{r:?}");
    t.tick(1.0);
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
}

/// A max lowered below a sweep's level while a measurement's stimulus is shown: the sweep's
/// level comes down and its run is refused as clamped; the measurement's stored level waits
/// aside as stored; the rig's own comes down and is remembered so.
#[test]
fn a_lowered_max_clamps_a_run_borrowing_a_measurements_stimulus() {
    let mut t = T::new();
    t.pink_at(-40.0);
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    assert!(t.st.rig.stimulus.meas_owned());
    super::sweep::sweep_armed(&mut t);
    assert!(t.st.rig.sweep.plan.is_some());
    assert!(t.st.rig.stimulus.meas_owned());
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-50.0));
    // Lowered while the sweep's arm is on its way: the daemon disarms nothing it has not
    // armed yet.
    t.st.rig.stimulus.phase = StimPhase::Arming;
    t.st.rig.stimulus.arms_due = 1;
    t.remirror(|s| s.generator.ceiling = Dbfs(-60.0));
    stim(&mut t, StimEvent::Armed(armed_reply()));
    let s = &t.st.rig.stimulus;
    assert_eq!(s.level, Dbfs(-60.0));
    assert!(s.clamped);
    assert_eq!(s.own.as_ref().map(|o| o.0), Some(Dbfs(-30.0)));
    assert_eq!(
        t.st.prefs.stimulus.get(&RIG).map(|p| p.level),
        Some(Dbfs(-60.0))
    );
    let r = t.key("Enter");
    assert!(
        !r.iter().any(|x| matches!(x, Request::Sweep { .. })),
        "{r:?}"
    );
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_rows::sweep_above_max("Sweep 1", Dbfs(-50.0), Dbfs(-60.0))
    );
}

/// A stored output the open stream does not have refuses the arm in words, never dropped.
#[test]
fn a_stored_output_past_the_streams_refuses_the_arm() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0, 5])));
    let r = t.key("Space");
    assert!(
        !r.iter().any(|r| matches!(r, Request::StimArm { .. })),
        "{r:?}"
    );
    assert_eq!(t.st.rig.stimulus.outputs, vec![0, 5]);
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_bar::stored_outputs_missing("Main L", 2)
    );
}

/// An arm whose answer is still due when the app goes idle some other way (the daemon's
/// state seen anew) keeps the bar on the measurement armed from: focus moved meanwhile, the
/// late arm stores nothing into the one focused, and edits go to the one armed from.
#[test]
fn an_arm_answered_late_stores_only_into_the_measurement_armed_from() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    keeps(&mut t, 2, Some(pink(-20.0, &[1])));
    t.key("Space");
    let s = t.st.daemon().cloned().expect("a daemon state");
    t.conn(mirror_of(s, 2, Some("c1")));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
    assert_eq!(t.st.rig.stimulus.arms_due, 1);
    let r = t.go_and(PaneKind::Spectrum);
    assert!(stored(&r).is_empty(), "{r:?}");
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    let r = stim(&mut t, StimEvent::Armed(armed_reply()));
    assert!(stored(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    t.key("Down");
    let r = stim(&mut t, StimEvent::Set(taken()));
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-31.0, &[0])))]);
}

/// Renamed while armed from it, the measurement is named as it is now, in the bar and in
/// what a store says; nothing else of it moves the bar.
#[test]
fn a_measurement_renamed_while_armed_is_named_anew() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    armed(&mut t);
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == MeasId(1));
        let m = m.expect("measurement");
        m.config.name = "Main Left".into();
        m.config.stimulus = Some(pink(-12.0, &[0]));
    });
    assert_eq!(source(&t).as_deref(), Some("Main Left"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
    t.key("Down");
    let r = stim(&mut t, StimEvent::Set(taken()));
    let what: Vec<_> = calls(&r).into_iter().map(|(_, w)| w.to_owned()).collect();
    assert_eq!(what, [ac2_scene::stim_bar::stored_with("Main Left")]);
}

impl T {
    /// The pane of `kind` focused, and what that sends.
    pub(super) fn go_and(&mut self, kind: PaneKind) -> Vec<Request> {
        let id = self.st.layout.lead(kind).expect("a pane");
        self.st.apply(Msg::FocusPane(id), &self.keys.clone())
    }
}
