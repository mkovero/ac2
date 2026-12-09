//! Device listing, stream input meters, the capture-only preview and loopback detection,
//! against the fake rig.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath, Pace};
use ac2_audio::{
    AudioError, Backend, BackendKind as AudioKind, DeviceCaps, DuplexRequest, DuplexStream,
    FakeBackend, FakeConfig, OutputSource,
};
use ac2_proto::frame::{ClipFlags, FrameData};
use ac2_proto::model::{Availability, BackendKind, DeviceId, GenAction, GeneratorSettings, Signal};
use ac2_proto::units::{Dbfs, LeaseToken};
use ac2_proto::{Command, ErrorCode, ReplyBody, Subscription, Topic};
use ac2d::{Daemon, DaemonConfig};

use common::*;

const T: Duration = Duration::from_secs(5);

/// Every stream request a backend was asked for: output channel count and whether the
/// output was a generator.
type Opened = Arc<Mutex<Vec<(u16, bool)>>>;

/// The fake rig behind a recorder of what was opened.
#[derive(Debug)]
struct Recording {
    inner: FakeBackend,
    opened: Opened,
}

impl Backend for Recording {
    fn kind(&self) -> AudioKind {
        self.inner.kind()
    }

    fn enumerate(&self) -> Result<Vec<DeviceCaps>, AudioError> {
        self.inner.enumerate()
    }

    fn probe(&self, device: &ac2_audio::DeviceSelector) -> ac2_audio::Presence {
        self.inner.probe(device)
    }

    fn open(&self, request: DuplexRequest) -> Result<DuplexStream, AudioError> {
        let generator = matches!(request.output, OutputSource::Generator(_));
        self.opened
            .lock()
            .unwrap()
            .push((request.output_channels, generator));
        self.inner.open(request)
    }

    fn control_panel(&self, device: &ac2_audio::DeviceSelector) -> Result<(), AudioError> {
        self.inner.control_panel(device)
    }
}

fn named_rig(drive: FakeDrive, noise: f32) -> FakeBackend {
    let names = |n: &[&str]| Some(n.iter().map(|s| (*s).to_owned()).collect());
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive,
        seed: 3,
        input_noise_rms: noise,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, LOOP_DELAY + ACOUSTIC_DELAY, vec![ACOUSTIC_GAIN], 1e-5),
        ],
        input_names: names(&["Loop", "Mic A", "Mic B", "Spare"]),
        output_names: names(&["Main", "Aux"]),
        ..FakeConfig::default()
    })
    .unwrap()
}

fn start(backend: Arc<dyn Backend>) -> ac2d::Handle {
    init_log();
    let mut cfg = DaemonConfig::new(backend, inproc("devices"), -10.0);
    cfg.session_dir = Some(crate::common::test_sessions());
    Daemon::start(cfg).unwrap()
}

fn fake_dev() -> DeviceId {
    DeviceId(ac2_audio::fake::FAKE_DEVICE_ID.into())
}

#[test]
fn devices_list_backends_with_channel_names() {
    let h = start(Arc::new(named_rig(FakeDrive::Manual, 0.0)));
    let (mut c, _s) = connect(&h, &[]);
    let b = c.backends(Command::StreamDevices);
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].kind, BackendKind::Fake);
    assert_eq!(b[0].availability, Availability::Available);
    assert!(
        b[0].description.contains("Simulated"),
        "{}",
        b[0].description
    );
    let d = &b[0].devices[0];
    let input = d.input.as_ref().unwrap();
    assert_eq!(input.max_channels, 4);
    assert_eq!(input.default_rate_hz, Some(FS));
    assert_eq!(input.default_buffer_frames, Some(BLOCK));
    assert_eq!(
        input.channel_names.as_deref(),
        Some(&["Loop", "Mic A", "Mic B", "Spare"].map(String::from)[..])
    );
    assert_eq!(
        d.output.as_ref().unwrap().channel_names.as_deref(),
        Some(&["Main".to_owned(), "Aux".to_owned()][..])
    );
    // A stream on a backend the daemon does not offer is refused, never redirected.
    let mut cfg = stream(true);
    cfg.backend = Some(BackendKind::Jack);
    let e = c.call(Command::StreamOpen { config: cfg }).unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
    // The default backend is the one the daemon names in the open stream.
    let s = c.stream(Command::StreamOpen {
        config: stream(true),
    });
    assert_eq!(s.open.unwrap().backend, BackendKind::Fake);
}

