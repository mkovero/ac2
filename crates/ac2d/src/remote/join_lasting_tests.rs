//! A link delay that lasts with the source's frame edge in the servo kernel's lookahead past
//! this rig's block end, and the count path's map that follows the servo through it.

use super::*;

/// The link's delay up for good to where the servo's kernel lacks only its lookahead past
/// each block while the count path holds the block whole: B's frame edge in that window,
/// every block of the stretch falls back on the ring, and every one read a frame that came
/// after it. The map follows the servo through the stretch, so each block is late against
/// the servo's read and its margin is the servo's (negative). Edge offset `edge` puts the
/// window near the start. The run's blocks, the input's latest margin each second, and
/// where the stretch placed by count begins and ends.
struct Lasting {
    p: Pair,
    blocks: Vec<Block>,
    /// (block count at the second's end, the latest margin), each second.
    margins: Vec<(usize, f64)>,
    first: usize,
    last: usize,
    /// What the offset holds beyond the default, s.
    wider_s: f64,
}

fn a_lasting_delay_in_the_window(ppm: f64, edge: f64, secs: u32, least: usize) -> Lasting {
    let mut p = Pair::new(ppm);
    // The offset at its longest: a lasting delay it could still hold would widen it, and
    // the stretch arises only where it cannot. The delay below grows by what the offset
    // holds more, in whole hand-offs of this rig (a block goes at the first one past it), so
    // the frame edge keeps its place against the blocks.
    let held = |link: u64| link.div_ceil(u64::from(OURS)) * u64::from(OURS);
    let max = (crate::remote::MAX_LINK_OFFSET_S * f64::from(RATE)).round() as u64;
    let wider = (held(max) - held(p.joiner.link)) as f64;
    p.joiner.set_offset = Some(crate::remote::MAX_LINK_OFFSET_S);
    p.joiner.link = p.joiner.link_frames();
    p.joiner.released_link = p.joiner.link;
    p.origin.1 = edge;
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    // 25 ms past the steady arrival margin at this offset of the edge.
    p.transit += 0.0758 * f64::from(RATE) + wider;
    let mut blocks = Vec::new();
    let mut margins = Vec::new();
    for _ in 0..secs {
        p.run(1.0);
        blocks.extend(p.take());
        let m = p.joiner.inputs[0].margins.back().map_or(f64::NAN, |m| m.1);
        margins.push((blocks.len(), m));
    }
    let first = (0..blocks.len())
        .find(|&j| blocks[j].marks.counted(1))
        .expect("a stretch");
    let last = (first..blocks.len())
        .take_while(|&j| blocks[j].marks.counted(1))
        .last()
        .expect("a stretch");
    assert!(
        last - first + 1 >= least,
        "{ppm} ppm: {} blocks",
        last - first + 1
    );
    assert!(last + 1 < blocks.len(), "{ppm} ppm: the stretch ended");
    // Each block's late frame comes before the next release, and the mark goes on the block
    // released after it came: the stretch's blocks from the second on (the first carries
    // what came late before it, if anything did).
    for (j, b) in blocks.iter().enumerate().take(last + 1).skip(first + 1) {
        let late = b.marks.get(1).is_some_and(|m| m.late);
        assert!(late, "{ppm} ppm: block {} of the stretch", j - first);
    }
    // The servo's margin, negative, in every second the stretch filled.
    for &(n, m) in &margins {
        if n > first + OURS as usize && n <= last + 1 {
            assert!(m < 0.0, "{ppm} ppm: {margins:?}");
        }
    }
    // A whole-sample copy within half a sample of the servo's place where the block starts,
    // which then walks by the clocks apart over the block (ppm × 1024 samples): within half
    // a sample and that walk of the true time; no single shift fits the walk, so the error
    // left is the 200 Hz sine's slope over half of it, and the scan's step.
    // The last the ring held whole: a re-anchor drops the ring in the block it comes in.
    let whole = (first..=last)
        .rev()
        .find(|&j| blocks[j].marks.gaps(1).is_empty())
        .expect("a whole block");
    assert!(last - whole <= 1, "{ppm} ppm");
    let walk = ppm.abs() * 1e-6 * f64::from(OURS);
    let (d, err) = shift_of(&p, &blocks[whole], 1);
    let slope = std::f64::consts::TAU * 200.0 / f64::from(RATE);
    let most = slope * (0.5 * walk + 0.01);
    assert!(
        d.abs() <= 0.505 + walk && f64::from(err) < most,
        "{ppm} ppm: {d} samples (at most {}), {err} (at most {most})",
        0.505 + walk
    );
    together(&blocks);
    Lasting {
        p,
        blocks,
        margins,
        first,
        last,
        wider_s: wider / f64::from(RATE),
    }
}

