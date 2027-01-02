//! Reducer and scene tests of what the daemon keeps with a measurement about drawing it:
//! a spectrum's style, peak hold and spectrograph (B, P, Shift+B, colours), its display
//! offset; and what a pane draws behind its lead (C's ticks).

use super::min_max::hold as held;
use super::*;
use ac2_proto::model::SpectrumStyle;
use ac2_proto::topic::HoldKind;
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;

const SIZE: Viewport = Viewport::new(900.0, 500.0);

fn now() -> crate::scenes::Now {
    crate::scenes::Now {
        instant: Instant::now(),
        wall: WallNs(0),
    }
}

/// Sub (2) and "Sub 2" (9), two spectra.
fn two_spectra() -> State {
    let mut s = daemon_state();
    let mut s2 = meas(9, "Sub 2", spectrum());
    if let Some(d) = s2.config.kind.display_mut() {
        d.style = SpectrumStyle::Line;
    }
    s.measurements.push(s2);
    s
}

/// Live spectra of `meas`, each at its level, in one snapshot.
fn spectra(t: &mut T, frames: &[(u32, f32)]) {
    let stamp = ac2_proto::samples::stamp(None);
    let frames: Vec<(u32, Vec<f32>)> = frames.iter().map(|(m, l)| (*m, vec![*l; 5])).collect();
    spectra_of(t, &frames, stamp.seq, stamp.daemon_incarnation);
}

/// Live spectra of `meas`, each with its column levels, numbered `seq` by daemon
/// `incarnation`, in one snapshot.
pub(super) fn spectra_of(
    t: &mut T,
    frames: &[(u32, Vec<f32>)],
    seq: u64,
    incarnation: DaemonIncarnation,
) {
    let rev = ac2_proto::samples::stamp(None).config_rev;
    spectra_at_rev(t, frames, seq, incarnation, rev);
}

/// [`spectra_of`] of configuration revision `rev`.
fn spectra_at_rev(
    t: &mut T,
    frames: &[(u32, Vec<f32>)],
    seq: u64,
    incarnation: DaemonIncarnation,
    rev: Rev,
) {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::frame::{SpecFrame, SpecMeta};
    use ac2_proto::{Frame, FrameData};
    let grid = GridDef::Linear {
        fs: Hz(48_000.0),
        n: 8,
    };
    let freqs = grid.centres();
    let mut latest = Latest::default();
    for (meas, level) in frames {
        // With its peaks, as a pane marking them asks for.
        let v: Vec<f64> = level.iter().map(|l| f64::from(*l)).collect();
        let peaks = ac2_traces::peaks::Found::level(&freqs, &v, |_| true)
            .mark(&mut ac2_core::peaks::ExtremeTracker::default());
        let data = FrameData::Spec(SpecFrame {
            meas: MeasId(*meas),
            meta: SpecMeta {
                centres: Vec::new(),
                peaks: Some(Box::new(peaks)),
                window: Window::Hann,
                scale: LevelScale::Dbfs,
                level: ac2_proto::model::SpecLevel::Tone,
                cal: CalStatus::Uncalibrated,
                mic_curve: false,
                mic_range: None,
                smoothing: None,
                math: None,
                bands: None,
                harmonics: None,
                no_tone: None,
                noise: None,
            },
            level: level.clone(),
        });
        let mut stamp = ac2_proto::samples::stamp(Some(grid.clone()));
        stamp.seq = seq;
        stamp.daemon_incarnation = incarnation;
        stamp.config_rev = rev;
        let f = TopicFrame {
            topic: data.topic(),
            frame: Arc::new(Frame { stamp, data }),
            received: Instant::now(),
            since_new: std::time::Duration::ZERO,
            age: Some(0.0),
            stale: false,
            broken: false,
        };
        latest.frames.insert(f.topic.to_string().into(), f);
    }
    let mut grids = std::collections::BTreeMap::new();
    grids.insert(grid.id(), Arc::new(grid));
    t.conn(ConnEvent::Data(Arc::new(crate::conn::DataSnapshot {
        latest,
        grids,
        drained: Instant::now(),
    })));
}

