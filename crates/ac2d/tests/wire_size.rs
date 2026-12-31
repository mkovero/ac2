//! What each live stream costs on the wire: bytes per frame and frames per second of every
//! stream of a transfer function, a default spectrum, an RTA and an SPL meter on the fake
//! rig, and the daemon's CPU time over the run. The spectrum frame must stay display-sized:
//! a 65 536-point FFT is 32 769 bins, far more than any screen has pixels; so must the IR
//! frame. A realistic tuning stream (three transfer functions and their average, three
//! default spectra and a short one, an RTA, two SPL meters with band meters, the input
//! meters), with and without a pane in its IR view, must fit a remote client's budget at
//! 60 frames per second, and a credit-starved peer beside the counted one (a 64 kB window
//! drained at 250 kB/s) changes nothing for it while its own delay stays the window over
//! its rate. The input meters of eight inputs (`stream/levels`, `stream/gonio` and a rig's
//! `source/levels`) go as deltas between keyframes.
//!
//! Its own binary: the CPU time it reports is the whole process's.
#![allow(clippy::unwrap_used)]

#[path = "it/common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath, Pace};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_proto::model::{
    BandFraction, BandLeqPreset, GeneratorSettings, MathConfig, MathDomain, MeasConfig, MeasKind,
    Operand, RtaConfig, Signal, SpectrumConfig, StreamConfig, TraceOwner,
};
use ac2_proto::units::{Dbfs, MeasId};
use ac2_proto::{Command, ReplyBody, WireFrame, decode_wire};
use ac2_zmq::{AuthorizedKeys, CurveClient, KeyPair, Role};
use ac2d::{Daemon, DaemonConfig, NetworkSecurity};
use common::*;

/// A direct sound and one reflection `lag` samples later.
fn comb(lag: usize) -> Vec<f32> {
    let mut fir = vec![0.0; lag + 1];
    fir[0] = 0.7;
    fir[lag] = 0.3;
    fir
}

fn noisy_rig(fs: u32) -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: fs,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Thread(Pace::Realtime),
        seed: 7,
        input_noise_rms: 1e-2,
        // The measurement inputs arrive with the reference, as after `delay.insert`, through
        // short combs (a reflection), so the transfer functions have the shape and the phase
        // of a delay-compensated loudspeaker; the input noise makes the high bands noisy.
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, LOOP_DELAY, comb(9), 0.0),
            FakePath::acoustic(0, 2, LOOP_DELAY + 1, comb(23), 0.0),
            FakePath::acoustic(0, 3, LOOP_DELAY + 2, comb(61), 0.0),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}

/// CPU time (user + system) of a `/proc` stat file, seconds.
fn stat_cpu_s(path: &std::path::Path) -> f64 {
    let stat = std::fs::read_to_string(path).unwrap_or_default();
    let after = stat.rsplit(')').next().unwrap_or("");
    let f: Vec<&str> = after.split_whitespace().collect();
    let ticks = |i: usize| f.get(i).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    // Fields after the comm: state is index 0, utime 11, stime 12; 100 ticks/s on Linux.
    (ticks(11) + ticks(12)) / 100.0
}

/// Process CPU time, and that of the measurement job threads, seconds.
fn cpu_s() -> (f64, f64) {
    let process = stat_cpu_s(std::path::Path::new("/proc/self/stat"));
    let mut jobs = 0.0;
    for t in std::fs::read_dir("/proc/self/task")
        .into_iter()
        .flatten()
        .flatten()
    {
        let comm = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
        if comm.starts_with("ac2d-meas-") {
            jobs += stat_cpu_s(&t.path().join("stat"));
        }
    }
    (process, jobs)
}

/// A topic's keyframes and deltas: frames and bytes (every part, as the subscriber receives
/// them).
#[derive(Debug, Default, Clone, Copy)]
struct Count {
    keys: u64,
    key_bytes: u64,
    deltas: u64,
    delta_bytes: u64,
}

impl Count {
    fn frames(&self) -> u64 {
        self.keys + self.deltas
    }

    fn bytes(&self) -> u64 {
        self.key_bytes + self.delta_bytes
    }

