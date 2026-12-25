//! Min / max (M): the daemon's band behind the pane's live curves, asked for while the switch
//! is on, started over by M and R, drawn only over the curve it is of; M no longer averages.

use super::*;
use ac2_proto::frame::{HoldFrame, HoldMeta, HoldReading};
use ac2_proto::topic::HoldKind;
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

/// The newest snapshot with hold `kind` of measurement `meas` from `lo` to `hi` in every
/// column beside its live curve, as the daemon makes it of that curve; `edit` changes it.
pub(super) fn hold_with(
    t: &mut T,
    meas: u32,
    kind: HoldKind,
    (lo, hi): (f32, f32),
    edit: impl FnOnce(&mut ac2_proto::Frame, &mut HoldMeta),
) {
    use ac2_proto::FrameData;
    let meas = MeasId(meas);
    let mut d = (**t.st.rig.data.as_ref().expect("a live curve")).clone();
    let live = d
        .latest
        .frames
        .values()
        .find(|f| matches!(f.topic, Topic::Data { meas: m, .. } if m == meas))
        .expect("a live curve")
        .clone();
    let (n, tf) = match &live.frame.data {
        FrameData::Tf(f) => (f.mag.len(), true),
        FrameData::Spec(f) => (f.level.len(), false),
        other => panic!("{other:?}"),
    };
    let mask = t.st.rig.meas(meas).and_then(|m| m.coherence_mask);
    let mut meta = HoldMeta {
        hold: kind,
        reading: HoldReading::of(&live.frame.data),
        blank_below: mask.filter(|_| tf && kind == HoldKind::MinMax),
    };
    let mut frame = (*live.frame).clone();
    edit(&mut frame, &mut meta);
    frame.data = FrameData::Hold(HoldFrame {
        meas,
        meta,
        hi: vec![hi; n],
        lo: (kind == HoldKind::MinMax).then(|| vec![lo; n]),
    });
    let topic = Topic::Hold { meas, hold: kind };
    let f = ac2_client::TopicFrame {
        topic,
        frame: Arc::new(frame),
        ..live
    };
    d.latest.frames.insert(topic.to_string().into(), f);
    t.conn(ConnEvent::Data(Arc::new(d)));
}

/// [`hold_with`] as it is.
pub(super) fn hold(t: &mut T, meas: u32, kind: HoldKind, edges: (f32, f32)) {
    hold_with(t, meas, kind, edges, |_, _| {});
}

/// The holds `r` starts over, in order.
pub(super) fn cleared(r: &[Request]) -> Vec<(u32, HoldKind)> {
    r.iter()
        .filter_map(|r| match r {
            Request::Call {
                cmd: Command::MeasHoldClear(a),
                ..
            } => Some((a.meas.0, a.hold)),
            _ => None,
        })
        .collect()
}

/// Whether the band of measurement `meas` is asked for, which has the daemon keep it.
fn asked(t: &T, meas: u32) -> bool {
    t.st.wanted_topics().contains(&Topic::Hold {
        meas: MeasId(meas),
        hold: HoldKind::MinMax,
    })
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
fn m_on_a_transfer_pane_draws_the_daemons_band() {
    let mut t = T::new();
    assert_eq!(t.st.scope(), Scope::Transfer);
    tf_frame(&mut t, 2, 0.0, 1.0, 40);
    hold(&mut t, 1, HoldKind::MinMax, (-6.0, 3.0));
    assert_eq!(tf_band(&t), None, "off: no band");
    assert!(!asked(&t, 1), "nor asked for");
    t.set_mask(MeasId(1), Some(0.5));
    let r = t.key("M");
    assert_eq!(cleared(&r), [(1, HoldKind::MinMax)], "from now on");
    assert!(t.st.modes().min_max && asked(&t, 1));
    assert_eq!(t.last_toast(), "min/max: on");
    hold(&mut t, 1, HoldKind::MinMax, (-6.0, 3.0));
    assert_eq!(tf_band(&t), Some((-6.0, 3.0)), "both ways");
    // R starts it over, after the averages.
    let r = t.key("R");
    assert!(
        matches!(
            r.first(),
            Some(Request::Call {
                cmd: Command::MeasReset { meas: MeasId(1) },
                ..
            })
        ),
        "{r:?}"
    );
    assert_eq!(cleared(&r), [(1, HoldKind::MinMax)]);
    // New settings: a band still of the old ones is of another quantity.
    let mut s = t.st.daemon().expect("mirrored").clone();
    for m in &mut s.measurements {
        if m.id == MeasId(1) {
            m.config_rev = Rev(41);
        }
    }
    t.conn(mirror(s));
    tf_frame(&mut t, 7, 9.0, 1.0, 41);
    hold_with(&mut t, 1, HoldKind::MinMax, (-6.0, 3.0), |f, _| {
        f.stamp.config_rev = Rev(40);
    });
    assert_eq!(tf_band(&t), None);
    hold(&mut t, 1, HoldKind::MinMax, (2.0, 2.0));
    assert_eq!(tf_band(&t), Some((2.0, 2.0)));
    // Off drops it.
    let r = t.key("M");
    assert_eq!(cleared(&r), []);
    assert_eq!(t.last_toast(), "min/max: off");
    assert_eq!(tf_band(&t), None);
    assert!(!asked(&t, 1));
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
                .map(|m| (m.lo[0], m.hi[0]))
        })
    };
    t.key("M");
    assert!(t.st.pane_modes(p).min_max);
    spectrum(&mut t, 12, -45.0);
    hold(&mut t, 2, HoldKind::MinMax, (-50.0, -40.0));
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
/// it, another app on the rig) brings the switch on, and the other app takes the band the
/// daemon has rather than starting it over.
#[test]
fn m_comes_back_with_the_layout_and_leaves_the_band() {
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

    let mut s = daemon_state();
    for m in &mut s.measurements {
        if m.id == MeasId(1) {
            m.layout = Some(sent.clone());
        }
    }
    let mut u = T::fresh();
    u.connect(s);
    let r = u.st.apply(Msg::SelectMeas(MeasId(1)), &u.keys);
    assert_eq!(cleared(&r), []);
    assert!(u.st.modes().min_max && asked(&u, 1));
    tf_frame(&mut u, 3, -2.0, 1.0, 40);
    assert_eq!(tf_band(&u), None, "none before the daemon's");
    hold(&mut u, 1, HoldKind::MinMax, (-2.0, 6.0));
    assert_eq!(tf_band(&u), Some((-2.0, 6.0)));
}