/// The test grid on `state`, the spectrum pane showing Sub with the groups of `with` ticked
/// behind it, frames of both spectra.
fn on_sub(state: State, with: &[u32]) -> T {
    let mut t = T::new();
    t.conn(mirror(state));
    let p = t.pane(PaneKind::Spectrum);
    t.drop_meas(p, MeasId(2));
    let picks: Vec<Pick> = with
        .iter()
        .map(|m| Pick::here(EntryRef::Group { meas: MeasId(*m) }))
        .collect();
    t.st.layout.view_mut(p).expect("the pane").with = With::of(&picks);
    spectra(&mut t, &[(2, -60.0), (9, -60.0)]);
    t
}

/// What the spectrum pane draws: (name, style, layer, compared, offset).
fn drawn(t: &T) -> Vec<(String, SpectrumStyle, u8, bool, f64)> {
    let p = t.pane(PaneKind::Spectrum);
    crate::scenes::with_spectrum(&t.st, p, &Theme::dark(), now(), |traces, _, _| {
        traces
            .iter()
            .map(|c| (c.name.clone(), c.style, c.layer, c.compared, c.offset_db))
            .collect()
    })
}

/// The operator's case: two spectra, Sub 2 offset +6 dB and compared into Sub's pane. It
/// draws there at its own offset, and the legend and the cursor readout say so; the offset
/// keys change it from that pane once it is picked in the legend.
#[test]
fn a_compared_curve_keeps_its_own_offset() {
    let mut s = two_spectra();
    s.measurements[2].offset = Db(6.0);
    let mut t = on_sub(s, &[9]);
    let rows = drawn(&t);
    assert_eq!(
        rows.iter().map(|r| (r.0.as_str(), r.4)).collect::<Vec<_>>(),
        [("Sub", 0.0), ("Sub 2", 6.0)]
    );
    let p = t.pane(PaneKind::Spectrum);
    t.st.view.cursor_hz = Some(12_000.0);
    let scene = crate::scenes::spectrum(&t.st, p, &Theme::dark(), SIZE, now());
    let legend: Vec<&str> = scene.legend.iter().map(|e| e.text.as_str()).collect();
    assert!(
        legend
            .iter()
            .any(|e| e.starts_with("Sub 2") && e.contains("offset +6.0 dB")),
        "{legend:?}"
    );
    let cursor = scene.cursor.expect("the cursor readout");
    let row = cursor
        .rows
        .iter()
        .find(|(n, _)| n.starts_with("Sub 2"))
        .expect("Sub 2 in the readout");
    assert!(row.0.contains("offset +6.0 dB"), "{row:?}");
    assert!(row.1.starts_with("\u{2212}54.0"), "{row:?}");
    // Picked in Sub's legend, Sub 2 takes the offset keys there; Sub keeps its own.
    t.st.apply(
        Msg::LegendPick(p, ac2_scene::trace::TraceKey::Live(MeasId(9))),
        &t.keys,
    );
    let r = t.key_answered("Alt+Up");
    assert!(
        matches!(
            calls(&r).first(),
            Some((
                Command::MeasOffset {
                    meas: MeasId(9),
                    offset: Db(7.0)
                },
                _
            ))
        ),
        "{r:?}"
    );
    assert_eq!(t.st.meas_offset(MeasId(9)), 7.0);
    assert_eq!(t.st.meas_offset(MeasId(2)), 0.0);
    // Its pane's own measurement picked again: the keys are Sub's.
    t.st.apply(
        Msg::LegendPick(p, ac2_scene::trace::TraceKey::Live(MeasId(2))),
        &t.keys,
    );
    let r = t.key("Alt+Up");
    assert!(
        matches!(
            calls(&r).first(),
            Some((
                Command::MeasOffset {
                    meas: MeasId(2),
                    ..
                },
                _
            ))
        ),
        "{r:?}"
    );
}

