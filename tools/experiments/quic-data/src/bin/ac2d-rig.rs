//! The real daemon on its fake backend, for two things: recording the session the replay
//! uses, and checking the harness's ZeroMQ path against real ac2d and real ac2-client.
//!
//! `ac2d-rig record <file> <seconds>`; `ac2d-rig serve <ip> <key dir> <seconds>`;
//! `ac2d-rig follow <ip> <key dir> <seconds> <json out>`. No audio device is opened.
#![allow(clippy::unwrap_used)]

#[path = "../../../../../crates/ac2d/tests/it/common/mod.rs"]
mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath, Pace};
use ac2_audio::{FakeBackend, FakeConfig};
use ac2_proto::model::{
    BandFraction, BandLeqPreset, GeneratorSettings, MathConfig, MathDomain, MeasConfig, MeasKind,
    MeasScope, Operand, RtaConfig, Signal, SpecResolution, SpectrumConfig, StreamConfig,
    TraceOwner,
};
use ac2_proto::units::{ClientInstance, Dbfs, MeasId};
use ac2_proto::{CodedFrame, Command, ReplyBody, Subscription, Topic, decode_wire};
use ac2_zmq::{AuthorizedKeys, CurveClient, KeyPair, PublicKey, Role, SecretKey};
use ac2d::{Daemon, DaemonConfig, Handle, NetworkSecurity};
use common::*;

fn comb(lag: usize) -> Vec<f32> {
    let mut fir = vec![0.0; lag + 1];
    fir[0] = 0.7;
    fir[lag] = 0.3;
    fir
}

/// The rig of `crates/ac2d/tests/wire_size.rs`: compensated paths through short combs, with
/// input noise, so high bands are noisy.
fn rig() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive: FakeDrive::Thread(Pace::Realtime),
        seed: 7,
        input_noise_rms: 1e-2,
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

fn meas(name: &str, kind: MeasKind) -> MeasConfig {
    MeasConfig {
        scope: MeasScope::Session,
        name: name.into(),
        kind,
        stimulus: None,
    }
}

/// The tuning session of docs/protocol.md §5.7.
fn session() -> Vec<MeasConfig> {
    let tf = |name: &str, input: u16| {
        let mut m = transfer(name);
        if let MeasKind::Transfer { config } = &mut m.kind {
            config.measurement_input = input;
        }
        m
    };
    let spec = |name: &str, input: u16| {
        meas(
            name,
            MeasKind::Spectrum {
                config: SpectrumConfig::on_input(input),
            },
        )
    };
    let banded = |name: &str, input: u16| {
        let mut m = spl(name, input);
        if let MeasKind::Spl { config } = &mut m.kind {
            config.bands = Some(Box::new(BandLeqPreset::Finland545Lf.apply(None)));
        }
        m
    };
    let mut short = SpectrumConfig::on_input(2);
    short.resolution = SpecResolution::Fixed { fft_len: 4096 };
    vec![
        tf("main L", 1),
        tf("main R", 2),
        tf("sub", 3),
        meas(
            "avg",
            MeasKind::Math {
                config: MathConfig::power_average(
                    TraceOwner::Imported,
                    MathDomain::Transfer,
                    (1..=3).map(|m| Operand::Meas { meas: MeasId(m) }).collect(),
                ),
            },
        ),
        spec("spec 1", 1),
        spec("spec 2", 2),
        spec("spec 3", 3),
        meas("spec short", MeasKind::Spectrum { config: short }),
        meas(
            "rta",
            MeasKind::Rta {
                config: RtaConfig::on_input(1, BandFraction::Third),
            },
        ),
        banded("spl FOH", 1),
        banded("spl stage", 2),
    ]
}

fn topics() -> Vec<String> {
    let mut t: Vec<String> = (1..=4).map(|m| format!("d/{m}/tf")).collect();
    t.extend((5..=8).map(|m| format!("d/{m}/spec")));
    t.push("d/9/rta".into());
    for m in [10, 11] {
        t.extend(["spl", "leq", "band_leq"].map(|s| format!("d/{m}/{s}")));
    }
    t.push("stream/levels".into());
    t
}

fn settle(config: &mut DaemonConfig, dir: &Path) {
    config.system_clock = ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
        maxerror_us: 1000,
    });
    config.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
    config.session_dir = Some(dir.join("sessions"));
    config.lease_expiry = Duration::from_secs(600);
}

