//! The tones a captured spectrum keeps ([`CapturedTone`]), on its display columns.
//!
//! Smoothing is a power average that suits a floor and buries a tone in it, and a tone
//! between bins stands above its highest bin by the window's scallop. The live curve
//! therefore keeps the main lobes of the generator's sine out of its smoothing and draws
//! each tone at the level read for it; a capture of it is displayed the same way, or the
//! two would disagree at the tone by the smoothing's 15 dB and more.

use ac2_proto::GridDef;
use ac2_proto::model::{CapturedTone, Smoothing};

use crate::columns::Columns;

/// The columns of `grid` on a main lobe of `tones`.
fn lobe_columns(grid: &GridDef, tones: &[CapturedTone]) -> Vec<usize> {
    grid.centres()
        .iter()
        .enumerate()
        .filter(|(_, f)| {
            tones
                .iter()
                .any(|t| t.lobe.lo_hz.0 <= **f && **f < t.lobe.hi_hz.0)
        })
        .map(|(i, _)| i)
        .collect()
}

/// `c` smoothed by `s` but for the main lobes of `tones`: their columns are gaps to the
/// smoothing and stay as measured.
pub(crate) fn smooth_floor(
    grid: &GridDef,
    c: &Columns,
    s: Smoothing,
    tones: &[CapturedTone],
) -> Columns {
    let lobes = lobe_columns(grid, tones);
    let mut floor = c.clone();
    for &i in &lobes {
        if let Some(v) = floor.mag_db.get_mut(i) {
            *v = f32::NAN;
        }
    }
    let mut out = crate::smooth::smooth(grid, &floor, s);
    for &i in &lobes {
        if let (Some(v), Some(m)) = (out.mag_db.get_mut(i), c.mag_db.get(i)) {
            *v = *m;
        }
    }
    out
}

/// Each read tone at its level, in the column whose band holds its frequency. One whose live
/// display column measured higher, or that could not be read for another tone there, is drawn
/// at no level of its own: its column and the one that stood higher are shown as measured
/// (`raw`, the stored columns), unsmoothed.
pub(crate) fn draw(grid: &GridDef, mag_db: &mut [f32], raw: &[f32], tones: &[CapturedTone]) {
    if tones.is_empty() {
        return;
    }
    let edges = grid.edges();
    let column = |f: f64| {
        let i = edges.partition_point(|e| e.1 <= f);
        edges.get(i).is_some_and(|e| e.0 <= f).then_some(i)
    };
    for t in tones {
        let own = column(t.freq.0);
        match t.louder {
            None => {
                let Some(level) = t.level else { continue };
                if let Some(v) = own.and_then(|i| mag_db.get_mut(i)) {
                    *v = level as f32;
                }
            }
            Some(r) => {
                let higher = column(0.5 * (r.lo_hz.0 + r.hi_hz.0));
                for i in own.into_iter().chain(higher) {
                    if let (Some(v), Some(m)) = (mag_db.get_mut(i), raw.get(i)) {
                        *v = *m;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::{FreqRange, SmoothingFraction, SmoothingMode};
    use ac2_proto::units::Hz;

    /// A tone between bins 40 and 41 on a flat floor: smoothed, the floor beside its lobe
    /// stays at the floor and the lobe as measured; drawn, the bin holding it reads its
    /// level. Smoothed without its tone the same curve lifts the floor by tens of dB.
    #[test]
    fn a_tone_stays_out_of_the_smoothing_and_is_drawn_at_its_level() {
        let grid = GridDef::Linear {
            fs: Hz(1024.0),
            n: 1024,
        };
        let mut mag_db = vec![-100.0f32; 513];
        mag_db[39..43].copy_from_slice(&[-35.0, -21.4, -21.4, -35.0]);
        let c = Columns {
            mag_db,
            phase_deg: None,
            coherence: None,
        };
        let tone = CapturedTone {
            order: 1,
            freq: Hz(40.5),
            level: Some(-20.0),
            lobe: FreqRange {
                lo_hz: Hz(38.5),
                hi_hz: Hz(42.5),
            },
            louder: None,
        };
        let s = Smoothing {
            fraction: SmoothingFraction::Third,
            mode: SmoothingMode::Magnitude,
        };
        let mut out = smooth_floor(&grid, &c, s, &[tone]);
        for i in (30..52).filter(|i| !(39..43).contains(i)) {
            let v = out.mag_db[i];
            assert!((v + 100.0).abs() < 1e-3, "bin {i}: {v}");
        }
        assert_eq!(out.mag_db[39..43], c.mag_db[39..43]);
        draw(&grid, &mut out.mag_db, &c.mag_db, &[tone]);
        assert_eq!(out.mag_db[41], -20.0);
        assert_eq!(out.mag_db[40], -21.4);
        assert!(smooth_floor(&grid, &c, s, &[]).mag_db[38] > -40.0);
        // A tone without a level is kept out of the smoothing and drawn nowhere.
        let unread = CapturedTone {
            level: None,
            ..tone
        };
        let mut m = c.mag_db.clone();
        draw(&grid, &mut m, &c.mag_db, &[unread]);
        assert_eq!(m, c.mag_db);
        // Where bin 45 stood higher in its live column, both bins are as measured.
        let hidden = CapturedTone {
            louder: Some(FreqRange {
                lo_hz: Hz(44.5),
                hi_hz: Hz(45.5),
            }),
            ..tone
        };
        // And so where another tone kept it from being read.
        let other = CapturedTone {
            level: None,
            ..hidden
        };
        for t in [hidden, other] {
            let mut m = vec![-90.0; c.mag_db.len()];
            draw(&grid, &mut m, &c.mag_db, &[t]);
            for (i, v) in m.iter().enumerate() {
                let want = match i {
                    41 | 45 => c.mag_db[i],
                    _ => -90.0,
                };
                assert_eq!(*v, want, "bin {i}");
            }
        }
    }
}
