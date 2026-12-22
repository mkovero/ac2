//! Command palette: fuzzy matching over every command's title, name and hidden keywords,
//! and over the names of the measurement tree's measurements and traces.

use crate::keys::{CommandId, Keymap, Scope};
use ac2_proto::units::RigId;
use ac2_scene::meas_list::TreeKey;

/// A match of `query` in `text`: score (higher is better) and the matched char indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    pub positions: Vec<usize>,
}

fn is_boundary(prev: Option<char>) -> bool {
    prev.is_none_or(|p| !p.is_alphanumeric())
}

/// Fuzzy subsequence match, case-insensitive. Every query character (spaces ignored) must
/// appear in order. Rewards consecutive runs, word starts and an early first match;
/// penalises gaps; a run outranks a jump to the next word start. Greedy from each possible start of the first character, best kept.
pub fn fuzzy(query: &str, text: &str) -> Option<Match> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if q.is_empty() {
        return Some(Match {
            score: 0,
            positions: vec![],
        });
    }
    let t: Vec<char> = text.chars().collect();
    let lower: Vec<char> = t
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let mut best: Option<Match> = None;
    for start in (0..lower.len()).filter(|&i| lower[i] == q[0]) {
        let mut positions = vec![start];
        let mut i = start + 1;
        for &qc in &q[1..] {
            // Prefer the next word start holding qc when the immediate char does not match.
            let next = (i..lower.len()).find(|&j| lower[j] == qc);
            let Some(mut j) = next else {
                positions.clear();
                break;
            };
            if j != i
                && let Some(w) = (j..lower.len())
                    .find(|&k| lower[k] == qc && is_boundary(k.checked_sub(1).map(|p| t[p])))
            {
                j = w;
            }
            positions.push(j);
            i = j + 1;
        }
        if positions.len() != q.len() {
            continue;
        }
        let mut score = 0i32;
        for (n, &p) in positions.iter().enumerate() {
            score += 10;
            if is_boundary(p.checked_sub(1).map(|x| t[x])) {
                score += 15;
            }
            if n > 0 {
                let gap = p - positions[n - 1] - 1;
                if gap == 0 {
                    // More than a word start earns: typing on in a word means that word,
                    // so `sett` is "Settings" before it is "Set trace".
                    score += 16;
                } else {
                    score -= gap.min(10) as i32;
                }
            }
        }
        score -= positions[0].min(20) as i32;
        if best.as_ref().is_none_or(|b| score > b.score) {
            best = Some(Match { score, positions });
        }
    }
    best
}

/// One palette row.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub command: CommandId,
    pub title: &'static str,
    /// Bound key(s) as shown, e.g. `X` or `H (spectrum)`.
    pub key: Option<String>,
    /// Matched char indices in `title`.
    pub positions: Vec<usize>,
}

/// How far a keyword match ranks below the same match on a title: more than the bonus for
/// a command of the focused pane, so a title hit elsewhere still leads a keyword hit here.
const KEYWORD_PENALTY: i32 = 10;

/// Commands matching `query` by title, keys.toml name or hidden keyword
/// ([`CommandId::keywords`]), best first; all commands for an empty query, the focused
/// pane's first.
pub fn search(query: &str, keymap: &Keymap, active: Scope) -> Vec<Entry> {
    let mut rows: Vec<(i32, usize, Entry)> = CommandId::ALL
        .iter()
        .enumerate()
        .filter_map(|(i, &c)| {
            let m = [command_match(query, c), words_match(query, c)]
                .into_iter()
                .flatten()
                .reduce(|a, b| if b.score > a.score { b } else { a })?;
            // Commands that act in the focused pane rank above the others.
            let here = c.scopes().contains(&active) || c.scopes().contains(&Scope::Global);
            Some((
                m.score + if here { 3 } else { 0 },
                i,
                Entry {
                    command: c,
                    title: c.title(),
                    key: keymap.key_hint(c, active),
                    positions: m.positions,
                },
            ))
        })
        .collect();
    if query.trim().is_empty() {
        // Nothing typed: the focused pane's own commands first, as its right-click menu
        // orders them, then the rest in table order.
        let own = crate::pane_menu::commands(active);
        let rank = |c: CommandId| own.iter().position(|x| *x == c).unwrap_or(own.len());
        rows.sort_by_key(|r| (rank(r.2.command), r.1));
    } else {
        rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    }
    rows.into_iter().map(|r| r.2).collect()
}

