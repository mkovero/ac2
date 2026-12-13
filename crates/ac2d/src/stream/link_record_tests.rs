#![allow(clippy::unwrap_used)]

use super::*;

fn l(output: u16, link: OutputLink) -> OutputLinks {
    OutputLinks { output, link }
}

fn ours(port: &str, others: &[&str]) -> OutputLink {
    OutputLink::Ours {
        port: port.into(),
        others: others.iter().map(|&o| o.into()).collect(),
    }
}

fn dev(id: &str) -> LinkDevice {
    (BackendKind::Fake, DeviceId(id.into()))
}

fn confirm_all(rec: &mut LinkRecords, p: &mut Pending, audio: u64) {
    let mut remake = Remake::default();
    for r in p.confirmed(audio) {
        rec.confirm(&dev("fake"), &r, &mut remake);
    }
}

const MS: u64 = 1_000_000;

#[test]
fn only_a_link_of_ours_gone_from_an_enabled_output_is_a_removal() {
    let before = [
        l(0, ours("p1", &[])),
        l(1, ours("p2", &[])),
        l(2, ours("p3", &[])),
        l(3, OutputLink::NotLinked),
    ];
    let now = [
        l(0, ours("p1", &["ac2:in_9"])),
        l(1, OutputLink::NotLinked),
        l(
            2,
            OutputLink::Others {
                ports: vec!["x:in".into()],
            },
        ),
        l(3, OutputLink::NoPort),
    ];
    let r = Reading::new(1, Some(&before), &now, &[0, 1, 2, 3]);
    assert_eq!(r.removed, [1, 2]);
    assert_eq!(
        r.foreign,
        vec![(0, vec!["ac2:in_9".into()]), (2, vec!["x:in".into()])]
    );
    let disabled = Reading::new(1, Some(&before), &now, &[0, 2]);
    assert_eq!(
        disabled.removed,
        [2],
        "a disabled output is unlinked by ac2"
    );
    let first = Reading::new(1, None, &now, &[0, 1, 2, 3]);
    assert!(first.removed.is_empty(), "never ours on this stream");
    let gone_port = Reading::new(1, Some(&before[..1]), &[l(0, OutputLink::NoPort)], &[0]);
    assert!(
        gone_port.removed.is_empty(),
        "the playback port went, not the link"
    );
}

#[test]
fn a_reading_counts_only_once_audio_flowed_after_it() {
    let mut p = Pending::default();
    let before = [l(0, ours("p1", &[]))];
    let gone = [l(0, OutputLink::NotLinked)];
    p.push(Reading::new(1000 * MS, Some(&before), &gone, &[0]));
    assert_eq!(p.newest(), Some(1000 * MS));
    assert!(
        p.confirmed(1000 * MS).is_empty(),
        "the audio before the reading"
    );
    assert!(
        p.confirmed(1100 * MS).is_empty(),
        "a block taken soon after may have been captured before"
    );
    let mut rec = LinkRecords::default();
    confirm_all(&mut rec, &mut p, 1300 * MS);
    assert_eq!(rec.entry(&dev("fake")).held, BTreeSet::from([0]));
    assert!(rec.take_changed());
    assert!(p.0.is_empty() && p.newest().is_none());
}

#[test]
fn a_removal_then_a_disable_holds_nothing() {
    let mut p = Pending::default();
    let before = [l(0, ours("p1", &[]))];
    p.push(Reading::new(
        MS,
        Some(&before),
        &[l(0, OutputLink::NotLinked)],
        &[0],
    ));
    p.release(0);
    let mut rec = LinkRecords::default();
    confirm_all(&mut rec, &mut p, u64::MAX);
    assert!(rec.entry(&dev("fake")).held.is_empty());
    assert!(!rec.take_changed(), "nothing recorded, nothing to write");
}

fn reading(removed: &[u16], foreign: Vec<(u16, Vec<String>)>, outputs: Vec<u16>) -> Reading {
    Reading {
        at: 0,
        removed: removed.to_vec(),
        foreign,
        outputs,
    }
}

#[test]
fn held_grows_only_by_evidence_and_shrinks_only_by_release() {
    let mut rec = LinkRecords::default();
    let mut remake = Remake::default();
    let (a, b) = (dev("a"), dev("b"));
    rec.confirm(&a, &reading(&[1], Vec::new(), vec![0, 1, 2]), &mut remake);
    // A later reading with nothing removed (the output now reads not linked) keeps it.
    rec.confirm(&a, &reading(&[], Vec::new(), vec![0, 1, 2]), &mut remake);
    assert_eq!(rec.entry(&a).held, BTreeSet::from([1]));
    assert!(rec.entry(&b).held.is_empty(), "each device its own");
    assert!(rec.take_changed());
    rec.release(&b, 1);
    assert_eq!(rec.entry(&a).held, BTreeSet::from([1]));
    assert!(!rec.take_changed());
    rec.release(&a, 1);
    assert!(rec.entry(&a).held.is_empty());
    assert!(rec.take_changed());
}

