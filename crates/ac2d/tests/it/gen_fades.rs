//! Claims across fades: an output a generator left (stopped, deleted, a route removed by an
//! edit) stays its own until its fade has ended; an arm of another generator on it waits
//! for the fade and is then taken, or refused (by a stop of all, its lease's end, a session
//! load, the stream's close, a detection, as the second arm on one output, or at the
//! bound); a route-set edit fades the whole slot; a session load and a stream close wait
//! for the fades. Against the real daemon on a fake rig whose three outputs each loop back
//! to an input of their own, measured on the raw capture of those inputs.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::time::{Duration, Instant};

use ac2_audio::fake::{FakeDrive, FakePath};
use ac2_audio::{FakeBackend, FakeConfig, FakeDriver};
use ac2_proto::model::{
    BackendKind, DeviceId, GenKey, GenWhich, LoopbackRoute, RecordRequest, Route, StimSignal,
    StimSpec, StreamConfig,
};
use ac2_proto::units::{Db, Dbfs, Hz, LeaseToken, MeasId, RequestId, Seconds};
use ac2_proto::{Command, ErrorCode, ErrorDetail, ProtoError, Reply, ReplyBody, Request};
use ac2_traces::raw::{self, WavReader};
use ac2d::{Daemon, Handle};

use super::max_level::max_level_cmd;
use crate::common::*;

/// Input of each output's loop: output 0 → input 0 (the loopback), 1 → 2, 2 → 3.
const LOOP_IN: [u16; 3] = [0, 2, 3];
/// Peak of a sine at −20 dBFS (full scale is a sine of peak 1).
const A20: f32 = 0.1;
/// A fade's frames at [`FS`].
pub(super) const FADE: u64 = 960;

pub(super) struct Rig {
    pub(super) h: Handle,
    pub(super) c: Client,
    pub(super) d: FakeDriver,
    backend: FakeBackend,
    pub(super) rec: tempfile::TempDir,
}

/// A daemon on the three-loop rig, its stream open on every input and output with the
/// loopback on output 0.
pub(super) fn start(name: &str) -> Rig {
    init_log();
    let backend = FakeBackend::new(FakeConfig {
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
    .unwrap();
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

/// A −20 dBFS sine of `hz` on `outputs`, untrimmed.
fn sine(hz: f64, outputs: &[u16]) -> StimSpec {
    StimSpec {
        signal: StimSignal::Sine {
            freq: Hz(hz),
            on_bin: false,
            level: Dbfs(-20.0),
        },
        routes: outputs
            .iter()
            .map(|&output| Route {
                output,
                trim: Db(0.0),
            })
            .collect(),
    }
}

/// A transfer measurement keeping `s` as its stimulus.
pub(super) fn with_stim(c: &mut Client, name: &str, s: StimSpec) -> MeasId {
    let mut config = transfer(name);
    config.stimulus = Some(s);
    c.measurement(Command::MeasCreate { config }).id
}

/// Measurement `meas` keeping `s` from now: as an edit of its armed generator.
pub(super) fn restim(c: &mut Client, meas: MeasId, s: StimSpec) -> Result<(), ProtoError> {
    let mut config = c.meas(meas).config;
    config.stimulus = Some(s);
    c.update(meas, config).map(|_| ())
}

fn arm(token: LeaseToken, meas: MeasId) -> Command {
    arm_meas_cmd(token, meas)
}

fn fire(c: &mut Client, token: LeaseToken, meas: MeasId) {
    c.ok(Command::GenFire {
        lease_token: token,
        r#gen: GenKey::Meas { meas },
        detach: None,
    });
}

/// Armed and fired.
fn play(c: &mut Client, token: LeaseToken, meas: MeasId) {
    c.ok(arm(token, meas));
    fire(c, token, meas);
}

fn stop(c: &mut Client, meas: MeasId) {
    c.ok(Command::GenStop {
        which: GenWhich::Gens {
            gens: vec![GenKey::Meas { meas }],
        },
    });
}

pub(super) fn record(c: &mut Client, name: &str) {
    c.ok(Command::RecStart {
        request: RecordRequest {
            inputs: LOOP_IN.to_vec(),
            name: Some(name.into()),
            max_duration: Seconds(30.0),
            max_bytes: None,
        },
    });
}

/// The recording `name` of [`LOOP_IN`]: each output's loop, and the stream sample of its
/// first frame.
pub(super) fn recorded(dir: &Path, name: &str) -> ([Vec<f32>; 3], u64) {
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

/// The capture index of stream sample `at` on a loop.
pub(super) fn at_capture(at: u64, first: u64) -> usize {
    (at + u64::from(LOOP_DELAY) - first) as usize
}

/// The largest sample-to-sample change of `x`.
pub(super) fn largest_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0.0, |m, w| m.max((w[1] - w[0]).abs()))
}

/// The largest change from one sample to the next a sine of `hz` and peak `a` makes, with
/// 5 % to spare.
pub(super) fn sine_slope(hz: f64, a: f32) -> f32 {
    (2.0 * std::f64::consts::PI * hz / f64::from(FS)) as f32 * a * 1.05
}

pub(super) fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0, |m, v| m.max(v.abs()))
}

