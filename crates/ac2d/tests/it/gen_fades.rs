//! Route-set edits and claims across fades: a trim, a route removed or a route added fades
//! the whole slot out and back in; an output a generator left stays its own until its fade
//! has ended, so an arm by another generator waits for it and is then taken (or refused at
//! the bound, while a detection plays, or by a stop); a session load waits for the fades;
//! the graph connections follow every slot's outputs and drop one only after its fade.
//! Against the real daemon on a fake rig whose three outputs each loop back to an input of
//! their own, measured on the raw capture of those inputs.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::model::{
    BackendKind, DeviceId, GenKey, GenWhich, LoopbackRoute, RecordRequest, Route, StimSignal,
    StimSpec, StreamConfig,
};
use ac2_proto::units::{Db, Dbfs, Hz, LeaseToken, MeasId, Seconds};
use ac2_proto::{Command, ErrorCode, Reply, Request};
use ac2_traces::raw::{self, WavReader};
use ac2d::{Daemon, Handle};

use crate::common::*;

/// Input of each output's loop: output 0 → input 0 (the loopback), 1 → 2, 2 → 3.
const LOOP_IN: [u16; 3] = [0, 2, 3];
/// Peak of a sine at −20 dBFS (full scale is a sine of peak 1).
const A20: f32 = 0.1;

fn rig() -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 3,
        drive: FakeDrive::Manual,
        seed: 5,
        paths: (0..3)
            .map(|o| FakePath::loopback(o, LOOP_IN[usize::from(o)], LOOP_DELAY))
            .collect(),
        ..FakeConfig::default()
    })
    .unwrap()
}

struct Rig {
    h: Handle,
    c: Client,
    d: FakeDriver,
    backend: FakeBackend,
    rec: tempfile::TempDir,
}

/// A daemon on [`rig`] (its graph patched when `patch`), its stream open on every input and
/// output with the loopback on output 0.
fn start(name: &str, patch: bool) -> Rig {
    init_log();
    let backend = rig();
    if patch {
        backend.patch_graph();
    }
    let rec = tempfile::tempdir().unwrap();
    let mut cfg = config(backend.clone(), inproc(name));
    cfg.recording_dir = Some(rec.path().to_owned());
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _sub) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: vec![0, 1, 2, 3],
            output_channels: 3,
            loopback: Some(LoopbackRoute {
                output: 0,
                input: 0,
            }),
            ..stream(true)
        },
    });
    let d = driver(&backend);
    Rig {
        h,
        c,
        d,
        backend,
        rec,
    }
}

fn sine(hz: f64, routes: &[(u16, f64)]) -> StimSpec {
    StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(hz),
            on_bin: false,
            level: Dbfs(-20.0),
        },
        routes: routes
            .iter()
            .map(|&(output, trim)| Route {
                output,
                trim: Db(trim),
            })
            .collect(),
    }
}

/// A transfer measurement keeping `s` as its stimulus.
fn with_stim(c: &mut Client, name: &str, s: StimSpec) -> MeasId {
    let mut config = transfer(name);
    config.stimulus = Some(s);
    c.measurement(Command::MeasCreate { config }).id
}

/// Measurement `meas` now keeping `s`.
fn restim(c: &mut Client, meas: MeasId, s: StimSpec) {
    let mut config = c.meas(meas).config;
    config.stimulus = Some(s);
    c.update_ok(meas, config);
}

fn arm(token: LeaseToken, meas: MeasId) -> Command {
    arm_meas_cmd(token, meas)
}

fn fire(c: &mut Client, token: LeaseToken, meas: MeasId) {
    c.ok(Command::GenFire {
        lease_token: token,
        r#gen: GenKey::Meas { meas },
    });
}

fn record(c: &mut Client, name: &str) {
    c.ok(Command::RecStart {
        request: RecordRequest {
            inputs: LOOP_IN.to_vec(),
            name: Some(name.into()),
            max_duration: Seconds(30.0),
            max_bytes: None,
        },
    });
}

