//! An edit keeps every value of the measurement the operator did not touch, whatever made
//! it: the dialog shows it as it is, and Enter sends it back unchanged.

use super::*;
use ac2_proto::model::{
    Colormap, DynamicsConfig, DynamicsOnset, LevelStepsConfig, PeakMode, SpectrumDisplay,
};

fn stream() -> OpenStream {
    open(
        vec![0, 1],
        Some(LoopbackRoute {
            output: 1,
            input: 0,
        }),
    )
}

fn measured(kind: MeasKind) -> Measurement {
    let mut m = ac2_proto::samples::sweep_measurement();
    m.config = MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: "M".into(),
        kind,
        stimulus: None,
    };
    m
}

/// The dialog editing `kind`.
fn edit(kind: &MeasKind, o: &OpenStream) -> Form {
    let m = measured(kind.clone());
    let ins = names(o);
    match kind {
        MeasKind::Sweep { .. } => Form::edit_sweep(&m, Some(o), &ins, &outs()),
        MeasKind::Dynamics { .. } => Form::edit_dynamics(&m, Some(o), &ins, &outs()),
        MeasKind::LevelSteps { .. } => Form::edit_level_steps(&m, Some(o), &ins, &outs()),
        _ => Form::edit_spec(&m, &ins, Some(o)),
    }
    .expect("an edit")
}

/// What Enter sends.
fn sent(f: &Form, o: &OpenStream) -> Result<MeasKind, String> {
    match f.kind {
        FormKind::Sweep | FormKind::SweepEdit => f.sweep_meas(Some(o), None),
        FormKind::Dynamics | FormKind::DynamicsEdit => f.dynamics_meas(Some(o)),
        FormKind::LevelSteps | FormKind::LevelStepsEdit => f.level_steps_meas(Some(o)),
        _ => f.meas_config(Some(o)),
    }
    .map(|c| c.kind)
}

fn sweep() -> SweepConfig {
    SweepConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: Vec::new(),
        outputs: vec![0, 1],
        levels: vec![Dbfs(-40.0)],
        sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0)),
        repeats: 1,
        gate: None,
        tail: Some(Seconds(1.0)),
        lf_harmonics: LfHarmonics::Standard,
        resolution: Resolution::FortyEighth,
    }
}

fn swept_with(change: impl FnOnce(&mut SweepConfig)) -> MeasKind {
    let mut config = sweep();
    change(&mut config);
    MeasKind::Sweep { config }
}

fn dynamics() -> DynamicsConfig {
    DynamicsConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        outputs: vec![0, 1],
        carrier: Hz(1234.5678),
        onset: DynamicsOnset::Peak,
        pilot: Dbfs(-40.123_456_7),
        bursts: vec![Dbfs(-14.0), Dbfs(-8.25)],
        durations: vec![Seconds(0.003_5), Seconds(1.234_567_89)],
        rest_max: Seconds(12.5),
    }
}

fn level_steps() -> LevelStepsConfig {
    LevelStepsConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        outputs: vec![0, 1],
        frequencies: vec![Hz(100.0), Hz(997.123_456_78)],
        levels: vec![Dbfs(-40.0), Dbfs(-30.0)],
        dwell: Seconds(3.0),
    }
}

