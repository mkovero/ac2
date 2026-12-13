//! A remote input's row on the taking rig is its rig's own meters, from the `source/levels`
//! frames the link receives: that rig's max and over count, which a reset on the taking rig
//! leaves alone; the reading that rig's slot holds and the unit its meters read in; blank,
//! with the reason, once its frames stop or that rig captures the input no more.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::{Duration, Instant};

use ac2_proto::frame::{
    ClipFlags, FrameData, LevelAbsence, LoudnessSource, RemoteLevelState, StreamLevelsFrame,
};
use ac2_proto::model::{
    Ballistic, Detector, GeneratorSettings, InputKind, InputSetup, MeterFace, REMOTE_BASE,
    RemoteInput, Signal, StreamConfig,
};
use ac2_proto::units::{DbSpl, Dbfs, Dbtp, Hz, LeaseToken, Volts};
use ac2_proto::{Command, ReplyBody};
use ac2_zmq::{CurveClient, KeyPair};
use ac2d::Handle;
use common::*;

use crate::remote_inputs::{Paired, paired};

const T: Duration = Duration::from_secs(20);

fn levels_sub(h: &Handle, app: &KeyPair) -> Sub {
    Sub::connect_with(
        h.context(),
        net_endpoints(h).1.as_str(),
        &[b"stream/levels"],
        Some(&CurveClient {
            keys: app.clone(),
            server_key: h.server_public_key().unwrap(),
        }),
        None,
    )
}

/// The first stream meter frame within `within` satisfying `pred`.
fn levels(
    s: &Sub,
    what: &str,
    within: Duration,
    pred: impl FnMut(&StreamLevelsFrame) -> bool,
) -> StreamLevelsFrame {
    stamped(s, what, within, pred).1
}

/// [`levels`] with the audio sample it is stamped at.
fn stamped(
    s: &Sub,
    what: &str,
    within: Duration,
    mut pred: impl FnMut(&StreamLevelsFrame) -> bool,
) -> (u64, StreamLevelsFrame) {
    let mut got = None;
    s.frame(within, |f| match &f.data {
        FrameData::StreamLevels(l) if pred(l) => {
            got = Some((f.stamp.audio_sample.0, l.clone()));
            true
        }
        _ => false,
    });
    got.unwrap_or_else(|| panic!("no stream meter frame: {what}"))
}

/// Remote slot `slot`'s column: its index, and its state.
fn slot(f: &StreamLevelsFrame, slot: u16) -> (usize, RemoteLevelState) {
    let ch = REMOTE_BASE + slot;
    let k = f.meta.channels.iter().position(|&c| c == ch).unwrap();
    let r = f.meta.remote.iter().find(|r| r.channel == ch);
    (k, r.unwrap().state)
}

/// Slot 0's column.
fn remote(f: &StreamLevelsFrame) -> (usize, RemoteLevelState) {
    slot(f, 0)
}

fn live(f: &StreamLevelsFrame) -> bool {
    matches!(remote(f).1, RemoteLevelState::Live { .. })
}

fn reads(f: &StreamLevelsFrame) -> Option<Detector> {
    match remote(f).1 {
        RemoteLevelState::Live { reads, .. } => Some(reads),
        RemoteLevelState::Absent { .. } => None,
    }
}

fn absent(f: &StreamLevelsFrame, s: u16, why: LevelAbsence) -> bool {
    slot(f, s).1 == RemoteLevelState::Absent { reason: why }
}

/// Slot `s`'s column has no value, no over and no clip.
fn blank(f: &StreamLevelsFrame, s: u16) -> bool {
    let (k, _) = slot(f, s);
    [f.peak[k], f.rms[k], f.ppm[k], f.true_peak[k], f.max[k]]
        .iter()
        .all(|v| v.is_nan())
        && f.overs[k] == 0
        && f.clip[k] == ClipFlags::NONE
}

/// A −12 dBFS 1 kHz tone out of output 0 of the rig `c` drives: its input 1 hears it
/// ACOUSTIC_GAIN down. The lease, which lapses unless refreshed.
fn tone(c: &mut Client) -> LeaseToken {
    let lease = c.lease(Command::GenAcquire {
        instance: ac2_proto::units::ClientInstance(1),
    });
    c.arm_fire(
        lease.lease_token,
        GeneratorSettings {
            signal: Signal::Sine {
                freq: Hz(1000.0),
                on_bin: false,
            },
            level: Dbfs(-12.0),
            band: None,
            outputs: vec![0],
        },
    );
    lease.lease_token
}

