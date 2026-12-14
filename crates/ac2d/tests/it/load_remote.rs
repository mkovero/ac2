//! A session load and the open stream's inputs from other rigs: the load leaves the open
//! audio I/O as it is, and a measurement on another rig's input finds that input by rig and
//! input in the open stream, whatever its slot there; one the stream lacks reads nothing.
//! The rigs are not paired: their inputs wait for them, and the slots are what is tested.
#![allow(clippy::unwrap_used)]

use crate::common;

use ac2_proto::Command;
use ac2_proto::model::{
    MeasConfig, MeasKind, MeasScope, REMOTE_BASE, RemoteInput, SessionRef, SpectrumConfig,
    StreamConfig,
};
use ac2_proto::units::RigId;
use ac2d::Daemon;
use common::*;

const B: RigId = RigId(0xb);
const C: RigId = RigId(0xc);

fn remote(slot: u16, rig: RigId, channel: u16) -> RemoteInput {
    RemoteInput {
        slot,
        rig,
        rig_name: format!("rig-{:x}", rig.0),
        channel,
    }
}

/// This rig's input 1 and `remote`.
fn with(remote: Vec<RemoteInput>) -> StreamConfig {
    let mut input_channels = vec![0];
    input_channels.extend(remote.iter().map(RemoteInput::stream_channel));
    StreamConfig {
        input_channels,
        sample_rate_hz: Some(FS),
        remote_inputs: remote,
        ..stream(false)
    }
}

fn spectrum(name: &str, input: u16) -> MeasConfig {
    MeasConfig {
        scope: MeasScope::Session,
        name: name.into(),
        kind: MeasKind::Spectrum {
            config: SpectrumConfig::on_input(input),
        },
        stimulus: None,
    }
}

fn save(c: &mut Client, name: &str) {
    c.ok(Command::FileSave {
        session: SessionRef::Name { name: name.into() },
        overwrite: true,
    });
}

fn load(c: &mut Client, name: &str) {
    c.ok(Command::FileLoad {
        session: SessionRef::Name { name: name.into() },
        discard: true,
    });
}

/// The open stream's configuration, if one is open.
fn open(c: &mut Client) -> Option<StreamConfig> {
    c.state().stream.open.map(|o| o.config)
}

/// The input of the spectrum measurement named `name`.
fn input_of(c: &mut Client, name: &str) -> u16 {
    let s = c.state();
    let m = s
        .measurements
        .iter()
        .find(|m| m.config.name == name)
        .unwrap_or_else(|| panic!("no measurement {name}"));
    match &m.config.kind {
        MeasKind::Spectrum { config } => config.input,
        k => panic!("{name} is {k:?}"),
    }
}

/// Saved on rig B's inputs 5 and 6 (slots 0 and 1), loaded over a stream holding rig B's
/// input 1, rig B's input 5 and rig C's input 1 (slots 0, 1, 2): the stream stays; the
/// measurement on B in 5 reads slot 1, where B in 5 is now; the one on B in 6, which the
/// stream lacks, names a slot no input of the stream holds, never B in 5's old slot 0.
#[test]
fn a_load_keeps_the_open_stream_and_finds_remote_inputs_by_rig_and_input() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);

    save(&mut c, "empty");
    let saved = with(vec![remote(0, B, 4), remote(1, B, 5)]);
    c.ok(Command::StreamOpen {
        config: saved.clone(),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("b5", REMOTE_BASE),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("b6", REMOTE_BASE + 1),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("local", 0),
    });
    save(&mut c, "saved");

    // An empty session over the stream leaves it open on its inputs.
    load(&mut c, "empty");
    assert_eq!(
        open(&mut c).map(|o| o.remote_inputs),
        Some(saved.remote_inputs)
    );

    let now = with(vec![remote(0, B, 0), remote(1, B, 4), remote(2, C, 0)]);
    c.ok(Command::StreamOpen {
        config: now.clone(),
    });
    load(&mut c, "saved");
    let after = open(&mut c).expect("the stream stays open");
    assert_eq!(after.remote_inputs, now.remote_inputs);
    assert_eq!(after.input_channels, now.input_channels);
    assert_eq!(input_of(&mut c, "b5"), REMOTE_BASE + 1);
    assert_eq!(input_of(&mut c, "local"), 0);
    let b6 = input_of(&mut c, "b6");
    assert_eq!(b6, REMOTE_BASE + 3);
    assert!(!after.input_channels.contains(&b6));

    // Loaded again over the same stream: the same slots.
    load(&mut c, "saved");
    assert_eq!(input_of(&mut c, "b5"), REMOTE_BASE + 1);
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 3);

    // With no stream open, nothing says which input a slot is: the measurements keep the
    // slots they were saved with, and no stream opens.
    c.ok(Command::StreamClose);
    load(&mut c, "saved");
    assert_eq!(open(&mut c), None);
    assert_eq!(input_of(&mut c, "b5"), REMOTE_BASE);
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 1);
    h.shutdown();
}