/// `stream/levels` meters every stream input with no measurement running, at most
/// ~30 frames per second, only while subscribed.
#[test]
fn stream_levels_meter_every_input_without_measurements() {
    let rig = named_rig(FakeDrive::Manual, 0.01);
    let fake = rig.clone();
    let h = start(Arc::new(rig));
    let (mut c, s) = connect(&h, &[&Subscription::InputMeters.prefix()]);
    let mut cfg = stream(true);
    cfg.input_channels = vec![0, 1, 3];
    c.ok(Command::StreamOpen { config: cfg });
    let mut d = driver(&fake);
    run(&mut d, 1.5);
    let mut frames = Vec::new();
    while let Some(f) = s.frame(Duration::from_millis(300), |f| {
        matches!(f.data, FrameData::StreamLevels(_))
    }) {
        frames.push(f);
    }
    assert!(!frames.is_empty(), "no stream/levels frames");
    let FrameData::StreamLevels(last) = &frames.last().unwrap().data else {
        unreachable!()
    };
    assert_eq!(last.meta.channels, vec![0, 1, 3]);
    // Gaussian noise of RMS 0.01 is −37.0 dBFS (0 dBFS = RMS of a full-scale sine).
    let want = 20.0 * (0.01f64 * std::f64::consts::SQRT_2).log10();
    for (i, r) in last.rms.iter().enumerate() {
        assert!((f64::from(*r) - want).abs() < 0.5, "input {i}: {r} dBFS");
    }
    assert!(last.clip.iter().all(|c| *c == ClipFlags::NONE));
    assert_eq!(frames[0].topic(), Topic::StreamLevels);
    // 1.5 s of audio stepped in ~30 chunks: the rate limit keeps the count near 30/s of
    // wall time, never one frame per block (280 blocks).
    assert!(frames.len() < 120, "{} frames", frames.len());
}