/// The recording `name` of [`LOOP_IN`]: each output's loop by stream sample, the stream
/// sample of the first frame.
fn recorded(dir: &Path, name: &str) -> ([Vec<f32>; 3], u64) {
    let s = raw::read_sidecar(dir, name).unwrap();
    let mut r = WavReader::open(&raw::audio_path(dir, name)).unwrap();
    let ch = usize::from(r.info().channels);
    assert_eq!(ch, 3);
    let frames = r.info().frames as usize;
    let mut all = vec![0.0f32; frames * ch];
    let mut got = 0;
    while got < frames {
        let n = r.read(&mut all[got * ch..]).unwrap();
        assert!(n > 0);
        got += n;
    }
    let first = raw::stream_sample_of(&s, 0);
    assert_eq!(
        raw::stream_sample_of(&s, frames as u64 - 1),
        first + frames as u64 - 1,
        "no discontinuity"
    );
    let chan = |c: usize| all.iter().skip(c).step_by(ch).copied().collect();
    ([chan(0), chan(1), chan(2)], first)
}

/// The largest sample-to-sample change of `x`.
fn largest_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

/// The largest change from one sample to the next a sine of `hz` and peak `a` makes.
fn sine_slope(hz: f64, a: f32) -> f32 {
    (2.0 * std::f64::consts::PI * hz / f64::from(FS)) as f32 * a
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

/// The quietest 1 ms window of `x`: its peak.
fn quietest_ms(x: &[f32]) -> f32 {
    x.windows(48).map(peak).fold(f32::INFINITY, f32::min)
}

/// Sends `cmd` without waiting for its reply.
fn send(c: &mut Client, cmd: Command) -> ac2_proto::units::RequestId {
    let id = c.next_id();
    c.send(&Request::new(id, cmd));
    id
}

/// The reply to `id`, driving `d` meanwhile.
fn reply_driving(c: &Client, d: &mut FakeDriver, id: ac2_proto::units::RequestId) -> Reply {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(r) = c.recv(Duration::from_millis(2)) {
            if r.id == id {
                return r;
            }
            continue;
        }
        assert!(Instant::now() < deadline, "no reply to {id:?}");
        d.run_blocks(1);
    }
}

/// A trim edit of a firing generator is a route-set change: the whole slot fades out to
/// silence (its untouched output with it) and back in at the new trim; neither output
/// ever steps.
#[test]
fn a_trim_edit_fades_the_whole_slot_with_no_step() {
    let mut r = start("fades-trim", false);
    let tok = r.c.acquire();
    let m = with_stim(&mut r.c, "M", sine(1000.0, &[(0, 0.0), (1, 0.0)]));
    record(&mut r.c, "trim");
    r.c.ok(arm(tok, m));
    fire(&mut r.c, tok, m);
    run(&mut r.d, 0.2);
    let edit = end_sample(&r.d);
    restim(&mut r.c, m, sine(1000.0, &[(0, 0.0), (1, -12.0)]));
    run(&mut r.d, 0.3);
    r.c.ok(Command::RecStop);

    let ([out0, out1, _], first) = recorded(r.rec.path(), "trim");
    let at = (edit + u64::from(LOOP_DELAY) - first) as usize;
    let slope = sine_slope(1000.0, A20) * 1.05;
    assert!(largest_step(&out0) < slope, "output 1 stepped");
    assert!(largest_step(&out1) < slope, "output 2 stepped");
    // Through silence on both outputs: the whole slot faded, not a ramp per route.
    for (o, x) in [&out0, &out1].iter().enumerate() {
        let q = quietest_ms(&x[at..at + 4800]);
        assert!(q < 0.02 * A20, "output {} faded to {q}", o + 1);
    }
    let before = peak(&out1[at - 4800..at]);
    let after = peak(&out1[out1.len() - 4800..]);
    assert!((before - A20).abs() < 0.01 * A20, "{before}");
    let trimmed = A20 * 10f32.powf(-12.0 / 20.0);
    assert!((after - trimmed).abs() < 0.01 * A20, "{after}");
    assert!((peak(&out0[out0.len() - 4800..]) - A20).abs() < 0.01 * A20);
    shutdown_driving(r.h, Some(r.d));
}

