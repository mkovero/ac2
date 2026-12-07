use std::collections::BTreeMap;

use ac2_client::{Latest, TopicFrame};
use ac2_proto::frame::{ClipFlags, StreamLevelsFrame};
use ac2_proto::topic::Stream;
use ac2_proto::units::MeasId;
use ac2_proto::{Frame, FrameData};

use super::*;
use crate::conn::DataSnapshot;

fn frame(topic: Topic, seq: u64, peak: f32, stale: bool) -> TopicFrame {
    let mut stamp = ac2_proto::samples::stamp(None);
    stamp.seq = seq;
    TopicFrame {
        topic,
        frame: Arc::new(Frame {
            stamp,
            data: FrameData::StreamLevels(StreamLevelsFrame {
                meta: ac2_proto::frame::StreamLevelsMeta {
                    channels: vec![0],
                    ballistic: Default::default(),
                    pairs: vec![],
                    sources: vec![],
                    remote: Vec::new(),
                },
                peak: vec![peak],
                rms: vec![-30.0],
                clip: vec![ClipFlags::NONE],
                ppm: vec![f32::NEG_INFINITY; 1],
                true_peak: vec![f32::NEG_INFINITY; 1],
                max: vec![f32::NEG_INFINITY; 1],
                overs: vec![0; 1],
                pair_levels: vec![],
                loudness: vec![],
            }),
        }),
        received: Instant::now(),
        since_new: Duration::ZERO,
        age: Some(0.0),
        stale,
        broken: false,
    }
}

fn snap(frames: &[TopicFrame]) -> DataSnapshot {
    DataSnapshot {
        latest: Latest {
            frames: frames
                .iter()
                .map(|f| (f.topic.to_string().into(), f.clone()))
                .collect(),
            ..Latest::default()
        },
        grids: BTreeMap::new(),
        drained: Instant::now(),
    }
}

fn data(meas: u32, stream: Stream) -> Topic {
    Topic::Data {
        meas: MeasId(meas),
        stream,
    }
}

/// Only the panes drawing a changed topic are rebuilt: new content, a STALE flip, a
/// topic gone; a new `seq` with the same content rebuilds none (a transfer frame also
/// rebuilds the walk panes, which read their readiness from it). The input meters rebuild
/// only the Programme panes (the sidebar's meters are drawn every frame).
#[test]
fn new_frames_touch_the_panes_that_draw_them() {
    let tf = data(1, Stream::Tf);
    let spl = data(4, Stream::Spl);
    let old = snap(&[
        frame(tf, 1, -10.0, false),
        frame(spl, 1, -10.0, false),
        frame(Topic::StreamLevels, 1, -10.0, false),
    ]);
    let same = snap(&[
        frame(tf, 2, -10.0, false),
        frame(spl, 2, -10.0, false),
        frame(Topic::StreamLevels, 2, -11.0, false),
    ]);
    assert_eq!(
        data_touches(Some(&old), Some(&same)),
        vec![PaneKind::Programme]
    );
    let tf_new = snap(&[
        frame(tf, 2, -12.0, false),
        frame(spl, 1, -10.0, false),
        frame(Topic::StreamLevels, 1, -10.0, false),
    ]);
    assert_eq!(
        data_touches(Some(&old), Some(&tf_new)),
        vec![PaneKind::Transfer, PaneKind::Walk]
    );
    let spl_stale = snap(&[
        frame(tf, 1, -10.0, false),
        frame(spl, 1, -10.0, true),
        frame(Topic::StreamLevels, 1, -10.0, false),
    ]);
    assert_eq!(
        data_touches(Some(&old), Some(&spl_stale)),
        vec![PaneKind::Spl]
    );
    assert_eq!(data_touches(None, Some(&old)), PaneKind::ALL.to_vec());
}

/// Every motion in progress moves its panes on a tick, whatever else moves with it: the
/// Leq bars easing after their once-a-second reading never hold the spectrum glide.
#[test]
fn a_tick_moves_every_pane_in_motion() {
    assert!(tick_touches(false, false, false, false).is_empty());
    assert_eq!(
        tick_touches(false, true, true, false),
        vec![PaneKind::Spl, PaneKind::Spectrum]
    );
    assert_eq!(
        tick_touches(true, true, true, true),
        vec![
            PaneKind::Transfer,
            PaneKind::Spectrum,
            PaneKind::Distortion,
            PaneKind::Spl,
            PaneKind::Walk
        ]
    );
    assert_eq!(
        tick_touches(false, false, true, false),
        vec![PaneKind::Spectrum]
    );
    assert_eq!(
        tick_touches(false, false, false, true),
        vec![PaneKind::Walk]
    );
}

#[test]
fn a_daemon_on_this_computer_is_told_by_its_endpoint() {
    use super::daemons::on_this_computer;
    for here in [
        "ipc:///run/user/1000/ac2/ctrl.sock",
        "tcp://127.0.0.1:47820",
        "tcp://127.1.2.3:47820",
        "tcp://localhost:47820",
        "tcp://[::1]:47820",
        "tcp://0.0.0.0:47820",
        "tcp://[::]:47820",
        "tcp://[::ffff:127.0.0.1]:47820",
        "tcp://[::ffff:0.0.0.0]:47820",
        "tcp://*:47820",
    ] {
        assert!(on_this_computer(here), "{here}");
    }
    // Names and this computer's own network address are not looked up.
    for there in [
        "tcp://192.168.9.27:47820",
        "tcp://[fe80::1]:47820",
        "tcp://[::ffff:192.0.2.1]:47820",
        "tcp://pupu.local:47820",
    ] {
        assert!(!on_this_computer(there), "{there}");
    }
}
