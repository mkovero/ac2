//! `ac2 session salvage` of a session this machine can read: the measurements and stored
//! traces of a session of another format version, made again in the current measurements
//! and traces with the commands a client always uses. The old file is read here
//! ([`read`]); the daemon only ever reads its own version and checks each command as usual.
//!
//! Measurements first (math traces last: they name other measurements and traces), each
//! with its colour, layout, delay and how its live curves read; then each trace file
//! imported, given its old properties and filed under its measurement; then its EQ sets
//! ([`eq`]); then the measurements that were running are started where the open audio I/O
//! captures their inputs. A measurement with the same settings as one already there (a
//! salvage run twice) is not made again. A summary names what was restored, what was
//! skipped, every setting not read as saved, and each kind of thing no client command
//! brings back, with a count.

mod again;
mod eq;
mod read;
mod report;

use ac2_proto::{
    DelaySetArgs, DelayTrackArgs, MeasCoherenceMaskArgs, MeasPhaseReferenceArgs, MeasPolarityArgs,
    MeasVisibleArgs,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ac2_client::Client;
use ac2_proto::Command;
use ac2_proto::model::layout::{EntryRef, PaneContent, RigRef};
use ac2_proto::model::{
    CurveRef, EqSet, ImportFormat, ImportRole, MathConfig, MathExpr, MathReference, MeasConfig,
    MeasKind, Operand, PaneLayout, TraceEdit, TraceKind, TraceOwner,
};
use ac2_proto::units::{MeasId, TraceId};
use ac2_scene::remote_inputs::StreamInputNames;

use super::meas::meas_call;
use super::meas_config::uncaptured;
use super::state;
use crate::CliError;
use crate::output::Out;

use self::again::{already_here, trace_here};
use self::report::{Item, Report, What, not_restored, summary};

/// The session folder `arg` names on this machine, unpacking an `.ac2session` file into a
/// temporary folder; `None` when it is not here (a name or a path of the daemon's host).
pub(crate) fn local_session(arg: &str) -> Result<Option<Local>, CliError> {
    let p = Path::new(arg);
    if ac2_archive::is_archive_name(p) && p.is_file() {
        let bytes = std::fs::read(p)?;
        let dir = std::env::temp_dir().join(format!(
            "ac2-salvage-{}-{}",
            std::process::id(),
            crate::watch::now_wall().0
        ));
        let local = Local {
            dir: dir.clone(),
            temporary: true,
        };
        ac2_archive::unpack(&bytes, &dir).map_err(|e| CliError::Usage(format!("{arg}: {e}")))?;
        return Ok(Some(local));
    }
    if super::sessions::is_path(arg) && ac2_archive::is_session_dir(p) {
        return Ok(Some(Local {
            dir: p.to_owned(),
            temporary: false,
        }));
    }
    Ok(None)
}

/// A session folder read here.
#[derive(Debug)]
pub(crate) struct Local {
    dir: PathBuf,
    temporary: bool,
}

impl Drop for Local {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// Restores `local` into the daemon's measurements and traces and prints the summary.
pub(crate) async fn run(
    c: &Client,
    shown: &str,
    local: &Local,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let plan = read::read(&local.dir).map_err(CliError::Usage)?;
    let report = restore(c, shown, &local.dir, plan).await?;
    out.emit(&report, || summary(&report))?;
    Ok(())
}

async fn restore(
    c: &Client,
    shown: &str,
    dir: &Path,
    plan: read::Plan,
) -> Result<Report, CliError> {
    let mut items = Vec::new();
    let mut meas_ids: HashMap<MeasId, MeasId> = HashMap::new();
    let mut trace_ids: HashMap<TraceId, TraceId> = HashMap::new();
    let mut running: Vec<(usize, MeasId, MeasKind)> = Vec::new();
    let mut later = Later::default();
    let here = state(c).await?;
    let mut eq_ids = eq::EqIds::default();

    let names: HashMap<MeasId, String> = plan
        .measurements
        .iter()
        .filter_map(|m| m.old_id.map(|id| (id, m.config.name.clone())))
        .collect();
    let (math, plain): (Vec<_>, Vec<_>) = plan
        .measurements
        .into_iter()
        .partition(|m| matches!(m.config.kind, MeasKind::Math { .. }));
    for m in plain {
        let config = m.config.clone();
        let dup = (&mut items, &mut meas_ids, &mut eq_ids);
        if already_here(&m, &config, &here, dup) {
            continue;
        }
        let beside = again::beside(&m, &config, &here);
        let at = items.len();
        restore_meas(
            c,
            m,
            config,
            &mut items,
            &mut meas_ids,
            &mut running,
            &mut later,
        )
        .await;
        if let Some(note) = beside
            && let Some(item) = items.get_mut(at).filter(|i| i.restored)
        {
            item.notes.push(note);
        }
    }

    // An EQ set's filter curve comes back with its set, which may multiply in other traces:
    // those first, then the sets, then as a trace each curve whose set was not made again.
    let (curves, traces): (Vec<_>, Vec<_>) =
        plan.traces.into_iter().partition(|t| t.eq_of.is_some());
    let (mut again, mut imported) = (0, 0);
    for t in traces {
        if let Some(same) = trace_here(&t, &meas_ids, &here) {
            if let Some(old) = t.old_id {
                trace_ids.insert(old, same);
            }
            items.push(Item {
                what: What::Trace,
                name: t.name,
                id: Some(same.0),
                restored: false,
                notes: vec![format!(
                    "already here as trace {} of its measurement (salvaged before?): not \
                     imported again",
                    same.0
                )],
            });
            continue;
        }
        let named_here = here.traces.iter().any(|h| h.edit.name == t.name);
        let item = restore_trace(c, dir, t, &meas_ids, &mut trace_ids).await;
        again += usize::from(named_here && item.restored);
        imported += usize::from(item.restored);
        items.push(item);
    }
    for (i, from, to, sets) in std::mem::take(&mut later.eq) {
        let notes = &mut items[i].notes;
        eq::restore_sets(c, (from, to), &sets, &trace_ids, &mut eq_ids, notes).await;
    }
    for t in curves {
        match t
            .eq_of
            .and_then(|k| eq_ids.curves.get(&k).map(|now| (k, *now)))
        {
            Some((k, now)) => {
                if let Some(old) = t.old_id {
                    trace_ids.insert(old, now);
                }
                let found = eq_ids.found.contains(&k);
                items.push(Item {
                    what: What::Trace,
                    name: t.name,
                    id: Some(now.0),
                    restored: !found,
                    notes: vec![if found {
                        "an EQ set's curve: already here with its set (salvaged before?)".into()
                    } else {
                        "an EQ set's curve: made again with its set".into()
                    }],
                });
            }
            None => {
                let item = restore_trace(c, dir, t, &meas_ids, &mut trace_ids).await;
                imported += usize::from(item.restored);
                items.push(item);
            }
        }
    }

    // A math trace may compute from another: make each whose operands exist, until a
    // round makes none.
    let mut pending = math;
    loop {
        let before = pending.len();
        let mut left = Vec::new();
        for m in pending {
            match remap_math(&m.config, &meas_ids, &trace_ids, &eq_ids) {
                Ok(config) => {
                    let dup = (&mut items, &mut meas_ids, &mut eq_ids);
                    if already_here(&m, &config, &here, dup) {
                        continue;
                    }
                    restore_meas(
                        c,
                        m,
                        config,
                        &mut items,
                        &mut meas_ids,
                        &mut running,
                        &mut later,
                    )
                    .await;
                }
                Err(_) => left.push(m),
            }
        }
        pending = left;
        if pending.is_empty() || pending.len() == before {
            break;
        }
    }
    for m in pending {
        let reason = remap_math(&m.config, &meas_ids, &trace_ids, &eq_ids)
            .err()
            .unwrap_or_default();
        let mut notes = m.notes;
        notes.insert(0, reason);
        items.push(Item {
            what: What::Measurement,
            name: m.config.name,
            id: None,
            restored: false,
            notes,
        });
    }
    let old_ids: std::collections::HashSet<MeasId> = names.keys().copied().collect();
    for (i, id, mut l) in later.layouts {
        // Each reference of this rig names a measurement or trace by its id in the old
        // session: one made again follows its new id, one not made again leaves the pane
        // (a graph pane left with no entry, or a meter pane, holds nothing). An id the old
        // session has no measurement of names a rig meter of the rig and stays. Another
        // rig's references are that rig's ids.
        let mut dropped = 0;
        for c in l.contents_mut() {
            dropped += remap_content(c, &meas_ids, &trace_ids, &old_ids);
        }
        if dropped > 0 {
            items[i].notes.push(format!(
                "{dropped} pane reference(s) to what was not restored dropped from its layout"
            ));
        }
        if let Err(e) = c
            .call(Command::MeasLayout {
                meas: id,
                layout: Some(l),
                automatic: false,
            })
            .await
        {
            items[i].notes.push(format!("layout not set: {e}"));
        }
    }

    for (i, id, old) in later.references {
        // A curve not made again (or, of another rig, never this session's) cannot be
        // referred to: dropped and said, as a pane's reference to it is.
        let reference = match old {
            CurveRef::Live { meas } => meas_ids.get(&meas).map(|&meas| CurveRef::Live { meas }),
            CurveRef::Trace { trace } => trace_ids
                .get(&trace)
                .map(|&trace| CurveRef::Trace { trace }),
        };
        let Some(reference) = reference else {
            items[i]
                .notes
                .push("its phase reference was not restored: dropped".into());
            continue;
        };
        if let Err(e) = c
            .call(Command::MeasPhaseReference(MeasPhaseReferenceArgs {
                meas: id,
                reference: Some(reference),
            }))
            .await
        {
            items[i].notes.push(format!("phase reference not set: {e}"));
        }
    }

    start_running(c, &mut items, running).await?;
    let not_restored = not_restored(
        [plan.walks, plan.plans, plan.remote_inputs],
        later.runs,
        imported,
    );

    for l in plan.spl_logs {
        let name = l
            .meas
            .and_then(|old| names.get(&old).cloned())
            .unwrap_or_else(|| l.file.clone());
        items.push(Item {
            what: What::SplLog,
            name,
            id: None,
            restored: false,
            notes: vec![format!(
                "per-second Leq history is not restored: its Leq windows start again \
                     (the log stays in the old session, {})",
                l.file
            )],
        });
    }
    for u in plan.unread {
        items.push(Item {
            what: What::Entry,
            name: u.what,
            id: None,
            restored: false,
            notes: vec![u.reason],
        });
    }
    Ok(Report {
        session: shown.to_owned(),
        version: plan.version,
        items,
        not_restored,
        traces_again: again,
    })
}

/// Content `c` of a salvaged layout onto the ids things were made again under; how many
/// references were dropped.
fn remap_content(
    c: &mut PaneContent,
    meas_ids: &HashMap<MeasId, MeasId>,
    trace_ids: &HashMap<TraceId, TraceId>,
    old_ids: &std::collections::HashSet<MeasId>,
) -> usize {
    // `None`: an id of the old session not made again.
    let meas = |m: MeasId| match meas_ids.get(&m) {
        Some(new) => Some(*new),
        None if old_ids.contains(&m) => None,
        None => Some(m),
    };
    match c {
        PaneContent::Curves { entries } => {
            let before = entries.len();
            entries.retain_mut(|e| {
                if e.rig != RigRef::ThisRig {
                    return true;
                }
                match &mut e.what {
                    EntryRef::Group { meas: m } | EntryRef::Live { meas: m } => {
                        meas(*m).map(|n| *m = n).is_some()
                    }
                    EntryRef::Trace { trace } => {
                        trace_ids.get(trace).map(|n| *trace = *n).is_some()
                    }
                }
            });
            let dropped = before - entries.len();
            if entries.is_empty() {
                *c = PaneContent::Nothing;
            }
            dropped
        }
        PaneContent::Meter {
            rig: RigRef::ThisRig,
            meas: m,
        } => match meas(*m) {
            Some(n) => {
                *m = n;
                0
            }
            None => {
                *c = PaneContent::Nothing;
                1
            }
        },
        _ => 0,
    }
}

async fn restore_meas(
    c: &Client,
    m: read::OldMeas,
    config: MeasConfig,
    items: &mut Vec<Item>,
    meas_ids: &mut HashMap<MeasId, MeasId>,
    running: &mut Vec<(usize, MeasId, MeasKind)>,
    later: &mut Later,
) {
    let mut notes = m.notes;
    let name = config.name.clone();
    let kind = config.kind.clone();
    let created = match meas_call(c, Command::MeasCreate { config }).await {
        Ok(created) => created,
        Err(e) => {
            notes.insert(0, format!("not created: {e}"));
            items.push(Item {
                what: What::Measurement,
                name,
                id: None,
                restored: false,
                notes,
            });
            return;
        }
    };
    let id = created.id;
    if let Some(old) = m.old_id {
        meas_ids.insert(old, id);
    }
    if !m.eq.is_empty() {
        later.eq.push((items.len(), m.old_id, id, m.eq.clone()));
    }
    if m.next_run > 1 {
        later.runs.0 += 1;
        later.runs.1 = later.runs.1.max(m.next_run - 1);
    }
    if m.colour.is_some()
        && let Err(e) = c
            .call(Command::MeasColour {
                meas: id,
                colour: m.colour,
            })
            .await
    {
        notes.push(format!("colour not set: {e}"));
    }
    set_curves(c, id, &m.curves, &mut notes).await;
    // Set once every measurement and trace is made: its panes and its phase reference may
    // name one made later.
    if let Some(l) = m.layout {
        later.layouts.push((items.len(), id, l));
    }
    if let Some(r) = m.curves.phase_reference {
        later.references.push((items.len(), id, r));
    }
    if let Some(d) = m.delay {
        if d.applied.0 != 0.0 {
            match c
                .call(Command::DelaySet(DelaySetArgs {
                    meas: id,
                    delay: d.applied,
                }))
                .await
            {
                // `delay.set` measures the offset from the arrival of the last insert; a
                // new measurement has none, so the whole delay reads as the offset.
                Ok(_) if d.nudged != d.applied => notes.push(format!(
                    "delay {} applied; its arrival ({}) is not kept: nudges count from 0",
                    ac2_scene::format::delay(d.applied.0),
                    ac2_scene::format::delay(d.applied.0 - d.nudged.0)
                )),
                Ok(_) => {}
                Err(e) => notes.push(format!(
                    "delay {} not applied: {e}",
                    ac2_scene::format::delay(d.applied.0)
                )),
            }
        }
        if d.tracking
            && let Err(e) = c
                .call(Command::DelayTrack(DelayTrackArgs {
                    meas: id,
                    enabled: true,
                }))
                .await
        {
            notes.push(format!("delay tracking not enabled: {e}"));
        }
    }
    if m.running {
        running.push((items.len(), id, kind));
    }
    items.push(Item {
        what: What::Measurement,
        name,
        id: Some(id.0),
        restored: true,
        notes,
    });
}

/// What is set once every measurement and trace is made again, since it names them by
/// their new ids: (report row, measurement, as the old session named it).
#[derive(Default)]
struct Later {
    layouts: Vec<(usize, MeasId, PaneLayout)>,
    references: Vec<(usize, MeasId, CurveRef)>,
    /// EQ sets, made once the traces they may multiply in are: (report row, old id, new
    /// id, the sets).
    eq: Vec<(usize, Option<MeasId>, MeasId, Vec<EqSet>)>,
    /// How many measurements made again had made runs, and the highest run number.
    runs: (usize, u32),
}

/// How the old measurement's live curves read, onto the one made again as `id`; each
/// setting left at what a new measurement has is not sent.
async fn set_curves(c: &Client, id: MeasId, curves: &read::OldCurves, notes: &mut Vec<String>) {
    let d = read::OldCurves::default();
    let mut calls = Vec::new();
    if curves.offset != d.offset {
        calls.push((
            "offset",
            Command::MeasOffset {
                meas: id,
                offset: curves.offset,
            },
        ));
    }
    if curves.polarity != d.polarity {
        calls.push((
            "polarity",
            Command::MeasPolarity(MeasPolarityArgs {
                meas: id,
                polarity: curves.polarity,
            }),
        ));
    }
    if curves.coherence_mask.is_some() {
        calls.push((
            "coherence mask",
            Command::MeasCoherenceMask(MeasCoherenceMaskArgs {
                meas: id,
                below: curves.coherence_mask,
            }),
        ));
    }
    if !curves.visible {
        calls.push((
            "hidden",
            Command::MeasVisible(MeasVisibleArgs {
                meas: id,
                visible: false,
            }),
        ));
    }
    for (what, cmd) in calls {
        if let Err(e) = c.call(cmd).await {
            notes.push(format!("{what} not set: {e}"));
        }
    }
}

/// Starts the measurements that were running, each only where the open audio I/O
/// captures every input it reads: a start the daemon would refuse is reported instead.
async fn start_running(
    c: &Client,
    items: &mut [Item],
    running: Vec<(usize, MeasId, MeasKind)>,
) -> Result<(), CliError> {
    if running.is_empty() {
        return Ok(());
    }
    let st = state(c).await?;
    let names = StreamInputNames::of(&st);
    let open = &st.stream.open;
    for (row, id, kind) in running {
        let Some(item) = items.get_mut(row) else {
            continue;
        };
        if !kind.is_job() {
            continue;
        }
        let why = match open {
            None => Some("no audio I/O is open".to_owned()),
            Some(o) => uncaptured(&kind, &o.config.input_channels, &names)
                .err()
                .map(|e| e.to_string()),
        };
        if let Some(why) = why {
            item.notes.push(format!(
                "was running; left stopped: {why} (`ac2 meas start {}` once it is)",
                id.0
            ));
            continue;
        }
        if let Err(e) = c.call(Command::MeasStart { meas: id }).await {
            item.notes.push(format!("was running; start refused: {e}"));
        }
    }
    Ok(())
}

async fn restore_trace(
    c: &Client,
    dir: &Path,
    t: read::OldTrace,
    meas_ids: &HashMap<MeasId, MeasId>,
    trace_ids: &mut HashMap<TraceId, TraceId>,
) -> Item {
    let mut notes = t.notes;
    let item = |id: Option<TraceId>, notes: Vec<String>| Item {
        what: What::Trace,
        name: t.name.clone(),
        id: id.map(|i| i.0),
        restored: id.is_some(),
        notes,
    };
    let content = match std::fs::read(dir.join(&t.file)) {
        Ok(b) => b,
        Err(e) => {
            notes.insert(0, format!("{}: {e}", t.file));
            return item(None, notes);
        }
    };
    // A target stays a target; everything else comes back as a measured trace.
    let role = if ac2_traces::text::header_kind(&content) == Some(TraceKind::Target) {
        ImportRole::Target
    } else {
        ImportRole::Trace
    };
    let imported = ac2_client::sessions::import_trace(
        c,
        t.file.clone(),
        &content,
        ImportFormat::Ac2Csv,
        role,
        None,
        ac2_proto::model::TraceOwner::Imported,
    )
    .await
    .map_err(CliError::from);
    let imported = match imported {
        Ok(m) => m,
        Err(e) => {
            notes.insert(0, format!("not imported: {e}"));
            return item(None, notes);
        }
    };
    if let Some(old) = t.old_id {
        trace_ids.insert(old, imported.id);
    }
    let mut edit_notes = Vec::new();
    let mut edit: TraceEdit = read::lenient(&t.edit, Some(&imported.edit), "", &mut edit_notes)
        .unwrap_or_else(|| {
            notes.push("its display properties were unreadable: the import's are kept".into());
            imported.edit.clone()
        });
    notes.extend(edit_notes.into_iter().filter(|n| !n.starts_with("`owner`")));
    edit.owner = match t.owner {
        TraceOwner::Meas { meas } => match meas_ids.get(&meas) {
            Some(&now) => TraceOwner::Meas { meas: now },
            None => {
                notes.push(format!(
                    "its measurement (old id {}) was not restored: filed under Imported",
                    meas.0
                ));
                TraceOwner::Imported
            }
        },
        TraceOwner::Imported => TraceOwner::Imported,
    };
    if edit != imported.edit
        && let Err(e) = c
            .call(Command::TraceUpdate {
                trace: imported.id,
                edit,
            })
            .await
    {
        notes.push(format!(
            "its name, display properties and measurement were not set: {e}"
        ));
    }
    if let Some(curve) = &t.mic_curve {
        notes.push(format!(
            "mic curve {curve} applied after capture is not applied again"
        ));
    }
    item(Some(imported.id), notes)
}

/// `config` with the old measurement and trace ids it names changed to the restored ones;
/// `Err` names the first it names that was not restored.
fn remap_math(
    config: &MeasConfig,
    meas: &HashMap<MeasId, MeasId>,
    traces: &HashMap<TraceId, TraceId>,
    eq: &eq::EqIds,
) -> Result<MeasConfig, String> {
    let MeasKind::Math { config: m } = &config.kind else {
        return Ok(config.clone());
    };
    let operand = |o: Operand| match o {
        Operand::Meas { meas: old } => meas
            .get(&old)
            .map(|&meas| Operand::Meas { meas })
            .ok_or_else(|| format!("computes from measurement (old id {}), not restored", old.0)),
        Operand::Trace { trace: old } => traces
            .get(&old)
            .map(|&trace| Operand::Trace { trace })
            .ok_or_else(|| format!("computes from trace (old id {}), not restored", old.0)),
        Operand::Eq { meas, set } => eq
            .sets
            .get(&(meas, set))
            .map(|&(meas, set)| Operand::Eq { meas, set })
            .ok_or_else(|| format!("predicts after EQ set {} (old id), not restored", set.0)),
    };
    let owner = match m.owner {
        TraceOwner::Meas { meas: old } => TraceOwner::Meas {
            meas: *meas
                .get(&old)
                .ok_or_else(|| format!("its measurement (old id {}) was not restored", old.0))?,
        },
        TraceOwner::Imported => TraceOwner::Imported,
    };
    let expr = match &m.expr {
        MathExpr::Binary { a, op, b } => MathExpr::Binary {
            a: operand(*a)?,
            op: *op,
            b: operand(*b)?,
        },
        MathExpr::Average { of, method } => MathExpr::Average {
            of: of.iter().map(|o| operand(*o)).collect::<Result<_, _>>()?,
            method: *method,
        },
        MathExpr::Align {
            a,
            b,
            band,
            max_delay,
        } => MathExpr::Align {
            a: operand(*a)?,
            b: operand(*b)?,
            band: *band,
            max_delay: *max_delay,
        },
    };
    let reference = match m.reference {
        MathReference::Operand { operand: o } => MathReference::Operand {
            operand: operand(o)?,
        },
        r @ MathReference::Fixed { .. } => r,
    };
    Ok(MeasConfig {
        scope: ac2_proto::model::MeasScope::Session,
        name: config.name.clone(),
        kind: MeasKind::Math {
            config: MathConfig {
                owner,
                expr,
                reference,
                ..m.clone()
            },
        },
        stimulus: None,
    })
}
