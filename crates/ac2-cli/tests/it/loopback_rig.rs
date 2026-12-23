//! `ac2 status` on a stream whose loopback is configured: one that returns nothing is said
//! so on the `clock` line, not taken for a drift still waiting for a stimulus; under a sweep
//! `status` and `timing` say nothing is measured.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakeFault, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_client::{Client as AsyncClient, Endpoints, OnDrop, StimulusLease};
use ac2_proto::model::{
    EssSpec, GenWhich, GeneratorSettings, LfHarmonics, LoopbackRoute, MeasConfig, MeasKind,
    MeasScope, Resolution, Signal, StreamConfig, SweepConfig, TimingState,
};
use ac2_proto::units::{Dbfs, Hz, Samples, Seconds};
use ac2_proto::{Command, ReplyBody, SweepRunArgs};

use super::common::{ac2, client, rig_on, stream};

async fn status(ep: &Endpoints) -> String {
    let r = ac2(ep, false, &["status"]).await;
    assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
    r.stdout
}

/// A daemon on a rig with `paths`, its stream open with loopback output 1 → input 2, and the
/// lease that plays on it.
struct Playing {
    ep: Endpoints,
    c: AsyncClient,
    lease: StimulusLease,
    d: FakeDriver,
    _h: ac2d::Handle,
}

impl Playing {
    async fn open(paths: Vec<FakePath>, faults: Vec<FakeFault>) -> Self {
        let backend = FakeBackend::new(FakeConfig {
            drive: FakeDrive::Manual,
            paths,
            faults,
            ..FakeConfig::default()
        })
        .unwrap();
        // Debug builds run the DSP slower than real time; the lease is not under test.
        let (h, ep) = rig_on(Arc::new(backend.clone()), |cfg| {
            cfg.lease_expiry = Duration::from_secs(60);
        });
        let c = client(&ep, "loopback-rig-test").await;
        c.call(Command::StreamOpen {
            config: StreamConfig {
                sample_rate_hz: Some(48_000),
                buffer_frames: Some(256),
                loopback: Some(LoopbackRoute {
                    output: 0,
                    input: 1,
                }),
                ..stream(vec![0, 1])
            },
        })
        .await
        .unwrap();
        let lease = c.acquire_lease(OnDrop::StopAndRelease).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let d = loop {
            if let Some(d) = backend.take_driver() {
                break d;
            }
            assert!(Instant::now() < deadline, "no driver parked");
            tokio::time::sleep(Duration::from_millis(2)).await;
        };
        Self {
            ep,
            c,
            lease,
            d,
            _h: h,
        }
    }

    async fn pink(&self) {
        self.lease
            .arm(GeneratorSettings {
                signal: Signal::Pink,
                level: Dbfs(-20.0),
                band: None,
                outputs: vec![0],
            })
            .await
            .unwrap();
        self.lease.fire().await.unwrap();
    }