/// B, P, Shift+B and the colour maps change only the spectrum pane's measurement; a curve
/// compared there draws with its own measurement's style.
#[test]
fn display_keys_change_only_the_panes_measurement() {
    let mut t = on_sub(two_spectra(), &[9]);
    let before = t.st.meas(MeasId(9)).cloned();
    for k in ["B", "P", "Shift+B"] {
        let r = t.key_answered(k);
        let c = calls(&r);
        assert_eq!(c.len(), 1, "{k}: {r:?}");
        assert!(
            matches!(
                c[0].0,
                Command::MeasUpdate {
                    meas: MeasId(2),
                    ..
                }
            ),
            "{k}: {r:?}"
        );
    }
    let r =
        t.st.apply(Msg::Command(CommandId::SpectrographMagma), &t.keys);
    t.answer(&r);
    assert_eq!(t.st.meas(MeasId(9)).cloned(), before, "Sub 2 untouched");
    let sub = t.st.meas(MeasId(2)).expect("Sub");
    let d = t.st.display_of(sub);
    assert_eq!(d.style, SpectrumStyle::Line, "bars → line");
    assert_eq!(d.peak, ac2_proto::model::PeakMode::Hold);
    assert_eq!(d.spectrograph_span_s, 60);
    assert_eq!(d.spectrograph_colours, Colormap::Magma);
    assert_eq!(
        drawn(&t)
            .iter()
            .map(|r| (r.0.as_str(), r.1))
            .collect::<Vec<_>>(),
        [("Sub", SpectrumStyle::Line), ("Sub 2", SpectrumStyle::Line)]
    );
    let r = t.key_answered("B");
    assert_eq!(t.last_toast(), "Sub: fill", "{r:?}");
    assert_eq!(
        drawn(&t)
            .iter()
            .map(|r| (r.0.as_str(), r.1))
            .collect::<Vec<_>>(),
        [("Sub", SpectrumStyle::Fill), ("Sub 2", SpectrumStyle::Line)]
    );
}

/// The pane draws its lead's group first (on top), then what is ticked behind it in tick
/// order, each a layer further back.
#[test]
fn compared_curves_draw_in_compare_order_under_the_panes_own() {
    let mut s = two_spectra();
    s.measurements.push(meas(10, "Sub 3", spectrum()));
    let mut t = on_sub(s, &[10, 9]);
    spectra(&mut t, &[(2, -60.0), (9, -60.0), (10, -60.0)]);
    assert_eq!(
        drawn(&t)
            .iter()
            .map(|r| (r.0.as_str(), r.2, r.3))
            .collect::<Vec<_>>(),
        [("Sub", 0, false), ("Sub 3", 1, true), ("Sub 2", 2, true)]
    );
}

/// C on the spectrum pane lists Sub (its lead) and Sub 2; nothing is drawn behind Sub
/// until Sub 2 is ticked, and then only in this pane, with no daemon call.
#[test]
fn c_ticks_into_the_focused_pane_only() {
    let mut t = on_sub(two_spectra(), &[]);
    let p = t.pane(PaneKind::Spectrum);
    t.st.layout.set_focus(p);
    assert!(t.key("C").is_empty());
    let Overlay::Choose(c) = &t.st.overlay else {
        panic!("no chooser: {:?}", t.st.overlay);
    };
    let labels: Vec<&str> = c.choices.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "\u{2713} Sub \u{b7} live \u{b7} lead",
            "  Sub 2 \u{b7} live"
        ]
    );
    assert_eq!(drawn(&t).len(), 1, "nothing ticked yet");
    t.key("Down");
    assert!(t.key("Enter").is_empty());
    assert_eq!(t.last_toast(), "Sub 2 drawn in this pane (cmp)");
    t.key("Escape");
    assert_eq!(
        drawn(&t)
            .iter()
            .map(|r| (r.0.as_str(), r.3))
            .collect::<Vec<_>>(),
        [("Sub", false), ("Sub 2", true)]
    );
    // Another spectrum pane shows Sub alone.
    let other = t.st.split_focused_pane().expect("room for a split");
    let names =
        crate::scenes::with_spectrum(&t.st, other, &Theme::dark(), now(), |traces, _, _| {
            traces.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
        });
    assert_eq!(names, ["Sub"], "a split starts with the lead alone");
}

