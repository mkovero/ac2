//! What a silent reference leaves of a transfer result, and what a capture keeps of it: the
//! averages stay up with the part that is from before the silence marked, a capture stores
//! the marks, a walk's capture refuses it, and with nothing taken in there is nothing to
//! capture.

use super::*;

fn capture(c: &mut Client, name: &str) -> Result<ac2_proto::ReplyBody, ac2_proto::ProtoError> {
    c.call(Command::TraceCapture {
        meas: MeasId(1),
        name: name.into(),
        slot: None,
    })
}

/// Everything the measurement holds stale: a capture's marks cover the curve.
#[track_caller]
fn all_stale(t: &TraceMeta, min_age: f64) {
    let s = t.stale.as_deref().expect("marked");
    assert!(!s.columns.is_empty(), "{s:?}");
    for f in [40.0, 100.0, 1000.0, 10_000.0] {
        let r = s
            .columns
            .iter()
            .find(|r| (r.lo_hz.0..=r.hi_hz.0).contains(&f))
            .unwrap_or_else(|| panic!("{f} Hz: {s:?}"));
        assert!(r.age.0 > min_age, "{f} Hz: {s:?}");
    }
}

#[test]
fn nothing_taken_in_is_not_captured() {
    let mut r = rig("stale");
    let gain_db = 20.0 * f32::log10(ACOUSTIC_GAIN);
    r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "live".into(),
        slot: None,
    });

    // The generator stops: the averages restart, so nothing from while it played is held.
    r.c.ok(Command::GenStop {
        which: ac2_proto::model::GenWhich::All,
    });
    run(&mut r.d, 15.0);
    r.c.ok(Command::MeasStop { meas: MeasId(1) });

    // Started again, nothing from before is left; the reference is still silent.
    r.c.ok(Command::MeasStart { meas: MeasId(1) });
    assert_eq!(
        capture(&mut r.c, "restarted").unwrap_err().msg,
        "main: no result to capture yet"
    );
    run(&mut r.d, 3.0);
    assert_eq!(
        capture(&mut r.c, "restarted").unwrap_err().msg,
        "main: reference silent, no result to capture"
    );

    // The stimulus back: fresh results capture again, of what plays now.
    r.c.arm_fire(
        r.tok,
        GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-20.0),
            band: None,
            outputs: vec![0],
        },
    );
    settle(&mut r.d, &mut r.c, &r.sub, r.tok, 0);
    let t = r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "fresh".into(),
        slot: None,
    });
    let d = data(&mut r.c, t.id);
    for i in band() {
        assert!((d.mag_db[i] - gain_db).abs() < 0.3, "{}", d.mag_db[i]);
    }
}

/// The newest `tf` and `ir` metadata the daemon holds for measurement 1.
fn latest(r: &Rig) -> (ac2_proto::frame::TfMeta, Option<StaleAge>) {
    let got = late_frames(&r.h, &[b"d/1/tf", b"d/1/ir"]);
    let tf = got.iter().find_map(|f| match &f.data {
        FrameData::Tf(t) => Some(t.meta.clone()),
        _ => None,
    });
    let ir = got.iter().find_map(|f| match &f.data {
        FrameData::Ir(i) => Some(i.meta.stale),
        _ => None,
    });
    (tf.expect("a tf frame"), ir.flatten())
}