    fn per_frame(&self) -> u64 {
        self.bytes() / self.frames().max(1)
    }

    fn per_key(&self) -> u64 {
        self.key_bytes / self.keys.max(1)
    }

    fn per_delta(&self) -> u64 {
        self.delta_bytes / self.deltas.max(1)
    }

    /// Share of the frames that went as keyframes.
    fn key_share(&self) -> f64 {
        self.keys as f64 / self.frames().max(1) as f64
    }
}

/// Per topic.
type Sizes = BTreeMap<String, Count>;

/// When the counted peer received each (topic, `seq`).
type Arrivals = Arc<Mutex<HashMap<(String, u64), Instant>>>;

/// What the starved peer saw: its delay behind the counted peer per frame, and its topics.
#[derive(Debug, Default)]
struct Starved {
    delays: Vec<Duration>,
    topics: BTreeSet<String>,
}

/// Window and drain rate of the starved peer.
const STARVED_WINDOW: u32 = 64 * 1024;
const STARVED_RATE: f64 = 250_000.0;

/// Whether `topic` came without its peer asking for it, as a keepalive does.
fn unasked<P: AsRef<[u8]>>(topic: &[u8], prefixes: &[P]) -> bool {
    !prefixes.iter().any(|p| topic.starts_with(p.as_ref()))
}

/// A peer on a link of [`STARVED_RATE`]: what it reads it holds in a queue and credits only
/// as the link would have delivered it; a frame's delay is when it leaves that queue less
/// when the counted peer received it.
fn starved_peer(
    ctx: &ac2_zmq::Context,
    endpoint: &str,
    prefixes: &[Vec<u8>],
    arrivals: &Arrivals,
    stop: &AtomicBool,
) -> Starved {
    let prefixes: Vec<&[u8]> = prefixes.iter().map(Vec::as_slice).collect();
    let sub = Sub::connect(ctx, endpoint, &prefixes);
    sub.set_window(STARVED_WINDOW);
    sub.auto_credit.set(false);
    let mut out = Starved::default();
    let mut link: VecDeque<(u32, String, u64)> = VecDeque::new();
    let (mut allowance, mut at) = (0.0f64, Instant::now());
    let counting = Instant::now() + Duration::from_secs(1);
    while !stop.load(Ordering::Relaxed) {
        if let Some(m) = sub.raw(Duration::from_millis(2)) {
            let parts: Vec<&[u8]> = m.iter().map(Vec::as_slice).collect();
            match decode_wire(&parts) {
                // A keepalive, which any peer gets once nothing was sent to it for a while, is
                // no frame of a topic it asked for and is not held back by the window.
                Ok(w) if !unasked(parts[0], &prefixes) => {
                    let bytes: usize = parts.iter().map(|p| p.len()).sum();
                    let topic = String::from_utf8_lossy(parts[0]).into_owned();
                    out.topics.insert(topic.clone());
                    link.push_back((ac2_proto::flow::frame_charge(bytes), topic, w.seq()));
                }
                // Outside the window: credited at once.
                _ => sub.credit_some(0, u32::MAX),
            }
        }
        allowance =
            (allowance + STARVED_RATE * at.elapsed().as_secs_f64()).min(f64::from(STARVED_WINDOW));
        at = Instant::now();
        while let Some((charge, ..)) = link.front()
            && f64::from(*charge) <= allowance
        {
            let (charge, topic, seq) = link.pop_front().unwrap();
            allowance -= f64::from(charge);
            sub.credit_some(charge, 0);
            let fast = arrivals.lock().unwrap().get(&(topic, seq)).copied();
            if let Some(t) = fast
                && Instant::now() > counting
            {
                out.delays.push(Instant::now().saturating_duration_since(t));
            }
        }
    }
    out
}

/// What one run sets up and receives.
struct Setup<'a> {
    /// Sample rate.
    fs: u32,
    meas: &'a [MeasConfig],
    /// Stream inputs.
    inputs: Vec<u16>,
    /// Pink noise out of output 0 (into every input on the fake rig).
    stimulus: bool,
    /// The subscriber's prefixes.
    prefixes: Vec<Vec<u8>>,
    fps: Option<u32>,
    /// A starved peer with the same prefixes beside the counted one.
    starved: bool,
}

