//! Remote inputs (`docs/design/remote-inputs.md`): one rig measures with another rig's
//! input. The source side serves its captured channels as `audio/<channel>` ([`tap`]); the
//! stream side keeps a link to each paired rig ([`link`]), joins the remote samples into
//! its own blocks ([`join`]) and judges the clocks between the rigs ([`peer_clock`]).

use std::ops::Range;
use std::time::Duration;

use ac2_proto::model::{Anchor, RemoteAudio, RemoteLink, SourceState};
use ac2_proto::units::{RigId, Seconds, StreamEpoch};

pub(crate) mod follow;
pub(crate) mod join;
pub(crate) mod link;
pub(crate) mod peer_clock;
pub(crate) mod peer_levels;
pub(crate) mod replay;
#[cfg(test)]
pub(crate) mod stamp_noise;
pub(crate) mod standing;
pub(crate) mod standing_persist;
pub(crate) mod standing_rule;
#[cfg(test)]
pub(crate) mod standing_sim;
pub(crate) mod standing_slow;
pub(crate) mod standing_spread;
pub(crate) mod standing_verdict;
pub(crate) mod tap;
pub(crate) mod track;
pub(crate) mod track_input;
pub(crate) mod tracked;

/// The longest link offset (a WAN's worth).
pub(crate) const MAX_LINK_OFFSET_S: f64 = 0.5;

/// The default link offset (§4): a remote block exists only at the end of its period, waits
/// up to one period for its rig's hand-off, crosses the network (≈1.3 ms at p99.9 measured
/// between the rigs, so 2 ms), and waits up to one of this rig's periods for its hand-off;
/// `margin_s` is what a use of the remote audio needs beyond that.
pub(crate) fn default_link_offset(ours_s: f64, theirs_s: f64, margin_s: f64) -> f64 {
    2.0 * theirs_s + ours_s + 0.002 + margin_s
}

/// The link offset in force: the one set, never below the default (every remote sample
/// would be late by construction) nor above [`MAX_LINK_OFFSET_S`].
pub(crate) fn link_offset(set: Option<f64>, ours_s: f64, theirs_s: f64, margin_s: f64) -> f64 {
    let floor = default_link_offset(ours_s, theirs_s, margin_s);
    set.map_or(floor, |s| s.max(floor)).min(MAX_LINK_OFFSET_S)
}

/// The resampling kernel's lookahead, samples (`Kernel::measurement`): a tracked output
/// needs the remote rig's samples this far past its position.
pub(crate) const TRACK_LOOKAHEAD: u64 = 28;
/// How far the servo's placement may lie off the remote rig's true capture time, s (its
/// error is estimated at 20–25 µs sd): audio arrives by its true time.
const TRACK_SLACK_S: f64 = 0.0002;

/// What the joined feed adds to the default link offset whenever a stream has a remote
/// input (`docs/design/tracked-clocks.md` §3.3): unconditionally, since a link offset that
/// changed when a rig began to be tracked would restart every remote input of the stream.
pub(crate) fn tracking_margin(rate: f64) -> f64 {
    TRACK_LOOKAHEAD as f64 / rate + TRACK_SLACK_S
}

/// What a stream runs for remote inputs, once set up on it.
pub(crate) struct RemoteRun {
    /// Stream channel per column of the joined feed: this rig's inputs, then the remote
    /// inputs in `remote_inputs` order; empty without remote inputs.
    pub(crate) joined_map: Vec<u16>,
}

