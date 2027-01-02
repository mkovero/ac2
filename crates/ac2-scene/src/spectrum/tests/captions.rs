use super::*;

#[test]
fn calibration_captions() {
    const H: u64 = 3_600_000_000_000;
    let now = WallNs(100 * H);
    assert_eq!(cal_caption(CalStatus::Uncalibrated, None, now), "");
    assert_eq!(
        cal_caption(CalStatus::Uncalibrated, Some("mic curve: MM1 90°"), now),
        " · mic curve: MM1 90°"
    );
    let at = WallNs(97 * H - 59_000_000_000);
    assert_eq!(
        cal_caption(
            CalStatus::Verified {
                calibrated_at: at,
                basis: ac2_proto::model::CalBasis::Acoustic {
                    calibrator_level: ac2_proto::units::DbSpl(94.0)
                }
            },
            None,
            now
        ),
        " · cal 94 dB · 3 h ago"
    );
    assert_eq!(
        cal_caption(
            CalStatus::Verified {
                calibrated_at: at,
                basis: ac2_proto::model::CalBasis::Acoustic {
                    calibrator_level: ac2_proto::units::DbSpl(94.0)
                }
            },
            Some("mic curve off"),
            now
        ),
        " · cal 94 dB · 3 h ago · mic curve off"
    );
    assert_eq!(
        cal_caption(
            CalStatus::Verified {
                calibrated_at: WallNs(100 * H - 600_000_000_000),
                basis: ac2_proto::model::CalBasis::Acoustic {
                    calibrator_level: ac2_proto::units::DbSpl(94.0)
                }
            },
            None,
            now
        ),
        " · cal 94 dB · 10 min ago"
    );
    // A calibration stamped after the frame (clock stepped back) is not in the future.
    assert_eq!(
        cal_caption(
            CalStatus::Verified {
                calibrated_at: WallNs(101 * H),
                basis: ac2_proto::model::CalBasis::Acoustic {
                    calibrator_level: ac2_proto::units::DbSpl(94.0)
                }
            },
            None,
            now
        ),
        " · cal 94 dB · just now"
    );
}

#[test]
fn live_traces_carry_the_calibration_in_their_caption() {
    use ac2_proto::frame::{RtaMeta, SpecMeta};
    const H: u64 = 3_600_000_000_000;
    let cal = CalStatus::Verified {
        calibrated_at: WallNs(H),
        basis: ac2_proto::model::CalBasis::Acoustic {
            calibrator_level: ac2_proto::units::DbSpl(94.0),
        },
    };
    let rta = RtaFrame {
        meas: MeasId(1),
        meta: RtaMeta {
            centre: None,
            peaks: None,
            fraction: BandFraction::Third,
            weighting: Some(Weighting::A),
            scale: LevelScale::DbSpl,
            cal,
            mic_curve: true,
            mic_range: None,
            math: None,
        },
        level: vec![],
        validity: vec![],
    };
    let fresh = Freshness::from_age(0.0);
    let t = SpectrumTrace::rta(
        &rta,
        LiveMeta {
            captured: WallNs(3 * H),
            curve: Some("mic curve: MM1 90°"),
            freqs: &[],
            edges: &[],
            name: "RTA".into(),
            color: Color::WHITE,
            freshness: fresh,
        },
    );
    assert_eq!(
        t.caption,
        "1/3 oct · A-weighted · cal 94 dB · 2 h ago · mic curve: MM1 90°"
    );
    let spec = SpecFrame {
        meas: MeasId(2),
        meta: SpecMeta {
            centres: Vec::new(),
            peaks: None,
            window: Window::Hann,
            scale: LevelScale::DbSpl,
            level: SpecLevel::Tone,
            cal,
            mic_curve: false,
            mic_range: None,
            smoothing: None,
            math: None,
            bands: None,
            harmonics: None,
            no_tone: None,
            noise: None,
        },
        level: vec![],
    };
    let t = SpectrumTrace::spectrum(
        &spec,
        LiveMeta {
            captured: WallNs(25 * H),
            curve: None,
            freqs: &[],
            edges: &[],
            name: "FFT".into(),
            color: Color::WHITE,
            freshness: fresh,
        },
    );
    assert_eq!(t.caption, "Hann window · cal 94 dB · 1 d ago");
    assert_eq!(t.quantity, Quantity::Tone);
    let mut smoothed = spec.clone();
    smoothed.meta.smoothing = Some(SmoothingFraction::Sixth);
    let t = SpectrumTrace::spectrum(
        &smoothed,
        LiveMeta {
            captured: WallNs(25 * H),
            curve: None,
            freqs: &[],
            edges: &[],
            name: "FFT".into(),
            color: Color::WHITE,
            freshness: fresh,
        },
    );
    assert_eq!(t.caption, "Hann window · cal 94 dB · 1 d ago");
    assert_eq!(t.quantity, Quantity::SmoothedTone(SmoothingFraction::Sixth));
}