fn run(meas: &[MeasConfig], seconds: f64) -> Sizes {
    run_with(
        &Setup {
            fs: FS,
            meas,
            inputs: vec![0, 1],
            stimulus: false,
            prefixes: vec![b"d/".to_vec(), b"ka".to_vec()],
            fps: None,
            starved: false,
        },
        seconds,
    )
    .0
}

fn run_with(setup: &Setup<'_>, seconds: f64) -> (Sizes, Option<Starved>) {
    init_log();
    let mut config = DaemonConfig::new(Arc::new(noisy_rig(setup.fs)), local_ipc());
    // The host's clock never decides a test: a synchronised clock, an RTC agreeing.
    config.system_clock = ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
        maxerror_us: 1000,
    });
    config.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
    // Never the user's session directory: a daemon clears its staging folder at start.
    config.session_dir = Some(
        std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("sessions-{}", std::process::id())),
    );
    if let Some(fps) = setup.fps {
        config.publish_fps = fps;
    }
    config.lease_expiry = Duration::from_secs(600);
    let h = Daemon::start(config).unwrap();
    let prefixes: Vec<&[u8]> = setup.prefixes.iter().map(Vec::as_slice).collect();
    let (mut c, sub) = connect(&h, &prefixes);
    c.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: setup.inputs.clone(),
            sample_rate_hz: Some(setup.fs),
            ..stream(false)
        },
    });
    for (i, m) in setup.meas.iter().enumerate() {
        c.ok(Command::MeasCreate { config: m.clone() });
        c.ok(Command::MeasStart {
            meas: MeasId(i as u32 + 1),
        });
    }
    if setup.stimulus {
        let lease_token = match c.ok(Command::GenAcquire {
            instance: ac2_proto::units::ClientInstance(1),
        }) {
            ReplyBody::Lease(l) => l.lease_token,
            other => panic!("{other:?}"),
        };
        c.arm_fire(
            lease_token,
            GeneratorSettings {
                signal: Signal::Pink,
                level: Dbfs(-20.0),
                band: None,
                outputs: vec![0],
            },
        );
    }
    let arrivals = Arrivals::default();
    let stop = Arc::new(AtomicBool::new(false));
    let starved = setup.starved.then(|| {
        let (ctx, endpoint) = (h.context().clone(), h.data_endpoint().to_owned());
        let (prefixes, arrivals, stop) = (setup.prefixes.clone(), arrivals.clone(), stop.clone());
        std::thread::spawn(move || starved_peer(&ctx, &endpoint, &prefixes, &arrivals, &stop))
    });
    // Let the averages fill before counting.
    std::thread::sleep(Duration::from_secs(2));
    while sub.raw(Duration::ZERO).is_some() {}
    let mut sizes = Sizes::new();
    // Every frame's parts, `[u32 count, (u32 len, bytes)…]` little-endian, appended to one
    // file per topic, for trying encodings offline.
    let dump = std::env::var_os("AC2_WIRE_DUMP").map(std::path::PathBuf::from);
    let (t0, c0) = (Instant::now(), cpu_s());
    while t0.elapsed() < Duration::from_secs_f64(seconds) {
        let Some(m) = sub.raw(Duration::from_millis(100)) else {
            continue;
        };
        let parts: Vec<&[u8]> = m.iter().map(Vec::as_slice).collect();
        // An idle peer's keepalive (see `starved_peer`) is not one of the counted topics.
        if let Ok(w) = decode_wire(&parts)
            && !unasked(parts[0], &setup.prefixes)
        {
            let topic = String::from_utf8_lossy(parts[0]).into_owned();
            if starved.is_some() {
                arrivals
                    .lock()
                    .unwrap()
                    .insert((topic.clone(), w.seq()), Instant::now());
            }
            let bytes: usize = parts.iter().map(|p| p.len()).sum();
            if let Some(dir) = &dump {
                use std::io::Write;
                let name = format!("{}.bin", topic.replace('/', "_"));
                let mut f = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join(name))
                    .unwrap();
                f.write_all(&(parts.len() as u32).to_le_bytes()).unwrap();
                for p in &parts {
                    f.write_all(&(p.len() as u32).to_le_bytes()).unwrap();
                    f.write_all(p).unwrap();
                }
            }
            let e = sizes.entry(topic).or_default();
            match w {
                WireFrame::Key(_) => {
                    e.keys += 1;
                    e.key_bytes += bytes as u64;
                }
                WireFrame::Delta(_) => {
                    e.deltas += 1;
                    e.delta_bytes += bytes as u64;
                }
            }
        }
    }
    let (c1, elapsed) = (cpu_s(), t0.elapsed().as_secs_f64());
    stop.store(true, Ordering::Relaxed);
    let starved = starved.map(|t| t.join().unwrap());
    let (cpu, jobs) = ((c1.0 - c0.0) / elapsed, (c1.1 - c0.1) / elapsed);
    let (mut frames, mut bytes) = (0, 0);
    for (topic, c) in &sizes {
        eprintln!(
            "{topic:>16}: {:>8} B/frame {:>5.1} frames/s {:>9.0} B/s; keyframes {:>4.1} % at {:>6} B, deltas {:>6} B",
            c.per_frame(),
            c.frames() as f64 / seconds,
            c.bytes() as f64 / seconds,
            c.key_share() * 100.0,
            c.per_key(),
            c.per_delta(),
        );
        frames += c.frames();
        bytes += c.bytes();
    }
    eprintln!(
        "{:>16}: {:>8.0} B/frame {:>5.1} frames/s {:>9.0} B/s = {:.2} Mbit/s (payload)",
        "total",
        bytes as f64 / frames.max(1) as f64,
        frames as f64 / seconds,
        bytes as f64 / seconds,
        bytes as f64 * 8.0 / seconds / 1e6,
    );
    eprintln!(
        "cpu {:.1} % of one core (measurement jobs {:.1} %)",
        cpu * 100.0,
        jobs * 100.0
    );
    if let Some(s) = &starved {
        let mut d = s.delays.clone();
        d.sort();
        let at = |q: f64| d.get(((d.len() as f64 - 1.0) * q) as usize).copied();
        eprintln!(
            "starved peer: {} frames over {} topics, delay median {:?} p95 {:?} max {:?}",
            d.len(),
            s.topics.len(),
            at(0.5),
            at(0.95),
            d.last()
        );
    }
    (sizes, starved)
}

