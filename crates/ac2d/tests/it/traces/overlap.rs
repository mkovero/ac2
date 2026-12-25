//! `align.overlap`: where two transfer curves overlap, of the curves as they are displayed.

use super::*;
use ac2_core::align::overlap::overlap;

fn band_of(c: &mut Client, a: Operand, b: Operand) -> Option<AlignBand> {
    match c.ok(Command::AlignOverlap { a, b }) {
        ac2_proto::ReplyBody::AlignOverlap { band } => band,
        other => panic!("{other:?}"),
    }
}

/// A sub falling and a main rising by 40 dB a decade from 90 Hz on: they are within 6 dB of
/// each other from 90·10^(−6/40) = 64 Hz to 127 Hz.
#[test]
fn two_curves_overlap_where_both_play_alike() {
    let mut r = rig("overlap");
    let text = |sign: f64| -> String {
        let lines = (0..=480).map(|i| {
            let f = 20.0 * 2f64.powf(f64::from(i) / 48.0);
            let db = (sign * 40.0 * (f / 90.0).log10()).min(0.0);
            format!("{f:.4}\t{db:.4}\t0.0\n")
        });
        format!(
            "Frequency (Hz)\tMagnitude (dB)\tPhase (degrees)\n{}",
            lines.collect::<String>()
        )
    };
    let mut stored = |name: &str, sign: f64| Operand::Trace {
        trace: r
            .c
            .import_trace(Import {
                file_name: name.into(),
                format: ImportFormat::AnalyzerText,
                role: ImportRole::Trace,
                ir: None,
                owner: TraceOwner::Imported,
                content: Blob(text(sign).into_bytes()),
            })
            .id,
    };
    let (sub, main) = (stored("sub.txt", -1.0), stored("main.txt", 1.0));
    let band = band_of(&mut r.c, sub, main).expect("an overlap");
    // On the 1/48 grid's columns within, to two digits.
    assert!((64.0..=66.0).contains(&band.lo_hz.0), "{band:?}");
    assert!((120.0..=130.0).contains(&band.hi_hz.0), "{band:?}");

    // The live curve and a capture of it: what the app's own columns of the two give.
    let live = Operand::Meas { meas: MeasId(1) };
    r.c.ok(Command::MeasStop { meas: MeasId(1) });
    let got = late_frames_until(&r.h, &[b"d/1/tf"], |g| {
        g.iter().any(|f| matches!(f.data, FrameData::Tf(_)))
    });
    let tf = got.iter().find_map(|f| match &f.data {
        FrameData::Tf(t) => Some(t),
        _ => None,
    });
    let t = r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "captured".into(),
        slot: None,
    });
    let d = data(&mut r.c, t.id);
    let freqs = r.c.grid(Command::GridGet { grid_id: t.grid_id }).centres();
    let want = overlap(&freqs, &tf.expect("a curve").mag, &d.mag_db).map(|(lo, hi)| AlignBand {
        lo_hz: Hz(lo),
        hi_hz: Hz(hi),
    });
    assert!(want.is_some());
    assert_eq!(
        band_of(&mut r.c, live, Operand::Trace { trace: t.id }),
        want
    );

    // No result yet: nothing to say. A level is no transfer curve: refused.
    r.c.ok(Command::MeasCreate {
        config: transfer("second"),
    });
    let second = Operand::Meas { meas: MeasId(2) };
    assert_eq!(band_of(&mut r.c, second, live), None);
    r.c.ok(Command::MeasCreate {
        config: crate::remote_inputs::spectrum(1),
    });
    let level = Operand::Meas { meas: MeasId(3) };
    let e = r.c.call(Command::AlignOverlap { a: level, b: live });
    let e = e.unwrap_err();
    assert_eq!(e.code, ErrorCode::Invalid, "{e:?}");
    assert!(e.msg.ends_with(" is no transfer function"), "{}", e.msg);
    r.h.shutdown();
}
