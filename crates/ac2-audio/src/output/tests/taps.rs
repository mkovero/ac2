//! Output columns at the renderer: what a capture push appends is what the same callback's
//! render wrote, at every block size up to the scratch, and a larger block is dropped and
//! counted apart from ring drops rather than pushed with columns that are not the device's samples.

use super::*;
use crate::block::{BlockStamp, PushOutcome, transport};

/// A renderer whose outputs 2 and 0 are columns, room for blocks up to `max` frames.
fn tapped(port: GeneratorPort, max: usize) -> OutputRenderer {
    OutputRenderer::new(RendererConfig {
        source: OutputSource::Generator(port),
        output_channels: 3,
        sample_rate: RATE,
        max_level: MaxLevel::from_peak_db(-20.0).expect("level"),
        history: None,
        taps: OutputTaps::new(&[2, 0], max),
    })
    .0
}

fn capture_stamp(start: u64, frames: u32) -> BlockStamp {
    BlockStamp {
        start_sample: start,
        frames,
        flags: BlockFlags::NONE,
        callback_ns: 0,
        capture_ns: None,
    }
}

#[test]
fn columns_follow_the_block_size_and_a_block_past_the_scratch_is_dropped() {
    let (mut h, port) = slot0(&[0, 2]);
    let trimmed = Route {
        output: 2,
        trim: Gain::from_db(-6.0).expect("trim"),
    };
    h.set_routes(S0, &[Route::unity(0), trimmed])
        .expect("routes");
    play(&mut h, S0, Sine::new(1000.0, RATE, 0.2));
    let mut r = tapped(port, 512);
    // One input channel, then the two columns.
    let (mut p, mut c) = transport(3, 8192, 16);
    let mut at = 0u64;
    let mut buf = Vec::new();
    for frames in [64usize, 512, 300, 17, 512, 600, 128] {
        let out = run(&mut r, at, frames);
        let pushed = r
            .taps()
            .push_capture(&mut p, capture_stamp(at, frames as u32), 1, |f, _| f as f32);
        if frames > 512 {
            assert_eq!(pushed, PushOutcome::Dropped, "{frames} frames");
            let st = c.stats();
            assert_eq!((st.blocks_oversize, st.blocks_dropped), (1, 0));
        } else {
            assert_eq!(pushed, PushOutcome::Pushed, "{frames} frames");
            let hdr = c.pop_into(&mut buf).expect("block");
            assert_eq!((hdr.start_sample, hdr.frames as usize), (at, frames));
            for (f, o) in out.iter().enumerate() {
                assert_eq!(buf[f * 3], f as f32, "input first");
                assert_eq!(buf[f * 3 + 1], o[2], "column 0 is out 2");
                assert_eq!(buf[f * 3 + 2], o[0], "column 1 is out 0");
            }
            if frames == 128 {
                assert!(hdr.flags.contains(BlockFlags::DISCONTINUITY));
                assert!(
                    !hdr.flags.contains(BlockFlags::OVERFLOW),
                    "the ring had room"
                );
            }
        }
        at += frames as u64;
    }
    assert!(
        peak(buf.iter().skip(2).step_by(3).copied()) > 0.0,
        "the generator plays"
    );
}

#[test]
fn a_push_for_another_block_than_the_one_rendered_is_dropped() {
    let (_h, port) = slot0(&[0]);
    let mut r = tapped(port, 256);
    let (mut p, _c) = transport(3, 8192, 16);
    // Nothing rendered yet.
    assert_eq!(
        r.taps()
            .push_capture(&mut p, capture_stamp(0, 64), 1, |_, _| 0.0),
        PushOutcome::Dropped
    );
    run(&mut r, 0, 64);
    assert_eq!(
        r.taps()
            .push_capture(&mut p, capture_stamp(64, 64), 1, |_, _| 0.0),
        PushOutcome::Dropped
    );
    assert_eq!(
        r.taps()
            .push_capture(&mut p, capture_stamp(0, 64), 1, |_, _| 0.0),
        PushOutcome::Pushed
    );
}