fn set_levels(c: &mut Client, f: impl FnOnce(&mut Command)) -> ReplyBody {
    let mut cmd = Command::LevelsSet {
        base: c.state().rig.rev,
        ballistic: None,
        correlation_window: None,
        over_threshold: None,
        correlation_gate: None,
        loudness_target: None,
    };
    f(&mut cmd);
    c.call(cmd).unwrap()
}

fn ballistic(c: &mut Client, b: Ballistic) {
    set_levels(c, |cmd| {
        if let Command::LevelsSet { ballistic, .. } = cmd {
            *ballistic = Some(b);
        }
    });
}

/// Rig B's input 1, rig A's remote slot 0: an over on B shows on A's row with B's own count
/// and max; A's reset leaves them, B's clears them on both.
#[test]
fn a_remote_row_is_its_rigs_own_meters() {
    let Paired {
        _dir,
        app,
        a,
        b,
        mut ca,
        mut cb,
    } = paired();
    let sa = levels_sub(&a, &app);
    let sb = levels_sub(&b, &app);
    levels(&sa, "live", T, live);
    set_levels(&mut cb, |cmd| {
        if let Command::LevelsSet { over_threshold, .. } = cmd {
            *over_threshold = Some(Dbtp(-20.0));
        }
    });
    // Above the −20 dBTP threshold on B's input 1.
    tone(&mut cb);
    let n = levels(&sb, "B's over", T, |l| l.overs[1] >= 1).overs[1];
    // B's frames reach A 15 a second over a local link: a second is generous, and five
    // keep a slow CI host from failing what the frames would show.
    levels(&sa, "B's over on A", Duration::from_secs(5), |l| {
        let (k, _) = remote(l);
        live(l) && l.overs[k] >= n
    });
    // With the tone off B's max holds still: A's row then carries that value, not one
    // caught on the way up.
    cb.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    levels(&sb, "B quiet", T, |l| l.ppm[1] < -40.0);
    let fb = levels(&sb, "B settled", T, |_| true);
    let (n, max) = (fb.overs[1], fb.max[1]);
    levels(&sa, "B's settled max on A", T, |l| {
        let (k, _) = remote(l);
        live(l) && l.overs[k] == n && (l.max[k] - max).abs() < 0.01
    });

    // A's own reset: B's count is B's, so it stays.
    ca.ok(Command::LevelsReset {
        channels: Vec::new(),
    });
    // A frame without B's level says nothing of the count; a second must hold some.
    let until = Instant::now() + Duration::from_secs(1);
    let mut seen = 0;
    while Instant::now() < until {
        let f = levels(&sa, "after A's reset", T, |_| true);
        if live(&f) {
            let (k, _) = remote(&f);
            assert_eq!(f.overs[k], n, "A's reset touched B's count");
            seen += 1;
        }
    }
    assert!(
        seen > 0,
        "no frame of B's reached A in the second after A's reset"
    );
    // B's reset clears it on both.
    cb.ok(Command::LevelsReset {
        channels: Vec::new(),
    });
    levels(&sb, "B's reset", T, |l| l.overs[1] == 0);
    levels(&sa, "B's reset on A", T, |l| {
        let (k, _) = remote(l);
        live(l) && l.overs[k] == 0
    });
    a.shutdown();
    b.shutdown();
}

/// The row reads what B's slot holds, whatever A's ballistic.
#[test]
fn a_remote_row_reads_what_its_rigs_slot_holds() {
    let Paired {
        _dir,
        app,
        a,
        b,
        ca: _ca,
        mut cb,
    } = paired();
    let sa = levels_sub(&a, &app);
    levels(&sa, "live", T, live);
    // Type I is read as Type I. VU where B's input 1 (no line calibration) cannot read it
    // is B's true peak; a loudness ballistic too, with no loudness on A's row.
    ballistic(&mut cb, Ballistic::Type1);
    levels(&sa, "Type I on A", T, |l| reads(l) == Some(Detector::Type1));
    ballistic(&mut cb, Ballistic::Vu);
    levels(&sa, "VU on A", T, |l| reads(l) == Some(Detector::TruePeak));
    ballistic(&mut cb, Ballistic::Type1);
    levels(&sa, "Type I again", T, |l| {
        reads(l) == Some(Detector::Type1)
    });
    ballistic(&mut cb, Ballistic::Momentary);
    let f = levels(&sa, "loudness on A", T, |l| {
        reads(l) == Some(Detector::TruePeak)
    });
    assert!(
        !f.meta.sources.iter().any(|s| matches!(
            s.source,
            LoudnessSource::Input { channel } if channel == REMOTE_BASE
        )),
        "{:?}",
        f.meta.sources
    );
    a.shutdown();
    b.shutdown();
}

