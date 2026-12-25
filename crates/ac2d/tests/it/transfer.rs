//! Transfer job on a fake acoustic path: magnitude and delay come out right, `delay.set`
//! aligns the phase, the loopback timing monitor locks at the cable delay, and the live IR
//! view is published only while subscribed.
#![allow(clippy::unwrap_used)]

use crate::common;
use ac2_proto::{DelayFindArgs, DelayInsertArgs, DelayNudgeArgs, DelaySetArgs, DelayTrackArgs};

use std::time::Duration;

use ac2_audio::FakeDriver;
use ac2_proto::frame::{Frame, FrameData, ProtectionFlags, TfFrame, ValidityMask};
use ac2_proto::model::{
    DelayOutcome, DelayPick, DepthPolicy, FinderBand, GeneratorSettings, LfWindow, MeasKind,
    NoEstimateReason, Resolution, Signal, TimingState,
};
use ac2_proto::units::{Dbfs, Hz, MeasId, Samples, Seconds};
use ac2_proto::{Command, ErrorCode, ReplyBody};
use ac2d::Daemon;
use common::*;

const T: Duration = Duration::from_secs(10);

fn grid_freq(i: usize) -> f64 {
    // The test measurement's grid: 48 ppo, k from -336.
    1000.0 * 2f64.powf((i as f64 - 336.0) / 48.0)
}

/// Runs audio until a TF frame covering it arrives; returns the newest such frame.
pub(crate) fn run_tf(d: &mut FakeDriver, sub: &Sub, seconds: f64, min_rev: u64) -> Frame {
    run(d, seconds);
    let end = end_sample(d);
    sub.frame(T, |f| {
        matches!(f.data, FrameData::Tf(_))
            && f.stamp.audio_sample.0 + 1 >= end
            && f.stamp.config_rev.0 >= min_rev
    })
    .expect("tf frame covering the audio")
}

pub(crate) fn tf(f: &Frame) -> &TfFrame {
    match &f.data {
        FrameData::Tf(t) => t,
        _ => unreachable!(),
    }
}

/// Valid columns between 300 Hz and `hi`.
fn band(t: &TfFrame, hi: f64) -> Vec<usize> {
    (0..t.mag.len())
        .filter(|&i| (300.0..=hi).contains(&grid_freq(i)))
        .filter(|&i| t.validity[i] == ValidityMask::NONE)
        .collect()
}

fn find(band: FinderBand, observation: Option<f64>) -> Command {
    Command::DelayFind(DelayFindArgs {
        meas: MeasId(1),
        band,
        observation: observation.map(Seconds),
    })
}

