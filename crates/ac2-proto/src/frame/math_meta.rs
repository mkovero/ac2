//! What a math trace's frame says of itself: which operands went into it and what its values
//! are.

use serde::{Deserialize, Serialize};

use super::ProtectionFlags;
use crate::model::{MathDomain, MathExpr, MathOp, Operand, PhaseBasis};

/// What the values of a math trace's result are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MathQuantity {
    /// The operands' own quantity: a response, or a level in the frame's scale.
    Operands,
    /// One level less another, dB, or a combination of stored ones: the reference of the scale cancels, so the value is in
    /// neither dBFS nor dB SPL, and is per no bin and per no hertz.
    LevelDifference,
}

impl MathQuantity {
    /// What `expr` in `domain` gives of levels or responses. Levels are subtracted in dB; transfer functions are
    /// subtracted as complex numbers, which leaves a transfer function.
    pub fn of(expr: &MathExpr, domain: MathDomain) -> Self {
        match (expr, domain) {
            (
                MathExpr::Binary {
                    op: MathOp::Subtract,
                    ..
                },
                MathDomain::Spectrum | MathDomain::Rta,
            ) => MathQuantity::LevelDifference,
            _ => MathQuantity::Operands,
        }
    }
}

/// What a math trace's frame combined.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MathState {
    /// Every operand of the expression, in expression order, with whether it went in.
    pub operands: Vec<OperandState>,
    /// What the result's values are.
    pub quantity: MathQuantity,
    /// What the result's phase is relative to.
    pub phase: PhaseBasis,
    /// An alignment's fit and its view's curves; `None` for every other expression.
    pub align: Option<Box<crate::model::AlignState>>,
    /// An average's range across positions (its band in the transfer frame's range
    /// arrays); `None` for every other expression and for level averages.
    pub range: Option<crate::model::RangeSpread>,
}

impl MathState {
    /// Operands that went into the frame.
    pub fn included(&self) -> usize {
        self.operands
            .iter()
            .filter(|m| m.status == OperandStatus::Included)
            .count()
    }
}

/// One operand of a math trace in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperandState {
    /// The operand.
    pub operand: Operand,
    /// Whether it went in, and why not.
    pub status: OperandStatus,
}

/// Whether an operand went into a math trace's frame. An operand is left out rather than
/// let it mislead the result (PLAN principle 8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum OperandStatus {
    /// Went in.
    Included,
    /// Not running (or deleted).
    Stopped,
    /// Running without a usable result yet: no valid column, or not answering.
    Settling,
    /// Its own frame shows a fault banner (clip, no reference, check routing, no signal).
    Refused {
        /// The operand's protection flags.
        protection: ProtectionFlags,
    },
    /// Its result cannot be combined with the others: another level scale, bin grid or band
    /// layout.
    Mismatch,
}

impl OperandStatus {
    /// Protection flags that leave an operand out: the ones that raise a fault banner on
    /// its own frame. A weak reference or a recent discontinuity only hold or restart the
    /// operand's averaging, which its validity mask already reports per column.
    pub const REFUSING: ProtectionFlags = ProtectionFlags(
        ProtectionFlags::CLIP.0
            | ProtectionFlags::NO_REFERENCE.0
            | ProtectionFlags::CHECK_ROUTING.0
            | ProtectionFlags::NO_SIGNAL.0,
    );
}