/// The switch is the pane's whatever view it shows, drawn in the magnitude view alone. A
/// layout restored with it on in the phase view and a band put on by M before G stepped
/// away read the same: M there flips nothing and says so, and no band is asked for while it
/// is not drawn.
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
            assert!(asked(&t, 1));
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
        assert!(!asked(&t, 1), "{restored}: not kept while not drawn");
        t.key("Shift+G");
        assert_eq!(t.st.modes().transfer, TransferView::Magnitude, "{restored}");
        assert!(asked(&t, 1), "{restored}");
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
    assert!(asked(&t, 1) && asked(&t, 3));
    let both = [(1, HoldKind::MinMax), (3, HoldKind::MinMax)];
    assert_eq!(cleared(&t.key("R")), both);
    t.key("M");
    assert_eq!(cleared(&t.key("R")), [], "none shown here: not this app's");
}

/// A band taken under another coherence threshold is of other columns than the curve now
/// shows.
#[test]
fn a_band_of_another_threshold_is_not_drawn() {
    let mut t = T::new();
    t.set_mask(MeasId(1), Some(0.9));
    t.key("M");
    tf_frame(&mut t, 4, 1.0, 1.0, 40);
    hold(&mut t, 1, HoldKind::MinMax, (-3.0, 3.0));
    assert_eq!(tf_band(&t), Some((-3.0, 3.0)));
    t.set_mask(MeasId(1), Some(0.5));
    assert_eq!(tf_band(&t), None);
    hold(&mut t, 1, HoldKind::MinMax, (-1.0, 1.0));
    assert_eq!(tf_band(&t), Some((-1.0, 1.0)));
}

/// An offset moves the curve and its band together.
#[test]
fn an_offset_moves_the_band_with_its_curve() {
    let mut t = T::new();
    t.key("M");
    tf_frame(&mut t, 4, 1.0, 1.0, 40);
    hold(&mut t, 1, HoldKind::MinMax, (-3.0, 1.0));
    t.remirror(|s| {
        for m in &mut s.measurements {
            if m.id == MeasId(1) {
                m.offset = ac2_proto::units::Db(6.0);
            }
        }
    });
    assert_eq!(tf_band(&t), Some((3.0, 7.0)));
}

/// A coherence mask is its measurement's: in a pane drawing the curves of two measurements
/// with different masks, each curve is blanked by its own and takes the band of its own,
/// whichever measurement the pane leads with.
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
    let banded = |t: &mut T| {
        [1, 3].map(|m| {
            hold(t, m, HoldKind::MinMax, (0.0, 3.0));
            let live = crate::scenes::frame(&t.st, MeasId(m), ac2_proto::Stream::Tf);
            let of = t.st.meas(MeasId(m)).expect("listed");
            crate::scenes::band(&t.st, of, live.expect("a live curve")).is_some()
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
    assert_eq!(banded(&mut t), [true; 2]);
    // The other way round: the compared measurement's own mask blanks it, under a lead
    // without one.
    t.set_mask(MeasId(1), None);
    t.set_mask(MeasId(3), Some(0.5));
    tf_frames(
        &mut t,
        &[(MeasId(1), 3, 3.0, 0.3), (MeasId(3), 3, 3.0, 0.3)],
        40,
    );
    assert_eq!(drawn(&t), [true, false]);
    assert_eq!(banded(&mut t), [true; 2]);
}

/// Another calibration in force on the input: the same sound reads another number, so a
/// hold over the old one is not drawn over the new curve.
#[test]
fn a_hold_of_another_calibration_is_not_drawn() {
    use ac2_proto::model::CalStatus;
    let mut t = T::new();
    t.key("Alt+2");
    t.key_answered("P");
    t.key("M");
    let p = t.pane(PaneKind::Spectrum);
    let drawn = |t: &T| {
        crate::scenes::with_spectrum(&t.st, p, &Theme::dark(), now(), |traces, _, _| {
            let c = traces.iter().find(|c| c.name == "Sub").expect("Sub");
            (c.peak.is_some(), c.min_max.is_some())
        })
    };
    for (applied, want) in [(false, (true, true)), (true, (false, false))] {
        let s = ac2_proto::samples::stamp(None);
        super::meas_display::spectra_of(&mut t, &[(2, vec![-30.0; 5])], 1, s.daemon_incarnation);
        for kind in HoldKind::ALL {
            hold_with(&mut t, 2, kind, (-50.0, -20.0), |_, m| {
                let r = m.reading.as_mut().expect("a level");
                assert_eq!(r.cal, CalStatus::Uncalibrated);
                r.mic_curve = applied;
            });
        }
        assert_eq!(drawn(&t), want);
    }
}
