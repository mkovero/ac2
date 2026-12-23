use super::*;
use ac2_proto::model::{
    Drift, Measurement, Route, SpecResolution, SpectrumConfig, StimSpec, nearest_bin,
};
use ac2_proto::units::{Dbfs, Seconds, WallNs};

const FS: f64 = 48_000.0;

fn spectrum(id: u32, input: u16, fft_len: u32) -> Measurement {
    let mut m = ac2_proto::samples::state().measurements[1].clone();
    m.id = MeasId(id);
    m.running = true;
    let MeasKind::Spectrum { config } = &mut m.config.kind else {
        unreachable!("the sample is a spectrum")
    };
    *config = SpectrumConfig {
        input,
        resolution: SpecResolution::Fixed { fft_len },
        ..config.clone()
    };
    m
}

fn state(clock: ClockRelation, drift: Option<Drift>, spectra: Vec<Measurement>) -> State {
    let mut s = ac2_proto::samples::state();
    let open = s.stream.open.as_mut().expect("the sample's stream is open");
    open.sample_rate_hz = FS as u32;
    open.clock = clock;
    s.timing.drift = drift;
    s.measurements = spectra;
    s
}

fn drift(span_s: f64, warning: bool) -> Option<Drift> {
    Some(Drift {
        ppm: if warning { 12.0 } else { 0.1 },
        span: Seconds(span_s),
        warning,
        at: WallNs(1),
    })
}

fn sine(hz: f64, on_bin: bool) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(hz),
            on_bin,
        },
        level: Dbfs(-20.0),
        band: None,
        outputs: vec![0],
    }
}

/// The generator whose sine every spectrum here reads.
const KEY: GenKey = GenKey::Meas { meas: MeasId(99) };

fn locks(s: &State, off: &[u32]) -> (Option<Played>, Vec<BinLock>) {
    let off = off.iter().map(|i| (MeasId(*i), KEY)).collect();
    let (p, l) = resolve(s, &sine(1000.0, true), &off, KEY, |_| true);
    (p, l.into_iter().map(|b| b.lock).collect())
}

#[test]
fn each_state_of_the_evidence_classifies_as_the_design_says() {
    let one = || vec![spectrum(1, 0, 8192)];
    let applies = BinLock::Applies;
    let off = |why| BinLock::DoesNotApply { why };
    let cant = |why| BinLock::CantTell { why };
    let cases = [
        (ClockRelation::SingleCallback, None, applies),
        (ClockRelation::SingleCallback, drift(2.0, false), applies),
        (ClockRelation::Unknown, drift(30.0, false), applies),
        (
            ClockRelation::Unknown,
            drift(2.0, false),
            cant(LockUnknown::DriftSpanShort),
        ),
        // The sample's stream has a loopback; only sweeps, or nothing, have played on it.
        (
            ClockRelation::Unknown,
            None,
            cant(LockUnknown::DriftSpanShort),
        ),
        (
            ClockRelation::SingleCallback,
            drift(30.0, true),
            off(LockOff::OtherClock),
        ),
        (
            ClockRelation::Unknown,
            drift(30.0, true),
            off(LockOff::OtherClock),
        ),
    ];
    for (clock, d, want) in cases {
        let (_, got) = locks(&state(clock, d, one()), &[]);
        assert_eq!(got, [want], "{clock:?} {d:?}");
    }
    let mut bare = state(ClockRelation::Unknown, None, one());
    bare.stream.open.as_mut().expect("open").config.loopback = None;
    assert_eq!(locks(&bare, &[]).1, [cant(LockUnknown::NoLoopback)]);
    let remote = state(
        ClockRelation::SingleCallback,
        None,
        vec![spectrum(1, ac2_proto::model::REMOTE_BASE, 8192)],
    );
    assert_eq!(locks(&remote, &[]).1, [off(LockOff::RemoteInput)]);
    // A fit that read the sine off its bin outweighs the one-callback claim.
    let fit = state(ClockRelation::SingleCallback, None, one());
    assert_eq!(locks(&fit, &[1]).1, [off(LockOff::FitOffBin)]);
}