fn start(h: &Handle) -> Client {
    let mut c = Client::connect(h.context(), h.ctrl_endpoint());
    c.state();
    c.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: vec![0, 1, 2, 3],
            sample_rate_hz: Some(FS),
            ..stream(false)
        },
    });
    for (i, m) in session().iter().enumerate() {
        c.ok(Command::MeasCreate { config: m.clone() });
        c.ok(Command::MeasStart {
            meas: MeasId(i as u32 + 1),
        });
    }
    let lease_token = match c.ok(Command::GenAcquire {
        instance: ClientInstance(1),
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
    c
}

fn scratch() -> PathBuf {
    let d = std::env::temp_dir().join(format!("quic-data-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn record(file: &Path, seconds: f64) {
    let dir = scratch();
    let mut config = DaemonConfig::new(Arc::new(rig()), local_ipc());
    settle(&mut config, &dir);
    let h = Daemon::start(config).unwrap();
    let _c = start(&h);
    let names = topics();
    let prefixes: Vec<&[u8]> = names.iter().map(|s| s.as_bytes()).collect();
    let sub = Sub::connect(h.context(), h.data_endpoint(), &prefixes);
    sub.set_window(256 * 1024);
    // The averages fill first.
    let t = Instant::now() + Duration::from_secs(6);
    let mut held: std::collections::HashMap<Topic, CodedFrame> = Default::default();
    let mut out = std::io::BufWriter::new(std::fs::File::create(file).unwrap());
    let (mut n, mut bytes) = (0u64, 0u64);
    while t.elapsed() < Duration::from_secs_f64(seconds) || Instant::now() < t {
        let Some(m) = sub.raw(Duration::from_millis(100)) else {
            continue;
        };
        let now = Instant::now();
        let parts: Vec<&[u8]> = m.iter().map(Vec::as_slice).collect();
        let Ok(w) = decode_wire(&parts) else { continue };
        let topic = w.topic();
        let f = w.apply(held.get(&topic)).expect("the local chain holds");
        if now >= t {
            quic_data::recording::put(&mut out, now - t, &f).unwrap();
            n += 1;
            bytes += parts.iter().map(|p| p.len() as u64).sum::<u64>();
        }
        held.insert(topic, f);
    }
    out.flush().unwrap();
    println!(
        "{n} frames, {:.2} Mbit/s of frames as the daemon sent them",
        bytes as f64 * 8.0 / seconds / 1e6
    );
    h.shutdown();
    let _ = std::fs::remove_dir_all(dir);
}

fn serve(ip: &str, keys: &Path, seconds: f64) {
    let dir = scratch();
    let client = KeyPair::generate().unwrap();
    let mut allowed = AuthorizedKeys::new();
    allowed
        .insert("follow", client.public, Role::Viewer)
        .unwrap();
    let security = NetworkSecurity {
        server_key_file: dir.join("server.key"),
        authorized_clients_file: dir.join("authorized_clients"),
    };
    allowed.save(&security.authorized_clients_file).unwrap();
    let mut config = net_config(rig(), security);
    settle(&mut config, &dir);
    config.network = ac2d::NetworkChoice::Fixed(ac2d::NetListen {
        bind: ac2d::NetBind::Addr {
            addr: ip.parse().unwrap(),
        },
        port: ac2d::NetPort::Port(48_620),
    });
    let h = Daemon::start(config).unwrap();
    let _c = start(&h);
    let _ = net_endpoints(&h);
    std::thread::sleep(Duration::from_secs(5));
    let text = format!(
        "{}\n{}\n{}\n",
        h.server_public_key().unwrap().to_z85(),
        client.public.to_z85(),
        client.secret.to_z85()
    );
    std::fs::write(keys.join("rig.tmp"), text).unwrap();
    std::fs::rename(keys.join("rig.tmp"), keys.join("rig")).unwrap();
    std::thread::sleep(Duration::from_secs_f64(seconds));
    h.shutdown();
    let _ = std::fs::remove_dir_all(dir);
}

fn follow(ip: &str, keys: &Path, seconds: f64, out: &Path) {
    let text = loop {
        match std::fs::read_to_string(keys.join("rig")) {
            Ok(t) => break t,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let k: Vec<&str> = text.lines().collect();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut cfg = ac2_client::ClientConfig::new(
            ac2_client::Endpoints {
                ctrl: format!("tcp://{ip}:48620"),
                data: format!("tcp://{ip}:48621"),
            },
            "quic-data follow",
        );
        cfg.curve = Some(CurveClient {
            keys: KeyPair {
                public: PublicKey::from_z85(k[1]).unwrap(),
                secret: SecretKey::from_z85(k[2]).unwrap(),
            },
            server_key: PublicKey::from_z85(k[0]).unwrap(),
        });
        cfg.record_arrivals = true;
        let c = ac2_client::Client::connect(cfg).await.unwrap();
        for t in topics() {
            c.subscribe(Subscription::Topic(Topic::parse(t.as_bytes()).unwrap()))
                .unwrap();
        }
        let t0 = Instant::now();
        let mut latest = ac2_client::Latest::default();
        let (mut frames, mut bytes, mut keys_n, mut refused) = (0u64, 0u64, 0u64, 0u64);
        while t0.elapsed() < Duration::from_secs_f64(seconds) {
            let _ = tokio::time::timeout(Duration::from_millis(100), c.data_changed()).await;
            c.latest_into(&mut latest).unwrap();
            for a in &latest.arrivals {
                frames += 1;
                bytes += a.bytes as u64;
                keys_n += u64::from(a.keyframe);
                refused += u64::from(a.stamp.is_none());
            }
        }
        let j = serde_json::json!({
            "seconds": t0.elapsed().as_secs_f64(), "frames": frames, "frame_bytes": bytes,
            "keyframes": keys_n, "not_applied": refused,
        });
        std::fs::write(out, j.to_string()).unwrap();
        println!("{j}");
    });
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let a: Vec<&str> = a.iter().map(String::as_str).collect();
    match a[1..] {
        ["record", file, s] => record(Path::new(file), s.parse().unwrap()),
        ["serve", ip, keys, s] => serve(ip, Path::new(keys), s.parse().unwrap()),
        ["follow", ip, keys, s, out] => {
            follow(ip, Path::new(keys), s.parse().unwrap(), Path::new(out));
        }
        _ => {
            eprintln!("see the head of src/bin/ac2d-rig.rs");
            std::process::exit(2);
        }
    }
}
