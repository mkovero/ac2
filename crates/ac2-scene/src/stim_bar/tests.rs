use ac2_proto::model::FilterOrder;
use ac2_proto::units::{Samples, Seconds};

use super::*;

const NEXT: (&str, &str) = ("Space arms: pink −50 dBFS → out 1, 2", "Space arms");

/// This app's own stimulus in `state`, pink at −50 dBFS on outputs 1 and 2 of a rig whose
/// max level is −10 dBFS, with the keys that state gives.
fn at(state: StimState) -> BarInputs<'static> {
    BarInputs {
        link: BarLink::Ready,
        state,
        rig: None,
        plays: Plays::Generator {
            signal: Signal::Pink,
            band: None,
        },
        level: Dbfs(-50.0),
        ceiling: Some(Dbfs(-10.0)),
        outputs: &[0, 1],
        labels: &[],
        rate_hz: Some(48_000),
        held_by: None,
        keys: match state {
            StimState::Off => StimKeys::Off,
            StimState::Armed => StimKeys::Armed,
            StimState::FirePending | StimState::Firing => StimKeys::Playing,
            StimState::Arming | StimState::Stopping => StimKeys::None,
        },
        next: (state == StimState::Off).then_some(NEXT),
        running_s: None,
        run: None,
        elsewhere: &[],
        stop_key: "Shift+Esc",
        window: false,
        sweep_idle: false,
        signal_key: "0",
        level_key: "L",
        typing: None,
    }
}

/// The fields left to right as one line, for a test to read at a glance.
fn line(b: &StimBar) -> String {
    let mut v: Vec<String> = Vec::new();
    v.extend(b.rig.clone());
    v.push(b.badge.clone());
    v.push(b.signal.text.clone());
    v.extend(b.second.as_ref().map(|(_, f)| f.text.clone()));
    v.push(b.level.text.clone());
    v.extend(b.max.clone());
    v.push(b.outputs.text.clone());
    v.extend(b.running.clone());
    v.extend(b.held.clone());
    v.extend(b.take_over.map(str::to_owned));
    v.extend(b.hint.clone());
    v.extend(b.chips.iter().map(|(t, _)| t.clone()));
    v.extend(b.stop.clone());
    v.join(" | ")
}

#[test]
fn off_shows_what_space_arms() {
    let b = bar(&at(StimState::Off));
    assert_eq!(
        line(&b),
        "STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | out 1, 2 | Space arms"
    );
    assert_eq!(
        (b.badge_tone, b.badge_filled, b.edge),
        (Tone::Dim, false, None)
    );
    assert!(b.badge_clickable && b.signal.editable && b.level.editable);
    assert_eq!(b.badge_tip, "click: Space arms: pink −50 dBFS → out 1, 2");
    assert_eq!(b.hint_tip, NEXT.0);
    assert!(b.minus && b.plus);
}

#[test]
fn armed_is_amber_with_its_keys() {
    let b = bar(&at(StimState::Armed));
    assert_eq!(
        line(&b),
        "ARMED | Pink | full band | −50.0 dBFS | max −10.0 dBFS | out 1, 2 | Enter fires · \
         Space disarms | ■ Stop stimulus: Shift+Esc"
    );
    assert_eq!(
        (b.badge_tone, b.badge_filled, b.edge),
        (Tone::Warn, true, Some(Tone::Warn))
    );
    assert_eq!(b.badge_tip, "click: fire (Enter)");
    let arming = bar(&at(StimState::Arming));
    assert_eq!(arming.badge, "ARMING…");
    assert!(!arming.badge_clickable);
    assert_eq!(arming.edge, Some(Tone::Warn));
}