/// B's input 1 calibrated as a line input: A's row carries B's dBu full scale, and reads
/// B's VU, which B offers there.
#[test]
fn slow_a_remote_row_reads_in_its_rigs_units() {
    let Paired {
        _dir,
        app,
        a,
        b,
        ca: _ca,
        mut cb,
    } = paired();
    let sa = levels_sub(&a, &app);
    let f = levels(&sa, "uncalibrated", T, live);
    assert!(
        matches!(
            remote(&f).1,
            RemoteLevelState::Live {
                face: MeterFace::Dbfs,
                ..
            }
        ),
        "{:?}",
        remote(&f).1
    );
    cb.ok(Command::StreamInputs {
        inputs: vec![InputSetup {
            channel: 1,
            kind: InputKind::Line,
            pair: None,
        }],
        pairs: Vec::new(),
    });
    let lease = tone(&mut cb);
    let deadline = Instant::now() + T;
    let v_fs = loop {
        match cb.call(Command::CalLine {
            channel: 1,
            volts: Volts(1.2277),
        }) {
            Err(e) if e.msg.contains("not steady") || e.msg.contains("no tone") => {
                assert!(Instant::now() < deadline, "level never steady: {}", e.msg);
            }
            Ok(ReplyBody::LineCalibration(e)) => break e.line.v_fs.0,
            other => panic!("{other:?}"),
        }
        cb.ok(Command::GenRefresh { lease_token: lease });
        std::thread::sleep(Duration::from_millis(300));
    };
    // What B's own meters read in, from B's state: the dBu of its full-scale volts.
    let want = ac2_proto::cal::state_input_use(&cb.state(), 1).face();
    let dbu = 20.0 * (v_fs / 0.774_597).log10();
    match want {
        MeterFace::Dbu { full_scale } => {
            assert!((full_scale.0 - dbu).abs() < 0.01, "{full_scale:?} vs {dbu}");
        }
        other => panic!("{other:?}"),
    }
    ballistic(&mut cb, Ballistic::Vu);
    let f = levels(
        &sa,
        "B's VU in dBu",
        T,
        |l| matches!(remote(l).1, RemoteLevelState::Live { reads: Detector::Vu, face } if face == want),
    );
    assert_eq!(reads(&f), Some(Detector::Vu));
    a.shutdown();
    b.shutdown();
}

/// A mic calibration made on B while A takes its input: A's row reads in B's dB SPL from
/// then on, without either stream reopening.
#[test]
fn slow_a_remote_row_follows_a_calibration_made_mid_stream() {
    let Paired {
        _dir,
        app,
        a,
        b,
        ca: _ca,
        mut cb,
    } = paired();
    let sa = levels_sub(&a, &app);
    let f = levels(&sa, "uncalibrated", T, live);
    assert!(
        matches!(
            remote(&f).1,
            RemoteLevelState::Live {
                face: MeterFace::Dbfs,
                ..
            }
        ),
        "{:?}",
        remote(&f).1
    );
    // B's input 1, undeclared, is a mic: the tone on it stands in for a calibrator.
    let lease = tone(&mut cb);
    let deadline = Instant::now() + T;
    let sensitivity = loop {
        match cb.call(Command::CalSpl {
            channel: 1,
            mic: "M30".into(),
            calibrator_level: DbSpl(94.0),
            calibrator_freq: Hz(1000.0),
        }) {
            Err(e) if e.msg.contains("not steady") || e.msg.contains("no calibrator") => {
                assert!(Instant::now() < deadline, "level never steady: {}", e.msg);
            }
            Ok(ReplyBody::Calibration(e)) => break e.spl.sensitivity.0,
            other => panic!("{other:?}"),
        }
        cb.ok(Command::GenRefresh { lease_token: lease });
        std::thread::sleep(Duration::from_millis(300));
    };
    let f = levels(&sa, "B's dB SPL on A", T, |l| {
        matches!(
            remote(l).1,
            RemoteLevelState::Live {
                face: MeterFace::DbSpl { .. },
                ..
            }
        )
    });
    match remote(&f).1 {
        RemoteLevelState::Live {
            face: MeterFace::DbSpl { full_scale },
            ..
        } => assert!((full_scale.0 - sensitivity).abs() < 1e-9, "{full_scale:?}"),
        other => panic!("{other:?}"),
    }
    a.shutdown();
    b.shutdown();
}