#[test]
fn unit_labels() {
    use BinWidth as B;
    let bin = B::Hz(48_000.0 / 32_768.0);
    assert_eq!(
        level_unit(LevelScale::Dbfs, Quantity::Tone, bin),
        "dBFS per 1.46 Hz bin (tone)"
    );
    assert_eq!(
        level_unit(LevelScale::Dbfs, Quantity::Tone, B::Unknown),
        "dBFS (tone)"
    );
    assert_eq!(
        level_unit(LevelScale::Dbfs, Quantity::Band, B::Unknown),
        "dBFS (band)"
    );
    assert_eq!(
        level_unit(LevelScale::DbSpl, Quantity::Band, B::Unknown),
        "dB SPL (band)"
    );
    assert_eq!(
        level_unit(
            LevelScale::Dbfs,
            Quantity::SmoothedTone(SmoothingFraction::Sixth),
            B::Hz(48_000.0 / 4096.0)
        ),
        "dBFS per 11.7 Hz bin (tone, 1/6 oct smoothed)"
    );
    assert_eq!(
        level_unit_forms(
            LevelScale::DbSpl,
            Quantity::narrow(SpecLevel::Tone, Some(SmoothingFraction::Third), false),
            bin
        ),
        [
            "dB SPL per 1.46 Hz bin (tone, 1/3 oct smoothed)",
            "dB SPL per 1.46 Hz bin (1/3 oct smoothed)",
            "dB SPL per 1.46 Hz bin",
            "dB SPL/bin",
            "dB SPL",
        ]
    );
    assert_eq!(
        level_unit_forms(LevelScale::Dbfs, Quantity::Tone, B::Mixed),
        [
            "dBFS per bin, mixed widths (tone)",
            "dBFS per bin, mixed widths",
            "dBFS/bin",
            "dBFS",
        ]
    );
    assert_eq!(
        level_unit_forms(LevelScale::DbSpl, Quantity::Band, B::Unknown),
        ["dB SPL (band)", "dB SPL"]
    );
    assert_eq!(fraction_label(BandFraction::TwentyFourth), "1/24 oct");
    assert_eq!(window_label(Window::FlatTop), "flat-top window");
}

/// The value of a level difference reads in dB, signed; no scale's unit is on it.
#[test]
fn a_level_difference_reads_in_db() {
    let sixth = ac2_proto::model::SmoothingFraction::Sixth;
    for scale in [LevelScale::Dbfs, LevelScale::DbSpl] {
        for (q, want) in [
            (Quantity::Difference(None), "+3.2 dB (level difference)"),
            (Quantity::BandDifference, "+3.2 dB (level difference)"),
            (
                Quantity::Difference(Some(sixth)),
                "+3.2 dB (level difference, 1/6 oct smoothed)",
            ),
        ] {
            assert_eq!(level_noted(3.2, scale, q), want);
            assert_eq!(value_unit(scale, q), "dB");
            assert_eq!(q.with_tones_out(true), q);
            assert_eq!(level_noted(f64::NAN, scale, q), format::NO_VALUE);
        }
    }
    assert!(!Quantity::BandDifference.same_axis(Quantity::Band));
    assert!(!Quantity::Difference(None).same_axis(Quantity::Density));
}

