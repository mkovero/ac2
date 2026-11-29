//! Reducer tests of the generator's signal: set on the Settings › Audio I/O rows, and a sine resolved onto an FFT bin of the running
//! spectrum measurements whenever it is sent.

use super::sweep::{next_hint, sweep_once};
use super::*;
use ac2_proto::model::SpecResolution;
use ac2_scene::stimulus::SignalRow;

/// The test daemon's one spectrum (Sub) has 8192 points at 48 kHz: bins 5.859375 Hz
/// apart, the 171st nearest 1 kHz.
const BIN_1K: f64 = 171.0 * 48_000.0 / 8192.0;

fn signals(r: &[Request]) -> Vec<(Signal, bool, bool)> {
    r.iter()
        .filter_map(|x| match x {
            Request::StimSet(d) => Some((d.settings.signal, d.armed, d.firing)),
            Request::StimFire(s) => Some((s.signal, true, true)),
            Request::StimArm { settings, .. } => Some((settings.signal, true, false)),
            _ => None,
        })
        .collect()
}

fn sine(hz: f64) -> Signal {
    Signal::Sine { freq: Hz(hz) }
}

/// Every spectrum measurement of the mirrored state given `resolution`.
fn set_resolution(t: &mut T, resolution: SpecResolution) {
    t.remirror(|s| {
        for m in &mut s.measurements {
            if let MeasKind::Spectrum { config } = &mut m.config.kind {
                config.resolution = resolution;
            }
        }
    });
}

/// A second spectrum measurement of `fft_len` points beside Sub.
fn add_spectrum(t: &mut T, id: u32, fft_len: u32) {
    t.remirror(|s| {
        let mut m = s
            .measurements
            .iter()
            .find(|m| matches!(m.config.kind, MeasKind::Spectrum { .. }))
            .cloned()
            .expect("a spectrum");
        m.id = MeasId(id);
        m.config.name = format!("Spectrum {id}");
        if let MeasKind::Spectrum { config } = &mut m.config.kind {
            config.resolution = SpecResolution::Fixed { fft_len };
        }
        s.measurements.push(m);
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
        matches!(r.as_slice(), [Request::StimArm { settings, .. }]
            if matches!(settings.signal, Signal::Ess { .. })),
        "{r:?}"
    );
    assert_eq!(t.st.overlay, Overlay::None);
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(None)));
    // Armed with the sweep, Space on a live view disarms it, as on every view; the next
    // arms the generator's pink noise.
    t.go(PaneKind::Transfer);
    let r = t.key("Space");
    assert!(matches!(r.as_slice(), [Request::StimStop]), "{r:?}");
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped));
    let r = t.key("Space");
    assert_eq!(signals(&r), [(Signal::Pink, true, false)]);
}

/// A chosen sine is what Space arms on the live views before and after a sweep ran; the
/// sweep itself plays its own signal, and a choice made while a sweep is set up waits for
/// the next live arm.
#[test]
fn a_chosen_sine_outlives_a_sweep() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Sine;
    t.st.rig.stimulus.sine.on_bin = false;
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
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(None)));

    // Armed and silent, over to the sweep view: Space there disarms, the next arms the
    // sweep's own signal.
    t.go(PaneKind::Distortion);
    let r = t.key("Space");
    assert!(matches!(r.as_slice(), [Request::StimStop]), "{r:?}");
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped));
    let r = t.key("Space");
    assert!(
        matches!(signals(&r).as_slice(), [(Signal::Ess { .. }, true, false)]),
        "{r:?}"
    );
    // The rows lock as the bar does while the sweep is set up: the armed sweep is left alone.
    open_rows(&mut t);
    let r = t.key("ArrowRight");
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(t.last_toast(), ac2_scene::stim_bar::Locked::Plan.text());
    assert_eq!(t.st.rig.stimulus.generator, SignalKind::Sine);
    assert!(matches!(t.st.rig.stimulus.signal, Signal::Ess { .. }));
    t.key("Escape");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(None)));
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Enter fires: sweep Sweep 1 · 3 s −50 dBFS")
    );
    t.go(PaneKind::Transfer);
    assert!(matches!(t.key("Space").as_slice(), [Request::StimStop]));
    t.conn(ConnEvent::Stimulus(StimEvent::Stopped));
    let r = t.key("Space");
    assert_eq!(signals(&r), [(sine(1000.0), true, false)]);
    assert_eq!(t.st.rig.stimulus.signal, sine(1000.0));
}

