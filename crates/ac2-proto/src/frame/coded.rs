//! A frame quantised to its wire codes: what a keyframe carries whole and a delta changes.

use crate::model::CurvePeaks;
use crate::packing;
use crate::topic::Topic;

use super::schema::desc;
use super::{
    ArrayDesc, ArrayName, DecodeError, EncodeError, Frame, FrameKind, FrameMeta, FrameStamp,
    MedianCoherence, Unit,
};

/// A frame as codes: the header fields and every array quantised to its element encoding
/// (`i16` hundredths, `u16` ten-thousandths, `bfp16` mantissas, bitmasks), concatenated in
/// `arrays` order, little-endian, a `bfp16` array's exponent byte first.
///
/// The daemon's jobs quantise (the costly half of an encode) and its I/O thread forms
/// keyframes and deltas from these; a receiver applies deltas on the codes it holds and
/// turns them into values only to draw. Codes, not values, are what a delta chain and its
/// CRC are exact on: a value decoded and quantised again would be, too, but would cost a
/// second quantisation per frame.
#[derive(Debug, Clone, PartialEq)]
pub struct CodedFrame {
    /// Topic.
    pub topic: Topic,
    /// Header fields shared by every kind.
    pub stamp: FrameStamp,
    /// Elements per array.
    pub n: u32,
    /// Arrays, in code order.
    pub arrays: Vec<ArrayDesc>,
    /// Per-kind metadata.
    pub meta: FrameMeta,
    /// Codes of every array, `arrays` order.
    pub codes: Vec<u8>,
}

impl CodedFrame {
    /// `frame` quantised; refused where the decoder would refuse it.
    pub fn from_frame(frame: &Frame) -> Result<Self, EncodeError> {
        super::encode::quantise(frame)
    }

    /// The frame's values, checked against its kind's schema.
    pub fn to_frame(&self) -> Result<Frame, DecodeError> {
        super::decode::to_frame(self)
    }

    /// Whether it carries a group delay.
    pub fn has_group_delay(&self) -> bool {
        self.arrays.iter().any(|d| d.name == ArrayName::GroupDelay)
    }

    /// This `tf` frame with `group_delay`, seconds per column, beside its arrays: what
    /// [`Self::from_frame`] makes of the frame holding it, without quantising the rest again.
    /// `None` for any other kind, a frame that has one, or another number of columns.
    pub fn with_group_delay(&self, group_delay: &[f32]) -> Option<Self> {
        if self.kind() != FrameKind::Tf
            || self.has_group_delay()
            || group_delay.len() != self.n as usize
        {
            return None;
        }
        let mut out = self.clone();
        let mut d = desc(ArrayName::GroupDelay, Unit::Seconds);
        d.len = self.n;
        packing::put_f32(&mut out.codes, d.elem, false, group_delay);
        out.arrays.push(d);
        Some(out)
    }

    /// Whether it carries its phase's whole turns.
    pub fn has_phase_turns(&self) -> bool {
        self.arrays.iter().any(|d| d.name == ArrayName::PhaseTurns)
    }

    /// This `tf` frame with `turns`, whole turns per column, beside its arrays, as
    /// [`Self::with_group_delay`] adds that. `None` too for turns no frame can carry.
    pub fn with_phase_turns(&self, turns: &[i32]) -> Option<Self> {
        if self.kind() != FrameKind::Tf || self.has_phase_turns() || turns.len() != self.n as usize
        {
            return None;
        }
        let steps = super::encode::turn_steps(turns)?;
        let mut out = self.clone();
        let mut d = desc(ArrayName::PhaseTurns, Unit::Turns);
        d.len = self.n;
        packing::put_i8(&mut out.codes, &steps);
        out.arrays.push(d);
        Some(out)
    }

    /// The median coherence it carries; `None` without one and for a kind that has none.
    pub fn coherence(&self) -> Option<MedianCoherence> {
        match &self.meta {
            FrameMeta::Tf(m) => m.coherence,
            _ => None,
        }
    }

    /// This `tf` frame with the median coherence `c`; `None` for any other kind.
    pub fn with_coherence(&self, c: MedianCoherence) -> Option<Self> {
        let mut out = self.clone();
        let FrameMeta::Tf(m) = &mut out.meta else {
            return None;
        };
        m.coherence = Some(c);
        Some(out)
    }

    /// The peaks it carries; `None` without any and for a kind that has none.
    pub fn peaks(&self) -> Option<&CurvePeaks> {
        match &self.meta {
            FrameMeta::Tf(m) => m.peaks.as_deref(),
            FrameMeta::Spec(m) => m.peaks.as_deref(),
            FrameMeta::Rta(m) => m.peaks.as_deref(),
            _ => None,
        }
    }

    /// This frame with `peaks`, in place of any it has; `None` for a kind that has none.
    pub fn with_peaks(&self, peaks: CurvePeaks) -> Option<Self> {
        let mut out = self.clone();
        let at = match &mut out.meta {
            FrameMeta::Tf(m) => &mut m.peaks,
            FrameMeta::Spec(m) => &mut m.peaks,
            FrameMeta::Rta(m) => &mut m.peaks,
            _ => return None,
        };
        *at = Some(Box::new(peaks));
        Some(out)
    }

    /// CRC-32 (IEEE, as zlib's) of the codes: what a receiver checks a frame it built from a
    /// chain of deltas against, so an encoder or decoder bug or a wrong base never draws.
    pub fn crc(&self) -> u32 {
        crc32fast::hash(&self.codes)
    }

    /// Kind.
    pub fn kind(&self) -> FrameKind {
        self.meta.kind()
    }
}

#[cfg(all(test, feature = "samples"))]
mod tests {
    use super::*;
    use crate::frame::FrameData;

    #[test]
    fn derived_values_added_are_the_frame_quantised_with_them() {
        let whole = crate::samples::tf_frame();
        let mut bare = whole.clone();
        let FrameData::Tf(f) = &mut bare.data else {
            panic!("not a tf");
        };
        let g = f.group_delay.take().expect("the sample has one");
        let k = f.phase_turns.take().expect("the sample has them");
        let p = *f.meta.peaks.take().expect("the sample has them");
        let bare = CodedFrame::from_frame(&bare).expect("quantised");
        let added = bare
            .with_group_delay(&g)
            .and_then(|f| f.with_phase_turns(&k))
            .and_then(|f| f.with_peaks(p))
            .expect("a tf without them");
        assert_eq!(Ok(&added), CodedFrame::from_frame(&whole).as_ref());
        assert_eq!(added.with_group_delay(&g), None);
        assert_eq!(added.with_phase_turns(&k), None);
        assert_eq!(bare.with_group_delay(&g[1..]), None);
    }
}
