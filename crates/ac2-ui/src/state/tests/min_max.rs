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
pub(super) fn tf_frame(t: &mut T, seq: u64, mag: f32, coh: f32, rev: u64) {
    tf_frame_of(t, MeasId(1), seq, mag, coh, rev);
}

/// [`tf_frame`] of measurement `meas`.
fn tf_frame_of(t: &mut T, meas: MeasId, seq: u64, mag: f32, coh: f32, rev: u64) {
    tf_frames(t, &[(meas, seq, mag, coh)], rev);
}

/// One transfer frame per `(meas, seq, mag, coh)` in one snapshot, as [`tf_frame`] makes it.
fn tf_frames(t: &mut T, frames: &[(MeasId, u64, f32, f32)], rev: u64) {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::FrameData;
    let mut latest = Latest::default();
    for &(meas, seq, mag, coh) in frames {
        let mut f = ac2_proto::samples::tf_frame();
        f.stamp.seq = seq;
        f.stamp.config_rev = Rev(rev);
        if let FrameData::Tf(tf) = &mut f.data {
            tf.meas = meas;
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
        latest.frames.insert(f.topic.to_string().into(), f);
    }
    let mut grids = std::collections::BTreeMap::new();
    let g = ac2_proto::samples::log_grid();
    grids.insert(g.id(), Arc::new(g));
    t.conn(ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids,
        drained: Instant::now(),
    })));
}

/// The transfer pane's band of Main L as drawn, in dB to a thousandth: one `(lo, hi)` if
/// every pixel of it has the same edges.
fn tf_band(t: &T) -> Option<(f64, f64)> {
    let p = t.pane(PaneKind::Transfer);
    let theme = Theme::dark();
    let size = ac2_scene::primitives::Viewport::new(1000.0, 600.0);
    let s = crate::scenes::transfer(&t.st, p, &theme, size, now());
    let colour = s
        .traces
        .iter()
        .find(|c| c.key == ac2_scene::trace::TraceKey::Live(MeasId(1)))?
        .color;
    let mag = s
        .panes
        .iter()
        .find(|p| p.kind == ac2_scene::tf::TfPaneKind::Magnitude)?;
    let ym = mag.y_axis.mapping;
    let band = s
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.bands)
        .find(|b| b.color == colour.with_alpha(theme.fill_alpha))?;
    let db = |px: f32| (ym.from_px(px) * 1000.0).round() / 1000.0;
    let shown: Vec<(f64, f64)> = band
        .points
        .iter()
        .filter(|p| p.y0.is_finite())
        .map(|p| (db(p.y0), db(p.y1)))
        .collect();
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
    t.set_mask(MeasId(1), Some(0.5));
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

/// The switch is the pane's whatever view it shows, drawn in the magnitude view alone. A
/// layout restored with it on in the phase view and a band put on by M before G stepped
/// away read the same: M there flips nothing and says so, nothing is kept while it is not
/// drawn, and back in the magnitude view the band starts empty.
#[test]
fn the_switch_in_another_view_is_kept_however_it_was_set() {
    for restored in [true, false] {
        let mut t = T::new();
        t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
        if restored {
            let mut layout = t.st.pane_layout();
            for pane in layout.panes_mut() {
                if pane.kind == ac2_proto::model::layout::PaneKind::Transfer {
                    pane.transfer_view = ac2_proto::model::layout::TransferView::Phase;
                    pane.min_max = true;
                }
            }
            let mut s = daemon_state();
            for m in &mut s.measurements {
                if m.id == MeasId(1) {
                    m.layout = Some(layout.clone());
                }
            }
            t = T::fresh();
            t.connect(s);
            t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
        } else {
            t.key("M");
            tf_frame(&mut t, 2, 4.0, 1.0, 40);
            assert_eq!(tf_band(&t), Some((4.0, 4.0)));
            t.key("G");
        }
        assert_eq!(t.st.modes().transfer, TransferView::Phase, "{restored}");
        assert!(t.st.modes().min_max, "{restored}");
        t.key("M");
        assert!(
            t.st.modes().min_max,
            "{restored}: M in the phase view flips nothing"
        );
        assert!(
            t.last_toast().contains("on, the magnitude view only"),
            "{restored}: {}",
            t.last_toast()
        );
        tf_frame(&mut t, 3, 5.0, 1.0, 40);
        assert!(
            !t.st.rig.folded.min_max.contains_key(&MeasId(1)),
            "{restored}: nothing kept while not drawn"
        );
        t.key("Shift+G");
        assert_eq!(t.st.modes().transfer, TransferView::Magnitude, "{restored}");
        assert_eq!(tf_band(&t), None, "{restored}: empty until a frame");
        tf_frame(&mut t, 4, -1.0, 1.0, 40);
        assert_eq!(tf_band(&t), Some((-1.0, -1.0)), "{restored}");
    }
}