/// A measurement on another rig's input the open stream lacks at load keeps which input it
/// was: saved again, it still names rig B's input 6; and once the stream opens with that
/// input, on whatever slot, the measurement reads it.
#[test]
fn an_input_the_stream_lacked_at_load_is_remembered() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-remember")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);

    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, B, 4), remote(1, B, 5)]),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("b6", REMOTE_BASE + 1),
    });
    save(&mut c, "saved");

    // Loaded over a stream without B in 6: the measurement reads nothing (slot 2), and a
    // save keeps B in 6 under that slot.
    let lacking = with(vec![remote(0, C, 0), remote(1, B, 4)]);
    c.ok(Command::StreamOpen {
        config: lacking.clone(),
    });
    load(&mut c, "saved");
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 2);
    save(&mut c, "again");
    let having = with(vec![remote(0, B, 5), remote(1, C, 0)]);
    c.ok(Command::StreamOpen { config: having });
    load(&mut c, "again");
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE);

    // Loaded over the lacking stream again, then B in 6 added on a new slot: the
    // measurement moves there.
    c.ok(Command::StreamOpen { config: lacking });
    load(&mut c, "saved");
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 2);
    let added = with(vec![remote(0, C, 0), remote(1, B, 4), remote(3, B, 5)]);
    c.ok(Command::StreamOpen { config: added });
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 3);
    // Placed, it is saved as the stream's input.
    save(&mut c, "placed");
    load(&mut c, "placed");
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 3);
    h.shutdown();
}

/// A remembered input whose slot a later stream gives another input moves off it: its
/// measurement reads nothing, not that input; a measurement then made on that input stays
/// with it when the remembered input appears on another slot; and a save in between keeps
/// the remembered input under its rig and input.
#[test]
fn a_remembered_input_leaves_a_slot_the_stream_gives_another_input() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-repark")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);
    const A: RigId = RigId(0xa);

    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, B, 0)]),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("b", REMOTE_BASE),
    });
    save(&mut c, "saved");

    // Over a stream of rig A's input only, B in 1 is remembered on free slot 1.
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, A, 0)]),
    });
    load(&mut c, "saved");
    assert_eq!(input_of(&mut c, "b"), REMOTE_BASE + 1);

    // The stream now gives slot 1 to rig C's input 5: B in 1 moves to a slot nothing holds.
    let with_c = with(vec![remote(0, A, 0), remote(1, C, 4)]);
    c.ok(Command::StreamOpen {
        config: with_c.clone(),
    });
    let b = input_of(&mut c, "b");
    assert_eq!(b, REMOTE_BASE + 2);
    assert!(!with_c.input_channels.contains(&b));
    c.ok(Command::MeasCreate {
        config: spectrum("c5", REMOTE_BASE + 1),
    });
    save(&mut c, "parked");

    // B in 1 appears on slot 3: its measurement moves there, C in 5's stays.
    let all = with(vec![remote(0, A, 0), remote(1, C, 4), remote(3, B, 0)]);
    c.ok(Command::StreamOpen { config: all });
    assert_eq!(input_of(&mut c, "b"), REMOTE_BASE + 3);
    assert_eq!(input_of(&mut c, "c5"), REMOTE_BASE + 1);

    // The save made while it was moved off named B in 1 by rig and input.
    load(&mut c, "parked");
    assert_eq!(input_of(&mut c, "b"), REMOTE_BASE + 3);
    assert_eq!(input_of(&mut c, "c5"), REMOTE_BASE + 1);
    h.shutdown();
}

