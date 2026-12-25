//! A transfer's frames carry its group delay while a client asks for it, whether the
//! measurement runs, is a math or has stopped; no other frames do.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use ac2_core::group_delay::{Column, Columns, group_delay};
use ac2_proto::frame::{Frame, ValidityMask};
use ac2_proto::model::Resolution;
use ac2_proto::units::{MeasId, Seconds};
use ac2_proto::{Command, DataUp, DelaySetArgs, Subscription, Topic};

use crate::bin_streams::{covering, tf_topic};
use crate::common::*;
use crate::math_bins::{STD, create, live, math, minus, rig};
use crate::transfer::tf;

const T: Duration = Duration::from_secs(20);
const LEFT: f64 = 1e-3;

fn asked(meas: u32) -> Subscription {
    Subscription::Topic(Topic::GroupDelay { meas: MeasId(meas) })
}

/// The next frame of `meas` with (`with`) or without a group delay.
fn next(sub: &Sub, meas: u32, with: bool) -> Frame {
    sub.frame(T, |f| {
        f.topic() == tf_topic(meas) && tf(f).group_delay.is_some() == with
    })
    .unwrap_or_else(|| panic!("no tf of {meas}, group delay {with}"))
}

/// What `f` carries is the group delay of the phase it carries.
fn is_of_its_phase(f: &Frame) {
    let t = tf(f);
    let freqs: Vec<f64> = (0..t.mag.len()).map(tf_freq).collect();
    let columns = Columns {
        freqs: &freqs,
        phase_deg: &t.phase,
        coherence: Some(&t.coh),
    };
    let column = |i: usize| match t.validity[i] {
        ValidityMask::NONE => Column::Value,
        // Empty only where the analysis is coarser than the grid, which the frame says.
        ValidityMask::THINNED => Column::Thinned,
        _ => Column::Gap,
    };
    let want = group_delay(columns, column, 12);
    let got = t.group_delay.as_ref().unwrap();
    assert_eq!(got.len(), want.len());
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert_eq!(
            g.to_bits(),
            (w as f32).to_bits(),
            "{} Hz: {g} {w}",
            freqs[i]
        );
    }
}

#[test]
fn a_transfer_carries_its_group_delay_while_asked_for() {
    let grid = Resolution::FortyEighth.into();
    let mut r = rig(
        "group-delay",
        &[(1, grid, STD, 1), (2, grid, STD, 2)],
        &[b"d/1/tf", b"d/2/tf", b"d/3/tf"],
    );
    // A millisecond of the first path left in its phase.
    r.c.ok(Command::DelaySet(DelaySetArgs {
        meas: MeasId(1),
        delay: Seconds(f64::from(ACOUSTIC_DELAY) / f64::from(FS) - LEFT),
    }));
    create(&mut r, math("A - B", minus(live(1), live(2))));
    run(&mut r.d, 3.0);
    let before = next(&r.sub, 1, false);
    next(&r.sub, 3, false);

    // No audio runs: the frames standing are sent again with it. One asked for at a time:
    // the daemon sends topics in no fixed order, and a wait for one drops the others.
    r.sub.subscribe(asked(1));
    let f = next(&r.sub, 1, true);
    assert!(f.stamp.seq >= before.stamp.seq);
    is_of_its_phase(&f);
    let g = tf(&f).group_delay.as_ref().unwrap();
    // Each column scatters with the noise of its phase; their middle does not.
    let mut mid = g[tf_column(200.0)..tf_column(10_000.0)].to_vec();
    mid.sort_by(f32::total_cmp);
    let mid = f64::from(mid[mid.len() / 2]);
    assert!((mid - LEFT).abs() < 0.01 * LEFT, "{mid}");
    r.sub.subscribe(asked(3));
    is_of_its_phase(&next(&r.sub, 3, true));

    // And so is every frame formed from here; a transfer not asked for has none.
    run(&mut r.d, 0.5);
    let end = end_sample(&r.d);
    let got = covering(&r.sub, end, 0, &[tf_topic(1), tf_topic(2)]);
    is_of_its_phase(&got[&tf_topic(1)]);
    assert_eq!(tf(&got[&tf_topic(2)]).group_delay, None);

    // Gone once nobody asks.
    for m in [1, 3] {
        r.sub.up(DataUp::Unsubscribe { sub: asked(m) });
    }
    (0..100)
        .find_map(|_| {
            run(&mut r.d, 0.1);
            r.sub.frame(Duration::from_millis(100), |f| {
                f.topic() == tf_topic(1) && tf(f).group_delay.is_none()
            })
        })
        .expect("a frame without it");

    // A stopped measurement forms no more frames; its last one gets it all the same.
    r.c.ok(Command::MeasStop { meas: MeasId(1) });
    r.sub.subscribe(asked(1));
    is_of_its_phase(&next(&r.sub, 1, true));
    r.h.shutdown();
}
