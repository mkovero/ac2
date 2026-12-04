//! Each paired rig's newest `source/levels` frame, handed from its link's thread to the
//! stream meters, which read it at their own rate: a remote input's row is its rig's own
//! meters (peak, RMS, clip, ballistic slot, true peak, max and overs as that rig holds them),
//! never a meter run here on the joined feed, which has no true peak and no over count.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ac2_proto::frame::{ClipFlags, LevelAbsence, SourceLevelsFrame};
use ac2_proto::model::{Detector, MeterFace, RemoteInput};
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
    /// The link writing this slot; another's late word is dropped.
    run: u64,
}

/// The newest-frame slots of every link, shared by the links and the stream meters.
#[derive(Default)]
pub(crate) struct PeerLevels(Mutex<(BTreeMap<RigId, Slot>, u64)>);

/// One link's right to write its rig's slot, from [`PeerLevels::begin`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct LinkRun {
    rig: RigId,
    run: u64,
}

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
        face: MeterFace,
    },
    Absent(LevelAbsence),
}

impl PeerLevels {
    /// `f` on the slot `l` owns; nothing when a newer link has begun.
    fn with<R>(&self, l: LinkRun, f: impl FnOnce(&mut Slot) -> R) -> Option<R> {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.0.get_mut(&l.rig).filter(|s| s.run == l.run).map(f)
    }

    /// A new link to `rig` begins: the slot starts from nothing known, so what an earlier
    /// link last said (a stream it saw closed, an `up` a panicked thread never took back, a
    /// `down` it says after this one began) words none of this link's rows.
    pub(crate) fn begin(&self, rig: RigId) -> LinkRun {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.1 += 1;
        let run = g.1;
        let old = g.0.insert(
            rig,
            Slot {
                run,
                ..Slot::default()
            },
        );
        drop(g);
        drop(old);
        LinkRun { rig, run }
    }

    /// A frame of `rig` as it came at `now`. One whose per-column lists are shorter than
    /// its channels cannot say what a column reads, so it is not kept: the rows read as
    /// having no frame once the last whole one is a second old.
    pub(crate) fn frame(&self, l: LinkRun, f: Arc<SourceLevelsFrame>, now: Instant) {
        if !whole(&f) {
            return;
        }
        let old = self.with(l, |s| s.frame.replace((f, now)));
        // The last holder of the old frame frees it outside the lock the meters wait on.
        drop(old);
    }

    /// Whether the link to `rig` is up.
    pub(crate) fn link(&self, l: LinkRun, up: bool) {
        self.with(l, |s| s.up = up);
    }

    /// The link `l` ended: down, and its last frame gone with it.
    pub(crate) fn end(&self, l: LinkRun) {
        let old = self.with(l, |s| {
            s.up = false;
            s.frame.take()
        });
        drop(old);
    }

    /// Whether `rig` has a stream open, as its `source.state` said.
    pub(crate) fn stream(&self, l: LinkRun, open: bool) {
        self.with(l, |s| s.stream = Some(open));
    }

    /// The column of each of `inputs` at `now`.
    pub(crate) fn columns(&self, inputs: &[RemoteInput], now: Instant) -> Vec<Column> {
        if inputs.is_empty() {
            return Vec::new();
        }
        let g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        inputs
            .iter()
            .map(|i| column(g.0.get(&i.rig), i.channel, now))
            .collect()
    }
}

/// Every per-column list holds a value for each channel.
fn whole(f: &SourceLevelsFrame) -> bool {
    let n = f.meta.channels.len();
    [
        f.peak.len(),
        f.rms.len(),
        f.ppm.len(),
        f.true_peak.len(),
        f.max.len(),
        f.clip.len(),
        f.overs.len(),
        f.meta.reads.len(),
        f.meta.faces.len(),
    ]
    .iter()
    .all(|&l| l >= n)
        && f.meta.faces.iter().all(|&face| sane(face))
}

