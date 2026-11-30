//! A live measurement's stored stimulus in the bar: shown and edited at idle, frozen while
//! armed or playing, stored once the daemon takes it, the rig's own settings set aside.

use super::stim_live::{bar, stim};
use super::*;
use ac2_proto::model::{MeasStimulus, StimSignal};

fn pink(db: f64, outputs: &[u16]) -> MeasStimulus {
    MeasStimulus {
        signal: StimSignal::Pink,
        level: Dbfs(db),
        band: None,
        outputs: outputs.to_vec(),
    }
}

/// Measurement `id` keeping `st`, as the daemon's next mirror shows it.
fn keeps(t: &mut T, id: u32, st: Option<MeasStimulus>) -> Vec<Request> {
    t.remirror(|s| {
        let m = s.measurements.iter_mut().find(|m| m.id == MeasId(id));
        m.expect("measurement").config.stimulus = st;
    })
}

/// The stimulus each `meas.update` in `r` stores, by measurement.
fn stored(r: &[Request]) -> Vec<(MeasId, Option<MeasStimulus>)> {
    calls(r)
        .into_iter()
        .filter_map(|(c, _)| match c {
            Command::MeasUpdate { meas, config, .. } => Some((*meas, config.stimulus.clone())),
            _ => None,
        })
        .collect()
}

fn source(t: &T) -> Option<String> {
    t.st.stim_bar().source.map(|f| f.text)
}

fn armed(t: &mut T) -> Vec<Request> {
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
    let st = MeasStimulus {
        signal: StimSignal::Sine { freq: Hz(30_000.0) },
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

impl T {
    /// The pane of `kind` focused, and what that sends.
    fn go_and(&mut self, kind: PaneKind) -> Vec<Request> {
        let id = self.st.layout.lead(kind).expect("a pane");
        self.st.apply(Msg::FocusPane(id), &self.keys.clone())
    }
}