#[test]
fn foreign_links_follow_the_newest_confirmed_reading_of_the_outputs_read() {
    let mut rec = LinkRecords::default();
    let mut remake = Remake::default();
    let a = dev("a");
    rec.confirm(
        &a,
        &reading(
            &[],
            vec![(0, vec!["a".into()]), (5, vec!["b".into()])],
            (0..6).collect(),
        ),
        &mut remake,
    );
    // A stream of two outputs says nothing of output 5.
    rec.confirm(
        &a,
        &reading(&[], vec![(1, vec!["c".into()])], vec![0, 1]),
        &mut remake,
    );
    assert_eq!(
        rec.entry(&a).foreign,
        BTreeMap::from([(1, vec!["c".into()]), (5, vec!["b".into()])])
    );
}

/// A link that could not be made again at the open stays recorded through readings without
/// it, until the output shows a link made outside ac2, a reading after the link was made
/// shows the output, or the operator disables it.
#[test]
fn a_link_not_made_again_stays_recorded_until_evidence() {
    let a = dev("a");
    let mut rec = LinkRecords::default();
    let mut remake = Remake::default();
    let x = || vec![(2, vec!["x:in".into()])];
    rec.confirm(&a, &reading(&[], x(), vec![0, 1, 2]), &mut remake);
    remake.failed(2, vec!["x:in".into()]);
    assert_eq!(remake.todo(), x());
    let none = |at| Reading {
        at,
        ..reading(&[], Vec::new(), vec![0, 1, 2])
    };
    rec.confirm(&a, &none(10), &mut remake);
    assert_eq!(rec.entry(&a).foreign, BTreeMap::from_iter(x()), "kept");
    // Made at 20: a reading from before (no link yet) still keeps it.
    remake.made(&[(2, "x:in".into())], 20);
    assert!(remake.todo().is_empty());
    rec.confirm(&a, &none(15), &mut remake);
    assert_eq!(rec.entry(&a).foreign, BTreeMap::from_iter(x()));
    // A reading after it was made that shows nothing: removed by hand since.
    rec.confirm(&a, &none(25), &mut remake);
    assert!(rec.entry(&a).foreign.is_empty());

    // Shown with another link outside ac2: the port not made again stays beside it; the
    // other, shown and then gone, was removed by hand.
    rec.confirm(&a, &reading(&[], x(), vec![0, 1, 2]), &mut remake);
    remake.failed(2, vec!["x:in".into()]);
    let y = Reading {
        at: 5,
        ..reading(&[], vec![(2, vec!["y:in".into()])], vec![0, 1, 2])
    };
    rec.confirm(&a, &y, &mut remake);
    assert_eq!(
        rec.entry(&a).foreign,
        BTreeMap::from([(2, vec!["x:in".into(), "y:in".into()])])
    );
    rec.confirm(&a, &none(6), &mut remake);
    assert_eq!(rec.entry(&a).foreign, BTreeMap::from_iter(x()));
    // Shown linked (made by hand, or the other client back): the keeping ends, and a
    // later reading without it is a removal.
    rec.confirm(
        &a,
        &Reading {
            at: 7,
            ..reading(&[], x(), vec![0, 1, 2])
        },
        &mut remake,
    );
    assert!(remake.todo().is_empty());
    rec.confirm(&a, &none(8), &mut remake);
    assert!(rec.entry(&a).foreign.is_empty());

    // Disabled: follows the readings again.
    rec.confirm(&a, &reading(&[], x(), vec![0, 1, 2]), &mut remake);
    remake.failed(2, vec!["x:in".into()]);
    remake.release(2);
    assert!(remake.todo().is_empty());
    rec.confirm(&a, &none(7), &mut remake);
    assert!(rec.entry(&a).foreign.is_empty());
}

#[test]
fn pending_readings_are_bounded_and_a_removal_is_never_dropped() {
    let mut p = Pending::default();
    for i in 0..(PENDING_READINGS as u64 + 3) {
        p.push(Reading {
            at: i,
            removed: if i == PENDING_READINGS as u64 {
                vec![2]
            } else {
                Vec::new()
            },
            foreign: Vec::new(),
            outputs: vec![0, 1, 2],
        });
    }
    assert_eq!(p.0.len(), PENDING_READINGS);
    let all = p.confirmed(u64::MAX);
    assert!(all.iter().any(|r| r.removed == [2]));
}

#[test]
fn records_are_kept_for_a_bounded_number_of_devices() {
    let mut rec = LinkRecords::default();
    for i in 0..=RECORDED_DEVICES {
        rec.entry(&dev(&i.to_string())).held.insert(1);
    }
    assert_eq!(rec.devices.len(), RECORDED_DEVICES);
    assert!(rec.entry(&dev("0")).held.is_empty(), "the oldest went");
}