/// What the joined feed marks on one remote column of a block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ColumnMark {
    pub(crate) column: u16,
    /// Frames of the block (from its start) whose remote sample never arrived: late, lost
    /// or slipped. They hold zeros so the block stays rectangular; they are no signal.
    pub(crate) gaps: Vec<Range<u32>>,
    /// The input's map moved by this many samples at this block (a slip); 0: it did not. A
    /// tracked input's map is the servo's: it moves once, at the hand-over from the anchor's.
    pub(crate) slip: i64,
    /// A frame of the input arrived after its samples were needed since the last block:
    /// its gaps are the link offset's, not lost packets'.
    pub(crate) late: bool,
    /// The column is resampled onto this rig's clock: the servo's last acquired rate, ppb
    /// (an integer, so marks compare exactly). `None`: the source's samples as sent.
    pub(crate) tracked: Option<i64>,
    /// Its rig is tracked, but this block's samples are placed by count (the servo did not
    /// place them, its stamps are set aside, or it is the hand-over): good for a use of the
    /// input alone, while no relation across the rigs holds over it. Never with `tracked`.
    pub(crate) count_placed: bool,
    /// The rig whose count path placed it, and that path's k (local = remote + k): two
    /// columns of one rig placed by count at one k are exact to the sample against each
    /// other.
    pub(crate) counted_by: Option<(RigId, Option<i64>)>,
    /// The column changed between the count path and the servo at this block, either way.
    /// The count path keeps the k the servo last had while the servo moves on with the
    /// clock, so the two sit apart by the drift over the counted stretch, any span the rig
    /// lost meanwhile and the servo's sub-sample fraction: no average spans the change.
    pub(crate) switched: bool,
}

/// The marks of a block's remote columns; empty on device blocks and wherever every remote
/// sample arrived. Per column, so a job reading a whole input never pays for another
/// input's gap.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ColumnMarks(Vec<ColumnMark>);

impl ColumnMarks {
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    pub(crate) fn get(&self, column: usize) -> Option<&ColumnMark> {
        self.0.iter().find(|m| usize::from(m.column) == column)
    }

    fn get_mut(&mut self, column: u16) -> &mut ColumnMark {
        match self.0.iter().position(|m| m.column == column) {
            Some(i) => &mut self.0[i],
            None => {
                self.0.push(ColumnMark {
                    column,
                    ..ColumnMark::default()
                });
                let last = self.0.len() - 1;
                &mut self.0[last]
            }
        }
    }

    /// Marks frame `frame` of `column` missing; frames come in order.
    pub(crate) fn gap(&mut self, column: u16, frame: u32) {
        let gaps = &mut self.get_mut(column).gaps;
        match gaps.last_mut() {
            Some(r) if r.end == frame => r.end += 1,
            _ => gaps.push(frame..frame + 1),
        }
    }

    /// Marks frames `span` of `column` missing; spans come in order.
    pub(crate) fn gap_span(&mut self, column: u16, span: Range<u32>) {
        let gaps = &mut self.get_mut(column).gaps;
        match gaps.last_mut() {
            Some(r) if r.end == span.start => r.end = span.end,
            _ => gaps.push(span),
        }
    }

    pub(crate) fn slip(&mut self, column: u16, by: i64) {
        self.get_mut(column).slip += by;
    }

    pub(crate) fn late(&mut self, column: u16) {
        self.get_mut(column).late = true;
    }

    pub(crate) fn tracked(&mut self, column: u16, ppb: i64) {
        self.get_mut(column).tracked = Some(ppb);
    }

    pub(crate) fn count_placed(&mut self, column: u16, rig: RigId, k: Option<i64>) {
        let m = self.get_mut(column);
        m.count_placed = true;
        m.counted_by = Some((rig, k));
    }

    pub(crate) fn switched(&mut self, column: u16) {
        self.get_mut(column).switched = true;
    }

    /// Whether `column` is placed by count in this block though its rig is tracked.
    #[cfg(test)]
    pub(crate) fn counted(&self, column: usize) -> bool {
        self.get(column).is_some_and(|m| m.count_placed)
    }

    /// The missing frames of `column`.
    pub(crate) fn gaps(&self, column: usize) -> &[Range<u32>] {
        self.get(column).map_or(&[], |m| &m.gaps)
    }

    /// Whether averages over `column` restart at this block: a sample of it is missing, its
    /// map moved, or it changed between the count path and the servo.
    pub(crate) fn breaks(&self, column: usize) -> bool {
        self.get(column)
            .is_some_and(|m| !m.gaps.is_empty() || m.slip != 0 || m.switched)
    }
}

