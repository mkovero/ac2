//! The math job against analytic expectations: power and complex means of operands with
//! known responses, a ratio and a sum of live and stored operands, operands left out and
//! why, and the per-operand delay reference.

use ac2_proto::frame::{
    Frame, FrameStamp, OperandStatus, ProtectionFlags, TfFrame, TfMeta, ValidityMask,
};
use ac2_proto::grid::GridDef;
use ac2_proto::model::{
    AverageMethod, MathConfig, MathDomain, MathExpr, MathOp, MathReference, Operand, PhaseBasis,
};
use ac2_proto::units::{
    DaemonIncarnation, MeasId, Rev, SampleIndex, Seconds, StreamEpoch, TraceId, WallNs,
};

use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::jobs::{Live, Probe};

mod centre;
mod column_hz;
mod stale;

const EPOCH: StreamEpoch = StreamEpoch(3);

fn grid() -> GridDef {
    GridDef::Log {
        ppo: 12,
        k_min: -60,
        k_max: 59,
    }
}

/// A live operand's result: flat `db`, a path arriving `arrival` s late measured with
/// `inserted` s of delay (stored phase −360·f·(arrival − inserted)), γ² = 0.9.
fn member(meas: u32, db: f32, arrival: f64, inserted: f64, prot: ProtectionFlags) -> Answer {
    let g = grid();
    let f = g.centres();
    let phase = f
        .iter()
        .map(|f| ac2_core::phase_turns::wrap_deg(-360.0 * f * (arrival - inserted)) as f32)
        .collect();
    let frame = Frame {
        stamp: FrameStamp {
            seq: 0,
            audio_sample: SampleIndex(48_000),
            stream_epoch: EPOCH,
            daemon_incarnation: DaemonIncarnation(1),
            config_rev: Rev(1),
            config_applied_at: SampleIndex(0),
            capture_wall_ns: WallNs(0),
            grid_id: Some(g.id()),
            protection: prot,
        },
        data: FrameData::Tf(TfFrame {
            phase_turns: None,
            range: None,
            group_delay: None,
            meas: MeasId(meas),
            meta: TfMeta {
                coherence: None,
                peaks: None,
                delay: Seconds(inserted),
                nudged: Seconds(0.0),
                smoothing: None,
                mic_curve: false,
                mic_range: None,
                math: None,
                unresolved: None,
                bins: None,
                settling: None,
                filled: 1.0,
                stale: Vec::new(),
            },
            mag: vec![db; f.len()],
            phase,
            coh: vec![0.9; f.len()],
            validity: vec![ValidityMask::NONE; f.len()],
            align: None,
        }),
    };
    Answer::Result(Box::new(Live {
        frame,
        column_hz: None,
        fresh: None,
    }))
}

fn flat(meas: u32, db: f32) -> Answer {
    member(meas, db, 0.0, 0.0, ProtectionFlags::NONE)
}

/// A stored operand: flat `db`, phase 0, measured with `delay`, in `time_base`.
fn stored(db: f32, delay: f64, time_base: Option<StreamEpoch>) -> Answer {
    let n = grid().centres().len();
    Answer::Stored(Arc::new(Held {
        weighting: None,
        columns: Columns {
            mag_db: vec![db; n],
            phase_deg: Some(vec![0.0; n]),
            coherence: Some(vec![0.5; n]),
        },
        delay,
        time_base,
        scale: None,
        level: None,
        level_difference: false,
        mic_curve: false,
        stale: Vec::new(),
    }))
}

fn meas(m: u32) -> Operand {
    Operand::Meas { meas: MeasId(m) }
}

fn avg(members: &[u32], method: AverageMethod) -> MathConfig {
    MathConfig::of(
        ac2_proto::model::TraceOwner::Imported,
        MathDomain::Transfer,
        MathExpr::Average {
            of: members.iter().map(|m| meas(*m)).collect(),
            method,
        },
    )
}

fn binary(a: Operand, op: MathOp, b: Operand) -> MathConfig {
    MathConfig::of(
        ac2_proto::model::TraceOwner::Imported,
        MathDomain::Transfer,
        MathExpr::Binary { a, op, b },
    )
}

fn run(c: &MathConfig, seen: &[Option<f64>], answers: &[Answer]) -> TfFrame {
    let g = grid();
    match combine(MeasId(9), c, &g, &g.centres(), EPOCH, seen, answers) {
        FrameData::Tf(f) => f,
        other => panic!("{other:?}"),
    }
}

fn statuses(f: &TfFrame) -> Vec<OperandStatus> {
    f.meta
        .math
        .as_ref()
        .map(|a| a.operands.iter().map(|m| m.status).collect())
        .unwrap_or_default()
}

