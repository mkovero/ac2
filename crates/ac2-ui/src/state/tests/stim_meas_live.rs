//! A measurement's stored stimulus against what the rig and the daemon do meanwhile: a max
//! level lowered, the rate changed, a change refused, a sine on a bin, a stream dialog tick,
//! an output device changed, a lock or a take-over while a field or a stop is on its way.

use super::stim_live::{at, bar, daemon_holds, levels, refused, starts_nothing, stim, taken_at};
use super::stim_meas::{armed, keeps, pink, source, stored};
use super::*;
use ac2_proto::model::{NoiseColour, Route, StimSignal, StimSpec};
use ac2_proto::samples::OneGen;
use ac2_scene::stim_bar::{BarField, Locked};

/// Measurement 1 ("Main L", focused) keeping `st`, armed from it (playing with `firing`),
/// the daemon's state showing what it plays.
fn live_from(st: StimSpec, firing: bool) -> T {
    let mut t = T::new();
    t.pink_at(-40.0);
    keeps(&mut t, 1, Some(st));
    assert!(stored(&armed(&mut t)).is_empty());
    if firing {
        t.key("Enter");
        stim(&mut t, StimEvent::Fired(taken()));
    }
    let g = t.st.rig.stimulus.settings();
    daemon_holds(&mut t, firing, g);
    t
}

/// Measurement 1's stimulus as the daemon holds it.
fn held(t: &T) -> Option<StimSpec> {
    t.st.rig
        .mirrored_meas(MeasId(1))
        .and_then(|m| m.config.stimulus.clone())
}

fn sine(hz: f64, db: f64) -> StimSpec {
    StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(hz),
            on_bin: true,
            level: Dbfs(db),
        },
        routes: vec![Route::unity(0)],
    }
}

/// A tick, and what it sends.
fn ticked(t: &mut T) -> Vec<Request> {
    let keys = t.keys.clone();
    t.st.apply(
        Msg::Tick {
            now_s: 1.0,
            dt_s: 0.016,
        },
        &keys,
    )
}

/// The daemon has stopped this app's stimulus and released the lease.
fn released(t: &mut T) {
    stim(t, StimEvent::Stopped(None));
    t.remirror(|s| {
        s.generator.set_owner(None);
        s.generator.set_armed(false);
        s.generator.set_firing(false);
    });
}

/// The max lowered under the level armed from a measurement, armed or playing: the daemon
/// disarms, the app says so, and the measurement's stored level is neither lowered nor
/// stored again; the next Space refuses it as above the max.
#[test]
fn a_max_lowered_under_a_measurements_live_level_lowers_nothing_stored() {
    for firing in [false, true] {
        let mut t = live_from(pink(-30.0, &[0]), firing);
        let r = t.remirror(|s| {
            s.generator.ceiling = Dbfs(-40.0);
            s.generator.set_armed(false);
            s.generator.set_firing(false);
        });
        assert!(stored(&r).is_empty() && starts_nothing(&r), "{r:?}");
        assert_eq!(t.st.rig.stimulus.phase, StimPhase::Idle);
        assert_eq!(
            t.last_toast(),
            ac2_scene::stim_rows::disarmed_by_daemon(Some(Dbfs(-40.0)))
        );
        assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
        assert_eq!(t.st.stim_bar().level.text, "−30.0 dBFS");
        assert_eq!(source(&t).as_deref(), Some("Main L"));
        assert_eq!(held(&t), Some(pink(-30.0, &[0])));
        let r = ticked(&mut t);
        assert!(stored(&r).is_empty(), "{r:?}");
        t.remirror(|s| s.generator.set_owner(None));
        let r = t.key("Space");
        assert!(stored(&r).is_empty() && starts_nothing(&r), "{r:?}");
        assert_eq!(
            t.last_toast(),
            ac2_scene::stim_bar::stored_above_max("Main L", Dbfs(-30.0), Dbfs(-40.0))
        );
    }
}

