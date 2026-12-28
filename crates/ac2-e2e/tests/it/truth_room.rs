//! The room parameters of a sweep through a known room: a direct sound and a tail that falls
//! 60 dB in a stated time. What the table must read is worked out from the room's impulse
//! response as ISO 3382-1 defines each parameter.

use super::harness::R;
use super::truth_rig::{FS, Rig, cable, now, number};
use ac2_audio::fake::{FakePath, FakeReverb};
use ac2_proto::model::{EssSpec, LfHarmonics, Resolution, SweepConfig};
use ac2_proto::units::{Dbfs, Hz, Seconds};
use ac2_scene::primitives::Viewport;
use ac2_scene::room::Param;
use ac2_scene::theme::Theme;
use ac2_scene::view::SweepMode;
use ac2_ui::scenes::SweepPane;

/// The fake room's impulse response: the direct sound at once and `r`'s tail of it, the
/// Schroeder reverberator the fake device states (eight feedback combs in parallel, four
/// all-passes of 0.5 in series; lengths at 44.1 kHz).
fn impulse_response(r: FakeReverb) -> Vec<f64> {
    let len = |d: f64| (d * FS / 44_100.0).round() as usize;
    let n = (1.5 * f64::from(r.t60_s) * FS) as usize;
    let mut tail = vec![0.0; n];
    for d in [
        1116.0, 1188.0, 1277.0, 1356.0, 1422.0, 1491.0, 1557.0, 1617.0,
    ] {
        let d = len(d);
        // 60 dB in t60: one echo every `d` samples, each this much less.
        let g = 10f64.powf(-3.0 * d as f64 / (f64::from(r.t60_s) * FS));
        for (k, i) in (d..n).step_by(d).enumerate() {
            tail[i] += g.powi(k as i32) * f64::from(r.level) / 8.0;
        }
    }
    for d in [556.0, 441.0, 341.0, 225.0].map(len) {
        // y[i] = −0.5·x[i] + x[i−d] + 0.5·y[i−d].
        let mut y = vec![0.0; n];
        for i in 0..n {
            let (x0, y0) = if i >= d {
                (tail[i - d], y[i - d])
            } else {
                (0.0, 0.0)
            };
            y[i] = -0.5 * tail[i] + x0 + 0.5 * y0;
        }
        tail = y;
    }
    tail[0] += 1.0;
    tail
}

/// Time to fall 60 dB at the slope of the least-squares line through the decay curve between
/// `top` and `bottom` dB (ISO 3382-1, 5.3.3).
fn decay_time(curve: &[f64], top: f64, bottom: f64) -> f64 {
    let pts: Vec<(f64, f64)> = curve
        .iter()
        .enumerate()
        .map(|(i, l)| (i as f64 / FS, *l))
        .filter(|p| p.1 <= top && p.1 >= bottom)
        .collect();
    let n = pts.len() as f64;
    let (st, sl) = pts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
    let (mt, ml) = (st / n, sl / n);
    let (num, den) = pts.iter().fold((0.0, 0.0), |a, p| {
        (a.0 + (p.0 - mt) * (p.1 - ml), a.1 + (p.0 - mt).powi(2))
    });
    -60.0 * den / num
}

/// The parameters of `ir`, whose direct sound is its first sample.
fn iso_3382(ir: &[f64]) -> impl Fn(Param) -> f64 {
    let mut left: Vec<f64> = ir.iter().map(|v| v * v).collect();
    // Schroeder: the energy still to come at each instant.
    for i in (0..left.len() - 1).rev() {
        left[i] += left[i + 1];
    }
    let total = left[0];
    let curve: Vec<f64> = left.iter().map(|e| 10.0 * (e / total).log10()).collect();
    move |p| {
        let after = |ms: f64| left[(ms * 1e-3 * FS) as usize];
        let clarity = |ms: f64| 10.0 * ((total - after(ms)) / after(ms)).log10();
        match p {
            Param::Edt => decay_time(&curve, 0.0, -10.0),
            Param::T20 => decay_time(&curve, -5.0, -25.0),
            Param::T30 => decay_time(&curve, -5.0, -35.0),
            Param::C50 => clarity(50.0),
            Param::C80 => clarity(80.0),
            Param::D50 => 100.0 * (total - after(50.0)) / total,
            Param::Range => f64::NAN,
        }
    }
}

/// Broadband: 2 % on a decay time, 0.2 dB on a clarity, one in a hundred on the definition.
/// `edt`: whether the early decay is one that can be read.
fn room_reads(room: FakeReverb, edt: bool) -> R {
    let mut rig = Rig::new(
        2,
        vec![
            cable(0, 1.0),
            FakePath {
                reverb: Some(room),
                ..cable(1, 0.25)
            },
        ],
        1e-6,
    )?;
    let (pane, _) = rig.sweep(SweepConfig {
        reference_input: 0,
        measurement_inputs: vec![1],
        crosstalk_inputs: Vec::new(),
        outputs: vec![0],
        levels: vec![Dbfs(-20.0)],
        sweep: EssSpec::with_fades(Hz(40.0), Hz(20_000.0), Seconds(2.0)),
        repeats: 1,
        gate: None,
        tail: Some(Seconds(2.0)),
        lf_harmonics: LfHarmonics::Standard,
        resolution: Resolution::FortyEighth,
    })?;
    let view = rig.d.st.layout.view_mut(pane).ok_or("no pane")?;
    view.modes.sweep = SweepMode::Room;
    let size = Viewport::new(1600.0, 900.0);
    let s = ac2_ui::scenes::sweep(&rig.d.st, pane, &Theme::dark(), size, now());
    let SweepPane::Room(s) = s else {
        return Err("not the room view".into());
    };
    let t = s.table.as_ref().ok_or("no table")?;
    let ir = impulse_response(room);
    let is = iso_3382(&ir);
    assert_eq!(t.bands.last().map(String::as_str), Some("All"));
    for p in [
        Param::Edt,
        Param::T20,
        Param::T30,
        Param::C50,
        Param::C80,
        Param::D50,
    ] {
        let row = t.rows.iter().find(|r| r.param == p && !r.spread);
        let cell = row.and_then(|r| r.cells.last()).ok_or("no cell")?;
        let want = is(p);
        if p == Param::Edt && !edt {
            assert!(cell.refused.is_some(), "{}: {}", p.name(), cell.text);
            continue;
        }
        let shown = number(&cell.text).ok_or_else(|| format!("{}: {}", p.name(), cell.text))?;
        let off = match p {
            Param::Edt | Param::T20 | Param::T30 => (shown - want).abs() / want / 0.02,
            Param::C50 | Param::C80 => (shown - want).abs() / 0.2,
            _ => (shown - want).abs() / 1.0,
        };
        assert!(off <= 1.0, "{} reads {}, is {want:.3}", p.name(), cell.text);
    }
    Ok(())
}

#[test]
fn slow_a_lively_room_reads_its_parameters() -> R {
    room_reads(
        FakeReverb {
            t60_s: 0.8,
            level: 2.0,
        },
        true,
    )
}

/// The direct sound stands more than 10 dB over the tail: the first 10 dB fall at one
/// instant, which is no decay, and no early decay time is given.
#[test]
fn slow_a_dry_room_reads_its_parameters() -> R {
    room_reads(
        FakeReverb {
            t60_s: 0.5,
            level: 0.5,
        },
        false,
    )
}
