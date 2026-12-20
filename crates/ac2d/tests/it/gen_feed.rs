//! What each measurement is measured against with several generators: a transfer on the
//! loopback's input hears the loopback output's owner, a spectrum reads its own
//! generator's sine, else the loopback owner's, else the only one firing; a transfer
//! referenced to an output source hears that output's owner, and a spectrum of one reads
//! that owner's sine. Against the real daemon on a rig with output 0 looped to input 0,
//! output 1 to input 2, output 2 to inputs 3 and 1.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::frame::{FrameData, NoTone, ProtectionFlags, SpecFrame};
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2_proto::{Command, DelayFindArgs};
use ac2d::{Daemon, Handle};

use crate::common::*;

const T: Duration = Duration::from_secs(10);

fn backend() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 3,
        drive: FakeDrive::Manual,
        seed: 11,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::loopback(1, 2, LOOP_DELAY),
            FakePath::loopback(2, 3, LOOP_DELAY),
            FakePath::loopback(2, 1, LOOP_DELAY),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

struct Rig {
    h: Handle,
    c: Client,
    /// A second client, for a second ad-hoc generator.
    b: Client,
    sub: Sub,
    tok: LeaseToken,
    tok_b: LeaseToken,
    /// Its lease, naming its ad-hoc generator.
    lease_b: Rev,
    d: FakeDriver,
}

fn start(name: &str) -> Rig {
    start_with(name, &[])
}

/// The rig with `sources` (zero-based outputs) opened as sources too.
fn start_with(name: &str, sources: &[u16]) -> Rig {
    init_log();
    let backend = backend();
    let mut cfg = steady_config(backend.clone(), inproc(name));
    cfg.lease_expiry = Duration::from_secs(60);
    let h = Daemon::start(cfg).unwrap();
    let prefixes: Vec<Vec<u8>> = (1..=6)
        .flat_map(|m| [format!("d/{m}/tf"), format!("d/{m}/spec")])
        .map(String::into_bytes)
        .collect();
    let prefixes: Vec<&[u8]> = prefixes.iter().map(Vec::as_slice).collect();
    let (mut c, sub) = connect(&h, &prefixes);
    let (mut b, _) = connect(&h, &[]);
    let mut config = stream(true);
    config.input_channels = vec![0, 1, 2, 3];
    config
        .input_channels
        .extend(sources.iter().map(|n| OUT_BASE + n));
    config.output_channels = 3;
    c.ok(Command::StreamOpen { config });
    let tok = c.acquire();
    let l = b.lease(Command::GenAcquire {
        instance: ac2_proto::units::ClientInstance(1),
    });
    let (tok_b, lease_b) = (l.lease_token, l.lease);
    let d = driver(&backend);
    Rig {
        h,
        c,
        b,
        sub,
        tok,
        tok_b,
        lease_b,
        d,
    }
}

fn pink_on(outputs: &[u16], level: f64) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Pink,
        level: Dbfs(level),
        band: None,
        outputs: outputs.to_vec(),
    }
}

fn sine_on(outputs: &[u16], hz: f64, on_bin: bool) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(hz),
            on_bin,
        },
        level: Dbfs(-20.0),
        band: None,
        outputs: outputs.to_vec(),
    }
}

fn meas_key(meas: MeasId) -> GenKey {
    GenKey::Meas { meas }
}

impl Rig {
    /// A started transfer of `reference` against `measurement`, quick to fill.
    fn transfer(&mut self, reference: u16, measurement: u16) -> MeasId {
        let mut m = transfer(&format!("tf {reference}-{measurement}"));
        if let MeasKind::Transfer { config } = &mut m.kind {
            config.reference_input = reference;
            config.measurement_input = measurement;
            config.depth = DepthPolicy::FastLf {
                max_settle_s: Seconds(0.5),
            };
        }
        let id = self.c.measurement(Command::MeasCreate { config: m }).id;
        self.c.ok(Command::MeasStart { meas: id });
        id
    }

