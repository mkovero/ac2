use super::*;
use ac2_proto::units::Hz;

fn sine(hz: f64, on_bin: bool) -> SignalChoice {
    SignalChoice::Sine {
        freq: Hz(hz),
        on_bin,
    }
}

/// 8192 points at 48 kHz: bins 5.859375 Hz apart, the 171st nearest 1 kHz.
const BIN_1K: f64 = 171.0 * 48_000.0 / 8192.0;
const PLAYED: Option<Hz> = Some(Hz(BIN_1K));

/// A sine reads to the hundredth of a hertz wherever the stimulus is named, as the
/// harmonics plate prints it: one on a bin is told from the round number beside it.
#[test]
fn a_sine_is_named_with_its_exact_frequency() {
    let on_bin = Signal::Sine {
        freq: Hz(999.755_859_375),
        on_bin: true,
    };
    let what = Stimulus::Generator {
        signal: on_bin,
        level: Dbfs(-20.0),
        outputs: vec![0],
        labels: Vec::new(),
    };
    assert_eq!(
        hint(Next::Enter, &what).0,
        "Enter fires: sine 999.76 Hz −20 dBFS → out 1"
    );
    assert_eq!(
        signal_name(&on_bin),
        format!("sine {}", format::freq_exact(999.755_859_375))
    );
}

/// The frequency row reads a frequency as every frequency field does, refuses one the
/// stream cannot play, and says what to type when Enter finds it empty.
#[test]
fn the_frequency_row_reads_a_frequency() {
    for (text, hz) in [
        ("997", 997.0),
        ("1k", 1000.0),
        ("997 Hz", 997.0),
        ("1.5 kHz", 1500.0),
        ("1,5khz", 1500.0),
        (" 1000 Hz ", 1000.0),
        ("23999.99", 23_999.99),
    ] {
        assert_eq!(typed_sine_freq(text, Some(48_000)), Ok(Hz(hz)), "{text}");
    }
    for (text, error) in [
        ("", "type the sine's frequency (e.g. 1k), then Enter"),
        ("  ", "type the sine's frequency (e.g. 1k), then Enter"),
        ("x", "\"x\": expected a number followed by a unit"),
        ("0", "\"0\": frequency must be positive"),
        ("1 m", "\"1 m\": unknown unit \"m\" (expected hz or khz)"),
        (
            "24000",
            "a sine must be below 24000 Hz, half the sample rate",
        ),
        (
            "22.05k",
            "a sine must be below 22050 Hz, half the sample rate",
        ),
    ] {
        let rate = if text == "22.05k" { 44_100 } else { 48_000 };
        assert_eq!(
            typed_sine_freq(text, Some(rate)),
            Err(error.to_string()),
            "{text}"
        );
    }
    // The rate unknown: only the frequency field's own bound holds.
    assert_eq!(typed_sine_freq("30k", None), Ok(Hz(30_000.0)));
    assert!(typed_sine_freq("2000k", None).is_err());
}

/// The rows of the choice in Settings are the same for every signal; what the daemon plays
/// the sine at is said of a sine only.
#[test]
fn every_signal_has_the_same_rows() {
    let rows = |kind| -> Vec<(&'static str, String)> {
        signal_rows(kind, DEFAULT_SINE, PLAYED)
            .into_iter()
            .map(|r| (r.title, r.value))
            .collect()
    };
    assert_eq!(
        rows(SignalKind::Pink),
        [
            ("Signal", "pink noise".to_owned()),
            ("Sine frequency", "1000 Hz".to_owned()),
        ]
    );
    assert_eq!(
        rows(SignalKind::PeriodicPink),
        [
            ("Signal", "periodic pink noise".to_owned()),
            ("Sine frequency", "1000 Hz".to_owned()),
        ]
    );
    assert_eq!(
        rows(SignalKind::White),
        [
            ("Signal", "white noise".to_owned()),
            ("Sine frequency", "1000 Hz".to_owned()),
        ]
    );
    assert_eq!(
        rows(SignalKind::Sine),
        [
            ("Signal", "sine".to_owned()),
            ("Sine frequency", "1000 Hz → 1001.95 Hz".to_owned()),
        ]
    );
    assert_eq!(
        SignalChoice::of(SignalKind::Sine, DEFAULT_SINE, DEFAULT_PERIOD),
        sine(1000.0, true)
    );
    assert_eq!(
        SignalChoice::of(SignalKind::White, DEFAULT_SINE, DEFAULT_PERIOD),
        SignalChoice::White
    );
    assert_eq!(
        SignalChoice::of(SignalKind::PeriodicPink, DEFAULT_SINE, 1 << 12).signal(),
        Signal::PeriodicPink {
            period: ac2_proto::units::Samples(4096)
        }
    );
}

/// A sine is asked for as typed, with its lock: the daemon resolves the bin.
#[test]
fn a_sine_is_asked_for_as_typed_with_its_lock() {
    assert_eq!(
        sine(1000.0, true).signal(),
        Signal::Sine {
            freq: Hz(1000.0),
            on_bin: true
        }
    );
    assert_eq!(SignalChoice::Pink.signal(), Signal::Pink);
    assert_eq!(SignalChoice::White.signal(), Signal::White);
}

