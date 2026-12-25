//! Reducer tests of the cursor's peak / notch jumps and its mark.

use super::*;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;

/// Octave columns from 31.25 Hz to 16 kHz: flat at 0 dB but for a 6 dB peak at 1 kHz and
/// a 6 dB notch at 4 kHz.
pub(super) fn bumpy(meta: &TraceMeta) -> ConnEvent {
    let mut mag = vec![0.0f32; 10];
    mag[5] = 6.0;
    mag[7] = -6.0;
    ConnEvent::Trace(
        Arc::new(TraceData {
            sweep_readings: None,
            ir_peak: None,
            phase_turns: None,
            peaks: Vec::new(),
            dynamics: None,
            level_steps: None,
            meta: meta.clone(),
            mag_db: mag,
            phase_deg: None,
            coherence: None,
            group_delay_s: None,
            sweep: None,
            ir: None,
        }),
        Arc::new(GridDef::Log {
            ppo: 1,
            k_min: -5,
            k_max: 4,
        }),
    )
}

fn now() -> crate::scenes::Now {
    crate::scenes::Now {
        instant: Instant::now(),
        wall: WallNs(0),
    }
}

const SIZE: Viewport = Viewport::new(900.0, 500.0);

fn cursor(t: &T) -> f64 {
    t.st.view.cursor_hz.expect("cursor")
}

#[test]
fn jumps_mark_and_delta_on_the_transfer_pane() {
    let mut t = T::new();
    let tf = captured(13, Some(1), 2);
    t.conn(with_traces(vec![tf.clone()]));
    t.conn(bumpy(&tf));
    t.go(PaneKind::Transfer);
    assert_eq!(t.st.view.cursor_hz, None);
    // A jump turns the cursor on, on the peak.
    t.key("ArrowRight");
    assert_eq!(cursor(&t), 1000.0);
    // Nothing higher stands out: the cursor stays, and a toast says why.
    t.key("ArrowRight");
    assert_eq!(cursor(&t), 1000.0);
    assert_eq!(t.last_toast(), "no higher peak in view stands out by 3 dB");
    t.key("Shift+ArrowRight");
    assert_eq!(cursor(&t), 4000.0);
    t.key("Alt+D");
    assert_eq!(t.st.view.cursor_mark_hz, Some(4000.0));
    t.key("ArrowLeft");
    assert_eq!(cursor(&t), 1000.0);
    let theme = Theme::dark();
    let s = crate::scenes::transfer(&t.st, t.pane(PaneKind::Transfer), &theme, SIZE, now());
    let m = s.mark.expect("mark readout");
    // A stored magnitude without phase reads no phase difference; a notch to a peak is
    // no comb's spacing.
    assert_eq!(m.lines, ["mark 4.00 kHz", "Δ −3.00 kHz · +12.0 dB · —"]);
    // Alt+Shift+D clears the mark; the cursor stays.
    t.key("Alt+Shift+D");
    assert_eq!(t.st.view.cursor_mark_hz, None);
    assert_eq!(cursor(&t), 1000.0);
    // A mark goes with the cursor when Shift+T turns it off.
    t.key("Alt+D");
    t.key("Shift+T");
    assert_eq!(
        (t.st.view.cursor_hz, t.st.view.cursor_mark_hz),
        (None, None)
    );
    // Above the setting's prominence the 6 dB features are passed by.
    t.st.view.jump_prominence_db = 10.0;
    t.key("Shift+ArrowLeft");
    assert_eq!(t.st.view.cursor_hz, None);
    assert_eq!(t.last_toast(), "no lower notch in view stands out by 10 dB");
}

#[test]
fn jumps_on_the_spectrum_pane_and_outside_the_view() {
    let mut t = T::new();
    let mut sp = TraceMeta {
        kind: TraceKind::Spectrum {
            scale: LevelScale::Dbfs,
            level: SpecLevel::Tone,
        },
        ..stored(16, None, 2)
    };
    sp.edit.owner = TraceOwner::Meas { meas: MeasId(2) };
    t.conn(with_traces(vec![sp.clone()]));
    t.conn(bumpy(&sp));
    t.go(PaneKind::Spectrum);
    t.key("Shift+ArrowLeft");
    assert_eq!(cursor(&t), 4000.0);
    t.key("Alt+D");
    t.key("ArrowRight");
    // Up from the notch: nothing; the peak is below it.
    assert_eq!(cursor(&t), 4000.0);
    t.key("ArrowLeft");
    assert_eq!(cursor(&t), 1000.0);
    let s = crate::scenes::spectrum(
        &t.st,
        t.pane(PaneKind::Spectrum),
        &Theme::dark(),
        SIZE,
        now(),
    );
    let m = s.mark.expect("mark readout");
    assert_eq!(m.lines[1], "Δ −3.00 kHz · +12.0 dB");
    // Zoomed to 2–20 kHz the peak is out of view: no jump to it.
    t.st.nav.set_target(ac2_scene::view::FreqRange {
        lo: 2000.0,
        hi: 20_000.0,
    });
    t.key("ArrowLeft");
    assert_eq!(cursor(&t), 1000.0);
    assert_eq!(t.last_toast(), "no lower peak in view stands out by 3 dB");
}

