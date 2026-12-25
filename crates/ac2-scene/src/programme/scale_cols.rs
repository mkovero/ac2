//! The bars' scale columns (docs/design/programme-meter.md §6.3 *The Meters view*): the
//! figures left of a run of bars, in the unit those bars' numbers read. Every peak bar spans
//! the 60 dB under its full scale; what full scale reads is the input's own, so bars whose
//! scales differ cannot share figures and each run of one scale has its column.

use super::layout::{ScaleKind, scale_w};
use super::{Ballistic, ProgrammeBar, ProgrammeInput, ProgrammePane, Scale};
use crate::format;
use crate::meter::FLOOR_DBFS;

/// Between a peak scale's ticks, dB.
const STEP_DB: f64 = 10.0;

/// Two scales whose full scales differ by less share a column: their numbers, written to a
/// tenth, and their bars, a fraction of a pixel apart, cannot be told from it.
const SAME_SCALE_DB: f64 = 0.05;

/// A figure of a peak scale: where on the bar (0 … 1) and what it reads.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PeakTick {
    pub fill: f32,
    pub text: String,
}

impl Scale {
    fn same_figures(self, other: Scale) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
            && (self.full_scale() - other.full_scale()).abs() < SAME_SCALE_DB
    }

    fn column(self) -> ScaleKind {
        match self {
            Scale::Dbfs => ScaleKind::Dbfs,
            Scale::Dbu { .. } => ScaleKind::Dbu,
            Scale::DbSpl { .. } => ScaleKind::DbSpl,
        }
    }

    /// The round figures of this scale within a bar's span, every 10 dB; `coarse`, every 30.
    pub(super) fn ticks(self, coarse: bool) -> Vec<PeakTick> {
        let top = self.full_scale();
        let floor = top + FLOOR_DBFS;
        let every = if coarse { 3 } else { 1 };
        let (lo, hi) = (
            (floor / STEP_DB).ceil() as i32,
            (top / STEP_DB).floor() as i32,
        );
        (lo..=hi)
            .rev()
            .filter(|k| k % every == 0)
            .map(|k| {
                let v = f64::from(k) * STEP_DB;
                PeakTick {
                    fill: ((v - floor) / -FLOOR_DBFS) as f32,
                    text: match self {
                        // Signed as the number under the bar is.
                        Scale::Dbfs | Scale::Dbu { .. } => format::signed(v, 0),
                        Scale::DbSpl { .. } => format::fixed(v, 0),
                    },
                }
            })
            .collect()
    }
}

/// What a scale column's figures are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ColumnScale {
    /// A run of peak bars', and the unit at its head.
    Peak { scale: Scale, unit: &'static str },
    /// The source bars' LUFS span.
    Lufs,
}

/// A scale column and the bars it is read against: those from `first` up to the next
/// column's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ScaleColumn {
    pub first: usize,
    pub scale: ColumnScale,
}

impl ScaleColumn {
    pub fn width(&self, small: f32) -> f32 {
        let kind = match self.scale {
            ColumnScale::Peak { scale, .. } => scale.column(),
            ColumnScale::Lufs => ScaleKind::Lufs,
        };
        scale_w(kind, small)
    }
}

/// The unit a run's figures are in: its bars' own; digital bars of which only some read the
/// true peak are all re full scale.
fn run_unit(run: &[&ProgrammeInput], ballistic: Ballistic) -> &'static str {
    let mut units = run
        .iter()
        .filter(|i| !i.is_absent())
        .map(|i| i.unit(ballistic));
    let Some(first) = units.next() else {
        return "dBFS";
    };
    if units.all(|u| u == first) {
        first
    } else {
        "dBFS"
    }
}

/// The columns of `p`'s bars, in order: one before each run of neighbouring peak bars on
/// one scale, one before the source bars. An input whose rig sent no level has no number to
/// read, so it stays in the run beside it: a link that drops moves no bar.
pub(super) fn columns(p: &ProgrammePane) -> Vec<ScaleColumn> {
    let mut cols: Vec<ScaleColumn> = Vec::new();
    let mut run: Vec<&ProgrammeInput> = Vec::new();
    let mut first = 0;
    let mut scale: Option<Scale> = None;
    let close = |cols: &mut Vec<ScaleColumn>, run: &mut Vec<_>, first, scale: Option<Scale>| {
        if !run.is_empty() {
            cols.push(ScaleColumn {
                first,
                scale: ColumnScale::Peak {
                    scale: scale.unwrap_or(Scale::Dbfs),
                    unit: run_unit(run, p.ballistic),
                },
            });
            run.clear();
        }
    };
    for (k, bar) in p.bars.iter().enumerate() {
        match bar {
            ProgrammeBar::Peak { input, .. } => {
                let own = (!input.is_absent()).then_some(input.scale);
                if let (Some(s), Some(o)) = (scale, own)
                    && !s.same_figures(o)
                {
                    close(&mut cols, &mut run, first, scale);
                    scale = None;
                }
                if run.is_empty() {
                    first = k;
                }
                scale = scale.or(own);
                run.push(input);
            }
            ProgrammeBar::Source(_) => {
                close(&mut cols, &mut run, first, scale);
                if cols.last().is_none_or(|c| c.scale != ColumnScale::Lufs) {
                    cols.push(ScaleColumn {
                        first: k,
                        scale: ColumnScale::Lufs,
                    });
                }
            }
        }
    }
    close(&mut cols, &mut run, first, scale);
    cols
}