/// The settings rows: the signal by name, the frequency typed with the one played after
/// an arrow when the bin lock moved it.
#[test]
fn the_settings_rows_say_what_is_set_and_what_plays() {
    assert_eq!(
        DEFAULT_SINE,
        SineSetting {
            freq: Hz(1000.0),
            on_bin: true
        }
    );
    assert_eq!(
        sine_freq_value(DEFAULT_SINE, PLAYED),
        "1000 Hz → 1001.95 Hz"
    );
    assert_eq!(sine_freq_value(DEFAULT_SINE, None), "1000 Hz");
    // Typed on a bin already: nothing to show after it.
    let on = SineSetting {
        freq: Hz(BIN_1K),
        on_bin: true,
    };
    assert_eq!(sine_freq_value(on, PLAYED), "1001.95 Hz");
    // ←/→ on the signal row, round the menu's order.
    assert_eq!(
        SignalKind::step(SignalKind::Pink, 1),
        SignalKind::PeriodicPink
    );
    assert_eq!(SignalKind::step(SignalKind::Sine, 1), SignalKind::Pink);
    assert_eq!(SignalKind::step(SignalKind::Pink, -1), SignalKind::Sine);
}

#[test]
fn a_chip_names_the_rig_its_state_and_level() {
    let e = |firing, level: f64| Elsewhere {
        rig: "pupu".into(),
        firing,
        level: Dbfs(level),
    };
    assert_eq!(elsewhere_chip(&e(true, -20.0)), "▶ pupu −20 dBFS");
    assert_eq!(elsewhere_chip(&e(false, -12.5)), "pupu armed −12.5 dBFS");
}

fn pink(level: f64) -> Stimulus {
    Stimulus::Generator {
        signal: Signal::Pink,
        level: Dbfs(level),
        outputs: vec![0],
        labels: Vec::new(),
    }
}

fn resweep() -> Stimulus {
    Stimulus::Sweep {
        meas: "Genelec 1 m".into(),
        duration_s: 3.0,
        level: Dbfs(-50.0),
    }
}

#[test]
fn enter_names_what_fires() {
    assert_eq!(
        hint(Next::Enter, &resweep()),
        (
            "Enter fires: sweep Genelec 1 m · 3 s −50 dBFS".into(),
            "Enter fires".into()
        )
    );
    assert_eq!(
        hint(Next::Enter, &pink(-50.0)).0,
        "Enter fires: pink −50 dBFS → out 1"
    );
    let first = Stimulus::Sweep {
        meas: "Sweep 1".into(),
        duration_s: 1.0,
        level: Dbfs(-20.5),
    };
    assert_eq!(
        hint(Next::Enter, &first).0,
        "Enter fires: sweep Sweep 1 · 1 s −20.5 dBFS"
    );
}

fn idle() -> Drive {
    Drive::Idle {
        arm: "Space".into(),
        fire: "Enter".into(),
    }
}

/// NO REFERENCE says what to press while nothing here plays, and points at the patch
/// once something does.
#[test]
fn no_reference_names_the_keys_by_phase() {
    let armed = Drive::Armed {
        fire: "Enter".into(),
    };
    assert_eq!(
        no_reference_detail(&idle()),
        "stimulus off: Space arms, Enter starts it"
    );
    assert_eq!(
        no_reference_detail(&armed),
        "stimulus armed: Enter starts it"
    );
    assert_eq!(
        no_reference_detail(&Drive::SweepView),
        "stimulus off: arm it from a transfer pane"
    );
    assert_eq!(
        no_reference_detail(&Drive::Playing),
        "reference silent: check the loopback cable"
    );
    assert_eq!(
        no_reference_note(&idle()),
        "no reference: nothing is playing — Space arms, Enter starts the stimulus"
    );
    assert_eq!(
        no_reference_note(&armed),
        "no reference: armed — Enter starts the stimulus"
    );
    assert_eq!(
        no_reference_note(&Drive::SweepView),
        "no reference: nothing is playing — arm the stimulus from a transfer pane"
    );
    assert_eq!(
        no_reference_note(&Drive::Playing),
        "no reference: nothing is driving the loopback"
    );
    let elsewhere = Drive::Elsewhere {
        outputs: vec![5],
        reference: 4,
    };
    assert_eq!(
        no_reference_note(&elsewhere),
        "no reference: the stimulus plays on out 6, not out 5"
    );
    let source = Drive::NoSignalOn {
        reference: "out 5".into(),
    };
    assert_eq!(
        no_reference_detail(&source),
        "reference silent: no signal on out 5"
    );
    assert_eq!(
        no_reference_note(&source),
        "no reference: no signal on out 5"
    );
}

#[test]
fn space_names_what_arms() {
    assert_eq!(
        hint(Next::Space, &resweep()),
        (
            "Space arms: sweep Genelec 1 m · 3 s −50 dBFS".into(),
            "Space arms".into()
        )
    );
    let two = Stimulus::Generator {
        signal: Signal::Sine {
            freq: Hz(1000.0),
            on_bin: false,
        },
        level: Dbfs(-12.0),
        outputs: vec![0, 1],
        labels: Vec::new(),
    };
    assert_eq!(
        hint(Next::Space, &two).0,
        "Space arms: sine 1000 Hz −12 dBFS → out 1, 2"
    );
    // Outputs the rig has named are named.
    let named = Stimulus::Generator {
        signal: Signal::Pink,
        level: Dbfs(-50.0),
        outputs: vec![0, 1],
        labels: vec![OutputSetup {
            channel: 0,
            label: Some("Main L".into()),
        }],
    };
    assert_eq!(
        hint(Next::Enter, &named).0,
        "Enter fires: pink −50 dBFS → Main L, out 2"
    );
    assert_eq!(
        hint(Next::Space, &pink(-50.0)),
        (
            "Space arms: pink −50 dBFS → out 1".into(),
            "Space arms".into()
        )
    );
    assert_eq!(
        hint(Next::Space, &Stimulus::SweepDialog),
        (
            "Space sets up a sweep measurement".into(),
            "Space: sweep…".into()
        )
    );
}
