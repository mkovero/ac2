//! Math traces of two systems of known gain, polarity and delay, and of two known tones:
//! ratio, product, sum, difference and the averages, magnitude and phase, against complex
//! arithmetic on the paths.

use super::harness::R;
use super::truth_rig::{
    A_FRAMES, FS, Rig, SYSTEM_A, SYSTEM_B, now, number, pink, sine, two_systems,
    two_systems_in_noise,
};
use ac2_proto::model::{
    AverageMethod, BandFraction, DepthPolicy, MathConfig, MathDomain, MathExpr, MathOp,
    MathReference, MeasKind, Operand, RtaConfig, SpecAveraging, SpecLevel, SpecResolution,
    SpectrumConfig, TfAveraging, TraceOwner, TransferConfig, Window,
};
use ac2_proto::units::{MeasId, Seconds};
use ac2_proto::{Command, DelaySetArgs};
use ac2_scene::primitives::Viewport;
use ac2_scene::theme::Theme;
use ac2_ui::state::{PaneId, TransferView};
use std::f64::consts::TAU;
use std::time::Duration;

const SIZE: Viewport = Viewport::new(1600.0, 900.0);
/// The second system arrives 0.25 ms after the first.
const LATER_FRAMES: u32 = 12;

type C = (f64, f64);

fn polar(mag: f64, rad: f64) -> C {
    (mag * rad.cos(), mag * rad.sin())
}

fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

fn db(x: f64) -> f64 {
    20.0 * x.log10()
}

fn binary(a: MeasId, op: MathOp, b: MeasId) -> MathExpr {
    MathExpr::Binary {
        a: Operand::Meas { meas: a },
        op,
        b: Operand::Meas { meas: b },
    }
}

fn average(a: MeasId, b: MeasId, method: AverageMethod) -> MathExpr {
    MathExpr::Average {
        of: [a, b].map(|meas| Operand::Meas { meas }).to_vec(),
        method,
    }
}

/// `expr` made as a math trace and shown on a pane of its own.
fn math(
    rig: &mut Rig,
    name: &str,
    (owner, domain): (MeasId, MathDomain),
    expr: MathExpr,
    reference: Option<f64>,
) -> R<PaneId> {
    let mut config = MathConfig::of(TraceOwner::Meas { meas: owner }, domain, expr);
    if let Some(s) = reference {
        config.reference = MathReference::Fixed { delay: Seconds(s) };
    }
    let id = rig.measure(name, MeasKind::Math { config }, true)?;
    Ok(rig.show(id))
}