/// A remote input's figures, as the joiner reports them.
#[derive(Debug, Clone)]
pub(crate) struct InputReport {
    pub(crate) slot: u16,
    pub(crate) audio: RemoteAudio,
    pub(crate) anchor: Option<Anchor>,
    /// Times the input was placed with nothing to say how it lies against its audio before:
    /// a first anchor, or one after its source started over. A re-anchor that knows its move
    /// is a slip instead.
    pub(crate) placed: u32,
    pub(crate) late_frames: u64,
    pub(crate) late_frames_hour: u32,
    pub(crate) slips: u32,
    pub(crate) last_slip: Option<i64>,
    pub(crate) arrival_margin: Option<Seconds>,
}

/// How the system clocks of a rig stand against this rig's, where its inputs are placed on
/// arrival for them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Disagree {
    /// Apart by this, s (positive: the source's ahead).
    By(f64),
    /// Within the link offset again, the inputs still on arrival until they re-anchor.
    AgreeAgain,
}

/// A remote rig's figures, as the joiner reports them.
#[derive(Debug, Clone)]
pub(crate) struct RigReport {
    pub(crate) rig: RigId,
    /// The cross-rig rate over the long and the short window: (ppm, span s).
    pub(crate) long: Option<(f64, f64)>,
    pub(crate) short: Option<(f64, f64)>,
    pub(crate) streaming_for: Option<Duration>,
    pub(crate) disagree: Option<Disagree>,
    /// Its clock servo.
    pub(crate) tracking: track::TrackReport,
}

/// What the links and the joiner tell the control thread.
#[derive(Debug)]
pub(crate) enum RemoteMsg {
    /// A link's state, once a second.
    Link {
        rig: RigId,
        link: RemoteLink,
        bytes_per_s: f64,
        window: u32,
    },
    /// A paired rig's filtered state, as read.
    Source { rig: RigId, state: Box<SourceState> },
    /// The joined feed of the stream `epoch`, once a second.
    Joined {
        epoch: StreamEpoch,
        inputs: Vec<InputReport>,
        rigs: Vec<RigReport>,
        link_offset: Seconds,
    },
    /// A paired rig's standing feed, once a second.
    Standing {
        rig: RigId,
        report: Box<standing::StandingReport>,
    },
    /// A rig's mDNS advert, resolved: where a paired rig with its key answers now.
    Advert(Box<ac2_discovery::Rig>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_link_offset_covers_both_periods_and_transit() {
        let ms = |s: f64| (s * 1e4).round() / 10.0;
        // 256 frames at 96 kHz on both rigs: 10 ms; 1024 at 48 kHz: 66 ms.
        assert_eq!(
            ms(default_link_offset(256.0 / 96e3, 256.0 / 96e3, 0.0)),
            10.0
        );
        assert_eq!(
            ms(default_link_offset(1024.0 / 48e3, 1024.0 / 48e3, 0.0)),
            66.0
        );
        assert_eq!(ms(link_offset(Some(0.001), 0.005, 0.005, 0.0)), 17.0);
        assert_eq!(link_offset(Some(2.0), 0.005, 0.005, 0.0), MAX_LINK_OFFSET_S);
        // A tracked input's kernel and the servo's error on top: 10.5 ms and 66.8 ms.
        let p96 = 256.0 / 96e3;
        let t96 = default_link_offset(p96, p96, tracking_margin(96e3));
        assert_eq!(ms(t96), 10.5);
        let p48 = 1024.0 / 48e3;
        let t48 = default_link_offset(p48, p48, tracking_margin(48e3));
        assert_eq!(ms(t48), 66.8);
    }

    #[test]
    fn the_lookahead_is_the_measurement_kernels() {
        let k = ac2_resampler::Kernel::measurement();
        assert_eq!(TRACK_LOOKAHEAD, k.lookahead());
    }
}