/// The stream's rate changed while armed from a measurement keeping a sine: nothing is
/// refitted, sent or stored; after the stop, a sine the new rate cannot carry refuses the
/// arm in words, as stored.
#[test]
fn a_rate_changed_while_armed_from_a_measurement_refits_nothing() {
    let mut t = live_from(sine(20_000.0, -30.0), false);
    let r = t.remirror(|s| {
        if let Some(o) = &mut s.stream.open {
            o.sample_rate_hz = 32_000;
            o.config.sample_rate_hz = Some(32_000);
        }
    });
    assert!(stored(&r).is_empty() && starts_nothing(&r), "{r:?}");
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(20_000.0));
    assert_eq!(held(&t), Some(sine(20_000.0, -30.0)));
    assert!(matches!(t.key("Space").as_slice(), [Request::StimStop]));
    released(&mut t);
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(20_000.0));
    let r = t.key("Space");
    assert!(stored(&r).is_empty() && starts_nothing(&r), "{r:?}");
    assert_eq!(
        t.last_toast(),
        ac2_scene::stim_bar::stored_misfits("Main L", 32_000)
    );
}

/// A change refused while armed from a measurement is never stored with it, and the bar is
/// back on what the daemon plays; with a taken change before it, only the taken one is
/// stored, and a mirror older than that reply moves nothing.
#[test]
fn a_refused_change_is_never_stored_with_the_measurement() {
    let mut t = live_from(pink(-30.0, &[0]), true);
    assert_eq!(levels(&t.key("Up")), [-29.0]);
    let r = stim(&mut t, refused(StimCall::Set));
    assert!(stored(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.stim_bar().level.text, "−30.0 dBFS");
    let g = at(&t, -30.0);
    assert!(stored(&daemon_holds(&mut t, true, g)).is_empty());

    // Out of order: two changes on their way, the first's reply, then the second refused,
    // then a mirror from before both.
    assert_eq!(levels(&t.key("Up")), [-29.0]);
    assert_eq!(levels(&t.key("Up")), [-28.0]);
    let mut all = taken_at(&mut t, -29.0);
    all.extend(stim(&mut t, refused(StimCall::Set)));
    let g = at(&t, -30.0);
    all.extend(daemon_holds(&mut t, true, g));
    all.extend(ticked(&mut t));
    assert_eq!(stored(&all), [(MeasId(1), Some(pink(-29.0, &[0])))]);
    assert_eq!(t.st.stim_bar().level.text, "−29.0 dBFS");
}

/// A locked sine armed from a measurement: it is sent and stored as typed, lock and all;
/// the frequency the daemon plays it at (a bin's, perhaps of an FFT since changed) stores
/// nothing.
#[test]
fn an_on_bin_sine_stores_the_typed_frequency() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(sine(1000.0, -30.0)));
    assert!(t.st.rig.stimulus.sine.on_bin);
    let r = t.key("Space");
    let sent = r.iter().find_map(|x| match x {
        Request::StimArm { settings, .. } => Some(settings.signal),
        _ => None,
    });
    assert_eq!(
        sent,
        Some(Signal::Sine {
            freq: Hz(1000.0),
            on_bin: true
        })
    );
    let r = stim(&mut t, StimEvent::Armed(armed_reply()));
    assert!(stored(&r).is_empty(), "{r:?}");
    let g = t.st.rig.stimulus.settings();
    let mut r = daemon_holds(&mut t, true, g);
    r.extend(t.remirror(|s| {
        s.generator.set_played(Some(ac2_proto::model::Played {
            freq: Hz(21.0 * 48_000.0 / 1024.0),
            bins_of: Some(1024),
        }));
    }));
    assert!(stored(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(1000.0));
    t.key("Down");
    let r = stim(&mut t, StimEvent::Set(taken()));
    assert_eq!(stored(&r), [(MeasId(1), Some(sine(1000.0, -31.0)))]);
}