/// The dBu or dB SPL of 0 dBFS a peer states is shown as given: one that no input can have
/// (not finite, or hundreds of dB away) would print a level with a full bar, so a frame
/// carrying it is not taken.
fn sane(face: MeterFace) -> bool {
    let fs = match face {
        MeterFace::Dbfs => return true,
        MeterFace::Dbu { full_scale } => full_scale.0,
        MeterFace::DbSpl { full_scale } => full_scale.0,
    };
    fs.is_finite() && fs.abs() <= 400.0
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
    // `whole` held when the frame was kept.
    Column::Live {
        peak: f.peak[k],
        rms: f.rms[k],
        clip: f.clip[k],
        ppm: f.ppm[k],
        true_peak: f.true_peak[k],
        max: f.max[k],
        overs: f.overs[k],
        reads: f.meta.reads[k],
        face: f.meta.faces[k],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::frame::SourceLevelsMeta;
    use ac2_proto::model::Ballistic;
    use ac2_proto::units::Dbu;

    fn frame() -> Arc<SourceLevelsFrame> {
        Arc::new(SourceLevelsFrame {
            meta: SourceLevelsMeta {
                channels: vec![0, 3],
                ballistic: Ballistic::Vu,
                pairs: Vec::new(),
                sources: Vec::new(),
                reads: vec![Detector::Vu, Detector::TruePeak],
                faces: vec![
                    MeterFace::Dbfs,
                    MeterFace::Dbu {
                        full_scale: Dbu(18.0),
                    },
                ],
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
        let r = p.begin(RigId(1));
        p.link(r, true);
        p.frame(r, frame(), t);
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
                face: MeterFace::Dbu {
                    full_scale: Dbu(18.0),
                },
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
        let r = p.begin(RigId(1));
        p.link(r, true);
        p.frame(r, frame(), t);
        let at = |d: f64| p.columns(&[input(1, 0)], t + Duration::from_secs_f64(d))[0].clone();
        assert!(matches!(at(0.9), Column::Live { .. }));
        assert_eq!(at(1.1), Column::Absent(LevelAbsence::NoFrame));
        p.stream(r, false);
        assert_eq!(at(1.1), Column::Absent(LevelAbsence::NoStream));
        p.link(r, false);
        assert_eq!(at(1.1), Column::Absent(LevelAbsence::LinkDown));
        // The first frame after: live again.
        let r = p.begin(RigId(1));
        p.link(r, true);
        p.frame(r, frame(), t + Duration::from_secs(5));
        assert!(matches!(at(5.0), Column::Live { .. }));
    }

    /// A frame that cannot say what a column reads is not taken for one that can.
    #[test]
    fn a_frame_short_of_a_column_is_not_kept() {
        let p = PeerLevels::default();
        let t = Instant::now();
        let r = p.begin(RigId(1));
        p.link(r, true);
        let mut short = (*frame()).clone();
        short.meta.reads.pop();
        p.frame(r, Arc::new(short), t);
        assert_eq!(
            p.columns(&[input(1, 0)], t),
            vec![Column::Absent(LevelAbsence::NoFrame)]
        );
    }

    /// A stated full scale no input can have is not shown.
    #[test]
    fn a_frame_with_an_impossible_full_scale_is_not_kept() {
        for bad in [f64::NAN, f64::INFINITY, 401.0, -401.0] {
            let p = PeerLevels::default();
            let t = Instant::now();
            let r = p.begin(RigId(1));
            p.link(r, true);
            let mut f = (*frame()).clone();
            f.meta.faces[1] = MeterFace::Dbu {
                full_scale: Dbu(bad),
            };
            p.frame(r, Arc::new(f), t);
            assert_eq!(
                p.columns(&[input(1, 0)], t),
                vec![Column::Absent(LevelAbsence::NoFrame)],
                "{bad}"
            );
        }
    }

    /// An ended link leaves no frame behind to read as live.
    #[test]
    fn an_ended_link_leaves_no_frame() {
        let p = PeerLevels::default();
        let t = Instant::now();
        let r = p.begin(RigId(1));
        p.link(r, true);
        p.frame(r, frame(), t);
        p.end(r);
        assert_eq!(
            p.columns(&[input(1, 0)], t),
            vec![Column::Absent(LevelAbsence::LinkDown)]
        );
    }

    /// A new link reads nothing its predecessor last said.
    #[test]
    fn a_new_link_starts_from_nothing() {
        let p = PeerLevels::default();
        let t = Instant::now();
        let old = p.begin(RigId(1));
        p.link(old, true);
        p.stream(old, false);
        let r = p.begin(RigId(1));
        p.link(r, true);
        // The old link's last word, after the new one began.
        p.link(old, false);
        p.frame(r, frame(), t);
        assert!(matches!(
            p.columns(&[input(1, 0)], t)[0],
            Column::Live { .. }
        ));
        assert_eq!(
            p.columns(&[input(1, 0)], t + Duration::from_secs(2)),
            vec![Column::Absent(LevelAbsence::NoFrame)]
        );
    }
}