/// ←/→ on the signal row step through pink, periodic pink, white and sine, round from
/// either end; the sine is complete at once at 1 kHz, on a bin of the running spectrum, and
/// is what the next Space arms.
#[test]
fn the_signal_row_chooses_and_a_sine_starts_at_1_khz() {
    let mut t = T::new();
    t.st.rig.stimulus.level = Dbfs(-20.0);
    open_rows(&mut t);
    assert_eq!(SignalRow::shown(false), [SignalRow::Signal]);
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
    assert_eq!(
        ac2_scene::stimulus::sine_freq_value(t.st.rig.stimulus.sine, t.st.sine_bins()),
        "1000 Hz → 1001.95 Hz"
    );
    t.key("Escape");
    assert_eq!(
        next_hint(&t).as_deref(),
        Some("Space arms: sine 1001.95 Hz −20 dBFS → out 1")
    );
    let r = t.key("Space");
    match r.as_slice() {
        [Request::StimArm { settings, .. }] => assert_eq!(settings.signal, sine(BIN_1K)),
        other => panic!("{other:?}"),
    }
}

/// The frequency row is typed in place and applied on Enter, read and refused as the
/// bar does; the bin row toggles with ←/→; both are sent at once while armed and while
/// playing.
#[test]
fn the_sine_rows_are_typed_toggled_and_sent_while_live() {
    let mut t = T::new();
    t.pink_at(-20.0);
    t.key("Space");
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(None)));
    open_rows(&mut t);
    let r = t.key("ArrowLeft");
    assert_eq!(signals(&r), [(sine(BIN_1K), true, false)]);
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
    assert_eq!(signals(&r), [(sine(bin_2k), true, false)]);
    assert_eq!(rows(&t).text, "");
    assert_eq!(t.st.rig.stimulus.sine.freq, Hz(2000.0));
    assert_eq!(
        ac2_scene::stimulus::sine_freq_value(t.st.rig.stimulus.sine, t.st.sine_bins()),
        "2000 Hz → 1998.05 Hz"
    );

    // Playing: the bin row off sends the typed frequency, on again the bin.
    t.key("Escape");
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Fired(None)));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    open_rows(&mut t);
    t.key("ArrowDown");
    t.key("ArrowDown");
    assert_eq!(rows(&t).focus, Some(SignalRow::OnBin));
    let r = t.key("ArrowRight");
    assert_eq!(signals(&r), [(sine(2000.0), true, true)]);
    assert!(!t.st.rig.stimulus.sine.on_bin);
    let r = t.key("ArrowLeft");
    assert_eq!(signals(&r), [(sine(bin_2k), true, true)]);
    assert!(t.st.rig.stimulus.sine.on_bin);
    assert_eq!(set_level(&r[0]), Some((-20.0, true, true)));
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
    assert_eq!(signals(&r), [(Signal::Pink, true, true)]);
    assert_eq!(rows(&t).focus, Some(SignalRow::Signal));
}

/// The bin a sine goes onto is the shortest FFT's among the running spectrum
/// measurements, whatever pane is focused: none running, the frequency typed; one FFT,
/// its length; multi-resolution, its longest window; two, the shorter.
#[test]
fn a_sine_goes_onto_a_bin_of_the_shortest_running_spectrum_fft() {
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Sine;
    assert_eq!(t.focus_kind(), PaneKind::Transfer);
    assert_eq!(t.st.sine_bins(), Some((8192, 48_000.0)));
    assert_eq!(t.st.generator_signal(), sine(BIN_1K));
    // Multi-resolution: the longest window at 48 kHz has 32 768 points.
    set_resolution(&mut t, SpecResolution::MULTI);
    assert_eq!(t.st.sine_bins(), Some((32_768, 48_000.0)));
    assert_eq!(t.st.generator_signal(), sine(683.0 * 48_000.0 / 32_768.0));
    // A second, shorter one decides; a longer one changes nothing.
    add_spectrum(&mut t, 7, 1024);
    assert_eq!(t.st.sine_bins(), Some((1024, 48_000.0)));
    assert_eq!(t.st.generator_signal(), sine(21.0 * 48_000.0 / 1024.0));
    add_spectrum(&mut t, 8, 65_536);
    assert_eq!(t.st.sine_bins(), Some((1024, 48_000.0)));
    // A stopped one does not count.
    t.remirror(|s| {
        for m in &mut s.measurements {
            m.running = m.id != MeasId(7);
        }
    });
    assert_eq!(t.st.sine_bins(), Some((32_768, 48_000.0)));
    // The bin row off: as typed, with every spectrum running.
    t.st.rig.stimulus.sine.on_bin = false;
    assert_eq!(t.st.generator_signal(), sine(1000.0));
    t.st.rig.stimulus.sine.on_bin = true;
    // An RTA has no FFT bins to offer; nor has a rig without audio I/O a rate.
    t.remirror(|s| {
        s.measurements
            .retain(|m| !matches!(m.config.kind, MeasKind::Spectrum { .. }));
        s.measurements.push(meas(9, "RTA", rta()));
    });
    assert_eq!(t.st.sine_bins(), None);
    assert_eq!(t.st.generator_signal(), sine(1000.0));
    let mut t = T::new();
    t.st.rig.stimulus.generator = SignalKind::Sine;
    t.remirror(|s| s.stream.open = None);
    assert_eq!(t.st.sine_bins(), None);
    assert_eq!(t.st.generator_signal(), sine(1000.0));
}

