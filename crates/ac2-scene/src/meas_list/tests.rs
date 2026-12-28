use super::*;
use ac2_proto::model::*;
use ac2_proto::units::*;

pub(crate) mod tree;
pub(crate) use tree::{captured, rig, rows, run, sweep_config, trace, with_kind};

pub(crate) fn tf(id: u32, name: &str) -> Measurement {
    Measurement {
        id: MeasId(id),
        config: MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: name.into(),
            kind: MeasKind::Transfer {
                config: TransferConfig {
                    reference_input: 0,
                    measurement_input: 1,
                    averaging: TfAveraging::Fifo { blocks: 8 },
                    resolution: Resolution::FortyEighth.into(),
                    smoothing: None,
                    depth: DepthPolicy::EqualConfidence,
                    lf_window: ac2_proto::model::LfWindow::Standard,
                    peak: ac2_proto::model::PeakMode::Off,
                },
            },
            stimulus: None,
        },
        config_rev: Rev(1),
        edit_rev: Rev(1),
        rev: Rev(1),
        running: true,
        grid_id: None,
        colour: None,
        layout: None,
        offset: ac2_proto::units::Db(0.0),
        polarity: ac2_proto::model::Polarity::Normal,
        coherence_mask: None,
        phase_reference: None,
        visible: true,
        eq: Vec::new(),
    }
}

fn item(m: &Measurement) -> MeasItem<'_> {
    MeasItem {
        meas: m,
        delay: None,
        expression: None,
        offset_db: 0.0,
        inverted: false,
        hidden: false,
        color: Color::from_rgba8([0, 0, u8::try_from(m.id.0).unwrap_or(0), 255]),
        cue: None,
        generator: (false, false),
        settle: None,
        freshness: None,
        math: None,
    }
}

/// A measurement with its own panes says how many, last on its row.
#[test]
fn rows_say_a_measurement_has_its_own_panes() {
    let mut m = tf(2, "TF 2");
    m.layout = Some(ac2_proto::samples::pane_layout());
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "TF  TF 2\n     running · 3 own panes"
    );
    m.layout = Some(ac2_proto::model::PaneLayout::Pane {
        pane: Box::new(ac2_proto::samples::pane_layout().panes()[0].clone()),
    });
    assert!(
        meas_row(&item(&m), None, true)
            .text
            .ends_with("· 1 own pane")
    );
}

#[test]
fn rows_say_one_delay_and_its_offset_from_the_arrival() {
    let state = |applied: f64, nudged: f64| Delay {
        meas: MeasId(2),
        rev: Rev(1),
        applied: Seconds(applied / 48_000.0),
        applied_samples: applied,
        nudged: Seconds(nudged / 48_000.0),
        nudged_samples: nudged,
        tracking: false,
        awaiting_pick: false,
        without_stated_latency: None,
    };
    let m = tf(2, "TF 2");
    let row = |d: Delay| {
        meas_row(
            &MeasItem {
                delay: Some(&d),
                ..item(&m)
            },
            None,
            true,
        )
    };
    let r = row(state(600.0, 0.0));
    assert_eq!(r.text, "TF  TF 2\n     running · delay 12.50 ms");
    // 0.1 ms later than the arrival.
    let r = row(state(604.8, 4.8));
    assert_eq!(
        r.text,
        "TF  TF 2\n     running · delay 12.60 ms (+0.10 ms from arrival)"
    );
    // One sample earlier.
    let r = row(state(599.0, -1.0));
    assert_eq!(
        r.text,
        "TF  TF 2\n     running · delay 12.479 ms (−0.021 ms from arrival)"
    );
    // Where the backend states a latency that is in it: both figures.
    let mut d = state(604.8, 4.8);
    d.without_stated_latency = Some(ac2_proto::model::WithoutStatedLatency {
        applied: Seconds(0.006_6),
        arrival: Seconds(0.006_5),
    });
    d.tracking = true;
    assert_eq!(
        row(d).text,
        "TF  TF 2\n     running · delay 12.60 ms (+0.10 ms from arrival) · 6.60 ms without \
         stated device latency · tracking"
    );
    let plain = tf(3, "TF 3");
    assert_eq!(
        meas_row(&item(&plain), None, true).text,
        "TF  TF 3\n     running"
    );
}