/// The programme pauses for 15 s: the curve stays, marked over its whole width once the
/// pause is past the bound, and a capture stores it with those marks, which an average, a
/// math trace and a session keep. When it plays again the highs renew first and a capture
/// marks only the lows, until nothing from before the pause is left.
#[test]
fn a_pause_marks_the_curve_and_what_is_captured_of_it() {
    let (at, long) = (20.0, 15.0);
    let mut r = rig_on("pause", pausing_rig(at as u64, long as u32));
    let clean = r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "clean".into(),
        slot: None,
    });
    assert_eq!(clean.stale, None);
    // Seconds the stream has run, from the count of blocks.
    let to = |r: &mut Rig, s: f64| {
        let now = r.d.blocks() as f64 * f64::from(BLOCK) / f64::from(FS);
        assert!(s >= now, "{s} s is past: {now} s");
        run(&mut r.d, s - now);
        r.c.ok(Command::GenRefresh { lease_token: r.tok });
        settle(&mut r.d, &mut r.c, &r.sub, r.tok, 0);
    };
    // Each `to` runs 2.5 s on.
    to(&mut r, at - 3.0);
    assert!(latest(&r).0.stale.is_empty());

    to(&mut r, at + 10.0);
    let (held, _) = latest(&r);
    let covered = |m: &ac2_proto::frame::TfMeta, f: f64| {
        m.stale.iter().any(|s| (s.lo_hz.0..=s.hi_hz.0).contains(&f))
    };
    for f in [40.0, 1000.0, 10_000.0] {
        assert!(covered(&held, f), "{f} Hz: {:?}", held.stale);
    }
    assert!(held.filled >= 1.0, "the averages are held");
    let old = r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "old".into(),
        slot: None,
    });
    // The device runs ahead of the wall clock here, which the ages are read on.
    all_stale(&old, 4.0);
    assert!(
        old.stale
            .as_deref()
            .and_then(|s| s.ir)
            .expect("its IR too")
            .0
            > 4.0,
        "{:?}",
        old.stale
    );
    // What was measured is what is stored.
    let d = data(&mut r.c, old.id);
    let gain_db = 20.0 * f32::log10(ACOUSTIC_GAIN);
    for i in band() {
        assert!((d.mag_db[i] - gain_db).abs() < 0.3, "{}", d.mag_db[i]);
    }

    // Playing again: the highs hold only new audio at once, the lows not yet.
    let back = at + long;
    let now = r.d.blocks() as f64 * f64::from(BLOCK) / f64::from(FS);
    run(&mut r.d, back + 1.5 - now);
    r.c.ok(Command::GenRefresh { lease_token: r.tok });
    let end = end_sample(&r.d);
    r.sub
        .frame(Duration::from_secs(10), |f| {
            matches!(f.data, FrameData::Tf(_)) && f.stamp.audio_sample.0 + 1 >= end
        })
        .expect("a frame of all the audio");
    let part = r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "part".into(),
        slot: None,
    });
    let s = part.stale.as_deref().expect("the lows").clone();
    assert!(s.columns.iter().all(|c| c.hi_hz.0 < 1000.0), "{s:?}");
    assert!(s.columns.iter().any(|c| c.lo_hz.0 < 40.0), "{s:?}");
    // Its windows are a third of a second: the IR is new before the lows are.
    assert!(s.ir.is_none(), "{s:?}");

    // What is made of a marked capture is marked as it.
    let avg = r.c.trace(Command::TraceAverage {
        traces: vec![clean.id, part.id],
        method: AverageMethod::Power,
        reference: DelayReference::Trace { trace: clean.id },
        name: "avg".into(),
    });
    assert_eq!(avg.stale.as_deref().map(|s| &s.columns), Some(&s.columns));
    let ratio = math_capture(&mut r, clean.id, MathOp::Divide, part.id, "ratio");
    assert_eq!(ratio.stale.as_deref().map(|s| &s.columns), Some(&s.columns));

    // An EQ set filtering with the marked capture: its curve and its prediction are marked
    // as the capture is, and not once the section is bypassed.
    let edit = |r: &mut Rig, edit| {
        let meas = MeasId(1);
        match r.c.ok(Command::MeasEq { meas, edit }) {
            ac2_proto::ReplyBody::Measurement(m) => m.eq.last().expect("a set").clone(),
            other => panic!("{other:?}"),
        }
    };
    let section = |trace: TraceId| EqSection {
        enabled: true,
        shape: EqShape::Response { trace },
    };
    let set = edit(
        &mut r,
        EqEdit::New {
            name: None,
            realisation: None,
            peak_q: None,
            sections: vec![section(clean.id)],
        },
    );
    let curve = |r: &mut Rig| {
        let all = traces(&mut r.c);
        let t = all.into_iter().find(|t| t.id == set.trace);
        t.expect("the set's curve").stale
    };
    assert_eq!(curve(&mut r), None);
    let put = |r: &mut Rig, base, sections| {
        let mut body = set.body.clone();
        body.sections = sections;
        let set = set.id;
        edit(r, EqEdit::Put { set, base, body }).rev
    };
    let rev = put(&mut r, set.rev, vec![section(part.id)]);
    assert_eq!(curve(&mut r).map(|s| s.columns), Some(s.columns.clone()));
    edit(
        &mut r,
        EqEdit::Predict {
            set: set.id,
            curve: Operand::Trace { trace: clean.id },
            on: true,
        },
    );
    let predicted = "clean after EQ 1";
    let all = r.c.state().measurements;
    let of = all.iter().find(|m| m.config.name == predicted);
    let of = of.expect("the prediction").id;
    for _ in 0..2 {
        run(&mut r.d, 0.5);
        r.c.ok(Command::GenRefresh { lease_token: r.tok });
    }
    let p = r.c.trace(Command::TraceCapture {
        meas: of,
        name: predicted.into(),
        slot: None,
    });
    assert_eq!(p.stale.map(|s| s.columns), Some(s.columns.clone()));
    let bypassed = EqSection {
        enabled: false,
        ..section(part.id)
    };
    let rev = put(&mut r, rev, vec![bypassed]);
    assert_eq!(curve(&mut r), None);
    put(&mut r, rev, vec![section(part.id)]);

    // Renewed to the bottom: nothing marked, live or captured.
    for _ in 0..8 {
        settle(&mut r.d, &mut r.c, &r.sub, r.tok, 0);
    }
    assert!(latest(&r).0.stale.is_empty());
    let new = r.c.trace(Command::TraceCapture {
        meas: MeasId(1),
        name: "new".into(),
        slot: None,
    });
    assert_eq!(new.stale, None);

    let session = || SessionRef::Name {
        name: "paused".into(),
    };
    r.c.ok(Command::FileSave {
        session: session(),
        overwrite: false,
    });
    r.c.ok(Command::FileLoad {
        session: session(),
        discard: true,
    });
    let loaded = traces(&mut r.c);
    for t in [&clean, &old, &part, &avg, &ratio, &new] {
        let l = loaded.iter().find(|l| l.id == t.id).expect("saved");
        assert_eq!(l.stale, t.stale, "{}", t.edit.name);
    }
    // The set's curve is computed again from what was saved.
    assert_eq!(curve(&mut r).map(|c| c.columns), Some(s.columns));
}