/// The quietest 1 ms window of `x`: its peak.
pub(super) fn quietest_ms(x: &[f32]) -> f32 {
    x.windows(48).map(peak).fold(f32::INFINITY, f32::min)
}

/// The reply to `id`, the device running one block every `every`: slower than the fade
/// bound wants, yet never standing still.
fn reply_pacing(c: &Client, d: &mut FakeDriver, id: RequestId, every: Duration) -> Reply {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(r) = c.recv(every) {
            if r.id == id {
                return r;
            }
            continue;
        }
        assert!(Instant::now() < deadline, "no reply to {id:?}");
        d.run_blocks(1);
    }
}

/// The state, asked after each of `waiting` and answered before them: the daemon's loop has served
/// every request sent before this one and looked at the fades since, with no timer in the
/// way (a timer may tick only every 15.6 ms, where the fade bound is about 51 ms).
fn state_before(c: &mut Client, waiting: &[RequestId]) -> ac2_proto::model::State {
    let id = c.next_id();
    c.send(&Request::new(id, Command::StateSnapshot));
    loop {
        let r = c.recv(Duration::from_secs(10)).expect("a snapshot");
        assert!(
            !waiting.contains(&r.id),
            "answered before the fade: {:?}",
            r.result
        );
        if r.id == id {
            let Ok(ReplyBody::Snapshot(s)) = r.result else {
                panic!("{:?}", r.result)
            };
            return s.state;
        }
    }
}

/// The reply to `id`, the device run one block per turn of the daemon's loop (each turn
/// forced by a request): faster than real time on any timer, so a wait on the audio ends
/// well inside its wall-clock bound.
fn reply_turning(c: &mut Client, d: &mut FakeDriver, id: RequestId) -> Reply {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(Instant::now() < deadline, "no reply to {id:?}");
        d.run_blocks(1);
        let turn = c.next_id();
        c.send(&Request::new(turn, Command::StateSnapshot));
        loop {
            let r = c.recv(Duration::from_secs(10)).expect("a reply");
            if r.id == id {
                return r;
            }
            if r.id == turn {
                break;
            }
        }
    }
}

/// The replies to `ids` in that order, the device not run meanwhile.
fn replies(c: &Client, ids: &[RequestId]) -> Vec<Reply> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut got: Vec<Reply> = Vec::new();
    while got.len() < ids.len() {
        assert!(Instant::now() < deadline, "replies to {ids:?}: {got:?}");
        if let Some(r) = c.recv(Duration::from_millis(5))
            && ids.contains(&r.id)
        {
            got.push(r);
        }
    }
    ids.iter()
        .map(|id| {
            let i = got.iter().position(|r| r.id == *id).unwrap();
            got.swap_remove(i)
        })
        .collect()
}

/// Refused as output `output` claimed by `owner`'s generator.
fn owned_by(e: &ProtoError, output: u16, owner: MeasId) {
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    assert_eq!(
        e.detail,
        Some(ErrorDetail::OutputOwned {
            output,
            owner: GenKey::Meas { meas: owner }
        }),
        "{e:?}"
    );
}

