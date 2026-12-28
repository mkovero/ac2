//! Bar, ticks and number are one scale in one unit: the number under a bar, read against
//! the ticks beside it, is where the bar ends.

use super::bars::{bar_rects, scene};
use super::*;
use crate::primitives::{Label, Scene, VAlign};
use crate::view::PlotChrome;

fn input(label: &str, scale: Scale, offers_vu: bool, dbfs: f32) -> ProgrammeInput {
    ProgrammeInput {
        label: label.into(),
        scale,
        ppm: Some(dbfs),
        true_peak_dbtp: Some(dbfs + 1.0),
        max: Some(dbfs + 2.0),
        overs: 0,
        clipped: false,
        flying_peak: Some(dbfs + 1.5),
        offers_vu,
        remote: None,
    }
}

/// A figure as the scene writes it.
fn number(t: &str) -> Option<f64> {
    t.replace('−', "-").replace('+', "").parse().ok()
}

/// The tick labels (value, y) and the head of the scale column left of the bar at `x`.
fn column(s: &Scene, x: f32) -> (Vec<(f64, f32)>, String) {
    let labels: Vec<&Label> = s.layers.iter().flat_map(|l| &l.labels).collect();
    let tick = |l: &&&Label| l.anchor.v == VAlign::Center && number(&l.text).is_some();
    let at = labels
        .iter()
        .filter(tick)
        .map(|l| l.pos[0])
        .filter(|&lx| lx < x)
        .fold(f32::MIN, f32::max);
    let ticks = labels
        .iter()
        .filter(tick)
        .filter(|l| l.pos[0] == at)
        .filter_map(|l| Some((number(&l.text)?, l.pos[1])))
        .collect();
    let head = labels
        .iter()
        .find(|l| l.anchor.v == VAlign::Top && l.pos[0] == at)
        .map(|l| l.text.clone())
        .unwrap_or_default();
    (ticks, head)
}

/// Every bar of `inputs` read against its own ticks gives the number under it.
fn read_true(inputs: Vec<ProgrammeInput>, ballistic: Ballistic, h: f32) {
    let p = pane_of(inputs, None, ballistic);
    let s = scene(&p, PlotChrome::Full, 900.0, h);
    let bars = bar_rects(&s);
    assert_eq!(bars.len(), p.inputs.len());
    for (bar, i) in bars.iter().zip(&p.inputs) {
        let text = i.ppm_text(ballistic);
        let what = format!("{ballistic:?} {:?} {text} h {h}", i.scale);
        let (value, unit) = text.split_once(' ').expect("a number and its unit");
        let shown = number(value).expect("a figure");
        let (mut ticks, head) = column(&s, bar.x);
        assert_eq!(head, unit, "{what}: the column's unit");
        assert!(ticks.len() >= 2, "{what}: {ticks:?}");
        assert!(
            ticks.iter().all(|t| t.0 % 10.0 == 0.0),
            "{what}: round numbers {ticks:?}"
        );
        ticks.sort_by(|a, b| a.0.total_cmp(&b.0));
        let top = s
            .layers
            .iter()
            .flat_map(|l| &l.rects)
            .filter(|r| r.rect.x == bar.x && r.rect.w == bar.w && r.rect.h > 2.0)
            .filter(|r| r.rect != *bar)
            .map(|r| r.rect.y)
            .next()
            .unwrap_or_else(|| panic!("{what}: no fill"));
        let k = ticks
            .windows(2)
            .position(|w| w[0].0 <= shown && shown <= w[1].0)
            .unwrap_or_else(|| panic!("{what}: no ticks around it in {ticks:?}"));
        let ((v0, y0), (v1, y1)) = (ticks[k], ticks[k + 1]);
        let read = v0 + (v1 - v0) * f64::from((top - y0) / (y1 - y0));
        // The number rounds to 0.05; a scale shared by near-equal sensitivities adds as much.
        assert!((read - shown).abs() <= 0.11, "{what}: the bar reads {read}");
        // The bar's grid lines sit at the ticks.
        let lines: Vec<f32> = s
            .layers
            .iter()
            .flat_map(|l| &l.polylines)
            .filter(|l| l.points[0][0] == bar.x)
            .map(|l| l.points[0][1])
            .collect();
        for (v, y) in &ticks {
            assert!(
                lines.iter().any(|l| (l - y).abs() < 0.01),
                "{what}: no line at {v}"
            );
        }
    }
}

const DBU: Scale = Scale::Dbu { fs_dbu: 13.0 };
const SPL: Scale = Scale::DbSpl { fs_db_spl: 117.3 };