    /// A started spectrum of `input` of `fft_len` points, with `stim` as its own stimulus.
    fn spectrum(&mut self, input: u16, fft_len: u32, stim: Option<&GeneratorSettings>) -> MeasId {
        let id = self
            .c
            .measurement(Command::MeasCreate {
                config: MeasConfig {
                    scope: MeasScope::Session,
                    name: format!("spec {input}"),
                    kind: MeasKind::Spectrum {
                        config: SpectrumConfig {
                            resolution: SpecResolution::Fixed { fft_len },
                            ..SpectrumConfig::on_input(input)
                        },
                    },
                    stimulus: stim.map(StimSpec::of),
                },
            })
            .id;
        self.c.ok(Command::MeasStart { meas: id });
        id
    }

    /// Measurement `meas`'s generator armed and fired.
    fn fire_meas(&mut self, meas: MeasId) {
        self.c.arm_meas(self.tok, meas);
        self.c.generator(Command::GenFire {
            lease_token: self.tok,
            r#gen: meas_key(meas),
            detach: None,
        });
    }

    fn stop(&mut self, key: GenKey) {
        self.c.generator(Command::GenStop {
            which: GenWhich::Gens { gens: vec![key] },
        });
    }

    fn adhoc_b(&self) -> GenKey {
        GenKey::Adhoc {
            lease: self.lease_b,
        }
    }

    /// The second client's ad-hoc generator armed with `s` and fired.
    fn b_fires(&mut self, s: GeneratorSettings) {
        self.b.arm(self.tok_b, s);
        self.b.generator(fire_cmd(self.tok_b, self.lease_b));
    }

    /// The second client's ad-hoc generator set to `s`.
    fn b_sets(&mut self, s: GeneratorSettings) {
        self.b.generator(settings_cmd(self.tok_b, self.lease_b, s));
    }

    fn refresh(&mut self) {
        self.c.ok(Command::GenRefresh {
            lease_token: self.tok,
        });
        self.b.ok(Command::GenRefresh {
            lease_token: self.tok_b,
        });
    }

    /// Runs `seconds` of audio; the newest frame of `meas` covering it.
    fn frame(&mut self, meas: MeasId, seconds: f64) -> ac2_proto::frame::Frame {
        run(&mut self.d, seconds);
        self.refresh();
        let end = end_sample(&self.d);
        self.sub
            .frame(T, |f| {
                // A transfer frames every block; a spectrum's frames are paced.
                let (of, slack) = match &f.data {
                    FrameData::Tf(t) => (t.meas == meas, 1),
                    FrameData::Spec(s) => (s.meas == meas, u64::from(FS) / 4),
                    _ => (false, 0),
                };
                of && f.stamp.audio_sample.0 + slack >= end
            })
            .expect("frame covering the audio")
    }

    fn filled(&mut self, meas: MeasId, seconds: f64) -> f32 {
        match self.frame(meas, seconds).data {
            FrameData::Tf(t) => t.meta.filled,
            _ => unreachable!(),
        }
    }

    /// Runs until `meas` has filled its averages.
    fn fill(&mut self, meas: MeasId) {
        for _ in 0..60 {
            if self.filled(meas, 0.1) == 1.0 {
                return;
            }
        }
        panic!("measurement {} never filled", meas.0);
    }

    /// The newest spectrum frame of `meas` after a second of audio.
    fn spec(&mut self, meas: MeasId) -> SpecFrame {
        match self.frame(meas, 1.0).data {
            FrameData::Spec(s) => s,
            _ => unreachable!(),
        }
    }

    /// The frequency of the sine `meas` reads, if any.
    fn tone(&mut self, meas: MeasId) -> Option<f64> {
        self.spec(meas).meta.harmonics.map(|h| h.f0.0)
    }