/// Two remembered inputs, one placed on the slot where the other waits: the one waiting
/// moves to a free slot, never reading the placed one, and the two never share a slot;
/// placed on each other's slots, they swap.
#[test]
fn remembered_inputs_never_share_a_slot() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-chain")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);

    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, B, 4), remote(1, B, 5)]),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("b5", REMOTE_BASE),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("b6", REMOTE_BASE + 1),
    });
    save(&mut c, "saved");

    let lacking = with(vec![remote(0, C, 0)]);
    c.ok(Command::StreamOpen {
        config: lacking.clone(),
    });
    load(&mut c, "saved");
    assert_eq!(input_of(&mut c, "b5"), REMOTE_BASE + 1);
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 2);

    // B in 5 lands on slot 2, where B in 6 waits: B in 6 moves past it.
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, C, 0), remote(2, B, 4)]),
    });
    assert_eq!(input_of(&mut c, "b5"), REMOTE_BASE + 2);
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 3);
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, C, 0), remote(2, B, 4), remote(4, B, 5)]),
    });
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 4);

    // Waiting on slots 1 and 2, each placed on the other's.
    c.ok(Command::StreamOpen { config: lacking });
    load(&mut c, "saved");
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, C, 0), remote(1, B, 5), remote(2, B, 4)]),
    });
    assert_eq!(input_of(&mut c, "b5"), REMOTE_BASE + 2);
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 1);
    h.shutdown();
}

/// A load refused by its checks against the open stream (here: no free slot left for an
/// input the stream lacks) leaves the recovery copy kept before it.
#[test]
fn a_load_refused_against_the_stream_keeps_the_recovery_copy() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-refused")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);

    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, B, 5)]),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("b6", REMOTE_BASE),
    });
    save(&mut c, "saved");
    c.ok(Command::MeasCreate {
        config: spectrum("local", 0),
    });
    c.ok(Command::FileNew { discard: true });
    let kept = c.state().working.recover.expect("a recovery copy");

    c.ok(Command::MeasCreate {
        config: spectrum("unsaved", 0),
    });
    c.ok(Command::StreamOpen {
        config: with(vec![remote(REMOTE_BASE - 1, C, 0)]),
    });
    let e = c
        .call(Command::FileLoad {
            session: SessionRef::Name {
                name: "saved".into(),
            },
            discard: true,
        })
        .unwrap_err();
    assert_eq!(e.code, ac2_proto::ErrorCode::Invalid, "{e:?}");
    let w = c.state().working;
    assert_eq!(w.recover, Some(kept));
    assert!(w.dirty);
    // What file.recover brings back is the copy kept before, not the state the load found.
    c.ok(Command::StreamClose);
    c.ok(Command::FileRecover);
    let mut names: Vec<String> = c
        .state()
        .measurements
        .into_iter()
        .map(|m| m.config.name)
        .collect();
    names.sort();
    assert_eq!(names, ["b6", "local"]);
    h.shutdown();
}

/// The remote input table of the session saved as `name` under `dir`.
fn saved_table(dir: &std::path::Path, name: &str) -> Vec<RemoteInput> {
    ac2_traces::session::read_manifest(&dir.join("sessions").join(name))
        .unwrap()
        .remote_inputs
}