/// +3 dB and −3 dB operands average by power to 10·log10((10^0.3 + 10^−0.3)/2) ≈ 0.96 dB;
/// an operand with NO SIGNAL and a stopped one are left out and said to be.
#[test]
fn power_average_leaves_out_refused_and_stopped_operands() {
    let c = avg(&[1, 2, 3, 4], AverageMethod::Power);
    let answers = [
        flat(1, 3.0),
        flat(2, -3.0),
        member(3, 40.0, 0.0, 0.0, ProtectionFlags::NO_SIGNAL),
        Answer::Stopped,
    ];
    let f = run(&c, &[None; 4], &answers);
    let want = 10.0 * ((10f64.powf(0.3) + 10f64.powf(-0.3)) / 2.0).log10();
    assert!(
        f.mag.iter().all(|m| (f64::from(*m) - want).abs() < 1e-5),
        "{:?}",
        &f.mag[..3]
    );
    assert!(f.validity.iter().all(|v| *v == ValidityMask::NONE));
    assert!(f.coh.iter().all(|c| (c - 0.9).abs() < 1e-6));
    assert_eq!(
        statuses(&f),
        vec![
            OperandStatus::Included,
            OperandStatus::Included,
            OperandStatus::Refused {
                protection: ProtectionFlags::NO_SIGNAL
            },
            OperandStatus::Stopped,
        ]
    );
    let m = f.meta.math.as_ref().expect("math metadata");
    assert_eq!(m.included(), 2);
    assert_eq!(m.phase, PhaseBasis::SharedTimeBase);
}

/// A live operand's result with its averages `filled` that full.
fn filled(a: Answer, filled: f32) -> Answer {
    let Answer::Result(mut f) = a else {
        panic!("live operand");
    };
    let FrameData::Tf(t) = &mut f.frame.data else {
        panic!("transfer");
    };
    t.meta.filled = filled;
    Answer::Result(f)
}

/// The result is as full as its least full included live operand: a refused operand does
/// not hold it back, a stored operand counts as full, and with nothing included it is 0.
#[test]
fn filled_is_the_least_of_the_included_live_operands() {
    let c = avg(&[1, 2, 3], AverageMethod::Power);
    let answers = [
        filled(flat(1, 0.0), 0.9),
        filled(flat(2, 0.0), 0.4),
        filled(member(3, 0.0, 0.0, 0.0, ProtectionFlags::NO_SIGNAL), 0.1),
    ];
    assert_eq!(run(&c, &[None; 3], &answers).meta.filled, 0.4);

    let ratio = binary(
        meas(1),
        MathOp::Divide,
        Operand::Trace { trace: TraceId(4) },
    );
    let live = [
        filled(member(1, 0.0, 0.0, 0.0, ProtectionFlags::NONE), 0.3),
        stored(0.0, 0.0, Some(EPOCH)),
    ];
    assert_eq!(run(&ratio, &[None; 2], &live).meta.filled, 0.3);
    let full = [flat(1, 0.0), stored(0.0, 0.0, Some(EPOCH))];
    assert_eq!(run(&ratio, &[None; 2], &full).meta.filled, 1.0);
    let traces = binary(
        Operand::Trace { trace: TraceId(4) },
        MathOp::Divide,
        Operand::Trace { trace: TraceId(5) },
    );
    let stored_only = [stored(1.0, 0.0, Some(EPOCH)), stored(0.0, 0.0, Some(EPOCH))];
    assert_eq!(run(&traces, &[None; 2], &stored_only).meta.filled, 1.0);
    let none = [Answer::Stopped, Answer::Stopped];
    assert_eq!(run(&ratio, &[None; 2], &none).meta.filled, 0.0);
}

fn bins(a: Answer, ranges: &[(f64, f64, f64)]) -> Answer {
    let Answer::Result(mut f) = a else {
        panic!("live operand");
    };
    let FrameData::Tf(t) = &mut f.frame.data else {
        panic!("transfer");
    };
    t.meta.unresolved = Some(
        ranges
            .iter()
            .map(|&(lo, hi, bin)| ac2_proto::model::BinRange {
                lo_hz: ac2_proto::units::Hz(lo),
                hi_hz: ac2_proto::units::Hz(hi),
                bin_hz: ac2_proto::units::Hz(bin),
            })
            .collect(),
    );
    Answer::Result(f)
}

fn spans(f: &TfFrame) -> Option<Vec<(f64, f64, f64)>> {
    f.meta.unresolved.as_ref().map(|r| {
        r.iter()
            .map(|b| (b.lo_hz.0, b.hi_hz.0, b.bin_hz.0))
            .collect()
    })
}

