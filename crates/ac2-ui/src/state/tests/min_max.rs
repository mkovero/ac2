//! Min / max (M): the pane's band behind its live curves, kept from when it went on, started
//! over by R and by new settings, dropped when off; M no longer averages.

use super::*;
use ac2_scene::theme::Theme;

fn now() -> crate::scenes::Now {
    crate::scenes::Now {
        instant: Instant::now(),
        wall: WallNs(0),
    }
}

/// A transfer frame of Main L (1), every column at `mag` and coherence `coh`, of
/// configuration revision `rev`.
fn tf_frame(t: &mut T, seq: u64, mag: f32, coh: f32, rev: u64) {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::FrameData;
    let mut f = ac2_proto::samples::tf_frame();
    f.stamp.seq = seq;
    f.stamp.config_rev = Rev(rev);
    if let FrameData::Tf(tf) = &mut f.data {
        tf.meas = MeasId(1);
        tf.meta.math = None;
        tf.validity = vec![ac2_proto::frame::ValidityMask::NONE; tf.mag.len()];
        tf.coh = vec![coh; tf.mag.len()];
        tf.mag = vec![mag; tf.mag.len()];
    }
    let f = TopicFrame {
        topic: f.data.topic(),
        frame: Arc::new(f),
        received: Instant::now(),
        since_new: std::time::Duration::ZERO,
        age: Some(0.0),
        stale: false,
        broken: false,
    };
    let mut latest = Latest::default();
    latest.frames.insert(f.topic.to_string().into(), f);
    let mut grids = std::collections::BTreeMap::new();
    let g = ac2_proto::samples::log_grid();
    grids.insert(g.id(), Arc::new(g));
    t.conn(ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids,
        drained: Instant::now(),
    })));
}

/// The transfer pane's band of Main L as drawn: one `(lo, hi)` if every column shown has
/// the same edges.
fn tf_band(t: &T) -> Option<(f64, f64)> {
    let p = t.pane(PaneKind::Transfer);
    let size = ac2_scene::primitives::Viewport::new(1000.0, 600.0);
    let s = crate::scenes::transfer(&t.st, p, &Theme::dark(), size, now());
    let edges = s
        .traces
        .iter()
        .find(|c| c.key == ac2_scene::trace::TraceKey::Live(MeasId(1)))?
        .min_max_db
        .clone()?;
    let shown: Vec<(f64, f64)> = edges.into_iter().filter(|e| e.0.is_finite()).collect();
    let first = *shown.first()?;
    assert!(shown.iter().all(|e| *e == first), "{:?}", &shown[..4]);
    Some(first)
}

#[test]
fn m_on_a_transfer_pane_keeps_the_magnitudes_extremes() {
    let mut t = T::new();
    assert_eq!(t.st.scope(), Scope::Transfer);
    tf_frame(&mut t, 2, 0.0, 1.0, 40);
    assert_eq!(tf_band(&t), None, "off: no band");
    t.st.view.tf.coherence.blank_below = Some(0.5);
    let r = t.key("M");
    assert!(r.is_empty(), "M sends nothing: no average is made");
    assert!(t.st.modes().min_max);
    assert_eq!(t.last_toast(), "min/max: on");
    tf_frame(&mut t, 3, 3.0, 1.0, 40);
    tf_frame(&mut t, 4, -6.0, 1.0, 40);
    assert_eq!(tf_band(&t), Some((-6.0, 3.0)), "both ways");
    tf_frame(&mut t, 5, 12.0, 0.1, 40);
    assert_eq!(
        tf_band(&t),
        Some((-6.0, 3.0)),
        "a blanked frame adds nothing"
    );
    // R starts it over with the averages.
    t.key("R");
    tf_frame(&mut t, 6, 1.0, 1.0, 40);
    assert_eq!(tf_band(&t), Some((1.0, 1.0)));
    // New settings: the old extremes are of another quantity, and a frame still of the old
    // configuration adds nothing.
    let mut s = daemon_state();
    for m in &mut s.measurements {
        if m.id == MeasId(1) {
            m.config_rev = Rev(41);
        }
    }
    t.conn(mirror(s));
    tf_frame(&mut t, 7, 9.0, 1.0, 40);
    assert_eq!(tf_band(&t), None);
    tf_frame(&mut t, 8, 2.0, 1.0, 41);
    assert_eq!(tf_band(&t), Some((2.0, 2.0)));
    // Off drops it; on again starts afresh.
    t.key("M");
    assert_eq!(t.last_toast(), "min/max: off");
    assert_eq!(tf_band(&t), None);
    tf_frame(&mut t, 9, 5.0, 1.0, 41);
    assert!(!t.st.rig.folded.min_max.contains_key(&MeasId(1)));
    t.key("M");
    tf_frame(&mut t, 10, -1.0, 1.0, 41);
    assert_eq!(tf_band(&t), Some((-1.0, -1.0)));
}

