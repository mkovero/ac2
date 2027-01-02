//! The list of stored traces beside the panes: every trace by name, what it is, its slot,
//! whether it is shown, and its colour, in the order the selection keys step through.

use ac2_proto::model::{
    EqSet, LfHarmonics, MathExpr, MathOp, SpecLevel, TraceKind, TraceMeta, TraceSource,
};
use ac2_proto::units::TraceId;

use crate::format;
use crate::primitives::Color;

/// What a trace is, as the list names it: `sweep`, `capture`, `imported`, `average`,
/// `A ÷ B`, `target` …
pub fn kind_name(t: &TraceMeta) -> &'static str {
    match (t.kind, &t.source) {
        (TraceKind::Target, _) => "target",
        (_, TraceSource::Sweep { .. }) => "sweep run",
        (_, TraceSource::Dynamics { .. }) => "dynamics run",
        (TraceKind::Dynamics, _) => "dynamics",
        (_, TraceSource::LevelSteps { .. }) => "level-steps run",
        (TraceKind::LevelSteps, _) => "level steps",
        (TraceKind::Sweep, TraceSource::Imported { .. }) => "imported sweep",
        (_, TraceSource::Imported { .. }) => "imported",
        (_, TraceSource::Average { .. }) => "average",
        (_, TraceSource::Eq { .. }) => "EQ",
        (_, TraceSource::Generated { .. }) => "target",
        (_, TraceSource::Math { expr, .. }) => match expr {
            MathExpr::Average { .. } => "math average",
            MathExpr::Align { .. } => "aligned sum",
            MathExpr::Binary { op, .. } => match op {
                MathOp::Divide => "A ÷ B",
                MathOp::Multiply => "A × B",
                MathOp::Add => "A + B",
                MathOp::Subtract => "A − B",
            },
        },
        (TraceKind::Spectrum { .. }, TraceSource::Captured { .. }) => "spectrum capture",
        (TraceKind::Rta { .. }, TraceSource::Captured { .. }) => "RTA capture",
        (TraceKind::Sweep, TraceSource::Captured { .. }) => "sweep",
        (TraceKind::Transfer, TraceSource::Captured { .. }) => "capture",
    }
}

/// What a sweep run played: `3 s −50.0 dBFS` (`2 × 3 s …` when averaged, `… · LF harmonics
/// fine` with each order in its own window at the lowest columns).
pub fn run_settings(t: &TraceMeta) -> Option<String> {
    let TraceSource::Sweep {
        sweep,
        level,
        repeats,
        lf_harmonics,
        ..
    } = &t.source
    else {
        return None;
    };
    let d = sweep.duration.0;
    let secs = format::fixed(d, if d.fract() == 0.0 { 0 } else { 1 });
    let times = if *repeats > 1 {
        format!("{repeats} × ")
    } else {
        String::new()
    };
    let lf = match lf_harmonics {
        LfHarmonics::Standard => "",
        LfHarmonics::Fine => " · LF harmonics fine",
    };
    Some(format!("{times}{secs} s {}{lf}", format::dbfs(level.0)))
}

/// What a curve that is not a measurement says after its kind: an EQ set's sections and
/// state (`3 sections · bypassed`), a generated target's origin and, for a loudness shift,
/// that it is no EQ target (`generated · perceived shift, not an EQ target`).
pub fn curve_about(t: &TraceMeta, eq: Option<&EqSet>) -> Vec<String> {
    match (&t.source, eq) {
        (TraceSource::Eq { .. }, Some(set)) => {
            let n = set.body.sections.len();
            let mut v = vec![match n {
                0 => "no sections".to_owned(),
                1 => "1 section".to_owned(),
                n => format!("{n} sections"),
            }];
            v.extend(crate::eq::set_tags(set));
            v
        }
        (TraceSource::Generated { curve }, _) => {
            let mut v = vec!["generated".to_owned()];
            v.extend(crate::target_curve::note(curve).map(str::to_owned));
            v
        }
        _ => Vec::new(),
    }
}

/// The list's order within a group, which the selection keys follow too: slotted traces by
/// slot, then the rest in display order (oldest first).
pub fn sort_key(t: &TraceMeta) -> (u8, u32, TraceId) {
    (t.edit.slot.unwrap_or(u8::MAX), t.edit.order, t.id)
}