/// `query` as one run against the command's title, keys.toml name or one hidden keyword
/// ([`CommandId::keywords`]).
fn command_match(query: &str, c: CommandId) -> Option<Match> {
    let by_title = fuzzy(query, c.title());
    // The snake_case name (what keys.toml uses) matches too, without highlighting.
    let by_name = fuzzy(query, c.name()).map(|m| Match {
        score: m.score - 5,
        positions: vec![],
    });
    // Hidden keywords match too, a little below the title so a title hit leads, and never
    // highlight: they are not on the row.
    let by_keyword = c
        .keywords()
        .iter()
        .filter_map(|k| fuzzy(query, k))
        .map(|m| Match {
            score: m.score - KEYWORD_PENALTY,
            positions: vec![],
        })
        .max_by_key(|m| m.score);
    [by_title, by_name, by_keyword]
        .into_iter()
        .flatten()
        .reduce(|a, b| if b.score > a.score { b } else { a })
}

/// Several words, each matching the title or a keyword on its own: "phase wrap" finds the
/// phase view though no one string holds both words. Scored as the words' mean, so it
/// ranks with single matches rather than above them for being longer.
fn words_match(query: &str, c: CommandId) -> Option<Match> {
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.len() < 2 {
        return None;
    }
    let mut score = 0;
    let mut positions = Vec::new();
    for w in &words {
        let m = command_match(w, c)?;
        score += m.score;
        positions.extend(m.positions);
    }
    positions.sort_unstable();
    positions.dedup();
    Some(Match {
        score: score / words.len() as i32,
        positions,
    })
}

/// Commands the palette shows at once; PageUp / PageDown move by this many.
pub const PALETTE_ROWS: usize = 12;

/// Palette state: the query and the highlighted row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Palette {
    pub query: String,
    pub selected: usize,
}

/// A row of the measurement tree the palette can find: its rig, its key and what the
/// palette calls it (`Measurement · Spec L`, `Trace · pre-EQ`).
#[derive(Clone, Debug, PartialEq)]
pub struct TreeName {
    pub rig: RigId,
    pub key: TreeKey,
    /// The kind word, then ` · `: highlighted never, matched never.
    pub kind: &'static str,
    /// The row's name: what is matched.
    pub name: String,
}

impl TreeName {
    /// The row's palette line.
    pub fn title(&self) -> String {
        format!("{} · {}", self.kind, self.name)
    }
}

/// What a palette line runs: a command, or what a click on a tree row does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Command(CommandId),
    Row { rig: RigId, key: TreeKey },
}

/// One palette line: a command's, or a tree row's.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Command(Entry),
    Row {
        row: TreeName,
        /// Matched char indices in the line's title.
        positions: Vec<usize>,
    },
}

impl Item {
    pub fn pick(&self) -> Pick {
        match self {
            Item::Command(e) => Pick::Command(e.command),
            Item::Row { row, .. } => Pick::Row {
                rig: row.rig,
                key: row.key,
            },
        }
    }

    pub fn title(&self) -> String {
        match self {
            Item::Command(e) => e.title.to_owned(),
            Item::Row { row, .. } => row.title(),
        }
    }

    pub fn positions(&self) -> &[usize] {
        match self {
            Item::Command(e) => &e.positions,
            Item::Row { positions, .. } => positions,
        }
    }

    pub fn key(&self) -> Option<&str> {
        match self {
            Item::Command(e) => e.key.as_deref(),
            Item::Row { .. } => None,
        }
    }
}

/// Whether the palette says which rigs it could not search, for `query` and the `items` it
/// matched: while a tree row could be what is looked for. A query that spells a command as
/// far as it goes looks for that command, unless a row matches too; letters found here and
/// there in some command's title are no such search.
pub fn notes_unsearched(query: &str, items: &[Item]) -> bool {
    !query.trim().is_empty()
        && (items.iter().any(|i| matches!(i, Item::Row { .. }))
            || !items
                .iter()
                .any(|i| matches!(i, Item::Command(e) if spells(query, e.command))))
}