#[test]
fn the_shortest_fft_of_the_spectra_the_lock_holds_sets_the_bin() {
    let s = state(
        ClockRelation::SingleCallback,
        None,
        vec![
            spectrum(1, 0, 65_536),
            spectrum(2, 0, 8192),
            spectrum(3, ac2_proto::model::REMOTE_BASE, 1024),
        ],
    );
    let (played, l) = locks(&s, &[]);
    let p = played.expect("a sine");
    // The remote spectrum's 1024 points are left out: its bins are not the output's.
    assert_eq!(p.bins_of, Some(8192));
    assert_eq!(p.freq.0, nearest_bin(1000.0, FS, 8192));
    assert!((p.freq.0 - 1000.0).abs() <= FS / 8192.0 / 2.0);
    assert_eq!(l.len(), 3);
    // The 8192-point spectrum read the sine off its bin: the next shortest takes over.
    let (p, _) = locks(&s, &[2]);
    assert_eq!(p.expect("a sine").bins_of, Some(65_536));
}

#[test]
fn as_typed_without_the_lock_without_a_spectrum_and_for_spectra_that_opt_out() {
    let mut opted_out = spectrum(1, 0, 8192);
    opted_out.config.stimulus = Some(StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(1000.0),
            on_bin: false,
            level: Dbfs(-20.0),
        },
        routes: vec![Route::unity(0)],
    });
    let mut stopped = spectrum(2, 0, 8192);
    stopped.running = false;
    let typed = Played {
        freq: Hz(1000.0),
        bins_of: None,
    };
    for spectra in [vec![], vec![opted_out], vec![stopped]] {
        let s = state(ClockRelation::SingleCallback, None, spectra);
        assert_eq!(locks(&s, &[]), (Some(typed), vec![]));
    }
    // Lock off: never moved, whatever runs.
    let s = state(
        ClockRelation::SingleCallback,
        None,
        vec![spectrum(1, 0, 8192)],
    );
    let (p, l) = resolve(&s, &sine(1000.0, false), &HashSet::new(), KEY, |_| true);
    assert_eq!((p, l), (Some(typed), vec![]));
    // Every spectrum excluded: played as typed, each one listed with why.
    let s = state(
        ClockRelation::SingleCallback,
        drift(30.0, true),
        vec![spectrum(1, 0, 8192)],
    );
    let (p, l) = locks(&s, &[]);
    assert_eq!(p, Some(typed));
    assert_eq!(l.len(), 1);
    // Noise plays nothing to lock.
    let mut noise = sine(1000.0, true);
    noise.signal = Signal::Pink;
    assert_eq!(
        resolve(&s, &noise, &HashSet::new(), KEY, |_| true),
        (None, vec![])
    );
}

/// The bin the protocol crate names for a spectrum's resolution (what the lock puts a
/// sine on) is the one the analyzer reads the sine on: the same FFT length as the
/// multi-resolution ladder's longest window and the same bin as its `snap_to_bin`.
#[test]
fn the_shared_bin_snap_agrees_with_the_analyzer() {
    use ac2_core::harmonics::snap_to_bin;
    use ac2_core::multires::MultiResLadder;
    let freqs = [
        f64::NAN,
        -5.0,
        0.0,
        0.1,
        19.9,
        997.0,
        1000.0,
        12_345.678,
        23_999.0,
        95_999.0,
        1e6,
    ];
    for fs in [8000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
        let multi = SpecResolution::MULTI;
        assert_eq!(
            multi.sine_fft_len(fs),
            MultiResLadder::longest_window(fs),
            "{fs}"
        );
        let fixed = [3u32, 4, 5, 1024, 4096, 65_536, 1 << 20]
            .map(|fft_len| SpecResolution::Fixed { fft_len });
        for r in fixed.into_iter().chain([multi]) {
            let n = r.sine_fft_len(fs);
            if let SpecResolution::Fixed { fft_len } = r {
                assert_eq!(n, fft_len as usize);
            }
            for f in freqs {
                assert_eq!(
                    r.nearest_bin(f, fs),
                    snap_to_bin(f, fs, n),
                    "{r:?} {f} {fs}"
                );
            }
        }
    }
}