/// Bytes of one live IR frame (6 144 points, `ir_linear` and `ir_etc`): about 19.5 kB with a
/// stimulus and 22.5 kB on the rig's noise alone; 34 kB with the linear IR in f32.
const IR_FRAME_BUDGET: u64 = 25_500;

fn spectrum(name: &str) -> MeasConfig {
    MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: name.into(),
        kind: MeasKind::Spectrum {
            config: SpectrumConfig::on_input(1),
        },
        stimulus: None,
    }
}

#[test]
fn slow_live_streams_stay_display_sized() {
    let sizes = run(
        &[
            transfer("tf"),
            spectrum("spec"),
            MeasConfig {
                scope: ac2_proto::model::MeasScope::Session,
                name: "rta".into(),
                kind: MeasKind::Rta {
                    config: RtaConfig::on_input(1, BandFraction::Third),
                },
                stimulus: None,
            },
            spl("spl", 1),
        ],
        3.0,
    );
    let per_frame = sizes["d/2/spec"].per_key();
    assert!(per_frame < 16_000, "spectrum keyframe {per_frame} B");
    let per_frame = sizes["d/1/ir"].per_key();
    assert!(per_frame < IR_FRAME_BUDGET, "ir keyframe {per_frame} B");
}

/// Daemon CPU for one default spectrum alone, printed (`--ignored --nocapture`).
#[test]
#[ignore = "measurement, not a check"]
fn spectrum_cpu() {
    run(&[spectrum("spec")], 10.0);
}

