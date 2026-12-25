use ac2_proto::model::FilterOrder;
use ac2_proto::units::{Hz, Samples, Seconds};

use super::*;

const NEXT: (&str, &str) = ("Space arms: pink −50 dBFS → out 1, 2", "Space arms");

/// This app's own stimulus in `state`, pink at −50 dBFS on outputs 1 and 2 of a rig whose
/// max level is −10 dBFS, with the keys that state gives.
pub(super) fn at(state: StimState) -> BarInputs<'static> {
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
        keys: match state {
            StimState::Off => StimKeys::Off,
            StimState::Armed => StimKeys::Armed,
            StimState::FirePending | StimState::Firing => StimKeys::Playing,
            StimState::Arming | StimState::Stopping => StimKeys::None,
        },
        next: (state == StimState::Off).then_some(NEXT),
        running_s: None,
        run: None,
        run_stop: RunStop::Discards,
        elsewhere: &[],
        others: &[],
        stop_key: "Shift+Esc",
        window: false,
        meas_idle: false,
        run_held: false,
        levels: None,
        lock: None,
        signal_key: "0",
        level_key: "L",
        source: BarSource::Rig,
        typing: None,
    }
}

/// The fields left to right as one line, for a test to read at a glance.
pub(super) fn line(b: &StimBar) -> String {
    let mut v: Vec<String> = Vec::new();
    v.extend(b.rig.clone());
    v.push(b.badge.clone());
    v.push(b.signal.text.clone());
    v.extend(b.second.as_ref().map(|(_, f)| f.text.clone()));
    v.extend(b.lock.as_ref().map(|f| f.text.clone()));
    if b.settings {
        v.push(b.level.text.clone());
        v.extend(b.max.clone());
        v.push(b.outputs.text.clone());
    }
    v.extend(b.running.clone());
    v.extend(b.hint.clone());
    v.extend(b.chips.iter().map(|(t, _)| t.clone()));
    v.extend(b.fire.map(str::to_owned));
    v.extend(b.gen_chips.iter().map(|c| format!("{} ■", c.text)));
    v.extend(b.gen_more.as_ref().map(|m| m.text.clone()));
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
    assert_eq!(b.hint_tip, format!("{} · L or click: type a level", NEXT.0));
    assert!(b.minus && b.plus);
}

#[test]
fn armed_is_amber_with_its_keys() {
    let b = bar(&at(StimState::Armed));
    assert_eq!(
        line(&b),
        "ARMED | Pink | full band | −50.0 dBFS | max −10.0 dBFS | out 1, 2 | Space disarms | ▶ Fire: Enter | ■ Stop stimulus: Shift+Esc"
    );
    assert_eq!(
        (b.badge_tone, b.badge_filled, b.edge),
        (Tone::Warn, true, Some(Tone::Warn))
    );
    // The badge never fires: a double click on it arms and disarms, and the fire is its
    // own button at the other end.
    assert_eq!(b.badge_tip, "click: disarm (Space) · ▶ Fire plays it");
    assert_eq!(b.fire, Some(FIRE));
    assert_eq!(bar(&at(StimState::Off)).fire, None);
    assert_eq!(bar(&at(StimState::Firing)).fire, None);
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
            on_bin: false,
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
        sweep: sweep(),
        repeats: 2,
    };
    i.source = BarSource::Run("Genelec 1 m");
    i.meas_idle = true;
    i.level = Dbfs(-30.0);
    i.next = Some(("Space arms: sweep Genelec 1 m · 3 s −30 dBFS", "Space arms"));
    let b = bar(&i);
    assert_eq!(
        line(&b),
        "STIM OFF | Sweep | 20 Hz–20 kHz · 3 s × 2 | −30.0 dBFS | max −10.0 dBFS \
         | out 1, 2 | Space arms"
    );
    assert_eq!(
        b.source.as_ref().map(|f| f.text.as_str()),
        Some("Genelec 1 m")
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
        sweep: sweep(),
        repeats: 2,
    };
    i.run = Some(("sweep 1 of 2", Some("about 4 s left")));
    i.running_s = Some(3.0);
    let b = bar(&i);
    assert_eq!(b.running.as_deref(), Some("sweep 1 of 2 · about 4 s left"));
    assert_eq!(b.hint.as_deref(), Some("Esc stops (and discards it)"));
    i.run_stop = RunStop::KeepsLevels;
    assert_eq!(
        bar(&i).hint.as_deref(),
        Some("Esc stops (keeps the finished levels)")
    );
    i.run_stop = RunStop::KeepsSteps;
    let steps = bar(&i);
    assert_eq!(
        steps.hint.as_deref(),
        Some("Esc stops (keeps the finished steps)")
    );
    assert!(!b.badge_clickable && !b.level.editable);
}