/// A route removed from a firing generator keeps its output until the fade has ended: an
/// arm of another generator on it waits (the daemon answering meanwhile), is taken once
/// the fade is done, and plays there with no overlap and no step.
#[test]
fn a_removed_route_frees_its_output_only_after_the_fade() {
    let mut r = start("fades-removed");
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[0, 1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1]));
    record(&mut r.c, "removed");
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    let edit = end_sample(&r.d);
    restim(&mut r.c, a, sine(1000.0, &[0])).unwrap();

    let id = send_cmd(&mut r.c, arm(tok, b));
    state_before(&mut r.c, &[id]);
    let g = y.state().generator;
    assert!(g.gen_of(GenKey::Meas { meas: b }).is_none(), "{g:?}");
    let reply = reply_turning(&mut r.c, &mut r.d, id);
    assert!(reply.result.is_ok(), "{:?}", reply.result);
    assert!(end_sample(&r.d) - edit >= FADE, "taken after the fade");
    let fired = end_sample(&r.d);
    fire(&mut r.c, tok, b);
    run(&mut r.d, 0.3);
    r.c.ok(Command::RecStop);

    let ([out0, out1, _], first) = recorded(r.rec.path(), "removed");
    let at = at_capture(edit, first);
    let b_at = at_capture(fired, first);
    assert!(largest_step(&out1[..b_at]) < sine_slope(1000.0, A20));
    // The whole slot faded out and back in on output 1, through silence.
    assert!(quietest_ms(&out0[at..at + 4800]) < 0.02 * A20);
    assert!(largest_step(&out0) < sine_slope(1000.0, A20));
    // Nothing on output 2 from A's fade's end to B's fire: no overlap.
    assert!(peak(&out1[at + FADE as usize..b_at]) == 0.0);
    assert!(largest_step(&out1[b_at..]) < sine_slope(250.0, A20));
    assert!((peak(&out1[out1.len() - 4800..]) - A20).abs() < 0.01 * A20);
    assert!((peak(&out0[out0.len() - 4800..]) - A20).abs() < 0.01 * A20);
    shutdown_driving(r.h, Some(r.d));
}

/// A route added to a firing generator fades the whole slot out and back in: no output
/// steps, the untouched one included.
#[test]
fn a_route_added_fades_the_whole_slot_with_no_step() {
    let mut r = start("fades-added");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[0]));
    record(&mut r.c, "added");
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    let edit = end_sample(&r.d);
    restim(&mut r.c, a, sine(1000.0, &[0, 1])).unwrap();
    run(&mut r.d, 0.3);
    r.c.ok(Command::RecStop);

    let ([out0, out1, _], first) = recorded(r.rec.path(), "added");
    let at = at_capture(edit, first);
    let slope = sine_slope(1000.0, A20);
    assert!(largest_step(&out0) < slope, "output 1 stepped");
    assert!(largest_step(&out1) < slope, "output 2 stepped");
    assert!(quietest_ms(&out0[at..at + 4800]) < 0.02 * A20);
    assert!(peak(&out1[..at]) == 0.0);
    assert!((peak(&out1[out1.len() - 4800..]) - A20).abs() < 0.01 * A20);
    assert!((peak(&out0[out0.len() - 4800..]) - A20).abs() < 0.01 * A20);
    shutdown_driving(r.h, Some(r.d));
}

/// An edit adding an output another generator plays, or one still fading out of a
/// generator that left it, is refused whole: the routes stay as they were.
#[test]
fn an_added_route_owned_refuses_the_whole_edit() {
    let mut r = start("fades-owned");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[0]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1]));
    let c = with_stim(&mut r.c, "C", sine(500.0, &[2]));
    play(&mut r.c, tok, a);
    r.c.ok(arm(tok, b));
    play(&mut r.c, tok, c);
    run(&mut r.d, 0.1);

    let e = restim(&mut r.c, a, sine(1000.0, &[0, 1])).unwrap_err();
    owned_by(&e, 1, b);
    stop(&mut r.c, c);
    let e = restim(&mut r.c, a, sine(1000.0, &[0, 2])).unwrap_err();
    owned_by(&e, 2, c);
    assert!(
        e.msg.contains("still fading out of the generator of C"),
        "{e:?}"
    );
    let routes = |r: &mut Rig| r.c.meas(a).config.stimulus.unwrap().outputs();
    assert_eq!(routes(&mut r), vec![0]);

    // Once C's fade has ended, output 3 is free.
    run(&mut r.d, 0.1);
    restim(&mut r.c, a, sine(1000.0, &[0, 2])).unwrap();
    assert_eq!(routes(&mut r), vec![0, 2]);
    shutdown_driving(r.h, Some(r.d));
}