/// One stored trace as the list gets it.
#[derive(Clone, Copy, Debug)]
pub struct TraceItem<'a> {
    pub meta: &'a TraceMeta,
    /// Its columns have arrived (a trace without them is listed but draws nothing yet).
    pub has_data: bool,
    /// The colour it is drawn in ([`crate::families`]).
    pub color: Color,
    /// An EQ set's curve: the set (its measurement holds it, not the trace).
    pub eq: Option<&'a EqSet>,
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceRow {
    pub id: TraceId,
    /// The trace's name, as given.
    pub name: String,
    /// [`kind_name`].
    pub kind: &'static str,
    pub slot: Option<u8>,
    pub shown: bool,
    pub selected: bool,
    /// The colour its curve is drawn in.
    pub color: Color,
    /// The line under the name, longest first: the list shows the first that fits its
    /// width. Every variant starts with the kind; the shortest is the kind alone.
    pub details: Vec<String>,
    /// Its whole detail, for the tooltip: the list shows the longest that fits.
    pub describe: String,
    /// A redone or skipped walk point's capture: listed dimmed, out of the walk's average.
    pub superseded: bool,
}

/// The smoothing a row names: `1/6 oct`, `1/6 oct mag only`; a spectrum has no phase, so
/// its smoothing has no mode to name.
fn smoothing_text(t: &TraceMeta) -> Option<String> {
    let s = t.edit.smoothing?;
    Some(match t.kind {
        TraceKind::Spectrum { .. } => format!("smoothed {}", format::octave_fraction(s.fraction)),
        _ => format::smoothing(Some(s)),
    })
}

/// The rows of the list, in [`sort_key`] order.
pub fn trace_rows(items: &[TraceItem<'_>], selected: Option<TraceId>) -> Vec<TraceRow> {
    let mut items: Vec<&TraceItem<'_>> = items.iter().collect();
    items.sort_by_key(|i| sort_key(i.meta));
    items
        .into_iter()
        .map(|i| {
            let t = i.meta;
            let kind = kind_name(t);
            let slot = t.edit.slot.map(|n| format!("slot {n}"));
            let hidden = (!t.edit.visible).then(|| "hidden".to_owned());
            let about = curve_about(t, i.eq);
            // An EQ curve is locked because its set is the truth: the set's state says more.
            let locked = (t.edit.locked && i.eq.is_none()).then(|| "locked".to_owned());
            let no_data = (!i.has_data).then(|| "no data yet".to_owned());
            let delay = format::trace_delay(t.edit.delay_nudge.0);
            let smooth = smoothing_text(t);
            let run = run_settings(t);
            // A walk's capture: where it was taken, whether before ready, whether redone.
            let walk: Vec<String> = t
                .position
                .iter()
                .map(|p| format!("at {}", p.label))
                .chain(t.captured_unsettled.then(|| "unsettled".to_owned()))
                .chain(t.stale.as_deref().and_then(crate::stale::captured_text))
                .chain(crate::cross_rig::clocks_lost_tag(&t.clocks_lost))
                .chain(t.superseded.then(|| "superseded".to_owned()))
                .collect();
            // What the levels are: an unmarked spectrum reads tone level (as on a
            // measurement's row); RTA bands always name their weighting.
            let level = match t.kind {
                TraceKind::Spectrum {
                    level: SpecLevel::Density,
                    ..
                } => Some(format::spec_level(SpecLevel::Density).to_owned()),
                TraceKind::Rta { weighting, .. } => {
                    Some(crate::spectrum::rta_weighting(weighting).to_owned())
                }
                _ => None,
            };
            // Dropped from the end first: what the eye and the colour already say last.
            let parts = |extra: bool| -> String {
                let mut v = vec![kind.to_owned()];
                v.extend(about.clone());
                v.extend(level.clone());
                v.extend(run.clone());
                v.extend(walk.clone());
                v.extend(slot.clone());
                v.extend(hidden.clone());
                if extra {
                    v.extend(no_data.clone());
                    v.extend(locked.clone());
                    // As on a measurement's row: the delay before the smoothing.
                    v.extend(delay.clone());
                    v.extend(smooth.clone());
                }
                v.join(" · ")
            };
            let mut details = vec![parts(true), parts(false)];
            if slot.is_some() && hidden.is_some() {
                details.push(format!("{kind} · {}", slot.clone().unwrap_or_default()));
            }
            if let Some(first) = about.first() {
                details.push(format!("{kind} · {first}"));
            }
            details.push(kind.to_owned());
            details.dedup();
            let describe = parts(true);
            TraceRow {
                id: t.id,
                name: t.edit.name.clone(),
                kind,
                slot: t.edit.slot,
                shown: t.edit.visible,
                selected: selected == Some(t.id),
                color: i.color,
                details,
                describe,
                superseded: t.superseded,
            }
        })
        .collect()
}

/// The confirmation before a stored trace is deleted: which one, what goes with it, and the
/// keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteConfirm {
    /// `Delete Main L S1?`
    pub title: String,
    /// What it is (`capture · slot 1`), then what deleting means.
    pub lines: Vec<String>,
    pub hint: String,
    /// Nothing can be deleted: the window says why and only closes.
    pub refused: bool,
}