/// Every sum, difference and average keeps the arrival of each system: 0.8 at once and
/// −0.4 a quarter of a millisecond later, phase against the delay the trace refers it to.
#[test]
fn slow_transfer_math_is_the_complex_arithmetic_of_the_paths() -> R {
    let mut rig = two_systems(LATER_FRAMES)?;
    let _lease = rig.cli.lease(pink())?;
    let a = rig.transfer("A", 1, A_FRAMES)?;
    let b = rig.transfer("B", 2, A_FRAMES + LATER_FRAMES)?;
    rig.wait(Duration::from_millis(3000));
    let on = (a, MathDomain::Transfer);
    let tau = f64::from(A_FRAMES) / FS;
    let later = f64::from(LATER_FRAMES) / FS;
    // The value of each at `w` rad/s, from A and B as they arrive after A's delay.
    type Law = Box<dyn Fn(f64) -> C>;
    let sum = move |w: f64, sign: f64, k: f64| {
        let (re, im) = polar(SYSTEM_B * sign, -w * later);
        (k * (SYSTEM_A + re), k * im)
    };
    let cases: Vec<(&str, MathExpr, Option<f64>, Law)> = vec![
        (
            "ratio",
            binary(a, MathOp::Divide, b),
            None,
            // 1/B leads by what B lags.
            Box::new(move |w| polar(SYSTEM_A / SYSTEM_B, w * later)),
        ),
        (
            "product",
            binary(a, MathOp::Multiply, b),
            None,
            // Against both delays together, only the polarity is left.
            Box::new(|_| (SYSTEM_A * SYSTEM_B, 0.0)),
        ),
        (
            "sum",
            binary(a, MathOp::Add, b),
            None,
            Box::new(move |w| sum(w, 1.0, 1.0)),
        ),
        (
            "difference",
            binary(a, MathOp::Subtract, b),
            None,
            Box::new(move |w| sum(w, -1.0, 1.0)),
        ),
        (
            "sum, later",
            binary(a, MathOp::Add, b),
            // Referred to half a millisecond after A: everything leads by that.
            Some(tau + 0.0005),
            Box::new(move |w| mul(sum(w, 1.0, 1.0), polar(1.0, w * 0.0005))),
        ),
        (
            "vector average",
            average(a, b, AverageMethod::Complex),
            None,
            Box::new(move |w| sum(w, 1.0, 0.5)),
        ),
        (
            "power average",
            average(a, b, AverageMethod::Power),
            None,
            // The RMS of the two magnitudes, at the phase of the vector average.
            Box::new(move |w| {
                let (re, im) = sum(w, 1.0, 0.5);
                let rms = ((SYSTEM_A.powi(2) + SYSTEM_B.powi(2)) / 2.0).sqrt();
                let k = rms / re.hypot(im);
                (re * k, im * k)
            }),
        ),
    ];
    for (name, expr, reference, law) in cases {
        let pane = math(&mut rig, name, on, expr, reference)?;
        rig.wait(Duration::from_millis(1200));
        for hz in [250.0, 1000.0, 1700.0, 4000.0, 9000.0] {
            rig.d.st.view.cursor_hz = Some(hz);
            for view in [TransferView::Magnitude, TransferView::Phase] {
                let v = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
                v.modes.transfer = view;
                let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
                let c = s.cursor.ok_or("no cursor")?;
                let row = c.rows.iter().find(|r| r.name == name);
                let row = row.ok_or_else(|| format!("no {name} in {:?}", c.rows))?;
                let (re, im) = law(TAU * c.freq_hz);
                if view == TransferView::Magnitude {
                    let is = number(&row.magnitude).ok_or("no level")?;
                    let want = db(re.hypot(im));
                    let text = &row.magnitude;
                    assert!(
                        (is - want).abs() <= 0.1,
                        "{name} at {hz} Hz reads {text}, it is {want:.2}"
                    );
                } else {
                    let is = number(&row.phase).ok_or("no phase")?;
                    let want = im.atan2(re).to_degrees();
                    let off = (is - want + 180.0).rem_euclid(360.0) - 180.0;
                    assert!(
                        off.abs() <= 1.0,
                        "{name} at {hz} Hz reads {}, it is {want:.1}",
                        row.phase
                    );
                }
            }
        }
    }
    Ok(())
}

/// A coherence-weighted average counts each system by γ²/(1 − γ²), which is its signal over
/// its noise. With the same noise on both inputs that is as the square of the gains, 4 to 1
/// here, at every frequency.
#[test]
fn slow_a_coherence_weighted_average_counts_each_system_by_its_signal_over_noise() -> R {
    // Enough noise for both weights to stay under the cap at γ² = 0.999, little enough for
    // the coherence to be read well.
    const NOISE_RMS: f32 = 0.008;
    let mut rig = two_systems_in_noise(LATER_FRAMES, NOISE_RMS)?;
    let _lease = rig.cli.lease(pink())?;
    let mut systems = Vec::new();
    for (name, input, frames) in [("A", 1, A_FRAMES), ("B", 2, A_FRAMES + LATER_FRAMES)] {
        // Long: a weight is only as steady as the coherence it is worked out from.
        let config = TransferConfig {
            averaging: TfAveraging::Fifo { blocks: 128 },
            depth: DepthPolicy::FastLf {
                max_settle_s: Seconds(1.0),
            },
            ..TransferConfig::with_inputs(0, input)
        };
        let meas = rig.measure(name, MeasKind::Transfer { config }, true)?;
        rig.cli.call(Command::DelaySet(DelaySetArgs {
            meas,
            delay: Seconds(f64::from(frames) / FS),
        }))?;
        systems.push(meas);
    }
    rig.wait(Duration::from_millis(12_000));
    let (a, b) = (systems[0], systems[1]);
    let expr = average(a, b, AverageMethod::CoherenceWeighted);
    let pane = math(&mut rig, "weighted", (a, MathDomain::Transfer), expr, None)?;
    let later = f64::from(LATER_FRAMES) / FS;
    let (wa, wb) = (SYSTEM_A.powi(2), SYSTEM_B.powi(2));
    for hz in [1000.0, 1700.0, 2500.0, 4000.0, 6000.0, 9000.0] {
        rig.d.st.view.cursor_hz = Some(hz);
        // The noise moves each reading: the mean of many.
        let (mut sum, mut n, mut want) = (0.0, 0.0, 0.0);
        for _ in 0..6 {
            rig.wait(Duration::from_millis(400));
            let s = ac2_ui::scenes::transfer(&rig.d.st, pane, &Theme::dark(), SIZE, now());
            let c = s.cursor.ok_or("no cursor")?;
            let row = c
                .rows
                .iter()
                .find(|r| r.name == "weighted")
                .ok_or("no row")?;
            let (re, im) = polar(SYSTEM_B * wb, -TAU * c.freq_hz * later);
            want = db((SYSTEM_A * wa + re).hypot(im) / (wa + wb));
            sum += number(&row.magnitude).ok_or("no level")?;
            n += 1.0;
        }
        let is = sum / n;
        // An average that counts both alike is 1.6 to 8.9 dB lower at these.
        assert!(
            (is - want).abs() <= 0.5,
            "weighted at {hz} Hz reads {is:.2}, it is {want:.2}"
        );
    }
    Ok(())
}

