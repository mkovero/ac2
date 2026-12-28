//! The fake rig the tests measure.

use ac2_audio::fake::{FakeDrive, FakeFault, FakePath};
use ac2_audio::{FakeBackend, FakeConfig};

use super::*;

/// The fake rig: output 0 feeds a loopback cable into input 0 and an acoustic path (delay,
/// gain, a little noise) into input 1.
pub fn rig(drive: FakeDrive) -> FakeBackend {
    rig_with(drive, Vec::new())
}

/// [`rig`] on a manual drive whose output is silent on its way to the inputs for `seconds`
/// from `at_s` on: programme that pauses while the measurement runs on.
pub fn pausing_rig(at_s: u64, seconds: u32) -> FakeBackend {
    let fault = FakeFault::MuteOutput {
        at_output_sample: at_s * u64::from(FS),
        frames: seconds * FS,
    };
    rig_with(FakeDrive::Manual, vec![fault])
}

fn rig_with(drive: FakeDrive, faults: Vec<FakeFault>) -> FakeBackend {
    FakeBackend::new(FakeConfig {
        faults,
        sample_rate: FS,
        block_frames: BLOCK,
        inputs: 4,
        outputs: 2,
        drive,
        seed: 7,
        paths: vec![
            FakePath::loopback(0, 0, LOOP_DELAY),
            FakePath::acoustic(0, 1, LOOP_DELAY + ACOUSTIC_DELAY, vec![ACOUSTIC_GAIN], 1e-5),
        ],
        ..FakeConfig::default()
    })
    .unwrap()
}
