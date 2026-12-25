//! A sweep whose reference is a digital loopback: its noise is exactly zero, so what the
//! analysis leaves of its harmonics is the arithmetic's residue, and reads as such in the
//! summary and under the cursor.
#![allow(clippy::unwrap_used)]

use ac2_proto::Command;
use ac2_proto::model::SweepStatus;
use ac2_scene::distortion::{self, Reading};
use ac2_scene::view::DistortionUnit;

use crate::sweep::{LEVEL, arm, create, request, run_until, setup, start};

#[test]
fn a_digital_loopbacks_harmonics_read_under_what_a_sample_resolves() {
    let (_h, _b, mut c, sub, ka, mut d, token) = setup();
    let meas = create(&mut c, "sweep", request(LEVEL));
    arm(&mut c, token, meas);
    let r = start(&mut c, token, meas);
    let done = run_until(&mut d, &mut c, &sub, &ka, token, |x| {
        x.id == r.id && !x.active()
    });
    let SweepStatus::Done { traces } = done.status else {
        panic!("sweep failed: {:?}", done.status);
    };
    let data = c.trace_data(Command::TraceGet {
        trace: traces[0],
        peaks: Vec::new(),
    });
    let freqs = c
        .grid(Command::GridGet {
            grid_id: data.meta.grid_id,
        })
        .centres();
    let s = data.sweep.unwrap();
    let said = data.sweep_readings.unwrap();
    let reference = s.reference_harmonics.as_ref().unwrap();
    assert!(!reference.is_empty());

    let text = distortion::summary_text(&s, &said).readings.join("\n");
    // At the sweep's edge its leakage stands above the limit in the low orders; the high
    // ones are under it everywhere.
    for order in [4, 5] {
        let line = format!(
            "max {:<12} < \u{2212}144.4 dB everywhere",
            distortion::reference_order_name(order)
        );
        assert!(text.contains(&line), "no {line:?} in\n{text}");
    }
    assert!(!text.contains("0.000000 %"), "{text}");
    let mut limited = 0;
    for (h, r) in reference.iter().zip(&said.reference_harmonics) {
        for (i, f) in freqs.iter().enumerate() {
            let (level, floor) = (h.curve.level_db[i], h.curve.floor_db[i]);
            let r = distortion::reading(&h.curve, r, i);
            if level.is_nan() || level >= -144.4 || floor >= -150.4 {
                continue;
            }
            let read = [DistortionUnit::Db, DistortionUnit::Percent]
                .map(|u| distortion::reading_text(r, u));
            assert_eq!(
                read,
                ["< \u{2212}144.4 dB", "< 0.000007 %"],
                "H{} at {f} Hz: level {level}, floor {floor}",
                h.order,
            );
            limited += 1;
        }
    }
    assert!(limited > 100, "{limited} columns");
    // The acoustic path's own distortion is a level as before.
    let at_1k = ac2_scene::grid::nearest_column(&freqs, 1000.0).unwrap();
    assert!(matches!(
        distortion::reading(&s.harmonics[0].curve, &said.harmonics[0], at_1k),
        Reading::Level(_)
    ));
}