#[test]
fn tf_rows_say_a_resolution_other_than_the_default() {
    let mut m = tf(4, "Room");
    let MeasKind::Transfer { config } = &mut m.config.kind else {
        unreachable!()
    };
    config.resolution = Resolution::NinetySixth.into();
    config.smoothing = Some(Smoothing::of(SmoothingFraction::Sixth));
    let smoothing = format::smoothing(config.smoothing);
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        format!("TF  Room\n     running · resolution 1/96 oct · {smoothing}")
    );
}

#[test]
fn tf_rows_say_an_averaging_other_than_the_default() {
    let mut m = tf(4, "Room");
    let MeasKind::Transfer { config } = &mut m.config.kind else {
        unreachable!()
    };
    config.averaging = TfAveraging::Fifo { blocks: 16 };
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "TF  Room\n     running · avg FIFO 16 blocks"
    );
}

#[test]
fn tf_rows_say_a_bins_resolution() {
    let mut m = tf(4, "Room");
    let MeasKind::Transfer { config } = &mut m.config.kind else {
        unreachable!()
    };
    config.resolution = TransferResolution::Bins;
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "TF  Room\n     running · resolution bins"
    );
}

#[test]
fn spectrum_and_rta_rows_say_their_averaging() {
    let mut m = tf(4, "Room");
    m.config.kind = MeasKind::Rta {
        config: RtaConfig::on_input(1, BandFraction::Third),
    };
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "RTA  Room\n     running"
    );
    m.config.kind = MeasKind::Rta {
        config: RtaConfig {
            averaging: SpecAveraging::Fifo { frames: 2400 },
            ..RtaConfig::on_input(1, BandFraction::Third)
        },
    };
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "RTA  Room\n     running · avg FIFO 2400 frames"
    );
    m.config.kind = MeasKind::Spectrum {
        config: SpectrumConfig {
            averaging: SpecAveraging::Exponential {
                time_constant: Seconds(2.0),
            },
            smoothing: Some(SmoothingFraction::Sixth),
            level: ac2_proto::model::SpecLevel::Tone,
            ..SpectrumConfig::on_input(1)
        },
    };
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "FFT  Room\n     running · avg exp τ 2 s · smoothed 1/6 oct"
    );
    if let MeasKind::Spectrum { config } = &mut m.config.kind {
        config.resolution = SpecResolution::MULTI;
    }
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "FFT  Room\n     running · multi-res 1/48 oct · tone · avg exp τ 2 s · smoothed 1/6 oct"
    );
    if let MeasKind::Spectrum { config } = &mut m.config.kind {
        config.level = ac2_proto::model::SpecLevel::Density;
    }
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "FFT  Room\n     running · multi-res 1/48 oct · density · avg exp τ 2 s · smoothed 1/6 oct"
    );
    if let MeasKind::Spectrum { config } = &mut m.config.kind {
        config.resolution = SpecResolution::Fixed { fft_len: 65_536 };
    }
    assert_eq!(
        meas_row(&item(&m), None, true).text,
        "FFT  Room\n     running · density · avg exp τ 2 s · smoothed 1/6 oct"
    );
    assert_eq!(
        format::spec_averaging(SpecAveraging::Exponential {
            time_constant: Seconds(0.125)
        }),
        "exp τ 0.125 s"
    );
    assert_eq!(
        format::spec_averaging(SpecAveraging::Fifo { frames: 1 }),
        "FIFO 1 frame"
    );
    use ac2_proto::model::TfAveraging;
    for (averaging, text) in [
        (TfAveraging::Fifo { blocks: 1 }, "FIFO 1 block"),
        (TfAveraging::Fifo { blocks: 8 }, "FIFO 8 blocks"),
        (
            TfAveraging::Exponential {
                time_constant: Seconds(1.5),
            },
            "exp τ 1.5 s",
        ),
    ] {
        assert_eq!(format::tf_averaging(averaging), text);
    }
}