/// What the rig settings keep comes back as it was; a device with nothing recorded is not
/// kept, and a file naming one device twice is refused.
#[test]
fn records_round_trip_through_the_rig_settings() {
    let mut rec = booted();
    rec.entry(&dev("a")).held.insert(1);
    rec.entry(&dev("empty"));
    rec.entry(&dev("b")).foreign.insert(0, vec!["x:in".into()]);
    let stored = rec.stored();
    assert_eq!(stored.len(), 2);
    check_stored(&stored).unwrap();
    let json = serde_json::to_value(&stored).unwrap();
    let back: Vec<StoredLinks> = serde_json::from_value(json).unwrap();
    let mut again = LinkRecords::from_stored(&back, Some(BOOT.into()));
    assert_eq!(again.stored(), stored);
    assert_eq!(again.entry(&dev("a")).held, BTreeSet::from([1]));
    assert!(!again.take_changed());
    let twice = [stored[0].clone(), stored[0].clone()];
    assert!(check_stored(&twice).is_err());
}

const BOOT: &str = "boot-a";

fn booted() -> LinkRecords {
    LinkRecords::from_stored(&[], Some(BOOT.into()))
}

/// A record of another boot is dropped at the start (the graph is new: nothing was removed
/// by hand, no link made by hand is left), and a host that cannot tell its boot keeps none
/// past the daemon.
#[test]
fn a_record_of_another_boot_is_dropped() {
    let mut rec = booted();
    rec.entry(&dev("a")).held.insert(1);
    let stored = rec.stored();
    assert_eq!(stored[0].boot, BOOT);
    let mut same = LinkRecords::from_stored(&stored, Some(BOOT.into()));
    assert_eq!(same.entry(&dev("a")).held, BTreeSet::from([1]));
    let mut other = LinkRecords::from_stored(&stored, Some("boot-b".into()));
    assert!(other.stored().is_empty());
    assert!(other.take_changed(), "the rig settings are due the drop");
    let mut unknown = LinkRecords::from_stored(&stored, None);
    assert!(unknown.stored().is_empty());
    unknown.entry(&dev("a")).held.insert(2);
    assert!(unknown.stored().is_empty(), "nothing outlives the daemon");
}

/// A playback port gone says nothing of the output's links: the record keeps them.
#[test]
fn an_output_without_its_port_keeps_its_record() {
    let before = [l(0, ours("p1", &["x:in"]))];
    let now = [l(0, OutputLink::NoPort)];
    let r = Reading::new(1, Some(&before), &now, &[0]);
    assert!(r.removed.is_empty() && r.outputs.is_empty(), "{r:?}");
    let mut rec = booted();
    let a = dev("a");
    rec.entry(&a).foreign.insert(0, vec!["x:in".into()]);
    rec.confirm(&a, &r, &mut Remake::default());
    assert_eq!(rec.entry(&a).foreign[&0], ["x:in"]);
}

/// The host's order of an output's links is no change.
#[test]
fn foreign_links_are_kept_sorted() {
    let now = [l(0, ours("p1", &["z", "a"]))];
    let r = Reading::new(1, None, &now, &[0]);
    assert_eq!(r.foreign, vec![(0, vec!["a".into(), "z".into()])]);
    let mut rec = booted();
    let a = dev("a");
    rec.confirm(&a, &r, &mut Remake::default());
    assert!(rec.take_changed());
    let flipped = Reading::new(2, None, &[l(0, ours("p1", &["a", "z"]))], &[0]);
    rec.confirm(&a, &flipped, &mut Remake::default());
    assert!(!rec.take_changed());
}

/// Ports to make again that the record no longer lists are not made.
#[test]
fn todo_follows_the_record() {
    let mut rec = booted();
    let a = dev("a");
    rec.entry(&a)
        .foreign
        .insert(2, vec!["x:in".into(), "y:in".into()]);
    let mut remake = Remake::default();
    remake.failed(2, vec!["x:in".into(), "y:in".into()]);
    rec.entry(&a).foreign.insert(2, vec!["y:in".into()]);
    remake.follow(rec.get(&a));
    assert_eq!(remake.todo(), [(2, vec!["y:in".into()])]);
    remake.follow(None);
    assert!(remake.todo().is_empty());
}

#[test]
fn an_open_releases_the_held_outputs_it_opens_disabled() {
    let mut rec = LinkRecords::default();
    let a = dev("a");
    rec.entry(&a).held.extend([0, 2]);
    rec.entry(&a).foreign.insert(5, vec!["x".into()]);
    let (held, foreign) = rec.for_open(&a, &[0, 1, 2], 4);
    assert_eq!((held, foreign), (vec![0, 2], Vec::new()));
    assert!(!rec.take_changed());
    let (held, _) = rec.for_open(&a, &[2], 6);
    assert_eq!(held, [2]);
    assert!(rec.take_changed());
}