/// P steps hold → tracking → off: the hold line is drawn only while the mode holds, tracking
/// shows the marks alone, and the daemon's hold is asked for only while the mode holds.
#[test]
fn tracking_draws_no_hold() {
    use ac2_proto::model::PeakMode;
    let mut t = on_sub(two_spectra(), &[]);
    let hold = |t: &T| -> Option<Vec<f32>> {
        let p = t.pane(PaneKind::Spectrum);
        crate::scenes::with_spectrum(&t.st, p, &Theme::dark(), now(), |traces, _, _| {
            traces
                .iter()
                .find(|c| c.name == "Sub")
                .and_then(|c| c.peak.map(<[f32]>::to_vec))
        })
    };
    let mode = |t: &T| t.st.meas(MeasId(2)).map(|m| t.st.display_of(m).peak);
    t.key_answered("P");
    assert_eq!(mode(&t), Some(PeakMode::Hold));
    spectra(&mut t, &[(2, -60.0)]);
    held(&mut t, 2, HoldKind::Peak, (0.0, -40.0));
    assert_eq!(hold(&t), Some(vec![-40.0; 5]));
    t.key_answered("P");
    assert_eq!(mode(&t), Some(PeakMode::Track));
    assert_eq!(hold(&t), None, "tracking draws no hold line");
    // The flat curve has none: it still lists, its list of no peaks shown.
    let listed = crate::scenes::with_spectrum(
        &t.st,
        t.pane(PaneKind::Spectrum),
        &Theme::dark(),
        now(),
        |traces, _, _| {
            traces
                .iter()
                .find(|c| c.name == "Sub")
                .and_then(|c| c.tracked)
                .map(|k| k.max.len())
        },
    );
    assert_eq!(listed, Some(0), "tracked, with no peak");
    let peak = Topic::Hold {
        meas: MeasId(2),
        hold: HoldKind::Peak,
    };
    assert!(!t.st.wanted_topics().contains(&peak), "nor asks for one");
    t.key_answered("P");
    assert_eq!(mode(&t), Some(PeakMode::Off));
    t.key_answered("P");
    assert_eq!(mode(&t), Some(PeakMode::Hold));
    assert!(t.st.wanted_topics().contains(&peak));
}

/// The daemon restarted (another incarnation) while the app stayed up: its frames number
/// afresh from 1, far below the `seq` the old daemon reached. The old daemon's hold is not
/// drawn over the new one's curve, and the marks are those its frames carry.
#[test]
fn hold_and_tracks_start_afresh_after_a_daemon_restart() {
    use ac2_proto::model::PeakMode;
    let mut t = on_sub(two_spectra(), &[]);
    let hold = |t: &T| -> Option<Vec<f32>> {
        let p = t.pane(PaneKind::Spectrum);
        crate::scenes::with_spectrum(&t.st, p, &Theme::dark(), now(), |traces, _, _| {
            traces
                .iter()
                .find(|c| c.name == "Sub")
                .and_then(|c| c.peak.map(<[f32]>::to_vec))
        })
    };
    let old = DaemonIncarnation(1);
    let new = DaemonIncarnation(2);
    let flat = |l: f32| vec![(2, vec![l; 5])];
    t.key_answered("P");
    assert_eq!(
        t.st.meas(MeasId(2)).map(|m| t.st.display_of(m).peak),
        Some(PeakMode::Hold)
    );
    spectra_of(&mut t, &flat(-60.0), 3_000_000, old);
    held(&mut t, 2, HoldKind::Peak, (0.0, -40.0));
    assert_eq!(hold(&t), Some(vec![-40.0; 5]));
    let held_state = t.st.daemon().expect("mirrored").clone();
    let restart = |t: &mut T, held: &State, incarnation: u64| {
        t.conn(ConnEvent::Failed {
            down: ac2_scene::chrome::RigDown::Unreachable,
            target: "tcp://pupu".into(),
            error: "gone".into(),
            retry_in: std::time::Duration::from_secs(1),
        });
        t.conn(ConnEvent::Connected {
            target: "tcp://pupu".into(),
            server: "ac2d test".into(),
            client_id: ClientId("c1".into()),
            rig_id: t.st.rig.id,
            name: "test rig".into(),
        });
        t.conn(mirror_of(held.clone(), incarnation, Some("c1")));
    };
    restart(&mut t, &held_state, 2);
    spectra_of(&mut t, &flat(-50.0), 1, new);
    super::min_max::hold_with(&mut t, 2, HoldKind::Peak, (0.0, -40.0), |f, _| {
        f.stamp.daemon_incarnation = old;
    });
    assert_eq!(hold(&t), None, "the old daemon's");
    held(&mut t, 2, HoldKind::Peak, (0.0, -45.0));
    assert_eq!(hold(&t), Some(vec![-45.0; 5]));

    // The marks are those of the new daemon's frames too.
    t.key_answered("P");
    assert_eq!(
        t.st.meas(MeasId(2)).map(|m| t.st.display_of(m).peak),
        Some(PeakMode::Track)
    );
    let held = t.st.daemon().expect("mirrored").clone();
    let tracked = |t: &T| -> Vec<f64> { marks(t).0.iter().map(|p| p.freq_hz).collect() };
    let bump = |at: usize| {
        let mut l = vec![-80.0; 5];
        l[at] = -20.0;
        vec![(2, l)]
    };
    spectra_of(&mut t, &bump(1), 5_000, new);
    let before = tracked(&t);
    assert!(!before.is_empty(), "a peak tracked");
    restart(&mut t, &held, 3);
    spectra_of(&mut t, &bump(3), 3, DaemonIncarnation(3));
    let after = tracked(&t);
    assert!(
        !after.is_empty() && after != before,
        "{before:?} → {after:?}"
    );
}

