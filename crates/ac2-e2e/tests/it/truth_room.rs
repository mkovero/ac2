//! The room parameters of a sweep through a known room, per octave band and broadband: a direct sound and a tail that falls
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
use std::f64::consts::TAU;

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

type C = (f64, f64);

fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

/// Points of the transforms: 2.7 s, twice the rooms' tails.
const N: usize = 1 << 17;

/// The discrete Fourier transform of `x`, a power of two long; `sign` −1 forwards, 1 back
/// (not divided by the length).
fn transform(x: &[C], sign: f64) -> Vec<C> {
    let n = x.len();
    if n == 1 {
        return x.to_vec();
    }
    let half = |from: usize| -> Vec<C> { x.iter().skip(from).step_by(2).copied().collect() };
    let (even, odd) = (transform(&half(0), sign), transform(&half(1), sign));
    let mut out = vec![(0.0, 0.0); n];
    for k in 0..n / 2 {
        let (s, c) = (sign * TAU * k as f64 / n as f64).sin_cos();
        let o = mul((c, s), odd[k]);
        out[k] = (even[k].0 + o.0, even[k].1 + o.1);
        out[k + n / 2] = (even[k].0 - o.0, even[k].1 - o.1);
    }
    out
}

fn spectrum(x: &[f64]) -> Vec<C> {
    let mut x: Vec<C> = x.iter().map(|v| (*v, 0.0)).collect();
    x.resize(N, (0.0, 0.0));
    transform(&x, -1.0)
}

/// The octave band around `mid` Hz (IEC 61260-1: edges half an octave of 10^0.3 away) at
/// `f` Hz: a third-order Butterworth low-pass moved onto the band.
fn octave_band(mid: f64, f: f64) -> C {
    let edge = 10f64.powf(0.15);
    // The low-pass's frequency, 1 at the band's edges.
    let w = (f / mid - mid / f) / (edge - 1.0 / edge);
    // 1 / ((s + 1)(s² + s + 1)) at s = jw.
    let (re, im) = mul((1.0, w), (1.0 - w * w, w));
    let d = re * re + im * im;
    (re / d, -im / d)
}

/// The band's answer to the sound `x` (a spectrum), run backwards: what the filter adds of
/// its own comes before each arrival, not after it (Jacobsen and Rindel).
fn backwards(x: &[C], mid: f64) -> Vec<f64> {
    let mut y = vec![(0.0, 0.0); N];
    for k in 1..N / 2 {
        let (re, im) = octave_band(mid, k as f64 * FS / N as f64);
        y[k] = mul(x[k], (re, -im));
        y[N - k] = (y[k].0, -y[k].1);
    }
    let y = transform(&y, 1.0);
    y.iter().map(|v| v.0).collect()
}

/// The energy of `x` (a spectrum) in the band around `mid`.
fn band_energy(x: &[C], mid: f64) -> f64 {
    (1..N / 2)
        .map(|k| {
            let (re, im) = octave_band(mid, k as f64 * FS / N as f64);
            (x[k].0.powi(2) + x[k].1.powi(2)) * (re * re + im * im)
        })
        .sum()
}

/// The parameters of `ir`, whose direct sound is its first sample: of the octave band around
/// `band` Hz, or of all of it.
fn iso_3382(ir: &[f64], band: Option<f64>) -> impl Fn(Param) -> f64 {
    let heard = band.map_or_else(
        || ir.to_vec(),
        |mid| {
            // What comes out before the direct sound (at the end of the circle) is of the
            // direct sound and the first of the tail: heard as the response begins.
            let mut y = backwards(&spectrum(ir), mid);
            let before: f64 = y.split_off(N / 2).iter().map(|v| v * v).sum();
            y[0] = (y[0] * y[0] + before).sqrt();
            y
        },
    );
    let mut left: Vec<f64> = heard.iter().map(|v| v * v).collect();
    // Schroeder: the energy still to come at each instant.
    for i in (0..left.len() - 1).rev() {
        left[i] += left[i + 1];
    }
    let curve: Vec<f64> = left.iter().map(|e| 10.0 * (e / left[0]).log10()).collect();
    // Early and late are parted before the filter (ISO 3382-1, 5.3.4), which would smear
    // one into the other.
    let parted = [50.0, 80.0].map(|ms| {
        let at = (ms * 1e-3 * FS) as usize;
        let energy = |x: &[f64]| match band {
            Some(mid) => band_energy(&spectrum(x), mid),
            None => x.iter().map(|v| v * v).sum::<f64>(),
        };
        let mut late = ir.to_vec();
        late[..at].fill(0.0);
        (energy(&ir[..at]), energy(&late))
    });
    move |p| {
        let clarity = |(early, late): (f64, f64)| 10.0 * (early / late).log10();
        match p {
            Param::Edt => decay_time(&curve, 0.0, -10.0),
            Param::T20 => decay_time(&curve, -5.0, -25.0),
            Param::T30 => decay_time(&curve, -5.0, -35.0),
            Param::C50 => clarity(parted[0]),
            Param::C80 => clarity(parted[1]),
            Param::D50 => 100.0 * parted[0].0 / (parted[0].0 + parted[0].1),
            Param::Range => f64::NAN,
        }
    }
}

/// How far a band's clarity may be off. The early part begins at the first sample within
/// 20 dB of the direct sound's peak. A sound without anything over 20 kHz swings a few
/// samples before that too, and losing those moves the direct sound's level in a band by some
/// tenths of a dB (worked out for an ideal 20 kHz limit: 0.37 up at 63 Hz, 0.36 down at 8 kHz).
const BAND_CLARITY_DB: f64 = 0.6;
/// The same on the definition, in parts of a hundred.
const BAND_DEFINITION_PCT: f64 = 2.5;

/// Every octave band and broadband: 2 % on a decay time; broadband 0.2 dB on a clarity and
/// one in a hundred on the definition.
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
    // The octave bands inside the sweep, then all of it.
    let names = [
        "63", "125", "250", "500", "1000", "2000", "4000", "8000", "All",
    ];
    assert_eq!(t.bands, names);
    for (i, name) in names.iter().enumerate() {
        let mid = (*name != "All").then(|| 1000.0 * 10f64.powf(0.3 * (i as f64 - 4.0)));
        let is = iso_3382(&ir, mid);
        for p in [
            Param::Edt,
            Param::T20,
            Param::T30,
            Param::C50,
            Param::C80,
            Param::D50,
        ] {
            let row = t.rows.iter().find(|r| r.param == p && !r.spread);
            let cell = row.and_then(|r| r.cells.get(i)).ok_or("no cell")?;
            let what = format!("{} at {name}", p.name());
            if p == Param::Edt && !edt {
                assert!(cell.refused.is_some(), "{what}: {}", cell.text);
                continue;
            }
            let want = is(p);
            let shown = number(&cell.text).ok_or_else(|| format!("{what}: {}", cell.text))?;
            let within = match p {
                Param::Edt | Param::T20 | Param::T30 => 0.02 * want,
                Param::C50 | Param::C80 if mid.is_none() => 0.2,
                Param::C50 | Param::C80 => BAND_CLARITY_DB,
                _ if mid.is_none() => 1.0,
                _ => BAND_DEFINITION_PCT,
            };
            assert!(
                (shown - want).abs() <= within,
                "{what} reads {}, is {want:.3}",
                cell.text
            );
        }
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