#[test]
fn a_firing_sine_is_red_with_its_frequency_and_time() {
    let mut i = at(StimState::Firing);
    i.plays = Plays::Generator {
        signal: Signal::Sine {
            freq: Hz(999.755_859_375),
        },
        band: None,
    };
    i.running_s = Some(75.9);
    let b = bar(&i);
    assert_eq!(
        line(&b),
        "▶ FIRING | Sine | 999.76 Hz | −50.0 dBFS | max −10.0 dBFS | out 1, 2 | 1:15 | Space \
         or Enter stops | ■ Stop stimulus: Shift+Esc"
    );
    assert_eq!(
        (b.badge_tone, b.badge_filled, b.edge),
        (Tone::Fault, true, Some(Tone::Fault))
    );
    assert_eq!(b.second.as_ref().map(|(s, _)| *s), Some(Second::Freq));
    assert_eq!(b.badge_tip, "click: stop (Space)");
    i.state = StimState::FirePending;
    let b = bar(&i);
    assert_eq!(b.badge, "FIRE…");
    assert_eq!(b.edge, Some(Tone::Fault));
    assert_eq!(b.running, None);
}

#[test]
fn noise_band_and_periodic_period() {
    let mut i = at(StimState::Off);
    i.plays = Plays::Generator {
        signal: Signal::White,
        band: Some(BandLimit {
            highpass: Some(Hz(100.0)),
            lowpass: Some(Hz(10_000.0)),
            order: FilterOrder::Fourth,
        }),
    };
    assert_eq!(
        bar(&i).second.map(|(_, f)| f.text).as_deref(),
        Some("100 Hz–10 kHz")
    );
    i.plays = Plays::Generator {
        signal: Signal::PeriodicPink {
            period: Samples(65_536),
        },
        band: None,
    };
    let b = bar(&i);
    assert_eq!(b.signal.text, "Periodic pink");
    assert_eq!(
        b.second.map(|(s, f)| (s, f.text)),
        Some((Second::Period, "65536 samples · 1.37 s".to_owned()))
    );
}

fn sweep() -> EssSpec {
    EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0))
}

#[test]
fn the_sweep_view_names_the_measurement_space_runs() {
    let mut i = at(StimState::Off);
    i.plays = Plays::Sweep {
        name: "Genelec 1 m",
        sweep: sweep(),
        repeats: 2,
    };
    i.sweep_idle = true;
    i.level = Dbfs(-30.0);
    i.next = Some(("Space arms: sweep Genelec 1 m · 3 s −30 dBFS", "Space arms"));
    let b = bar(&i);
    assert_eq!(
        line(&b),
        "STIM OFF | Sweep · Genelec 1 m | 20 Hz–20 kHz · 3 s × 2 | −30.0 dBFS | max −10.0 dBFS \
         | out 1, 2 | Space arms"
    );
    // Its settings are the measurement's: its dialog edits them.
    assert!(!b.signal.editable && !b.level.editable && !b.outputs.editable);
    assert!(!b.minus && !b.plus);
    assert!(b.badge_clickable);
    i.plays = Plays::NoSweep;
    i.next = Some(("Space sets up a sweep measurement", "Space: sweep…"));
    assert_eq!(
        line(&bar(&i)),
        "STIM OFF | Sweep · no sweep measurement | −30.0 dBFS | max −10.0 dBFS | out 1, 2 | \
         Space: sweep…"
    );
}

#[test]
fn a_sweep_run_says_its_step_and_esc() {
    let mut i = at(StimState::Firing);
    i.keys = StimKeys::Run;
    i.plays = Plays::Sweep {
        name: "Genelec 1 m",
        sweep: sweep(),
        repeats: 2,
    };
    i.run = Some(("sweep 1 of 2", Some("about 4 s left")));
    i.running_s = Some(3.0);
    let b = bar(&i);
    assert_eq!(b.running.as_deref(), Some("sweep 1 of 2 · about 4 s left"));
    assert_eq!(b.hint.as_deref(), Some("Esc stops (and discards it)"));
    assert!(!b.badge_clickable && !b.level.editable);
}

#[test]
fn another_clients_generator_is_read_only_with_take_over() {
    let mut i = at(StimState::Firing);
    i.held_by = Some("alice");
    i.keys = StimKeys::None;
    let b = bar(&i);
    assert_eq!(
        line(&b),
        "▶ FIRING | Pink | full band | −50.0 dBFS | max −10.0 dBFS | out 1, 2 | held by alice | \
         Take over | ■ Stop stimulus: Shift+Esc"
    );
    assert!(!b.signal.editable && !b.level.editable && !b.outputs.editable);
    assert!(!b.badge_clickable && !b.plus && !b.minus);
    assert_eq!(b.level.tip, HELD_TIP);
}