/// An output device changed after a stop from a measurement: the device's remembered
/// outputs are the rig's own, set aside; the measurement keeps its stored outputs, nothing
/// is stored, and the rig's own come back with the new device's outputs.
#[test]
fn a_new_output_device_after_a_stop_is_the_rigs_own() {
    let mut t = live_from(pink(-30.0, &[0]), false);
    t.st.prefs
        .outputs
        .insert((RIG, "hw:UMC1820".into()), vec![1]);
    assert!(matches!(t.key("Space").as_slice(), [Request::StimStop]));
    released(&mut t);
    let r = t.remirror(|s| {
        if let Some(o) = &mut s.stream.open {
            o.output_device = DeviceId("hw:UMC1820".into());
        }
    });
    assert!(stored(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.outputs, vec![0]);
    assert_eq!(t.st.stim_bar().outputs.text, "out 1");
    assert_eq!(held(&t), Some(pink(-30.0, &[0])));
    keeps(&mut t, 1, None);
    t.remirror(|s| s.measurements.clear());
    assert_eq!(source(&t), None);
    assert_eq!(t.st.rig.stimulus.outputs, vec![1]);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-40.0));
}

/// The stream dialog's stimulus outputs belong to the device: while the bar shows a
/// measurement's stored stimulus, idle or armed from it, a tick is the rig's own, set aside
/// and remembered; neither the measurement, the bar nor the generator moves, and the rig's
/// own come back with it.
#[test]
fn a_stream_dialog_tick_is_the_rigs_own_while_a_measurement_is_shown() {
    for live in [false, true] {
        let mut t = T::new();
        t.remirror(|s| {
            if let Some(o) = &mut s.stream.open {
                o.backend = BackendKind::Fake;
            }
        });
        keeps(&mut t, 1, Some(pink(-30.0, &[0])));
        if live {
            armed(&mut t);
        }
        open_outputs_row(&mut t);
        t.conn(ConnEvent::Devices(Ok(backends(true))));
        t.key("Down");
        let r = t.key("S");
        assert!(stored(&r).is_empty() && starts_nothing(&r), "{r:?}");
        assert_eq!(t.st.prefs.outputs_for(RIG, "fake:loop"), Some(&[1u16][..]));
        assert!(
            dialog(&t)
                .notice
                .as_deref()
                .is_some_and(|n| n.starts_with("the rig's own stimulus plays on 2 · ")),
            "{:?}",
            dialog(&t).notice
        );
        let r = t.key("Escape");
        assert!(stored(&r).is_empty(), "{r:?}");
        assert_eq!(t.st.rig.stimulus.outputs, vec![0]);
        assert_eq!(held(&t), Some(pink(-30.0, &[0])));
        if live {
            assert!(matches!(t.key("Space").as_slice(), [Request::StimStop]));
            released(&mut t);
        }
        t.remirror(|s| s.measurements.clear());
        assert_eq!(source(&t), None);
        assert_eq!(t.st.rig.stimulus.outputs, vec![1]);
    }
}

/// A level field open when the bar locks (a lease under this name from elsewhere, another
/// client's stimulus): Enter applies nothing, closes the field and says why.
#[test]
fn a_lock_while_a_field_is_open_applies_nothing() {
    for (owner, why) in [("c1", Locked::Elsewhere), ("c2", Locked::Held)] {
        let mut t = T::new();
        keeps(&mut t, 1, Some(pink(-30.0, &[0])));
        bar(&mut t, BarMsg::Type(BarField::Level));
        t.text("-20");
        t.remirror(|s| {
            s.generator.set_owner(Some(ClientId(owner.into())));
            s.generator.set_armed(true);
        });
        let r = t.key("Enter");
        assert!(stored(&r).is_empty() && starts_nothing(&r), "{r:?}");
        assert_eq!(t.st.rig.stimulus.level, Dbfs(-30.0));
        assert!(matches!(t.st.overlay, Overlay::None), "{:?}", t.st.overlay);
        assert_eq!(t.last_toast(), why.text());
    }
}