/// A digital level where the arithmetic found nothing reads as below what can be measured,
/// in the unit of its quantity. In dB SPL that limit is not known (it is the input's
/// sensitivity away), so the level is written.
#[test]
fn a_level_below_what_is_measured_reads_as_below_it() {
    let at = |v, q| level_noted(v, LevelScale::Dbfs, q);
    assert_eq!(at(-199.9, Quantity::Tone), "−199.9 dBFS (tone)");
    assert_eq!(at(-240.3, Quantity::Tone), "< −200.0 dBFS (tone)");
    assert_eq!(at(-240.3, Quantity::Band), "< −200.0 dBFS (band)");
    assert_eq!(at(-240.3, Quantity::Density), "< −200.0 dBFS/Hz (density)");
    assert_eq!(at(f64::NEG_INFINITY, Quantity::Tone), "—");
    // A curve drawn 10 dB up has its limit 10 dB up.
    let q = Quantity::Tone;
    let up = |v| offset_level_text(v, 10.0, LevelScale::Dbfs, q);
    assert_eq!(up(-195.0), "< −190.0 dBFS");
    assert_eq!(up(-189.0), "−189.0 dBFS");
    assert_eq!(level_text(-210.0, LevelScale::DbSpl, q), "−210.0 dB SPL");
    // A difference of two levels has no floor of its own.
    assert_eq!(
        at(-240.3, Quantity::Difference(None)),
        "−240.3 dB (level difference)"
    );
}

#[test]
fn mixed_units_are_flagged() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level = vec![-40.0f32; f.len()];
    let a = rta_trace(&f, &e, &level, LevelScale::Dbfs);
    let b = rta_trace(&f, &e, &level, LevelScale::DbSpl);
    let s = spectrum_scene(
        &[a, b],
        &Status::default(),
        &ViewState::default(),
        &Theme::dark(),
        SIZE,
    );
    assert_eq!(s.unit, "mixed units");
}

/// A spectrum's axis names its bin width; a narrower pane shortens the unit to what
/// fits beside the caption, down to the bare scale, and never runs it into the caption.
#[test]
fn tone_unit_names_the_bin_and_fits_narrow_panes() {
    let g = GridDef::LogBins {
        fs: Hz(48_000.0),
        n: 32_768,
        ppo: 96,
    };
    let cols = crate::grid::columns(&g);
    let level = vec![-60.0f32; cols.freqs.len()];
    let mut t = SpectrumTrace {
        weighting: None,
        key: TraceKey::Stored(ac2_proto::units::TraceId(1)),
        name: "Main L".into(),
        color: Color::WHITE,
        freqs: &cols.freqs,
        edges: &cols.edges,
        level: &level,
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: None,
        scale: LevelScale::DbSpl,
        quantity: Quantity::narrow(SpecLevel::Tone, Some(SmoothingFraction::Third), false),
        bin_hz: cols.bin_hz,
        caption: "Hann window".into(),
        freshness: None,
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        bands: None,
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: ac2_proto::model::SpectrumStyle::Line,
        layer: 0,
    };
    let theme = Theme::dark();
    let scene = |traces: &[SpectrumTrace<'_>], w: f32| {
        spectrum_scene(
            traces,
            &Status::default(),
            &ViewState::default(),
            &theme,
            Viewport::new(w, 300.0),
        )
    };
    let wide = scene(std::slice::from_ref(&t), 900.0);
    assert_eq!(wide.unit, "dB SPL per 1.46 Hz bin (tone, 1/3 oct smoothed)");
    let help = wide.unit_help.as_deref().expect("help");
    assert_eq!(
        help,
        "Level per bin (1.46 Hz): a sine reads its RMS, noise reads low"
    );
    let mut seen = Vec::new();
    for w in [900.0, 480.0, 440.0, 400.0, 330.0, 260.0, 200.0, 120.0] {
        let s = scene(std::slice::from_ref(&t), w);
        assert_unit_clear_of_caption(&s, w);
        seen.push((s.unit, s.caption));
    }
    seen.dedup();
    let u = |a: &str, c: &str| (a.to_string(), c.to_string());
    assert_eq!(
        seen,
        [
            u(
                "dB SPL per 1.46 Hz bin (tone, 1/3 oct smoothed)",
                "Hann window"
            ),
            u("dB SPL per 1.46 Hz bin (1/3 oct smoothed)", "Hann window"),
            u("dB SPL per 1.46 Hz bin", "Hann window"),
            u("dB SPL/bin", "Hann window"),
            // The window goes before the unit shrinks to the bare scale.
            u("dB SPL/bin", ""),
            u("dB SPL", ""),
        ]
    );
    // Spectra on two FFT lengths share the axis as per bin, mixed widths.
    let g2 = GridDef::LogBins {
        fs: Hz(48_000.0),
        n: 4096,
        ppo: 96,
    };
    let cols2 = crate::grid::columns(&g2);
    let level2 = vec![-60.0f32; cols2.freqs.len()];
    let mut u = t.clone();
    u.freqs = &cols2.freqs;
    u.edges = &cols2.edges;
    u.level = &level2;
    u.bin_hz = cols2.bin_hz;
    t.quantity = Quantity::Tone;
    u.quantity = Quantity::Tone;
    let s = scene(&[t, u], 900.0);
    assert_eq!(s.unit, "dB SPL per bin, mixed widths (tone)");
}