/// B's stream stops: A's row goes blank within about a second and says why, and is live
/// again once B streams; the same across a pairing that goes and comes back.
#[test]
fn a_remote_row_goes_blank_without_its_rigs_frames() {
    let Paired {
        _dir,
        app,
        a,
        b,
        mut ca,
        mut cb,
    } = paired();
    let sa = levels_sub(&a, &app);
    let (live_at, _) = stamped(&sa, "live", T, live);

    cb.ok(Command::StreamClose);
    let (gone_at, f) = stamped(&sa, "absent", T, |l| {
        !matches!(remote(l).1, RemoteLevelState::Live { .. })
    });
    // The exact second is the unit tests'; here only that the row goes within a few
    // seconds of frames (stamped in A's samples), well before any link report would say.
    let gone = gone_at.saturating_sub(live_at);
    assert!(gone < 5 * u64::from(FS), "{gone} samples");
    assert!(blank(&f, 0), "{f:?}");
    let f = levels(&sa, "no stream", T, |l| {
        absent(l, 0, LevelAbsence::NoStream)
    });
    assert!(blank(&f, 0), "{f:?}");
    cb.ok(Command::StreamOpen {
        config: stream(false),
    });
    levels(&sa, "live again", T, live);

    // The pairing goes and comes back.
    let peer = ca.state().remote.peers[0].clone();
    ca.ok(Command::RigUnpair { rig_id: peer.rig });
    let f = levels(&sa, "link down", T, |l| {
        absent(l, 0, LevelAbsence::LinkDown)
    });
    assert!(blank(&f, 0), "{f:?}");
    ca.ok(Command::RigPair { peer });
    levels(&sa, "live after the link", T, live);
    a.shutdown();
    b.shutdown();
}

/// Two inputs of B on A's rows, each its own column; B reopened without one: that row says
/// it is not captured there, the other stays live.
#[test]
fn two_rows_of_one_rig_each_read_their_input() {
    let Paired {
        _dir,
        app,
        a,
        b,
        mut ca,
        mut cb,
    } = paired();
    let b_id = ca.state().remote.peers[0].rig;
    let input = |slot: u16, channel: u16| RemoteInput {
        slot,
        rig: b_id,
        rig_name: "rig-b".into(),
        channel,
    };
    ca.ok(Command::StreamClose);
    ca.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: vec![0, REMOTE_BASE, REMOTE_BASE + 1],
            remote_inputs: vec![input(0, 1), input(1, 0)],
            ..stream(false)
        },
    });
    let sa = levels_sub(&a, &app);
    let both = |l: &StreamLevelsFrame| {
        matches!(slot(l, 0).1, RemoteLevelState::Live { .. })
            && matches!(slot(l, 1).1, RemoteLevelState::Live { .. })
    };
    levels(&sa, "both live", T, both);
    tone(&mut cb);
    // The fake rig's input 0 is output 0 itself, its input 1 the acoustic path down: each
    // row reads its own.
    let near = |l: &StreamLevelsFrame, s: u16, want: f32| (l.peak[slot(l, s).0] - want).abs() < 1.0;
    levels(&sa, "each slot its own input", T, |l| {
        both(l) && near(l, 0, -18.0) && near(l, 1, -12.0)
    });

    cb.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    cb.ok(Command::StreamClose);
    cb.ok(Command::StreamOpen {
        config: StreamConfig {
            input_channels: vec![0],
            ..stream(false)
        },
    });
    let f = levels(&sa, "input 1 not captured on B", T, |l| {
        absent(l, 0, LevelAbsence::NotCaptured)
            && matches!(slot(l, 1).1, RemoteLevelState::Live { .. })
    });
    assert!(blank(&f, 0), "{f:?}");
    a.shutdown();
    b.shutdown();
}

/// B goes away while paired: A's row goes blank at once on the missing frames, and says the
/// link is down once A's link has seen it lost.
#[test]
fn slow_a_remote_row_says_its_link_is_lost() {
    let Paired {
        _dir,
        app,
        a,
        b,
        ca: _ca,
        cb: _cb,
    } = paired();
    let sa = levels_sub(&a, &app);
    levels(&sa, "live", T, live);
    b.shutdown();
    let f = levels(&sa, "absent", T, |l| {
        !matches!(remote(l).1, RemoteLevelState::Live { .. })
    });
    assert!(blank(&f, 0), "{f:?}");
    levels(&sa, "link down", Duration::from_secs(60), |l| {
        absent(l, 0, LevelAbsence::LinkDown)
    });
    a.shutdown();
}