/// R starts over the band of every curve the pane draws one behind: the compared curves'
/// with its own, as M put them on together.
#[test]
fn r_starts_over_the_compared_curves_bands_too() {
    let mut t = T::fresh();
    let mut s = daemon_state();
    s.measurements
        .push(super::meas(3, "Delay tower", super::transfer()));
    t.connect(s);
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let p = t.pane(PaneKind::Transfer);
    let picks = [Pick::here(EntryRef::Live { meas: MeasId(3) })];
    t.st.layout.view_mut(p).expect("pane").with = With::of(&picks);
    t.st.layout.focus = p;
    t.key("M");
    tf_frame(&mut t, 2, 1.0, 1.0, 40);
    tf_frame_of(&mut t, MeasId(3), 3, 2.0, 1.0, 40);
    assert!(t.st.rig.folded.min_max.contains_key(&MeasId(1)));
    assert!(t.st.rig.folded.min_max.contains_key(&MeasId(3)));
    t.key("R");
    assert!(!t.st.rig.folded.min_max.contains_key(&MeasId(1)));
    assert!(
        !t.st.rig.folded.min_max.contains_key(&MeasId(3)),
        "the compared curve's band starts over too"
    );
}

/// A new coherence threshold refolds the frame in hand at once: on a stopped measurement no
/// other frame comes, and the band would otherwise stay of the old threshold's columns (or
/// empty) for good.
#[test]
fn a_new_threshold_refolds_the_frame_in_hand() {
    let mut t = T::new();
    t.set_mask(MeasId(1), Some(0.9));
    t.key("M");
    tf_frame(&mut t, 2, 3.0, 1.0, 40);
    tf_frame(&mut t, 3, -3.0, 1.0, 40);
    tf_frame(&mut t, 4, 1.0, 0.3, 40);
    assert_eq!(tf_band(&t), Some((-3.0, 3.0)), "the last frame is blanked");
    // 0.9 steps round to no mask: the last frame's columns are all shown, once the daemon
    // keeps the new mask.
    let r = t.st.apply(Msg::Command(CommandId::CoherenceMask), &t.keys);
    t.answer(&r);
    assert_eq!(t.st.meas(MeasId(1)).expect("TF").coherence_mask, None);
    assert_eq!(tf_band(&t), Some((1.0, 1.0)), "without a new frame");
}

/// The band is of the columns shown: a new coherence threshold shows others for the same
/// frames, so the band starts over; a smoothing change is a new configuration and starts it
/// over too; an offset moves the curve and its band together, keeping what it held.
#[test]
fn a_new_threshold_or_smoothing_starts_the_band_over_and_an_offset_moves_it() {
    let mut t = T::new();
    t.set_mask(MeasId(1), Some(0.5));
    t.key("M");
    tf_frame(&mut t, 2, 3.0, 1.0, 40);
    tf_frame(&mut t, 3, -3.0, 1.0, 40);
    assert_eq!(tf_band(&t), Some((-3.0, 3.0)));
    t.set_mask(MeasId(1), None);
    tf_frame(&mut t, 4, 1.0, 0.3, 40);
    // Started over from the frame in hand when the new mask came: the band the old
    // threshold kept (frame 2's top) is gone.
    assert_eq!(
        tf_band(&t),
        Some((-3.0, 1.0)),
        "kept under the old threshold: gone"
    );

    let mut s = daemon_state();
    for m in &mut s.measurements {
        if m.id == MeasId(1) {
            m.offset = ac2_proto::units::Db(6.0);
        }
    }
    t.conn(mirror(s.clone()));
    assert_eq!(tf_band(&t), Some((3.0, 7.0)), "the offset moves the band");

    for m in &mut s.measurements {
        if m.id == MeasId(1)
            && let MeasKind::Transfer { config } = &mut m.config.kind
        {
            config.smoothing = Some(ac2_proto::model::Smoothing::of(
                ac2_proto::model::SmoothingFraction::Sixth,
            ));
            m.config_rev = Rev(41);
        }
    }
    t.conn(mirror(s));
    tf_frame(&mut t, 5, -2.0, 1.0, 41);
    assert_eq!(
        tf_band(&t),
        Some((4.0, 4.0)),
        "smoothed: of the new frames alone"
    );
}

