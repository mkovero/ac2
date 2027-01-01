//! The peak hold and the min / max band of a live curve are the daemon's: they take in every
//! result, whatever a client reads of them, are one for all clients, and are not formed
//! while nobody asks for them.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_audio::FakeDriver;
use ac2_proto::flow::DATA_WINDOW_MIN;
use ac2_proto::frame::{Frame, FrameData, HoldFrame};
use ac2_proto::model::*;
use ac2_proto::topic::{HoldKind, Topic};
use ac2_proto::units::*;
use ac2_proto::{Command, MeasHoldClearArgs, Stream, Subscription};
use ac2d::Daemon;

use crate::common::*;

const T: Duration = Duration::from_secs(10);
const FFT: u32 = 4096;
const M: MeasId = MeasId(1);
/// A bin centre, so the tone reads its level in one column.
const TONE: f64 = 85.0 * FS as f64 / FFT as f64;
const LEVEL: f64 = -20.0;
const SPEC: Topic = Topic::Data {
    meas: M,
    stream: Stream::Spec,
};

fn hold(kind: HoldKind) -> Topic {
    Topic::Hold {
        meas: M,
        hold: kind,
    }
}

struct Rig {
    h: ac2d::Handle,
    c: Client,
    tok: LeaseToken,
    d: FakeDriver,
}

fn config_of(peak: PeakMode) -> MeasConfig {
    let mut cfg = SpectrumConfig {
        resolution: SpecResolution::Fixed { fft_len: FFT },
        averaging: SpecAveraging::Off,
        ..SpectrumConfig::on_input(0)
    };
    cfg.display.peak = peak;
    MeasConfig {
        scope: MeasScope::Session,
        name: "spectrum".into(),
        kind: MeasKind::Spectrum { config: cfg },
        stimulus: None,
    }
}

/// A running spectrum of the looped-back output.
fn start(name: &str, peak: PeakMode) -> Rig {
    init_log();
    let backend = manual_rig();
    let mut cfg = config(backend.clone(), inproc(name));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    c.ok(Command::StreamOpen {
        config: stream(false),
    });
    c.ok(Command::MeasCreate {
        config: config_of(peak),
    });
    c.ok(Command::MeasStart { meas: M });
    let tok = c.acquire();
    let d = driver(&backend);
    Rig { h, c, tok, d }
}

impl Rig {
    fn sub(&self, topics: &[Topic]) -> Sub {
        let s = Sub::connect(self.h.context(), self.h.data_endpoint(), &[]);
        for t in topics {
            s.subscribe(Subscription::Topic(*t));
        }
        s
    }

    fn play(&mut self, signal: Signal, level: f64) {
        self.c.sound(
            self.tok,
            GeneratorSettings {
                signal,
                level: Dbfs(level),
                band: None,
                outputs: vec![0],
            },
        );
    }

    /// Noise far below the tone, so every column has a level to hold.
    fn quiet(&mut self, seconds: f64) {
        self.play(Signal::Pink, -60.0);
        run(&mut self.d, seconds);
    }

    /// A tone, then quiet until no window holds any of it.
    fn burst(&mut self) {
        let tone = Signal::Sine {
            freq: Hz(TONE),
            on_bin: false,
        };
        self.play(tone, LEVEL);
        run(&mut self.d, 0.5);
        self.quiet(1.0);
    }

    fn clear(&mut self, kind: HoldKind) {
        self.c.ok(Command::MeasHoldClear(MeasHoldClearArgs {
            meas: M,
            hold: kind,
        }));
    }
}

fn holds(f: &Frame) -> Option<&HoldFrame> {
    match &f.data {
        FrameData::Hold(h) => Some(h),
        _ => None,
    }
}

fn top(v: &[f32]) -> f64 {
    f64::from(v.iter().copied().fold(f32::NEG_INFINITY, f32::max))
}

/// The hold of `kind` once `pred` takes it.
fn held(s: &Sub, kind: HoldKind, pred: impl Fn(&HoldFrame) -> bool) -> HoldFrame {
    let [h] = held_all(s, [kind], pred);
    h
}