/// A stopped generator's outputs are its own until the fade there has ended: an edit
/// naming one is refused with the stopped generator as owner, an arm waits.
#[test]
fn a_stopped_generators_output_is_owned_until_its_fade_ends() {
    let mut r = start("fades-stopped");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[2]));
    let c = with_stim(&mut r.c, "C", sine(500.0, &[1]));
    play(&mut r.c, tok, a);
    play(&mut r.c, tok, b);
    run(&mut r.d, 0.1);
    stop(&mut r.c, a);
    let e = restim(&mut r.c, b, sine(250.0, &[1, 2])).unwrap_err();
    owned_by(&e, 1, a);
    let id = send_cmd(&mut r.c, arm(tok, c));
    state_before(&mut r.c, &[id]);
    let reply = reply_turning(&mut r.c, &mut r.d, id);
    assert!(reply.result.is_ok(), "{:?}", reply.result);
    shutdown_driving(r.h, Some(r.d));
}

/// Generator A on output 2 stopped with the device standing still, so its fade has not
/// begun: B's arm on output 2 is sent and waits. The device is not run, so what follows
/// must come within the fade bound.
fn a_waiting_arm(name: &str) -> (Rig, LeaseToken, RequestId, MeasId) {
    let mut r = start(name);
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1]));
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.1);
    stop(&mut r.c, a);
    let id = send_cmd(&mut r.c, arm(tok, b));
    (r, tok, id, b)
}

/// What ends a waiting arm, sent under its lease's token.
type Ends = fn(LeaseToken) -> Command;

/// A waiting arm is refused by each of stop-all, its lease's end, a session load and the
/// stream's close, the refusal naming which.
#[test]
fn a_waiting_arm_is_refused_by_what_ends_it_naming_the_cause() {
    let cases: [(&str, Ends, &str); 4] = [
        (
            "fades-refuse-stop",
            |_| Command::GenStop {
                which: GenWhich::All,
            },
            "every generator was stopped",
        ),
        (
            "fades-refuse-lease",
            |t| Command::GenRelease { lease_token: t },
            "the stimulus lease was released",
        ),
        (
            "fades-refuse-load",
            |_| Command::FileNew { discard: true },
            "a session was loaded",
        ),
        (
            "fades-refuse-close",
            |_| Command::StreamClose,
            "the audio stream closed",
        ),
    ];
    for (name, ends, why) in cases {
        let (mut r, tok, armed, _) = a_waiting_arm(name);
        let then = send_cmd(&mut r.c, ends(tok));
        let got = replies(&r.c, &[armed, then]);
        let e = got[0].result.clone().unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused, "{name}");
        assert!(e.msg.contains(why), "{name}: {e:?}");
        assert!(got[1].result.is_ok(), "{name}: {:?}", got[1].result);
        let g = r.c.state().generator;
        assert!(g.generators.is_empty(), "{name}: {g:?}");
        shutdown_driving(r.h, Some(r.d));
    }
}

/// An arm waiting for a fade is not taken while a loopback detection plays: it would cut
/// the burst long after it was sent.
#[test]
fn a_waiting_arm_is_refused_while_a_detection_runs() {
    let (mut r, tok, armed, _) = a_waiting_arm("fades-detect");
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    // Nothing is armed, so a detection may start: its own stream on the device is never
    // driven, so it plays nothing and runs until it is cut.
    let detect = send_cmd(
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
    y.ok(Command::StreamStatus);
    let reply = reply_driving(&r.c, &mut r.d, armed);
    let e = reply.result.unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.msg.contains("a loopback detection began"), "{e:?}");
    assert!(y.state().generator.generators.is_empty());
    y.ok(Command::GenStop {
        which: GenWhich::All,
    });
    let cut = reply_driving(&r.c, &mut r.d, detect);
    assert!(cut.result.is_err(), "the detection was cut");
    shutdown_driving(r.h, Some(r.d));
}