/// The band is the magnitude's: the phase and coherence views keep M off and say why.
#[test]
fn m_in_a_phase_view_stays_off() {
    let mut t = T::new();
    for v in [TransferView::Phase, TransferView::Coherence] {
        t.st.modes_mut().transfer = v;
        let r = t.key("M");
        assert!(r.is_empty());
        assert!(!t.st.modes().min_max, "{v:?}");
        assert!(
            t.last_toast().contains("magnitude view only"),
            "{}",
            t.last_toast()
        );
    }
}

/// The spectrum pane's curves, a band each, in the curve view only: the spectrograph and
/// its 3D view have no curve for one.
#[test]
fn m_on_a_spectrum_pane_bands_its_curve_view_alone() {
    let mut t = T::new();
    t.conn(mirror(daemon_state()));
    let p = t.pane(PaneKind::Spectrum);
    t.drop_meas(p, MeasId(2));
    t.st.layout.focus = p;
    assert_eq!(t.st.scope(), Scope::Spectrum);
    let spectrum = |t: &mut T, seq: u64, level: f32| {
        let mut f = ac2_proto::samples::stamp(None);
        f.seq = seq;
        super::meas_display::spectra_of(t, &[(2, vec![level; 5])], seq, f.daemon_incarnation);
    };
    let band = |t: &T| {
        crate::scenes::with_spectrum(&t.st, p, &Theme::dark(), now(), |traces, _, _| {
            traces
                .iter()
                .find(|c| c.name == "Sub")
                .and_then(|c| c.min_max)
                .map(|m| (m.lo()[0], m.hi()[0]))
        })
    };
    t.key("M");
    assert!(t.st.pane_modes(p).min_max);
    spectrum(&mut t, 10, -40.0);
    spectrum(&mut t, 11, -50.0);
    spectrum(&mut t, 12, -45.0);
    assert_eq!(band(&t), Some((-50.0, -40.0)));
    // Off, then each spectrograph view: M stays off there.
    t.key("M");
    assert_eq!(band(&t), None);
    for view in [
        ac2_scene::view::SpectrumMode::Spectrograph,
        ac2_scene::view::SpectrumMode::Spectrograph3d,
    ] {
        t.st.modes_mut().spectrum = view;
        t.key("M");
        assert!(!t.st.pane_modes(p).min_max, "{view:?}");
        assert!(
            t.last_toast().contains("curve view only"),
            "{view:?}: {}",
            t.last_toast()
        );
    }
}

/// The switch is the pane's: a split takes it with the pane's other modes, and M on one
/// half leaves the other's.
#[test]
fn the_switch_is_the_panes_own() {
    let mut t = T::new();
    let first = t.st.layout.focus;
    t.key("M");
    let other = t.st.split_focused_pane().expect("room for a split");
    assert!(
        t.st.pane_modes(other).min_max,
        "a split keeps the pane's modes"
    );
    t.st.layout.focus = other;
    t.key("M");
    assert!(!t.st.pane_modes(other).min_max);
    assert!(t.st.pane_modes(first).min_max);
}

/// M is min/max where there is a live curve, nothing where there is none, and no longer
/// Average, which the pane menu and the palette keep.
#[test]
fn m_is_min_max_and_never_average() {
    use crate::keys::{Chord, Keymap};
    let m = Keymap::default();
    let c = Chord::parse("M").expect("M");
    assert_eq!(m.lookup(Scope::Transfer, c), Some(CommandId::MinMax));
    assert_eq!(m.lookup(Scope::Spectrum, c), Some(CommandId::MinMax));
    assert_eq!(m.first_chord(CommandId::Average, Scope::Transfer), None);
    for scope in [
        Scope::Spectrograph3d,
        Scope::Ir,
        Scope::Distortion,
        Scope::Spl,
    ] {
        assert_eq!(m.lookup(scope, c), None, "{scope:?}");
    }
}

/// M is saved with the pane: the layout the daemon keeps (a session saved and loaded with
/// it, another app on the rig) brings the switch on, and the band starts empty: what it
/// held was of the frames the other app drew.
#[test]
fn m_comes_back_with_the_layout_and_its_band_starts_empty() {
    let mut t = T::new();
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let r = t.key("M");
    let sent = r
        .iter()
        .find_map(|r| match r {
            Request::Call {
                cmd: Command::MeasLayout { layout, .. },
                ..
            } => layout.clone(),
            _ => None,
        })
        .expect("the layout goes out with the switch");
    assert!(sent.panes().iter().any(|p| p.min_max), "{sent:?}");
    tf_frame(&mut t, 2, 6.0, 1.0, 40);
    assert_eq!(tf_band(&t), Some((6.0, 6.0)));

    let mut s = daemon_state();
    for m in &mut s.measurements {
        if m.id == MeasId(1) {
            m.layout = Some(sent.clone());
        }
    }
    let mut u = T::fresh();
    u.connect(s);
    u.st.apply(Msg::SelectMeas(MeasId(1)), &u.keys);
    assert!(u.st.modes().min_max);
    assert!(u.st.rig.folded.min_max.is_empty());
    assert_eq!(tf_band(&u), None, "empty until a frame is drawn");
    tf_frame(&mut u, 3, -2.0, 1.0, 40);
    assert_eq!(
        tf_band(&u),
        Some((-2.0, -2.0)),
        "of this app's frames alone"
    );
}