/// The holds of `kinds`, each once `pred` takes it.
fn held_all<const N: usize>(
    s: &Sub,
    kinds: [HoldKind; N],
    pred: impl Fn(&HoldFrame) -> bool,
) -> [HoldFrame; N] {
    let mut got = kinds.map(|_| None);
    while got.iter().any(Option::is_none) {
        let f = s
            .frame(T, |f| holds(f).is_some_and(&pred))
            .unwrap_or_else(|| panic!("of {kinds:?}: {got:?}"));
        let h = holds(&f).unwrap();
        if let Some(i) = kinds.iter().position(|k| *k == h.meta.hold) {
            got[i] = Some(h.clone());
        }
    }
    got.map(Option::unwrap)
}

fn loud(h: &HoldFrame) -> bool {
    top(&h.hi) > LEVEL - 6.0
}

/// A burst that starts and ends while a client reads nothing is in both holds, though no
/// live frame the client gets shows it.
#[test]
fn a_burst_between_two_reads_of_a_slow_client_is_held() {
    let mut r = start("holds-burst", PeakMode::Hold);
    r.quiet(0.2);
    let s = r.sub(&[SPEC, hold(HoldKind::Peak), hold(HoldKind::MinMax)]);
    run(&mut r.d, 0.5);
    held_all(&s, [HoldKind::Peak, HoldKind::MinMax], |h| !loud(h));
    s.frame(T, |f| f.topic() == SPEC).expect("a live frame");
    // A client that always has credit: once it is sent the newest spectrum, so has every
    // client that may be, and no older one waits in the daemon.
    let prompt = r.sub(&[SPEC]);
    let newest = |end: u64| {
        prompt
            .frame(T, |f| {
                f.topic() == SPEC && f.stamp.audio_sample.0 + u64::from(FS) / 4 >= end
            })
            .expect("the newest live frame")
    };

    // The smallest window, used up and not credited: the daemon then holds back all but
    // the newest frame of each topic.
    s.set_window(DATA_WINDOW_MIN);
    s.auto_credit.set(false);
    loop {
        run(&mut r.d, 0.5);
        newest(end_sample(&r.d));
        if s.next(Duration::from_millis(100)).is_none() {
            break;
        }
        while s.next(Duration::from_millis(100)).is_some() {}
    }
    r.burst();
    let end = end_sample(&r.d);
    newest(end);
    s.auto_credit.set(true);
    s.credit();

    let (mut live, mut seen, mut peak, mut band) = (Vec::new(), false, None, None);
    while !seen || peak.is_none() || band.is_none() {
        let f = s.frame(T, |_| true).expect("the frames after the stall");
        match &f.data {
            FrameData::Spec(x) => {
                live.push(x.level.clone());
                seen |= f.stamp.audio_sample.0 + u64::from(FS) / 4 >= end;
            }
            FrameData::Hold(h) if loud(h) && h.lo.is_none() => peak = Some(h.clone()),
            FrameData::Hold(h) if loud(h) => band = Some(h.clone()),
            _ => {}
        }
    }
    let (peak, band) = (peak.unwrap(), band.unwrap());
    assert!((top(&peak.hi) - LEVEL).abs() < 0.5, "{}", top(&peak.hi));
    assert_eq!(peak.hi.len(), band.hi.len());
    let at = (0..band.hi.len())
        .max_by(|a, b| band.hi[*a].total_cmp(&band.hi[*b]))
        .unwrap();
    assert_eq!(peak.hi[at], band.hi[at]);
    // Read where the burst is: the noise is random and strongest at the lowest columns,
    // where one of its spectra now and then reaches any level near its own.
    for level in &live {
        assert_eq!(level.len(), band.hi.len());
        let level = f64::from(level[at]);
        assert!(
            level < LEVEL - 40.0,
            "a live frame shows the burst: {level}"
        );
    }
    assert!(
        f64::from(band.lo.unwrap()[at]) < LEVEL - 40.0,
        "the quiet before"
    );
}