/// An arm waiting for a fade may sound once it is taken: no raise of the max level until it
/// is settled, and a lowering below its level meanwhile refuses it.
#[test]
fn a_waiting_arm_holds_a_raise_and_is_refused_by_a_lowering() {
    let (mut r, _, armed, _) = a_waiting_arm("fades-max-level");
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    let e = y.call(max_level_cmd(-3.0)).unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
    y.ok(max_level_cmd(-40.0));
    let e = reply_driving(&r.c, &mut r.d, armed).result.unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.msg.contains("max level"), "{e:?}");
    assert!(y.state().generator.generators.is_empty());
    shutdown_driving(r.h, Some(r.d));
}

/// The fade over and the waiting arm not yet taken: the output is silent and nothing is
/// armed, but the arm is about to be, so a raise is refused all the same. The daemon takes
/// the arm within a few ms, so the moment is tried many times.
#[test]
fn a_waiting_arm_holds_a_raise_after_its_fade_too() {
    let mut r = start("fades-max-level-silent");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1]));
    let mut waited = 0;
    for _ in 0..20 {
        play(&mut r.c, tok, a);
        run(&mut r.d, 0.1);
        stop(&mut r.c, a);
        let armed = send_cmd(&mut r.c, arm(tok, b));
        state_before(&mut r.c, &[armed]);
        r.d.run_blocks(FADE.div_ceil(BLOCK as u64) + 2);
        let raise = send_cmd(&mut r.c, max_level_cmd(-3.0));
        let mut arm_ended = false;
        let raised = loop {
            let x = r.c.recv(Duration::from_secs(10)).expect("a reply");
            if x.id == raise {
                break x.result;
            }
            // Refused at its bound on a slow host: then nothing waits for the raise.
            arm_ended |= x.id == armed && x.result.is_err();
        };
        if arm_ended {
            r.c.ok(max_level_cmd(-10.0));
        } else {
            let e = raised.expect_err("raised over a waiting arm");
            assert_eq!(e.code, ErrorCode::Refused, "{e:?}");
            waited += 1;
        }
        r.c.ok(Command::GenStop {
            which: GenWhich::All,
        });
        run(&mut r.d, 0.1);
    }
    assert!(waited > 0, "no arm outlasted its fade");
    shutdown_driving(r.h, Some(r.d));
}

/// An arm that comes while a loopback detection plays cuts its burst and waits for a fade:
/// that detection, ending meanwhile, does not refuse it; it is taken once the fade ends.
#[test]
fn an_arm_that_cut_a_detection_is_taken_after_its_fade() {
    let mut r = start("fades-detect-cut");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1]));
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.1);
    stop(&mut r.c, a);
    // Its own stream on the device is never driven: it plays nothing until it is cut.
    let detect = send_cmd(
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
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    y.ok(Command::StreamStatus);
    let armed = send_cmd(&mut r.c, arm(tok, b));
    // The cut detection answers first, the arm once the fade has ended.
    let (mut cut, mut reply) = (None, None);
    let deadline = Instant::now() + Duration::from_secs(10);
    let pace = RealTime::new(&r.d);
    while cut.is_none() || reply.is_none() {
        assert!(Instant::now() < deadline, "{cut:?} {reply:?}");
        match r.c.recv(Duration::from_millis(2)) {
            Some(x) if x.id == detect => cut = Some(x),
            Some(x) if x.id == armed => reply = Some(x),
            Some(_) => {}
            None => r.d.run_blocks(pace.due(&r.d)),
        }
    }
    let reply = reply.unwrap();
    assert!(reply.result.is_ok(), "{:?}", reply.result);
    assert!(cut.unwrap().result.is_err(), "the detection was cut");
    shutdown_driving(r.h, Some(r.d));
}

/// An arm waiting on outputs 2 and 3, only 3 still fading, keeps output 2 for itself: a
/// later arm naming output 2 waits behind it and is refused once the first is taken.
#[test]
fn a_later_arm_waits_behind_a_waiting_arms_free_output() {
    let mut r = start("fades-behind");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[2]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1, 2]));
    let c = with_stim(&mut r.c, "C", sine(500.0, &[1]));
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.1);
    stop(&mut r.c, a);
    let first = send_cmd(&mut r.c, arm(tok, b));
    let later = send_cmd(&mut r.c, arm(tok, c));
    state_before(&mut r.c, &[first, later]);
    let one = reply_turning(&mut r.c, &mut r.d, first);
    assert!(one.result.is_ok(), "{:?}", one.result);
    let two = reply_turning(&mut r.c, &mut r.d, later);
    owned_by(&two.result.unwrap_err(), 1, b);
    shutdown_driving(r.h, Some(r.d));
}

