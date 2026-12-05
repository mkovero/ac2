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
