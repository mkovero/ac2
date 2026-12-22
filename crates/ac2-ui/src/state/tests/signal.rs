//! Reducer tests of the generator's signal: set on the Settings › Audio I/O rows, a sine
//! sent as typed with its bin lock, and the frequency the daemon plays it at shown.

use super::sweep::{next_hint, sweep_once};
use super::*;
use ac2_proto::samples::OneGen;
use ac2_scene::stimulus::SignalRow;

/// The test daemon's one spectrum (Sub) has 8192 points at 48 kHz: bins 5.859375 Hz
/// apart, the 171st nearest 1 kHz.
const BIN_1K: f64 = 171.0 * 48_000.0 / 8192.0;
const SUB: MeasId = MeasId(2);

/// The signals the arms and settings changes in `r` send (a fire sends none: it plays
/// what is armed).
fn signals(r: &[Request]) -> Vec<Signal> {
    r.iter()
        .filter_map(|x| match x {
            Request::StimSettings(s) => Some(s.signal),
            Request::StimArm { settings, .. } => Some(settings.signal),
            _ => None,
        })
        .collect()
}

/// A sine as typed, the bin lock on.
fn sine(hz: f64) -> Signal {
    Signal::Sine {
        freq: Hz(hz),
        on_bin: true,
    }
}

/// A sine as typed, the bin lock off.
fn as_typed(hz: f64) -> Signal {
    Signal::Sine {
        freq: Hz(hz),
        on_bin: false,
    }
}

/// The daemon's generator firing this client's `signal`, played at `played` on the bins of
/// the 8192-point FFT, with `locks` for its spectra.
fn firing(t: &mut T, signal: Signal, played: f64, locks: Vec<SpectrumBinLock>) {
    t.remirror(|s| {
        let g = &mut s.generator;
        g.set_owner(Some(ClientId("c1".into())));
        g.set_owner_local(true);
        g.set_armed(true);
        g.set_firing(true);
        g.set_settings(Some(GeneratorSettings {
            signal,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        }));
        g.set_played(Some(Played {
            freq: Hz(played),
            bins_of: (!locks.is_empty()).then_some(8192),
        }));
        g.bin_lock = locks;
    });
}

/// Settings on the Audio I/O page, at the signal row.
fn open_rows(t: &mut T) {
    t.st.open_settings(Page::AudioIo, &mut Vec::new());
    if let Overlay::Settings(s) = &mut t.st.overlay {
        s.focus_signal(SignalRow::Signal);
    }
    let s = t.st.overlay.settings().expect("Settings open");
    assert_eq!(s.page, Page::AudioIo);
    assert_eq!(s.signal.focus, Some(SignalRow::Signal));
    assert!(!s.on_ceiling);
}

fn rows(t: &T) -> &crate::settings::SignalRows {
    &t.st.overlay.settings().expect("Settings open").signal
}

/// A sweep is armed and run from the sweep view with its own signal; the generator's
/// signal (pink, untouched) is what Space arms on a live view after it.
#[test]
fn a_sweep_arm_leaves_the_generators_signal() {
    let mut t = T::new();
    sweep_once(&mut t);
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Pink);
    assert!(t.st.sweep_view());
    let r = t.key("Space");
    assert!(
        matches!(r.as_slice(), [Request::StimArm { meas: Some(_), .. }]),
        "{r:?}"
    );
    assert_eq!(t.st.overlay, Overlay::None);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    // Armed with the sweep, Space on a live view disarms it, as on every view; the next
    // arms the generator's pink noise.
    t.go(PaneKind::Transfer);
    let r = t.key("Space");
    assert!(matches!(r.as_slice(), [Request::StimStopGen(_)]), "{r:?}");
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    let r = t.key("Space");
    assert_eq!(signals(&r), [Signal::Pink]);
}