/// What the holds of a transfer, a default spectrum and a short one add, printed: bytes and
/// CPU without them, with the peak holds, and with the bands too (`--ignored --nocapture`).
#[test]
#[ignore = "measurement, not a check"]
fn hold_cost() {
    use ac2_proto::Topic;
    use ac2_proto::model::PeakMode;
    use ac2_proto::topic::HoldKind;
    for kinds in [&[][..], &[HoldKind::Peak], &HoldKind::ALL] {
        eprintln!("holds {kinds:?}");
        let mut meas = [transfer("tf"), spectrum("spec"), short_spectrum("short")];
        let mut prefixes = vec![b"d/".to_vec()];
        for (i, m) in meas.iter_mut().enumerate() {
            let meas = MeasId(i as u32 + 1);
            prefixes.extend(
                kinds
                    .iter()
                    .map(|&hold| Topic::Hold { meas, hold }.to_bytes()),
            );
            if !kinds.is_empty() {
                *m.kind.peak_mut().unwrap() = PeakMode::Hold;
            }
        }
        run_with(
            &Setup {
                fs: FS,
                meas: &meas,
                inputs: vec![0, 1, 2],
                stimulus: true,
                prefixes,
                fps: None,
                starved: false,
            },
            20.0,
        );
    }
}

/// What a pane drawing group delay adds to four transfer functions at 96 kHz, printed:
/// bytes and CPU without and with it (`--ignored --nocapture`).
#[test]
#[ignore = "measurement, not a check"]
fn group_delay_cost() {
    let meas: Vec<MeasConfig> = (1..=4u32)
        .map(|i| {
            let mut m = transfer(&format!("tf {i}"));
            if let MeasKind::Transfer { config } = &mut m.kind {
                config.measurement_input = ((i - 1) % 3 + 1) as u16;
            }
            m
        })
        .collect();
    for shown in [false, true] {
        eprintln!("group delay shown: {shown}");
        let mut prefixes: Vec<Vec<u8>> = (1..=4u32)
            .map(|i| format!("d/{i}/tf").into_bytes())
            .collect();
        if shown {
            prefixes.extend((1..=4u32).map(|i| format!("tf/{i}/group_delay").into_bytes()));
        }
        run_with(
            &Setup {
                fs: 96_000,
                meas: &meas,
                inputs: vec![0, 1, 2, 3],
                stimulus: true,
                prefixes,
                fps: Some(60),
                starved: false,
            },
            20.0,
        );
    }
}

/// What marking the peaks of every curve of four transfer functions and two spectra at
/// 96 kHz adds, and unwrapping the four phases beside it, printed: bytes and CPU
/// (`--ignored --nocapture`).
#[test]
#[ignore = "measurement, not a check"]
fn peaks_cost() {
    let mut meas: Vec<MeasConfig> = (1..=4u32)
        .map(|i| {
            let mut m = transfer(&format!("tf {i}"));
            if let MeasKind::Transfer { config } = &mut m.kind {
                config.measurement_input = ((i - 1) % 3 + 1) as u16;
            }
            m
        })
        .collect();
    meas.extend([spectrum("spec 1"), spectrum("spec 2")]);
    for (what, peaks, turns) in [
        ("the curves alone", false, false),
        ("with peaks", true, false),
        ("with peaks and phase turns", true, true),
    ] {
        eprintln!("{what}");
        let mut topics: Vec<String> = (1..=4).map(|i| format!("d/{i}/tf")).collect();
        topics.extend((5..=6).map(|i| format!("d/{i}/spec")));
        if peaks {
            topics.extend((1..=6).map(|i| format!("curve/{i}/peaks")));
        }
        if turns {
            topics.extend((1..=4).map(|i| format!("tf/{i}/phase_turns")));
        }
        run_with(
            &Setup {
                fs: 96_000,
                meas: &meas,
                inputs: vec![0, 1, 2, 3],
                stimulus: true,
                prefixes: topics.into_iter().map(String::into_bytes).collect(),
                fps: Some(60),
                starved: false,
            },
            20.0,
        );
    }
}

fn short_spectrum(name: &str) -> MeasConfig {
    let mut config = SpectrumConfig::on_input(2);
    config.resolution = ac2_proto::model::SpecResolution::Fixed { fft_len: 4096 };
    MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: name.into(),
        kind: MeasKind::Spectrum { config },
        stimulus: None,
    }
}