/// A running transfer function's row says whether its average settled, as `ac2 tf run`.
#[test]
fn a_transfer_row_says_averaging_then_settled() {
    let m = tf(2, "TF 2");
    let avg = |filled| crate::settle::Average {
        filled,
        settling: false,
        refused: false,
        current: true,
        stale: false,
        awaiting_pick: false,
        old_part: false,
    };
    let row = |a| {
        meas_row(
            &MeasItem {
                settle: Some(a),
                ..item(&m)
            },
            None,
            true,
        )
        .text
    };
    assert_eq!(row(avg(0.4)), "TF  TF 2\n     running · average 40 % full");
    assert_eq!(row(avg(1.0)), "TF  TF 2\n     running · settled");
}

#[test]
fn rows_name_the_state_and_say_hidden() {
    let m = tf(2, "TF 2");
    let r = meas_row(&item(&m), Some(MeasId(2)), true);
    assert_eq!(r.text, "TF  TF 2\n     running");
    assert_eq!(r.mark, Mark::Active);
    let hidden = MeasItem {
        hidden: true,
        offset_db: 3.0,
        inverted: true,
        ..item(&m)
    };
    let r = meas_row(&hidden, Some(MeasId(2)), false);
    assert_eq!(r.text, "TF  TF 2\n     running · hidden · inv · +3.0 dB");
    assert!(r.hidden);
    assert_eq!(r.mark, Mark::Selected, "a stored trace has the keys");
    assert_eq!(meas_row(&item(&m), Some(MeasId(1)), true).mark, Mark::None);
}

#[test]
fn delete_asks_and_a_math_operand_refuses() {
    let m = tf(2, "TF 2");
    let c = delete_confirm(&m, Some(Freshness::from_age(0.1)));
    assert_eq!(c.title, "Delete measurement TF 2?");
    assert_eq!(
        c.lines,
        [
            "transfer function · running",
            "Its live curve and settings go; it owns no stored traces."
        ]
    );
    let line = |m: &Measurement, f| delete_confirm(m, f).lines[0].clone();
    let out = Some(Freshness::AudioStopped { age_s: 0.0 });
    assert_eq!(line(&m, out), "transfer function · audio stopped");
    let late = Some(Freshness::Stale { age_s: 3.2 });
    assert_eq!(line(&m, late), "transfer function · STALE 3.2 s");
    let mut halted = m.clone();
    halted.running = false;
    assert_eq!(line(&halted, out), "transfer function · stopped");
    assert_eq!(c.hint, "Delete or Backspace deletes it · Esc or N keeps it");
    assert!(!c.refused);
    let r = delete_refused(&m, &["Avg".to_owned()]);
    assert_eq!(r.title, "TF 2 cannot be deleted");
    assert_eq!(
        r.lines,
        [
            "transfer function · an operand of the math trace Avg",
            "Edit or delete Avg first: it computes from TF 2."
        ]
    );
    assert_eq!(r.hint, "Enter or Esc closes");
    assert!(r.refused);
    let r = delete_refused(&m, &["Avg".to_owned(), "Sum".to_owned()]);
    assert_eq!(
        r.lines[0],
        "transfer function · an operand of the math traces Avg, Sum"
    );
    assert_eq!(
        r.lines[1],
        "Edit or delete them first: they compute from TF 2."
    );
}

/// A measurement's row takes its generator's tone from the bar's one mapping, and says
/// nothing more about it.
#[test]
fn a_firing_measurement_row_is_red_an_armed_one_orange_a_listening_one_plain() {
    use crate::top_bar::Tone;
    let m = tf(1, "Pink PA");
    let row = |generator| {
        meas_row(
            &MeasItem {
                generator,
                ..item(&m)
            },
            None,
            false,
        )
    };
    let listening = row((false, false));
    assert_eq!(listening.gen_tone, None);
    assert_eq!(row((true, false)).gen_tone, Some(Tone::Warn));
    assert_eq!(row((true, true)).gen_tone, Some(Tone::Fault));
    for g in [(true, false), (true, true)] {
        assert_eq!(row(g).text, listening.text, "no extra text on the row");
        assert_eq!(row(g).gen_tone, crate::stim_bar::gen_tone(g.0, g.1));
    }
}