#[test]
fn depth_policy_is_validated_and_kept() {
    init_log();
    let h = Daemon::start(config(manual_rig(), inproc("depth"))).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let with = |depth| {
        let mut m = transfer("lf");
        if let MeasKind::Transfer { config } = &mut m.kind {
            config.depth = depth;
        }
        m
    };
    let e = c
        .call(Command::MeasCreate {
            config: with(DepthPolicy::FastLf {
                max_settle_s: Seconds(0.0),
            }),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid);
    let fast = DepthPolicy::FastLf {
        max_settle_s: Seconds(1.0),
    };
    let m = c.measurement(Command::MeasCreate { config: with(fast) });
    match m.config.kind {
        MeasKind::Transfer { config } => assert_eq!(config.depth, fast),
        other => panic!("{other:?}"),
    };
    // The job starts with it.
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    h.shutdown();
}

/// Frames say where the grid is finer than the MTW stage serving it; a new resolution
/// restarts the job on its own grid.
#[test]
fn resolution_sets_the_grid_and_frames_say_what_is_unresolved() {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc("tf-resolution"));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let mut m = transfer("main");
    c.ok(Command::MeasCreate { config: m.clone() });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let mut d = driver(&backend);
    let f = run_tf(&mut d, &sub, 0.5, 0);
    let u = tf(&f).meta.unresolved.clone().expect("unresolved");
    // At 1/48 only below the deepest stage's edge (κ(48) · 0.977 Hz ≈ 68 Hz), with that
    // stage's bins.
    assert_eq!(u.len(), 1, "{u:?}");
    assert!(u[0].hi_hz.0 > 60.0 && u[0].hi_hz.0 < 70.0, "{u:?}");
    assert_eq!(bin_widths(&u), [48_000.0 / 49_152.0]);
    let rev = f.stamp.config_rev.0;

    if let MeasKind::Transfer { config } = &mut m.kind {
        config.resolution = Resolution::NinetySixth.into();
    }
    c.update_ok(MeasId(1), m.clone());
    let f = run_tf(&mut d, &sub, 0.5, rev + 1);
    let t = tf(&f);
    assert_eq!(t.mag.len(), 1440);
    let u = t.meta.unresolved.clone().expect("unresolved");
    // The bottom, and the octave above each crossover, each with the bins of the shallower
    // stage serving it: in the blend the deeper stage's bins fill columns too, so the
    // columns alone would read the width low.
    assert_eq!(u.len(), 3, "{u:?}");
    assert_eq!(
        bin_widths(&u),
        [48_000.0 / 49_152.0, 12_000.0 / 4096.0, 48_000.0 / 4096.0]
    );
    assert!(u[1].lo_hz.0 > 190.0 && u[1].hi_hz.0 < 420.0, "{u:?}");
    assert!(u[2].lo_hz.0 > 790.0 && u[2].hi_hz.0 < 1700.0, "{u:?}");

    // The long window adds a stage two octaves down: four times the window, so the bottom
    // range ends at a quarter of the frequency (κ(48) · 0.244 Hz ≈ 17 Hz).
    if let MeasKind::Transfer { config } = &mut m.kind {
        config.resolution = Resolution::FortyEighth.into();
        config.lf_window = LfWindow::Long;
    }
    c.update_ok(MeasId(1), m);
    let f = run_tf(&mut d, &sub, 0.5, rev + 2);
    let t = tf(&f);
    assert_eq!(t.mag.len(), 720);
    let u = t.meta.unresolved.clone().expect("unresolved");
    assert_eq!(u.len(), 1, "{u:?}");
    assert!(u[0].hi_hz.0 > 15.0 && u[0].hi_hz.0 < 17.5, "{u:?}");
    assert_eq!(bin_widths(&u), [48_000.0 / 196_608.0]);
    h.shutdown();
}

fn bin_widths(u: &[ac2_proto::model::BinRange]) -> Vec<f64> {
    u.iter().map(|b| b.bin_hz.0).collect()
}