/// Every word of `query` begins a word of the command's title, name or keywords.
fn spells(query: &str, c: CommandId) -> bool {
    let own: Vec<String> = [c.title(), c.name()]
        .iter()
        .chain(c.keywords())
        .flat_map(|t| t.split(|x: char| !x.is_alphanumeric()))
        .map(str::to_lowercase)
        .collect();
    query
        .to_lowercase()
        .split(|x: char| !x.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .all(|w| own.iter().any(|o| o.starts_with(w)))
}

/// Commands and tree rows matching `query`, best first. A row matches by its name alone,
/// at a command's score for the same match; with nothing typed only the commands are
/// listed (the tree lists the rows already).
pub fn search_all(query: &str, keymap: &Keymap, active: Scope, rows: &[TreeName]) -> Vec<Item> {
    let commands = search(query, keymap, active);
    if query.trim().is_empty() {
        return commands.into_iter().map(Item::Command).collect();
    }
    let mut scored: Vec<(i32, usize, Item)> = commands
        .into_iter()
        .enumerate()
        .map(|(i, e)| {
            let score = [
                command_match(query, e.command),
                words_match(query, e.command),
            ]
            .into_iter()
            .flatten()
            .map(|m| m.score)
            .max()
            .unwrap_or(0);
            let here =
                e.command.scopes().contains(&active) || e.command.scopes().contains(&Scope::Global);
            (score + if here { 3 } else { 0 }, i, Item::Command(e))
        })
        .collect();
    let base = scored.len();
    for (i, row) in rows.iter().enumerate() {
        let Some(m) = fuzzy(query, &row.name) else {
            continue;
        };
        // The highlight is on the name, past the kind word.
        let skip = row.kind.chars().count() + " · ".chars().count();
        let positions = m.positions.iter().map(|p| p + skip).collect();
        scored.push((
            m.score,
            base + i,
            Item::Row {
                row: row.clone(),
                positions,
            },
        ));
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|r| r.2).collect()
}

impl Palette {
    pub fn entries(&self, keymap: &Keymap, active: Scope) -> Vec<Entry> {
        search(&self.query, keymap, active)
    }

    /// The lines shown: commands and the tree rows `rows` matching the query.
    pub fn items(&self, keymap: &Keymap, active: Scope, rows: &[TreeName]) -> Vec<Item> {
        search_all(&self.query, keymap, active, rows)
    }

    /// What Enter would run among commands and `rows`.
    pub fn picked(&self, keymap: &Keymap, active: Scope, rows: &[TreeName]) -> Option<Pick> {
        // The highlight drawn is clamped to the lines there are; Enter runs that one.
        let items = self.items(keymap, active, rows);
        items
            .get(self.selected.min(items.len().saturating_sub(1)))
            .map(Item::pick)
    }

    pub fn type_text(&mut self, s: &str) {
        self.query.push_str(s);
        self.selected = 0;
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
    }

    /// Moves the highlight by `d` rows, clamped to `n` rows.
    pub fn move_by(&mut self, d: i32, n: usize) {
        if n == 0 {
            self.selected = 0;
            return;
        }
        let s = self.selected as i64 + i64::from(d);
        self.selected = s.clamp(0, n as i64 - 1) as usize;
    }

    /// The command Enter would run.
    pub fn chosen(&self, keymap: &Keymap, active: Scope) -> Option<CommandId> {
        self.entries(keymap, active)
            .get(self.selected)
            .map(|e| e.command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_and_case() {
        assert!(fuzzy("gd", "Phase / group delay").is_some());
        assert!(fuzzy("GROUP", "Phase / group delay").is_some());
        assert!(fuzzy("xyz", "Phase / group delay").is_none());
        assert!(fuzzy("dg", "group delay").is_none());
        assert_eq!(fuzzy("", "anything").map(|m| m.score), Some(0));
    }

    #[test]
    fn word_starts_and_runs_win() {
        let a = fuzzy("gd", "Phase / group delay").expect("match");
        // g of "group", d of "delay" (a word start), not the d inside some word.
        assert_eq!(a.positions, vec![8, 14]);
        let run = fuzzy("del", "Delay tracking").expect("match");
        let scattered = fuzzy("del", "Show / hide IR pane, double click").map(|m| m.score);
        assert!(scattered.is_none_or(|s| run.score > s));
    }

    #[test]
    fn typing_on_in_a_word_beats_the_next_word() {
        let k = Keymap::default();
        for q in ["se", "set", "sett", "setti", "settings"] {
            let first = search(q, &k, Scope::Global).first().map(|e| e.command);
            assert_eq!(first, Some(CommandId::Settings), "{q}");
        }
        let first = search("set tr", &k, Scope::Global)
            .first()
            .map(|e| e.command);
        assert_eq!(first, Some(CommandId::TraceMicCurve));
    }

    #[test]
    fn search_ranks_the_obvious_command_first() {
        let k = Keymap::default();
        for (q, want) in [
            ("insert", CommandId::InsertDelay),
            ("phase view", CommandId::PhaseView),
            ("theme", CommandId::CycleTheme),
            ("chrome", CommandId::PlotChrome),
            ("quit", CommandId::Quit),
            ("track", CommandId::TrackDelay),
            ("peak", CommandId::Peaks),
            ("cohmask", CommandId::CoherenceMask),
            ("previous view", CommandId::PrevView),
            ("stim stop", CommandId::StimulusStop),
            ("set stim", CommandId::StimulusLevel),
            ("stimulus signal", CommandId::StimulusSignal),
            ("slot 3", CommandId::Slot3),
            ("open audio", CommandId::OpenStream),
            ("open session", CommandId::SessionLoad),
            ("close audio", CommandId::CloseStream),
            ("record", CommandId::Record),
            ("replay", CommandId::ReplayRecording),
            ("new measurement", CommandId::NewMeasurement),
            ("new transfer", CommandId::NewTransfer),
            ("new rta", CommandId::NewRta),
            ("new spl", CommandId::NewSpl),
            ("new sweep", CommandId::SweepNew),
            ("new math", CommandId::NewMath),
            ("new align", CommandId::NewAlignment),
            ("delete sel", CommandId::DeleteSelected),
            ("hide curve", CommandId::ToggleSelected),
            ("leq settings", CommandId::LeqWindows),
            ("leq style", CommandId::SplLeqStyle),
            ("leq history", CommandId::SplLeqHistory),
            ("meter + leq", CommandId::SplShowMeterLeq),
            ("meter view", CommandId::SplShowMeter),
            ("leq view", CommandId::SplShowLeq),
            ("new log", CommandId::SplNewLog),
            ("export leq", CommandId::SplLogExport),
            ("export previous", CommandId::SplLogExportPrevious),
            ("export pane", CommandId::ExportPanePng),
            ("screenshot", CommandId::ExportPanePng),
            ("full screen", CommandId::Fullscreen),
            ("key hints", CommandId::KeyHints),
            ("warning toasts", CommandId::WarningToasts),
            ("magma", CommandId::SpectrographMagma),
            ("colour map grey", CommandId::SpectrographGrey),
            ("next colour map", CommandId::SpectrographColours),
        ] {
            let r = search(q, &k, Scope::Transfer);
            assert_eq!(r.first().map(|e| e.command), Some(want), "{q}: {r:?}");
        }
    }

    #[test]
    fn rows_show_keys() {
        let k = Keymap::default();
        let r = search("", &k, Scope::Spectrum);
        assert_eq!(r.len(), CommandId::ALL.len());
        let row = |c| r.iter().find(|e| e.command == c).expect("row");
        assert_eq!(row(CommandId::Peaks).key.as_deref(), Some("P"));
        assert_eq!(
            row(CommandId::InsertDelay).key.as_deref(),
            Some("X (transfer)")
        );
        assert_eq!(row(CommandId::Reconnect).key, None);
    }

    /// Nothing typed, the palette opens on the focused pane's commands, in its menu's
    /// order, then everything else in table order.
    #[test]
    fn empty_query_starts_with_the_focused_pane() {
        let k = Keymap::default();
        for scope in [Scope::Transfer, Scope::Spectrum, Scope::Inputs] {
            let own = crate::pane_menu::commands(scope);
            let r: Vec<CommandId> = search("", &k, scope).iter().map(|e| e.command).collect();
            assert_eq!(r.len(), CommandId::ALL.len());
            assert_eq!(r[..own.len()], own[..], "{scope:?}");
            let rest: Vec<CommandId> = CommandId::ALL
                .iter()
                .copied()
                .filter(|c| !own.contains(c))
                .collect();
            assert_eq!(r[own.len()..], rest[..], "{scope:?}");
        }
        let first = |s| search("", &k, s).first().map(|e| e.command);
        assert_eq!(first(Scope::Transfer), Some(CommandId::ResetAverage));
        assert_eq!(first(Scope::Spl), Some(CommandId::ResetAverage));
        assert!(
            search("", &k, Scope::Spectrum)[..3]
                .iter()
                .all(|e| e.command.scopes().contains(&Scope::Spectrum))
        );
        // Global: no pane's own, every command in table order as before.
        let all: Vec<CommandId> = search("", &k, Scope::Global)
            .iter()
            .map(|e| e.command)
            .collect();
        assert_eq!(all, CommandId::ALL);
    }

    /// Words the terse titles dropped still find their command, from any pane.
    #[test]
    fn hidden_keywords_find_the_command() {
        let k = Keymap::default();
        for (q, want) in [
            ("wrap", CommandId::PhaseView),
            ("phase wrap", CommandId::PhaseView),
            ("wrapped phase", CommandId::PhaseView),
            ("unwrap", CommandId::PhaseView),
            ("unwrapped", CommandId::PhaseView),
            ("group delay", CommandId::PhaseView),
            ("grid", CommandId::PlotChrome),
            ("polarity", CommandId::Invert),
            ("coherence", CommandId::CoherenceMask),
            ("hold", CommandId::Peaks),
            ("dip", CommandId::Peaks),
            ("envelope", CommandId::MinMax),
            ("min", CommandId::MinMax),
            ("remove", CommandId::DeleteSelected),
            ("microphone", CommandId::Calibrations),
            ("calibration", CommandId::Calibrations),
            ("chirp", CommandId::SweepNew),
            ("tone", CommandId::StimulusSignal),
            ("white", CommandId::StimulusSignal),
        ] {
            for active in [Scope::Transfer, Scope::Spectrum, Scope::Spl] {
                let r = search(q, &k, active);
                assert_eq!(r.first().map(|e| e.command), Some(want), "{q}: {r:?}");
            }
        }
        // THD is read two ways, and the word leads to both: a sine's harmonics on the
        // spectrum and the sweep's distortion over frequency.
        let r = search("thd", &k, Scope::Spectrum);
        let first: Vec<CommandId> = r.iter().take(2).map(|e| e.command).collect();
        assert_eq!(first, [CommandId::StimulusSignal, CommandId::SweepNew]);
    }

    /// A keyword is never on the row: the row is the command's title and key, nothing of
    /// it highlighted when only a keyword matched.
    #[test]
    fn keywords_are_not_shown() {
        let k = Keymap::default();
        for &c in CommandId::ALL {
            for &w in c.keywords() {
                for e in search(w, &k, Scope::Transfer) {
                    assert_eq!(e.title, e.command.title());
                    // A word of it that matches the title on its own is highlighted there.
                    let by_shown = fuzzy(w, e.title).is_some()
                        || fuzzy(w, e.command.name()).is_some()
                        || w.split_whitespace().any(|p| fuzzy(p, e.title).is_some());
                    if !by_shown {
                        assert!(e.positions.is_empty(), "{w}: {e:?}");
                    }
                }
            }
        }
        let r = search("unwrap", &k, Scope::Transfer);
        let top = r.first().expect("a row");
        assert_eq!(top.title, "Phase view");
        assert!(top.positions.is_empty());
        assert!(!top.title.to_lowercase().contains("unwrap"));
    }

    #[test]
    fn palette_navigation() {
        let k = Keymap::default();
        let mut p = Palette::default();
        p.type_text("zoom");
        let n = p.entries(&k, Scope::Global).len();
        assert!(n >= 2);
        p.move_by(1, n);
        let second = p.chosen(&k, Scope::Global);
        p.move_by(100, n);
        assert_eq!(p.selected, n - 1);
        p.move_by(-100, n);
        assert_eq!(p.selected, 0);
        assert_ne!(p.chosen(&k, Scope::Global), second);
        p.backspace();
        assert_eq!(p.query, "zoo");
    }

    /// The note on unsearched rigs: for a query a row matches, or nothing does; not for
    /// one only commands match, nor for nothing typed.
    #[test]
    fn the_unsearched_note_is_for_row_searches() {
        let k = Keymap::default();
        let rows = [TreeName {
            rig: RigId(1),
            key: TreeKey::Meas(ac2_proto::units::MeasId(1)),
            kind: "Measurement",
            name: "Pupu sub".into(),
        }];
        let note = |q: &str| notes_unsearched(q, &search_all(q, &k, Scope::Global, &rows));
        assert!(note("pupu"), "a row matches");
        assert!(note("qqqqzzzz"), "nothing matches");
        assert!(!note("settings"), "a command's word");
        assert!(!note("smooth"), "the beginning of one");
        assert!(!note("smoothing 1/6"), "and of several");
        let loose = search_all("B Main", &k, Scope::Global, &rows);
        assert!(!loose.is_empty(), "commands match the letters");
        assert!(note("B Main"), "but none is called so");
        assert!(!note(""), "nothing typed");
    }
}