/// What the confirmation says for `row`.
pub fn delete_confirm(row: &TraceRow) -> DeleteConfirm {
    DeleteConfirm {
        title: format!("Delete {}?", row.name),
        lines: vec![
            row.details.first().cloned().unwrap_or_default(),
            "The stored trace is removed from the daemon (and from sessions saved after this); \
             it cannot be undone."
                .to_owned(),
        ],
        hint: "Delete or Backspace deletes it · Esc or N keeps it".to_owned(),
        refused: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::*;
    use ac2_proto::units::*;

    fn math(expr: MathExpr) -> TraceSource {
        TraceSource::Math {
            meas: MeasId(4),
            meas_name: "m".into(),
            epoch: StreamEpoch(1),
            at_sample: SampleIndex(0),
            expr,
            operands: vec![],
            phase: PhaseBasis::SharedTimeBase,
            level_difference: false,
        }
    }

    fn meta(
        id: u32,
        name: &str,
        slot: Option<u8>,
        kind: TraceKind,
        source: TraceSource,
    ) -> TraceMeta {
        TraceMeta {
            id: TraceId(id),
            edit: TraceEdit {
                owner: ac2_proto::model::TraceOwner::Imported,
                name: name.into(),
                colour: Rgb {
                    r: 10,
                    g: 20,
                    b: 30,
                },
                visible: true,
                locked: false,
                order: id,
                offset: Db(0.0),
                polarity: Polarity::Normal,
                delay_nudge: Seconds(0.0),
                slot,
                smoothing: None,
            },
            kind,
            source,
            grid_id: ac2_proto::GridId(1),
            delay: Seconds(0.0),
            depth: None,
            lf_window: None,
            spectrum: None,
            cal: CalState::Uncalibrated,
            mic: None,
            mic_curve: None,
            created_at: WallNs(0),
            eq_in: Vec::new(),
            position: None,
            captured_unsettled: false,
            stale: None,
            crosstalk_mic_rev: 0,
            clocks_lost: Vec::new(),
            superseded: false,
        }
    }

    fn captured() -> TraceSource {
        TraceSource::Captured {
            meas: MeasId(1),
            meas_name: "Main L".into(),
            epoch: StreamEpoch(1),
            at_sample: SampleIndex(0),
        }
    }

    /// An operand choice names whose slot a capture holds, and whose EQ set a set is.
    #[test]
    fn operand_labels_name_the_source_curve() {
        let cap = meta(1, "S1", Some(1), TraceKind::Transfer, captured());
        let names = |m: MeasId| (m == MeasId(1)).then_some("Main L");
        assert_eq!(
            crate::math::stored_operand_label(&cap, names),
            "S1 (stored, Main L S1)"
        );
        let imported = TraceSource::Imported {
            file_name: "x.txt".into(),
            format: ImportFormat::AnalyzerText,
            notes: Vec::new(),
            ir_file: None,
            level_difference: false,
        };
        let imp = meta(2, "REW", Some(2), TraceKind::Transfer, imported);
        assert!(crate::math::stored_operand_label(&imp, names).ends_with("(stored, S2)"));
        assert_eq!(crate::math::live_operand_label("Main L"), "Main L (live)");
    }

    /// Every stored RTA's row says the weighting in its bands, or that it is not known.
    #[test]
    fn an_rtas_row_names_its_weighting() {
        let row = |weighting| {
            let scale = LevelScale::Dbfs;
            let t = meta(
                1,
                "PA",
                None,
                TraceKind::Rta { scale, weighting },
                captured(),
            );
            let item = TraceItem {
                meta: &t,
                has_data: true,
                color: Color::WHITE,
                eq: None,
            };
            trace_rows(&[item], None)[0].describe.clone()
        };
        let a = row(Some(ac2_proto::model::Weighting::A));
        assert!(a.starts_with("RTA capture · A-weighted"), "{a}");
        let none = row(None);
        assert!(
            none.starts_with("RTA capture · weighting not recorded"),
            "{none}"
        );
    }

    fn swept() -> TraceSource {
        TraceSource::Sweep {
            meas: MeasId(3),
            meas_name: "Genelec".into(),
            run: SweepId(1),
            number: 1,
            epoch: StreamEpoch(1),
            sweep: EssSpec {
                start: Hz(20.0),
                end: Hz(20_000.0),
                duration: Seconds(1.0),
                fade_in: Seconds(0.0),
                fade_out: Seconds(0.0),
            },
            level: Dbfs(-20.0),
            repeats: 1,
            lf_harmonics: LfHarmonics::Standard,
            reference_input: 0,
            measurement_input: 1,
            input_name: "Input 1".into(),
            input_kind: ac2_proto::model::SweepInputKind::Mic,
        }
    }

    fn imported() -> TraceSource {
        TraceSource::Imported {
            file_name: "house.txt".into(),
            format: ImportFormat::AnalyzerText,
            notes: vec![],
            ir_file: None,
            level_difference: false,
        }
    }

    #[test]
    fn every_kind_is_named() {
        let cases = [
            (TraceKind::Transfer, captured(), "capture"),
            (TraceKind::Sweep, swept(), "sweep run"),
            (TraceKind::Transfer, imported(), "imported"),
            (TraceKind::Sweep, imported(), "imported sweep"),
            (TraceKind::Target, imported(), "target"),
            (
                TraceKind::Target,
                TraceSource::Generated {
                    curve: TargetCurve::Flat,
                },
                "target",
            ),
            (
                TraceKind::Spectrum {
                    scale: LevelScale::Dbfs,
                    level: ac2_proto::model::SpecLevel::Tone,
                },
                captured(),
                "spectrum capture",
            ),
            (
                TraceKind::Rta {
                    scale: LevelScale::Dbfs,
                    weighting: None,
                },
                captured(),
                "RTA capture",
            ),
            (
                TraceKind::Transfer,
                TraceSource::Average {
                    traces: vec![],
                    method: AverageMethod::Power,
                    reference: DelayReference::Fixed {
                        delay: Seconds(0.0),
                    },
                    level_difference: false,
                },
                "average",
            ),
            (
                TraceKind::Spectrum {
                    scale: LevelScale::Dbfs,
                    level: ac2_proto::model::SpecLevel::Tone,
                },
                math(MathExpr::Binary {
                    a: Operand::Meas { meas: MeasId(1) },
                    op: MathOp::Subtract,
                    b: Operand::Trace { trace: TraceId(2) },
                }),
                "A − B",
            ),
            (
                TraceKind::Transfer,
                math(MathExpr::Binary {
                    a: Operand::Meas { meas: MeasId(1) },
                    op: MathOp::Divide,
                    b: Operand::Meas { meas: MeasId(2) },
                }),
                "A ÷ B",
            ),
            (
                TraceKind::Transfer,
                math(MathExpr::Average {
                    of: vec![],
                    method: AverageMethod::Power,
                }),
                "math average",
            ),
        ];
        for (kind, source, want) in cases {
            assert_eq!(kind_name(&meta(1, "x", None, kind, source)), want);
        }
    }

    #[test]
    fn a_fine_lf_harmonics_run_says_so() {
        let mut fine = meta(5, "Sweep 1", None, TraceKind::Sweep, swept());
        assert_eq!(run_settings(&fine).as_deref(), Some("1 s −20.0 dBFS"));
        if let TraceSource::Sweep { lf_harmonics, .. } = &mut fine.source {
            *lf_harmonics = LfHarmonics::Fine;
        }
        assert_eq!(
            run_settings(&fine).as_deref(),
            Some("1 s −20.0 dBFS · LF harmonics fine")
        );
    }

    #[test]
    fn rows_list_slotted_first_then_by_order_and_name_each_trace() {
        let sweep_b = meta(7, "Sweep 2", None, TraceKind::Sweep, swept());
        let sweep_a = meta(5, "Sweep 1", None, TraceKind::Sweep, swept());
        let mut slot3 = meta(9, "Main L S3", Some(3), TraceKind::Transfer, captured());
        slot3.edit.visible = false;
        slot3.edit.smoothing = Some(Smoothing {
            fraction: SmoothingFraction::Sixth,
            mode: SmoothingMode::MagnitudePhase,
        });
        let target = meta(2, "house", None, TraceKind::Target, imported());
        let items = [
            TraceItem {
                meta: &sweep_b,
                has_data: true,
                color: Color::from_rgba8([10, 20, 30, 255]),
                eq: None,
            },
            TraceItem {
                meta: &slot3,
                has_data: true,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            },
            TraceItem {
                meta: &sweep_a,
                has_data: false,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            },
            TraceItem {
                meta: &target,
                has_data: true,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            },
        ];
        let rows = trace_rows(&items, Some(TraceId(7)));
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["Main L S3", "house", "Sweep 1", "Sweep 2"]);
        let selected: Vec<bool> = rows.iter().map(|r| r.selected).collect();
        assert_eq!(selected, [false, false, false, true]);
        assert_eq!(
            rows[0].details,
            [
                "capture · slot 3 · hidden · 1/6 oct",
                "capture · slot 3 · hidden",
                "capture · slot 3",
                "capture",
            ]
        );
        assert!(!rows[0].shown);
        assert_eq!(rows[0].describe, "capture · slot 3 · hidden · 1/6 oct");
        assert_eq!(rows[1].details, ["target"]);
        assert_eq!(
            rows[2].details,
            [
                "sweep run · 1 s −20.0 dBFS · no data yet",
                "sweep run · 1 s −20.0 dBFS",
                "sweep run"
            ]
        );
        assert_eq!(rows[3].details, ["sweep run · 1 s −20.0 dBFS", "sweep run"]);
        assert_eq!(rows[3].describe, "sweep run · 1 s −20.0 dBFS");
        assert_eq!(rows[3].color, Color::from_rgba8([10, 20, 30, 255]));
    }

    #[test]
    fn details_shorten_towards_the_kind() {
        let mut t = meta(4, "FOH", Some(1), TraceKind::Transfer, captured());
        t.edit.locked = true;
        t.edit.smoothing = Some(Smoothing {
            fraction: SmoothingFraction::Third,
            mode: SmoothingMode::Magnitude,
        });
        let rows = trace_rows(
            &[TraceItem {
                meta: &t,
                has_data: true,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            }],
            None,
        );
        let d = &rows[0].details;
        assert_eq!(d[0], "capture · slot 1 · locked · 1/3 oct mag only");
        assert_eq!(d.last().map(String::as_str), Some("capture"));
        for w in d.windows(2) {
            assert!(w[0].chars().count() > w[1].chars().count(), "{d:?}");
        }
    }

    /// The details line of one trace with `delay_nudge` (seconds), hidden or shown.
    fn nudged_details(nudge_s: f64, visible: bool) -> Vec<String> {
        let mut t = meta(4, "FOH", Some(1), TraceKind::Transfer, captured());
        t.edit.delay_nudge = Seconds(nudge_s);
        t.edit.visible = visible;
        t.edit.smoothing = Some(Smoothing {
            fraction: SmoothingFraction::Sixth,
            mode: SmoothingMode::MagnitudePhase,
        });
        let rows = trace_rows(
            &[TraceItem {
                meta: &t,
                has_data: true,
                color: Color::from_rgba8([1, 2, 3, 255]),
                eq: None,
            }],
            None,
        );
        rows[0].details.clone()
    }

    #[test]
    fn rows_say_a_delay_as_a_measurement_row_does() {
        assert_eq!(
            nudged_details(0.000_3, true)[0],
            "capture · slot 1 · delay +0.30 ms from arrival · 1/6 oct"
        );
        assert_eq!(
            nudged_details(-0.000_1, true)[0],
            "capture · slot 1 · delay −0.10 ms from arrival · 1/6 oct"
        );
        // A one-sample step at 48 kHz still reads as a delay.
        assert_eq!(
            nudged_details(1.0 / 48_000.0, true)[0],
            "capture · slot 1 · delay +0.021 ms from arrival · 1/6 oct"
        );
        assert_eq!(nudged_details(0.0, true)[0], "capture · slot 1 · 1/6 oct");
        // Hidden stays next to the kind and slot; the delay drops before it when narrow.
        let d = nudged_details(-0.000_25, false);
        assert_eq!(
            d[0],
            "capture · slot 1 · hidden · delay −0.25 ms from arrival · 1/6 oct"
        );
        assert_eq!(d[1], "capture · slot 1 · hidden");
    }

    #[test]
    fn an_eq_set_and_a_generated_curve_say_what_they_are_under_their_name() {
        let mut eq_curve = meta(
            9,
            "EQ 1",
            None,
            TraceKind::Transfer,
            TraceSource::Eq {
                meas: MeasId(1),
                set: EqSetId(1),
                rev: 5,
            },
        );
        eq_curve.edit.locked = true;
        let section = EqSection {
            enabled: true,
            shape: EqShape::Gain { gain: Db(-1.0) },
        };
        let mut set = EqSet {
            id: EqSetId(1),
            rev: 5,
            body: EqBody {
                name: "EQ 1".into(),
                realisation: EqRealisation::Analog,
                peak_q: PeakQ::HalfGain,
                enabled: true,
                sections: vec![section; 3],
            },
            in_console: None,
            trace: TraceId(9),
        };
        let loud = meta(
            3,
            "loudness 85 → 100 phon",
            None,
            TraceKind::Target,
            TraceSource::Generated {
                curve: TargetCurve::loudness_shift(),
            },
        );
        let flat = meta(
            4,
            "flat",
            None,
            TraceKind::Target,
            TraceSource::Generated {
                curve: TargetCurve::Flat,
            },
        );
        let rows = |set: &EqSet| {
            let items: Vec<TraceItem<'_>> = [(&eq_curve, Some(set)), (&loud, None), (&flat, None)]
                .into_iter()
                .map(|(meta, eq)| TraceItem {
                    meta,
                    has_data: true,
                    color: Color::from_rgba8([1, 2, 3, 255]),
                    eq,
                })
                .collect();
            trace_rows(&items, None)
                .into_iter()
                .map(|r| (r.name, r.details))
                .collect::<Vec<_>>()
        };
        let r = rows(&set);
        let of = |n: &str| {
            r.iter()
                .find(|x| x.0 == n)
                .map(|x| x.1.clone())
                .unwrap_or_default()
        };
        assert_eq!(of("EQ 1"), ["EQ · 3 sections", "EQ"]);
        assert_eq!(
            of("loudness 85 → 100 phon"),
            [
                "target · generated · perceived shift, not an EQ target; extrapolated above 90 phon (ISO 226:2023)",
                "target · generated",
                "target"
            ]
        );
        assert_eq!(of("flat"), ["target · generated", "target"]);
        set.body.enabled = false;
        set.body.sections.truncate(1);
        let r = rows(&set);
        assert_eq!(
            r.iter()
                .find(|x| x.0 == "EQ 1")
                .map(|x| x.1.clone())
                .unwrap_or_default(),
            ["EQ · 1 section · bypassed", "EQ · 1 section", "EQ"]
        );
    }

    /// A walk's capture says where it was taken and whether before ready; a redone point's
    /// old capture says it is superseded and its row is dimmed.
    #[test]
    fn walk_captures_name_their_point_and_superseded_ones_dim() {
        let mut t = meta(5, "P3 · Main L", None, TraceKind::Transfer, captured());
        t.position = Some(TracePosition {
            label: "P3".into(),
            at: [1.0, 2.0, 1.2],
            plan: "Hall".into(),
            walk: WalkId(1),
        });
        t.captured_unsettled = true;
        fn item(t: &TraceMeta) -> TraceItem<'_> {
            TraceItem {
                meta: t,
                has_data: true,
                color: Color::WHITE,
                eq: None,
            }
        }
        let r = trace_rows(&[item(&t)], None).remove(0);
        assert_eq!(r.details[0], "capture · at P3 · unsettled");
        assert!(!r.superseded);
        t.superseded = true;
        let r = trace_rows(&[item(&t)], None).remove(0);
        assert_eq!(r.details[0], "capture · at P3 · unsettled · superseded");
        assert!(r.superseded);
    }
}