/// The preview meters every input of a device and never opens an output; while it runs the
/// loopback input stays silent.
#[test]
fn preview_is_capture_only_and_silent() {
    let opened: Opened = Arc::default();
    let rec = Recording {
        inner: named_rig(FakeDrive::Thread(Pace::Realtime), 0.0),
        opened: Arc::clone(&opened),
    };
    let h = start(Arc::new(rec));
    let (mut c, s) = connect(&h, &[&Subscription::InputMeters.prefix()]);
    let p = c.preview(Command::StreamPreview {
        backend: BackendKind::Fake,
        device: fake_dev(),
        inputs: Vec::new(),
        pairs: Vec::new(),
    });
    assert_eq!(p.channels, 4);
    assert_eq!(p.sample_rate_hz, FS);
    let f = s
        .frame(T, |f| matches!(f.data, FrameData::PreviewLevels(_)))
        .expect("preview frame");
    let FrameData::PreviewLevels(l) = &f.data else {
        unreachable!()
    };
    assert_eq!(l.meta.backend, BackendKind::Fake);
    assert_eq!(l.meta.device, fake_dev());
    assert_eq!(l.meta.channels, vec![0, 1, 2, 3]);
    // Out 1 loops back into in 1 on this rig: anything emitted would show there (in 2
    // carries the simulated room's noise floor).
    for _ in 0..10 {
        let f = s
            .frame(T, |f| matches!(f.data, FrameData::PreviewLevels(_)))
            .expect("preview frame");
        let FrameData::PreviewLevels(l) = &f.data else {
            unreachable!()
        };
        assert_eq!(l.peak[0], f32::NEG_INFINITY, "{:?}", l.peak);
        assert!(l.peak[1] < -80.0, "{:?}", l.peak);
    }
    // Renewing keeps the one stream; stopping closes it.
    c.ok(Command::StreamPreview {
        backend: BackendKind::Fake,
        device: fake_dev(),
        inputs: Vec::new(),
        pairs: Vec::new(),
    });
    c.ok(Command::StreamPreviewStop);
    assert_eq!(*opened.lock().unwrap(), vec![(0, false)]);
    // A device the backend does not list is refused.
    let e = c
        .call(Command::StreamPreview {
            backend: BackendKind::Fake,
            device: DeviceId("nope".into()),
            inputs: Vec::new(),
            pairs: Vec::new(),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::NotFound);
}

#[test]
fn slow_preview_expires_and_closes_when_a_stream_opens() {
    let opened: Opened = Arc::default();
    let rec = Recording {
        inner: named_rig(FakeDrive::Thread(Pace::Realtime), 0.0),
        opened: Arc::clone(&opened),
    };
    let h = start(Arc::new(rec));
    let (mut c, s) = connect(&h, &[&Subscription::InputMeters.prefix()]);
    c.ok(Command::StreamPreview {
        backend: BackendKind::Fake,
        device: fake_dev(),
        inputs: Vec::new(),
        pairs: Vec::new(),
    });
    s.frame(T, |f| matches!(f.data, FrameData::PreviewLevels(_)))
        .expect("preview frame");
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    // No preview frame arrives once the stream has replaced it.
    let quiet_from = Instant::now() + Duration::from_millis(200);
    let end = quiet_from + Duration::from_millis(600);
    let (mut late, mut stream) = (0, 0);
    while Instant::now() < end {
        match s
            .frame(Duration::from_millis(100), |_| true)
            .map(|f| f.data)
        {
            Some(FrameData::PreviewLevels(_)) if Instant::now() > quiet_from => late += 1,
            Some(FrameData::StreamLevels(_)) => stream += 1,
            _ => {}
        }
    }
    assert_eq!(late, 0);
    assert!(stream > 0, "the stream meters took over");
    assert_eq!(opened.lock().unwrap().len(), 2);

    // A preview nobody renews closes by itself.
    c.ok(Command::StreamClose);
    c.ok(Command::StreamPreview {
        backend: BackendKind::Fake,
        device: fake_dev(),
        inputs: Vec::new(),
        pairs: Vec::new(),
    });
    s.frame(T, |f| matches!(f.data, FrameData::PreviewLevels(_)))
        .expect("preview frame");
    std::thread::sleep(Duration::from_millis(5_600));
    while s.frame(Duration::from_millis(50), |_| true).is_some() {}
    assert!(
        s.frame(Duration::from_millis(500), |f| matches!(
            f.data,
            FrameData::PreviewLevels(_)
        ))
        .is_none(),
        "the preview outlived its expiry"
    );
}

#[test]
fn detect_loopback_finds_in_1_on_the_fake_rig() {
    let opened: Opened = Arc::default();
    let rec = Recording {
        inner: named_rig(FakeDrive::Thread(Pace::Realtime), 0.0),
        opened: Arc::clone(&opened),
    };
    let h = start(Arc::new(rec));
    let (mut c, s) = connect(&h, &[b"evt"]);
    let detect = |token, level| Command::StreamDetectLoopback {
        lease_token: token,
        backend: BackendKind::Fake,
        input_device: fake_dev(),
        output_device: fake_dev(),
        output: 0,
        level,
    };
    // Refused without the lease and above the ceiling; nothing opened.
    let e = c.call(detect(LeaseToken(7), Dbfs(-30.0))).unwrap_err();
    assert_eq!(e.code, ErrorCode::LeaseRequired);
    let token = c.acquire();
    let e = c.call(detect(token, Dbfs(-3.0))).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "above the −10 dBFS ceiling");
    let e = c
        .call(Command::StreamDetectLoopback {
            lease_token: token,
            backend: BackendKind::Fake,
            input_device: fake_dev(),
            output_device: fake_dev(),
            output: 5,
            level: Dbfs(-30.0),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    assert!(
        opened.lock().unwrap().iter().all(|(_, g)| !g),
        "no emitting stream yet"
    );
    let d = c.loopback_detection(detect(token, Dbfs(-30.0)));
    assert_eq!(d.loopback, Some(0), "{d:?}");
    assert_eq!(d.ranked[0].input, 0);
    assert_eq!(d.ranked[0].delay_samples.0, i64::from(LOOP_DELAY));
    assert!(d.ranked[0].correlation > 0.99, "{d:?}");
    assert!(d.ranked[0].gain.is_some_and(|g| g.0.abs() < 0.5), "{d:?}");
    // The acoustic path ranks second, at its own delay and gain.
    assert_eq!(d.ranked[1].input, 1);
    assert_eq!(
        d.ranked[1].delay_samples.0,
        i64::from(LOOP_DELAY + ACOUSTIC_DELAY)
    );
    assert!(d.ranked[1].gain.is_some_and(|g| (g.0 + 6.0).abs() < 0.5));
    assert_eq!(d.ranked.len(), 4);
    assert!(d.ranked[2..].iter().all(|r| r.gain.is_none()));
    // One stream, the generator routed to the one output asked for.
    assert_eq!(*opened.lock().unwrap(), vec![(1, true)]);
    // Every client saw the burst on the generator: detecting for its length, then not, and
    // never as a generator of its own.
    let generator = |detecting: bool| {
        let e = s
            .event(
                Duration::from_secs(5),
                |e| matches!(&e.change, ac2_proto::Change::Generator(g) if g.detecting == detecting),
            )
            .expect("a generator event");
        let ac2_proto::Change::Generator(g) = e.change else {
            unreachable!()
        };
        g
    };
    let on = generator(true);
    let audit = on.last_action.clone().expect("audited");
    assert_eq!(audit.action, GenAction::LoopbackBurst);
    assert!(audit.client.is_some());
    assert!(on.generators.is_empty(), "{on:?}");
    assert_eq!(audit.r#gen, None);
    let off = generator(false);
    assert_eq!(off.last_action, Some(audit));
    assert!(!off.armed());
    // Refused while the stimulus is armed (the burst outlasted the lease's refresh period:
    // take it again).
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let token = c.acquire();
    c.arm(
        token,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-30.0),
            band: None,
            outputs: vec![0],
        },
    );
    let e = c.call(detect(token, Dbfs(-30.0))).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
}

/// The lease released while a loopback detection runs, before its burst and while it
/// sounds: the burst is cut with the stimulus, the detection is refused, and the generator
/// never shows it sounding once the lease is gone.
#[test]
fn a_released_lease_cuts_the_detection_burst() {
    let h = start(Arc::new(named_rig(FakeDrive::Thread(Pace::Realtime), 0.0)));
    let (mut c, s) = connect(&h, &[b"evt"]);
    for while_sounding in [false, true] {
        let token = c.acquire();
        let detect = c.next_id();
        c.send(&ac2_proto::Request::new(
            detect,
            Command::StreamDetectLoopback {
                lease_token: token,
                backend: BackendKind::Fake,
                input_device: fake_dev(),
                output_device: fake_dev(),
                output: 0,
                level: Dbfs(-30.0),
            },
        ));
        let firing = |e: &ac2_proto::Event| matches!(&e.change, ac2_proto::Change::Generator(g) if g.detecting);
        if while_sounding {
            assert!(
                s.event(Duration::from_secs(5), firing).is_some(),
                "the burst"
            );
        }
        let release = c.next_id();
        c.send(&ac2_proto::Request::new(
            release,
            Command::GenRelease { lease_token: token },
        ));
        let mut detected = None;
        let mut released = None;
        while detected.is_none() || released.is_none() {
            let r = c.recv(Duration::from_secs(10)).expect("a reply");
            if r.id == detect {
                detected = Some(r.result);
            } else if r.id == release {
                released = Some(r.result);
            }
        }
        assert!(released.unwrap().is_ok());
        let e = detected.unwrap().expect_err("cut");
        assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
        assert!(e.msg.contains("cut"), "{e:?}");
        // Nothing sounds once the release has left the generator without an owner.
        let mut released = false;
        while let Some(e) = s.event(Duration::from_millis(500), |_| true) {
            if let ac2_proto::Change::Generator(g) = &e.change {
                assert!(
                    !(released && (g.firing() || g.detecting)),
                    "sounding with no lease: {g:?}"
                );
                released |= g.owner().is_none();
            }
        }
        assert!(released);
        let g = c.state().generator;
        assert!(!g.firing() && !g.detecting && g.owner().is_none(), "{g:?}");
    }
}

/// The stream closed while a detection burst sounds, with nothing armed: the burst is cut
/// and the published generator stops saying it detects.
#[test]
fn a_stream_close_mid_burst_publishes_the_burst_ended() {
    let h = start(Arc::new(named_rig(FakeDrive::Thread(Pace::Realtime), 0.0)));
    let (mut c, s) = connect(&h, &[b"evt"]);
    let token = c.acquire();
    let detect = c.next_id();
    c.send(&ac2_proto::Request::new(
        detect,
        Command::StreamDetectLoopback {
            lease_token: token,
            backend: BackendKind::Fake,
            input_device: fake_dev(),
            output_device: fake_dev(),
            output: 0,
            level: Dbfs(-30.0),
        },
    ));
    let sounding =
        |e: &ac2_proto::Event| matches!(&e.change, ac2_proto::Change::Generator(g) if g.detecting);
    assert!(
        s.event(Duration::from_secs(5), sounding).is_some(),
        "the burst"
    );
    let close = c.next_id();
    c.send(&ac2_proto::Request::new(close, Command::StreamClose));
    let mut closed = false;
    while !closed {
        let r = c.recv(Duration::from_secs(10)).expect("a reply");
        closed |= r.id == close;
    }
    let g = c.state().generator;
    assert!(!g.detecting && !g.firing(), "{g:?}");
}

/// Input and output listed as two devices (a built-in mic and speakers): each says which direction it
/// has, the loopback is found across them, and a stream opens with the output on the other
/// device, reported as of unknown clock relation.
#[test]
fn a_stream_plays_on_another_device_than_it_captures_from() {
    use ac2_audio::FakeEndpoints;
    use ac2_audio::fake::{FAKE_INPUT_ID, FAKE_OUTPUT_ID};
    use ac2_proto::model::{ClockRelation, DeviceSelector};
    let mut cfg = named_rig(FakeDrive::Thread(Pace::Realtime), 0.0)
        .config()
        .clone();
    cfg.endpoints = FakeEndpoints::Split;
    let h = start(Arc::new(FakeBackend::new(cfg).unwrap()));
    let (mut c, _s) = connect(&h, &[]);
    let b = c.backends(Command::StreamDevices);
    let devs = &b[0].devices;
    assert_eq!(devs.len(), 2, "{devs:?}");
    let (input, output) = (&devs[0], &devs[1]);
    assert_eq!(input.id.0, FAKE_INPUT_ID);
    assert!(input.input.as_ref().is_some_and(|d| d.system_default));
    assert!(input.output.is_none());
    assert_eq!(output.id.0, FAKE_OUTPUT_ID);
    assert!(output.input.is_none());
    assert_eq!(output.output.as_ref().map(|d| d.max_channels), Some(2));
    assert_eq!(input.duplex_clock, ClockRelation::Unknown);

    let (in_id, out_id) = (input.id.clone(), output.id.clone());
    let token = c.acquire();
    // The input endpoint has no output to play the burst on.
    let e = c
        .call(Command::StreamDetectLoopback {
            lease_token: token,
            backend: BackendKind::Fake,
            input_device: in_id.clone(),
            output_device: in_id.clone(),
            output: 0,
            level: Dbfs(-30.0),
        })
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    let d = c.loopback_detection(Command::StreamDetectLoopback {
        lease_token: token,
        backend: BackendKind::Fake,
        input_device: in_id.clone(),
        output_device: out_id.clone(),
        output: 0,
        level: Dbfs(-30.0),
    });
    assert_eq!(d.loopback, Some(0), "{d:?}");
    assert_eq!((&d.input_device, &d.output_device), (&in_id, &out_id));

    let mut config = stream(true);
    config.input_device = DeviceSelector::Id { id: in_id.clone() };
    config.output_device = DeviceSelector::Id { id: in_id.clone() };
    let e = c
        .call(Command::StreamOpen {
            config: config.clone(),
        })
        .unwrap_err();
    assert_eq!(
        e.code,
        ErrorCode::NotFound,
        "no outputs on the input endpoint: {e:?}"
    );
    config.output_device = DeviceSelector::Id { id: out_id.clone() };
    let s = c.stream(Command::StreamOpen { config });
    let o = s.open.unwrap();
    assert_eq!((&o.input_device, &o.output_device), (&in_id, &out_id));
    assert_eq!(o.clock, ClockRelation::Unknown);
}

/// The next preview frame, skipping any of another device still in flight.
fn preview_of(s: &Sub, kind: BackendKind) -> Option<ac2_proto::frame::Frame> {
    s.frame(
        T,
        |f| matches!(&f.data, FrameData::PreviewLevels(l) if l.meta.backend == kind),
    )
}

/// Cycling the preview between backends and devices, closing and reopening the dialog
/// between rounds: every round meters the device asked for, at once and for as long as it
/// is renewed, and nothing of the previous device keeps arriving.
#[test]
fn slow_preview_follows_the_device_through_every_round() {
    init_log();
    let fake: Arc<dyn Backend> = Arc::new(named_rig(FakeDrive::Thread(Pace::Realtime), 1e-3));
    let jack: Arc<dyn Backend> =
        Arc::new(AsJack(named_rig(FakeDrive::Thread(Pace::Realtime), 1e-3)));
    let mut cfg = DaemonConfig::new(Arc::clone(&fake), inproc("cycle"), -10.0);
    cfg.session_dir = Some(crate::common::test_sessions());
    cfg.backends = vec![fake, jack];
    let h = Daemon::start(cfg).unwrap();
    let (mut c, s) = connect(&h, &[&Subscription::InputMeters.prefix()]);
    let preview = |c: &mut Client, kind| {
        c.ok(Command::StreamPreview {
            backend: kind,
            device: fake_dev(),
            inputs: Vec::new(),
            pairs: Vec::new(),
        })
    };
    for round in 0..3 {
        for kind in [BackendKind::Fake, BackendKind::Jack, BackendKind::Fake] {
            preview(&mut c, kind);
            let f = preview_of(&s, kind).unwrap_or_else(|| panic!("round {round}: {kind:?}"));
            let FrameData::PreviewLevels(l) = &f.data else {
                unreachable!()
            };
            // Noise of RMS 1e-3 on every input: live audio, not a held frame.
            assert!(l.rms.iter().all(|r| *r > -70.0), "{:?}", l.rms);
        }
        // Renewals keep it metering past the expiry.
        for _ in 0..3 {
            std::thread::sleep(Duration::from_millis(2_000));
            preview(&mut c, BackendKind::Fake);
            while s.frame(Duration::from_millis(20), |_| true).is_some() {}
            preview_of(&s, BackendKind::Fake).expect("renewed preview");
        }
        // The dialog closes: the device is released and nothing more arrives.
        c.ok(Command::StreamPreviewStop);
        while s.frame(Duration::from_millis(100), |_| true).is_some() {}
        assert!(
            s.frame(Duration::from_millis(300), |f| matches!(
                f.data,
                FrameData::PreviewLevels(_)
            ))
            .is_none(),
            "round {round}: a stopped preview kept metering"
        );
    }
}

/// A preview whose stream stopped delivering (the host stalled or ended it) is reopened by
/// the next renewal instead of being kept alive with blank meters.
#[test]
fn a_renewal_reopens_a_preview_that_stopped_delivering() {
    let opened: Opened = Arc::default();
    let mut rig = named_rig(FakeDrive::Thread(Pace::Realtime), 1e-3)
        .config()
        .clone();
    // About 0.2 s of audio per stream, then nothing.
    rig.stop_after_blocks = Some(40);
    let rec = Recording {
        inner: FakeBackend::new(rig).unwrap(),
        opened: Arc::clone(&opened),
    };
    let h = start(Arc::new(rec));
    let (mut c, s) = connect(&h, &[&Subscription::InputMeters.prefix()]);
    let preview = |c: &mut Client| {
        c.ok(Command::StreamPreview {
            backend: BackendKind::Fake,
            device: fake_dev(),
            inputs: Vec::new(),
            pairs: Vec::new(),
        })
    };
    preview(&mut c);
    preview_of(&s, BackendKind::Fake).expect("first frames");
    // The stream goes quiet; renewals keep it open until, past the stall bound, one
    // reopens it.
    let deadline = Instant::now() + Duration::from_secs(10);
    while opened.lock().unwrap().len() < 2 {
        assert!(Instant::now() < deadline, "no renewal reopened the stream");
        std::thread::sleep(Duration::from_millis(100));
        while s.frame(Duration::from_millis(20), |_| true).is_some() {}
        preview(&mut c);
    }
    preview_of(&s, BackendKind::Fake).expect("frames after the renewal reopened the stream");
    assert_eq!(opened.lock().unwrap().len(), 2);
}

/// A copy of a running detection request attaches to it: one burst, one stream, the same
/// reply to both, not a busy refusal for the copy.
#[test]
fn a_retried_detection_runs_once() {
    let opened: Opened = Arc::default();
    let rec = Recording {
        inner: named_rig(FakeDrive::Thread(Pace::Realtime), 0.0),
        opened: Arc::clone(&opened),
    };
    let h = start(Arc::new(rec));
    let (mut c, _s) = connect(&h, &[]);
    let token = c.acquire();
    let req = ac2_proto::Request::new(
        c.next_id(),
        Command::StreamDetectLoopback {
            lease_token: token,
            backend: BackendKind::Fake,
            input_device: fake_dev(),
            output_device: fake_dev(),
            output: 0,
            level: Dbfs(-30.0),
        },
    );
    c.send(&req);
    c.send(&req);
    let first = c.recv_raw(T).unwrap();
    // Both copies came on one connection, which gets the one reply once.
    assert!(c.recv_raw(Duration::from_millis(300)).is_none());
    let reply = ac2_proto::decode_reply(&first).unwrap();
    assert!(
        matches!(reply.result, Ok(ReplyBody::LoopbackDetection(_))),
        "{reply:?}"
    );
    // After completion: the stored reply, nothing opened again.
    c.send(&req);
    assert_eq!(c.recv_raw(T).unwrap(), first);
    assert_eq!(*opened.lock().unwrap(), vec![(1, true)]);
    h.shutdown();
}

/// Spare inputs on the fake rig: listed with the device, opened after its physical inputs
/// and metered like any input (silent: nothing is routed into a simulation); more spares
/// than the device opens, or a channel past them, is refused.
#[test]
fn spare_inputs_open_after_the_physical_ones_and_are_metered() {
    use ac2_audio::FAKE_SPARE_INPUTS;
    use ac2_proto::model::SparePort;
    let rig = named_rig(FakeDrive::Manual, 0.01);
    let fake = rig.clone();
    let h = start(Arc::new(rig));
    let (mut c, s) = connect(&h, &[&Subscription::InputMeters.prefix()]);
    let b = c.backends(Command::StreamDevices);
    let input = b[0].devices[0].input.as_ref().unwrap();
    assert_eq!(
        (input.max_channels, input.spare_channels),
        (4, FAKE_SPARE_INPUTS)
    );

    let mut cfg = stream(true);
    cfg.spare_inputs = FAKE_SPARE_INPUTS + 1;
    let e = c.call(Command::StreamOpen { config: cfg }).unwrap_err();
    assert_eq!(e.code, ErrorCode::Unsupported, "{}", e.msg);
    let mut cfg = stream(true);
    cfg.spare_inputs = 1;
    cfg.input_channels = vec![0, 1, 5];
    let e = c.call(Command::StreamOpen { config: cfg }).unwrap_err();
    assert_eq!(e.code, ErrorCode::Unsupported, "{}", e.msg);

    let mut cfg = stream(true);
    cfg.spare_inputs = 2;
    cfg.input_channels = vec![0, 1, 4, 5];
    let opened = c.stream(Command::StreamOpen { config: cfg });
    let spare = |input: u16| SparePort {
        input,
        port: format!("fake:in_{}", input + 1),
    };
    assert_eq!(opened.open.unwrap().spare_ports, vec![spare(4), spare(5)]);
    let mut d = driver(&fake);
    run(&mut d, 1.0);
    let mut last = None;
    while let Some(f) = s.frame(Duration::from_millis(300), |f| {
        matches!(f.data, FrameData::StreamLevels(_))
    }) {
        last = Some(f);
    }
    let FrameData::StreamLevels(l) = &last.expect("stream/levels").data else {
        unreachable!()
    };
    assert_eq!(l.meta.channels, vec![0, 1, 4, 5]);
    assert!(
        l.rms[1] > -45.0,
        "a physical input hears its noise: {}",
        l.rms[1]
    );
    assert!(l.rms[2] < -90.0, "a spare input is silent: {}", l.rms[2]);
}

/// An arm cuts a loopback detection's burst (the last command wins, and the burst never
/// shares an output with a generator); the detection is refused as cut and the armed
/// generator then fires.
#[test]
fn an_arm_cuts_a_detection_burst() {
    let h = start(Arc::new(named_rig(FakeDrive::Thread(Pace::Realtime), 0.0)));
    let (mut c, s) = connect(&h, &[b"evt"]);
    c.ok(Command::StreamOpen {
        config: stream(true),
    });
    let token = c.acquire();
    let detect = c.next_id();
    c.send(&ac2_proto::Request::new(
        detect,
        Command::StreamDetectLoopback {
            lease_token: token,
            backend: BackendKind::Fake,
            input_device: fake_dev(),
            output_device: fake_dev(),
            output: 0,
            level: Dbfs(-30.0),
        },
    ));
    let sounding =
        |e: &ac2_proto::Event| matches!(&e.change, ac2_proto::Change::Generator(g) if g.detecting);
    assert!(
        s.event(Duration::from_secs(5), sounding).is_some(),
        "the burst"
    );
    let arm = c.next_id();
    c.send(&ac2_proto::Request::new(
        arm,
        arm_cmd(
            token,
            GeneratorSettings {
                signal: Signal::Pink,
                level: Dbfs(-30.0),
                band: None,
                outputs: vec![0],
            },
        ),
    ));
    let mut detected = None;
    let mut armed = None;
    while detected.is_none() || armed.is_none() {
        let r = c.recv(Duration::from_secs(10)).expect("a reply");
        if r.id == detect {
            detected = Some(r.result);
        } else if r.id == arm {
            armed = Some(r.result);
        }
    }
    assert!(armed.unwrap().is_ok());
    let e = detected.unwrap().expect_err("cut");
    assert!(e.msg.contains("cut"), "{e:?}");
    let g = c.fire_ok(token);
    assert!(g.firing() && !g.detecting, "{g:?}");
    c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
}