/// Saved over rig B's inputs 5 and 6 with a measurement on B in 6 (slot 1).
fn saved_on_b6(c: &mut Client, name: &str) {
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, B, 4), remote(1, B, 5)]),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("b6", REMOTE_BASE + 1),
    });
    save(c, name);
    c.ok(Command::StreamClose);
}

/// Loaded with no stream open, the session keeps its whole table: a save writes it as
/// loaded, and the stream that opens next places B in 6 on its slot there.
#[test]
fn a_load_with_no_stream_keeps_the_table_and_the_next_stream_places_it() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-nostream")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);
    saved_on_b6(&mut c, "saved");
    let table = saved_table(dir.path(), "saved");
    assert_eq!(table, [remote(0, B, 4), remote(1, B, 5)]);

    load(&mut c, "saved");
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 1);
    save(&mut c, "again");
    assert_eq!(saved_table(dir.path(), "again"), table);
    load(&mut c, "again");
    save(&mut c, "third");
    assert_eq!(saved_table(dir.path(), "third"), table);

    // B in 6 on slot 3, slot 1 given to rig C: the measurement reads B in 6.
    let now = with(vec![remote(0, C, 0), remote(1, C, 1), remote(3, B, 5)]);
    c.ok(Command::StreamOpen {
        config: now.clone(),
    });
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 3);
    // B in 5, which the stream lacks, stays in the table, off the slot rig C's input has.
    save(&mut c, "placed");
    let mut want = now.remote_inputs;
    want.push(remote(4, B, 4));
    assert_eq!(saved_table(dir.path(), "placed"), want);
    h.shutdown();
}

/// A save with no stream open after a load over one writes the table the load left.
#[test]
fn a_save_with_no_stream_writes_the_table() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-closed-save")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);
    saved_on_b6(&mut c, "saved");

    let lacking = with(vec![remote(0, C, 0)]);
    c.ok(Command::StreamOpen {
        config: lacking.clone(),
    });
    load(&mut c, "saved");
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 1);
    c.ok(Command::StreamClose);
    save(&mut c, "closed");
    let mut want = lacking.remote_inputs;
    want.push(remote(1, B, 5));
    assert_eq!(saved_table(dir.path(), "closed"), want);

    c.ok(Command::FileNew { discard: true });
    load(&mut c, "closed");
    c.ok(Command::StreamOpen {
        config: with(vec![remote(4, B, 5)]),
    });
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 4);
    h.shutdown();
}

/// A daemon restart restores the working session before any stream opens: its table
/// comes along, and the stream opened then places B in 6.
#[test]
fn a_restart_keeps_the_table_for_the_next_stream() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = crate::autosave::start("load-remote-restart", dir.path(), true);
    let (mut c, _) = connect(&h, &[]);
    saved_on_b6(&mut c, "saved");
    drop(c);
    h.shutdown();

    let (h, _backend) = crate::autosave::start("load-remote-restart-2", dir.path(), true);
    let (mut c, _) = connect(&h, &[]);
    assert_eq!(open(&mut c), None);
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 1);
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, C, 0), remote(2, B, 5)]),
    });
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 2);
    h.shutdown();
}

/// A measurement may be made on a slot no input of the open stream stands behind, as on a
/// local input the stream does not capture; starting it is refused.
#[test]
fn a_measurement_on_a_parked_slot_is_made_but_not_started() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-parked")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);
    saved_on_b6(&mut c, "saved");
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, C, 0)]),
    });
    load(&mut c, "saved");
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 1);

    let m = c.measurement(Command::MeasCreate {
        config: spectrum("also b6", REMOTE_BASE + 1),
    });
    let e = c.call(Command::MeasStart { meas: m.id }).unwrap_err();
    assert_eq!(e.code, ac2_proto::ErrorCode::Invalid, "{e:?}");
    assert!(e.msg.contains("not in the stream"), "{e:?}");
    h.shutdown();
}