/// Live operands' ranges carry into the result, each piece at the coarsest width covering
/// it; with a stored operand included the ranges are not known.
#[test]
fn unresolved_ranges_take_the_coarsest_bins() {
    let c = avg(&[1, 2], AverageMethod::Power);
    let same = [
        bins(flat(1, 0.0), &[(7.8, 68.0, 1.0)]),
        bins(flat(2, 0.0), &[(7.8, 68.0, 1.0)]),
    ];
    assert_eq!(
        spans(&run(&c, &[None; 2], &same)),
        Some(vec![(7.8, 68.0, 1.0)])
    );
    // A long-LF operand (0.25 Hz bins below 17 Hz) with a standard one: where both cover,
    // the standard one's 1 Hz bins limit the result; an operand's own range elsewhere keeps
    // its width.
    let mixed = [
        bins(flat(1, 0.0), &[(7.8, 17.0, 0.25), (203.0, 406.0, 2.9)]),
        bins(flat(2, 0.0), &[(7.8, 68.0, 1.0)]),
    ];
    assert_eq!(
        spans(&run(&c, &[None; 2], &mixed)),
        Some(vec![(7.8, 68.0, 1.0), (203.0, 406.0, 2.9)])
    );
    let overlap = [
        bins(flat(1, 0.0), &[(7.8, 100.0, 0.5)]),
        bins(flat(2, 0.0), &[(50.0, 68.0, 1.0)]),
    ];
    assert_eq!(
        spans(&run(&c, &[None; 2], &overlap)),
        Some(vec![
            (7.8, 50.0, 0.5),
            (50.0, 68.0, 1.0),
            (68.0, 100.0, 0.5)
        ])
    );
    let ratio = binary(
        meas(1),
        MathOp::Divide,
        Operand::Trace { trace: TraceId(4) },
    );
    let with_stored = [
        bins(flat(1, 0.0), &[(7.8, 68.0, 1.0)]),
        stored(0.0, 0.0, Some(EPOCH)),
    ];
    assert_eq!(spans(&run(&ratio, &[None; 2], &with_stored)), None);
}

/// A weak reference only holds an operand's averaging: it stays in.
#[test]
fn weak_reference_does_not_refuse() {
    let c = avg(&[1, 2], AverageMethod::Power);
    let answers = [
        flat(1, 0.0),
        member(2, 0.0, 0.0, 0.0, ProtectionFlags::WEAK_REFERENCE),
    ];
    let f = run(&c, &[None; 2], &answers);
    assert_eq!(statuses(&f), vec![OperandStatus::Included; 2]);
}

/// One usable operand is not an average: no value anywhere, every column says why.
#[test]
fn fewer_than_two_operands_refuse() {
    let c = avg(&[1, 2, 3], AverageMethod::Power);
    let answers = [flat(1, 0.0), Answer::NoResult, Answer::Stopped];
    let f = run(&c, &[None; 3], &answers);
    assert!(f.mag.iter().all(|m| m.is_nan()));
    assert!(f.validity.iter().all(|v| *v == ValidityMask::FEW_OPERANDS));
    assert_eq!(
        statuses(&f),
        vec![
            OperandStatus::Included,
            OperandStatus::Settling,
            OperandStatus::Stopped
        ]
    );
}

/// Two operands of the same 0 dB path, one measured 0.5 ms later than the other and aligned
/// by its own inserted delay: the complex average re-refers it to the first operand's delay
/// and shows the acoustic comb |cos(π f τ)|; the power average stays flat at 0 dB.
#[test]
fn complex_average_rerefers_each_operands_delay() {
    let tau = 0.5e-3;
    let answers = [
        member(1, 0.0, 0.010, 0.010, ProtectionFlags::NONE),
        member(2, 0.0, 0.010 + tau, 0.010 + tau, ProtectionFlags::NONE),
    ];
    let g = grid();
    let freqs = g.centres();
    let f = run(&avg(&[1, 2], AverageMethod::Complex), &[None; 2], &answers);
    assert_eq!(f.meta.delay, Seconds(0.010));
    for (k, hz) in freqs.iter().enumerate() {
        let want = (std::f64::consts::PI * hz * tau).cos().abs();
        let got = 10f64.powf(f64::from(f.mag[k]) / 20.0);
        // Within a column of a null the dB value is steep; compare linear magnitude.
        assert!((got - want).abs() < 1e-4, "{hz} Hz: {got} vs {want}");
    }
    let p = run(&avg(&[1, 2], AverageMethod::Power), &[None; 2], &answers);
    assert!(p.mag.iter().all(|m| m.abs() < 1e-5));
}

