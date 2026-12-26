use super::*;

/// The rig the tests remember devices for.
const RIG: RigId = RigId(0xa);

/// A device is remembered per rig: two rigs' `jack:system` keep their own outputs and
/// session choices, and a key that names no rig is dropped from the file.
#[test]
fn devices_are_remembered_per_rig() {
    let other = RigId(0xb);
    let mut p = UiPrefs::default();
    p.outputs.insert((RIG, "jack:system".into()), vec![0]);
    p.outputs.insert((other, "jack:system".into()), vec![3]);
    p.default_outputs
        .insert((other, "jack:system".into()), vec![1]);
    p.default_inputs
        .insert((other, "jack:system".into()), vec![2, 5]);
    let text = p.to_toml();
    assert!(
        text.contains("\"000000000000000a/jack:system\" = [1]"),
        "{text}"
    );
    let back = UiPrefs::from_toml(&text).expect("parses");
    assert_eq!(back.outputs_for(RIG, "jack:system"), Some(&[0u16][..]));
    assert_eq!(back.outputs_for(other, "jack:system"), Some(&[3u16][..]));
    assert_eq!(back.default_outputs_for(RIG, "jack:system"), None);
    let defaults = back.default_outputs_for(other, "jack:system");
    assert_eq!(defaults, Some(&[1u16][..]));
    assert_eq!(back.default_inputs_for(RIG, "jack:system"), None);
    let inputs = back.default_inputs_for(other, "jack:system");
    assert_eq!(inputs, Some(&[2u16, 5][..]));
    assert_eq!(back.default_inputs_for(other, "jack:other"), None);
    let old = UiPrefs::from_toml(
        "[stimulus_outputs]\n\"jack:system\" = [1]\n[sessions.\"jack/jack:system\"]\ninputs = [1]\n",
    )
    .expect("parses");
    assert!(old.outputs.is_empty() && old.sessions.is_empty(), "{old:?}");
    assert!(!old.to_toml().contains("jack:system"));
}

