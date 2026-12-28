//! Settings rows that hold what this app sends with a recording, an electrical calibration,
//! a simulation and a new noise: each typed or stepped on its page, sent, refused with a
//! reason, and kept over a restart.

use super::stim_meas::stored;
use super::walk::{hall, mains};
use super::*;
use crate::prefs::UiPrefs;
use crate::settings::RecordingRow;
use ac2_proto::model::{BandLimit, NoiseColour};
use ac2_proto::units::{Db, Hz, Samples, Seconds};
use ac2_scene::sim_rows::SimRow;
use ac2_scene::stimulus::SignalRow;

fn settings(t: &T) -> &Settings {
    t.st.overlay.settings().expect("Settings")
}

/// The app started again from its settings file, on the same rig.
fn restarted(t: &T) -> T {
    let mut n = T::disconnected();
    n.st.prefs = UiPrefs::from_toml(&t.st.prefs.to_toml()).expect("ui.toml");
    n.fill = true;
    n.connect(daemon_state());
    n
}

fn open_page(t: &mut T, key: &str) {
    t.key("Ctrl+P");
    t.key(key);
}

#[test]
fn a_size_limit_goes_with_the_recording() {
    let sent = |t: &mut T| {
        let r = t.st.apply(Msg::Command(CommandId::Record), &t.keys);
        r.iter().find_map(|r| match r {
            Request::Call {
                cmd: Command::RecStart { request },
                ..
            } => Some((request.max_duration, request.max_bytes)),
            _ => None,
        })
    };
    let hour = Seconds(3600.0);
    let mut t = T::new();
    assert_eq!(sent(&mut t), Some((hour, None)));
    open_page(&mut t, "Alt+4");
    t.key("Down");
    assert_eq!(settings(&t).recording.focus, RecordingRow::Size);
    t.text("2");
    t.key("Enter");
    assert_eq!(
        settings(&t).recording.error.as_deref(),
        Some("type a size of at least 1.0 MB with its unit (e.g. 2GB), or none")
    );
    assert_eq!(t.st.prefs.record_max_bytes, None);
    t.text("GB");
    t.key("Enter");
    assert_eq!(settings(&t).recording.error, None);
    // The other limit is as it was, and ↑ reaches it.
    t.key("Up");
    assert_eq!(settings(&t).recording.focus, RecordingRow::Limit);
    t.key("Escape");
    let mut t = restarted(&t);
    assert_eq!(sent(&mut t), Some((hour, Some(2_000_000_000))));
    open_page(&mut t, "Alt+4");
    t.key("Down");
    t.text("none");
    t.key("Enter");
    t.key("Escape");
    assert_eq!(sent(&mut t), Some((hour, None)));
}

#[test]
fn the_uncertainty_set_goes_with_the_next_electrical_calibration() {
    let calibrate = |t: &mut T| {
        let mut s = daemon_state();
        s.inputs = vec![InputSetup {
            channel: 1,
            kind: InputKind::Mic {
                mic: Some("MM1".into()),
                curve: CurveChoice::NotChosen,
            },
            pair: None,
        }];
        s.calibrations.clear();
        t.conn(mirror(s));
        t.st.apply(Msg::Command(CommandId::Calibrations), &t.keys);
        t.type_key("E", "e");
        t.text("15 mV");
        t.key("Tab");
        t.key("Tab");
        t.text("15 mV/Pa");
        let r = t.key("Enter");
        let sent = r.iter().find_map(|r| match r {
            Request::Call {
                cmd: Command::CalSplElectrical(a),
                ..
            } => Some(a.uncertainty),
            _ => None,
        });
        let why = cal_view(t).electrical.clone();
        t.key("Escape");
        t.key("Escape");
        sent.unwrap_or_else(|| panic!("{why:?}"))
    };
    let mut t = T::new();
    assert_eq!(calibrate(&mut t), None, "the daemon's default");
    open_page(&mut t, "Alt+2");
    t.key("End");
    t.key("Enter");
    let clear = |t: &mut T| {
        for _ in 0..8 {
            t.key("Backspace");
        }
    };
    assert_eq!(
        cal_view(&t).edit_label().as_deref(),
        Some("Electrical uncertainty (± dB)")
    );
    assert_eq!(cal_view(&t).edit.as_ref().map(|e| &*e.text), Some("1"));
    clear(&mut t);
    t.text("7");
    t.key("Enter");
    assert_eq!(
        cal_view(&t).error.as_deref(),
        Some("type an uncertainty from 0.05 to 6 dB (e.g. 0.5)")
    );
    clear(&mut t);
    t.text("0.25");
    let r = t.key("Enter");
    assert!(calls(&r).is_empty(), "{r:?}");
    assert!(cal_view(&t).edit.is_none());
    t.key("Escape");
    let mut t = restarted(&t);
    assert_eq!(calibrate(&mut t), Some(Db(0.25)));
}