/// A density reads per hertz on any FFT length or resolution: spectra on two FFT
/// lengths share one axis, a tone and a density spectrum do not.
#[test]
fn density_unit_is_per_hertz_on_any_resolution() {
    use BinWidth as B;
    assert_eq!(
        level_unit_forms(LevelScale::Dbfs, Quantity::Density, B::MultiRes),
        [
            "dBFS/Hz (density, multi-res)",
            "dBFS/Hz (density)",
            "dBFS/Hz"
        ]
    );
    assert_eq!(
        level_unit_forms(
            LevelScale::DbSpl,
            Quantity::narrow(SpecLevel::Density, Some(SmoothingFraction::Sixth), false),
            B::Hz(1.46)
        ),
        [
            "dB SPL/Hz (density, 1/6 oct smoothed)",
            "dB SPL/Hz (density)",
            "dB SPL/Hz"
        ]
    );
    assert_eq!(
        value_unit(LevelScale::DbSpl, Quantity::Density),
        "dB SPL/Hz"
    );
    assert_eq!(value_unit(LevelScale::Dbfs, Quantity::Tone), "dBFS");

    let cols = |n: u32| {
        crate::grid::columns(&GridDef::LogBins {
            fs: Hz(48_000.0),
            n,
            ppo: 96,
        })
    };
    let (a, b) = (cols(65_536), cols(4096));
    let (la, lb) = (vec![-90.0f32; a.freqs.len()], vec![-90.0f32; b.freqs.len()]);
    fn trace<'a>(c: &'a crate::grid::GridColumns, l: &'a [f32], id: u32) -> SpectrumTrace<'a> {
        SpectrumTrace {
            weighting: None,
            key: TraceKey::Stored(ac2_proto::units::TraceId(id)),
            name: format!("S{id}"),
            color: Color::WHITE,
            freqs: &c.freqs,
            edges: &c.edges,
            level: l,
            drawn: None,
            validity: None,
            peak: None,
            min_max: None,
            tracked: None,
            scale: LevelScale::Dbfs,
            quantity: Quantity::Density,
            bin_hz: c.bin_hz,
            caption: "Hann window".into(),
            freshness: None,
            stale: Vec::new(),
            clocks_lost: None,
            offset_db: 0.0,
            selected: false,
            compared: false,
            mic_range: None,
            bands: None,
            harmonics: None,
            captured_tones: &[],
            no_tone: None,
            noise: None,
            style: ac2_proto::model::SpectrumStyle::Line,
            layer: 0,
        }
    }
    let (ta, tb) = (trace(&a, &la, 1), trace(&b, &lb, 2));
    let scene = |traces: &[SpectrumTrace<'_>]| {
        spectrum_scene(
            traces,
            &Status::default(),
            &ViewState::default(),
            &Theme::dark(),
            SIZE,
        )
    };
    let s = scene(&[ta.clone(), tb.clone()]);
    assert_eq!(s.unit, "dBFS/Hz (density)");
    let help = s.unit_help.as_deref().expect("help");
    assert_eq!(help, "Power per hertz: noise reads true, a sine reads low");
    let mut tone = tb.clone();
    tone.quantity = Quantity::Tone;
    assert_eq!(scene(&[ta.clone(), tone.clone()]).unit, "mixed units");
    // A difference of two levels is in dB, whatever scale and bin width its operands have,
    // and says so on its row beside a level.
    let sixth = ac2_proto::model::SmoothingFraction::Sixth;
    let mut diff = ta;
    diff.quantity = Quantity::Difference(None);
    let mut spl = tb;
    spl.scale = LevelScale::DbSpl;
    spl.quantity = Quantity::Difference(None);
    let s = scene(&[diff.clone(), spl]);
    assert_eq!(s.unit, "dB (level difference)");
    assert_eq!(
        s.unit_help.as_deref(),
        Some("One level less another: 0 dB where they are equal")
    );
    assert!(s.legend.iter().all(|e| e.tags.is_empty()), "{:?}", s.legend);
    let s = scene(&[diff.clone(), tone]);
    assert_eq!(s.unit, "mixed units");
    assert_eq!(s.legend[0].text, "S1 · level difference, dB");
    assert_eq!(s.legend[1].text, "S2");
    diff.quantity = Quantity::Difference(Some(sixth));
    assert_eq!(
        scene(&[diff]).unit,
        "dB (level difference, 1/6 oct smoothed)"
    );
}