/// Measurements no dialog could have made, by what is out of the ordinary.
fn unusual() -> Vec<(&'static str, MeasKind)> {
    let transfer = || TransferConfig::with_inputs(0, 1);
    vec![
        ("gate", swept_with(|c| c.gate = Some(Seconds(0.005)))),
        (
            "duration",
            swept_with(|c| {
                c.sweep = EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(4.5));
            }),
        ),
        ("tail", swept_with(|c| c.tail = Some(Seconds(3.0)))),
        ("shortest tail", swept_with(|c| c.tail = None)),
        ("repeats", swept_with(|c| c.repeats = 3)),
        ("fades", swept_with(|c| c.sweep.fade_in = Seconds(0.25))),
        (
            "range",
            swept_with(|c| {
                c.sweep = EssSpec::with_fades(Hz(33.3), Hz(12_345.678_9), Seconds(3.0));
            }),
        ),
        (
            "transfer",
            MeasKind::Transfer {
                config: TransferConfig {
                    averaging: TfAveraging::Fifo { blocks: 11 },
                    smoothing: Some(Smoothing {
                        fraction: SmoothingFraction::Sixth,
                        mode: SmoothingMode::Magnitude,
                    }),
                    depth: DepthPolicy::FastLf {
                        max_settle_s: Seconds(0.7),
                    },
                    lf_window: LfWindow::Long,
                    peak: PeakMode::Hold,
                    ..transfer()
                },
            },
        ),
        (
            "exponential transfer",
            MeasKind::Transfer {
                config: TransferConfig {
                    averaging: TfAveraging::Exponential {
                        time_constant: Seconds(1.5),
                    },
                    ..transfer()
                },
            },
        ),
        (
            "rta",
            MeasKind::Rta {
                config: RtaConfig {
                    f_lo: Hz(31.5),
                    f_hi: Hz(1_234.567_8),
                    weighting: Weighting::C,
                    display: display(),
                    averaging: SpecAveraging::Fifo { frames: 7 },
                    ..RtaConfig::on_input(1, BandFraction::Sixth)
                },
            },
        ),
        (
            "spectrum",
            MeasKind::Spectrum {
                config: SpectrumConfig {
                    display: display(),
                    averaging: SpecAveraging::Fifo { frames: 7 },
                    ..SpectrumConfig::on_input(1)
                },
            },
        ),
        ("dynamics", MeasKind::Dynamics { config: dynamics() }),
        (
            "level steps",
            MeasKind::LevelSteps {
                config: level_steps(),
            },
        ),
    ]
}

/// View settings none of which is the default.
fn display() -> SpectrumDisplay {
    let d = SpectrumDisplay::default();
    SpectrumDisplay {
        peak: PeakMode::Hold,
        spectrograph_span_s: SpectrumDisplay::next_span(d.spectrograph_span_s),
        spectrograph_colours: *Colormap::ALL
            .iter()
            .find(|c| **c != d.spectrograph_colours)
            .expect("another map"),
        ..d
    }
}

#[test]
fn an_edit_keeps_what_was_not_touched() {
    let o = stream();
    let mut lost = Vec::new();
    for (what, kind) in unusual() {
        let mut f = edit(&kind, &o);
        let same = sent(&f, &o);
        f.set_text(FieldId::Name, "Renamed");
        for got in [same, sent(&f, &o)] {
            if got.as_ref() != Ok(&kind) {
                lost.push(format!("{what}: {got:?}"));
            }
        }
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}

/// The value field `id` shows.
fn shown(f: &Form, id: FieldId) -> String {
    f.field(id).expect("field").display()
}

fn stepped(f: &Form, id: FieldId) -> Vec<String> {
    match &f.field(id).expect("field").value {
        Value::Choice { options, .. } => options.clone(),
        v => panic!("no choice: {v:?}"),
    }
}

/// A value no dialog offers is shown as it is, in its place among the others, and ←/→ step
/// from there.
#[test]
fn a_value_of_its_own_is_shown_in_its_place() {
    let o = stream();
    let kind = swept_with(|c| {
        c.sweep = EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(4.5));
        c.repeats = 3;
        c.tail = None;
        c.gate = Some(Seconds(0.0055));
    });
    let mut f = edit(&kind, &o);
    assert_eq!(shown(&f, FieldId::Duration), "4.5 s");
    assert_eq!(stepped(&f, FieldId::Repeats), ["1", "2", "3", "4", "8"]);
    assert_eq!(shown(&f, FieldId::Repeats), "3");
    assert_eq!(shown(&f, FieldId::Tail), "shortest the analysis needs");
    assert_eq!(shown(&f, FieldId::Gate), "5.5ms");
    for id in [FieldId::Duration, FieldId::Repeats, FieldId::Tail] {
        focus(&mut f, id);
        f.cycle(1);
    }
    let c = swept(&f, &o).expect("sweep");
    assert_eq!(
        (c.sweep.duration, c.repeats, c.tail),
        (Seconds(6.0), 4, Some(Seconds(1.0)))
    );
    let mut f = edit(
        &MeasKind::LevelSteps {
            config: level_steps(),
        },
        &o,
    );
    assert_eq!(
        stepped(&f, FieldId::Dwell),
        ["1 s", "2 s", "3 s", "4 s", "8 s"]
    );
    focus(&mut f, FieldId::Dwell);
    f.cycle(-1);
    assert_eq!(shown(&f, FieldId::Dwell), "2 s");
    // A new sweep offers the usual values only, at the CLI's defaults.
    let f = Form::sweep(Some(&o), 0, &names(&o), &outs(), &[], None);
    assert_eq!(stepped(&f, FieldId::Tail).len(), 4);
    assert_eq!(shown(&f, FieldId::Duration), "3 s");
}