/// With neither frequency pane in the layout a jump says where it works.
#[test]
fn a_jump_needs_a_frequency_pane() {
    let mut t = T::new();
    for id in t.st.layout.root.reading_order() {
        if let Some(v) = t.st.layout.views.get_mut(&id) {
            v.kind = PaneKind::Spl;
        }
    }
    t.st.apply(Msg::Command(CommandId::NextPeak), &t.keys.clone());
    assert_eq!(t.st.view.cursor_hz, None);
    assert_eq!(t.last_toast(), ac2_scene::cursor_jump::NO_PANE);
}

/// Sweep run `id` with a fundamental at −6 dB but for a 12 dB notch at 250 Hz and a 12 dB
/// peak at 1 kHz (twelfth-octave columns from 31.25 Hz).
fn bumpy_sweep(id: u32) -> ConnEvent {
    let (d, g) = sweep_data(id);
    let mut d = (*d).clone();
    d.mag_db[36] = -18.0;
    d.mag_db[60] = 6.0;
    ConnEvent::Trace(Arc::new(d), g)
}

fn sweep_scene(t: &T) -> Box<ac2_scene::distortion::DistortionScene> {
    let pane = t.pane(PaneKind::Distortion);
    match crate::scenes::sweep(&t.st, pane, &Theme::dark(), SIZE, now()) {
        crate::scenes::SweepPane::Distortion(s) => s,
        other => panic!("{other:?}"),
    }
}

/// The sweep pane's response view takes the jumps and the mark as the transfer pane does,
/// along its fundamental; its other views have no curve to jump along.
#[test]
fn jumps_and_mark_on_the_sweep_pane() {
    let mut t = T::new();
    super::sweep::sweep_once(&mut t);
    t.conn(bumpy_sweep(7));
    t.go(PaneKind::Distortion);
    assert_eq!(t.st.scope(), Scope::Distortion);
    let near = |t: &T, hz: f64| (cursor(t) / hz - 1.0).abs() < 1e-9;
    t.st.view.cursor_hz = None;
    t.key("ArrowRight");
    assert!(near(&t, 1000.0), "{}", cursor(&t));
    t.key("ArrowRight");
    assert!(near(&t, 1000.0));
    assert_eq!(t.last_toast(), "no higher peak in view stands out by 3 dB");
    t.key("Alt+D");
    t.key("Shift+ArrowRight");
    assert!(near(&t, 1000.0), "no notch above the peak");
    t.key("Shift+ArrowLeft");
    assert!(near(&t, 250.0), "{}", cursor(&t));
    let s = sweep_scene(&t);
    let m = s.mark.as_ref().expect("mark readout");
    assert_eq!(m.lines, ["mark 1.00 kHz", "Δ −750 Hz · −24.0 dB"]);
    assert!(s.mark_box.is_some() && s.readout_box.is_some());
    // The legend is the pane's plate: a click on a row selects its run.
    let pane = t.pane(PaneKind::Distortion);
    let hit = s.legend_hits.first().expect("legend rows");
    t.st.rig.selected_trace = None;
    t.st.apply(Msg::LegendPick(pane, hit.key), &t.keys.clone());
    assert_eq!(t.st.rig.selected_trace, Some(TraceId(7)));
    t.key("Alt+Shift+D");
    assert!(sweep_scene(&t).mark.is_none());
    // The impulse response has no response curve: the jump says where it works.
    t.key("G");
    t.key("ArrowRight");
    assert!(near(&t, 250.0));
    assert_eq!(t.last_toast(), ac2_scene::cursor_jump::NO_PANE);
}

/// A sweep pane with nothing to draw names its sweep and the keys that play a run of it;
/// before any sweep measurement, the key that sets one up.
#[test]
fn an_empty_sweep_pane_says_what_fills_it() {
    let mut t = T::new();
    t.go(PaneKind::Distortion);
    assert_eq!(
        sweep_scene(&t).note.as_deref(),
        Some("no sweep results yet: Shift+S sets one up")
    );
    super::sweep::sweep_armed(&mut t);
    assert_eq!(
        sweep_scene(&t).note.as_deref(),
        Some("Sweep 1: no run yet — Space arms the sweep, Enter fires it")
    );
    let playing = SweepStatus::Playing {
        level: 1,
        repeat: 1,
    };
    t.remirror(|s| s.sweep = Some(sweep_run(playing)));
    let plays = "Sweep 1: its run plays — drawn once it is stored";
    assert_eq!(sweep_scene(&t).note.as_deref(), Some(plays));
    t.remirror(|s| {
        s.sweep = Some(sweep_run(SweepStatus::Analysing));
    });
    let analysed = "Sweep 1: its run has played and is analysed — drawn once it is stored";
    assert_eq!(sweep_scene(&t).note.as_deref(), Some(analysed));
}