/// The reference operand left out: its newest seen delay still refers the phase, so the
/// average does not jump to another operand's arrival.
#[test]
fn reference_operand_left_out_keeps_its_delay() {
    let mut c = avg(&[1, 2, 3], AverageMethod::Complex);
    c.reference = MathReference::Operand { operand: meas(1) };
    let answers = [
        member(1, 0.0, 0.0, 0.004, ProtectionFlags::CLIP),
        member(2, 0.0, 0.006, 0.006, ProtectionFlags::NONE),
        member(3, 0.0, 0.006, 0.006, ProtectionFlags::NONE),
    ];
    let f = run(&c, &[Some(0.004), Some(0.006), Some(0.006)], &answers);
    assert_eq!(f.meta.delay, Seconds(0.004));
    // Both included arrive 2 ms after the reference: phase −360·f·0.002 (wrapped).
    let freqs = grid().centres();
    let k = freqs
        .iter()
        .position(|f| (f - 125.0).abs() < 1.0)
        .unwrap_or(0);
    let want = ac2_core::phase_turns::wrap_deg(-360.0 * freqs[k] * 0.002);
    assert!(
        (f64::from(f.phase[k]) - want).abs() < 1e-3,
        "{} vs {want}",
        f.phase[k]
    );
}

/// A column an operand has no value for has no result, with that operand's reason.
#[test]
fn an_operand_gap_is_a_gap_in_the_result() {
    let c = avg(&[1, 2], AverageMethod::Power);
    let mut b = flat(2, 0.0);
    if let Answer::Result(fr) = &mut b
        && let FrameData::Tf(tf) = &mut fr.frame.data
    {
        tf.validity[0] = ValidityMask::SETTLING;
        tf.mag[0] = f32::NAN;
    }
    let f = run(&c, &[None; 2], &[flat(1, 0.0), b]);
    assert!(f.mag[0].is_nan());
    assert_eq!(f.validity[0], ValidityMask::SETTLING);
    assert_eq!(f.validity[1], ValidityMask::NONE);
}

/// Coherence weighting with equal coherence is the complex mean.
#[test]
fn equal_coherence_weighting_is_the_complex_mean() {
    let answers = [flat(1, 6.0), flat(2, 0.0)];
    let w = run(
        &avg(&[1, 2], AverageMethod::CoherenceWeighted),
        &[None; 2],
        &answers,
    );
    let c = run(&avg(&[1, 2], AverageMethod::Complex), &[None; 2], &answers);
    let want = 20.0 * ((10f64.powf(0.3) + 1.0) / 2.0).log10();
    assert!((f64::from(c.mag[5]) - want).abs() < 1e-5);
    assert!((w.mag[5] - c.mag[5]).abs() < 1e-5);
}

/// A live operand over a stored one of the same epoch: the ratio's magnitude is the level
/// difference and its phase the relative arrival; its coherence the lower of the two. Half
/// a ratio is no ratio.
#[test]
fn ratio_of_a_live_and_a_stored_operand() {
    let c = binary(
        meas(1),
        MathOp::Divide,
        Operand::Trace { trace: TraceId(4) },
    );
    let answers = [
        member(1, 3.0, 0.011, 0.011, ProtectionFlags::NONE),
        stored(-3.0, 0.010, Some(EPOCH)),
    ];
    let f = run(&c, &[None; 2], &answers);
    assert_eq!(f.meta.delay, Seconds(0.0));
    let freqs = grid().centres();
    for (k, hz) in freqs.iter().enumerate() {
        assert!((f.mag[k] - 6.0).abs() < 1e-4);
        // Compared on the circle: ±180° are one phase.
        let d = ac2_core::phase_turns::wrap_deg(f64::from(f.phase[k]) + 360.0 * hz * 0.001);
        assert!(d.abs() < 1e-2, "{hz} Hz: {} off", d);
        assert!((f.coh[k] - 0.5).abs() < 1e-6);
    }
    let m = f.meta.math.as_ref().expect("math metadata");
    assert_eq!(m.phase, PhaseBasis::SharedTimeBase);

    let gone = run(&c, &[None; 2], &[Answer::Stopped, stored(-3.0, 0.0, None)]);
    assert!(gone.mag.iter().all(|v| v.is_nan()));
    assert!(
        gone.validity
            .iter()
            .all(|v| *v == ValidityMask::FEW_OPERANDS)
    );
    assert_eq!(
        statuses(&gone),
        vec![OperandStatus::Stopped, OperandStatus::Included]
    );
}