    fn find(&mut self, meas: MeasId) -> DelayFinding {
        self.c.delay_finding(Command::DelayFind(DelayFindArgs {
            meas,
            band: FinderBand::Full,
            observation: None,
        }))
    }

    fn shutdown(mut self) {
        let h = self.h;
        let stop = std::thread::spawn(move || h.shutdown());
        while !stop.is_finished() {
            self.d.run_blocks(4);
            std::thread::sleep(Duration::from_millis(1));
        }
        stop.join().unwrap();
    }
}

fn stopped(f: &DelayFinding) -> bool {
    matches!(&f.outcome, DelayOutcome::NoEstimate { reasons }
        if reasons.contains(&NoEstimateReason::GeneratorStopped))
}

#[test]
fn two_transfers_on_one_generator_both_get_its_edges() {
    let mut r = start("feed-two-tf");
    let t1 = r.transfer(0, 2);
    let t2 = r.transfer(0, 2);
    r.c.arm_fire(r.tok, pink_on(&[0, 1], -20.0));
    r.fill(t1);
    r.fill(t2);
    // A level change is new sound for both.
    r.c.set_ok(r.tok, pink_on(&[0, 1], -26.0));
    assert!(r.filled(t1, 0.05) < 1.0);
    assert!(r.filled(t2, 0.05) < 1.0);
    run(&mut r.d, 2.0);
    r.refresh();
    for t in [t1, t2] {
        let f = r.find(t);
        assert!(
            matches!(f.outcome, DelayOutcome::Accepted { .. }),
            "{:?}",
            f.outcome
        );
    }
    r.shutdown();
}

#[test]
fn another_generators_edges_do_not_reach_a_loopback_transfer() {
    let mut r = start("feed-other");
    let on_loop = r.transfer(0, 2);
    let on_3 = r.transfer(3, 1);
    r.c.arm_fire(r.tok, pink_on(&[0, 1], -20.0));
    r.b_fires(pink_on(&[2], -20.0));
    r.fill(on_loop);
    r.fill(on_3);
    // B's level change restarts the transfer on its input only.
    r.b_sets(pink_on(&[2], -26.0));
    assert_eq!(r.filled(on_loop, 0.05), 1.0);
    assert!(r.filled(on_3, 0.05) < 1.0);
    // B's stop is no edge in the loopback transfer's audio.
    let b = r.adhoc_b();
    r.stop(b);
    run(&mut r.d, 0.5);
    let f = r.find(on_loop);
    assert!(!stopped(&f), "{:?}", f.outcome);
    let f = r.find(on_3);
    assert!(stopped(&f), "{:?}", f.outcome);
    r.shutdown();
}

#[test]
fn the_loopback_changing_owner_is_a_stop_and_a_start() {
    let mut r = start("feed-owner");
    let t = r.transfer(0, 2);
    r.c.arm_fire(r.tok, pink_on(&[0, 1], -20.0));
    r.fill(t);
    let a = GenKey::Adhoc {
        lease: r.c.lease_now(),
    };
    r.stop(a);
    run(&mut r.d, 0.5);
    let f = r.find(t);
    assert!(stopped(&f), "{:?}", f.outcome);
    // Once A's fade has left the loopback, B takes it: its fire restarts the averages.
    run(&mut r.d, 0.5);
    r.b_fires(pink_on(&[0, 1], -20.0));
    assert!(r.filled(t, 0.05) < 1.0);
    r.fill(t);
    r.shutdown();
}