/// A chosen sine is what Space arms on the live views before and after a sweep ran; the
/// sweep itself plays its own signal, and a choice made while a sweep is set up waits for
/// the next live arm.
#[test]
fn a_chosen_sine_outlives_a_sweep() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Sine;
    t.st.rig.stimulus.sine.on_bin = false;
    let sine = as_typed;
    sweep_once(&mut t);
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Sine);
    // On the sweep view the keys still name the sweep, never the sine.
    assert!(t.st.sweep_view());
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Space arms: sweep Sweep 1 · 3 s −50 dBFS")
    );
    t.go(PaneKind::Transfer);
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Space arms: sine 1000 Hz −50 dBFS → out 1")
    );
    let r = t.key("Space");
    match r.as_slice() {
        [Request::StimArm { settings, .. }] => assert_eq!(settings.signal, sine(1000.0)),
        other => panic!("{other:?}"),
    }
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));

    // Armed and silent, over to the sweep view: the bar there is the sweep's, and Space
    // arms its own signal beside the armed sine.
    t.go(PaneKind::Distortion);
    let r = t.key("Space");
    assert!(
        matches!(r.as_slice(), [Request::StimArm { meas: Some(_), .. }]),
        "the sweep's measurement: {r:?}"
    );
    // The rows lock as the bar does while the sweep is set up: the armed sweep is left alone.
    open_rows(&mut t);
    let r = t.key("ArrowRight");
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.last_toast(), ac2_scene::stim_bar::Locked::Plan.text());
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Sine);
    assert!(t.st.rig.sweep.plan.is_some());
    t.key("Escape");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Enter fires: sweep Sweep 1 · 3 s −50 dBFS")
    );
    t.go(PaneKind::Transfer);
    assert!(matches!(
        t.key("Space").as_slice(),
        [Request::StimStopGen(_)]
    ));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped(None)));
    let r = t.key("Space");
    assert_eq!(signals(&r), [sine(1000.0)]);
    assert_eq!(t.st.rig.stimulus.signal, sine(1000.0));
}

/// ←/→ on the signal row step through pink, periodic pink, white and sine, round from
/// either end; the sine is complete at once at 1 kHz with its bin lock on, and is what the
/// next Space arms, as typed: the daemon puts it on a bin.
#[test]
fn the_signal_row_chooses_and_a_sine_starts_at_1_khz() {
    let mut t = T::new();
    t.st.rig.stimulus.level = Dbfs(-20.0);
    open_rows(&mut t);
    for (key, kind) in [
        ("ArrowLeft", SignalKind::Sine),
        ("ArrowRight", SignalKind::Pink),
        ("ArrowRight", SignalKind::PeriodicPink),
        ("ArrowRight", SignalKind::White),
        ("ArrowRight", SignalKind::Sine),
    ] {
        let r = t.key(key);
        assert!(r.is_empty(), "{key}: {r:?}");
        assert_eq!(t.st.rig.stimulus.generator, kind, "{key}");
    }
    assert_eq!(t.st.rig.stimulus.sine, ac2_scene::stimulus::DEFAULT_SINE);
    assert_eq!(rows(&t).focus, Some(SignalRow::Signal));
    assert_eq!(
        ac2_scene::stimulus::sine_freq_value(t.st.rig.stimulus.sine, t.st.sine_played()),
        "1000 Hz"
    );
    t.key("Escape");
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Space arms: sine 1000 Hz −20 dBFS → out 1")
    );
    let r = t.key("Space");
    match r.as_slice() {
        [Request::StimArm { settings, .. }] => assert_eq!(settings.signal, sine(1000.0)),
        other => panic!("{other:?}"),
    }
}