/// A sum needs one time base: a stored operand of another epoch is a mismatch, said so,
/// and the sum has no value; a ratio with it is marked as of own alignments.
#[test]
fn sum_across_time_bases_leaves_the_operand_out() {
    let other = Some(StreamEpoch(1));
    let add = binary(meas(1), MathOp::Add, Operand::Trace { trace: TraceId(4) });
    let f = run(&add, &[None; 2], &[flat(1, 0.0), stored(0.0, 0.0, other)]);
    assert_eq!(
        statuses(&f),
        vec![OperandStatus::Included, OperandStatus::Mismatch]
    );
    assert!(f.validity.iter().all(|v| *v == ValidityMask::FEW_OPERANDS));
    let div = binary(
        meas(1),
        MathOp::Divide,
        Operand::Trace { trace: TraceId(4) },
    );
    let f = run(&div, &[None; 2], &[flat(1, 0.0), stored(0.0, 0.0, other)]);
    assert_eq!(
        f.meta.math.as_ref().map(|m| m.phase),
        Some(PhaseBasis::OwnAlignments)
    );
    assert!(f.mag.iter().all(|v| v.abs() < 1e-6));
}

/// Two copies of one path, the stored one captured earlier in this epoch arriving 0.5 ms
/// before the live one: their sum is the comb `|1 + e^{−j2πfτ}|`, referred to the first's
/// delay, with no coherence.
#[test]
fn summation_of_a_capture_and_a_live_operand() {
    let tau = 0.5e-3;
    let add = binary(Operand::Trace { trace: TraceId(4) }, MathOp::Add, meas(2));
    let answers = [
        stored(0.0, 0.010, Some(EPOCH)),
        member(2, 0.0, 0.010 + tau, 0.010 + tau, ProtectionFlags::NONE),
    ];
    let f = run(&add, &[None; 2], &answers);
    assert_eq!(f.meta.delay, Seconds(0.010));
    for (k, hz) in grid().centres().iter().enumerate() {
        let want = 2.0 * (std::f64::consts::PI * hz * tau).cos().abs();
        let got = 10f64.powf(f64::from(f.mag[k]) / 20.0);
        if want > 1e-3 {
            assert!((got - want).abs() < 1e-4, "{hz} Hz: {got} vs {want}");
        }
        assert!(f.coh[k].is_nan(), "a sum has no coherence");
    }
}

/// A math job over `operands` (`None` = live) with the probes `probes` holds.
fn job(cfg: MathConfig, stored: Vec<Option<Arc<Held>>>, probes: Arc<Probes>) -> MathJob {
    MathJob::new(
        crate::jobs::JobCtx {
            meas: MeasId(9),
            cfg,
            config_rev: Rev(1),
            epoch: EPOCH,
        },
        48_000,
        Grids {
            grid: grid(),
            display: None,
        },
        stored,
        probes,
    )
}

fn hand_off(j: &mut MathJob, start: u64) {
    j.push(&Block::new(
        start,
        256,
        1,
        ac2_audio::BlockFlags::NONE,
        1,
        vec![0.0; 256],
    ));
}

/// A probe whose result generation the test sets (its job thread is never asked).
fn probe() -> (Probe, Arc<AtomicU64>) {
    let (tx, _rx) = std::sync::mpsc::channel();
    let results = Arc::new(AtomicU64::new(0));
    let p = Probe {
        tx,
        thread: std::thread::current(),
        results: Arc::clone(&results),
    };
    (p, results)
}

fn held() -> Option<Arc<Held>> {
    match stored(0.0, 0.0, None) {
        Answer::Stored(h) => Some(h),
        _ => unreachable!(),
    }
}

#[test]
fn stored_operands_alone_form_no_new_result_from_audio() {
    let trace = |t| Operand::Trace { trace: TraceId(t) };
    let mut j = job(
        binary(trace(1), MathOp::Divide, trace(2)),
        vec![held(), held()],
        Arc::new(Probes::default()),
    );
    hand_off(&mut j, 0);
    let first = j.generation;
    for i in 1..100 {
        hand_off(&mut j, i * 256);
    }
    // Unchanged: the pace refreshes the result for clients, it is not formed anew.
    assert_eq!(j.generation, first);
    // A command still changes it.
    j.command(JobCmd::Reset);
    assert_eq!(j.generation, first + 1);
}

#[test]
fn a_live_operand_paces_the_result_by_its_own_results() {
    let probes = Arc::new(Probes::default());
    let (p, results) = probe();
    probes.set(MeasId(1), Some(p));
    let mut j = job(
        binary(meas(1), MathOp::Add, Operand::Trace { trace: TraceId(2) }),
        vec![None, held()],
        Arc::clone(&probes),
    );
    hand_off(&mut j, 0);
    let first = j.generation;
    // Hand-offs while the operand has nothing new: nothing new here either.
    for i in 1..10 {
        hand_off(&mut j, i * 256);
    }
    assert_eq!(j.generation, first);
    // The operand forms a result: the next hand-off makes one here.
    results.store(1, Ordering::Release);
    hand_off(&mut j, 10 * 256);
    assert_eq!(j.generation, first + 1);
    hand_off(&mut j, 11 * 256);
    assert_eq!(j.generation, first + 1);
    // The operand stops: that changes the result too (it is left out).
    probes.set(MeasId(1), None);
    hand_off(&mut j, 12 * 256);
    assert_eq!(j.generation, first + 2);
}