/// A route removed from a firing generator keeps its output until the fade has ended: an
/// arm of another generator on it waits (the daemon answering meanwhile), is taken once
/// the fade is done, and plays there with no overlap and no step.
#[test]
fn a_removed_route_frees_its_output_only_after_the_fade() {
    let mut r = start("fades-removed", false);
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[(0, 0.0), (1, 0.0)]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[(1, 0.0)]));
    record(&mut r.c, "removed");
    r.c.ok(arm(tok, a));
    fire(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    let edit = end_sample(&r.d);
    restim(&mut r.c, a, sine(1000.0, &[(0, 0.0)]));

    // Output 1 still carries A's fade (the device has not run since): B's arm waits.
    let id = send(&mut r.c, arm(tok, b));
    assert!(r.c.recv(Duration::from_millis(20)).is_none(), "B waits");
    let g = y.state().generator;
    assert!(
        g.gen_of(GenKey::Meas { meas: b }).is_none(),
        "not armed while it waits: {g:?}"
    );
    let reply = reply_driving(&r.c, &mut r.d, id);
    assert!(reply.result.is_ok(), "{:?}", reply.result);
    let g = r.c.state().generator;
    assert!(g.gen_of(GenKey::Meas { meas: b }).is_some(), "{g:?}");
    let fired = end_sample(&r.d);
    fire(&mut r.c, tok, b);
    run(&mut r.d, 0.3);
    r.c.ok(Command::RecStop);

    let ([out0, out1, _], first) = recorded(r.rec.path(), "removed");
    let at = (edit + u64::from(LOOP_DELAY) - first) as usize;
    let b_at = (fired + u64::from(LOOP_DELAY) - first) as usize;
    assert!(
        largest_step(&out1[..b_at]) < sine_slope(1000.0, A20) * 1.05,
        "A left output 2 without a step"
    );
    // A's fade starts at the edit's block and lasts 960 frames; B is fired only after.
    assert!(b_at > at + 960, "B taken before A's fade could end");
    assert!(
        peak(&out1[at + 960..b_at]) == 0.0,
        "A gone from output 2 before B was taken"
    );
    assert!(
        largest_step(&out1[b_at..]) < sine_slope(250.0, A20) * 1.05,
        "B starts with a fade"
    );
    assert!((peak(&out1[out1.len() - 4800..]) - A20).abs() < 0.01 * A20);
    assert!((peak(&out0[out0.len() - 4800..]) - A20).abs() < 0.01 * A20);
    shutdown_driving(r.h, Some(r.d));
}

/// The device stands still past the bound with an arm waiting: the old slot is cut and the
/// arm taken; when the device runs again only the new generator sounds there (the old slot
/// was cut, not left to finish its fade).
#[test]
fn a_waiting_arm_past_the_bound_is_taken_and_the_old_slot_resumes_silent() {
    let mut r = start("fades-bound", false);
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[(0, 0.0), (1, 0.0)]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[(1, 0.0)]));
    record(&mut r.c, "bound");
    r.c.ok(arm(tok, a));
    fire(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    let stall = end_sample(&r.d);
    restim(&mut r.c, a, sine(1000.0, &[(0, 0.0)]));
    let asked = Instant::now();
    r.c.ok(arm(tok, b));
    assert!(
        asked.elapsed() >= Duration::from_millis(40),
        "taken only at the bound"
    );
    fire(&mut r.c, tok, b);
    run(&mut r.d, 0.3);
    r.c.ok(Command::RecStop);
    let ([out0, out1, _], first) = recorded(r.rec.path(), "bound");
    let at = (stall + u64::from(LOOP_DELAY) - first) as usize;
    assert!(
        peak(&out1[at - 480..at]) > 0.9 * A20,
        "A played up to the stall"
    );
    // B fades in from zero: 5 % of its level 1 ms in, where A's tail would be near full.
    assert!(
        peak(&out1[at..at + 48]) < 0.06 * A20,
        "A's tail on output 2"
    );
    assert!(largest_step(&out1[at..]) < sine_slope(250.0, A20) * 1.05);
    assert!((peak(&out1[out1.len() - 4800..]) - A20).abs() < 0.01 * A20);
    // A, still firing, comes back on its own output.
    assert!((peak(&out0[out0.len() - 4800..]) - A20).abs() < 0.01 * A20);
    shutdown_driving(r.h, Some(r.d));
}