/// Saved over rig B's input 5 (slot 0) and rig C's input 1 (slot 1), a measurement on the
/// one at `named`; then a rig meter on remote slot 0, and the session loaded with no stream.
fn loaded_beside_a_rig_meter(c: &mut Client, named: u16) {
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, B, 4), remote(1, C, 0)]),
    });
    c.ok(Command::MeasCreate {
        config: spectrum("m", REMOTE_BASE + named),
    });
    save(c, "saved");
    c.ok(Command::StreamClose);
    c.ok(Command::FileNew { discard: true });
    c.ok(Command::MeasCreate {
        config: MeasConfig {
            scope: MeasScope::Rig,
            ..spl("rig", REMOTE_BASE)
        },
    });
    load(c, "saved");
}

/// The input of the rig meter.
fn rig_input(c: &mut Client) -> u16 {
    let s = c.state();
    let m = s
        .measurements
        .iter()
        .find(|m| m.config.scope == MeasScope::Rig)
        .expect("the rig meter");
    match &m.config.kind {
        MeasKind::Spl { config } => config.input,
        k => panic!("the rig meter is {k:?}"),
    }
}

/// The session's input on the rig meter's slot moves past every slot of the table, so no
/// two inputs share a slot: the stream then places each where it is.
#[test]
fn a_load_with_no_stream_never_puts_two_inputs_on_one_slot() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-rig-dup")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);
    loaded_beside_a_rig_meter(&mut c, 0);
    save(&mut c, "loaded");
    let mut slots: Vec<u16> = saved_table(dir.path(), "loaded")
        .iter()
        .map(|r| r.slot)
        .collect();
    slots.sort_unstable();
    slots.dedup();
    assert_eq!(slots.len(), 2, "{slots:?}");
    assert!(!slots.contains(&0), "{slots:?}");

    c.ok(Command::StreamOpen {
        config: with(vec![remote(7, C, 0), remote(8, B, 4)]),
    });
    assert_eq!(input_of(&mut c, "m"), REMOTE_BASE + 8);
    assert_eq!(rig_input(&mut c), REMOTE_BASE);
    h.shutdown();
}

/// An input no session reference names, on the rig meter's slot, moves off it too: the
/// stream that places it does not take the rig meter along.
#[test]
fn a_load_with_no_stream_moves_an_unnamed_input_off_a_rig_meters_slot() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(manual_rig(), inproc(&unique("load-remote-rig-unnamed")));
    cfg.session_dir = Some(dir.path().join("sessions"));
    let h = Daemon::start(cfg).unwrap();
    let (mut c, _) = connect(&h, &[]);
    loaded_beside_a_rig_meter(&mut c, 1);
    c.ok(Command::StreamOpen {
        config: with(vec![remote(5, B, 4), remote(6, C, 0)]),
    });
    assert_eq!(input_of(&mut c, "m"), REMOTE_BASE + 6);
    assert_eq!(rig_input(&mut c), REMOTE_BASE);
    h.shutdown();
}

/// A stream open that changes only the table (no reference moves) is autosaved: after a
/// restart the measurement still follows rig B's input 6.
#[test]
fn a_table_change_alone_is_autosaved() {
    let dir = tempfile::tempdir().unwrap();
    let (h, _backend) = crate::autosave::start("load-remote-table-only", dir.path(), true);
    let (mut c, sub) = connect(&h, &[b"evt"]);
    c.ok(Command::MeasCreate {
        config: spectrum("b6", REMOTE_BASE),
    });
    // Written before the stream opens: what the open changes is what is tested.
    crate::autosave::autosave_event(&sub, |a| a.state == ac2_proto::model::AutosaveState::Saved);
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, B, 5)]),
    });
    c.ok(Command::StreamClose);
    drop(c);
    h.shutdown();

    let (h, _backend) = crate::autosave::start("load-remote-table-only-2", dir.path(), true);
    let (mut c, _) = connect(&h, &[]);
    c.ok(Command::StreamOpen {
        config: with(vec![remote(0, C, 0), remote(1, B, 5)]),
    });
    assert_eq!(input_of(&mut c, "b6"), REMOTE_BASE + 1);
    h.shutdown();
}