#[test]
fn with_several_rigs_it_names_the_rig_and_the_others() {
    let mut i = at(StimState::Off);
    i.rig = Some("pupu");
    let others = [Elsewhere {
        rig: "ketunkolo".into(),
        firing: true,
        level: Dbfs(-20.0),
    }];
    i.elsewhere = &others;
    let b = bar(&i);
    assert_eq!(
        line(&b),
        "pupu | STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | out 1, 2 | Space \
         arms | ▶ ketunkolo −20 dBFS | ■ Stop stimulus: Shift+Esc"
    );
    assert_eq!(b.chips, [("▶ ketunkolo −20 dBFS".to_owned(), true)]);
    assert_eq!(b.stop_tip, "Shift+Esc stops every generator of every rig");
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

/// A narrow bar gives up the other generators' chips (none here), then the key hint, then the outputs' names, then the band, then the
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
            // No other generator: the chips' step changes nothing.
            "STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | Main L, out 2 | Space arms",
            "STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | Main L, out 2",
            "STIM OFF | Pink | full band | −50.0 dBFS | max −10.0 dBFS | out 1, 2",
            "STIM OFF | Pink | −50.0 dBFS | max −10.0 dBFS | out 1, 2",
            "STIM OFF | Pink | −50.0 dBFS | out 1, 2",
            "STIM OFF | Pink | −50.0 dBFS | out 1, 2",
        ]
    );
    assert_eq!(
        b.narrowed(3).outputs.tip,
        format!("Main L, out 2 · {OUTPUTS_TIP}")
    );
    // A sine's frequency never drops.
    i.plays = Plays::Generator {
        signal: Signal::Sine {
            freq: Hz(1000.0),
            on_bin: false,
        },
        band: None,
    };
    assert!(bar(&i).narrowed(4).second.is_some());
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
    assert_eq!(parse_band("100-10k", None), b(Some(100.0), Some(10_000.0)));
    assert_eq!(
        parse_band(" 80 Hz – 2 kHz ", None),
        b(Some(80.0), Some(2000.0))
    );
    assert_eq!(parse_band("100-", None), b(Some(100.0), None));
    assert_eq!(parse_band("-10k", None), b(None, Some(10_000.0)));
    assert_eq!(parse_band("full", None), Ok(None));
    assert_eq!(parse_band("", None), Ok(None));
    assert_eq!(parse_band("-", None), Ok(None));
    assert_eq!(parse_band("100", None), Err(BAND_FORMS.to_owned()));
    assert!(parse_band("10k-100", None).is_err());
    // At 48 kHz a corner must be below 24 kHz; the low corner below the high one whatever
    // the rate.
    assert_eq!(
        parse_band("100-20k", Some(48_000)),
        b(Some(100.0), Some(20_000.0))
    );
    assert_eq!(
        parse_band("100-24k", Some(48_000)),
        Err(corner_above_half(48_000))
    );
    assert_eq!(
        parse_band("30k-", Some(48_000)),
        Err(corner_above_half(48_000))
    );
    assert!(parse_band("1k-1k", Some(48_000)).is_err());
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

/// A run of any kind armed or playing: no field changes, and each one's hover says why and
/// what to do, whatever the run plays.
#[test]
fn a_run_armed_or_playing_locks_every_field() {
    let sine = Signal::Sine {
        freq: Hz(1000.0),
        on_bin: false,
    };
    let signals = [
        sine,
        Signal::Pink,
        Signal::PeriodicPink {
            period: Samples(48_000),
        },
    ];
    let lock = crate::bin_lock::LockShown {
        state: "on bin".into(),
        freq: "1000 Hz".into(),
        tip: "its own".into(),
    };
    for (signal, levels) in signals
        .into_iter()
        .flat_map(|s| [(s, None), (s, Some("−50.0"))])
    {
        for state in [StimState::Armed, StimState::Firing] {
            let mut i = at(state);
            i.run_held = true;
            i.plays = Plays::Generator { signal, band: None };
            i.levels = levels;
            i.lock = (signal == sine).then_some(&lock);
            let b = bar(&i);
            assert!(!b.minus && !b.plus);
            assert_eq!(
                (b.minus_tip, b.plus_tip),
                (Locked::Run.text(), Locked::Run.text())
            );
            assert_eq!(b.lock.is_some(), signal == sine);
            let second = b.second.expect("a second field").1;
            for f in [b.signal, second, b.level, b.outputs]
                .into_iter()
                .chain(b.lock)
            {
                assert!(!f.editable, "{f:?}");
                assert_eq!(f.tip, Locked::Run.text(), "{f:?}");
            }
        }
    }
    assert!(Locked::Run.text().chars().count() <= 80);
}