/// Changed edges or length are a new sweep: its fades are its own.
#[test]
fn a_changed_sweep_gets_its_own_fades() {
    let o = stream();
    let kind = swept_with(|c| c.sweep.fade_in = Seconds(0.25));
    let mut f = edit(&kind, &o);
    f.set_text(FieldId::From, "50 Hz");
    assert_eq!(
        swept(&f, &o).expect("sweep").sweep,
        EssSpec::with_fades(Hz(50.0), Hz(20_000.0), Seconds(3.0))
    );
}

/// A sweep's gate: off by default, a length after the arrival in ms.
#[test]
fn a_sweep_is_gated_from_its_dialog() {
    let o = stream();
    let mut f = Form::sweep(Some(&o), 0, &names(&o), &outs(), &[], Some(Dbfs(-50.0)));
    f.set_sweep_outputs(&[0, 1]);
    assert_eq!(shown(&f, FieldId::Gate), "off");
    for (text, gate) in [
        ("off", None),
        ("OFF ", None),
        ("", None),
        ("5", Some(0.005)),
        ("5.5 ms", Some(0.0055)),
        ("1s", Some(1.0)),
    ] {
        f.set_text(FieldId::Gate, text);
        let c = swept(&f, &o).expect("sweep");
        assert_eq!(c.gate, gate.map(Seconds), "{text:?}");
        let e = edit(&MeasKind::Sweep { config: c.clone() }, &o);
        assert_eq!(swept(&e, &o), Ok(c), "{text:?}");
    }
    for (text, says) in [
        (
            "0",
            "gate: a length after the arrival, more than 0 ms (or off)",
        ),
        ("-5", "gate: "),
        ("soon", "gate: "),
        ("5 Hz", "gate: "),
    ] {
        f.set_text(FieldId::Gate, text);
        let e = swept(&f, &o).expect_err(text);
        assert!(e.starts_with(says), "{text:?}: {e}");
    }
    // And off again.
    let mut f = edit(&swept_with(|c| c.gate = Some(Seconds(0.005))), &o);
    f.set_text(FieldId::Gate, "off");
    assert_eq!(swept(&f, &o).expect("sweep").gate, None);
}

fn transfer(f: &Form, o: &OpenStream) -> Result<TransferConfig, String> {
    match sent(f, o)? {
        MeasKind::Transfer { config } => Ok(config),
        k => Err(format!("{k:?}")),
    }
}

/// A transfer's averaging, smoothing mode and fast-LF settle time are its dialog's, on the
/// defaults of `ac2 meas new tf`.
#[test]
fn a_transfer_dialog_sets_averaging_smoothing_mode_and_settle_time() {
    let o = stream();
    let mut f = Form::measurement(FormKind::Transfer, Some(&o), &[], &names(&o), &[]);
    assert_eq!(shown(&f, FieldId::Averaging), "FIFO 8 blocks");
    assert_eq!(shown(&f, FieldId::SmoothingMode), "magnitude and phase");
    assert_eq!(shown(&f, FieldId::FastLf), "1s");
    assert_eq!(
        transfer(&f, &o),
        Ok(TransferConfig::with_inputs(0, 1)),
        "the CLI's defaults"
    );
    focus(&mut f, FieldId::Averaging);
    f.cycle(2);
    assert_eq!(shown(&f, FieldId::Averaging), "FIFO 32 blocks");
    // Nothing is smoothed yet: no mode is stored.
    focus(&mut f, FieldId::SmoothingMode);
    f.cycle(1);
    assert_eq!(transfer(&f, &o).expect("tf").smoothing, None);
    focus(&mut f, FieldId::Smoothing);
    f.cycle(2);
    // The settle time counts with fast LF only.
    f.set_text(FieldId::FastLf, "0.5");
    assert_eq!(
        transfer(&f, &o).expect("tf").depth,
        DepthPolicy::EqualConfidence
    );
    focus(&mut f, FieldId::Depth);
    f.cycle(1);
    let c = transfer(&f, &o).expect("tf");
    assert_eq!(
        c,
        TransferConfig {
            averaging: TfAveraging::Fifo { blocks: 32 },
            smoothing: Some(Smoothing {
                fraction: SmoothingFraction::Sixth,
                mode: SmoothingMode::Magnitude,
            }),
            depth: DepthPolicy::FastLf {
                max_settle_s: Seconds(0.5),
            },
            ..TransferConfig::with_inputs(0, 1)
        }
    );
    let e = edit(&MeasKind::Transfer { config: c.clone() }, &o);
    assert_eq!(shown(&e, FieldId::SmoothingMode), "magnitude only");
    assert_eq!(shown(&e, FieldId::FastLf), "500ms");
    assert_eq!(transfer(&e, &o), Ok(c));
    for (text, says) in [
        ("0", "fast LF settle: a time of more than 0 s"),
        ("", "fast LF settle: "),
        ("-1", "fast LF settle: "),
        ("quick", "fast LF settle: "),
    ] {
        f.set_text(FieldId::FastLf, text);
        let e = transfer(&f, &o).expect_err(text);
        assert!(e.starts_with(says), "{text:?}: {e}");
    }
}