fn banded_spl(name: &str, input: u16) -> MeasConfig {
    let mut m = spl(name, input);
    if let MeasKind::Spl { config } = &mut m.kind {
        config.bands = Some(Box::new(BandLeqPreset::Finland545Lf.apply(None)));
    }
    m
}

/// The stream a remote client follows while tuning: measurement ids in creation order.
fn tuning_session() -> Vec<MeasConfig> {
    let tf = |name: &str, input: u16| {
        let mut m = transfer(name);
        if let MeasKind::Transfer { config } = &mut m.kind {
            config.measurement_input = input;
        }
        m
    };
    let spec_on = |name: &str, input: u16| MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: name.into(),
        kind: MeasKind::Spectrum {
            config: SpectrumConfig::on_input(input),
        },
        stimulus: None,
    };
    vec![
        tf("main L", 1),
        tf("main R", 2),
        tf("sub", 3),
        MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "avg".into(),
            kind: MeasKind::Math {
                config: MathConfig::power_average(
                    TraceOwner::Imported,
                    MathDomain::Transfer,
                    (1..=3).map(|m| Operand::Meas { meas: MeasId(m) }).collect(),
                ),
            },
            stimulus: None,
        },
        spec_on("spec 1", 1),
        spec_on("spec 2", 2),
        spec_on("spec 3", 3),
        short_spectrum("spec short"),
        MeasConfig {
            scope: ac2_proto::model::MeasScope::Session,
            name: "rta".into(),
            kind: MeasKind::Rta {
                config: RtaConfig::on_input(1, BandFraction::Third),
            },
            stimulus: None,
        },
        banded_spl("spl FOH", 1),
        banded_spl("spl stage", 2),
    ]
}

/// What the app subscribes to with the transfer and spectrum panes in view, no
/// per-measurement meters; `ir_view`: a transfer pane shows the first IR too.
fn ui_topics(ir_view: bool) -> Vec<Vec<u8>> {
    let mut t: Vec<String> = (1..=4).map(|m| format!("d/{m}/tf")).collect();
    if ir_view {
        t.push("d/1/ir".into());
    }
    t.extend((5..=8).map(|m| format!("d/{m}/spec")));
    t.push("d/9/rta".into());
    for m in [10, 11] {
        t.extend(["spl", "leq", "band_leq"].map(|s| format!("d/{m}/{s}")));
    }
    t.push("stream/levels".into());
    t.into_iter().map(String::into_bytes).collect()
}

fn session_sizes(fps: u32, seconds: f64, ir_view: bool, starved: bool) -> (Sizes, Option<Starved>) {
    let meas = tuning_session();
    run_with(
        &Setup {
            fs: FS,
            meas: &meas,
            inputs: vec![0, 1, 2, 3],
            stimulus: true,
            prefixes: ui_topics(ir_view),
            fps: Some(fps),
            starved,
        },
        seconds,
    )
}