/// Three running operands at `period` samples, out of step (`phase` each), and a job
/// averaging them, handed off every 256 samples for `blocks` blocks; `stalls_at`: operand 3
/// forms no result from that sample on. The new results formed here, with the sample of each.
fn paced(period: u64, phase: [u64; 3], blocks: u64, stalls_at: u64) -> Vec<u64> {
    let probes = Arc::new(Probes::default());
    let counters: Vec<Arc<AtomicU64>> = (1..=3)
        .map(|m| {
            let (p, results) = probe();
            probes.set(MeasId(m), Some(p));
            results
        })
        .collect();
    let mut j = job(
        avg(&[1, 2, 3], AverageMethod::Power),
        vec![None, None, None],
        Arc::clone(&probes),
    );
    let mut formed = Vec::new();
    for b in 0..blocks {
        let end = (b + 1) * 256;
        for (k, c) in counters.iter().enumerate() {
            let until = if k == 2 { end.min(stalls_at) } else { end };
            c.store(until.saturating_sub(phase[k]) / period, Ordering::Release);
        }
        let before = j.generation;
        hand_off(&mut j, b * 256);
        if j.generation != before {
            formed.push(end);
        }
    }
    formed
}

#[test]
fn live_operands_out_of_step_form_results_at_their_own_rate() {
    // Three operands at 1 715 samples (28 results/s at 48 kHz), a third of that apart: about
    // one result here per operand period, not three.
    let period = 1_715;
    let blocks = 48_000 / 256 * 4;
    let formed = paced(period, [0, 571, 1_143], blocks, u64::MAX);
    let periods = blocks * 256 / period;
    let n = formed.len() as u64;
    assert!(
        n >= periods - 2 && n <= periods + 2,
        "{n} results in {periods} periods"
    );
    // The newest operand result goes in within one operand period (plus a hand-off).
    for w in formed.windows(2).skip(2) {
        assert!(w[1] - w[0] <= period + 256, "{} samples apart", w[1] - w[0]);
    }
}

#[test]
fn a_stalled_operand_does_not_hold_the_result() {
    // Operand 3 stops forming results after a second but keeps running: the other two still
    // make one result each operand period.
    let period = 1_715;
    let blocks = 48_000 / 256 * 3;
    let formed = paced(period, [0, 571, 1_143], blocks, 48_000);
    let late: Vec<_> = formed
        .iter()
        .filter(|t| **t > 48_000 + 2 * period)
        .collect();
    let periods = (blocks * 256 - 48_000 - 2 * period) / period;
    let n = late.len() as u64;
    assert!(
        n >= periods - 2 && n <= periods + 2,
        "{n} results in {periods} periods"
    );
    for w in late.windows(2) {
        assert!(
            *w[1] - *w[0] <= 2 * period + 256,
            "{} samples apart",
            *w[1] - *w[0]
        );
    }
}

fn range_of(f: &TfFrame) -> Option<ac2_proto::model::RangeSpread> {
    f.meta.math.as_ref().and_then(|m| m.range)
}

/// Below six positions the band is the envelope of the operands' levels; from six on the
/// 10th–90th percentile (linear between order statistics at rank p·(n − 1)). The coherence
/// it carries is the lowest of the positions' (live 0.9, stored 0.5).
#[test]
fn range_band_envelope_then_percentiles() {
    use ac2_proto::model::RangeSpread;
    let f = run(
        &avg(&[1, 2, 3, 4], AverageMethod::Power),
        &[None; 4],
        &[flat(1, 3.0), flat(2, -3.0), flat(3, 1.0), flat(4, 0.0)],
    );
    assert_eq!(range_of(&f), Some(RangeSpread::Envelope { positions: 4 }));
    let b = f.range.as_ref().expect("a band");
    assert!(b.lo.iter().all(|v| *v == -3.0) && b.hi.iter().all(|v| *v == 3.0));
    assert!(b.coh.iter().all(|g| *g == 0.9));

    // Sorted −8, −3, 0, 1, 2.5, 9: ranks 0.5 and 4.5 → −5.5 and 5.75 dB.
    let mut c = avg(&[1, 2, 3, 4, 5], AverageMethod::Complex);
    if let MathExpr::Average { of, .. } = &mut c.expr {
        of.push(Operand::Trace { trace: TraceId(1) });
    }
    let f = run(
        &c,
        &[None; 6],
        &[
            flat(1, 1.0),
            flat(2, -3.0),
            flat(3, 9.0),
            flat(4, -8.0),
            flat(5, 2.5),
            stored(0.0, 0.0, Some(EPOCH)),
        ],
    );
    assert_eq!(
        range_of(&f),
        Some(RangeSpread::Percentiles { positions: 6 })
    );
    let b = f.range.as_ref().expect("a band");
    assert!((b.lo[10] - -5.5).abs() < 1e-5 && (b.hi[10] - 5.75).abs() < 1e-5);
    assert!(b.coh.iter().all(|g| *g == 0.5));
}

