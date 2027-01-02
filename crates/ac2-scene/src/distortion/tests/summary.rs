//! The run's summary lines: where a maximum is taken from.

use super::*;

/// `data()` with every distortion curve unresolved below 140 Hz, where H2 reads −9.6 dB and
/// the loopback's own H2 −20 dB; above, −40 dB and −44 dB. H3 and the crosstalk count only
/// down there; the response itself is unresolved below 45 Hz.
fn with_coarse_lows() -> TraceData {
    let mut d = data();
    let f = grid().centres();
    let curve = |low: f32, high: f32| DistortionCurve {
        level_db: f
            .iter()
            .map(|x| if *x < 140.0 { low } else { high })
            .collect(),
        floor_db: vec![-90.0; f.len()],
    };
    let order = |order: u8, low: f32, high: f32| HarmonicCurve {
        order,
        curve: curve(low, high),
    };
    let s = d.sweep.as_mut().unwrap();
    s.harmonics = vec![order(2, -9.6, -40.0), order(3, -30.0, -100.0)];
    s.reference_harmonics = Some(vec![order(2, -20.0, -44.0), order(3, -30.0, -100.0)]);
    s.crosstalk = vec![CrosstalkCurve {
        input: 5,
        name: "in 6".into(),
        mic: None,
        mic_curve: None,
        curve: DistortionCurve {
            level_db: f
                .iter()
                .map(|x| if *x < 40.0 { -30.0 } else { -60.0 })
                .collect(),
            floor_db: vec![-90.0; f.len()],
        },
    }];
    let below = |hi: f64| Unresolved {
        resolution: Resolution::FortyEighth,
        ranges: vec![FreqRange {
            lo_hz: Hz(20.0),
            hi_hz: Hz(hi),
        }],
    };
    s.unresolved = Some(SweepUnresolved {
        response: below(45.0),
        harmonics: below(140.0),
    });
    read(d)
}

/// The maxima are of the columns the windows resolve; an order that counts only where they
/// do not says so and gives no number.
#[test]
fn the_maxima_are_of_resolved_columns_only() {
    let d = with_coarse_lows();
    let (s, said) = super::super::read(&d).unwrap();
    let t = summary_text(s, said).readings;
    let line = |start: &str| {
        let l = t.iter().find(|l| l.starts_with(start));
        l.unwrap_or_else(|| panic!("no {start} in {t:#?}")).clone()
    };
    let h2 = line("max H2 ");
    assert!(h2.contains("−40.0 dB  1.00 % at "), "{h2}");
    assert_eq!(
        line("max H3 "),
        "max H3          above the noise only where not resolved"
    );
    let r2 = line("max reference H2");
    assert!(r2.contains("−44.0 dB"), "{r2}");
    assert_eq!(
        line("max reference H3"),
        "max reference H3 above the noise only where not resolved"
    );
    let x = line("crosstalk in 6");
    assert!(x.contains("highest −60.0 dB at "), "{x}");
}

/// THD at a frequency the window does not resolve says so beside its number.
#[test]
fn a_thd_value_in_the_unresolved_range_says_so() {
    let d = with_coarse_lows();
    let (s, said) = super::super::read(&d).unwrap();
    let t = summary_text(s, said).readings;
    let marked: Vec<bool> = t
        .iter()
        .filter(|l| l.starts_with("THD at ") && l.contains('%'))
        .map(|l| l.ends_with(" · not resolved"))
        .collect();
    assert_eq!(marked.first(), Some(&true), "100 Hz: {t:#?}");
    assert!(marked[1..].iter().all(|m| !m), "{t:#?}");
}