/// The tuning stream at 60 frames per second stays far below what a Wi-Fi or VPN link
/// carries, with each transfer function sent as a delta on the one before and a keyframe
/// every half second (counting starts after the averages filled, past the first second).
/// A credit-starved peer subscribes to the same topics: the counted peer's budgets hold
/// beside it, and the starved one is served every topic, typically the window over its
/// rate behind the counted one and at most one rotation round more.
#[test]
fn slow_tuning_session_fits_a_remote_link() {
    let seconds = 4.0;
    let (sizes, starved) = session_sizes(60, seconds, true, true);
    let starved = starved.unwrap();
    let topics: BTreeSet<String> = sizes.keys().cloned().collect();
    assert_eq!(
        starved.topics, topics,
        "the starved peer is served every topic"
    );
    let mut d = starved.delays.clone();
    d.sort();
    assert!(d.len() > 100, "the starved peer got {} frames", d.len());
    // A credited frame waits on the link behind at most the window; before it was sent it
    // waited in its slot for its turn, at most one round of the rotation (a frame of each
    // topic). The slack is a busy machine's scheduling.
    let secs = |bytes: f64| Duration::from_secs_f64(bytes / STARVED_RATE);
    let slack = Duration::from_millis(50);
    let round: u64 = sizes.values().map(Count::per_frame).sum();
    let (median, p95) = (d[d.len() / 2], d[(d.len() - 1) * 95 / 100]);
    let window = secs(f64::from(STARVED_WINDOW));
    assert!(
        median <= window + slack,
        "the starved peer is {median:?} behind (median)"
    );
    let bound = secs(f64::from(STARVED_WINDOW) + round as f64) + slack;
    assert!(
        p95 <= bound,
        "the starved peer is {p95:?} behind (p95), bound {bound:?}"
    );
    let mbit = |ir: bool| {
        sizes
            .iter()
            .filter(|(topic, _)| ir || !topic.ends_with("/ir"))
            .map(|(_, c)| c.bytes() as f64)
            .sum::<f64>()
            * 8.0
            / seconds
            / 1e6
    };
    // The stream without the IR topic is what the app takes with no IR view: subscribing
    // one more topic changes no other. Live views send a frame per hop of whole device
    // periods near one display frame (about 60 a second each), so the eye sees sound as it
    // happens: that, not the link, sets the rate (2.7 Mbit/s here on Linux, 2.9 on Windows).
    assert!(mbit(false) < 3.2, "{:.2} Mbit/s", mbit(false));
    // The IR view adds its own topic, 12 frames a second (4.2 Mbit/s on Linux).
    assert!(
        mbit(true) < 6.0,
        "{:.2} Mbit/s with the IR view",
        mbit(true)
    );
    for (topic, c) in &sizes {
        if topic.ends_with("/tf") {
            // On the 720-column grid a transfer function is ≈ 2 700 B as a keyframe and
            // ≈ 1 350 B as a delta; the average (`d/4/tf`) also carries its operands' range
            // band (`range_lo`, `range_hi` as offsets from `mag`, `range_coh` in hundredths):
            // ≈ 4 440 B as a keyframe and ≈ 2 800 B as a delta on Linux. The device runs in
            // real time, so which hops a run catches differs from run to run and from
            // platform to platform, and the band's delta with it (3 141 B seen on Windows).
            // These guard against a codec regression, which costs tens of percent, not
            // against that spread: 25 % and 20 % over a plain one, 25 % over the average's
            // Linux sizes (11 % over the largest delta seen anywhere).
            let (key, delta) = if topic == "d/4/tf" {
                (5_550, 3_500)
            } else {
                (3_375, 1_620)
            };
            assert!(c.per_key() < key, "{topic}: keyframe {} B", c.per_key());
            assert!(c.per_delta() < delta, "{topic}: delta {} B", c.per_delta());
            assert!(
                c.key_share() < 0.10,
                "{topic}: {:.1} % keyframes",
                c.key_share() * 100.0
            );
        }
        if topic.ends_with("/spec") {
            assert!(c.per_frame() < 2_000, "{topic}: {} B", c.per_frame());
        }
        if topic.ends_with("/ir") {
            assert!(
                c.per_frame() < IR_FRAME_BUDGET,
                "{topic}: {} B",
                c.per_frame()
            );
        }
    }
}

/// Bytes a remote client receives in a tuning stream at 30 and 60 frames per second,
/// printed (`--ignored --nocapture`).
#[test]
#[ignore = "measurement, not a check"]
fn tuning_session_bytes() {
    for ir_view in [false, true] {
        for fps in [30, 60] {
            eprintln!("--- {fps} fps, IR view {ir_view}");
            session_sizes(fps, 10.0, ir_view, true);
        }
    }
}

/// Eight inputs, each with its own noise: every meter, correlation and loudness moves from
/// frame to frame, as on a rig with programme on every input.
fn levels_rig() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 8,
        outputs: 2,
        drive: FakeDrive::Thread(Pace::Realtime),
        seed: 11,
        input_noise_rms: 1e-2,
        ..FakeConfig::default()
    })
    .unwrap()
}

fn line(channel: u16) -> ac2_proto::model::InputSetup {
    ac2_proto::model::InputSetup {
        channel,
        kind: ac2_proto::model::InputKind::Line,
        pair: None,
    }
}