/// A coherence mask is its measurement's: in a pane drawing the curves of two measurements
/// with different masks, each curve is blanked by its own, and its peak hold and min / max
/// band fold the same columns its line draws, whichever measurement the pane leads with.
#[test]
fn each_curve_is_blanked_by_its_own_measurements_mask() {
    let mut t = T::fresh();
    let mut s = daemon_state();
    s.measurements
        .push(super::meas(3, "Delay tower", super::transfer()));
    t.connect(s);
    t.st.apply(Msg::SelectMeas(MeasId(1)), &t.keys);
    let p = t.pane(PaneKind::Transfer);
    let picks = [Pick::here(EntryRef::Live { meas: MeasId(3) })];
    t.st.layout.view_mut(p).expect("pane").with = With::of(&picks);
    t.st.layout.focus = p;
    t.key("M");
    let drawn = |t: &T| {
        let s = crate::scenes::transfer(
            &t.st,
            p,
            &Theme::dark(),
            ac2_scene::primitives::Viewport::new(1000.0, 600.0),
            now(),
        );
        [MeasId(1), MeasId(3)].map(|m| {
            let d = s
                .traces
                .iter()
                .find(|d| d.key == ac2_scene::trace::TraceKey::Live(m))
                .expect("both curves drawn");
            d.magnitude_db.iter().any(|v| v.is_finite())
        })
    };
    let banded = |t: &T| {
        [MeasId(1), MeasId(3)].map(|m| {
            t.st.rig
                .folded
                .min_max
                .get(&m)
                .is_some_and(|f| f.band.lo().iter().any(|v| v.is_finite()))
        })
    };
    // The pane's own measurement masks at 0.5, the compared one not at all; every column at
    // γ² 0.3.
    t.set_mask(MeasId(1), Some(0.5));
    tf_frames(
        &mut t,
        &[(MeasId(1), 2, 3.0, 0.3), (MeasId(3), 2, 3.0, 0.3)],
        40,
    );
    assert_eq!(
        drawn(&t),
        [false, true],
        "the compared curve is not the lead's to mask"
    );
    assert_eq!(banded(&t), drawn(&t), "each band folds what its line draws");
    // The other way round: the compared measurement's own mask blanks it, under a lead
    // without one.
    t.set_mask(MeasId(1), None);
    t.set_mask(MeasId(3), Some(0.5));
    t.key("R");
    tf_frames(
        &mut t,
        &[(MeasId(1), 3, 3.0, 0.3), (MeasId(3), 3, 3.0, 0.3)],
        40,
    );
    assert_eq!(drawn(&t), [true, false]);
    assert_eq!(banded(&t), drawn(&t));
}

/// Another calibration in force on the input: the same sound reads another number, so the
/// peak hold and the band over the old one start over, without any new configuration.
#[test]
fn another_calibration_starts_the_hold_and_the_band_over() {
    use ac2_proto::FrameData;
    use ac2_proto::model::{CalBasis, CalStatus, LevelScale};
    let mut t = T::new();
    t.key("Alt+2");
    t.key_answered("P");
    t.key("M");
    let id = MeasId(2);
    // One frame of the measurement's level, at a calibration taken at `cal` s.
    let frame = |t: &mut T, seq: u64, level: f32, cal: Option<u64>| {
        let stamp = ac2_proto::samples::stamp(None);
        let mut from = T::new();
        super::meas_display::spectra_of(
            &mut from,
            &[(id.0, vec![level; 5])],
            seq,
            stamp.daemon_incarnation,
        );
        let d = from.st.rig.data.clone().expect("data");
        let mut latest = d.latest.clone();
        for f in latest.frames.values_mut() {
            let mut frame = (*f.frame).clone();
            if let (FrameData::Spec(s), Some(at)) = (&mut frame.data, cal) {
                s.meta.scale = LevelScale::DbSpl;
                s.meta.cal = CalStatus::Verified {
                    calibrated_at: WallNs(at * 1_000_000_000),
                    basis: CalBasis::Acoustic {
                        calibrator_level: ac2_proto::units::DbSpl(94.0),
                    },
                };
            }
            f.frame = Arc::new(frame);
        }
        t.conn(ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
            latest,
            grids: d.grids.clone(),
            drained: Instant::now(),
        })));
        let f = &t.st.rig.folded;
        let band = &f.min_max[&id].band;
        (f.peaks[&id].2.values()[1], format!("{band:?}"))
    };
    let fresh = |level: f32, cal: Option<u64>| {
        let mut t = T::new();
        t.key("Alt+2");
        t.key_answered("P");
        t.key("M");
        frame(&mut t, 1, level, cal)
    };
    let (spl, again) = (fresh(80.0, Some(1)), fresh(70.0, Some(2)));
    assert_eq!(frame(&mut t, 1, -20.0, None).0, -20.0);
    assert_eq!(frame(&mut t, 2, -30.0, None).0, -20.0, "held");
    assert_eq!(frame(&mut t, 3, 80.0, Some(1)), spl, "calibrated");
    assert_eq!(frame(&mut t, 4, 75.0, Some(1)).0, 80.0, "held");
    assert_eq!(frame(&mut t, 5, 70.0, Some(2)), again, "recalibrated");
}