#[test]
fn a_bar_against_its_ticks_reads_its_number() {
    for ballistic in [
        Ballistic::TruePeak,
        Ballistic::Type1,
        Ballistic::Type2,
        Ballistic::Vu,
    ] {
        for scale in [Scale::Dbfs, DBU, Scale::Dbu { fs_dbu: 24.27 }, SPL] {
            let vu = matches!(scale, Scale::Dbu { .. });
            for dbfs in [-8.4, -12.34, -29.5, -44.9] {
                for h in [140.0, 500.0] {
                    if h < 200.0 && dbfs != -29.5 {
                        // Few ticks on a short bar: one level that every scale brackets.
                        continue;
                    }
                    read_true(vec![input("Main", scale, vu, dbfs)], ballistic, h);
                }
            }
        }
    }
}

/// Sides and neighbours of different units or sensitivities each read true; those that
/// share a scale share its column.
#[test]
fn neighbours_on_different_scales_each_read_true() {
    let l = input("L", DBU, true, -9.0);
    let r = input("R", Scale::Dbu { fs_dbu: 18.6 }, true, -9.0);
    read_true(vec![l.clone(), r.clone()], Ballistic::Type1, 500.0);
    let all = vec![
        l.clone(),
        r,
        input("Mic", SPL, false, -20.0),
        input("Aes", Scale::Dbfs, false, -20.0),
    ];
    read_true(all, Ballistic::Type2, 500.0);
    // Two sides calibrated apart read one column while the figures cannot tell them apart.
    let near = input("R", Scale::Dbu { fs_dbu: 13.04 }, true, -9.0);
    let p = pane_of(vec![l, near], None, Ballistic::Vu);
    let one = pane_of(vec![p.inputs[0].clone()], None, Ballistic::Vu);
    assert_eq!(p.scale_cols_w(11.0), one.scale_cols_w(11.0));
    read_true(p.inputs, Ballistic::Vu, 500.0);
}

/// An input whose rig sent no level reads no scale: it opens no column of its own, so a
/// link that drops moves no bar beside it.
#[test]
fn an_absent_remote_input_opens_no_column() {
    let line = input("L", DBU, true, -9.0);
    let gone = input("R", Scale::Dbfs, false, -9.0).of_rig(
        None,
        RemoteLevelState::Absent {
            reason: LevelAbsence::LinkDown,
        },
    );
    let w = |i: Vec<ProgrammeInput>| pane_of(i, None, Ballistic::Type1).scale_cols_w(11.0);
    assert_eq!(w(vec![line.clone(), gone.clone()]), w(vec![line.clone()]));
    assert_eq!(w(vec![gone, line.clone()]), w(vec![line]));
}

/// A mic at 100 dB SPL and above keeps its number whole at every width. The unit goes whole
/// or not at all, by the room and not by the level, and never where one bar has its least
/// width and the reading stands alone on its row.
#[test]
fn a_loud_mic_keeps_its_number_and_its_whole_unit() {
    let read = |bars: usize, w: f32, dbfs: f32| -> Vec<String> {
        let mics = (0..bars).map(|_| input("M", SPL, false, dbfs)).collect();
        let p = pane_of(mics, None, Ballistic::Type1);
        texts(&scene(&p, PlotChrome::Full, w, 450.0))
    };
    let small = crate::theme::Theme::dark().small_font_size;
    let narrow = scale_w(ScaleKind::DbSpl, small) + BAR_MIN_W + 2.0 * 10.0;
    for w in [900.0, 400.0, narrow] {
        let t = read(1, w, -17.0);
        assert!(t.contains(&"103.3 dB SPL".to_owned()), "{w}: {t:?}");
    }
    assert!(read(1, 900.0, -17.0).contains(&"105.3 dB SPL".to_owned()));
    let whole = |t: &[String]| t.iter().filter(|t| t.ends_with(" dB SPL")).count();
    for bars in [1, 2, 3, 8] {
        for w in [900.0, 400.0, 250.0, narrow] {
            let (loud, quiet) = (read(bars, w, -17.0), read(bars, w, -30.0));
            assert!(
                !loud.iter().any(|t| t.ends_with('…')),
                "{bars} at {w}: {loud:?}"
            );
            for n in ["103.3", "105.3"] {
                assert!(loud.iter().any(|t| t.starts_with(n)), "{bars} at {w}: {n}");
            }
            assert_eq!(whole(&loud), whole(&quiet), "{bars} at {w}");
        }
    }
}
