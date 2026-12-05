//! What a salvage reports: a row per measurement, trace, SPL log and unreadable entry, and
//! a row per kind of thing the old session held that no row brings back, with a count.

use serde::Serialize;

use crate::output;

/// What a salvage did, item by item.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Report {
    /// The session as given.
    pub session: String,
    /// Its format version.
    pub version: Option<u64>,
    /// One per measurement, trace, SPL log and unreadable entry.
    pub items: Vec<Item>,
    /// What the old session held that no item brings back, one per kind.
    pub not_restored: Vec<NotRestored>,
    /// Traces imported beside one of the same name already here, under another
    /// measurement or from another file (salvaged before, or the operator's).
    pub traces_again: usize,
}

/// A kind of thing the old session held and the salvage does not bring back.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct NotRestored {
    /// What.
    pub what: Lost,
    /// How many.
    pub count: usize,
    /// Why, and what to do instead.
    pub why: String,
}

/// Kinds of [`NotRestored`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Lost {
    /// Spatial walks, with their captured points.
    Walks,
    /// The session's copies of the plans its walks walked.
    Plans,
    /// Other rigs' inputs the session took.
    RemoteInputs,
    /// Measurements whose run numbering starts again.
    RunNumbers,
    /// Where each imported trace was captured from.
    Provenance,
}

/// One row of the report.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Item {
    /// What it is.
    pub what: What,
    /// Its name in the old session.
    pub name: String,
    /// Its id now, when restored.
    pub id: Option<u32>,
    /// Restored or not.
    pub restored: bool,
    /// What was not restored as saved, or why it was skipped.
    pub notes: Vec<String>,
}

/// Kinds of report rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum What {
    Measurement,
    Trace,
    SplLog,
    Entry,
}

/// One row per kind of thing the old session held that no item brings back: its walks,
/// their plans and other rigs' inputs (`counts`), the run numbering of measurements made
/// again (`runs`: how many, the highest run), and the provenance of the traces `imported`.
pub(super) fn not_restored(
    counts: [usize; 3],
    runs: (usize, u32),
    imported: usize,
) -> Vec<NotRestored> {
    let held = "not brought back: no client command makes one again with what it held";
    let [walks, plans, remote_inputs] = counts;
    let (renumbered, past) = runs;
    [
        (
            Lost::Walks,
            walks,
            format!("{held} (its points and captures)"),
        ),
        (
            Lost::Plans,
            plans,
            format!("{held}; the plan library keeps its own copies"),
        ),
        (
            Lost::RemoteInputs,
            remote_inputs,
            "not brought back: take the other rig's input again".into(),
        ),
        (
            Lost::RunNumbers,
            renumbered,
            format!(
                "number their next sweep or dynamics run from 1 again (the old session had \
                 reached run {past}): a new run may take the name of a run restored as a trace"
            ),
        ),
        (
            Lost::Provenance,
            imported,
            "read as imported from the old session's file: where each was captured from \
             (its measurement then, run, settings) is not kept"
                .into(),
        ),
    ]
    .into_iter()
    .filter(|(_, count, _)| *count > 0)
    .map(|(what, count, why)| NotRestored { what, count, why })
    .collect()
}

/// The summary: a table of every item, then each note under its item's name.
pub(super) fn summary(r: &Report) -> String {
    let version = r
        .version
        .map_or_else(|| "unknown format".to_owned(), |v| format!("format {v}"));
    let mut t = output::table(&["item", "name", "now", "result"]);
    for i in &r.items {
        t.add_row([
            match i.what {
                What::Measurement => "measurement",
                What::Trace => "trace",
                What::SplLog => "SPL log",
                What::Entry => "entry",
            }
            .to_owned(),
            i.name.clone(),
            i.id.map_or_else(|| "–".to_owned(), |id| id.to_string()),
            match (i.restored, i.notes.is_empty()) {
                (true, true) => "restored",
                (true, false) => "restored, see notes",
                (false, _) => "skipped",
            }
            .to_owned(),
        ]);
    }
    let restored = r.items.iter().filter(|i| i.restored).count();
    let mut s = format!(
        "salvaged {} ({version}): {restored} restored, {} skipped\n{t}",
        r.session,
        r.items.len() - restored
    );
    if !r.not_restored.is_empty() {
        s.push_str("\nnot brought back:");
        for n in &r.not_restored {
            let what = match n.what {
                Lost::Walks => "spatial walk(s)",
                Lost::Plans => "plan(s) of the walks",
                Lost::RemoteInputs => "other rigs' input(s)",
                Lost::RunNumbers => "measurement(s)",
                Lost::Provenance => "trace(s)",
            };
            s.push_str(&format!("\n  {} {what}: {}", n.count, n.why));
        }
    }
    if r.traces_again > 0 {
        s.push_str(&format!(
            "\nalso: {} trace(s) imported beside one of the same name already here \
             (salvaged before?)",
            r.traces_again
        ));
    }
    let noted: Vec<&Item> = r.items.iter().filter(|i| !i.notes.is_empty()).collect();
    if !noted.is_empty() {
        s.push_str("\nnotes:");
        for i in noted {
            for n in &i.notes {
                s.push_str(&format!("\n  {}: {n}", i.name));
            }
        }
    }
    s
}