/// Levels add as powers: a tone at −20 dBFS through 0.8 and through 0.4 is −20.97 together,
/// 6.02 dB apart and −23.98 on average, in the spectrum and in its RTA band alike.
#[test]
fn slow_level_math_is_power_arithmetic() -> R {
    const N: u32 = 8192;
    let mut rig = two_systems(LATER_FRAMES)?;
    let hz = 171.0 * FS / f64::from(N);
    let _lease = rig.cli.lease(sine(hz, -20.0))?;
    let spectrum = |input| MeasKind::Spectrum {
        config: SpectrumConfig {
            input,
            resolution: SpecResolution::Fixed { fft_len: N },
            window: Window::Hann,
            averaging: SpecAveraging::Fifo { frames: 4 },
            smoothing: None,
            level: SpecLevel::Tone,
            display: Default::default(),
        },
    };
    let rta = |input| {
        let mut config = RtaConfig::on_input(input, BandFraction::Third);
        config.averaging = SpecAveraging::Fifo { frames: 30 };
        MeasKind::Rta { config }
    };
    let (pa, pb) = (SYSTEM_A.powi(2), SYSTEM_B.powi(2));
    let level = |p: f64| -20.0 + 10.0 * p.log10();
    for (domain, kind) in [
        (MathDomain::Spectrum, &spectrum as &dyn Fn(u16) -> MeasKind),
        (MathDomain::Rta, &rta),
    ] {
        let a = rig.measure(&format!("A {domain:?}"), kind(1), true)?;
        let b = rig.measure(&format!("B {domain:?}"), kind(2), true)?;
        rig.wait(Duration::from_millis(1500));
        for (name, expr, want) in [
            ("sum", binary(a, MathOp::Add, b), level(pa + pb)),
            (
                "difference",
                binary(a, MathOp::Subtract, b),
                level(pa) - level(pb),
            ),
            (
                "average",
                average(a, b, AverageMethod::Power),
                level((pa + pb) / 2.0),
            ),
        ] {
            let name = format!("{name} {domain:?}");
            let pane = math(&mut rig, &name, (a, domain), expr, None)?;
            rig.wait(Duration::from_millis(1200));
            rig.d.st.view.cursor_hz = Some(hz);
            let s = ac2_ui::scenes::spectrum(&rig.d.st, pane, &Theme::dark(), SIZE, now());
            let rows = s.cursor.ok_or("no cursor")?.rows;
            let row = rows.iter().find(|r| r.0 == name);
            let text = &row.ok_or_else(|| format!("no {name} in {rows:?}"))?.1;
            let is = number(text).ok_or("no level")?;
            assert!(
                (is - want).abs() <= 0.1,
                "{name} reads {text}, it is {want:.2}"
            );
        }
    }
    Ok(())
}
