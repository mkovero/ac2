//! A live curve's frames carry its marked peaks and dips, and a transfer's the whole turns
//! of its phase, while a client asks for them: read from the values the same frame carries,
//! whether the measurement runs or has stopped. A stored trace comes with its own.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::frame::{Frame, FrameData, TfFrame, ValidityMask};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, DelaySetArgs, MeasCoherenceMaskArgs, Stream, Subscription, Topic};
use ac2d::{Daemon, Handle};

use crate::common::*;
use crate::transfer::tf;

const T: Duration = Duration::from_secs(20);
/// The delayed copy at input 1 comes this many samples after the first arrival.
const LATER: u32 = 48;
const TF: MeasId = MeasId(1);
const SPEC: MeasId = MeasId(2);
const RTA: MeasId = MeasId(3);

/// Input 1 hears the speaker and a copy of it, a comb; input 0 the loopback.
fn backend() -> FakeBackend {
    let mut comb = vec![0.0; LATER as usize + 1];
    comb[0] = 1.0;
    comb[LATER as usize] = 0.95;
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 2,
        outputs: 2,
        drive: FakeDrive::Manual,
        seed: 5,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, LOOP_DELAY + ACOUSTIC_DELAY, comb, 1e-3),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

struct Rig {
    h: Handle,
    c: Client,
    sub: Sub,
    d: FakeDriver,
}

