//! K in a pane with several live curves smooths every one of them.

use super::compared_row::l_with_r_compared;
use super::*;

/// Each measurement the requests update, with its spectrum smoothing.
fn smoothed(r: &[Request]) -> Vec<(MeasId, Option<SmoothingFraction>)> {
    r.iter()
        .filter_map(|r| match r {
            Request::Call {
                cmd: Command::MeasUpdate { meas, config, .. },
                ..
            } => match &config.kind {
                MeasKind::Spectrum { config } => Some((*meas, config.smoothing)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn k_smooths_the_lead_and_the_compared_curve() {
    let mut t = l_with_r_compared();
    let r = t.key("K");
    let got = smoothed(&r);
    assert_eq!(got.len(), 2, "{r:?}");
    assert_eq!(got[0].0, MeasId(2));
    assert_eq!(got[1].0, MeasId(9));
    assert!(got[0].1.is_some());
    assert_eq!(got[0].1, got[1].1, "one smoothing for both");
}

/// The daemon's state again with `f` applied to it: a change made elsewhere.
fn remirror(t: &mut T, f: impl FnOnce(&mut State)) {
    let mut s = t.st.daemon().expect("mirrored").clone();
    f(&mut s);
    t.conn(mirror(s));
}

/// Limiter R at 1/6 octave, L unsmoothed: Shift+K at L's finest step still brings R to L's
/// smoothing, sends L nothing, and says nothing of a limit.
#[test]
fn at_the_last_step_the_compared_curve_comes_to_the_lead() {
    let mut t = l_with_r_compared();
    remirror(&mut t, |s| {
        if let MeasKind::Spectrum { config } = &mut s.measurements[1].config.kind {
            config.smoothing = Some(SmoothingFraction::Sixth);
        }
    });
    let p = t.st.layout.focus;
    assert_eq!(t.st.compared_into(p), [EntryRef::Group { meas: MeasId(9) }]);
    let r = t.key("Shift+K");
    let got = smoothed(&r);
    // The lead, unchanged, is sent nothing (no update, so no toast of one either).
    assert_eq!(got, [(MeasId(9), None)], "{r:?}");
    // Aligned: the limit, and nothing sent.
    remirror(&mut t, |s| {
        if let MeasKind::Spectrum { config } = &mut s.measurements[1].config.kind {
            config.smoothing = None;
        }
    });
    assert!(smoothed(&t.key("Shift+K")).is_empty());
}

/// Limiter R hidden (A): K smooths L alone; R, not drawn, keeps its smoothing.
#[test]
fn k_leaves_a_hidden_compared_curve_alone() {
    let mut t = l_with_r_compared();
    remirror(&mut t, |s| s.measurements[1].visible = false);
    let got = smoothed(&t.key("K"));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].0, MeasId(2));
}

/// A math curve of the lead's own group (L minus a stored trace) is drawn on the lead's
/// pane unmarked: K smooths it with the lead and the compared curve, so every curve the
/// pane draws reads at one smoothing.
#[test]
fn k_smooths_the_leads_own_math_curve() {
    use ac2_proto::model::{MathConfig, MathDomain, MathExpr, MathOp, Operand, TraceOwner};
    let mut t = l_with_r_compared();
    remirror(&mut t, |s| {
        s.traces = vec![stored(4, Some(2), 2)];
        s.measurements.push(meas(
            5,
            "L − t4",
            MeasKind::Math {
                config: MathConfig::of(
                    TraceOwner::Meas { meas: MeasId(2) },
                    MathDomain::Spectrum,
                    MathExpr::Binary {
                        a: Operand::Meas { meas: MeasId(2) },
                        op: MathOp::Subtract,
                        b: Operand::Trace { trace: TraceId(4) },
                    },
                ),
            },
        ));
    });
    let r = t.key("K");
    let mut got: Vec<MeasId> = r
        .iter()
        .filter_map(|r| match r {
            Request::Call {
                cmd: Command::MeasUpdate { meas, .. },
                ..
            } => Some(*meas),
            _ => None,
        })
        .collect();
    got.sort();
    assert_eq!(got, [MeasId(2), MeasId(5), MeasId(9)], "{r:?}");
}
