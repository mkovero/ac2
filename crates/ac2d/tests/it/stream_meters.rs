//! The stream meters metered on several workers read as one: every input of a fake device
//! playing a known sine on each ([`InputContent::Tones`]) reads that sine's level in its
//! true-peak and ballistic columns, in every frame, at a few inputs and at 64.
//!
//! The tones' levels repeat every eight device inputs and the workers' groups start on
//! multiples of eight, so in device order two groups swapped would read the same. The
//! stream therefore captures the 64 inputs in an order whose level steps once every eight
//! positions: each group reads levels no other group does.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::time::Duration;

use ac2_audio::fake::{FakeBackend, FakeConfig, FakeDrive, InputContent, Pace, tone_dbfs};
use ac2_proto::frame::{FrameData, StreamLevelsFrame};
use ac2_proto::{Command, Subscription};
use ac2d::Daemon;
use common::*;

fn tones(inputs: u16) -> FakeBackend {
    FakeBackend::new(FakeConfig {
        sample_rate: FS,
        block_frames: BLOCK,
        inputs,
        outputs: 2,
        input_content: InputContent::Tones,
        drive: FakeDrive::Thread(Pace::Realtime),
        ..FakeConfig::default()
    })
    .unwrap()
}

/// Ten consecutive meter frames once the meters have settled: each carries every input of
/// `channels`, in that order, each reads its tone's level, and the frames follow each
/// other in audio time.
fn tones_read_their_levels(inputs: u16, channels: Vec<u16>) {
    init_log();
    let name = unique(&format!("stream-meters-{inputs}"));
    let h = Daemon::start(config(tones(inputs), inproc(&name))).unwrap();
    let (mut c, s) = connect(&h, &[&Subscription::InputMeters.prefix()]);
    let mut cfg = stream(false);
    cfg.input_channels = channels.clone();
    c.ok(Command::StreamOpen { config: cfg });
    let level = |f: &StreamLevelsFrame, i: usize| {
        let want = tone_dbfs(f.meta.channels[i]) as f32;
        (f.true_peak[i] - want).abs() < 0.3 && (f.ppm[i] - want).abs() < 0.3
    };
    let settled = s
        .frame(Duration::from_secs(10), |f| match &f.data {
            FrameData::StreamLevels(l) => (0..l.true_peak.len()).all(|i| level(l, i)),
            _ => false,
        })
        .expect("a frame with every input at its tone's level");
    let mut last = settled.stamp.audio_sample.0;
    for n in 0..10 {
        let f = s
            .frame(Duration::from_secs(5), |f| {
                matches!(f.data, FrameData::StreamLevels(_))
            })
            .expect("stream meter frame");
        let FrameData::StreamLevels(l) = &f.data else {
            unreachable!()
        };
        assert_eq!(l.meta.channels, channels);
        assert_eq!(l.true_peak.len(), usize::from(inputs));
        assert_eq!(l.ppm.len(), usize::from(inputs));
        for i in 0..usize::from(inputs) {
            assert!(
                level(l, i),
                "frame {n}, input {i}: true peak {}, ppm {}, tone {} dBFS",
                l.true_peak[i],
                l.ppm[i],
                tone_dbfs(l.meta.channels[i])
            );
        }
        // Newer audio than the previous frame; a loaded runner may space them widely.
        let at = f.stamp.audio_sample.0;
        assert!(at > last, "frame {n} at {at}, the one before at {last}");
        last = at;
    }
    drop(c);
    h.shutdown();
}

#[test]
fn four_inputs_read_their_tones() {
    tones_read_their_levels(4, (0..4).collect());
}

#[test]
fn sixty_four_inputs_read_their_tones() {
    // Position i captures device input 8·(i mod 8) + i/8: its level, −12 − 4·(i/8) dBFS,
    // steps every eight positions.
    let channels: Vec<u16> = (0..64).map(|i| 8 * (i % 8) + i / 8).collect();
    assert!(
        channels
            .chunks(16)
            .map(|g| g.iter().map(|&c| c % 8).collect::<Vec<_>>())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == 4,
        "every group of sixteen reads its own levels"
    );
    tones_read_their_levels(64, channels);
}