/// An arm waiting for a fade is not taken while a loopback detection plays: it would cut
/// the burst long after it was sent.
#[test]
fn a_waiting_arm_is_refused_while_a_detection_runs() {
    let mut r = start("fades-detect", false);
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[(1, 0.0)]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[(1, 0.0)]));
    r.c.ok(arm(tok, a));
    fire(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    r.c.ok(Command::GenStop {
        which: GenWhich::Gens {
            gens: vec![GenKey::Meas { meas: a }],
        },
    });
    let armed = send(&mut r.c, arm(tok, b));
    // Nothing is armed, so a detection may start: its own stream on the device is never
    // driven, so it plays nothing and runs until it is cut.
    let detect = send(
        &mut r.c,
        Command::StreamDetectLoopback {
            lease_token: tok,
            backend: BackendKind::Fake,
            input_device: DeviceId(ac2_audio::fake::FAKE_DEVICE_ID.into()),
            output_device: DeviceId(ac2_audio::fake::FAKE_DEVICE_ID.into()),
            output: 2,
            level: Dbfs(-30.0),
        },
    );
    // Served after both: the detection is under way.
    y.ok(Command::StreamStatus);
    let reply = reply_driving(&r.c, &mut r.d, armed);
    let e = reply.result.unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.msg.contains("detection"), "{e:?}");
    assert!(y.state().generator.generators.is_empty());
    y.ok(Command::GenStop {
        which: GenWhich::All,
    });
    let cut = reply_driving(&r.c, &mut r.d, detect);
    assert!(cut.result.is_err(), "the detection was cut");
    shutdown_driving(r.h, Some(r.d));
}

/// A session load waits for every generator's fade before the old measurements go: its
/// reply comes only once the device has played the fade, and nothing is armed or heard
/// after it.
#[test]
fn a_session_load_waits_for_the_fades() {
    let mut r = start("fades-load", false);
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[(0, 0.0), (1, 0.0)]));
    r.c.ok(arm(tok, a));
    fire(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    let id = send(&mut r.c, Command::FileNew { discard: true });
    assert!(r.c.recv(Duration::from_millis(15)).is_none(), "waits");
    let reply = reply_driving(&r.c, &mut r.d, id);
    assert!(reply.result.is_ok(), "{:?}", reply.result);
    let g = r.c.state().generator;
    assert!(g.generators.is_empty() && g.leases.is_empty(), "{g:?}");
    // The reopened stream plays nothing on the outputs A played.
    let mut d = driver(&r.backend);
    let m = r.c.measurement(Command::MeasCreate {
        config: spl("meter", LOOP_IN[1]),
    });
    r.c.ok(Command::MeasStart { meas: m.id });
    let mut meter = crate::stimulus::Meter {
        sub: Sub::connect(
            r.h.context(),
            r.h.data_endpoint(),
            &[format!("d/{}/levels", m.id.0).as_bytes()],
        ),
        seen_end: 0,
    };
    let _ = meter.level(&mut d, 0.1);
    let (p, _) = meter.level(&mut d, 0.2);
    assert_eq!(p, f32::NEG_INFINITY, "output 2 silent after the load");
    shutdown_driving(r.h, Some(d));
}

/// On a backend whose outputs are graph ports the connected outputs are the loopback's and
/// every slot's, and an output a slot left stays connected until its fade has ended.
#[test]
fn graph_connections_follow_every_slot_and_drop_after_the_fade() {
    let mut r = start("fades-graph", true);
    assert_eq!(
        r.backend.connected_outputs(),
        vec![0],
        "the loopback always"
    );
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[(1, 0.0)]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[(0, 0.0)]));
    r.c.ok(arm(tok, a));
    r.c.ok(arm(tok, b));
    assert_eq!(r.backend.connected_outputs(), vec![0, 1]);
    fire(&mut r.c, tok, a);
    run(&mut r.d, 0.1);

    // A moves from output 2 to 3: 2 stays connected through the fade.
    restim(&mut r.c, a, sine(1000.0, &[(2, 0.0)]));
    assert_eq!(r.backend.connected_outputs(), vec![0, 1, 2]);
    run(&mut r.d, 0.1);
    wait_connected(&r.backend, &[0, 2]);

    // B disarmed: the loopback output stays; A's stopped, 3 goes after its fade.
    r.c.ok(Command::GenStop {
        which: GenWhich::All,
    });
    assert_eq!(r.backend.connected_outputs(), vec![0, 2]);
    run(&mut r.d, 0.1);
    wait_connected(&r.backend, &[0]);
    shutdown_driving(r.h, Some(r.d));
}

fn wait_connected(b: &FakeBackend, want: &[u16]) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while b.connected_outputs() != want {
        assert!(
            Instant::now() < deadline,
            "connected {:?}, not {want:?}",
            b.connected_outputs()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