#[test]
fn round_trip_is_one_based_in_the_file() {
    let mut p = UiPrefs::default();
    p.outputs.insert((RIG, "hw:UMC1820".into()), vec![0, 1]);
    p.outputs.insert((RIG, "fake:loop".into()), vec![3]);
    p.sessions.insert(
        (RIG, "coreaudio/hw:UMC1820".into()),
        DeviceRoles {
            inputs: vec![0, 1, 2],
            outputs: 2,
            spare_inputs: 2,
            reference: Some(0),
            mics: vec![1, 2],
            stimulus: vec![0],
            mic_names: [(1, "M30 FOH".to_owned()), (2, "ECM8000".to_owned())].into(),
            kinds: [
                (0, KindPref::Line),
                (1, KindPref::Mic),
                (2, KindPref::Mic),
                (3, KindPref::Digital),
                (4, KindPref::Digital),
            ]
            .into(),
            pairs: vec![ac2_proto::model::Pair {
                left: 3,
                right: 4,
                name: Some("AES".into()),
            }],
            output_device: Some("hw:Out".into()),
        },
    );
    let text = p.to_toml();
    assert!(
        text.contains("\"000000000000000a/hw:UMC1820\" = [1, 2]"),
        "{text}"
    );
    assert!(text.contains("reference = 1"), "{text}");
    assert!(text.contains("spare_inputs = 2"), "{text}");
    assert!(text.contains("mics = [2, 3]"), "{text}");
    assert!(text.contains("2 = \"M30 FOH\""), "{text}");
    assert!(text.contains("4 = \"digital\""), "{text}");
    assert!(text.contains("left = 4"), "{text}");
    assert!(text.contains("right = 5"), "{text}");
    assert!(text.contains("name = \"AES\""), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
    assert_eq!(UiPrefs::from_toml(""), Ok(UiPrefs::default()));
}

/// A file from before kinds names its mics in `mics` alone: they stay mics (an unnamed mic
/// keeps its SPL meters), every other input is a line input.
#[test]
fn roles_without_kinds_keep_their_mics() {
    let p = UiPrefs::from_toml(
        "[sessions.\"000000000000000a/fake/x\"]\ninputs = [1, 2, 3]\nreference = 1\nmics = [2]\n",
    )
    .expect("parses");
    let r = &p.sessions[&(RIG, "fake/x".into())];
    assert_eq!(r.kind_of(0), KindPref::Line);
    assert_eq!(r.kind_of(1), KindPref::Mic);
    assert_eq!(r.kind_of(2), KindPref::Line);
    assert!(r.pairs.is_empty());
    assert!(
        UiPrefs::from_toml("[sessions.\"000000000000000a/fake/x\"]\nkinds = { \"1\" = \"aes\" }\n")
            .is_err()
    );
    assert!(
        UiPrefs::from_toml(
            "[sessions.\"000000000000000a/fake/x\"]\npairs = [{ left = 0, right = 1 }]\n"
        )
        .is_err()
    );
}

/// A pane's display settings moved off a new pane's are written under the pane; a pane with
/// none moved writes none. Settings out of range are dropped with the pane kept.
#[test]
fn a_panes_display_settings_round_trip() {
    use ac2_scene::view::{
        CoherencePlacement, DistortionUnit, IrAxes, LeqLayout, LeqStyle, PhaseView,
    };
    let mut p = UiPrefs::default();
    let mut panes = two_panes();
    let m = &mut panes.views[1].modes;
    m.phase = PhaseView::GROUP_DELAY;
    m.coherence_placement = CoherencePlacement::OverlayOnMagnitude;
    m.distortion_unit = DistortionUnit::Percent;
    m.ir = IrAxes {
        time_ms: Some(Range::new(-1.0, 30.0)),
        amplitude: Some(Range::new(-0.5, 0.5)),
        level_db: Range::new(-90.0, 0.0),
        cursor_ms: None,
        cursor_mark_ms: None,
    };
    m.leq = LeqLayout {
        style: LeqStyle::Tiles,
        history: true,
    };
    m.legend_hidden = true;
    p.layout.panes = Some(panes);
    let text = p.to_toml();
    for want in [
        "phase_view = \"group_delay\"",
        "coherence_placement = \"overlay_on_magnitude\"",
        "distortion_unit = \"percent\"",
        "legend_hidden = true",
        "style = \"tiles\"",
        "history = true",
    ] {
        assert!(text.contains(want), "{want} in {text}");
    }
    assert_eq!(text.matches("[layout.panes.display]").count(), 1, "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p.clone()));
    // A pane on a new pane's display writes none.
    let mut q = UiPrefs::default();
    q.layout.panes = Some(two_panes());
    assert!(!q.to_toml().contains("display"), "{}", q.to_toml());
    // A level axis upside down: that pane's settings are the defaults, the layout stays.
    let bad = text.replacen("lo = -90.0", "lo = 90.0", 1);
    assert_ne!(bad, text);
    let r = UiPrefs::from_toml(&bad).expect("parse");
    let views = r.layout.panes.expect("panes").views;
    assert_eq!(views.len(), 2);
    assert_eq!(views[1].modes.distortion_unit, DistortionUnit::Db);
    assert!(!views[1].modes.legend_hidden);
}

/// The frequency axis is kept with a measurement's panes, not here: a `freq_hz` under
/// `[layout]` is an unknown key, dropped with the layout around it kept, and not written back.
#[test]
fn a_frequency_axis_left_in_the_file_is_dropped() {
    let mut p = UiPrefs::default();
    p.layout.panes = Some(two_panes());
    let text = p
        .to_toml()
        .replace("[layout]\n", "[layout]\nfreq_hz = [50.0, 8000.0]\n");
    assert!(text.contains("freq_hz"), "{text}");
    let r = UiPrefs::from_toml(&text).expect("loads");
    assert_eq!(r, p);
    assert!(!r.to_toml().contains("freq_hz"));
}

/// Hidden live curves are kept by the daemon with their measurements, not here: a
/// `hidden` under `[layout]` is an unknown key, dropped with the layout around it kept, and
/// not written back.
#[test]
fn hidden_curves_left_in_the_file_are_dropped() {
    let mut p = UiPrefs::default();
    p.layout.panes = Some(two_panes());
    let text = p
        .to_toml()
        .replace("[layout]\n", "[layout]\nhidden = [\"TF 2\"]\n");
    assert!(text.contains("hidden"), "{text}");
    let r = UiPrefs::from_toml(&text).expect("loads");
    assert_eq!(r, p);
    assert!(!r.to_toml().contains("hidden"));
}

#[test]
fn an_unknown_setting_is_dropped_and_the_rest_kept() {
    let p = UiPrefs::from_toml("key_hints = false\nno_such_setting = true\n").expect("loads");
    assert!(!p.key_hints);
    assert!(!p.to_toml().contains("no_such_setting"));
}

#[test]
fn stop_transfers_with_stimulus_round_trip() {
    let mut p = UiPrefs::default();
    assert!(p.stop_transfers_with_stimulus);
    // On is the default: a file without the key reads as on, and on is not written.
    assert!(!p.to_toml().contains("stop_transfers_with_stimulus"));
    assert!(
        UiPrefs::from_toml("key_hints = false\n").is_ok_and(|p| p.stop_transfers_with_stimulus)
    );
    p.stop_transfers_with_stimulus = false;
    let text = p.to_toml();
    assert!(
        text.contains("stop_transfers_with_stimulus = false"),
        "{text}"
    );
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
}

#[test]
fn warning_toasts_round_trip() {
    let mut p = UiPrefs::default();
    assert!(p.warning_toasts);
    // On is the default and is not written.
    assert!(!p.to_toml().contains("warning_toasts"));
    p.warning_toasts = false;
    let text = p.to_toml();
    assert!(text.contains("warning_toasts = false"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
    assert!(UiPrefs::from_toml("warning_toasts = \"off\"\n").is_err());
}

#[test]
fn resolution_marker_round_trip() {
    let mut p = UiPrefs::default();
    assert!(p.resolution_marker);
    assert!(!p.to_toml().contains("resolution_marker"));
    p.resolution_marker = false;
    let text = p.to_toml();
    assert!(text.contains("resolution_marker = false"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
}

#[test]
fn range_band_round_trip() {
    let mut p = UiPrefs::default();
    assert!(p.range_band);
    assert!(!p.to_toml().contains("range_band"));
    p.range_band = false;
    let text = p.to_toml();
    assert!(text.contains("range_band = false"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
}

#[test]
fn plate_background_round_trip() {
    use ac2_scene::plate::PlateBackground;
    let mut p = UiPrefs::default();
    assert_eq!(p.plate_background, PlateBackground::SeeThrough);
    assert!(!p.to_toml().contains("plate_background"));
    p.plate_background = PlateBackground::Solid;
    let text = p.to_toml();
    assert!(text.contains("plate_background = \"solid\""), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
    let see = UiPrefs::from_toml("plate_background = \"see_through\"\n").expect("parse");
    assert_eq!(see.plate_background, PlateBackground::SeeThrough);
    assert!(UiPrefs::from_toml("plate_background = \"glass\"\n").is_err());
}

/// A file from before the spectrograph settings and compare moved to the measurements
/// still loads: those keys are dropped with a warning, the rest (the pane tree too) kept.
#[test]
fn settings_now_the_measurements_are_dropped_and_the_rest_kept() {
    let text = "key_hints = false\nspectrograph_span_s = 60\nspectrograph_colours = \"magma\"\n\n\
                [layout]\nfocus = 2\nhidden = [\"Sub\"]\ncompared = [\"Main\"]\n";
    let p = UiPrefs::from_toml(text).expect("loads");
    assert!(!p.key_hints);
    let out = p.to_toml();
    for gone in [
        "spectrograph_span_s",
        "spectrograph_colours",
        "compared",
        "hidden",
    ] {
        assert!(!out.contains(gone), "{out}");
    }
}

#[test]
fn spike_count_round_trip() {
    use ac2_scene::spectrograph_3d::SpikeCount;
    let mut p = UiPrefs::default();
    assert_eq!(p.spike_count, SpikeCount::Normal);
    assert!(!p.to_toml().contains("spike_count"));
    for (s, file) in [
        (SpikeCount::X16, "x16"),
        (SpikeCount::X8, "x8"),
        (SpikeCount::X4, "x4"),
        (SpikeCount::X2, "x2"),
        (SpikeCount::Half, "half"),
        (SpikeCount::Quarter, "quarter"),
    ] {
        p.spike_count = s;
        let text = p.to_toml();
        assert!(
            text.contains(&format!("spike_count = \"{file}\"")),
            "{text}"
        );
        assert_eq!(UiPrefs::from_toml(&text), Ok(p.clone()));
    }
    assert!(UiPrefs::from_toml("spike_count = \"normal\"\n").is_err());
    assert!(UiPrefs::from_toml("spike_count = \"tightest\"\n").is_err());
    // The setting by its old name is an unknown setting: ignored, the count normal.
    assert_eq!(
        UiPrefs::from_toml("spike_spacing = \"tightest\"\n").map(|p| p.spike_count),
        Ok(SpikeCount::Normal)
    );
}

#[test]
fn spec_ease_round_trip() {
    let mut p = UiPrefs::default();
    assert!(p.spec_ease);
    assert!(!p.to_toml().contains("spec_ease"));
    p.spec_ease = false;
    let text = p.to_toml();
    assert!(text.contains("spec_ease = false"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
}

#[test]
fn jump_prominence_round_trip() {
    let mut p = UiPrefs::default();
    assert_eq!(p.jump_prominence_db, 3.0);
    assert!(!p.to_toml().contains("jump_prominence_db"));
    p.jump_prominence_db = 6.0;
    let text = p.to_toml();
    assert!(text.contains("jump_prominence_db = 6.0"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
    // Nothing that cannot stand out reads back: the default instead.
    let p = UiPrefs::from_toml("jump_prominence_db = -1.0\n").expect("prefs");
    assert_eq!(p.jump_prominence_db, 3.0);
}

#[test]
fn shared_scale_round_trip() {
    let mut p = UiPrefs::default();
    assert!(p.shared_scale);
    assert!(!p.to_toml().contains("shared_scale"));
    p.shared_scale = false;
    let text = p.to_toml();
    assert!(text.contains("shared_scale = false"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
}

#[test]
fn bar_ease_round_trip() {
    let mut p = UiPrefs::default();
    assert!(p.bar_ease);
    assert!(!p.to_toml().contains("bar_ease"));
    p.bar_ease = false;
    let text = p.to_toml();
    assert!(text.contains("bar_ease = false"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
}

#[test]
fn key_hints_round_trip() {
    let mut p = UiPrefs::default();
    assert!(p.key_hints);
    // On is the default and is not written.
    assert!(!p.to_toml().contains("key_hints"));
    p.key_hints = false;
    p.outputs.insert((RIG, "fake:loop".into()), vec![0]);
    let text = p.to_toml();
    assert!(text.contains("key_hints = false"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
    assert!(
        UiPrefs::from_toml("key_hints = true\n")
            .expect("parse")
            .key_hints
    );
    assert!(UiPrefs::from_toml("key_hints = \"no\"\n").is_err());
}

/// Two panes side by side: a transfer pane on `Main L` and an SPL pane on `FOH SPL`
/// showing the Leq windows, the SPL pane focused.
pub(super) fn two_panes() -> PanesPrefs {
    PanesPrefs {
        root: PaneNode::Split {
            axis: Axis::Row,
            ratio: 0.5,
            a: Box::new(PaneNode::Leaf(PaneId(1))),
            b: Box::new(PaneNode::Leaf(PaneId(2))),
        },
        focus: PaneId(2),
        views: vec![
            PanePrefs {
                id: PaneId(1),
                kind: PaneKind::Transfer,
                measurement: Some("Main L".to_owned()),
                curves: Vec::new(),
                meters: None,
                rig: None,
                modes: PaneModes {
                    transfer: TransferView::Ir(IrMode::Log),
                    ..PaneModes::default()
                },
                levels: LayoutLevels::default(),
                plates: ac2_scene::plate::Plates {
                    readout: ac2_scene::plate::PlatePlace {
                        at: Some([0.0, 1.0]),
                        scale: 2.0,
                    },
                    ..ac2_scene::plate::Plates::default()
                },
            },
            PanePrefs {
                id: PaneId(2),
                kind: PaneKind::Spl,
                measurement: Some("FOH SPL".to_owned()),
                curves: Vec::new(),
                meters: None,
                // Pinned to another rig: kept by its id, the name for when it is away.
                rig: Some((ac2_proto::units::RigId(0x7075_7075), "pupu".to_owned())),
                modes: PaneModes {
                    transfer: TransferView::Coherence,
                    spl: SplMode::Leq,
                    spectrum: SpectrumMode::Spectrograph3d,
                    spectrum_camera: ac2_proto::model::layout::SpectrumCamera {
                        yaw_deg: -45,
                        pitch_deg: 30,
                        zoom_step: -3,
                    },
                    sweep: SweepMode::Ir(IrMode::Etc),
                    programme: ac2_scene::view::ProgrammeMode::Goniometer,
                    sweep_reference: false,
                    sweep_peaks: true,
                    // Curves A and B are not kept in the file: they stay the defaults.
                    dynamics: ac2_scene::dynamics::DynamicsModes {
                        view: ac2_proto::model::layout::DynamicsView::Release,
                        metric: ac2_proto::model::layout::DynamicsMetric::Drift,
                        step: Some(ac2_proto::model::layout::DynamicsStepPick {
                            level: ac2_proto::units::Dbfs(-8.0),
                            burst: ac2_proto::units::Seconds(0.3),
                        }),
                        thd: true,
                        all_levels: true,
                        ..Default::default()
                    },
                    chrome: PlotChrome::Bare,
                    min_max: false,
                    ..PaneModes::default()
                },
                levels: LayoutLevels::default(),
                plates: ac2_scene::plate::Plates::default(),
            },
        ],
    }
}

#[test]
fn layout_window_and_hold_round_trip() {
    let mut p = UiPrefs::default();
    let text = p.to_toml();
    assert!(
        !text.contains("[layout]") && !text.contains("[window]"),
        "{text}"
    );
    p.spl_hold_ms = Some(250);
    p.layout = LayoutPrefs {
        panes: Some(two_panes()),
        maximized: true,
        fullscreen: true,
        panes_only: true,
    };
    p.window = Some(WindowPrefs {
        width: 1600,
        height: 900,
        pos: Some((80, -20)),
    });
    let text = p.to_toml();
    for want in [
        "spl_hold_ms = 250",
        "[layout]",
        "focus = 2",
        "fullscreen = true",
        "panes_only = true",
        "[layout.tree]",
        "split = \"row\"",
        "[[layout.panes]]",
        "kind = \"spl\"",
        "measurement = \"FOH SPL\"",
        "[layout.panes.rig]",
        "id = \"0000000070757075\"",
        "spl_view = \"leq\"",
        "spectrum_view = \"spectrograph_3d\"",
        "yaw_deg = -45",
        "transfer_view = \"ir_log\"",
        "sweep_view = \"etc\"",
        "sweep_reference = false",
        "sweep_peaks = true",
        "chrome = \"traces_only\"",
        "[window]",
        "y = -20",
    ] {
        assert!(text.contains(want), "{want} in {text}");
    }
    assert_eq!(UiPrefs::from_toml(&text), Ok(p.clone()));
    // No position (Wayland): size only.
    p.window = Some(WindowPrefs {
        width: 1000,
        height: 700,
        pos: None,
    });
    assert_eq!(UiPrefs::from_toml(&p.to_toml()), Ok(p));
    for bad in [
        "spl_hold_ms = 5\n",
        "spl_hold_ms = 20000\n",
        "[window]\nwidth = 100\nheight = 100\n",
    ] {
        assert!(UiPrefs::from_toml(bad).is_err(), "{bad}");
    }
}

/// An unfolded Inputs list is remembered across restarts; folded, the default, writes
/// nothing.
#[test]
fn the_inputs_fold_round_trips() {
    assert!(!UiPrefs::default().to_toml().contains("inputs_folded"));
    let p = UiPrefs {
        inputs_folded: false,
        ..UiPrefs::default()
    };
    let text = p.to_toml();
    assert!(text.contains("inputs_folded = false"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
}

/// A window remembered at the smallest size is a window manager's placing, not the
/// operator's: the file keeps it readable, the app starts at the default size.
#[test]
fn a_window_saved_at_the_minimum_starts_at_the_default_size() {
    let (w, h) = WindowPrefs::MIN;
    let p = UiPrefs {
        window: Some(WindowPrefs {
            width: w,
            height: h,
            pos: Some((10, 20)),
        }),
        ..UiPrefs::default()
    };
    let read = UiPrefs::from_toml(&p.to_toml()).expect("prefs");
    assert_eq!(read.window, p.window);
    assert_eq!(WindowPrefs::start_size(read.window), [1280.0, 800.0]);
    assert_eq!(WindowPrefs::start_size(None), [1280.0, 800.0]);
    let wide = WindowPrefs {
        width: w + 1,
        height: h,
        pos: None,
    };
    assert_eq!(
        WindowPrefs::start_size(Some(wide)),
        [(w + 1) as f32, h as f32]
    );
}

/// A layout that is not a pane tree — tables of panes by kind, a pane twice in the tree,
/// an unknown view, a ratio not a number, two entries of one pane — is dropped: the rest
/// of the file stays and the app starts with one pane.
#[test]
fn an_unreadable_layout_starts_with_one_pane() {
    for old in [
        "[layout]\nfocus = \"spl\"\nspl_view = \"leq\"\n\n[layout.measurements]\nspl = \"FOH\"\n",
        "[layout]\nfocus = 1\n\n[layout.tree]\nsplit = \"row\"\nratio = 0.5\na = { pane = 1 }\nb = { pane = 1 }\n",
        "[layout]\n\n[layout.tree]\npane = 1\n\n[[layout.panes]]\nid = 1\nkind = \"spl\"\nchrome = \"bare\"\n",
        // The IR's display is part of the view's name: an `ir_mode` beside the view is no
        // setting of a pane.
        "[layout]\n\n[layout.tree]\npane = 1\n\n[[layout.panes]]\nid = 1\nkind = \"transfer\"\nir_mode = \"log\"\n",
        "[layout]\nfocus = 1\n\n[layout.tree]\nsplit = \"row\"\nratio = nan\na = { pane = 1 }\nb = { pane = 2 }\n",
        "[layout]\n\n[layout.tree]\npane = 1\n\n[[layout.panes]]\nid = 1\nkind = \"spl\"\n\n[[layout.panes]]\nid = 1\nkind = \"transfer\"\n",
    ] {
        let text = format!("spl_hold_ms = 250\n{old}");
        let q = UiPrefs::from_toml(&text).expect(&text);
        assert_eq!(q.layout.panes, None, "{old}");
        assert_eq!(q.spl_hold_ms, Some(250));
    }
    // A pane of the tree without its entry shows a transfer pane: the tree stays.
    let q = UiPrefs::from_toml("[layout]\nfocus = 1\n\n[layout.tree]\npane = 1\n").expect("parse");
    let panes = q.layout.panes.expect("tree");
    assert_eq!(panes.root, PaneNode::Leaf(PaneId(1)));
    assert!(panes.views.is_empty());
}

#[test]
fn bad_files_are_reported() {
    assert!(UiPrefs::from_toml("[stimulus_outputs]\n\"000000000000000a/x\" = [0]\n").is_err());
    assert!(UiPrefs::from_toml("[stimulus_outputs]\n\"000000000000000a/x\" = []\n").is_err());
    assert!(UiPrefs::from_toml("[sessions.\"000000000000000a/fake/x\"]\nmics = [0]\n").is_err());
    assert!(
        UiPrefs::from_toml("[sessions.\"000000000000000a/fake/x\"]\nmic_names = { a = \"M\" }\n")
            .is_err()
    );
    assert!(UiPrefs::from_toml("[sessions.\"000000000000000a/fake/x\"]\ncolour = 1\n").is_err());
}

/// Each pane's level axes the operator set are written, the rest left out; an
/// out-of-limits range is brought within the axis limits on reading.
#[test]
fn level_ranges_round_trip() {
    let d = UiPrefs::default();
    assert!(!d.to_toml().contains("levels"));
    let mut p = UiPrefs::default();
    let mut panes = two_panes();
    panes.views[0].levels.transfer = Some(LevelRange {
        lo: -24.5,
        hi: 12.0,
    });
    panes.views[1].levels.spectrum_dbfs = Some(LevelRange {
        lo: -140.0,
        hi: -40.0,
    });
    p.layout.panes = Some(panes);
    let text = p.to_toml();
    assert!(!text.contains("\ntransfer = [-80"), "{text}");
    assert!(
        text.contains("[layout.panes.levels]\ntransfer = [-24.5, 12.0]"),
        "{text}"
    );
    assert!(
        text.contains("[layout.panes.levels]\nspectrum_dbfs = [-140.0, -40.0]"),
        "{text}"
    );
    assert!(!text.contains("spectrum_spl"), "{text}");
    assert!(!text.contains("distortion ="), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
    let far = UiPrefs::from_toml(
        "[layout.tree]\npane = 1\n\n[[layout.panes]]\nid = 1\nkind = \"distortion\"\n\
         levels = { distortion = [-900.0, -800.0], transfer = [3.0, -3.0] }\n",
    )
    .expect("parse");
    let v = far.layout.panes.expect("panes").views[0].levels;
    assert_eq!(
        v.distortion,
        Some(LevelRange {
            lo: -300.0,
            hi: -200.0
        })
    );
    // Low above high is no range: that one is left out (framed on first show), the layout
    // stays.
    assert_eq!(v.transfer, None);
}

/// A kind-wide `[levels]` table is no setting: logged and left out (the panes start on
/// their defaults), and the rest of the file reads.
#[test]
fn a_kind_wide_levels_table_is_ignored() {
    let p = UiPrefs::from_toml("theme = \"light\"\n\n[levels]\ntransfer = [-24.0, 12.0]\n")
        .expect("parse");
    assert_eq!(p.theme, Some(ac2_scene::theme::ThemeName::Light));
    assert!(!p.to_toml().contains("levels"));
}

/// The app-wide tables of before the display settings were each pane's (`[legend]`,
/// `[leq]`, `[ir_levels]`) are no settings: logged and left out, the rest of the file read.
#[test]
fn the_app_wide_display_tables_are_ignored() {
    let p = UiPrefs::from_toml(
        "theme = \"light\"\n\n[legend.transfer]\nhidden = true\n\n[leq]\nstyle = \"tiles\"\n\n\
         [ir_levels]\nsweep = [-90.0, 0.0]\n",
    )
    .expect("parse");
    assert_eq!(p.theme, Some(ac2_scene::theme::ThemeName::Light));
    let text = p.to_toml();
    for gone in ["legend", "leq", "ir_levels"] {
        assert!(!text.contains(gone), "{gone} in {text}");
    }
}

/// A pane's plates moved or scaled are written under the pane, the ones left alone not;
/// a place or scale out of bounds is left out.
#[test]
fn plates_round_trip() {
    let mut p = UiPrefs::default();
    p.layout.panes = Some(two_panes());
    let text = p.to_toml();
    assert!(
        text.contains("[layout.panes.plates.readout]\nat = [0.0, 1.0]\nscale = 2.0\n"),
        "{text}"
    );
    assert_eq!(text.matches("plates").count(), 1, "{text}");
    let back = UiPrefs::from_toml(&text).expect("parse");
    assert_eq!(back.layout.panes, p.layout.panes);
    let bad = text.replace("at = [0.0, 1.0]", "at = [0.0, 1.5]");
    let back = UiPrefs::from_toml(&bad).expect("parse");
    let readout = back.layout.panes.expect("panes").views[0].plates.readout;
    assert_eq!(readout.at, None);
    assert_eq!(readout.scale, 2.0);
}

/// The peak list's plate is written under the pane as the others are.
#[test]
fn the_peak_plate_round_trips() {
    let mut p = UiPrefs::default();
    let mut panes = two_panes();
    panes.views[0].plates.peaks.move_to(1.0, 0.25);
    panes.views[0].plates.peaks.set_scale(1.5);
    p.layout.panes = Some(panes);
    let text = p.to_toml();
    assert!(
        text.contains("[layout.panes.plates.peaks]\nat = [1.0, 0.25]\nscale = 1.5\n"),
        "{text}"
    );
    let back = UiPrefs::from_toml(&text).expect("parse");
    assert_eq!(back.layout.panes, p.layout.panes);
}

/// A Programme pane's loudness plate is written under the pane as the others are, and
/// left out where the pane docks it.
#[test]
fn the_loudness_plate_round_trips() {
    let mut p = UiPrefs::default();
    let mut panes = two_panes();
    panes.views[1].plates.loudness.move_to(0.0, 0.5);
    panes.views[1].plates.loudness.set_scale(2.5);
    p.layout.panes = Some(panes);
    let text = p.to_toml();
    assert!(
        text.contains("[layout.panes.plates.loudness]\nat = [0.0, 0.5]\nscale = 2.5\n"),
        "{text}"
    );
    let back = UiPrefs::from_toml(&text).expect("parse");
    assert_eq!(back.layout.panes, p.layout.panes);
    let bad = text.replace("scale = 2.5", "scale = 4.0");
    let back = UiPrefs::from_toml(&bad).expect("parse");
    let l = back.layout.panes.expect("panes").views[1].plates.loudness;
    assert_eq!((l.at, l.scale()), (Some([0.0, 0.5]), 1.0));
}

#[test]
fn load_and_atomic_save() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("ac2").join("ui.toml");
    assert_eq!(UiPrefs::load(Some(&path)), (UiPrefs::default(), None));
    let mut p = UiPrefs::default();
    p.outputs.insert((RIG, "fake:loop".into()), vec![1]);
    p.save(&path).expect("save");
    assert_eq!(UiPrefs::load(Some(&path)), (p.clone(), None));
    // Only the file itself is left in the directory.
    let names: Vec<_> = std::fs::read_dir(path.parent().expect("dir"))
        .expect("list")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    // Garbage, a zero-filled tail after a power cut, bytes that are not text: defaults,
    // the reason said once, the file kept aside for inspection.
    for bad in [&b"garbage ="[..], &[0u8; 64][..], &[0xff, 0xfe, b'a'][..]] {
        std::fs::write(&path, bad).expect("write");
        let (q, err) = UiPrefs::load(Some(&path));
        assert_eq!(q, UiPrefs::default());
        assert!(err.is_some_and(|e| e.contains("ui.toml") && e.contains("set aside")));
        assert!(!path.exists());
    }
    let aside = std::fs::read_dir(path.parent().expect("dir"))
        .expect("list")
        .filter(|e| {
            e.as_ref()
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .starts_with("ui.toml.damaged-")
        })
        .count();
    assert_eq!(aside, 3);
    // Zero length is an empty file: the defaults, nothing to say.
    std::fs::write(&path, b"").expect("write");
    assert_eq!(UiPrefs::load(Some(&path)), (UiPrefs::default(), None));
}

/// A file from before the panes-only step: `fullscreen = true` alone is the window full
/// screen, top bar and lists shown.
#[test]
fn fullscreen_alone_is_the_window_full_screen() {
    let p = UiPrefs::from_toml("[layout]\nfullscreen = true\n").expect("parses");
    assert!(p.layout.fullscreen && !p.layout.panes_only);
}

#[test]
fn advice_round_trip() {
    let mut p = UiPrefs::default();
    assert_eq!(p.advice, ac2_scene::advice::AdviceSettings::default());
    // The defaults are not written.
    assert!(!p.to_toml().contains("advice"));
    p.advice.low_level_dbfs = -60.0;
    p.advice.on = false;
    let text = p.to_toml();
    assert!(text.contains("[advice]"), "{text}");
    assert!(text.contains("low_level_dbfs = -60.0"), "{text}");
    assert!(!text.contains("low_coherence"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text), Ok(p));
    assert!(UiPrefs::from_toml("[advice]\nlow_coherence = 1.5\n").is_err());
    assert!(UiPrefs::from_toml("[advice]\nref_headroom_db = 0.0\n").is_err());
}

/// The ember decay is written only when changed, read back, and a hand-edited value outside
/// its range is clamped into it.
#[test]
fn ember_decay_round_trips_and_clamps() {
    use ac2_scene::gonio::{EMBER_DECAY_DEFAULT_S, EMBER_DECAY_RANGE_S};
    assert!(!UiPrefs::default().to_toml().contains("ember_decay_s"));
    let p = UiPrefs {
        ember_decay_s: 1.2,
        ..UiPrefs::default()
    };
    let text = p.to_toml();
    assert!(text.contains("ember_decay_s = 1.2"), "{text}");
    assert_eq!(
        UiPrefs::from_toml(&text).expect("parses").ember_decay_s,
        1.2
    );
    let read = |t: &str| UiPrefs::from_toml(t).expect("parses").ember_decay_s;
    assert_eq!(read("ember_decay_s = 30.0\n"), EMBER_DECAY_RANGE_S.1);
    assert_eq!(read("ember_decay_s = 0.0\n"), EMBER_DECAY_RANGE_S.0);
    assert_eq!(read(""), EMBER_DECAY_DEFAULT_S);
}

/// The ember glow is written only when changed, read back, and a hand-edited value outside
/// its range is clamped into it.
#[test]
fn ember_glow_round_trips_and_clamps() {
    use ac2_scene::gonio::{EMBER_GLOW_DEFAULT, EMBER_GLOW_RANGE};
    assert!(!UiPrefs::default().to_toml().contains("ember_glow"));
    let p = UiPrefs {
        ember_glow: 3.0,
        ..UiPrefs::default()
    };
    let text = p.to_toml();
    assert!(text.contains("ember_glow = 3.0"), "{text}");
    assert_eq!(UiPrefs::from_toml(&text).expect("parses").ember_glow, 3.0);
    let read = |t: &str| UiPrefs::from_toml(t).expect("parses").ember_glow;
    assert_eq!(read("ember_glow = 100.0\n"), EMBER_GLOW_RANGE.1);
    assert_eq!(read("ember_glow = 0.0\n"), EMBER_GLOW_RANGE.0);
    assert_eq!(read("ember_glow = -2.0\n"), EMBER_GLOW_RANGE.0);
    assert_eq!(read(""), EMBER_GLOW_DEFAULT);
}

/// A Programme pane keeps what it meters, one-based in the file; inputs no pane can meter
/// (input 0) bring the pane back empty rather than refusing the file.
#[test]
fn programme_pane_meters_round_trip() {
    use crate::state::Metered;
    let mut panes = two_panes();
    panes.views[1].kind = PaneKind::Programme;
    panes.views[1].meters = Some(Metered::Pair { left: 2, right: 3 });
    let p = UiPrefs {
        layout: LayoutPrefs {
            panes: Some(panes.clone()),
            ..LayoutPrefs::default()
        },
        ..UiPrefs::default()
    };
    let text = p.to_toml();
    assert!(text.contains("pair = [3, 4]"), "{text}");
    let back = UiPrefs::from_toml(&text).expect("parses");
    assert_eq!(back.layout.panes, Some(panes));
    let bad = text.replace("pair = [3, 4]", "pair = [0, 4]");
    let back = UiPrefs::from_toml(&bad).expect("parses");
    assert_eq!(back.layout.panes.expect("panes").views[1].meters, None);
}

/// A Programme pane's view round-trips; a stage-4 pane, saved before the views, has no key
/// and reads back as one Meters pane (prefs carry no version to rewrite it by).
#[test]
fn the_programme_view_round_trips_and_defaults_to_meters() {
    use ac2_scene::view::ProgrammeMode;
    let mut p = UiPrefs::default();
    let mut panes = two_panes();
    panes.views[1].kind = PaneKind::Programme;
    panes.views[1].modes.programme = ProgrammeMode::Goniometer;
    p.layout.panes = Some(panes);
    let text = p.to_toml();
    assert!(text.contains("programme_view = \"goniometer\""), "{text}");
    assert_eq!(UiPrefs::from_toml(&text).expect("parse"), p);
    let old = text.replace("programme_view = \"goniometer\"\n", "");
    assert!(!old.contains("programme_view = \"goniometer\""));
    let back = UiPrefs::from_toml(&old).expect("parse");
    let v = &back.layout.panes.expect("panes").views[1];
    assert_eq!(
        (v.kind, v.modes.programme),
        (PaneKind::Programme, ProgrammeMode::Meters)
    );
}

/// The rigs held are remembered with their ids, names and where each was reached; a rig
/// whose id is not one a daemon has is dropped.
#[test]
fn rigs_round_trip() {
    let p = UiPrefs {
        rigs: vec![
            RememberedRig {
                id: RigId(0x9e9e),
                name: "pupu".into(),
                addr: RigAddr::Network {
                    host: "192.168.9.27".into(),
                    port: 47820,
                    fingerprint: Some("1a2b-3c4d".into()),
                    mdns_host: Some("pupu.local".into()),
                },
            },
            RememberedRig {
                id: RigId(0x1),
                name: "local".into(),
                addr: RigAddr::Local,
            },
            RememberedRig {
                id: RigId(0x2),
                name: "lab".into(),
                addr: RigAddr::Endpoints {
                    ctrl: "tcp://lab:6000".into(),
                    data: "tcp://lab:6001".into(),
                },
            },
        ],
        ..UiPrefs::default()
    };
    let text = p.to_toml();
    assert!(text.contains("[[rigs]]"), "{text}");
    assert!(text.contains("id = \"0000000000009e9e\""), "{text}");
    assert_eq!(UiPrefs::from_toml(&text).expect("parses"), p);
    let bad = "[[rigs]]\nid = \"0000000000000000\"\nname = \"x\"\nreach = \"local\"\n";
    assert!(UiPrefs::from_toml(bad).expect("parses").rigs.is_empty());
}

/// A rig the app hosted itself is dropped, and said so; a damaged entry costs only itself,
/// and the rest of the file (the other rigs, the theme) stays.
#[test]
fn a_rig_inside_the_app_is_dropped_entry_by_entry() {
    let text = "theme = \"light\"\n\
        [[rigs]]\nid = \"0000000000007e57\"\nname = \"laptop\"\nreach = \"embedded\"\nbackend = \"jack\"\n\
        [[rigs]]\nid = \"0000000000000002\"\nname = \"bad\"\nreach = \"network\"\n\
        [[rigs]]\nid = \"0000000000000001\"\nname = \"local\"\nreach = \"local\"\n";
    let p = UiPrefs::from_toml(text).expect("parses");
    assert!(p.app_daemon_dropped);
    assert_eq!(p.theme, Some(ac2_scene::theme::ThemeName::Light));
    assert_eq!(
        p.rigs,
        [RememberedRig {
            id: RigId(0x1),
            name: "local".into(),
            addr: RigAddr::Local,
        }]
    );
    let saved = p.to_toml();
    assert!(!saved.contains("embedded"), "{saved}");
    assert!(
        !UiPrefs::from_toml(&saved)
            .expect("parses")
            .app_daemon_dropped
    );
}

/// Starting and stopping `ac2d` are on unless turned off, and only an off one is written.
#[test]
fn daemon_choices_round_trip() {
    assert_eq!(UiPrefs::default().daemon, DaemonPrefs::default());
    assert!(!UiPrefs::default().to_toml().contains("[daemon]"));
    for (start_local, stop_on_quit) in [(false, true), (true, false), (false, false)] {
        let p = UiPrefs {
            daemon: DaemonPrefs {
                start_local,
                stop_on_quit,
            },
            ..UiPrefs::default()
        };
        let text = p.to_toml();
        assert!(text.contains("[daemon]"), "{text}");
        assert!(!text.contains("= true"), "{text}");
        assert_eq!(UiPrefs::from_toml(&text).expect("parses"), p);
    }
}
