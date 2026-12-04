//! Each paired rig's newest `source/levels` frame, handed from its link's thread to the
//! stream meters, which read it at their own rate: a remote input's row is its rig's own
//! meters (peak, RMS, clip, ballistic slot, true peak, max and overs as that rig holds them),
//! never a meter run here on the joined feed, which has no true peak and no over count.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac2_proto::frame::{ClipFlags, LevelAbsence, SourceLevelsFrame};
use ac2_proto::model::{Detector, RemoteInput};
use ac2_proto::units::RigId;

/// A rig whose last frame is older than this has no level shown: its frames come 15 a
/// second, so a second is fifteen missing in a row, not one replaced under credit.
pub(crate) const FRESH: Duration = Duration::from_secs(1);

/// What one link last told.
#[derive(Default)]
struct Slot {
    /// The newest frame and when it came.
    frame: Option<(Arc<SourceLevelsFrame>, Instant)>,
    /// The link is up (as its last report said).
    up: bool,
    /// Whether the rig had a stream open at its last `source.state`; `None` before one.
    stream: Option<bool>,
}

/// The newest-frame slots of every link, shared by the links and the stream meters.
#[derive(Default)]
pub(crate) struct PeerLevels(Mutex<BTreeMap<RigId, Slot>>);

/// The remote inputs of a stream and where their rows are read from.
pub(crate) struct RemoteRows {
    pub(crate) inputs: Vec<RemoteInput>,
    pub(crate) peers: Arc<PeerLevels>,
}

impl RemoteRows {
    /// The column of each input at `now`.
    pub(crate) fn columns(&self, now: Instant) -> Vec<Column> {
        self.peers.columns(&self.inputs, now)
    }
}

/// A remote input's column this meter frame.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Column {
    Live {
        peak: f32,
        rms: f32,
        clip: ClipFlags,
        ppm: f32,
        true_peak: f32,
        max: f32,
        overs: u32,
        reads: Detector,
    },
    Absent(LevelAbsence),
}

impl PeerLevels {
    fn with(&self, rig: RigId, f: impl FnOnce(&mut Slot)) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f(g.entry(rig).or_default());
    }

    /// A frame of `rig` as it came at `now`.
    pub(crate) fn frame(&self, rig: RigId, f: Arc<SourceLevelsFrame>, now: Instant) {
        self.with(rig, |s| s.frame = Some((f, now)));
    }

    /// Whether the link to `rig` is up.
    pub(crate) fn link(&self, rig: RigId, up: bool) {
        self.with(rig, |s| s.up = up);
    }

    /// Whether `rig` has a stream open, as its `source.state` said.
    pub(crate) fn stream(&self, rig: RigId, open: bool) {
        self.with(rig, |s| s.stream = Some(open));
    }

    /// The column of each of `inputs` at `now`.
    pub(crate) fn columns(&self, inputs: &[RemoteInput], now: Instant) -> Vec<Column> {
        let g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        inputs
            .iter()
            .map(|i| column(g.get(&i.rig), i.channel, now))
            .collect()
    }
}

/// `channel` of the rig whose slot is `s`, at `now`.
fn column(s: Option<&Slot>, channel: u16, now: Instant) -> Column {
    let Some(s) = s else {
        return Column::Absent(LevelAbsence::LinkDown);
    };
    let fresh = s
        .frame
        .as_ref()
        .filter(|(_, at)| now.saturating_duration_since(*at) <= FRESH);
    let Some((f, _)) = fresh else {
        // The link's own report lags a loss by seconds, so a rig whose frames stopped with
        // the link still said up reads as no frame until the link says otherwise.
        return Column::Absent(if !s.up {
            LevelAbsence::LinkDown
        } else if s.stream == Some(false) {
            LevelAbsence::NoStream
        } else {
            LevelAbsence::NoFrame
        });
    };
    let Some(k) = f.meta.channels.iter().position(|&c| c == channel) else {
        return Column::Absent(LevelAbsence::NotCaptured);
    };
    let at = |v: &[f32]| v.get(k).copied().unwrap_or(f32::NAN);
    Column::Live {
        peak: at(&f.peak),
        rms: at(&f.rms),
        clip: f.clip.get(k).copied().unwrap_or(ClipFlags::NONE),
        ppm: at(&f.ppm),
        true_peak: at(&f.true_peak),
        max: at(&f.max),
        overs: f.overs.get(k).copied().unwrap_or(0),
        reads: f.meta.reads.get(k).copied().unwrap_or(Detector::TruePeak),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::frame::SourceLevelsMeta;
    use ac2_proto::model::Ballistic;

    fn frame() -> Arc<SourceLevelsFrame> {
        Arc::new(SourceLevelsFrame {
            meta: SourceLevelsMeta {
                channels: vec![0, 3],
                ballistic: Ballistic::Vu,
                pairs: Vec::new(),
                sources: Vec::new(),
                reads: vec![Detector::Vu, Detector::TruePeak],
                sample_rate_hz: 48_000,
                mark: None,
            },
            pair_levels: Vec::new(),
            loudness: Vec::new(),
            peak: vec![-10.0, -1.0],
            rms: vec![-20.0, -11.0],
            clip: vec![ClipFlags::NONE, ClipFlags::CLIP],
            ppm: vec![-12.0, -0.5],
            true_peak: vec![-9.5, -0.5],
            max: vec![-3.0, 0.4],
            overs: vec![0, 7],
        })
    }

    fn input(rig: u64, channel: u16) -> RemoteInput {
        RemoteInput {
            slot: 0,
            rig: RigId(rig),
            rig_name: "ketunkolo".into(),
            channel,
        }
    }

    /// The column is the source's own, its max and overs as its frame carries them, and its
    /// reading named by the source, not by a ballistic here.
    #[test]
    fn a_column_is_the_sources_own() {
        let p = PeerLevels::default();
        let t = Instant::now();
        p.link(RigId(1), true);
        p.frame(RigId(1), frame(), t);
        let c = p.columns(&[input(1, 3), input(1, 2), input(2, 0)], t);
        assert_eq!(
            c[0],
            Column::Live {
                peak: -1.0,
                rms: -11.0,
                clip: ClipFlags::CLIP,
                ppm: -0.5,
                true_peak: -0.5,
                max: 0.4,
                overs: 7,
                reads: Detector::TruePeak,
            }
        );
        assert_eq!(c[1], Column::Absent(LevelAbsence::NotCaptured));
        // A rig with no link here.
        assert_eq!(c[2], Column::Absent(LevelAbsence::LinkDown));
    }

    /// No frame for a second: absent, with the reason the link knows best.
    #[test]
    fn a_column_goes_absent_a_second_after_the_last_frame() {
        let p = PeerLevels::default();
        let t = Instant::now();
        p.link(RigId(1), true);
        p.frame(RigId(1), frame(), t);
        let at = |d: f64| p.columns(&[input(1, 0)], t + Duration::from_secs_f64(d))[0].clone();
        assert!(matches!(at(0.9), Column::Live { .. }));
        assert_eq!(at(1.1), Column::Absent(LevelAbsence::NoFrame));
        p.stream(RigId(1), false);
        assert_eq!(at(1.1), Column::Absent(LevelAbsence::NoStream));
        p.link(RigId(1), false);
        assert_eq!(at(1.1), Column::Absent(LevelAbsence::LinkDown));
        // The first frame after: live again.
        p.link(RigId(1), true);
        p.frame(RigId(1), frame(), t + Duration::from_secs(5));
        assert!(matches!(at(5.0), Column::Live { .. }));
    }
}
