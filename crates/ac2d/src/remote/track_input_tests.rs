use super::*;

const RATE: u32 = 48_000;
const PERIOD: u32 = 1024;

fn track() -> InputTrack {
    InputTrack::new(Arc::new(Kernel::measurement()), RATE, PERIOD).expect("made")
}

/// Pushes frames of 256 from remote index `from` to `to`.
fn push(t: &mut InputTrack, from: u64, to: u64) {
    let frame = [0.5f32; 256];
    let mut at = from;
    while at < to {
        t.push(at, &frame, false);
        at += 256;
    }
}

/// The outputs `[0, n)` from `at` by `step` whose kernel reads input in `[h0, h1)`, read
/// from each output's position as the resampler computes it (fixed point, no `f64`).
fn reading(t: &InputTrack, at: Pos, step: Step, n: usize, hole: (u64, u64)) -> Vec<usize> {
    let k = t.rs.kernel();
    (0..n)
        .filter(|&i| {
            let p = at.advanced(step, i as u64).expect("in range").index();
            p + k.lookahead() >= hole.0 && p.saturating_sub(k.history()) < hole.1
        })
        .collect()
}

#[test]
fn a_hole_marks_every_output_whose_kernel_reads_into_it() {
    let mut t = track();
    // Far enough in that an input index and a fraction 2⁻⁴⁵ short of the next one round
    // to that next one in `f64`.
    // Whole frames of 256 either side.
    let (h0, h1) = (157 * 256, 158 * 256);
    push(&mut t, 0, h0);
    push(&mut t, h1, h1 + 4096);
    assert_eq!(t.n_holes, 1);
    assert_eq!(t.holes[0], (h0, h1));
    let history = t.rs.kernel().history();
    let lookahead = t.rs.kernel().lookahead();
    let n = PERIOD as usize;
    let mut cases = Vec::new();
    for step in [1.0, 1.0 + 7e-6, 1.0 - 7e-6, 1.0 + 1e-3] {
        let step = Step::new(step).expect("step");
        // Output 10 lands just short of the first index past the hole's reach, and of the
        // first index whose lookahead reaches it.
        for edge in [h1 + history, h0 - lookahead] {
            let back = edge as f64 - 10.0 * step.get();
            let at = Pos::new(back.floor() as u64, back.fract())
                .ok()
                .and_then(|p| p.shifted(-(2f64.powi(-45))))
                .expect("pos");
            cases.push((at, step));
        }
        for frac in [0.0, 0.25, 0.5, 0.999_999] {
            cases.push((Pos::new(h0 - 600, frac).expect("pos"), step));
            cases.push((Pos::new(h1 - 200, frac).expect("pos"), step));
        }
    }
    for (at, step) in cases {
        let want = reading(&t, at, step, n, (h0, h1));
        let got = t.holes_in(at, step, n);
        for i in &want {
            assert!(
                got.is_some_and(|(a, b)| (a..b).contains(i)),
                "output {i} reads the hole: {got:?} from {at:?} by {}",
                step.get()
            );
        }
        // Padded by at most a sample's worth of outputs each side.
        if let (Some(&first), Some(&last), Some((a, b))) = (want.first(), want.last(), got) {
            assert!(first - a <= 2 && b - (last + 1) <= 2, "{want:?} {got:?}");
        }
    }
}

#[test]
fn a_ninth_hole_in_the_retained_input_resets_the_resampler() {
    let mut t = track();
    push(&mut t, 0, 4096);
    let mut at = 4096;
    for _ in 0..HOLES {
        // A frame lost, then one kept.
        at += 256;
        push(&mut t, at, at + 256);
        at += 256;
    }
    assert_eq!(t.n_holes, HOLES);
    assert_eq!(t.base, 0);
    at += 256;
    push(&mut t, at, at + 2048);
    assert_eq!(t.n_holes, 0, "started over");
    assert_eq!(t.base, at);
    // A block before the restart is the reset's head: a gap, nothing amiss.
    let step = Step::new(1.0).expect("step");
    assert_eq!(
        t.pull(Pos::from_index(at - 512), step, 256, f64::from(RATE)),
        Pulled::Head
    );
    assert!(matches!(
        t.pull(Pos::from_index(at + 200), step, 256, f64::from(RATE)),
        Pulled::Out { hole: None, .. }
    ));
}

#[test]
fn a_hole_longer_than_the_retained_input_resets_the_resampler() {
    let mut t = track();
    push(&mut t, 0, 4096);
    let resume = 4096 + t.retained + 256;
    push(&mut t, resume, resume + 2048);
    assert_eq!(t.n_holes, 0);
    assert_eq!(t.base, resume);
    let step = Step::new(1.0).expect("step");
    assert_eq!(
        t.pull(Pos::from_index(resume - 512), step, 256, f64::from(RATE)),
        Pulled::Head
    );
    // Within the retained input: zeros hold the place, a hole remembered.
    let mut t = track();
    push(&mut t, 0, 4096);
    push(&mut t, 4096 + 512, 4096 + 2048);
    assert_eq!((t.base, t.n_holes), (0, 1));
}

#[test]
fn a_frame_after_a_gap_on_the_remote_rig_starts_over() {
    let mut t = track();
    push(&mut t, 0, 4096);
    t.push(4096 + 256, &[0.5; 256], true);
    assert_eq!((t.base, t.n_holes), (4096 + 256, 0));
}