/// A new smoothing (as any new configuration) makes the curve another quantity: a hold still
/// of the old configuration is not drawn over it.
#[test]
fn a_hold_of_an_older_configuration_is_not_drawn() {
    let mut t = on_sub(two_spectra(), &[]);
    let hold = |t: &T| -> Option<f32> {
        let p = t.pane(PaneKind::Spectrum);
        crate::scenes::with_spectrum(&t.st, p, &Theme::dark(), now(), |traces, _, _| {
            traces
                .iter()
                .find(|c| c.name == "Sub")
                .and_then(|c| c.peak.map(|p| p[0]))
        })
    };
    let inc = ac2_proto::samples::stamp(None).daemon_incarnation;
    t.key_answered("P");
    let rev = t.st.meas(MeasId(2)).expect("Sub").config_rev;
    let next = Rev(rev.0 + 1);
    t.remirror(|s| {
        for m in &mut s.measurements {
            if m.id == MeasId(2) {
                m.config_rev = next;
            }
        }
    });
    spectra_at_rev(&mut t, &[(2, vec![-34.0; 5])], 12, inc, next);
    super::min_max::hold_with(&mut t, 2, HoldKind::Peak, (0.0, -12.0), |f, _| {
        f.stamp.config_rev = rev;
    });
    assert_eq!(hold(&t), None);
    held(&mut t, 2, HoldKind::Peak, (0.0, -30.0));
    assert_eq!(hold(&t), Some(-30.0));
}

/// Live transfer frames of measurement 1, numbered `seq`: every column at `mag` dB with
/// coherence `coh`.
pub(super) fn transfer_frame(t: &mut T, seq: u64, mag: f32, coh: f32) {
    transfer_frame_with(t, seq, |tf| {
        tf.coh = vec![coh; tf.mag.len()];
        tf.mag = vec![mag; tf.mag.len()];
    });
}