/// Two positions are an average but no range; a binary expression has neither.
#[test]
fn range_band_needs_three_positions() {
    use ac2_proto::model::RangeSpread;
    let f = run(
        &avg(&[1, 2, 3], AverageMethod::Power),
        &[None; 3],
        &[
            flat(1, 0.0),
            flat(2, 1.0),
            member(3, 40.0, 0.0, 0.0, ProtectionFlags::NO_SIGNAL),
        ],
    );
    assert!(f.mag[0].is_finite());
    assert_eq!(range_of(&f), Some(RangeSpread::TooFew));
    assert!(f.range.is_none());
    let f = run(
        &binary(meas(1), MathOp::Divide, meas(2)),
        &[None; 2],
        &[flat(1, 0.0), flat(2, 1.0)],
    );
    assert_eq!(range_of(&f), None);
    assert!(f.range.is_none());
}

/// A column where one position has no level is out of the band, as it is of the average.
#[test]
fn range_band_gap_follows_the_average() {
    let mut b = flat(2, 0.0);
    if let Answer::Result(fr) = &mut b
        && let FrameData::Tf(tf) = &mut fr.frame.data
    {
        tf.validity[0] = ValidityMask::SETTLING;
        tf.mag[0] = f32::NAN;
    }
    let f = run(
        &avg(&[1, 2, 3], AverageMethod::Power),
        &[None; 3],
        &[flat(1, 0.0), b, flat(3, 2.0)],
    );
    let r = f.range.as_ref().expect("a band");
    assert!(r.lo[0].is_nan() && r.hi[0].is_nan());
    assert_eq!((r.lo[1], r.hi[1]), (0.0, 2.0));
}

/// A live operand at the `bins` resolution with one stage of four bins from bin 10 at
/// 10 Hz, its curve's points spanning `mic` Hz.
fn at_bins(a: Answer, mic: (f64, f64)) -> Answer {
    let Answer::Result(mut f) = a else {
        panic!("live operand");
    };
    let FrameData::Tf(t) = &mut f.frame.data else {
        panic!("transfer");
    };
    t.meta.bins = Some(Box::new(ac2_proto::frame::BinLayout {
        stages: vec![ac2_proto::frame::BinStage {
            first_bin: 10,
            bins: 4,
            bin_hz: ac2_proto::units::Hz(10.0),
        }],
        blends: Vec::new(),
    }));
    t.meta.mic_curve = true;
    t.meta.mic_range = Some(ac2_proto::model::FreqRange {
        lo_hz: ac2_proto::units::Hz(mic.0),
        hi_hz: ac2_proto::units::Hz(mic.1),
    });
    Answer::Result(f)
}

/// That operand's stage: `mag`, phase 0, γ² 0.9, its curve as its `tf`'s.
fn stage_of(a: &Answer, mag: Vec<f32>) -> Option<Vec<BinsFrame>> {
    let Answer::Result(f) = a else {
        panic!("live operand");
    };
    let FrameData::Tf(t) = &f.frame.data else {
        panic!("transfer");
    };
    let n = mag.len();
    Some(vec![BinsFrame {
        meas: t.meas,
        meta: ac2_proto::frame::BinsMeta {
            stage: 0,
            factor: 1,
            sample_rate_hz: ac2_proto::units::Hz(48_000.0),
            bin_hz: ac2_proto::units::Hz(10.0),
            first_bin: 10,
            hop: ac2_proto::units::Samples(2400),
            delay: t.meta.delay,
            nudged: t.meta.nudged,
            mic_curve: t.meta.mic_curve,
            mic_range: t.meta.mic_range,
            blocks: 5,
            eff_avg: 5.0,
        },
        mag,
        phase: vec![0.0; n],
        coh: vec![0.9; n],
    }])
}