/// A stop naming a generator whose arm waits for a fade ends that arm: refused, the cause
/// named, the generator not armed after the stop.
#[test]
fn a_named_stop_ends_its_generators_waiting_arm() {
    let (mut r, _tok, armed, b) = a_waiting_arm("fades-stop-named");
    let then = send_cmd(
        &mut r.c,
        Command::GenStop {
            which: GenWhich::Gens {
                gens: vec![GenKey::Meas { meas: b }],
            },
        },
    );
    let got = replies(&r.c, &[armed, then]);
    let e = got[0].result.clone().unwrap_err();
    assert_eq!(e.code, ErrorCode::Refused);
    assert!(e.msg.contains("its generator was stopped"), "{e:?}");
    assert!(got[1].result.is_ok(), "{:?}", got[1].result);
    r.d.run_blocks(16);
    let g = r.c.state().generator;
    assert!(g.gen_of(GenKey::Meas { meas: b }).is_none(), "{g:?}");
    shutdown_driving(r.h, Some(r.d));
}

/// Two arms waiting on one output: once the fade has ended the first is taken and the
/// second refused, the output now the first one's.
#[test]
fn of_two_arms_waiting_on_one_output_the_first_is_taken() {
    let (mut r, tok, first, b) = a_waiting_arm("fades-two");
    let c = with_stim(&mut r.c, "C", sine(500.0, &[1]));
    let second = send_cmd(&mut r.c, arm(tok, c));
    let one = reply_driving(&r.c, &mut r.d, first);
    assert!(one.result.is_ok(), "{:?}", one.result);
    let two = reply_driving(&r.c, &mut r.d, second);
    let e = two.result.unwrap_err();
    owned_by(&e, 1, b);
    shutdown_driving(r.h, Some(r.d));
}

/// An arm waiting for a fade is taken before a later arm of another client on the same
/// output, even when the later one arrives first after the fade has ended.
#[test]
fn a_waiting_arm_is_taken_ahead_of_a_later_arm() {
    let (mut r, _tok, waiting, b) = a_waiting_arm("fades-fair");
    let mut y = Client::connect(r.h.context(), r.h.ctrl_endpoint());
    let ytok = y.acquire();
    let c = with_stim(&mut y, "C", sine(500.0, &[1]));
    // The fade ends on the device (four blocks, one more to take the routes), and the
    // later arm follows at once, ahead of the loop's next look at the fades.
    r.d.run_blocks(8);
    let e = y.call(arm(ytok, c)).unwrap_err();
    owned_by(&e, 1, b);
    let reply = reply_driving(&r.c, &mut r.d, waiting);
    assert!(reply.result.is_ok(), "{:?}", reply.result);
    shutdown_driving(r.h, Some(r.d));
}

/// The device runs, but slower than the fade bound wants: an arm still waiting at the
/// bound is refused, and nothing is cut: the old generator's output never steps.
#[test]
fn a_waiting_arm_is_refused_at_the_bound() {
    let mut r = start("fades-bound");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[0, 1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1]));
    record(&mut r.c, "bound");
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    let edit = end_sample(&r.d);
    restim(&mut r.c, a, sine(1000.0, &[0])).unwrap();
    let asked = Instant::now();
    let id = send_cmd(&mut r.c, arm(tok, b));
    // One block every 25 ms: at the bound of about 51 ms the device has run (one or two
    // blocks), and the fade (960 frames, four blocks) is still under way.
    let reply = reply_pacing(&r.c, &mut r.d, id, Duration::from_millis(25));
    let e = reply.result.unwrap_err();
    owned_by(&e, 1, a);
    assert!(asked.elapsed() >= Duration::from_millis(40), "at the bound");
    let ran = end_sample(&r.d) - edit;
    assert!(ran > 0 && ran < FADE, "refused mid-fade: {ran} frames");
    run(&mut r.d, 0.2);
    r.c.ok(Command::RecStop);

    let ([out0, out1, _], first) = recorded(r.rec.path(), "bound");
    let at = at_capture(edit, first);
    let slope = sine_slope(1000.0, A20);
    assert!(largest_step(&out0) < slope, "output 1 stepped: a cut");
    assert!(largest_step(&out1) < slope, "output 2 stepped: a cut");
    assert!(peak(&out1[at + FADE as usize..]) == 0.0, "A left output 2");
    assert!((peak(&out0[out0.len() - 4800..]) - A20).abs() < 0.01 * A20);
    shutdown_driving(r.h, Some(r.d));
}

