//! A shared clock stated by the operator: no timing figure decides the relation, only what is
//! no measurement does.

use std::time::Duration;

use ac2_proto::model::{CantTellReason, NotLockedReason, PeerRelation, SystemClock};

use super::tests::{SYNCED, clocks, ev};
use super::{PeerClockWatch, judge};
use ac2_proto::units::WallNs;

const UNSYNCED: SystemClock = SystemClock::Unsynced {
    maxerror_us: 16_000,
};

/// Every timing condition that would read *not locked* or *can't tell* reads the statement.
#[test]
fn a_stated_pair_reads_shared_clock_whatever_the_timing_says() {
    // A rig's own line 8 ppm off its system clock.
    let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(8.0)));
    let mut e = ev(&a, &b, Some(0.0), 61);
    assert!(matches!(
        judge(&e),
        PeerRelation::NotLocked {
            reason: NotLockedReason::OwnClock { .. }
        }
    ));
    e.stated = true;
    assert_eq!(judge(&e), PeerRelation::SharedClock);

    // The cross rate 5 ppm.
    let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(0.0)));
    let mut e = ev(&a, &b, Some(5.0), 61);
    assert!(matches!(judge(&e), PeerRelation::NotLocked { .. }));
    e.stated = true;
    assert_eq!(judge(&e), PeerRelation::SharedClock);

    // A system clock not synced.
    let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(UNSYNCED, Some(0.0)));
    let mut e = ev(&a, &b, Some(0.0), 61);
    assert!(matches!(
        judge(&e),
        PeerRelation::CantTell {
            reason: CantTellReason::SystemClockUnsynced { .. }
        }
    ));
    e.stated = true;
    assert_eq!(judge(&e), PeerRelation::SharedClock);

    // The system clocks disagree, and agree again with the inputs still on arrival.
    let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(0.0)));
    let mut e = ev(&a, &b, Some(0.0), 61);
    e.disagree = Some(0.4);
    assert!(matches!(judge(&e), PeerRelation::CantTell { .. }));
    e.stated = true;
    assert_eq!(judge(&e), PeerRelation::SharedClock);
    e.disagree = None;
    e.agree_again = true;
    assert_eq!(judge(&e), PeerRelation::SharedClock);

    // Marks late, and the first minute still measuring: neither waits.
    let mut e = ev(&a, &b, None, 3);
    e.late = Some(0.2);
    e.stated = true;
    assert_eq!(judge(&e), PeerRelation::SharedClock);
}

/// What is no measurement still shows over the statement.
#[test]
fn a_stated_pair_still_shows_facts() {
    let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(0.0)));
    let mut e = ev(&a, &b, Some(0.0), 61);
    e.stated = true;
    e.other_rate = Some((48_000, 96_000));
    assert_eq!(
        judge(&e),
        PeerRelation::NotLocked {
            reason: NotLockedReason::OtherRate {
                theirs_hz: 48_000,
                ours_hz: 96_000
            }
        }
    );
    e.other_rate = None;
    e.streaming_for = None;
    assert_eq!(
        judge(&e),
        PeerRelation::CantTell {
            reason: CantTellReason::NoAudio
        }
    );
    e.streaming_for = Some(Duration::from_secs(61));
    e.capture_stamps = false;
    // No capture stamps: nothing to place by capture time, and nothing a stated pair waits
    // for.
    assert_eq!(judge(&e), PeerRelation::SharedClock);
    let mut e = ev(&a, &b, Some(0.0), 61);
    e.theirs.1 = None;
    e.stated = true;
    assert!(matches!(judge(&e), PeerRelation::CantTell { .. }));
}

/// A pair held not locked turns to the statement at once: the hold keeps nothing measured
/// over it, and stated again unstated it is judged afresh.
#[test]
fn the_hold_keeps_no_not_locked_over_a_statement() {
    let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(0.0)));
    let t = Duration::from_secs;
    let mut w = PeerClockWatch::default();
    w.update(&ev(&a, &b, Some(5.0), 61), t(61), WallNs(1));
    assert!(matches!(w.clock.relation, PeerRelation::NotLocked { .. }));
    let mut e = ev(&a, &b, Some(5.0), 62);
    e.stated = true;
    w.update(&e, t(62), WallNs(2));
    assert_eq!(w.clock.relation, PeerRelation::SharedClock);
    assert_eq!(w.clock.tracking, None);
    w.update(&ev(&a, &b, Some(5.0), 63), t(63), WallNs(3));
    assert!(matches!(w.clock.relation, PeerRelation::NotLocked { .. }));
}

/// A stated pair's measured difference is told, not judged: a false statement shows by it,
/// and through a system clock that runs free nothing is measured.
#[test]
fn a_stated_pairs_difference_is_told() {
    let (a, b) = (clocks(SYNCED, Some(0.0)), clocks(SYNCED, Some(0.0)));
    let t = Duration::from_secs;
    let mut w = PeerClockWatch::default();
    let mut e = ev(&a, &b, Some(5.57), 61);
    e.stated = true;
    w.update(&e, t(61), WallNs(1));
    assert_eq!(w.clock.relation, PeerRelation::SharedClock);
    assert_eq!(w.clock.ppm, Some(5.57));
    assert!(w.clock.span.is_some());
    let free = clocks(SystemClock::Unsynced { maxerror_us: 100 }, Some(0.0));
    let mut e = ev(&a, &free, Some(5.57), 62);
    e.stated = true;
    w.update(&e, t(62), WallNs(2));
    assert_eq!(w.clock.relation, PeerRelation::SharedClock);
    assert_eq!((w.clock.ppm, w.clock.span), (None, None));
}