/// The frequency row is typed in place and applied on Enter, read and refused as the
/// bar does, and sent at once while armed; playing, the row shows the frequency played
/// after the one typed, and the bar's lock item turns the lock off and on in place.
#[test]
fn the_sine_rows_are_typed_toggled_and_sent_while_live() {
    let mut t = T::new();
    t.adhoc();
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    open_rows(&mut t);
    let r = t.key("ArrowLeft");
    assert_eq!(signals(&r), [sine(1000.0)]);
    t.key("ArrowDown");
    assert_eq!(rows(&t).focus, Some(SignalRow::Frequency));
    assert!(t.st.overlay.settings().is_some_and(Settings::typing));
    for (text, error) in [
        ("", "type the sine's frequency (e.g. 1k), then Enter"),
        ("0", "\"0\": frequency must be positive"),
        ("1 v", "\"1 v\": unknown unit \"v\" (expected hz or khz)"),
        ("x", "\"x\": expected a number followed by a unit"),
        ("24k", "a sine must be below 24000 Hz, half the sample rate"),
    ] {
        t.text(text);
        let r = t.key("Enter");
        assert!(r.is_empty(), "{text}: {r:?}");
        assert_eq!(rows(&t).error.as_deref(), Some(error), "{text}");
        assert_eq!(rows(&t).text, text, "{text}");
        for _ in text.chars() {
            t.key("Backspace");
        }
        assert_eq!(rows(&t).text, "", "{text}");
        assert_eq!(t.st.rig.stimulus.sine.freq, Hz(1000.0), "{text}");
    }
    // Typing clears the refusal; letters are text here, not keys of the page.
    t.type_key("2", "2");
    assert_eq!(rows(&t).error, None);
    t.type_key("K", "k");
    assert_eq!(rows(&t).text, "2k");
    let r = t.key("Enter");
    let bin_2k = 341.0 * 48_000.0 / 8192.0;
    assert_eq!(signals(&r), [sine(2000.0)]);
    assert_eq!(rows(&t).text, "");
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(2000.0));

    // Playing: the row reads what the daemon plays after what was typed.
    t.key("Escape");
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Fired(taken())));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    firing(&mut t, sine(2000.0), bin_2k, applies(&[SUB]));
    assert_eq!(
        ac2_scene::stimulus::sine_freq_value(t.st.rig.stimulus.sine, t.st.sine_played()),
        "2000 Hz → 1998.05 Hz"
    );
    // The bar's lock item off sends the sine as typed, on again with its lock.
    let r = t.st.apply(Msg::Bar(BarMsg::Lock), &t.keys.clone());
    assert_eq!(signals(&r), [as_typed(2000.0)]);
    assert!(!t.st.rig.stimulus.sine.on_bin);
    let r = t.st.apply(Msg::Bar(BarMsg::Lock), &t.keys.clone());
    assert_eq!(signals(&r), [sine(2000.0)]);
    assert!(t.st.rig.stimulus.sine.on_bin);
    assert_eq!(set_level(&r[0]), Some(-20.0));
    open_rows(&mut t);
    // The mouse: ‹/› act on a choice row, a click on the frequency row focuses it.
    let r = t.st.apply(
        Msg::Settings(SettingsMsg::Signal(SignalRow::Frequency, 0)),
        &t.keys,
    );
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(rows(&t).focus, Some(SignalRow::Frequency));
    let r = t.st.apply(
        Msg::Settings(SettingsMsg::Signal(SignalRow::Signal, 1)),
        &t.keys,
    );
    assert_eq!(signals(&r), [Signal::Pink]);
    assert_eq!(rows(&t).focus, Some(SignalRow::Signal));
}

/// The frequency row is there under a noise too: what is typed there is kept for the next
/// sine, and what plays stays the noise it was.
#[test]
fn a_sine_frequency_typed_under_a_noise_changes_nothing_that_plays() {
    let mut t = T::new();
    t.adhoc();
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    open_rows(&mut t);
    t.key("ArrowDown");
    assert_eq!(rows(&t).focus, Some(SignalRow::Frequency));
    t.text("2k");
    let r = t.key("Enter");
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Pink);
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(2000.0));
    t.key("ArrowUp");
    let r = t.key("ArrowLeft");
    assert_eq!(signals(&r), [sine(2000.0)]);
}

fn applies(meas: &[MeasId]) -> Vec<SpectrumBinLock> {
    meas.iter()
        .map(|&meas| SpectrumBinLock {
            meas,
            lock: BinLock::Applies,
        })
        .collect()
}