/// The device stands still past the bound with an arm waiting: the arm is refused and the
/// old slot cut, so the next arm is taken at once, and when the device runs again only
/// the new generator sounds there (the old slot never finishes its fade over it). The
/// cut's cost: the old generator, still firing on its other output, is cut there too and
/// left armed, no longer firing.
#[test]
fn a_new_arm_after_the_bound_plays_alone_when_the_callback_resumes() {
    let mut r = start("fades-stalled");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[0, 1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1]));
    record(&mut r.c, "stalled");
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    let stall = end_sample(&r.d);
    restim(&mut r.c, a, sine(1000.0, &[0])).unwrap();
    let asked = Instant::now();
    let e = r.c.call(arm(tok, b)).unwrap_err();
    owned_by(&e, 1, a);
    assert!(asked.elapsed() >= Duration::from_millis(40), "at the bound");
    r.c.ok(arm(tok, b));
    fire(&mut r.c, tok, b);
    run(&mut r.d, 0.3);
    r.c.ok(Command::RecStop);

    let ([out0, out1, _], first) = recorded(r.rec.path(), "stalled");
    let at = at_capture(stall, first);
    assert!(
        peak(&out1[at - 480..at]) > 0.9 * A20,
        "A played up to the stall"
    );
    // B fades in from zero: 5 % of its level 1 ms in, where A's tail would be near full.
    assert!(
        peak(&out1[at..at + 48]) < 0.06 * A20,
        "A's tail on output 2"
    );
    assert!(largest_step(&out1[at..]) < sine_slope(250.0, A20));
    assert!((peak(&out1[out1.len() - 4800..]) - A20).abs() < 0.01 * A20);
    assert!(peak(&out0[at..]) == 0.0, "output 1 cut");
    let g = r.c.state().generator;
    let a = g.gen_of(GenKey::Meas { meas: a }).unwrap();
    assert!(a.armed && !a.firing, "{a:?}");
    shutdown_driving(r.h, Some(r.d));
}

/// A session load waits for every generator's fade before the old measurements go: its
/// reply comes only once the device, running all along but slower than the bound wants,
/// has played the whole fade. The capture cannot show that fade (the loop reads no audio
/// while the stream reopens), so the reply's timing against the device's steps does.
#[test]
fn a_session_load_waits_for_the_fades() {
    let mut r = start("fades-load");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[0, 1]));
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.2);
    let asked = end_sample(&r.d);
    let id = send_cmd(&mut r.c, Command::FileNew { discard: true });
    // The load waits once it has stopped A: one block then, so the device has run before
    // the bound whatever the timer's tick.
    while state_before(&mut r.c, &[id])
        .generator
        .gen_of(GenKey::Meas { meas: a })
        .is_some_and(|v| v.firing)
    {}
    r.d.run_blocks(1);
    // Then one block every 30 ms: the fade outlasts the bound, and the device never stalls.
    let reply = reply_pacing(&r.c, &mut r.d, id, Duration::from_millis(30));
    assert!(reply.result.is_ok(), "{:?}", reply.result);
    let played = end_sample(&r.d) - asked;
    assert!(played >= FADE, "answered after the fade's frames: {played}");
    let g = r.c.state().generator;
    assert!(g.generators.is_empty() && g.leases.is_empty(), "{g:?}");
    drop(r.d);
    shutdown_driving(r.h, Some(driver(&r.backend)));
}

/// A session load that is refused stops nothing: refused while a generator fires, the
/// generator fires on.
#[test]
fn a_refused_load_leaves_the_generator_firing() {
    let mut r = start("fades-load-refused");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[1]));
    play(&mut r.c, tok, a);
    run(&mut r.d, 0.1);
    // The working state has unsaved changes (A): a new session without discarding them
    // is refused.
    let reply = call_driving(&mut r.c, &mut r.d, Command::FileNew { discard: false });
    let e = reply.unwrap_err();
    assert_eq!(e.code, ErrorCode::Conflict, "{e:?}");
    let g = r.c.state().generator;
    let v = g.gen_of(GenKey::Meas { meas: a }).expect("A armed");
    assert!(v.armed && v.firing, "{v:?}");
    assert!(!g.leases.is_empty(), "{g:?}");
    shutdown_driving(r.h, Some(r.d));
}

