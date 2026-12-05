//! What every pane's tests use to check traces only (T): a status with a fault and a
//! notice up, and the words a scene draws besides its banners.

use crate::banner::{BannerRow, Status};
use crate::primitives::Scene;

/// Audio stopped (a fault) and a state file of another format set aside (a notice).
pub(crate) fn fault_and_notice() -> Status {
    Status {
        audio_stopped: Some(crate::audio::AudioStoppedText {
            banner: "AUDIO STOPPED · device not delivering".into(),
            detail: "reopening".into(),
            bar: String::new(),
            status: String::new(),
        }),
        file_damaged: Some(crate::autosave::DamageText {
            banner: "OTHER FORMAT · rig meters' logs".into(),
            detail: String::new(),
            note: String::new(),
            hover: String::new(),
        }),
        inputs: "Loop return → Room mic".into(),
        ..Status::default()
    }
}

/// The banners' headlines, in order.
pub(crate) fn banner_texts(banners: &[BannerRow]) -> Vec<&str> {
    banners.iter().map(|b| b.text.as_str()).collect()
}

/// Every label `scene` draws that is not a banner's headline or detail.
pub(crate) fn words<'a>(scene: &'a Scene, banners: &[BannerRow]) -> Vec<&'a str> {
    scene
        .layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|l| l.text.as_str()))
        .filter(|w| {
            !banners
                .iter()
                .any(|b| b.text == *w || b.detail.as_deref() == Some(*w))
        })
        .collect()
}

/// On the stage at traces only, only the fault's banner is up.
pub(crate) fn only_the_fault(banners: &[BannerRow]) {
    assert_eq!(
        banner_texts(banners),
        ["AUDIO STOPPED · device not delivering"]
    );
}

/// The texts of the topmost row: the caption, when no banner is up.
pub(crate) fn top_row(s: &crate::primitives::Scene) -> Vec<&str> {
    let labels = || s.layers.iter().flat_map(|l| &l.labels);
    let top = labels().map(|l| l.pos[1]).fold(f32::INFINITY, f32::min);
    labels()
        .filter(|l| l.pos[1] == top)
        .map(|l| l.text.as_str())
        .collect()
}

/// On the bare stage a banner stays only when it says the picture is not live or not
/// valid: every fault, and stale values; no other warning or notice.
#[test]
fn the_bare_stage_keeps_faults_and_stale() {
    use crate::banner::{BannerKind as K, Severity};
    let all = [
        K::DaemonNotResponding,
        K::AudioStopped,
        K::Clip,
        K::NoReference,
        K::CheckRouting,
        K::NoSignal,
        K::NoMathResult,
        K::Stale,
        K::MathIncomplete,
        K::OutputTimingJump,
        K::ClockDrift,
        K::BetweenRigs,
        K::LogNotSaved,
        K::NoDelayEstimate,
        K::BetweenRigsNote,
        K::FileDamaged,
        K::Headroom,
    ];
    // Decided per kind, so a new one does not build until it is: does it say the
    // picture is not live or not valid?
    let decided = |k: K| match k {
        K::DaemonNotResponding
        | K::AudioStopped
        | K::Clip
        | K::NoReference
        | K::CheckRouting
        | K::NoSignal
        | K::NoMathResult
        | K::Stale => true,
        K::MathIncomplete
        | K::OutputTimingJump
        | K::ClockDrift
        | K::BetweenRigs
        | K::LogNotSaved
        | K::NoDelayEstimate
        | K::BetweenRigsNote
        | K::FileDamaged
        | K::Headroom => false,
    };
    for k in all {
        assert_eq!(k.says_picture_not_live(), decided(k), "{k:?}");
        // Every fault says so, whatever else is decided.
        if k.severity() == Severity::Fault {
            assert!(decided(k), "{k:?}");
        }
    }
    // Through a scene: a stale picture keeps its STALE banner on the bare stage, the
    // notice beside it goes.
    let status = Status {
        frame_age_s: Some(60.0),
        audio_stopped: None,
        ..fault_and_notice()
    };
    let view = crate::ViewState {
        chrome: crate::view::PlotChrome::Bare,
        stage: true,
        ..crate::ViewState::default()
    };
    let s = crate::spectrum::spectrum_scene(
        &[],
        &status,
        &view,
        &crate::Theme::dark(),
        crate::primitives::Viewport::new(800.0, 400.0),
    );
    let texts = banner_texts(&s.banners);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].starts_with("STALE"), "{texts:?}");
}