/// The rows under the display settings, reached by the keys; what they hold is what
/// *Simulate room* and *Coverage map* send.
#[test]
fn simulations_run_as_set() {
    let with_walk = |t: &mut T| {
        let mut plan = hall();
        plan.markers.push(Marker {
            name: "Main".into(),
            kind: MarkerKind::Speaker,
            at: [6.0, 14.0, 4.0],
            heading_deg: Some(270.0),
        });
        t.remirror(|s| {
            s.walk_plans = vec![plan];
            s.walks = vec![mains()];
            s.walks[0].kind = WalkKind::Sweep;
        });
        t.st.open_walk_pane(WalkId(1));
    };
    let mut t = T::new();
    open_page(&mut t, "Alt+5");
    // Up from the first row wraps to the last simulation row.
    t.key("Up");
    let at = |t: &T| settings(t).sim.focus;
    assert_eq!(at(&t), Some(SimRow::MapOrder));
    t.key("Left");
    t.key("Up");
    t.text("80");
    t.key("Enter");
    t.key("Up");
    assert_eq!(at(&t), Some(SimRow::MapBand));
    for _ in 0..4 {
        t.key("Right");
    }
    t.key("Up");
    t.text("0.5");
    t.key("Enter");
    t.key("Up");
    t.text("7");
    t.key("Enter");
    t.key("Up");
    t.text("30");
    t.key("Enter");
    t.key("Up");
    t.key("Right");
    t.key("Up");
    assert_eq!(at(&t), Some(SimRow::Rays));
    assert!(settings(&t).typing());
    t.text("0");
    t.key("Enter");
    assert_eq!(
        settings(&t).sim.error.as_deref(),
        Some("type whole rays, 1 … 1000000")
    );
    t.key("Backspace");
    t.text("50000");
    t.key("Enter");
    // Above them, the display rows as before.
    t.key("Up");
    assert_eq!((at(&t), settings(&t).typing()), (None, false));
    t.key("Down");
    assert_eq!(at(&t), Some(SimRow::Rays));
    t.key("Escape");

    let mut t = restarted(&t);
    with_walk(&mut t);
    let settings = SimSettings {
        image_order: 4,
        rays_per_band: 50_000,
        budget: Seconds(30.0),
        seed: 7,
    };
    let keys = t.keys.clone();
    let r = t.st.apply(Msg::Command(CommandId::SimRun), &keys);
    match calls(&r).as_slice() {
        [(Command::SimRun(a), _)] => assert_eq!(a.request.settings, settings),
        c => panic!("{c:?}"),
    }
    let r = t.st.apply(Msg::Command(CommandId::SimFit), &keys);
    match calls(&r).as_slice() {
        [(Command::SimFit(a), _)] => assert_eq!(a.request.settings, settings),
        c => panic!("{c:?}"),
    }
    let r = t.st.apply(Msg::Command(CommandId::SimMap), &keys);
    match calls(&r).as_slice() {
        [(Command::SimMap(a), _)] => {
            let q = &a.request;
            assert_eq!(
                (q.spacing, q.band, q.window, q.image_order),
                (0.5, Some(Hz(1000.0)), Seconds(0.08), 1)
            );
        }
        c => panic!("{c:?}"),
    }
}

/// A file edited by hand: a simulation value out of range is that value's default, the rest
/// stays.
#[test]
fn a_simulation_value_out_of_range_costs_only_itself() {
    let p = UiPrefs::from_toml("[simulation]\nrays = 0\nseed = 7\nmap_band_hz = 100.0\n")
        .expect("loads");
    let mut want = ac2_scene::sim_rows::SimSetup::default();
    want.run.seed = 7;
    assert_eq!(p.simulation, want);
    assert!(!UiPrefs::default().to_toml().contains("simulation"));
}

/// The band is there with a noise, the period with the periodic one: both are what a
/// measurement without a stimulus of its own plays, and no measurement is changed.
#[test]
fn a_new_noise_takes_the_default_band_and_period() {
    let mut t = T::new();
    let measurements = format!("{:?}", t.st.measurements());
    let row = |t: &T| settings(t).signal.focus;
    open_signal_row(&mut t);
    let signals = |t: &T| t.st.stimulus_default().signal;
    // Pink first: its band, then this app's rows; no period.
    assert_eq!(signals(&t), SignalKind::Pink);
    t.key("Down");
    t.key("Down");
    assert_eq!(row(&t), Some(SignalRow::Band));
    for (text, why) in [
        ("", "type corners as 100-10k, 100- or -10k, or full"),
        ("100", "type corners as 100-10k, 100- or -10k, or full"),
    ] {
        t.text(text);
        t.key("Enter");
        assert_eq!(settings(&t).signal.error.as_deref(), Some(why), "{text:?}");
    }
    assert_eq!(t.st.stimulus_default().band, None);
    t.text("-10k");
    assert!(t.key("Enter").is_empty());
    let band = BandLimit {
        highpass: Some(Hz(100.0)),
        lowpass: Some(Hz(10_000.0)),
        ..t.st.stimulus_default().band.expect("a band")
    };
    assert_eq!(t.st.stimulus_default().band, Some(band));
    t.key("Down");
    assert_eq!(row(&t), None);
    open_signal_row(&mut t);
    while signals(&t) != SignalKind::PeriodicPink {
        t.key("Right");
    }
    for _ in 0..3 {
        t.key("Down");
    }
    assert_eq!(row(&t), Some(SignalRow::Period));
    t.text("5000");
    t.key("Enter");
    assert_eq!(
        settings(&t).signal.error.as_deref(),
        Some("a period is a power of two from 1024 to 16777216 samples")
    );
    for _ in 0..4 {
        t.key("Backspace");
    }
    t.text("4096");
    assert!(t.key("Enter").is_empty());
    t.key("Escape");
    assert_eq!(format!("{:?}", t.st.measurements()), measurements);

    let mut t = restarted(&t);
    let r = t.key("Up");
    let stores = stored(&r);
    let [(MeasId(1), Some(spec))] = stores.as_slice() else {
        panic!("{r:?}");
    };
    assert!(
        matches!(
            spec.signal,
            StimSignal::Noise {
                colour: NoiseColour::PeriodicPink {
                    period: Samples(4096)
                },
                band: Some(b),
                ..
            } if b == band
        ),
        "{spec:?}"
    );
}