/// An idle level key on a measurement, its store still on its way, focus away and back
/// before the mirror shows it: the bar shows what was stored, and the next key steps from
/// it.
#[test]
fn a_store_on_its_way_is_what_the_bar_shows_again() {
    let mut t = T::new();
    keeps(&mut t, 1, Some(pink(-30.0, &[0])));
    let r = t.key("Up");
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-29.0, &[0])))]);
    t.go_and(PaneKind::Spectrum);
    t.st.apply(Msg::SelectMeas(MeasId(2)), &t.keys.clone());
    keeps(&mut t, 2, Some(pink(-20.0, &[1])));
    assert_eq!(source(&t).as_deref(), Some("Sub"));
    t.go_and(PaneKind::Transfer);
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-29.0));
    // The next edit waits for the answer to the first, then goes on from it.
    let r2 = t.key("Up");
    assert!(stored(&r2).is_empty(), "{r2:?}");
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-28.0));
    let mut m = t.st.rig.mirrored_meas(MeasId(1)).cloned().expect("Main L");
    m.config.stimulus = Some(pink(-29.0, &[0]));
    m.rev = Rev(m.rev.0 + 1);
    let (_, what) = calls(&r)[0];
    let r = t.conn(ConnEvent::MeasEdited {
        meas: MeasId(1),
        what: what.to_owned(),
        link: t.st.rig.meas_edits.link(),
        result: Ok(Some(Box::new(m))),
    });
    assert_eq!(stored(&r), [(MeasId(1), Some(pink(-28.0, &[0])))]);
    assert_eq!(t.st.rig.stimulus.level, Dbfs(-28.0));
}

/// A take-over while this app's stop is still on its way arms what the bar holds, from no
/// measurement: what it plays is never stored with the one armed from before, and the bar
/// names none.
#[test]
fn a_take_over_while_stopping_stores_with_no_measurement() {
    let mut t = live_from(pink(-30.0, &[0]), false);
    assert!(source(&t).is_some());
    assert!(matches!(t.key("Space").as_slice(), [Request::StimStop]));
    t.remirror(|s| s.generator.set_owner(Some(ClientId("c2".into()))));
    let r = bar(&mut t, BarMsg::TakeOver);
    assert!(
        r.iter()
            .any(|x| matches!(x, Request::StimArm { force: true, .. })),
        "{r:?}"
    );
    let mut all = stim(&mut t, StimEvent::Stopped(None));
    all.extend(stim(&mut t, StimEvent::Armed(armed_reply())));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Armed);
    let g = t.st.rig.stimulus.settings();
    all.extend(daemon_holds(&mut t, false, g));
    assert_eq!(source(&t), None);
    assert!(!levels(&t.key("Down")).is_empty());
    all.extend(stim(&mut t, StimEvent::Set(taken())));
    assert!(stored(&all).is_empty(), "{all:?}");
    assert_eq!(source(&t), None);
}

/// A stored stimulus the bar's fields cannot hold as stored (a period no field takes): the
/// bar settles on it rather than load it anew on every message, arms what it shows, and an
/// edit stores what it shows.
#[test]
fn a_stored_stimulus_the_bar_cannot_hold_settles() {
    let mut t = T::new();
    let periodic = |period: i64, db: f64| StimSpec {
        signal: StimSignal::Noise {
            colour: NoiseColour::PeriodicPink {
                period: ac2_proto::units::Samples(period),
            },
            band: None,
            level: Dbfs(db),
        },
        routes: vec![Route::unity(0)],
    };
    keeps(&mut t, 1, Some(periodic(1 << 40, -30.0)));
    assert_eq!(source(&t).as_deref(), Some("Main L"));
    let shown = i64::from(t.st.rig.stimulus.period);
    // Loaded anew, the bar's signal would be made the generator's again over this.
    t.st.rig.stimulus.signal = Signal::White;
    let r = ticked(&mut t);
    assert!(stored(&r).is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.signal, Signal::White);
    t.st.rig.stimulus.signal = t.st.generator_signal();
    let r = t.key("Up");
    assert_eq!(stored(&r), [(MeasId(1), Some(periodic(shown, -29.0)))]);
    t.answer(&r);
    let r = t.key("Space");
    let sent = r.iter().find_map(|x| match x {
        Request::StimArm { settings, .. } => Some(settings.clone()),
        _ => None,
    });
    let sent = sent.expect("an arm");
    assert_eq!(
        sent.signal,
        Signal::PeriodicPink {
            period: ac2_proto::units::Samples(shown)
        }
    );
    assert_eq!(sent.level, Dbfs(-29.0));
}