/// While the sine plays (or is armed), a spectrum added, removed or given another
/// resolution re-sends it only when the frequency it resolves to changed.
#[test]
fn a_playing_sine_follows_the_spectrum_measurements() {
    let mut t = T::new();
    t.pink_at(-20.0);
    t.st.rig.stimulus.generator = SignalKind::Sine;
    let r = t.key("Space");
    match r.as_slice() {
        [Request::StimArm { settings, .. }] => assert_eq!(settings.signal, sine(BIN_1K)),
        other => panic!("{other:?}"),
    }
    t.conn(ConnEvent::Stimulus(StimEvent::Armed(None)));
    let sent = |t: &mut T, f: &dyn Fn(&mut State)| {
        let mut s = t.st.daemon().cloned().expect("a daemon state");
        f(&mut s);
        signals(&t.conn(mirror(s)))
    };
    // A longer FFT beside it: the bin of the 8192-point one is its bin too.
    fn by_id(s: &mut State, id: u32) -> &mut Measurement {
        s.measurements
            .iter_mut()
            .find(|m| m.id == MeasId(id))
            .expect("the measurement")
    }
    let longer = |s: &mut State| {
        let mut m = by_id(s, 2).clone();
        assert!(matches!(m.config.kind, MeasKind::Spectrum { .. }));
        m.id = MeasId(7);
        if let MeasKind::Spectrum { config } = &mut m.config.kind {
            config.resolution = SpecResolution::Fixed { fft_len: 65_536 };
        }
        s.measurements.push(m);
    };
    assert_eq!(sent(&mut t, &longer), []);
    // Armed: a shorter one moves the sine.
    let shorter = |s: &mut State| {
        if let MeasKind::Spectrum { config } = &mut by_id(s, 7).config.kind {
            config.resolution = SpecResolution::Fixed { fft_len: 1024 };
        }
    };
    let bin_1024 = 21.0 * 48_000.0 / 1024.0;
    assert_eq!(sent(&mut t, &shorter), [(sine(bin_1024), true, false)]);
    t.key("Enter");
    t.conn(ConnEvent::Stimulus(StimEvent::Fired(None)));
    assert_eq!(t.st.rig.stimulus.phase, StimPhase::Firing);
    // Playing: the same state again sends nothing; the short one stopped, back to 8192.
    assert_eq!(sent(&mut t, &|_| {}), []);
    let stop = |s: &mut State| by_id(s, 7).running = false;
    assert_eq!(sent(&mut t, &stop), [(sine(BIN_1K), true, true)]);
    // Removed altogether: nothing changes for the sine.
    let remove = |s: &mut State| s.measurements.retain(|m| m.id != MeasId(7));
    assert_eq!(sent(&mut t, &remove), []);
    // Its resolution changed to multi-resolution: 32 768 points, another bin.
    let multi = |s: &mut State| {
        if let MeasKind::Spectrum { config } = &mut by_id(s, 2).config.kind {
            config.resolution = SpecResolution::MULTI;
        }
    };
    assert_eq!(
        sent(&mut t, &multi),
        [(sine(683.0 * 48_000.0 / 32_768.0), true, true)]
    );
    // The last spectrum gone: the sine as typed.
    let none = |s: &mut State| s.measurements.retain(|m| m.id != MeasId(2));
    assert_eq!(sent(&mut t, &none), [(sine(1000.0), true, true)]);
    // A noise never follows them.
    let rta_added = |s: &mut State| s.measurements.push(meas(8, "RTA", rta()));
    t.st.rig.stimulus.generator = SignalKind::Pink;
    let r = t.key("ArrowUp");
    assert_eq!(signals(&r), [(Signal::Pink, true, true)]);
    assert_eq!(sent(&mut t, &rta_added), []);
}
