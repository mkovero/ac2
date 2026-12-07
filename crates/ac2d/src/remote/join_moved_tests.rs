//! This rig's own stamps moved against its frame count: the cross-rate windows hold the move
//! as a level step and start over; a break the backend flags leaves them. The remote rig's
//! declared move reaches its relation as that rig's.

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

/// The remote rig's stream declared a move of its stamps (a gap of no frames, flagged as a
/// move): the relation takes it as the remote rig's move, which ends a step hold begun just
/// before and keeps a step just after from being declared. A plain gap is no such move.
#[test]
fn a_move_the_remote_rig_declares_is_told_to_its_relation() {
    use crate::remote::track::Mover;
    for moved in [false, true] {
        let mut p = Pair::new(7.0);
        p.track();
        p.engage(100.0);
        p.run(2.0);
        p.flags = if moved {
            AudioFlags::GAP.with(AudioFlags::STAMPS_MOVED)
        } else {
            AudioFlags::GAP
        };
        let before = p.joiner.latest;
        p.run(1.0);
        let told = p.joiner.rigs[0].track.last_move();
        if moved {
            let (at, who) = told.expect("told");
            assert_eq!(who, Mover::Remote);
            assert!(at >= before && at <= p.joiner.latest, "{at}");
        } else {
            assert_eq!(told, None);
        }
        let (_, rigs) = p.report().expect("reported");
        let servo = rigs[0].tracking.servo.expect("started");
        assert_eq!(servo.last_reset.0, ResetKind::Phase, "{moved}: {servo:?}");
    }
}

/// The relation of `p`, engaged and judged against the servo's gate alone, its remote stamps
/// moved 300 µs for good from the second after next on.
fn stamps_jump(p: &mut Pair) {
    let from = (p.next / u64::from(RATE) + 2) * u64::from(RATE);
    p.their_stamps = Some((from..u64::MAX, 300_000));
}

/// Through the joiner: a step hold begun 3 s before the remote rig's block flagged as a move
/// of its stamps arrives ends on that block; a plain gap leaves it.
#[test]
fn a_remote_blocks_declared_move_ends_a_step_hold_begun_seconds_before() {
    for moved in [false, true] {
        let mut p = Pair::new(7.0);
        p.track();
        p.joiner.rigs[0].track.gate_only();
        p.engage(100.0);
        stamps_jump(&mut p);
        let mut n = 0;
        while !p.joiner.rigs[0].track.held() {
            n += 1;
            assert!(n < 12, "no step");
            p.run(1.0);
        }
        p.run(3.0);
        assert!(p.joiner.rigs[0].track.held(), "{moved}: still held");
        p.flags = if moved {
            AudioFlags::GAP.with(AudioFlags::STAMPS_MOVED)
        } else {
            AudioFlags::GAP
        };
        p.run(0.5);
        assert_eq!(p.joiner.rigs[0].track.held(), !moved, "{moved}");
    }
}

/// Through the joiner: stamps that jump a second after the remote rig's block flagged as a
/// move of its stamps declare no step: the jump is the move told.
#[test]
fn a_jump_just_after_a_remote_blocks_declared_move_is_no_step() {
    let mut p = Pair::new(7.0);
    p.track();
    p.joiner.rigs[0].track.gate_only();
    p.engage(100.0);
    p.flags = AudioFlags::GAP.with(AudioFlags::STAMPS_MOVED);
    p.run(0.5);
    assert!(p.joiner.rigs[0].track.last_move().is_some());
    stamps_jump(&mut p);
    for _ in 0..12 {
        p.run(1.0);
        assert!(!p.joiner.rigs[0].track.held(), "a step declared");
    }
    let (_, rigs) = p.report().expect("reported");
    let servo = rigs[0].tracking.servo.expect("started");
    assert!(!servo.stepped, "{servo:?}");
}
