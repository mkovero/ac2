//! A remote input's row on the taking rig is its rig's own meters, from the `source/levels`
//! frames the link receives: that rig's max and over count, which a reset on the taking rig
//! leaves alone; the reading that rig's slot holds; blank, with the reason, once its frames
//! stop.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::{Duration, Instant};

use ac2_proto::frame::{
    ClipFlags, FrameData, LevelAbsence, LoudnessSource, RemoteLevelState, StreamLevelsFrame,
};
use ac2_proto::model::{Ballistic, Detector, GeneratorSettings, REMOTE_BASE, Signal};
use ac2_proto::units::{Dbfs, Dbtp, Hz};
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
    mut pred: impl FnMut(&StreamLevelsFrame) -> bool,
) -> StreamLevelsFrame {
    let f = s
        .frame(within, |f| match &f.data {
            FrameData::StreamLevels(l) => pred(l),
            _ => false,
        })
        .unwrap_or_else(|| panic!("no stream meter frame: {what}"));
    match f.data {
        FrameData::StreamLevels(l) => l,
        _ => unreachable!(),
    }
}

/// The remote input's column: its index, and its state.
fn remote(f: &StreamLevelsFrame) -> (usize, RemoteLevelState) {
    let k = f
        .meta
        .channels
        .iter()
        .position(|&c| c == REMOTE_BASE)
        .unwrap();
    let r = f.meta.remote.iter().find(|r| r.channel == REMOTE_BASE);
    (k, r.unwrap().state)
}

fn live(f: &StreamLevelsFrame) -> bool {
    matches!(remote(f).1, RemoteLevelState::Live { .. })
}

fn reads(f: &StreamLevelsFrame) -> Option<Detector> {
    match remote(f).1 {
        RemoteLevelState::Live { reads } => Some(reads),
        RemoteLevelState::Absent { .. } => None,
    }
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

/// Rig B's input 1, rig A's remote slot 0: an over on B shows on A's row within a second
/// with B's own count and max; A's reset leaves them, B's clears them on both; the row
/// reads what B's slot holds.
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
    // A −12 dBFS tone out of B's output 0: its input 1 hears it ACOUSTIC_GAIN down, above
    // the −20 dBTP threshold.
    let lease = cb.lease(Command::GenAcquire { force: false });
    cb.arm_fire(
        lease.lease_token,
        GeneratorSettings {
            signal: Signal::Sine { freq: Hz(1000.0) },
            level: Dbfs(-12.0),
            band: None,
            outputs: vec![0],
        },
    );
    let fb = levels(&sb, "B's over", T, |l| l.overs[1] >= 1);
    let t0 = Instant::now();
    let n = fb.overs[1];
    let fa = levels(&sa, "B's over on A", Duration::from_secs(1), |l| {
        let (k, _) = remote(l);
        live(l) && l.overs[k] == n
    });
    assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    let (k, _) = remote(&fa);
    assert!(
        (fa.max[k] - fb.max[1]).abs() < 0.5,
        "{} {}",
        fa.max[k],
        fb.max[1]
    );
    assert_eq!(reads(&fa), Some(Detector::TruePeak));
    cb.ok(Command::GenStop);
    levels(&sb, "B quiet", T, |l| l.ppm[1] < -40.0);

    // A's own reset: B's count is B's, so it stays.
    ca.ok(Command::LevelsReset {
        channels: Vec::new(),
    });
    let until = Instant::now() + Duration::from_secs(1);
    while Instant::now() < until {
        let f = levels(&sa, "after A's reset", T, |_| true);
        let (k, _) = remote(&f);
        assert_eq!(f.overs[k], n, "A's reset touched B's count");
    }
    // B's reset clears it on both.
    cb.ok(Command::LevelsReset {
        channels: Vec::new(),
    });
    levels(&sb, "B's reset", T, |l| l.overs[1] == 0);
    levels(&sa, "B's reset on A", Duration::from_secs(2), |l| {
        let (k, _) = remote(l);
        live(l) && l.overs[k] == 0
    });

    // VU on B, where its input 1 (no line calibration) cannot read it: true peak. Type I is
    // read as Type I, a loudness ballistic as the true peak with no loudness on A's row.
    ballistic(&mut cb, Ballistic::Vu);
    let f = levels(&sb, "B on VU", T, |l| l.meta.ballistic == Ballistic::Vu);
    assert_eq!(f.meta.ballistic, Ballistic::Vu);
    for _ in 0..15 {
        let f = levels(&sa, "VU on A", T, live);
        assert_eq!(reads(&f), Some(Detector::TruePeak));
    }
    ballistic(&mut cb, Ballistic::Type1);
    levels(&sa, "Type I on A", T, |l| reads(l) == Some(Detector::Type1));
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

/// B's stream stops: A's row goes blank within 1.5 s and says why, and is live again once
/// B streams; the same across a link that goes and comes back.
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
    levels(&sa, "live", T, live);
    let blank = |f: &StreamLevelsFrame| {
        let (k, _) = remote(f);
        [f.peak[k], f.rms[k], f.ppm[k], f.true_peak[k], f.max[k]]
            .iter()
            .all(|v| v.is_nan())
            && f.overs[k] == 0
            && f.clip[k] == ClipFlags::NONE
    };
    let absent = |f: &StreamLevelsFrame, why: Option<LevelAbsence>| match remote(f).1 {
        RemoteLevelState::Absent { reason } => why.is_none_or(|w| w == reason),
        RemoteLevelState::Live { .. } => false,
    };

    cb.ok(Command::StreamClose);
    let t0 = Instant::now();
    let f = levels(&sa, "absent", Duration::from_millis(1600), |l| {
        absent(l, None)
    });
    assert!(
        t0.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t0.elapsed()
    );
    assert!(blank(&f), "{f:?}");
    let f = levels(&sa, "no stream", T, |l| {
        absent(l, Some(LevelAbsence::NoStream))
    });
    assert!(blank(&f), "{f:?}");
    cb.ok(Command::StreamOpen {
        config: stream(false),
    });
    levels(&sa, "live again", T, live);

    // The link goes and comes back.
    let peer = ca.state().remote.peers[0].clone();
    ca.ok(Command::RigUnpair { rig_id: peer.rig });
    let f = levels(&sa, "link down", T, |l| {
        absent(l, Some(LevelAbsence::LinkDown))
    });
    assert!(blank(&f), "{f:?}");
    ca.ok(Command::RigPair { peer });
    levels(&sa, "live after the link", T, live);
    a.shutdown();
    b.shutdown();
}
