#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use super::*;

fn fill(seq: u64, filled: f32) -> Fill {
    Fill {
        seq,
        filled,
        settling: filled < 1.0,
        refused: false,
        no_reference: false,
        current: true,
        stale: false,
        awaiting_pick: false,
        old_part: false,
    }
}

const WANT: Want = Want {
    rev: Rev(40),
    awaiting_pick: false,
};

/// The sample TF frame (filled 0.625, still settling, stamped at rev 40) as a client holds
/// it, with `filled` and the topic flags as given.
fn held(filled: f32, stale: bool, broken: bool) -> TopicFrame {
    let mut frame = ac2_proto::samples::tf_frame();
    if let FrameData::Tf(f) = &mut frame.data {
        f.meta.filled = filled;
        f.meta.settling = None;
        f.meta.stale.clear();
    }
    TopicFrame {
        topic: Topic::Data {
            meas: MeasId(1),
            stream: Stream::Tf,
        },
        frame: Arc::new(frame),
        received: Instant::now(),
        since_new: Duration::ZERO,
        age: None,
        stale,
        broken,
    }
}

#[test]
fn a_live_current_frame_counts() {
    let f = Fill::of(&held(1.0, false, false), WANT).unwrap();
    assert!(f.full(), "{f:?}");
    assert_eq!(f.seq, 1234);
}

#[test]
fn a_part_from_before_a_pause_is_not_settled() {
    let mut h = held(1.0, false, false);
    let old = ac2_proto::samples::tf_frame();
    let FrameData::Tf(old) = &old.data else {
        panic!("a tf sample");
    };
    let mut frame = (*h.frame).clone();
    if let FrameData::Tf(f) = &mut frame.data {
        f.meta.stale.clone_from(&old.meta.stale);
    }
    h.frame = Arc::new(frame);
    let f = Fill::of(&h, WANT).unwrap();
    assert!(f.known() && !f.full(), "{f:?}");
}

#[test]
fn a_stale_or_broken_frame_is_no_evidence() {
    for (stale, broken) in [(true, false), (false, true)] {
        let f = Fill::of(&held(1.0, stale, broken), WANT).unwrap();
        assert!(!f.known() && !f.full(), "{f:?}");
        assert_eq!(f.hold(), Some("the daemon's frames stopped"));
        assert_eq!(f.figure(), None);
    }
}

#[test]
fn a_frame_of_an_older_revision_is_no_evidence() {
    let newer = Want {
        rev: Rev(41),
        awaiting_pick: false,
    };
    let f = Fill::of(&held(1.0, false, false), newer).unwrap();
    assert!(!f.current && !f.full(), "{f:?}");
    assert_eq!(f.hold(), Some("computed under an older configuration"));
    // A pick awaited holds a full average back too.
    let pick = Want {
        rev: Rev(40),
        awaiting_pick: true,
    };
    let f = Fill::of(&held(1.0, false, false), pick).unwrap();
    assert!(f.known() && !f.full(), "{f:?}");
}

#[test]
fn a_non_finite_fill_has_no_figure() {
    for v in [f32::NAN, f32::INFINITY] {
        let f = Fill::of(&held(v, false, false), WANT).unwrap();
        assert!(!f.known() && !f.full(), "{f:?}");
        assert_eq!(f.figure(), None);
        assert_eq!(percent(v), None);
        let s = Span::of(Err(Some(f)), None, true);
        assert_eq!((s.lo, s.hi), (None, None));
        assert_eq!(
            s.line("a").as_deref(),
            Some("captured a (how full is unknown: the frame states no fill)")
        );
    }
}

#[test]
fn only_a_full_frame_reads_full() {
    assert_eq!(percent(0.999_9), Some(99));
    assert_eq!(percent(1.0), Some(99));
    let mut f = fill(1, 1.0);
    f.settling = true;
    assert_eq!(
        progress(Some(f), Duration::from_secs(30)),
        "average full after 30 s (low frequencies still settling)"
    );
    let s = Span::of(Ok(f), None, true);
    assert_eq!(
        s.line("a").as_deref(),
        Some("captured a (average full, low frequencies still settling)")
    );
    // Rising to a frame that is not full by every check never reads 100 %.
    let mut after = fill(2, 1.0);
    after.refused = true;
    let s = Span::of(Ok(fill(1, 0.5)), Some(after), true);
    assert_eq!(
        s.line("a").as_deref(),
        Some("captured a (average 50 % to full)")
    );
}

#[test]
fn the_fill_line_brackets_the_capture() {
    let line = |b, a| Span::of(Ok(b), a, true).line("a");
    assert_eq!(line(fill(1, 1.0), None), None);
    assert_eq!(
        line(fill(1, 0.625), Some(fill(2, 0.625))).as_deref(),
        Some("captured a (average 62 % full)")
    );
    assert_eq!(
        line(fill(1, 0.5), Some(fill(2, 0.75))).as_deref(),
        Some("captured a (average 50–75 % full)")
    );
    assert_eq!(
        line(fill(1, 0.5), Some(fill(2, 1.0))).as_deref(),
        Some("captured a (average 50–100 % full)")
    );
    // Only the frame before is known: a lower bound, said as one.
    assert_eq!(
        line(fill(1, 0.625), None).as_deref(),
        Some("captured a (average at least 62 % full)")
    );
    // A restart between the two frames: anywhere from the later to the earlier fill.
    let s = Span::of(Ok(fill(1, 0.8)), Some(fill(2, 0.1)), true);
    assert_eq!((s.lo, s.hi), (Some(0.1), Some(0.8)));
    assert_eq!(
        s.line("a").as_deref(),
        Some("captured a (average 10–80 % full, it restarted during the capture)")
    );
}

#[test]
fn an_unknown_fill_says_why() {
    let s = Span::of(Err(None), None, true);
    assert_eq!(
        s.line("a").as_deref(),
        Some("captured a (how full is unknown: no frame came)")
    );
    let mut stale = fill(1, 0.5);
    stale.stale = true;
    assert_eq!(
        Span::of(Err(Some(stale)), None, true).line("a").as_deref(),
        Some("captured a (how full is unknown: the daemon's frames stopped)")
    );
    assert_eq!(
        Span::of(Err(None), None, false).line("a").as_deref(),
        Some("captured a (how full is unknown: not running, no frame states it)")
    );
}

#[test]
fn progress_names_what_holds_it() {
    assert_eq!(
        progress(Some(fill(1, 0.62)), Duration::from_secs(30)),
        "average 62 % full after 30 s"
    );
    assert_eq!(
        progress(None, Duration::from_millis(200)),
        "no frame after 0.2 s"
    );
    let mut stale = fill(1, 1.0);
    stale.stale = true;
    assert_eq!(
        progress(Some(stale), Duration::from_secs(5)),
        "no usable frame after 5.0 s (the daemon's frames stopped)"
    );
}