#[test]
fn a_spectrum_reads_its_own_generators_sine() {
    let mut r = start("feed-own");
    let own = sine_on(&[1], 1000.0, false);
    let s_own = r.spectrum(2, 4096, Some(&own));
    let s_pink = r.spectrum(3, 4096, Some(&pink_on(&[2], -20.0)));
    let s_none = r.spectrum(0, 4096, None);
    r.fire_meas(s_own);
    r.fire_meas(s_pink);
    r.c.arm_fire(r.tok, sine_on(&[0], 2000.0, false));
    assert_eq!(r.tone(s_own), Some(1000.0));
    // Its own noise: none, though two sines fire elsewhere; nor is it several.
    let p = r.spec(s_pink);
    assert_eq!((p.meta.harmonics, p.meta.no_tone), (None, None));
    // With no generator of its own, the loopback owner's sine.
    assert_eq!(r.tone(s_none), Some(2000.0));
    r.shutdown();
}

#[test]
fn noise_on_the_loopback_gives_none() {
    let mut r = start("feed-loop-noise");
    let s_own = r.spectrum(2, 4096, Some(&sine_on(&[1], 1000.0, false)));
    let s_none = r.spectrum(0, 4096, None);
    r.fire_meas(s_own);
    r.c.arm_fire(r.tok, pink_on(&[0], -20.0));
    let s = r.spec(s_none);
    assert_eq!((s.meta.harmonics, s.meta.no_tone), (None, None));
    assert!(s.meta.noise.is_some());
    r.shutdown();
}

#[test]
fn with_nothing_on_the_loopback_one_sine_is_read_and_several_are_said() {
    let mut r = start("feed-rig-sines");
    let s_own = r.spectrum(2, 4096, Some(&sine_on(&[1], 1000.0, false)));
    let s_none = r.spectrum(0, 4096, None);
    // No sine: nothing extra said, the band level read.
    let s = r.spec(s_none);
    assert_eq!((s.meta.harmonics.is_some(), s.meta.no_tone), (false, None));
    assert!(s.meta.noise.is_some());
    r.fire_meas(s_own);
    assert_eq!(r.tone(s_none), Some(1000.0));
    // A second sine off the loopback: which one input 0 hears is not known.
    r.b_fires(sine_on(&[2], 3000.0, false));
    let s = r.spec(s_none);
    assert_eq!(s.meta.harmonics, None);
    assert_eq!(s.meta.no_tone, Some(NoTone::SeveralTones));
    assert_eq!(s.meta.noise, None);
    // Its own generator's spectrum reads its own all along.
    assert_eq!(r.tone(s_own), Some(1000.0));
    r.c.ok(Command::GenStop {
        which: GenWhich::All,
    });
    let s = r.spec(s_none);
    assert_eq!((s.meta.harmonics.is_some(), s.meta.no_tone), (false, None));
    r.shutdown();
}

#[test]
fn each_sine_is_put_on_the_bins_of_the_spectra_that_read_it() {
    let mut r = start("feed-bins");
    let s_own = r.spectrum(2, 4096, Some(&sine_on(&[1], 1000.0, true)));
    let s_loop = r.spectrum(0, 16_384, None);
    r.fire_meas(s_own);
    r.c.arm_fire(r.tok, sine_on(&[0], 1000.0, true));
    let g = r.c.state().generator;
    let played = |key: GenKey| {
        g.generators
            .iter()
            .find(|s| s.key == key)
            .and_then(|s| s.played)
            .expect("a played sine")
    };
    let adhoc = GenKey::Adhoc {
        lease: g.lease_id().unwrap(),
    };
    assert_eq!(played(meas_key(s_own)).bins_of, Some(4096));
    assert_eq!(played(adhoc).bins_of, Some(16_384));
    let fs = f64::from(FS);
    assert_eq!(played(adhoc).freq.0, nearest_bin(1000.0, fs, 16_384_usize));
    let mut locked: Vec<MeasId> = g.bin_lock.iter().map(|b| b.meas).collect();
    locked.sort_by_key(|m| m.0);
    assert_eq!(locked, [s_own, s_loop]);
    assert_eq!(r.tone(s_loop), Some(nearest_bin(1000.0, fs, 16_384_usize)));
    r.shutdown();
}

