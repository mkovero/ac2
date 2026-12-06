//! This rig's own stamps moved against its frame count: the cross-rate windows hold the move
//! as a level step and start over; a break the backend flags leaves them.

use super::*;

#[test]
fn a_move_of_this_rigs_own_stamps_restarts_the_cross_rate_windows() {
    for moved in [false, true] {
        let mut p = Pair::new(7.0);
        p.track();
        p.run(70.0);
        let w = &p.joiner.rigs[0].windows;
        assert!(w.short.rate().is_some() && w.long.rate().is_some());
        let flags = if moved {
            BlockFlags::DISCONTINUITY | BlockFlags::STAMPS_MOVED
        } else {
            BlockFlags::DISCONTINUITY
        };
        p.push_with(flags, true);
        let w = &p.joiner.rigs[0].windows;
        assert_eq!(w.long.rate().is_none(), moved);
        assert_eq!(w.short.rate().is_none(), moved);
    }
}