/// A stream close fades every slot before it closes: answered only once the device has
/// played the fade.
#[test]
fn stream_close_fades_every_slot() {
    let mut r = start("fades-close");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[0]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1, 2]));
    play(&mut r.c, tok, a);
    play(&mut r.c, tok, b);
    run(&mut r.d, 0.2);
    let asked = end_sample(&r.d);
    let reply = call_driving(&mut r.c, &mut r.d, Command::StreamClose);
    assert!(reply.is_ok(), "{reply:?}");
    let played = end_sample(&r.d) - asked;
    assert!(played >= FADE, "closed after the fade's frames: {played}");
    shutdown_driving(r.h, None);
}

/// A stop of every generator fades each slot on each output: no step anywhere, silence
/// after.
#[test]
fn stop_all_fades_every_slot() {
    let mut r = start("fades-stop-all");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[0]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1, 2]));
    record(&mut r.c, "stop-all");
    play(&mut r.c, tok, a);
    play(&mut r.c, tok, b);
    run(&mut r.d, 0.2);
    let stopped = end_sample(&r.d);
    r.c.ok(Command::GenStop {
        which: GenWhich::All,
    });
    run(&mut r.d, 0.2);
    r.c.ok(Command::RecStop);

    let (outs, first) = recorded(r.rec.path(), "stop-all");
    let at = at_capture(stopped, first);
    for (o, x) in outs.iter().enumerate() {
        assert!(
            largest_step(x) < sine_slope(1000.0, A20),
            "output {o} stepped"
        );
        assert!(peak(&x[at - 480..at]) > 0.9 * A20, "output {o} played");
        assert!(peak(&x[at + FADE as usize..]) == 0.0, "output {o} silent");
    }
    shutdown_driving(r.h, Some(r.d));
}

/// A generator stopped with its slot's routing queue full keeps its outputs until the
/// release went through on a later tick and the slot faded out: an arm on them waits and
/// is then taken.
#[test]
fn a_release_with_the_route_queue_full_is_retried() {
    let mut r = start("fades-queue");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[1]));
    r.c.ok(arm(tok, a));
    run(&mut r.d, 0.05);
    // The device stands still: four route changes fill the slot's queue.
    for outs in [&[1, 2][..], &[1], &[1, 2], &[1]] {
        restim(&mut r.c, a, sine(1000.0, outs)).unwrap();
    }
    stop(&mut r.c, a);
    let id = send_cmd(&mut r.c, arm(tok, b));
    state_before(&mut r.c, &[id]);
    let reply = reply_turning(&mut r.c, &mut r.d, id);
    assert!(reply.result.is_ok(), "{:?}", reply.result);
    fire(&mut r.c, tok, b);
    shutdown_driving(r.h, Some(r.d));
}

/// A measurement deleted while its generator fires keeps its outputs through the fade,
/// owned by a generator that no longer names it; free once the fade has ended.
#[test]
fn delete_while_firing_releases_claims_after_the_fade() {
    let mut r = start("fades-delete");
    let tok = r.c.acquire();
    let a = with_stim(&mut r.c, "A", sine(1000.0, &[1]));
    let b = with_stim(&mut r.c, "B", sine(250.0, &[2]));
    play(&mut r.c, tok, a);
    play(&mut r.c, tok, b);
    run(&mut r.d, 0.1);
    r.c.ok(Command::MeasDelete {
        meas: a,
        traces: ac2_proto::model::OwnedTraces::Delete,
    });
    let e = restim(&mut r.c, b, sine(250.0, &[1, 2])).unwrap_err();
    owned_by(&e, 1, a);
    assert!(e.msg.contains("a stopped generator"), "{e:?}");
    assert!(!e.msg.contains('A'), "{e:?}");
    run(&mut r.d, 0.1);
    restim(&mut r.c, b, sine(250.0, &[1, 2])).unwrap();
    shutdown_driving(r.h, Some(r.d));
}