/// A transfer, a spectrum and an RTA of input 1, running, `signal` playing.
fn rig(name: &str, signal: Signal) -> Rig {
    init_log();
    let b = backend();
    let mut cfg = config(b.clone(), inproc(name));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let (mut c, sub) = connect(&h, &[b"d/1/tf", b"d/2/spec", b"d/3/rta"]);
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    let of = |name: &str, kind| MeasConfig {
        scope: MeasScope::Session,
        name: name.into(),
        kind,
        stimulus: None,
    };
    let spec = SpectrumConfig::on_input(1);
    let rta = RtaConfig::on_input(1, BandFraction::Third);
    for config in [
        transfer("transfer"),
        of("spectrum", MeasKind::Spectrum { config: spec }),
        of("rta", MeasKind::Rta { config: rta }),
    ] {
        let meas = c.measurement(Command::MeasCreate { config }).id;
        if meas == TF {
            c.ok(Command::DelaySet(DelaySetArgs {
                meas,
                delay: Seconds(f64::from(ACOUSTIC_DELAY) / f64::from(FS)),
            }));
        }
        c.ok(Command::MeasStart { meas });
    }
    let tok = c.acquire();
    c.arm_fire(
        tok,
        GeneratorSettings {
            signal,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    let d = driver(&b);
    Rig { h, c, sub, d }
}

fn peaks(meas: MeasId) -> Subscription {
    Subscription::Topic(Topic::Peaks { meas })
}

fn marked(f: &Frame) -> Option<&CurvePeaks> {
    match &f.data {
        FrameData::Tf(t) => t.meta.peaks.as_deref(),
        FrameData::Spec(s) => s.meta.peaks.as_deref(),
        FrameData::Rta(r) => r.meta.peaks.as_deref(),
        _ => None,
    }
}

impl Rig {
    /// The next frame of `meas`'s curve that `pred` takes.
    fn next(&self, meas: MeasId, stream: Stream, pred: impl Fn(&Frame) -> bool) -> Frame {
        let topic = Topic::Data { meas, stream };
        self.sub
            .frame(T, |f| f.topic() == topic && pred(f))
            .unwrap_or_else(|| panic!("no such {topic}"))
    }

    fn mask(&mut self, below: Option<f64>) {
        let a = MeasCoherenceMaskArgs { meas: TF, below };
        self.c.ok(Command::MeasCoherenceMask(a));
    }
}

/// Its dips are a millisecond's comb: 500 Hz, 1500 Hz, …
fn is_comb(p: &CurvePeaks) {
    let every = f64::from(FS) / f64::from(LATER);
    let comb = p.comb.expect("a comb").0;
    assert!((comb - every).abs() < 0.02 * every, "{comb}");
    assert_eq!(p.min.len(), CurvePeaks::MARKED, "{p:?}");
    for d in &p.min {
        let n = d.freq.0 / every - 0.5;
        assert!((n - n.round()).abs() < 0.1, "{d:?}");
    }
}

#[test]
fn a_transfer_carries_its_peaks_while_asked_for() {
    let mut r = rig("peaks-tf", Signal::Pink);
    run(&mut r.d, 4.0);
    r.next(TF, Stream::Tf, |f| marked(f).is_none());

    // The frame standing is sent again with them; those of others come without.
    r.sub.subscribe(peaks(TF));
    let f = r.next(TF, Stream::Tf, |f| marked(f).is_some());
    is_comb(marked(&f).unwrap());
    run(&mut r.d, 0.5);
    r.next(SPEC, Stream::Spec, |f| marked(f).is_none());

    // Gone once nobody asks.
    r.sub.unsubscribe(peaks(TF));
    (0..100)
        .find_map(|_| {
            run(&mut r.d, 0.1);
            r.sub.frame(Duration::from_millis(100), |f| {
                matches!(f.data, FrameData::Tf(_)) && marked(f).is_none()
            })
        })
        .expect("a frame without them");

    // Stopped, its last frame gets them all the same, and again under another mask: no
    // mark stands on a column the mask leaves out.
    r.c.ok(Command::MeasStop { meas: TF });
    r.sub.subscribe(peaks(TF));
    let bare = r.next(TF, Stream::Tf, |f| marked(f).is_some());
    let least = |f: &Frame| {
        let t = tf(f);
        let p = marked(f).unwrap();
        p.min
            .iter()
            .map(|d| t.coh[d.column as usize])
            .fold(1.0, f32::min)
    };
    let below = least(&bare) + 1e-4;
    r.mask(Some(f64::from(below)));
    let was = marked(&bare).cloned();
    let f = r.next(TF, Stream::Tf, |f| {
        marked(f).is_some() && marked(f) != was.as_ref()
    });
    assert_eq!(f.stamp.seq, bare.stamp.seq, "the same result");
    assert!(least(&f) >= below);
    r.mask(None);
    let f = r.next(TF, Stream::Tf, |f| {
        marked(f).is_some_and(|p| p.comb.is_some())
    });
    is_comb(marked(&f).unwrap());
    r.h.shutdown();
}

#[test]
fn a_level_curve_carries_its_peaks_while_asked_for() {
    let tone = Signal::Sine {
        freq: Hz(1_000.0),
        on_bin: false,
    };
    let mut r = rig("peaks-level", tone);
    r.sub.subscribe(peaks(SPEC));
    r.sub.subscribe(peaks(RTA));
    run(&mut r.d, 3.0);
    let s = r.next(SPEC, Stream::Spec, |f| {
        marked(f).is_some_and(|p| !p.max.is_empty())
    });
    let p = marked(&s).unwrap();
    assert!((p.max[0].freq.0 - 1_000.0).abs() < 5.0, "{p:?}");
    assert_eq!(p.comb, None);
    let a = r.next(RTA, Stream::Rta, |f| {
        marked(f).is_some_and(|p| !p.max.is_empty())
    });
    let p = marked(&a).unwrap();
    assert!(
        (p.max[0].freq.0 - 1_000.0).abs() < 1.0,
        "a band's centre: {p:?}"
    );
    r.h.shutdown();
}

/// `t`'s phase with its turns added: no step between columns with a phase exceeds half a
/// turn, and the first lies in one turn.
fn is_unwrapped(t: &TfFrame) {
    let turns = t.phase_turns.as_ref().unwrap();
    assert_eq!(turns.len(), t.phase.len());
    let mut last: Option<f64> = None;
    let mut some = false;
    for (i, k) in turns.iter().enumerate() {
        if t.validity[i] != ValidityMask::NONE || !t.phase[i].is_finite() {
            continue;
        }
        let u = f64::from(t.phase[i]) + 360.0 * f64::from(*k);
        assert!(
            (u - last.unwrap_or(0.0)).abs() <= 180.0,
            "{i}: {last:?} {u}"
        );
        last = Some(u);
        some |= *k != 0;
    }
    assert!(some, "a phase of more than a turn");
}

#[test]
fn a_transfer_carries_its_phases_turns_while_asked_for() {
    let mut r = rig("phase-turns", Signal::Pink);
    // A millisecond left in: a turn every kilohertz.
    r.c.ok(Command::DelaySet(DelaySetArgs {
        meas: TF,
        delay: Seconds(f64::from(ACOUSTIC_DELAY - 48) / f64::from(FS)),
    }));
    run(&mut r.d, 3.0);
    r.next(TF, Stream::Tf, |f| tf(f).phase_turns.is_none());
    r.c.ok(Command::MeasStop { meas: TF });
    let ask = Subscription::Topic(Topic::PhaseTurns { meas: TF });
    r.sub.subscribe(ask);
    let f = r.next(TF, Stream::Tf, |f| tf(f).phase_turns.is_some());
    is_unwrapped(tf(&f));
    assert_eq!(tf(&f).group_delay, None);
    // Beside a group delay asked for later.
    r.sub
        .subscribe(Subscription::Topic(Topic::GroupDelay { meas: TF }));
    let f = r.next(TF, Stream::Tf, |f| tf(f).group_delay.is_some());
    is_unwrapped(tf(&f));
    r.h.shutdown();
}

#[test]
fn a_stored_trace_comes_with_its_peaks_under_each_mask() {
    let mut r = rig("peaks-stored", Signal::Pink);
    run(&mut r.d, 4.0);
    let mut capture = |meas| {
        r.c.trace(Command::TraceCapture {
            meas,
            name: "kept".into(),
            slot: None,
        })
        .id
    };
    let (response, level) = (capture(TF), capture(SPEC));
    let get = |trace, peaks| Command::TraceGet { trace, peaks };
    let d = r.c.trace_data(get(response, vec![]));
    assert_eq!(d.peaks, vec![]);
    assert!(d.phase_turns.is_some());

    let d = r.c.trace_data(get(response, vec![None, Some(0.9)]));
    let [all, masked] = &d.peaks[..] else {
        panic!("{:?}", d.peaks);
    };
    assert_eq!((all.blank_below, masked.blank_below), (None, Some(0.9)));
    is_comb(&all.peaks);
    let coh = d.coherence.as_ref().unwrap();
    for p in masked.peaks.max.iter().chain(&masked.peaks.min) {
        assert!(coh[p.column as usize] >= 0.9, "{p:?}");
    }

    // A level is no response; a mask is a coherence; the masks are few.
    for refused in [
        get(level, vec![None]),
        get(response, vec![Some(1.5)]),
        get(response, vec![None; TraceData::PEAK_MASKS + 1]),
    ] {
        let e = r.c.call(refused).unwrap_err();
        assert_eq!(e.code, ac2_proto::ErrorCode::Invalid, "{e:?}");
    }
    r.h.shutdown();
}

#[test]
fn a_transfer_carries_its_median_coherence_while_asked_for() {
    let mut r = rig("median-coherence", Signal::Pink);
    run(&mut r.d, 3.0);
    r.next(TF, Stream::Tf, |f| tf(f).meta.coherence.is_none());
    r.c.ok(Command::MeasStop { meas: TF });
    let ask = Subscription::Topic(Topic::MedianCoherence { meas: TF });
    r.sub.subscribe(ask);
    let f = r.next(TF, Stream::Tf, |f| tf(f).meta.coherence.is_some());
    let t = tf(&f);
    let m = t.meta.coherence.unwrap().median.expect("judged columns");
    // As many of the valid columns lie at or above it as at or below.
    let valid: Vec<f64> = (0..t.coh.len())
        .filter(|&i| t.validity[i] == ValidityMask::NONE)
        .map(|i| f64::from(t.coh[i]))
        .collect();
    assert!(valid.len() > 100, "{}", valid.len());
    let half = valid.len().div_ceil(2);
    let above = valid.iter().filter(|c| **c >= m).count();
    assert!(above >= half, "{above} of {} at {m}", valid.len());
    assert!((0.5..=1.0).contains(&m), "{m}");
    r.h.shutdown();
}