/// Counts every frame `s` holds now into `sizes`, until it holds none.
fn count_into(sizes: &mut Sizes, s: &Sub) {
    while let Some(m) = s.raw(Duration::from_millis(1)) {
        let parts: Vec<&[u8]> = m.iter().map(Vec::as_slice).collect();
        let Ok(w) = decode_wire(&parts) else {
            continue;
        };
        let bytes: u64 = parts.iter().map(|p| p.len() as u64).sum();
        let e = sizes
            .entry(String::from_utf8_lossy(parts[0]).into_owned())
            .or_default();
        match w {
            WireFrame::Key(_) => {
                e.keys += 1;
                e.key_bytes += bytes;
            }
            WireFrame::Delta(_) => {
                e.deltas += 1;
                e.delta_bytes += bytes;
            }
        }
    }
}

/// The input meters of eight line inputs (three pairs and two unpaired inputs: five
/// loudness sources) as an app (`stream/levels`, `stream/gonio`) and an admitted rig
/// (`source/levels`) receive them.
fn levels_sizes(seconds: f64) -> Sizes {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let rig_keys = KeyPair::generate().unwrap();
    let mut keys = AuthorizedKeys::new();
    keys.insert("rig-b", rig_keys.public, Role::Rig(2)).unwrap();
    let security = NetworkSecurity {
        server_key_file: dir.path().join("server.key"),
        authorized_clients_file: dir.path().join("authorized_clients"),
    };
    keys.save(&security.authorized_clients_file).unwrap();
    let h = Daemon::start(net_config(levels_rig(), security)).unwrap();
    let (mut c, app) = connect(&h, &[b"stream/levels", b"stream/gonio"]);
    c.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: (0..8).collect(),
            ..stream(false)
        },
    });
    let pair = |left: u16| ac2_proto::model::Pair {
        left,
        right: left + 1,
        name: None,
    };
    c.ok(Command::StreamInputs {
        inputs: (0..8).map(line).collect(),
        pairs: vec![pair(0), pair(2), pair(4)],
    });
    let rig = Sub::connect_with(
        h.context(),
        net_endpoints(&h).1.as_str(),
        &[b"source/levels"],
        Some(&CurveClient {
            keys: rig_keys,
            server_key: h.server_public_key().unwrap(),
        }),
        None,
    );
    // Let the short-term loudness and the correlation windows fill before counting.
    let t0 = Instant::now() + Duration::from_secs(3);
    while Instant::now() < t0 {
        count_into(&mut Sizes::new(), &app);
        count_into(&mut Sizes::new(), &rig);
    }
    let mut sizes = Sizes::new();
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs_f64(seconds) {
        count_into(&mut sizes, &app);
        count_into(&mut sizes, &rig);
    }
    for (topic, c) in &sizes {
        eprintln!(
            "{topic:>16}: {:>6} B/frame {:>5.1} frames/s {:>7.0} B/s; keyframes {:>4.1} % at {:>5} B, deltas {:>5} B",
            c.per_frame(),
            c.frames() as f64 / seconds,
            c.bytes() as f64 / seconds,
            c.key_share() * 100.0,
            c.per_key(),
            c.per_delta(),
        );
    }
    h.shutdown();
    sizes
}

/// With their readings in arrays the meter topics go as deltas between keyframes every
/// 500 ms: a rig's `source/levels` and an app's `stream/levels` well under their keyframes,
/// the goniometer's points (fresh every frame) about as their keyframes.
#[test]
fn slow_meter_topics_go_as_deltas() {
    let sizes = levels_sizes(4.0);
    for topic in ["source/levels", "stream/levels"] {
        let c = sizes[topic];
        assert!(c.per_delta() < 190, "{topic} delta {} B", c.per_delta());
        assert!(c.per_key() < 900, "{topic} keyframe {} B", c.per_key());
        assert!(c.key_share() < 0.25, "{topic} keyframes {}", c.key_share());
    }
    let g = sizes["stream/gonio"];
    assert!(g.per_frame() < 1_700, "stream/gonio {} B", g.per_frame());
    assert!(
        g.deltas > 0,
        "the goniometer's gains move as per-frame metadata"
    );
}

/// The meter topics of eight inputs, printed (`--ignored --nocapture`).
#[test]
#[ignore = "measurement, not a check"]
fn levels_bytes() {
    levels_sizes(10.0);
}