/// The bar reads what the daemon plays: before it fires, the frequency typed and the lock
/// on; firing, the bin's frequency and `on bin`, the hover naming what was typed and each
/// spectrum read between bins; a spectrum started or stopped sends nothing, the daemon
/// moves the sine itself.
#[test]
fn the_bar_reads_the_sine_the_daemon_plays() {
    let mut t = T::new();
    t.adhoc();
    t.pink_at(-20.0);
    t.st.rig.stimulus.generator = SignalKind::Sine;
    let lock = |t: &T| {
        let b = t.st.stim_bar();
        let freq = b.second.map(|(_, f)| f.text).unwrap_or_default();
        let lock = b.lock.expect("a sine's lock");
        (freq, lock.text, lock.tip)
    };
    assert_eq!(
        (lock(&t).0, lock(&t).1),
        ("1000 Hz".to_owned(), "bin lock on".to_owned())
    );
    let r = t.key("Space");
    assert_eq!(signals(&r), [sine(1000.0)]);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Fired(taken())));
    let remote = SpectrumBinLock {
        meas: MeasId(9),
        lock: BinLock::DoesNotApply {
            why: LockOff::RemoteInput,
        },
    };
    firing(
        &mut t,
        sine(1000.0),
        BIN_1K,
        [applies(&[SUB]), vec![remote]].concat(),
    );
    let (freq, state, tip) = lock(&t);
    assert_eq!((freq.as_str(), state.as_str()), ("1001.95 Hz", "on bin"));
    assert!(
        tip.starts_with("typed 1000 Hz; nearest bin of the 8192 pt FFT at 48 kHz"),
        "{tip}"
    );
    assert!(
        tip.contains("\"measurement 9\" (another rig's clock) reads between bins"),
        "{tip}"
    );
    // A spectrum stopped: the daemon moves the sine; the app sends nothing.
    let r = t.remirror(|s| {
        for m in &mut s.measurements {
            m.running = false;
        }
    });
    assert_eq!(signals(&r), []);
}

/// The palette's (and the pane menu's) command turns the lock on and off as the bar's item
/// does; with no sine it says why it does nothing.
#[test]
fn the_command_toggles_the_lock() {
    let mut t = T::new();
    t.adhoc();
    t.pink_at(-20.0);
    let r =
        t.st.apply(Msg::Command(CommandId::SineLock), &t.keys.clone());
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.last_toast(), ac2_scene::bin_lock::NOT_A_SINE);
    t.st.rig.stimulus.generator = SignalKind::Sine;
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(armed_reply())));
    let r =
        t.st.apply(Msg::Command(CommandId::SineLock), &t.keys.clone());
    assert_eq!(signals(&r), [as_typed(1000.0)]);
    assert_eq!(
        t.st.stim_bar().lock.map(|l| l.text).as_deref(),
        Some("as typed")
    );
}

/// Stopped with the lock on and every running spectrum on another rig's input, the bar
/// says what it will say firing (no spectrum on this rig's clock to lock to), not `bin lock
/// on`; with a spectrum on this rig's own input it says `bin lock on`.
#[test]
fn a_stopped_lock_reads_as_firing_when_every_spectrum_is_another_rigs() {
    use ac2_proto::model::{MeasKind, REMOTE_BASE, RemoteInput};
    let mut t = T::new();
    t.pink_at(-20.0);
    t.st.rig.stimulus.generator = SignalKind::Sine;
    let lock = |t: &T| t.st.stim_bar().lock.expect("a sine's lock").text;
    assert_eq!(lock(&t), "bin lock on");
    let on_remote = |s: &mut State| {
        if let Some(o) = &mut s.stream.open {
            o.config.input_channels.push(REMOTE_BASE);
            o.config.remote_inputs = vec![RemoteInput {
                slot: 0,
                rig: RigId(7),
                rig_name: "ketunkolo".into(),
                channel: 3,
            }];
        }
        for m in &mut s.measurements {
            if let MeasKind::Spectrum { config } = &mut m.config.kind {
                config.input = REMOTE_BASE;
                m.running = true;
            }
        }
    };
    t.remirror(on_remote);
    assert_eq!(lock(&t), "bin lock does not apply: input of another rig");
    // The spectrum back on this rig's own input.
    t.remirror(|s| {
        for m in &mut s.measurements {
            if let MeasKind::Spectrum { config } = &mut m.config.kind {
                config.input = 0;
            }
        }
    });
    assert_eq!(lock(&t), "bin lock on");
}
