//! A source's declared level and the handle's guard on it.
//!
//! Level arithmetic lives with the signal (in the daemon, `ac2-core`'s generators), which
//! this crate does not depend on. So a source is registered with what it declares: its RMS,
//! its crest factor (peak over RMS) and, when its level can change while it plays, a
//! [`LevelSink`] to change it through. The handle checks every level against its own RMS
//! ceiling and against full scale before the sink sees it, so one guard binds every level
//! path, whatever ceiling the source itself was built with.

use std::fmt;
use std::sync::Arc;

/// Rounding allowed at the limits: a level converted to dB and back may land a few ulps
/// above a ceiling it equals, and a full-scale sine peaks at exactly 1.0.
const TOLERANCE: f64 = 1e-9;

/// Where a playing source's level is set, on the control side. Called only after the
/// handle admitted the level; it must not block for long (it runs on the control thread).
pub trait LevelSink: Send + Sync {
    /// Sets the source's RMS level, full scale = 1.0 peak.
    fn set_rms(&self, rms: f64);
}

/// What a source declares when it is handed to a slot.
#[derive(Clone)]
pub struct SourceLevel {
    rms: f64,
    crest: f64,
    sink: Option<Arc<dyn LevelSink>>,
}

impl fmt::Debug for SourceLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceLevel")
            .field("rms", &self.rms)
            .field("crest", &self.crest)
            .field("sink", &self.sink.is_some())
            .finish()
    }
}

impl SourceLevel {
    /// A source playing at `rms` (full scale = 1.0 peak) whose peaks reach `crest` × `rms`,
    /// with no level control: its level is fixed for its life.
    pub fn fixed(rms: f64, crest: f64) -> Self {
        Self {
            rms,
            crest,
            sink: None,
        }
    }

    /// As [`fixed`](Self::fixed), its level later set through `sink`.
    pub fn controlled(rms: f64, crest: f64, sink: Arc<dyn LevelSink>) -> Self {
        Self {
            rms,
            crest,
            sink: Some(sink),
        }
    }

    /// Declared RMS level.
    pub fn rms(&self) -> f64 {
        self.rms
    }

    /// Declared crest factor.
    pub fn crest(&self) -> f64 {
        self.crest
    }

    pub(super) fn sink(&self) -> Option<&Arc<dyn LevelSink>> {
        self.sink.as_ref()
    }

    pub(super) fn set_rms(&mut self, rms: f64) {
        self.rms = rms;
    }
}

/// Why the handle refused a level or a source.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LevelRefused {
    /// The level, crest or ceiling is not a finite non-negative number.
    NotFinite,
    /// The RMS is above the handle's ceiling.
    AboveCeiling {
        /// The level asked for.
        rms: f64,
        /// The handle's ceiling.
        ceiling_rms: f64,
    },
    /// The peak (RMS × crest) would pass full scale.
    WouldClip {
        /// The peak the level would reach.
        peak: f64,
    },
    /// The slot's source has no level control.
    NoControl,
}

impl fmt::Display for LevelRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => f.write_str("the level is not a finite non-negative number"),
            Self::AboveCeiling { rms, ceiling_rms } => write!(
                f,
                "RMS {rms:.6} FS is above the generator's ceiling of {ceiling_rms:.6} FS"
            ),
            Self::WouldClip { peak } => {
                write!(f, "the peak would reach {peak:.4} FS, past full scale")
            }
            Self::NoControl => f.write_str("the slot's source has no level control"),
        }
    }
}

impl std::error::Error for LevelRefused {}

/// Whether `rms` with peaks `crest` × `rms` stays within `ceiling_rms` and full scale.
pub(super) fn admit(rms: f64, crest: f64, ceiling_rms: f64) -> Result<(), LevelRefused> {
    if !(rms.is_finite() && rms >= 0.0 && crest.is_finite() && crest >= 1.0) {
        return Err(LevelRefused::NotFinite);
    }
    if rms > ceiling_rms * (1.0 + TOLERANCE) {
        return Err(LevelRefused::AboveCeiling { rms, ceiling_rms });
    }
    let peak = rms * crest;
    if peak > 1.0 + TOLERANCE {
        return Err(LevelRefused::WouldClip { peak });
    }
    Ok(())
}