#[test]
fn transfer_magnitude_delay_timing_and_ir() {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc("tf"));
    // The lease is not under test here; debug builds run the DSP slower than real time.
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf"]);
    let timing = Sub::connect(h.context(), h.data_endpoint(), &[b"timing"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    // Nothing captured yet: the finder refuses rather than guessing, with a typed reason,
    // and the refusal is what the measurement shows.
    assert_eq!(
        c.delay_finding(find(FinderBand::Auto, None)).outcome,
        DelayOutcome::NoEstimate {
            reasons: vec![NoEstimateReason::ObservationTooShort]
        }
    );
    let e = c
        .call(Command::DelayInsert(DelayInsertArgs {
            meas: MeasId(1),
            pick: DelayPick::FirstArrival,
        }))
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    // Requests the finder cannot run as asked are errors, not refusals.
    for (band, obs) in [
        (FinderBand::Sub, Some(3.0)),
        (FinderBand::Full, Some(9.0)),
        (FinderBand::Mid, Some(-1.0)),
        (
            FinderBand::Custom {
                lo_hz: Hz(800.0),
                hi_hz: Hz(80.0),
            },
            None,
        ),
    ] {
        let e = c.call(find(band, obs)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid, "{band:?} {obs:?}: {e:?}");
    }
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let mut d = driver(&backend);

    // Unaligned: |H| = gain, phase = −360°·f·D/fs.
    for _ in 0..4 {
        run_tf(&mut d, &sub, 0.5, 0);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    let f = run_tf(&mut d, &sub, 0.5, 0);
    let t = tf(&f);
    // Unaligned, the phase turns across each display column (0.9°/Hz here), so the column
    // sum of cross-spectra loses magnitude and coherence where columns are wide; check the
    // band where a column spans only a few degrees.
    let cols = band(t, 800.0);
    assert!(cols.len() > 40, "settled columns: {}", cols.len());
    let gain_db = 20.0 * f32::log10(ACOUSTIC_GAIN);
    if std::env::var_os("TF_DUMP").is_some() {
        for &i in &cols {
            eprintln!(
                "{:8.1} {:7.2} {:7.1} {:5.3}",
                grid_freq(i),
                t.mag[i],
                t.phase[i],
                t.coh[i]
            );
        }
    }
    for &i in &cols {
        assert!(
            (t.mag[i] - gain_db).abs() < 0.3,
            "mag at {:.0} Hz: {}",
            grid_freq(i),
            t.mag[i]
        );
        assert!(
            t.coh[i] > 0.98,
            "coherence at {:.0} Hz: {}",
            grid_freq(i),
            t.coh[i]
        );
    }
    let i500 = 336 - 48;
    let expect = -360.0 * 500.0 * f64::from(ACOUSTIC_DELAY) / f64::from(FS);
    let wrapped = (expect + 180.0).rem_euclid(360.0) - 180.0;
    assert!(
        (f64::from(t.phase[i500]) - wrapped).abs() < 5.0,
        "phase at 500 Hz {} vs {wrapped}",
        t.phase[i500]
    );
    assert_eq!(f.stamp.protection.0 & ProtectionFlags::CHECK_ROUTING.0, 0);

    // Insert the delay: phase flat, magnitude unchanged, frames show the new config.
    // The finder (on the raw, unaligned pair) sees the acoustic delay.
    let delay_s = f64::from(ACOUSTIC_DELAY) / f64::from(FS);
    for band in [FinderBand::Auto, FinderBand::Mid, FinderBand::Full] {
        let f = c.delay_finding(find(band, None));
        let DelayOutcome::Accepted { first, strongest } = f.outcome else {
            panic!("{band:?}: {f:?}");
        };
        assert!(
            (first.delay.0 - delay_s).abs() < 0.5 / f64::from(FS),
            "{f:?}"
        );
        assert!(
            (strongest.delay.0 - delay_s).abs() < 0.5 / f64::from(FS),
            "{f:?}"
        );
        assert!(f.confidence.psr_db.is_some_and(|p| p.0 > 10.0), "{f:?}");
        assert!(f.observation.0 > 0.0);
        if band == FinderBand::Mid {
            assert_eq!(f.band, ac2_proto::model::DelayBand::Mid);
        }
    }
    // The finder's estimate goes in exactly, fraction included.
    let (rev, inserted) = {
        let d = c.delay(Command::DelayInsert(DelayInsertArgs {
            meas: MeasId(1),
            pick: ac2_proto::model::DelayPick::FirstArrival,
        }));
        assert!(
            (d.applied_samples - f64::from(ACOUSTIC_DELAY)).abs() < 0.5,
            "{}",
            d.applied_samples
        );
        assert!((d.applied.0 * f64::from(FS) - d.applied_samples).abs() < 1e-6);
        (d.rev.0, d.applied_samples)
    };
    for _ in 0..4 {
        run_tf(&mut d, &sub, 0.5, rev);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    let f = run_tf(&mut d, &sub, 0.5, rev);
    let t = tf(&f);
    assert!(f.stamp.config_applied_at.0 > 0);
    assert!((t.meta.delay.0 - inserted / f64::from(FS)).abs() < 1e-12);
    let cols = band(t, 10_000.0);
    assert!(cols.len() > 200, "settled columns: {}", cols.len());
    for &i in &cols {
        assert!(
            (t.mag[i] - gain_db).abs() < 0.3,
            "mag at {:.0} Hz: {}",
            grid_freq(i),
            t.mag[i]
        );
        assert!(
            t.phase[i].abs() < 3.0,
            "phase at {:.0} Hz: {}",
            grid_freq(i),
            t.phase[i]
        );
        assert!(
            t.coh[i] > 0.99,
            "aligned coherence at {:.0} Hz: {}",
            grid_freq(i),
            t.coh[i]
        );
    }

    // A one-sample nudge keeps the averages: the very next frame shows the phase of the
    // one-sample residual (−360°·f/fs) with no column settling, and a nudge back restores it.
    let nudge = |c: &mut Client, by: f64| match c.ok(Command::DelayNudge(DelayNudgeArgs {
        meas: MeasId(1),
        by: Seconds(by / f64::from(FS)),
    })) {
        ReplyBody::Delay(d) => (d.rev.0, d.applied_samples),
        other => panic!("{other:?}"),
    };
    let (rev, applied) = nudge(&mut c, 1.0);
    assert!((applied - (inserted + 1.0)).abs() < 1e-6, "{applied}");
    let f = run_tf(&mut d, &sub, 0.05, rev);
    let t = tf(&f);
    assert!((t.meta.delay.0 - applied / f64::from(FS)).abs() < 1e-12);
    // The step is kept apart from the arrival: the frame and the state say what it added.
    assert!((t.meta.nudged.0 - 1.0 / f64::from(FS)).abs() < 1e-15);
    let st = snapshot_delay(&mut c);
    assert_eq!(st.nudged_samples, 1.0);
    // A capture records the applied delay and draws where the live curve is: the step is
    // its display nudge.
    let stepped = c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "stepped".into(),
        slot: None,
    });
    assert!((stepped.delay.0 - applied / f64::from(FS)).abs() < 1e-12);
    assert!((stepped.edit.delay_nudge.0 - 1.0 / f64::from(FS)).abs() < 1e-15);
    let cols = band(t, 10_000.0);
    assert!(
        cols.len() > 200,
        "valid columns right after the nudge: {}",
        cols.len()
    );
    assert!(
        t.validity
            .iter()
            .all(|v| !v.contains(ValidityMask::SETTLING))
    );
    for &i in &cols {
        let f_hz = grid_freq(i);
        let want = (360.0 * f_hz / f64::from(FS) + 180.0).rem_euclid(360.0) - 180.0;
        assert!(
            (f64::from(t.phase[i]) - want).abs() < 3.0,
            "phase at {f_hz:.0} Hz: {} vs {want}",
            t.phase[i]
        );
    }
    let (rev, applied) = nudge(&mut c, -1.0);
    assert!((applied - inserted).abs() < 1e-6, "{applied}");
    assert_eq!(snapshot_delay(&mut c).nudged_samples, 0.0);
    let t = run_tf(&mut d, &sub, 0.05, rev);
    let t = tf(&t);
    assert!(band(t, 10_000.0).iter().all(|&i| t.phase[i].abs() < 3.0));

    // Tracking follows the arrival and keeps the operator's steps from it: two agreeing
    // windows at the inserted arrival leave a delay stepped 3 samples later where it is.
    let (rev, _) = nudge(&mut c, 3.0);
    let tracked = c.delay(Command::DelayTrack(DelayTrackArgs {
        meas: MeasId(1),
        enabled: true,
    }));
    assert!(tracked.tracking);
    run_tf(&mut d, &sub, 1.0, rev);
    let st = snapshot_delay(&mut c);
    assert_eq!(
        (st.applied_samples, st.nudged_samples),
        (inserted + 3.0, 3.0)
    );
    let (rev, _) = nudge(&mut c, -3.0);
    run_tf(&mut d, &sub, 1.0, rev);
    assert_eq!(snapshot_delay(&mut c).applied_samples, inserted);
    // A typed value keeps the arrival and moves the live curve alone, as steps do: nudged
    // by its distance from the arrival, whatever steps came before it.
    nudge(&mut c, 2.0);
    let typed = |c: &mut Client, samples: f64| match c.ok(Command::DelaySet(DelaySetArgs {
        meas: MeasId(1),
        delay: Seconds(samples / f64::from(FS)),
    })) {
        ReplyBody::Delay(d) => (d.rev.0, d),
        other => panic!("{other:?}"),
    };
    let (rev, st) = typed(&mut c, inserted + 5.0);
    assert_eq!(
        (st.applied_samples, st.nudged_samples),
        (inserted + 5.0, 5.0)
    );
    assert_eq!(st.applied_samples - st.nudged_samples, inserted);
    assert!((st.nudged.0 - 5.0 / f64::from(FS)).abs() < 1e-15);
    let f = run_tf(&mut d, &sub, 0.05, rev);
    let t = tf(&f);
    assert!((t.meta.delay.0 - (inserted + 5.0) / f64::from(FS)).abs() < 1e-12);
    assert!((t.meta.nudged.0 - 5.0 / f64::from(FS)).abs() < 1e-15);
    let (_, st) = typed(&mut c, inserted - 1.5);
    assert_eq!(
        (st.applied_samples, st.nudged_samples),
        (inserted - 1.5, -1.5)
    );
    let (_, st) = typed(&mut c, inserted);
    assert_eq!((st.applied_samples, st.nudged_samples), (inserted, 0.0));
    assert_eq!(st.nudged, Seconds(0.0));

    // The loopback monitor locked at the cable delay and committed it.
    let locked = TimingState::Locked {
        offset: Samples(i64::from(LOOP_DELAY)),
    };
    let mut last = None;
    let tf_frame = timing
        .frame(Duration::from_secs(2), |f| match &f.data {
            FrameData::Timing(m) => {
                last = Some(m.status);
                m.status.state == locked
            }
            _ => false,
        })
        .unwrap_or_else(|| panic!("no locked timing frame; last {last:?}"));
    let FrameData::Timing(tm) = &tf_frame.data else {
        unreachable!()
    };
    assert_eq!(
        tm.status.state,
        TimingState::Locked {
            offset: Samples(i64::from(LOOP_DELAY))
        }
    );
    let s = c.snapshot(Command::StateSnapshot);
    assert_eq!(
        s.state.timing.state,
        TimingState::Locked {
            offset: Samples(i64::from(LOOP_DELAY))
        }
    );

    // IR view: only computed for a subscriber; time zero at the inserted delay, so the
    // arrival sits at t = 0 with the path gain.
    let ir_sub = Sub::connect(h.context(), h.data_endpoint(), &[b"d/1/ir"]);
    std::thread::sleep(Duration::from_millis(50));
    run(&mut d, 0.1);
    let f = ir_sub
        .frame(T, |f| matches!(f.data, FrameData::Ir(_)))
        .expect("ir frame for a subscriber");
    let FrameData::Ir(ir) = &f.data else {
        unreachable!()
    };
    let (imax, vmax) = ir.linear.iter().enumerate().fold((0, 0.0f32), |a, (i, v)| {
        if v.abs() > a.1.abs() { (i, *v) } else { a }
    });
    let t_peak = ir.meta.t0.0 + imax as f64 * ir.meta.dt.0;
    assert!(
        t_peak.abs() < 0.5 / f64::from(FS),
        "arrival at t = {t_peak}"
    );
    assert!((vmax - ACOUSTIC_GAIN).abs() < 0.05, "arrival gain {vmax}");
    // The peaks its dB views are relative to are those of the values received, to the bit.
    let max = |v: &mut dyn Iterator<Item = f32>| v.fold(f32::NEG_INFINITY, f32::max);
    let etc = ir.etc.as_ref().expect("an envelope");
    assert_eq!(
        ir.meta.peak,
        ac2_proto::model::IrPeak {
            amplitude: Some(f64::from(max(&mut ir.linear.iter().map(|v| v.abs())))),
            etc: Some(ac2_proto::units::Db(f64::from(max(&mut etc
                .iter()
                .copied())))),
        }
    );

    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    let stop = std::thread::spawn(move || h.shutdown());
    while !stop.is_finished() {
        d.run_blocks(4);
        std::thread::sleep(Duration::from_millis(1));
    }
    stop.join().unwrap();
}

/// Two arrivals 200 samples apart, the earlier 12.3 dB under the later: within 2 dB of the
/// first-arrival threshold, so the finder leaves the pick to the operator (decision 1c).
pub(crate) fn two_arrival_rig() -> ac2_audio::FakeBackend {
    use ac2_audio::FakeConfig;
    use ac2_audio::fake::{FakeDrive, FakePath};
    let mut fir = vec![0.0; 201];
    fir[0] = ACOUSTIC_GAIN * 10f32.powf(-12.3 / 20.0);
    fir[200] = ACOUSTIC_GAIN;
    ac2_audio::FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 7,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, LOOP_DELAY + ACOUSTIC_DELAY, fir, 1e-4),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

fn snapshot_delay(c: &mut Client) -> ac2_proto::model::Delay {
    c.delay_now(MeasId(1))
}

#[test]
fn an_ambiguous_finding_awaits_a_pick() {
    init_log();
    let backend = two_arrival_rig();
    let mut cfg = config(backend.clone(), inproc("tf-ambiguous"));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let st = c.delay(Command::DelayTrack(DelayTrackArgs {
        meas: MeasId(1),
        enabled: true,
    }));
    assert!(st.tracking && !st.awaiting_pick);
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let mut d = driver(&backend);
    for _ in 0..6 {
        run_tf(&mut d, &sub, 0.5, 0);
        c.ok(Command::GenRefresh { lease_token: tok });
    }

    let early = f64::from(ACOUSTIC_DELAY) / f64::from(FS);
    let f = c.delay_finding(find(FinderBand::Full, None));
    let DelayOutcome::Ambiguous { ranked, .. } = &f.outcome else {
        panic!("{f:?}");
    };
    assert!(
        ranked
            .iter()
            .any(|a| (a.delay.0 - early).abs() < 1.0 / f64::from(FS)),
        "{ranked:?}"
    );
    let st = snapshot_delay(&mut c);
    assert!(st.awaiting_pick, "{st:?}");
    assert!(st.tracking, "the operator's switch stays on while paused");

    // Paused tracking moves nothing while more audio arrives.
    let before = st.applied_samples;
    for _ in 0..4 {
        run_tf(&mut d, &sub, 0.5, 0);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    assert_eq!(snapshot_delay(&mut c).applied_samples, before);

    // The operator picks a candidate: resolved, tracking resumes; the finding stays (the
    // other ranked picks remain insertable).
    let st = c.delay(Command::DelayInsert(DelayInsertArgs {
        meas: MeasId(1),
        pick: DelayPick::Ranked { index: 0 },
    }));
    assert!(!st.awaiting_pick);
    assert!(c.state().delay_finding(MeasId(1)).is_some());

    // A new ambiguous finding pauses again; a typed value resolves it too.
    c.ok(find(FinderBand::Full, None));
    assert!(snapshot_delay(&mut c).awaiting_pick);
    let st = c.delay(Command::DelaySet(DelaySetArgs {
        meas: MeasId(1),
        delay: Seconds(early),
    }));
    assert!(!st.awaiting_pick);
    assert!(c.state().delay_finding(MeasId(1)).is_none());

    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    let stop = std::thread::spawn(move || h.shutdown());
    while !stop.is_finished() {
        d.run_blocks(4);
        std::thread::sleep(Duration::from_millis(1));
    }
    stop.join().unwrap();
}

/// An acoustic path whose delay re the reference is `samples`, fraction included: the whole
/// part as the path's delay and the fraction as a Blackman-windowed sinc, long enough that
/// its group delay is flat to well under a thousandth of a sample below 15 kHz.
fn fractional_rig(samples: f64) -> ac2_audio::FakeBackend {
    use ac2_audio::FakeConfig;
    use ac2_audio::fake::{FakeDrive, FakePath};
    const HALF: usize = 128;
    let whole = samples.floor();
    let centre = HALF as f64 + (samples - whole);
    let n = 2 * HALF + 1;
    let fir = (0..n)
        .map(|i| {
            let x = i as f64 - centre;
            let sinc = if x.abs() < 1e-12 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            };
            // Blackman window centred on the fractional peak, zero at ±(HALF + 1).
            let w =
                2.0 * std::f64::consts::PI * (x + HALF as f64 + 1.0) / (2.0 * HALF as f64 + 2.0);
            let win = 0.42 - 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
            (f64::from(ACOUSTIC_GAIN) * sinc * win) as f32
        })
        .collect();
    let delay_frames = LOOP_DELAY + whole as u32 - HALF as u32;
    ac2_audio::FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 7,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, delay_frames, fir, 1e-5),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

#[test]
fn tracking_applies_a_fractional_arrival() {
    init_log();
    const TRUE_DELAY: f64 = 600.37;
    let backend = fractional_rig(TRUE_DELAY);
    let mut cfg = config(backend.clone(), inproc("tf-fractional"));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    assert!(
        c.delay(Command::DelayTrack(DelayTrackArgs {
            meas: MeasId(1),
            enabled: true,
        }))
        .tracking
    );
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let mut d = driver(&backend);
    for _ in 0..8 {
        run_tf(&mut d, &sub, 0.5, 0);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    // Two agreeing windows put the arrival in with its fraction, not rounded to 600.
    let st = snapshot_delay(&mut c);
    assert_eq!(st.nudged_samples, 0.0);
    assert!(
        (st.applied_samples - TRUE_DELAY).abs() < 0.02,
        "tracked {} vs {TRUE_DELAY}",
        st.applied_samples
    );
    // The fraction goes in as a phase rotation: the aligned curve is flat to 10 kHz, where a
    // whole-sample delay would leave −0.37 · 360° · 10 kHz / 48 kHz ≈ −28°.
    let rev = c.state().measurements[0].config_rev.0;
    for _ in 0..4 {
        run_tf(&mut d, &sub, 0.5, rev);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    let f = run_tf(&mut d, &sub, 0.5, rev);
    let t = tf(&f);
    assert!((t.meta.delay.0 * f64::from(FS) - st.applied_samples).abs() < 1e-6);
    let i10k = (0..t.phase.len())
        .min_by(|&a, &b| {
            (grid_freq(a) - 10_000.0)
                .abs()
                .total_cmp(&(grid_freq(b) - 10_000.0).abs())
        })
        .unwrap();
    assert_eq!(t.validity[i10k], ValidityMask::NONE);
    assert!(
        t.phase[i10k].abs() < 1.0,
        "phase at {:.0} Hz: {}°",
        grid_freq(i10k),
        t.phase[i10k]
    );
    // Further agreeing windows find the same arrival and leave the delay where it is.
    for _ in 0..4 {
        run_tf(&mut d, &sub, 0.5, rev);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    assert_eq!(snapshot_delay(&mut c).applied_samples, st.applied_samples);

    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    let stop = std::thread::spawn(move || h.shutdown());
    while !stop.is_finished() {
        d.run_blocks(4);
        std::thread::sleep(Duration::from_millis(1));
    }
    stop.join().unwrap();
}

/// The plain keys step a measurement's delay by 0.1 ms, which at 96 kHz is 9.6 samples: the
/// daemon keeps the fraction (the engine rotates the phase for it) and snaps to a millionth
/// of a sample, so whole 0.1 ms steps never accumulate float error. Steps out and back land
/// exactly on the start, the arrival never moves, and ten steps are exactly 96 samples.
#[test]
fn tenth_millisecond_steps_at_96_khz_return_exactly() {
    init_log();
    let fs = 96_000_u32;
    let backend = ac2_audio::FakeBackend::new(ac2_audio::FakeConfig {
        sample_rate: fs,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: ac2_audio::fake::FakeDrive::Manual,
        seed: 7,
        ..ac2_audio::FakeConfig::default()
    })
    .unwrap();
    let h = Daemon::start(config(backend, inproc("tf-96k"))).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    let mut s = stream(true);
    s.sample_rate_hz = Some(fs);
    c.ok(Command::StreamOpen { config: s });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    let start = c.delay(Command::DelaySet(DelaySetArgs {
        meas: MeasId(1),
        delay: Seconds(1201.0 / f64::from(fs)),
    }));
    let arrival = start.applied_samples - start.nudged_samples;
    let step = |c: &mut Client, by: f64| {
        c.delay(Command::DelayNudge(DelayNudgeArgs {
            meas: MeasId(1),
            by: Seconds(by),
        }))
    };
    let mut st = start.clone();
    for _ in 0..10 {
        st = step(&mut c, 0.000_1);
        assert_eq!(st.applied_samples - st.nudged_samples, arrival, "{st:?}");
    }
    assert_eq!(st.applied_samples, start.applied_samples + 96.0);
    assert_eq!(st.nudged_samples, start.nudged_samples + 96.0);
    for _ in 0..3 {
        st = step(&mut c, -0.000_1);
    }
    assert_eq!(st.applied_samples, 1268.2);
    for _ in 0..7 {
        st = step(&mut c, -0.000_1);
    }
    assert_eq!(
        (st.applied_samples, st.nudged_samples, st.applied),
        (start.applied_samples, start.nudged_samples, start.applied)
    );
    h.shutdown();
}

/// Two copies of one `delay.find` run the finder once: both replies are the one finding,
/// stamped once (a second run would stamp its own time), whether the copy arrived while the
/// finder ran or after.
#[test]
fn a_retried_delay_find_runs_once() {
    init_log();
    let h = Daemon::start(config(manual_rig(), inproc("tf-find-once"))).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let req = ac2_proto::Request::new(c.next_id(), find(FinderBand::Auto, None));
    c.send(&req);
    c.send(&req);
    let first = c.recv_raw(T).unwrap();
    // A copy that arrived while the finder ran shares its one reply; one that arrived after
    // gets the stored reply again. Which it was depends on how fast the finder ended.
    let second = c.recv_raw(Duration::from_millis(300));
    assert!(second.is_none_or(|s| s == first), "a second finding");
    let reply = ac2_proto::decode_reply(&first).unwrap();
    assert!(
        matches!(reply.result, Ok(ReplyBody::DelayFinding(_))),
        "{reply:?}"
    );
    c.send(&req);
    assert_eq!(c.recv_raw(T).unwrap(), first);
    h.shutdown();
}

/// `filled` counts the averages up from 0 to 1 as blocks arrive, starts over at `meas.reset`
/// and drops again when a delay step starts stages over.
#[test]
fn filled_rises_after_a_reset_and_a_delay_step_restarts_it() {
    init_log();
    let backend = manual_rig();
    let h = Daemon::start(steady_config(backend.clone(), inproc("tf-filled"))).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let mut m = transfer("main");
    if let MeasKind::Transfer { config } = &mut m.kind {
        config.depth = DepthPolicy::FastLf {
            max_settle_s: Seconds(0.5),
        };
    }
    c.ok(Command::MeasCreate { config: m });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let mut d = driver(&backend);
    // Runs until `filled` reads 1, checking it never falls on the way; the readings seen.
    let fill_up = |d: &mut FakeDriver, c: &mut Client, min_rev: u64| {
        let mut seen = Vec::new();
        for _ in 0..100 {
            let f = run_tf(d, &sub, 0.1, min_rev);
            let filled = tf(&f).meta.filled;
            assert!((0.0..=1.0).contains(&filled), "{filled}");
            // While filling the frame says where: from the grid's bottom, the low stages
            // being the last to fill. Full, nowhere.
            let settling = tf(&f).meta.settling;
            assert_eq!(settling.is_some(), filled < 1.0, "{settling:?} at {filled}");
            if let Some(r) = settling {
                assert!(
                    (r.lo_hz.0 - grid_freq(0)).abs() < 1e-9 && r.hi_hz.0 > r.lo_hz.0,
                    "{r:?}"
                );
            }
            if let Some(&last) = seen.last() {
                assert!(filled >= last, "{seen:?} then {filled}");
            }
            seen.push(filled);
            c.ok(Command::GenRefresh { lease_token: tok });
            if filled == 1.0 {
                return seen;
            }
        }
        panic!("never filled: {seen:?}");
    };
    let first = fill_up(&mut d, &mut c, 0);
    assert!(first.len() > 3 && first[0] < 0.5, "{first:?}");

    c.ok(Command::MeasReset { meas: MeasId(1) });
    let after_reset = fill_up(&mut d, &mut c, 0);
    assert!(after_reset[0] < 0.5, "{after_reset:?}");

    let rev = c
        .delay(Command::DelaySet(DelaySetArgs {
            meas: MeasId(1),
            delay: Seconds(0.05),
        }))
        .rev
        .0;
    let after_step = fill_up(&mut d, &mut c, rev);
    assert!(after_step[0] < 1.0, "{after_step:?}");
    h.shutdown();
}

/// A find whose audio spans the generator stopping says so instead of correlating against
/// a reference that is half silence, and leaves the measurement's finding alone.
#[test]
fn a_find_across_a_generator_stop_says_so() {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc("tf-find-edge"));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    c.ok(Command::MeasCreate {
        config: transfer("main"),
    });
    c.ok(Command::MeasStart { meas: MeasId(1) });
    let refused = |f: &ac2_proto::model::DelayFinding| match &f.outcome {
        DelayOutcome::NoEstimate { reasons } => reasons.clone(),
        o => panic!("{o:?}"),
    };
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let mut d = driver(&backend);
    for _ in 0..4 {
        run_tf(&mut d, &sub, 0.5, 0);
        c.ok(Command::GenRefresh { lease_token: tok });
    }
    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    let f = c.delay_finding(find(FinderBand::Full, None));
    assert_eq!(refused(&f), vec![NoEstimateReason::GeneratorStopped]);
    assert!(f.candidates.is_empty());
    // The refusal is the reply's alone: the job never ran, so the state keeps no finding.
    assert!(c.state().delay_finding(MeasId(1)).is_none());

    let stop = std::thread::spawn(move || h.shutdown());
    while !stop.is_finished() {
        d.run_blocks(4);
        std::thread::sleep(Duration::from_millis(1));
    }
    stop.join().unwrap();
}