/// The unit's label and the drawn caption never overlap.
fn assert_unit_clear_of_caption(s: &SpectrumScene, w: f32) {
    if s.caption.is_empty() {
        return;
    }
    let caption = s
        .scene
        .layers
        .iter()
        .flat_map(|l| &l.labels)
        .find(|l| l.text == s.caption)
        .expect("caption");
    let cap = crate::canvas::tests::label_box(caption);
    assert!(
        s.unit_rect.right() < cap.x,
        "{w}: {:?} vs {:?} at {cap:?}",
        s.unit,
        s.caption
    );
}

/// The rig's calibration caption (an electrical calibration with its data sheet and a
/// mic curve) beside the per-bin unit: from 300 to 1300 px the two never overlap; the
/// caption gives up the data sheet, then the window, then its tail, and the unit keeps
/// at least `dB SPL/bin`.
#[test]
fn a_long_calibration_caption_leaves_the_unit_room() {
    let g = GridDef::LogBins {
        fs: Hz(48_000.0),
        n: 32_768,
        ppo: 96,
    };
    let cols = crate::grid::columns(&g);
    let level = vec![-60.0f32; cols.freqs.len()];
    let rig = "Hann window · electrical cal 1 kHz (data sheet 15.0 mV/Pa) ±1 dB · 2 d ago \
               · mic curve: MM1 34804 90°";
    let t = SpectrumTrace {
        weighting: None,
        key: TraceKey::Stored(ac2_proto::units::TraceId(1)),
        name: "Mic".into(),
        color: Color::WHITE,
        freqs: &cols.freqs,
        edges: &cols.edges,
        level: &level,
        drawn: None,
        validity: None,
        peak: None,
        min_max: None,
        tracked: None,
        scale: LevelScale::DbSpl,
        quantity: Quantity::Tone,
        bin_hz: cols.bin_hz,
        caption: rig.into(),
        freshness: None,
        stale: Vec::new(),
        clocks_lost: None,
        offset_db: 0.0,
        selected: false,
        compared: false,
        mic_range: None,
        bands: None,
        harmonics: None,
        captured_tones: &[],
        no_tone: None,
        noise: None,
        style: ac2_proto::model::SpectrumStyle::Line,
        layer: 0,
    };
    let theme = Theme::dark();
    let mut captions = Vec::new();
    for w in (300..=1300).step_by(50) {
        let w = w as f32;
        let size = Viewport::new(w, 300.0);
        let s = spectrum_scene(
            std::slice::from_ref(&t),
            &Status::default(),
            &ViewState::default(),
            &theme,
            size,
        );
        assert_unit_clear_of_caption(&s, w);
        assert_ne!(s.unit, "dB SPL", "{w}");
        captions.push(s.caption);
    }
    captions.dedup();
    assert_eq!(captions.first().map(String::as_str), Some(""));
    assert!(
        captions.contains(&"electrical cal 1 kHz ±1 dB".to_string()),
        "{captions:?}"
    );
    assert_eq!(captions.last().map(String::as_str), Some(rig));
    // The inputs lead the caption, and are the last of it a narrow pane keeps.
    let named = Status {
        inputs: "Room mic".into(),
        ..Status::default()
    };
    let at = |w: f32| {
        spectrum_scene(
            std::slice::from_ref(&t),
            &named,
            &ViewState::default(),
            &theme,
            Viewport::new(w, 300.0),
        )
        .caption
    };
    assert_eq!(at(1300.0), format!("Room mic · {rig}"));
    assert!(at(500.0).starts_with("Room mic"), "{}", at(500.0));
    assert_eq!(
        caption_forms(rig),
        [
            rig,
            "Hann window · electrical cal 1 kHz ±1 dB · 2 d ago · mic curve: MM1 34804 90°",
            "electrical cal 1 kHz ±1 dB · 2 d ago · mic curve: MM1 34804 90°",
            "electrical cal 1 kHz ±1 dB · 2 d ago",
            "electrical cal 1 kHz ±1 dB",
            "",
        ]
    );
}