/// Averaging only a CLI sets is shown in its place; a time constant, after the blocks.
#[test]
fn a_transfers_own_averaging_is_shown() {
    let o = stream();
    let of = |averaging| MeasKind::Transfer {
        config: TransferConfig {
            averaging,
            ..TransferConfig::with_inputs(0, 1)
        },
    };
    let mut f = edit(&of(TfAveraging::Fifo { blocks: 11 }), &o);
    assert_eq!(shown(&f, FieldId::Averaging), "FIFO 11 blocks");
    focus(&mut f, FieldId::Averaging);
    f.cycle(-1);
    assert_eq!(shown(&f, FieldId::Averaging), "FIFO 8 blocks");
    let f = edit(&of(TfAveraging::Fifo { blocks: 1 }), &o);
    assert_eq!(stepped(&f, FieldId::Averaging)[0], "FIFO 1 block");
    let f = edit(
        &of(TfAveraging::Exponential {
            time_constant: Seconds(1.5),
        }),
        &o,
    );
    assert_eq!(shown(&f, FieldId::Averaging), "exp τ 1.5 s");
}

fn rta(f: &Form, o: &OpenStream) -> Result<RtaConfig, String> {
    match sent(f, o)? {
        MeasKind::Rta { config } => Ok(config),
        k => Err(format!("{k:?}")),
    }
}

/// An RTA's range and weighting are its dialog's, unweighted and 20 Hz to 20 kHz at first.
#[test]
fn an_rta_dialog_sets_range_and_weighting() {
    let o = stream();
    let mut f = Form::measurement(FormKind::Rta, Some(&o), &[], &names(&o), &[]);
    assert_eq!(shown(&f, FieldId::From), "20 Hz");
    assert_eq!(shown(&f, FieldId::To), "20 kHz");
    assert_eq!(shown(&f, FieldId::Weighting), "Z (flat)");
    assert_eq!(rta(&f, &o), Ok(RtaConfig::on_input(1, BandFraction::Third)));
    f.set_text(FieldId::From, "31.5");
    f.set_text(FieldId::To, "8k");
    focus(&mut f, FieldId::Weighting);
    f.cycle(1);
    let c = rta(&f, &o).expect("rta");
    assert_eq!(
        c,
        RtaConfig {
            f_lo: Hz(31.5),
            f_hi: Hz(8000.0),
            weighting: Weighting::A,
            ..RtaConfig::on_input(1, BandFraction::Third)
        }
    );
    let e = edit(&MeasKind::Rta { config: c.clone() }, &o);
    assert_eq!(shown(&e, FieldId::To), "8 kHz");
    assert_eq!(rta(&e, &o), Ok(c));
    for (from, to, says) in [
        ("200", "100", "the lowest band (From) must be below"),
        ("100", "100", "the lowest band (From) must be below"),
        (
            "30k",
            "40k",
            "the lowest band (From) must be below the rate's limit",
        ),
        ("0", "100", "from: "),
        ("", "100", "from: "),
        ("20", "high", "to: "),
    ] {
        f.set_text(FieldId::From, from);
        f.set_text(FieldId::To, to);
        let e = rta(&f, &o).expect_err(from);
        assert!(e.starts_with(says), "{from:?} {to:?}: {e}");
    }
}

/// The hints of the rows are one line.
#[test]
fn hints_are_short() {
    for h in [
        FAST_LF_HINT,
        TF_AVERAGING_HINT,
        SMOOTHING_MODE_HINT,
        SWEEP_GATE_HINT,
    ] {
        assert!(h.chars().count() <= 80, "{h}");
    }
}