/// One client's clear is every client's, running or stopped, and is of the kind named.
#[test]
fn a_clear_from_one_client_clears_for_the_other() {
    let mut r = start("holds-clear", PeakMode::Hold);
    r.quiet(0.2);
    let kinds = [HoldKind::Peak, HoldKind::MinMax];
    let (a, b) = (r.sub(&kinds.map(hold)), r.sub(&kinds.map(hold)));
    run(&mut r.d, 0.5);
    held(&b, HoldKind::MinMax, |_| true);
    r.burst();
    for s in [&a, &b] {
        held_all(s, kinds, loud);
    }
    r.clear(HoldKind::Peak);
    run(&mut r.d, 0.2);
    for s in [&a, &b] {
        held(s, HoldKind::Peak, |h| {
            h.hi.iter().any(|l| l.is_finite()) && !loud(h)
        });
    }
    // The band was not cleared: a client that joins now gets it with the burst.
    let late = r.sub(&[hold(HoldKind::MinMax)]);
    assert!(loud(&held(&late, HoldKind::MinMax, |_| true)));

    // Stopped, the hold stays until cleared, and is then empty for both.
    r.c.ok(Command::MeasStop { meas: M });
    r.clear(HoldKind::MinMax);
    for s in [&a, &b] {
        let h = held(s, HoldKind::MinMax, |h| !loud(h));
        assert!(
            h.hi.iter()
                .chain(h.lo.as_ref().unwrap())
                .all(|l| l.is_nan())
        );
    }
}

/// The hold goes on over a stop and a start, and starts over with a new configuration.
#[test]
fn a_hold_outlives_a_stop_and_not_a_new_configuration() {
    let mut r = start("holds-restart", PeakMode::Hold);
    r.quiet(0.2);
    let s = r.sub(&[hold(HoldKind::Peak)]);
    run(&mut r.d, 0.5);
    r.burst();
    held(&s, HoldKind::Peak, loud);
    r.c.ok(Command::MeasStop { meas: M });
    r.c.ok(Command::MeasStart { meas: M });
    run(&mut r.d, 0.5);
    let late = r.sub(&[hold(HoldKind::Peak)]);
    assert!(loud(&held(&late, HoldKind::Peak, |_| true)));

    let mut m = config_of(PeakMode::Hold);
    if let MeasKind::Spectrum { config } = &mut m.kind {
        config.window = Window::Hann;
        config.averaging = SpecAveraging::Exponential {
            time_constant: Seconds(0.1),
        };
    }
    r.c.update_ok(M, m);
    let rev = r.c.config_rev(M);
    run(&mut r.d, 0.5);
    let f = s
        .frame(T, |f| f.stamp.config_rev >= rev)
        .expect("a hold of the new configuration");
    assert!(!loud(holds(&f).unwrap()));
}

/// With the peak mode off there is no peak hold to send, and one turned off is forgotten.
#[test]
fn a_hold_nobody_asks_for_is_not_sent() {
    let mut r = start("holds-off", PeakMode::Off);
    let s = r.sub(&[SPEC, hold(HoldKind::Peak)]);
    run(&mut r.d, 0.5);
    r.burst();
    let end = end_sample(&r.d);
    let mut held_frames = 0;
    s.frame(T, |f| {
        held_frames += usize::from(holds(f).is_some());
        f.topic() == SPEC && f.stamp.audio_sample.0 + u64::from(FS) / 4 >= end
    })
    .expect("the newest live frame");
    assert_eq!(held_frames, 0);

    r.c.update_ok(M, config_of(PeakMode::Hold));
    run(&mut r.d, 0.5);
    assert!(!loud(&held(&s, HoldKind::Peak, |_| true)), "from here on");
    r.c.update_ok(M, config_of(PeakMode::Off));
    let late = r.sub(&[hold(HoldKind::Peak)]);
    run(&mut r.d, 0.5);
    assert!(
        late.frame(Duration::from_millis(300), |f| holds(f).is_some())
            .is_none()
    );
}

/// A kind without a live curve has no hold to clear.
#[test]
fn a_meter_has_no_hold() {
    let mut r = start("holds-meter", PeakMode::Off);
    r.c.ok(Command::MeasCreate {
        config: spl("meter", 0),
    });
    let e =
        r.c.call(Command::MeasHoldClear(MeasHoldClearArgs {
            meas: MeasId(2),
            hold: HoldKind::Peak,
        }))
        .unwrap_err();
    assert_eq!(e.code, ac2_proto::ErrorCode::Invalid);
}