/// The caption is the first curve's: an RTA of another weighting shown beside it has every
/// RTA's row name its own, an unrecorded one's too; curves of one weighting say it once.
#[test]
fn rtas_of_different_weightings_are_named_on_their_rows() {
    let g = third_octaves();
    let (f, e) = (g.centres(), g.edges());
    let level: Vec<f32> = vec![-40.0; f.len()];
    let tags = |weightings: [Option<Weighting>; 2]| -> Vec<Vec<String>> {
        let traces = weightings.map(|w| SpectrumTrace {
            weighting: Some(rta_weighting(w)),
            ..rta_trace(&f, &e, &level, LevelScale::Dbfs)
        });
        spectrum_scene(
            &traces,
            &Status::default(),
            &ViewState::default(),
            &Theme::dark(),
            SIZE,
        )
        .legend
        .into_iter()
        .map(|l| l.tags)
        .collect()
    };
    let (z, a) = (Some(Weighting::Z), Some(Weighting::A));
    assert_eq!(tags([z, a]), [["Z (unweighted)"], ["A-weighted"]]);
    assert_eq!(tags([z, None])[1], ["weighting not recorded"]);
    assert_eq!(tags([a, a]), [[""; 0], [""; 0]]);
    assert_eq!(tags([None, None]), [[""; 0], [""; 0]]);
}

/// Levels scaled by a calibration made with another mic than the one measured with say so.
#[test]
fn a_stored_curve_names_the_other_mic_it_was_calibrated_with() {
    use ac2_proto::model::{CalKey, CalState, MicState};
    let mut t = crate::meas_list::tests::tree::trace(
        1,
        "Seat 1",
        ac2_proto::model::TraceOwner::Imported,
        ac2_proto::model::TraceSource::Captured {
            meas: ac2_proto::units::MeasId(1),
            meas_name: "Main".into(),
            epoch: ac2_proto::units::StreamEpoch(1),
            at_sample: ac2_proto::units::SampleIndex(0),
        },
    );
    let grid = third_octaves();
    let mic = |name: &str| {
        Some(MicState {
            name: name.into(),
            curve: None,
        })
    };
    t.mic = mic("MM1");
    assert!(!stored_caption(&t, &grid).contains("another mic"));
    t.cal = CalState::Calibrated {
        key: CalKey {
            device: ac2_proto::model::DeviceId("fake".into()),
            channel: 1,
            mic: "MM1".into(),
        },
        sensitivity: ac2_proto::units::Db(120.0),
        calibrated_at: WallNs(1),
    };
    assert!(!stored_caption(&t, &grid).contains("another mic"));
    t.mic = mic("M30");
    assert!(stored_caption(&t, &grid).starts_with("stored · calibrated with another mic (MM1)"));
}

/// A curve a stale response went into says which part of it, and is dimmed when that is all
/// of it.
#[test]
fn a_stale_part_is_named_on_the_curves_row() {
    let g = GridDef::Linear {
        fs: Hz(48_000.0),
        n: 480,
    };
    let cols = crate::grid::columns(&g);
    let level = vec![-60.0f32; cols.freqs.len()];
    let mut t = rta_trace(&cols.freqs, &cols.edges, &level, LevelScale::Dbfs);
    let mut row = |lo_hz, hi_hz| {
        t.stale = vec![crate::stale::Part {
            lo_hz,
            hi_hz,
            age: crate::stale::Age::AtCapture(12.0),
        }];
        let e = super::super::legend_entry(&t);
        (e.tags, e.stale)
    };
    let part = vec!["stale 12 s at capture below 350 Hz".to_owned()];
    assert_eq!(row(0.0, 350.0), (part, false));
    assert_eq!(
        row(0.0, 24_000.0),
        (vec!["stale 12 s at capture".into()], true)
    );
}