/// A frame of Main L as `set` makes it, every column valid.
fn transfer_frame_with(t: &mut T, seq: u64, set: impl FnOnce(&mut ac2_proto::frame::TfFrame)) {
    use ac2_client::{Latest, TopicFrame};
    use ac2_proto::FrameData;
    let mut f = ac2_proto::samples::tf_frame();
    f.stamp.seq = seq;
    if let FrameData::Tf(tf) = &mut f.data {
        tf.meas = MeasId(1);
        tf.meta.math = None;
        tf.validity = vec![ac2_proto::frame::ValidityMask::NONE; tf.mag.len()];
        set(tf);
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

/// A transfer draws the daemon's peak hold as a spectrum does, whatever its coherence mask
/// (the hold stays when the mask changes); R starts it over; tracking draws no hold.
#[test]
fn a_transfer_draws_its_peak_hold() {
    use ac2_proto::model::PeakMode;
    let mut t = T::new();
    assert_eq!(t.st.scope(), Scope::Transfer);
    let scene = |t: &T| {
        let p = t.pane(PaneKind::Transfer);
        let size = ac2_scene::primitives::Viewport::new(1000.0, 600.0);
        crate::scenes::transfer(&t.st, p, &Theme::dark(), size, now())
    };
    let hold = |t: &T| -> Option<Vec<f64>> {
        scene(t)
            .traces
            .iter()
            .find(|c| c.key == ac2_scene::trace::TraceKey::Live(MeasId(1)))
            .and_then(|c| c.hold_db.clone())
    };
    let all = |h: Option<Vec<f64>>, want: f64| h.is_some_and(|h| h.iter().all(|v| *v == want));
    let mode = |t: &T| t.st.meas(MeasId(1)).and_then(|m| m.config.kind.peak());
    transfer_frame(&mut t, 1, 0.0, 1.0);
    assert_eq!(hold(&t), None, "no hold while the mode is off");
    assert!(scene(&t).extremes.is_none(), "nor any tracking");
    t.set_mask(MeasId(1), Some(0.5));
    t.key_answered("P");
    assert_eq!(mode(&t), Some(PeakMode::Hold));
    transfer_frame(&mut t, 3, -6.0, 1.0);
    held(&mut t, 1, HoldKind::Peak, (0.0, 3.0));
    assert!(all(hold(&t), 3.0));
    t.set_mask(MeasId(1), Some(0.6));
    assert!(all(hold(&t), 3.0), "the mask leaves it");
    // R starts the hold over with the averages.
    let r = t.key("R");
    assert_eq!(super::min_max::cleared(&r), [(1, HoldKind::Peak)]);
    t.key_answered("P");
    assert_eq!(mode(&t), Some(PeakMode::Track));
    assert_eq!(hold(&t), None, "tracking draws no hold line");
    assert!(
        scene(&t).extremes.is_some(),
        "the pane's measurement tracks"
    );
}

/// The peaks and dips marked on Sub in the spectrum pane.
fn marks(
    t: &T,
) -> (
    Vec<ac2_scene::spectrum::peaks::Peak>,
    Vec<ac2_scene::spectrum::peaks::Peak>,
) {
    let p = t.pane(PaneKind::Spectrum);
    crate::scenes::with_spectrum(&t.st, p, &Theme::dark(), now(), |traces, _, _| {
        let k = traces
            .iter()
            .find(|c| c.name == "Sub")
            .and_then(|c| c.tracked);
        k.map_or_else(Default::default, |k| (k.max.to_vec(), k.min.to_vec()))
    })
}

/// Peak tracking keeps a spectrum's dips beside its peaks.
#[test]
fn tracking_keeps_a_spectrums_dips_too() {
    let mut t = on_sub(two_spectra(), &[]);
    t.key_answered("P");
    t.key_answered("P");
    // A floor with one tone and one notch.
    let mut level = vec![-60.0_f32; 5];
    level[1] = -20.0;
    level[3] = -90.0;
    let stamp = ac2_proto::samples::stamp(None);
    spectra_of(&mut t, &[(2, level)], stamp.seq, stamp.daemon_incarnation);
    let (max, min) = marks(&t);
    assert_eq!(max[0].level, -20.0, "{max:?}");
    assert_eq!(min.len(), 1, "{min:?}");
    assert_eq!(min[0].level, -90.0);
}

/// P on the spectrum pane steps the focused pane's measurement off → peak hold → peak
/// tracking → off, the toast naming each step.
#[test]
fn p_cycles_peak_hold_and_tracking() {
    use ac2_proto::model::PeakMode;
    let mut t = T::new();
    t.key("Alt+2");
    for (want, toast) in [
        (PeakMode::Hold, "Sub: peaks: hold"),
        (PeakMode::Track, "Sub: peaks: tracking"),
        (PeakMode::Off, "Sub: peaks off"),
    ] {
        t.key_answered("P");
        let sub = t.st.meas(MeasId(2)).expect("Sub");
        assert_eq!(t.st.display_of(sub).peak, want);
        assert_eq!(t.last_toast(), toast);
    }
}

/// An automatically framed transfer pane frames again once the level moves off its range
/// (the peak well above the top); a level that stays on it moves nothing, and a range the
/// operator set is held whatever the level does.
#[test]
fn a_transfer_pane_frames_again_when_the_level_leaves_its_range() {
    let mut t = T::new();
    transfer_frame(&mut t, 1, 0.0, 1.0);
    let first = t.level(PaneKind::Transfer);
    assert!(first.lo < 0.0 && first.hi > 0.0, "{first:?}");
    transfer_frame(&mut t, 2, (first.hi + 3.0) as f32, 1.0);
    assert_eq!(t.level(PaneKind::Transfer), first, "within the margin");
    transfer_frame(&mut t, 3, 30.0, 1.0);
    let again = t.level(PaneKind::Transfer);
    assert!(again.lo < 30.0 && again.hi > 30.0, "{again:?}");
    // The operator's zoom is held.
    t.key("Ctrl+I");
    let set = t.level(PaneKind::Transfer);
    assert_ne!(set, again, "Ctrl+I zoomed the level axis");
    assert!(
        t.st.level_axes.level_set.contains(&(
            t.pane(PaneKind::Transfer),
            crate::state::panes::levels::LevelSlot::Transfer
        )),
        "the range is the operator's"
    );
    transfer_frame(&mut t, 4, -60.0, 1.0);
    assert_eq!(t.level(PaneKind::Transfer), set);
}

/// A transfer frame of Main L falling in a line from `hi` to `lo` dB over the axis, old
/// throughout (held over a pause) or new.
fn falling_frame(t: &mut T, seq: u64, (hi, lo): (f32, f32), old: bool) {
    transfer_frame_with(t, seq, |tf| {
        let n = tf.mag.len() as f32;
        tf.mag = (0..tf.mag.len())
            .map(|i| hi + (lo - hi) * i as f32 / (n - 1.0))
            .collect();
        tf.meta.stale = if old {
            vec![ac2_proto::model::StaleRange {
                lo_hz: Hz(7.8),
                hi_hz: Hz(21_600.0),
                age: ac2_proto::model::StaleAge::Since { newest: WallNs(1) },
            }]
        } else {
            Vec::new()
        };
    });
}

/// Noise over a silent reference frames a transfer pane far above any response; once the
/// programme is back its curve lies in the lowest part of the axis, cut off at the bottom.
/// The axis frames it then, once it has lain there for a while: not for a moment's dip, nor
/// for a curve held over a pause, and never on a range set by hand.
#[test]
fn a_transfer_axis_framed_over_a_silent_reference_frames_the_programme() {
    const PROGRAMME: (f32, f32) = (-3.0, -32.0);
    const NOISE: (f32, f32) = (125.0, -5.0);
    let mut t = T::new();
    t.tick(0.0);
    falling_frame(&mut t, 1, NOISE, false);
    let silent = t.level(PaneKind::Transfer);
    assert_eq!((silent.lo, silent.hi), (-20.0, 140.0), "as on the screen");
    let mut seq = 1;
    // Frames of `curve` each half second from `from` up to `to`.
    let mut play = |t: &mut T, from: f64, to: f64, curve, old| {
        let mut at = from;
        while at <= to {
            seq += 1;
            t.tick(at);
            falling_frame(t, seq, curve, old);
            at += 0.5;
        }
    };
    // A dip shorter than the wait, and the noise again: nothing moves, then or later.
    play(&mut t, 1.0, 3.0, PROGRAMME, false);
    play(&mut t, 3.5, 4.0, NOISE, false);
    play(&mut t, 4.5, 6.5, PROGRAMME, false);
    assert_eq!(t.level(PaneKind::Transfer), silent, "only a lasting change");
    // Held over a pause, however long.
    play(&mut t, 7.0, 20.0, PROGRAMME, true);
    assert_eq!(
        t.level(PaneKind::Transfer),
        silent,
        "a held curve is no news"
    );
    play(&mut t, 20.5, 24.0, PROGRAMME, false);
    let framed = t.level(PaneKind::Transfer);
    assert!(
        framed.lo <= -32.0 && framed.hi >= -3.0 && framed.span() < 50.0,
        "{framed:?}"
    );
    // The programme wandering by a few dB moves it no more.
    play(&mut t, 24.5, 30.0, (-9.0, -38.0), false);
    play(&mut t, 30.5, 36.0, (1.0, -28.0), false);
    assert_eq!(t.level(PaneKind::Transfer), framed);
    // Set by hand, a wide range stays.
    for _ in 0..4 {
        t.key("Ctrl+O");
    }
    let set = t.level(PaneKind::Transfer);
    play(
        &mut t,
        40.0,
        50.0,
        (set.lo as f32 + 5.0, set.lo as f32 - 20.0),
        false,
    );
    assert_eq!(t.level(PaneKind::Transfer), set);
}