#[test]
fn with_several_rigs_it_names_the_rig_and_the_others() {
    let mut i = at(StimState::Off);
    i.rig = Some("pupu");
    let others = [Elsewhere {
        rig: "ketunkolo".into(),
        firing: true,
        level: Dbfs(-20.0),
        holder: None,
    }];
    i.elsewhere = &others;
    let b = bar(&i);
    assert_eq!(
        line(&b),
        "pupu | STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | out 1, 2 | Space \
         arms | ▶ ketunkolo −20 dBFS | ■ Stop stimulus: Shift+Esc"
    );
    assert_eq!(b.chips, [("▶ ketunkolo −20 dBFS".to_owned(), true)]);
    assert_eq!(b.stop_tip, "Shift+Esc stops every rig's stimulus");
}

#[test]
fn no_stream_and_not_connected_say_so() {
    let mut i = at(StimState::Off);
    i.link = BarLink::NoStream;
    let b = bar(&i);
    assert_eq!(b.badge, "NO STREAM");
    assert!(b.level.editable, "the level is set before a stream opens");
    i.link = BarLink::NotConnected;
    i.keys = StimKeys::None;
    let b = bar(&i);
    assert_eq!(b.badge, "NOT CONNECTED");
    assert!(!b.badge_clickable && !b.signal.editable && !b.level.editable);
    assert_eq!(b.badge_tip, "no rig answers: nothing can be armed");
}

#[test]
fn at_the_max_level_plus_is_off() {
    let mut i = at(StimState::Off);
    i.level = Dbfs(-10.0);
    let b = bar(&i);
    assert!(!b.plus && b.minus);
    i.ceiling = None;
    i.level = Dbfs(0.0);
    let b = bar(&i);
    assert!(!b.plus);
    assert_eq!(b.max, None);
    i.level = Dbfs(LEVEL_FLOOR);
    assert!(!bar(&i).minus);
}

#[test]
fn a_window_takes_the_bars_mouse_and_keys() {
    let mut i = at(StimState::Armed);
    i.window = true;
    i.keys = StimKeys::None;
    let b = bar(&i);
    assert_eq!(b.badge, "ARMED");
    assert!(!b.badge_clickable && !b.level.editable && b.hint.is_none());
}

#[test]
fn typing_shows_in_its_field() {
    let mut i = at(StimState::Off);
    i.typing = Some(Typing {
        field: BarField::Level,
        text: "-3",
        error: Some("above the max level −10.0 dBFS"),
    });
    let b = bar(&i);
    assert_eq!(
        b.level.typing,
        Some((
            "-3".to_owned(),
            Some("above the max level −10.0 dBFS".to_owned())
        ))
    );
    assert_eq!(b.second.and_then(|(_, f)| f.typing), None);
}

/// A narrow bar gives up the key hint, then the outputs' names, then the band, then the
/// max level; what sounds stays.
#[test]
fn a_narrow_bar_drops_hint_then_names_then_band() {
    let mut i = at(StimState::Off);
    let labels = [OutputSetup {
        channel: 0,
        label: Some("Main L".into()),
    }];
    i.labels = &labels;
    let b = bar(&i);
    let lines: Vec<String> = (0..StimBar::STEPS).map(|n| line(&b.narrowed(n))).collect();
    assert_eq!(
        lines,
        [
            "STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | Main L, out 2 | Space arms",
            "STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | Main L, out 2",
            "STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | out 1, 2",
            "STIM OFF | Pink | −50.0 dBFS | max −10.0 dBFS | out 1, 2",
            "STIM OFF | Pink | −50.0 dBFS | out 1, 2",
            "STIM OFF | Pink | −50.0 dBFS | out 1, 2",
        ]
    );
    assert_eq!(
        b.narrowed(2).outputs.tip,
        format!("Main L, out 2 · {OUTPUTS_TIP}")
    );
    // A sine's frequency never drops.
    i.plays = Plays::Generator {
        signal: Signal::Sine { freq: Hz(1000.0) },
        band: None,
    };
    assert!(bar(&i).narrowed(3).second.is_some());
}