    /// Runs `seconds` of device time in 50 ms steps, each once the daemon has read the last.
    async fn run(&mut self, seconds: f64) {
        for _ in 0..(seconds * 20.0) as usize {
            self.d.run_blocks(10);
            let deadline = Instant::now() + Duration::from_secs(30);
            while self.d.capture_queued() > 0 {
                assert!(
                    Instant::now() < deadline,
                    "the daemon stopped reading audio"
                );
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
    }

    /// Waits until the monitor's state is `until`.
    async fn state(&self, until: fn(&TimingState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let ReplyBody::Snapshot(s) = self.c.call(Command::StateSnapshot).await.unwrap() else {
                panic!("snapshot");
            };
            if until(&s.state.timing.state) {
                return;
            }
            assert!(Instant::now() < deadline, "{:?}", s.state.timing);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// Plays pink noise on output 1 of a rig with `paths` for a few seconds of device time and
/// returns the status once the monitor's state is `until`.
async fn play_and_status(paths: Vec<FakePath>, until: fn(&TimingState) -> bool) -> String {
    let mut p = Playing::open(paths, Vec::new()).await;
    p.pink().await;
    p.run(4.0).await;
    p.state(until).await;
    status(&p.ep).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loopback_returning_nothing_is_said_on_the_clock_line() {
    let text = play_and_status(Vec::new(), |s| *s == TimingState::Lost).await;
    // Trouble: the line starts with `!`.
    assert!(
        text.contains(
            "\n! clock   one clock · loopback returns nothing (out 1 → in 2): drift not measured\n"
        ),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loopback_that_returns_is_no_trouble() {
    let text = play_and_status(vec![FakePath::loopback(0, 1, 32)], |s| {
        matches!(s, TimingState::Locked { .. })
    })
    .await;
    let line = text
        .lines()
        .find(|l| l.contains(" clock "))
        .unwrap_or_else(|| panic!("no clock line in\n{text}"));
    assert!(line.starts_with("  clock   one clock · "), "{line}");
    assert!(!line.contains("loopback"), "{line}");
}

/// Noise, then a sweep run under which 17 output frames never reach the output: while it
/// plays `timing` and `status` say nothing is measured and name the offset as from before, and
/// the noise after it is locked where the loopback now is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn under_a_sweep_timing_is_said_not_to_be_measured() {
    let fault = FakeFault::DropOutputFrames {
        at_output_sample: 7 * 48_000,
        frames: 17,
    };
    let mut p = Playing::open(vec![FakePath::loopback(0, 1, 1024)], vec![fault]).await;
    let timing = async |p: &Playing| {
        let r = ac2(&p.ep, false, &["timing"]).await;
        assert_eq!(r.code, 0, "{} {}", r.stdout, r.stderr);
        r.stdout
    };
    p.pink().await;
    p.run(4.0).await;
    p.state(|s| matches!(s, TimingState::Locked { .. })).await;
    let t = timing(&p).await;
    assert!(
        t.starts_with("timing   locked, offset 1024 samples (21.33 ms)\n"),
        "{t}"
    );
    p.c.call(Command::GenStop {
        which: GenWhich::All,
    })
    .await
    .unwrap();
    p.run(0.5).await;

    let config = SweepConfig {
        reference_input: 1,
        measurement_inputs: vec![0],
        crosstalk_inputs: Vec::new(),
        outputs: vec![0],
        levels: vec![Dbfs(-20.0)],
        sweep: EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(8.0)),
        repeats: 1,
        gate: None,
        tail: None,
        lf_harmonics: LfHarmonics::Standard,
        resolution: Resolution::FortyEighth,
    };
    let created =
        p.c.call(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: "Sweep".into(),
                kind: MeasKind::Sweep { config },
                stimulus: None,
            },
        })
        .await
        .unwrap();
    let ReplyBody::Measurement(m) = created else {
        panic!("{created:?}");
    };
    p.lease.arm_meas(m.id).await.unwrap();
    p.c.call(Command::SweepRun(SweepRunArgs {
        lease_token: p.lease.token(),
        meas: m.id,
        name: None,
    }))
    .await
    .unwrap();
    p.run(5.0).await;
    p.state(|s| *s == TimingState::Sweeping).await;
    let t = timing(&p).await;
    assert!(
        t.starts_with(
            "timing   not measured while a sweep plays\n\
             offset   1024 samples (21.33 ms), from before the sweep\n"
        ),
        "{t}"
    );
    assert!(t.contains(", from before the sweep\n"), "{t}");
    assert!(t.contains("reference none while a sweep plays"), "{t}");
    let s = status(&p.ep).await;
    assert!(
        s.contains(
            "\n  clock   one clock · timing not measured while a sweep plays\n          drift before the sweep "
        ),
        "{s}"
    );

    p.run(8.0).await;
    p.state(|s| *s == TimingState::NoStimulus).await;
    p.pink().await;
    p.run(4.0).await;
    p.state(|s| {
        *s == TimingState::Locked {
            offset: Samples(1024 - 17),
        }
    })
    .await;
}