/// The edge walks through the window in under REANCHOR_S at these rates: the stretch ends
/// with it, back on the servo (late-marked: the stretch's last frame came after it), no
/// slip, no re-anchor.
#[test]
fn a_lasting_delay_in_the_window_counts_late_throughout() {
    for (ppm, edge, least) in [
        (50.0, 112.0, 300),
        (-450.0, 40.0, 40),
        (520.0, 96.0, 40),
        (-520.0, 176.0, 40),
    ] {
        let l = a_lasting_delay_in_the_window(ppm, edge, if least > 100 { 20 } else { 6 }, least);
        let back = l.blocks[l.last + 1].marks.get(1).expect("marked");
        assert!(
            back.switched && back.tracked.is_some() && back.late,
            "{ppm} ppm: {back:?}"
        );
        assert_eq!(l.p.joiner.rigs[0].track.reanchors(), 0, "{ppm} ppm");
        assert_eq!(slips(&l.blocks, 1), 0, "{ppm} ppm");
        assert_eq!(l.p.joiner.inputs[0].slips, 0, "{ppm} ppm");
    }
}

/// At 7 ppm the edge stays in the window some 80 s: the servo places none of the blocks for
/// REANCHOR_S, and the inputs re-anchor on the arrival as it now is. That ends the stretch
/// and the lateness: one slip, the margin positive again, nothing more placed by count.
#[test]
fn slow_a_lasting_delay_in_the_window_counts_late_until_the_reanchor_at_7_ppm() {
    let l = a_lasting_delay_in_the_window(7.0, 40.0, 130, 900);
    let blocks_s = f64::from(OURS) / f64::from(RATE);
    // The stretch is told by the blocks released, which wait out the offset; the re-anchor's
    // wait runs on the frames, which come the offset's widening sooner against it.
    let lasted = (l.last - l.first + 1) as f64 * blocks_s + l.wider_s;
    assert!(
        (lasted - crate::remote::track::REANCHOR_S).abs() < 0.5,
        "{lasted} s by count"
    );
    assert_eq!(l.p.joiner.rigs[0].track.reanchors(), 1);
    assert_eq!(l.p.joiner.inputs[0].slips, 1);
    let after = &l.blocks[l.last + 1..];
    let again = (1..after.len())
        .filter(|&j| after[j - 1].marks.counted(1) && after[j].marks.counted(1))
        .count();
    assert_eq!(again, 0, "a stretch placed by count again");
    let (_, m) = l.margins.last().expect("margins");
    assert!(*m > 0.0, "{:?}", l.margins);
}

/// The map's move onto the servo's place keeps every held sample at its remote index; a
/// move forward by one leaves the block's first sample to the first held one (one sample
/// repeated). Where the ring never held the block's head (a frame that never came), no move
/// fills it: refused, the ring and k untouched.
#[test]
fn a_move_onto_the_servo_fills_no_head_the_ring_never_held() {
    let mut p = Pair::new(7.0);
    p.track();
    p.engage(100.0);
    p.run(2.0);
    p.take();
    let i = &mut p.joiner.inputs[0];
    let k = i.k.expect("anchored");
    let start = 1_000_000;
    let held = |from: u64| {
        (0..2048)
            .map(|j| (from + j) as f32)
            .collect::<std::collections::VecDeque<_>>()
    };
    // Held from two samples into the block: a move back by one still leaves one unheld.
    i.ring = held(start + 2);
    i.ring_start = start + 2;
    assert!(!realign_held(i, k - 1, start, start + 1024));
    assert_eq!(
        (i.k, i.ring_start, i.ring[0]),
        (Some(k), start + 2, (start + 2) as f32)
    );
    // Held from the block's start: forward by one repeats the first sample, back by one
    // skips one.
    i.ring = held(start);
    i.ring_start = start;
    assert!(realign_held(i, k + 1, start, start + 1024));
    assert_eq!((i.k, i.ring_start), (Some(k + 1), start));
    assert_eq!((i.ring[0], i.ring[1]), (start as f32, start as f32));
    assert!(realign_held(i, k, start, start + 1024));
    assert_eq!((i.ring_start, i.ring[0]), (start - 1, start as f32));
}