#[test]
fn band_corners_are_typed() {
    let b = |lo: Option<f64>, hi: Option<f64>| {
        Ok(Some(BandLimit {
            highpass: lo.map(Hz),
            lowpass: hi.map(Hz),
            order: FilterOrder::Fourth,
        }))
    };
    assert_eq!(parse_band("100-10k"), b(Some(100.0), Some(10_000.0)));
    assert_eq!(parse_band(" 80 Hz – 2 kHz "), b(Some(80.0), Some(2000.0)));
    assert_eq!(parse_band("100-"), b(Some(100.0), None));
    assert_eq!(parse_band("-10k"), b(None, Some(10_000.0)));
    assert_eq!(parse_band("full"), Ok(None));
    assert_eq!(parse_band(""), Ok(None));
    assert_eq!(parse_band("-"), Ok(None));
    assert_eq!(parse_band("100"), Err(BAND_FORMS.to_owned()));
    assert!(parse_band("10k-100").is_err());
    assert_eq!(band_text(None), "full band");
    assert_eq!(
        band_text(b(Some(100.0), None).expect("a band").as_ref()),
        "above 100 Hz"
    );
    assert_eq!(
        band_text(b(None, Some(12_500.0)).expect("a band").as_ref()),
        "below 12.5 kHz"
    );
}

#[test]
fn a_period_is_a_power_of_two() {
    assert_eq!(parse_period("65536"), Ok(65_536));
    assert_eq!(parse_period("1024"), Ok(1024));
    assert!(parse_period("3000").is_err());
    assert!(parse_period("512").is_err());
    assert!(parse_period("x").is_err());
    assert_eq!(period_text(65_536, None), "65536 samples");
}

#[test]
fn a_typed_level_stays_under_the_max() {
    assert_eq!(parse_level("-20", Some(Dbfs(-10.0))), Ok(Dbfs(-20.0)));
    assert_eq!(parse_level("-20 dBFS", None), Ok(Dbfs(-20.0)));
    assert_eq!(
        parse_level("-5", Some(Dbfs(-10.0))),
        Err("above the max level −10.0 dBFS".to_owned())
    );
    assert!(parse_level("3", None).is_err());
    assert!(parse_level("loud", None).is_err());
}

#[test]
fn the_wheel_steps_third_octave_centres() {
    assert_eq!(step_third_octave(1000.0, 1), 1250.0);
    assert_eq!(step_third_octave(1000.0, -1), 800.0);
    assert_eq!(step_third_octave(1000.0, 3), 2000.0);
    // Off a centre, the first step lands on the nearest centre that way.
    assert_eq!(step_third_octave(997.0, 1), 1000.0);
    assert_eq!(step_third_octave(1003.0, -1), 1000.0);
    assert_eq!(step_third_octave(1003.0, 1), 1250.0);
    // The ends hold.
    assert_eq!(step_third_octave(20_000.0, 1), 20_000.0);
    assert_eq!(step_third_octave(20.0, -1), 20.0);
}

#[test]
fn running_time_is_minutes_and_seconds() {
    assert_eq!(running(0.0), "0:00");
    assert_eq!(running(42.9), "0:42");
    assert_eq!(running(723.0), "12:03");
}

#[test]
fn the_menus_list_every_signal_and_output() {
    assert_eq!(
        signal_menu().map(|(_, n)| n),
        ["Pink", "Periodic pink", "White", "Sine"]
    );
    let labels = [OutputSetup {
        channel: 1,
        label: Some("Sub".into()),
    }];
    assert_eq!(
        output_rows(&[0, 1, 2], &labels, &[1]),
        [
            (0, "out 1".to_owned(), false),
            (1, "Sub".to_owned(), true),
            (2, "out 3".to_owned(), false),
        ]
    );
}

#[test]
fn the_toasts_that_stay() {
    assert_eq!(
        plays(&Signal::Sine { freq: Hz(1000.0) }, Dbfs(-14.0), "out 1"),
        "sine 1000 Hz −14.0 dBFS → out 1"
    );
    assert_eq!(
        sweep_started(2, 3.5),
        "sweep playing: 2 × 3.5 s · Esc stops (and discards it)"
    );
    assert!(dynamics_started("Studer VCA", 30.0).starts_with("dynamics run playing: Studer VCA"));
}