/// A math stage is formed bin by bin: a bin where an operand has no value has none, a
/// difference carries no coherence in its stage as in its columns, and the stage's mic range
/// is the math `tf`'s, both the intersection of the operands'.
#[test]
fn a_stage_bin_without_an_operand_value_has_none() {
    let answers = [
        at_bins(flat(1, 0.0), (20.0, 20_000.0)),
        at_bins(flat(2, -6.0), (10.0, 16_000.0)),
    ];
    let bins = [
        stage_of(&answers[0], vec![0.0, f32::NAN, 0.0, 0.0]),
        stage_of(&answers[1], vec![-6.0; 4]),
    ];
    let both = Some(ac2_proto::model::FreqRange {
        lo_hz: ac2_proto::units::Hz(20.0),
        hi_hz: ac2_proto::units::Hz(16_000.0),
    });
    for (c, coherence) in [
        (binary(meas(1), MathOp::Subtract, meas(2)), false),
        (avg(&[1, 2], AverageMethod::Power), true),
        (avg(&[1, 2], AverageMethod::CoherenceWeighted), true),
    ] {
        let tf = run(&c, &[None; 2], &answers);
        assert!(tf.meta.bins.is_some(), "{c:?}");
        assert_eq!(tf.meta.mic_range, both);
        let s = stages::frames(&c, &tf, &answers, &bins, &[None; 2], EPOCH, &[0]);
        let [s] = &s[..] else {
            panic!("one stage: {s:?}");
        };
        assert_eq!(s.meta.mic_range, both);
        assert!(s.mag[1].is_nan() && s.phase[1].is_nan(), "{c:?}: {s:?}");
        for i in [0, 2, 3] {
            assert!(s.mag[i].is_finite(), "{c:?}: {s:?}");
            assert_eq!(s.coh[i].is_finite(), coherence, "{c:?}: {s:?}");
        }
        assert_eq!(tf.coh.iter().any(|v| v.is_finite()), coherence, "{c:?}");
    }
    // An operand that keeps no stage bins leaves the stage unformed.
    let c = binary(meas(1), MathOp::Subtract, meas(2));
    let tf = run(&c, &[None; 2], &answers);
    let without = [bins[0].clone(), None];
    assert!(stages::frames(&c, &tf, &answers, &without, &[None; 2], EPOCH, &[0]).is_empty());
}

/// A live operand whose columns' estimates belong to `hz`, not their centres.
fn at_hz(a: Answer, hz: Vec<f64>) -> Answer {
    let Answer::Result(mut f) = a else {
        panic!("live operand");
    };
    f.column_hz = Some(hz.into());
    Answer::Result(f)
}

/// A live operand's column is referred to the math's delay at the frequency its estimate
/// belongs to: `A − B` with B 10 ms later and both operands' bins 1 % above their centres is
/// `1 − e^{−j2π·f·10 ms}` at those frequencies; a stored operand is taken at the centres.
#[test]
fn a_live_column_is_referred_at_its_bins() {
    let centres = grid().centres();
    let hz: Vec<f64> = centres.iter().map(|f| f * 1.01).collect();
    let c = binary(meas(1), MathOp::Subtract, meas(2));
    let d = 0.01;
    let answers = [
        at_hz(flat(1, 0.0), hz.clone()),
        at_hz(member(2, 0.0, d, d, ProtectionFlags::NONE), hz.clone()),
    ];
    let f = run(&c, &[None; 2], &answers);
    assert_eq!(f.meta.delay, Seconds(0.0));
    let at = |f: f64| {
        num_complex::Complex64::new(1.0, 0.0)
            - num_complex::Complex64::from_polar(1.0, -std::f64::consts::TAU * f * d)
    };
    let mut apart = 0;
    for (i, (h, c)) in hz.iter().zip(&centres).enumerate() {
        let got = num_complex::Complex64::from_polar(
            10f64.powf(f64::from(f.mag[i]) / 20.0),
            f64::from(f.phase[i]).to_radians(),
        );
        assert!((got - at(*h)).norm() < 1e-4, "column {i}: {got} {}", at(*h));
        apart += usize::from((got - at(*c)).norm() > 1e-2);
    }
    assert!(apart > centres.len() / 2, "{apart}");
    // The same operand stored keeps its centres.
    let stored_b = binary(
        meas(1),
        MathOp::Subtract,
        Operand::Trace { trace: TraceId(4) },
    );
    let answers = [flat(1, 0.0), stored(0.0, d, Some(EPOCH))];
    let f = run(&stored_b, &[None; 2], &answers);
    for (i, c) in centres.iter().enumerate() {
        let got = num_complex::Complex64::from_polar(
            10f64.powf(f64::from(f.mag[i]) / 20.0),
            f64::from(f.phase[i]).to_radians(),
        );
        assert!((got - at(*c)).norm() < 1e-4, "column {i}");
    }
}