/// The sine reads the frequency played, its lock beside it, and its hover what was typed.
#[test]
fn the_sine_says_how_it_is_played() {
    use ac2_proto::model::{BinLock, Played};
    let mut i = at(StimState::Firing);
    i.plays = Plays::Generator {
        signal: Signal::Sine {
            freq: Hz(1000.0),
            on_bin: true,
        },
        band: None,
    };
    let locks = [("Spectrum".to_owned(), BinLock::Applies)];
    let fired = crate::bin_lock::Fired {
        played: Played {
            freq: Hz(1000.48828125),
            bins_of: Some(65_536),
        },
        locks: &locks,
        fs: Some(96_000),
        spectra_running: true,
    };
    let shown = crate::bin_lock::shown(Hz(1000.0), true, Some(&fired), false);
    i.lock = Some(&shown);
    let b = bar(&i);
    let (_, freq) = b.second.clone().expect("a sine's frequency");
    assert_eq!(freq.text, "1000.49 Hz");
    assert!(
        freq.tip
            .starts_with("typed 1000 Hz; nearest bin of the 65536 pt FFT at 96 kHz · "),
        "{}",
        freq.tip
    );
    let lock = b.lock.expect("a sine's lock");
    assert_eq!(lock.text, "on bin");
    assert!(lock.editable);
    // Noise has no lock to show.
    i.plays = Plays::Generator {
        signal: Signal::Pink,
        band: None,
    };
    assert_eq!(bar(&i).lock, None);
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
    // One floor for typed and stepped levels: −90 dBFS, or a max level below it.
    assert!(parse_level("-120", None).is_err());
    assert_eq!(parse_level("-100", Some(Dbfs(-100.0))), Ok(Dbfs(-100.0)));
}

/// A step lands on a tenth of a decibel and between the floor and the max level, never
/// above a max level that is not on a tenth, and never panics on a max below the floor.
#[test]
fn a_stepped_level_stays_between_the_floor_and_the_max() {
    assert_eq!(
        stepped_level(Dbfs(-50.0), 1.0, Some(Dbfs(-10.0))),
        Dbfs(-49.0)
    );
    assert_eq!(
        stepped_level(Dbfs(-20.5), 1.0, Some(Dbfs(-20.04))),
        Dbfs(-20.04)
    );
    assert_eq!(stepped_level(Dbfs(-89.5), -3.0, None), Dbfs(LEVEL_FLOOR));
    assert_eq!(
        stepped_level(Dbfs(-100.0), 1.0, Some(Dbfs(-100.0))),
        Dbfs(-100.0)
    );
    assert_eq!(
        stepped_level(Dbfs(-100.0), -1.0, Some(Dbfs(-100.0))),
        Dbfs(-100.0)
    );
    assert_eq!(stepped_level(Dbfs(-0.5), 1.0, None), Dbfs(0.0));
}

#[test]
fn the_wheel_steps_third_octave_centres() {
    assert_eq!(step_third_octave(1000.0, 1, None), 1250.0);
    assert_eq!(step_third_octave(1000.0, -1, None), 800.0);
    assert_eq!(step_third_octave(1000.0, 3, None), 2000.0);
    // Off a centre, the first step lands on the nearest centre that way.
    assert_eq!(step_third_octave(997.0, 1, None), 1000.0);
    assert_eq!(step_third_octave(1003.0, -1, None), 1000.0);
    assert_eq!(step_third_octave(1003.0, 1, None), 1250.0);
    // The ends hold.
    assert_eq!(step_third_octave(20_000.0, 1, None), 20_000.0);
    assert_eq!(step_third_octave(20.0, -1, None), 20.0);
    // Only centres under half the sample rate: at 32 kHz the top one is 12.5 kHz.
    assert_eq!(step_third_octave(10_000.0, 5, Some(32_000)), 12_500.0);
    assert_eq!(step_third_octave(20_000.0, -1, Some(32_000)), 12_500.0);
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
    let plain = |rows: Vec<OutputRow>| -> Vec<(u16, String, bool, Option<&str>)> {
        rows.into_iter()
            .map(|r| (r.channel, r.name, r.ticked, r.note.map(OutputNote::text)))
            .collect()
    };
    // A device's outputs are its channels: no note.
    assert_eq!(
        plain(output_rows(&[0, 1, 2], &labels, &[1], None, &[])),
        [
            (0, "out 1".to_owned(), false, None),
            (1, "Sub".to_owned(), true, None),
            (2, "out 3".to_owned(), false, None),
        ]
    );
    // Graph ports: each row says what it was connected to at open, in order, nothing
    // ticked for being a stimulus output.
    let connected = Connected {
        stimulus: &[2],
        loopback: Some(0),
    };
    assert_eq!(
        plain(output_rows(&[0, 1, 2], &labels, &[1], Some(connected), &[])),
        [
            (0, "out 1".to_owned(), false, Some("loopback")),
            (1, "Sub".to_owned(), true, Some("not connected at open")),
            (2, "out 3".to_owned(), false, Some("stimulus output")),
        ]
    );
}