#[test]
fn no_stimulus_and_no_reference_with_nothing_on_the_loopback() {
    let mut r = start("feed-off-loop");
    let t = r.transfer(0, 3);
    r.b_fires(pink_on(&[2], -20.0));
    let f = r.frame(t, 2.0);
    assert!(f.stamp.protection.contains(ProtectionFlags::NO_REFERENCE));
    assert_eq!(r.c.state().timing.state, TimingState::NoStimulus);
    r.shutdown();
}

#[test]
fn an_output_source_transfer_hears_only_that_outputs_owner() {
    let mut r = start_with("feed-src", &[1]);
    let on_src = r.transfer(OUT_BASE + 1, 2);
    let on_3 = r.transfer(3, 1);
    r.c.arm_fire(r.tok, pink_on(&[0, 1], -20.0));
    r.b_fires(pink_on(&[2], -20.0));
    r.fill(on_src);
    r.fill(on_3);
    // B plays on out 3 only: its level change and its stop reach the other transfer alone.
    r.b_sets(pink_on(&[2], -26.0));
    assert_eq!(r.filled(on_src, 0.05), 1.0);
    assert!(r.filled(on_3, 0.05) < 1.0);
    let b = r.adhoc_b();
    r.stop(b);
    run(&mut r.d, 0.5);
    assert!(!stopped(&r.find(on_src)));
    // A owns out 2: its level change restarts the source's transfer, its stop is an edge.
    r.c.set_ok(r.tok, pink_on(&[0, 1], -26.0));
    assert!(r.filled(on_src, 0.05) < 1.0);
    r.fill(on_src);
    let a = GenKey::Adhoc {
        lease: r.c.lease_now(),
    };
    r.stop(a);
    run(&mut r.d, 0.5);
    let f = r.find(on_src);
    assert!(stopped(&f), "{:?}", f.outcome);
    r.shutdown();
}

#[test]
fn a_spectrum_of_an_output_source_reads_its_owners_sine_on_its_bins() {
    let mut r = start_with("feed-src-spec", &[1]);
    let s_src = r.spectrum(OUT_BASE + 1, 4096, None);
    // The loopback owner's sine does not reach out 2's samples.
    r.c.arm_fire(r.tok, sine_on(&[0], 1000.0, false));
    assert_eq!(r.tone(s_src), None);
    r.b_fires(sine_on(&[1], 2000.0, true));
    let fs = f64::from(FS);
    let on_bin = nearest_bin(2000.0, fs, 4096_usize);
    let g = r.c.state().generator;
    let played = g
        .generators
        .iter()
        .find(|s| s.key == r.adhoc_b())
        .and_then(|s| s.played)
        .expect("a played sine");
    assert_eq!((played.freq.0, played.bins_of), (on_bin, Some(4096)));
    assert_eq!(
        g.bin_lock,
        [SpectrumBinLock {
            meas: s_src,
            lock: BinLock::Applies
        }]
    );
    assert_eq!(r.tone(s_src), Some(on_bin));
    r.shutdown();
}

#[test]
fn an_output_source_hears_an_owner_that_plays_further_outputs_too() {
    let mut r = start_with("feed-src-wide", &[1]);
    let s_src = r.spectrum(OUT_BASE + 1, 4096, None);
    let on_src = r.transfer(OUT_BASE + 1, 2);
    // Out 2 is the second of the owner's outputs: it is found all the same.
    r.c.arm_fire(r.tok, sine_on(&[1, 2], 2000.0, true));
    let on_bin = nearest_bin(2000.0, f64::from(FS), 4096_usize);
    assert_eq!(r.tone(s_src), Some(on_bin));
    r.fill(on_src);
    // An edit taking out 2 off the owner leaves it fading out there: still the owner's,
    // so the edit reaches the transfer on it as new sound.
    r.c.set_ok(r.tok, sine_on(&[2], 2000.0, true));
    assert!(r.filled(on_src, 0.05) < 1.0);
    r.shutdown();
}