#[test]
fn the_toasts_that_stay() {
    assert_eq!(
        plays(
            &Signal::Sine {
                freq: Hz(1000.0),
                on_bin: false
            },
            Dbfs(-14.0),
            "out 1"
        ),
        "sine 1000 Hz −14.0 dBFS → out 1"
    );
    assert_eq!(
        sweep_started(2, 3.5, RunStop::Discards),
        "sweep playing: 2 × 3.5 s · Esc stops (and discards it)"
    );
    assert!(dynamics_started("Studer VCA", 30.0).starts_with("dynamics run playing: Studer VCA"));
}

/// The bar names whose settings it shows beside the badge: none for the rig's own, the
/// measurement's name, `· rig settings` for one keeping none, `· deleted` once gone; a
/// narrow bar keeps the name alone.
#[test]
fn the_source_names_the_measurement_whose_stimulus_shows() {
    let with = |source| {
        bar(&BarInputs {
            source,
            ..at(StimState::Off)
        })
    };
    assert_eq!(with(BarSource::Rig).source, None);
    let text = |b: &StimBar| b.source.as_ref().map(|f| f.text.clone());
    assert_eq!(
        text(&with(BarSource::Meas("TF 1"))).as_deref(),
        Some("TF 1")
    );
    let unset = with(BarSource::Unset("TF 1"));
    assert_eq!(text(&unset).as_deref(), Some("TF 1 · rig settings"));
    let gone = with(BarSource::Gone("TF 1"));
    assert_eq!(text(&gone).as_deref(), Some("TF 1 · deleted"));
    let narrow = gone.narrowed(5);
    assert_eq!(text(&narrow).as_deref(), Some("TF 1"));
    assert!(
        narrow
            .source
            .expect("named")
            .tip
            .starts_with("TF 1 · deleted · ")
    );
    assert!(
        !with(BarSource::Meas("TF 1"))
            .source
            .expect("named")
            .editable
    );
}

#[test]
fn a_stored_stimulus_the_rig_cannot_play_is_refused_in_words() {
    assert_eq!(
        stored_above_max("TF 1", Dbfs(-5.0), Dbfs(-10.0)),
        "TF 1's level −5.0 dBFS is above the max level −10.0 dBFS: lower it in the stimulus bar"
    );
    assert_eq!(
        stored_misfits("TF 1", 48_000),
        "TF 1's sine or band does not fit the 48 kHz rate: change it in the stimulus bar"
    );
    assert_eq!(
        stored_outputs_missing("TF 1", 2),
        "TF 1's outputs are not all on the open audio I/O (2 outputs): change them in the \
         stimulus bar"
    );
    assert_eq!(
        stored_outputs_missing("TF 1", 1),
        "TF 1's outputs are not all on the open audio I/O (1 output): change them in the \
         stimulus bar"
    );
    assert_eq!(stored_with("TF 1"), "TF 1: stimulus");
}

/// A name longer than the source's cell ends in `…` at its width, the whole name on hover;
/// the cell is as wide whatever the name, so the fields after it never move.
#[test]
fn the_source_is_elided_at_its_cell() {
    let long = "Main left hang upper array";
    let f = source(BarSource::Meas(long)).expect("a source");
    assert_eq!(f.text.chars().count(), SOURCE_CHARS);
    assert!(f.text.ends_with('…'), "{}", f.text);
    assert!(f.tip.contains(long), "{}", f.tip);
    let f = source(BarSource::Unset(long)).expect("a source");
    assert_eq!(f.text.chars().count(), SOURCE_CHARS);
    assert!(f.text.ends_with("… · rig settings"), "{}", f.text);
    let short = source(BarSource::Meas("Sub")).expect("a source");
    assert_eq!(short.text, "Sub");
    assert_eq!(elide("Sub", SOURCE_CHARS), "Sub");
}

/// A run of several levels shows them as its list, read-only, and says where they are
/// edited: the level field never offers a value that would change nothing.
#[test]
fn a_list_of_levels_is_shown_and_not_editable() {
    let list = levels_text(&[Dbfs(-30.0), Dbfs(-20.0), Dbfs(-10.0)]);
    assert_eq!(list, "−30.0, −20.0, −10.0 dBFS");
    let b = bar(&BarInputs {
        levels: Some(&list),
        ..at(StimState::Armed)
    });
    assert_eq!(b.level.text, list);
    assert_eq!(b.level.tip, LEVELS_TIP);
    assert!(!b.level.editable && !b.minus && !b.plus);
    // One level: the level field as before.
    let b = bar(&at(StimState::Armed));
    assert!(b.level.editable && b.level.text == "−50.0 dBFS");
}
