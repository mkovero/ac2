//! This app's stimulus settings beside the signal rows of Settings › Audio I/O (whether
//! transfers stop with the stimulus, the default level) and the toasts those settings lead
//! to.

use ac2_proto::units::Dbfs;

use crate::format;
use crate::rig::{MaxLevelStopped, max_level_changed};

/// A row of this app's stimulus settings, after the signal rows and directly above the
/// max level, so the level and its maximum are set in one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StimRow {
    /// Whether this app's stimulus stop stops the transfers measuring against it: ←/→.
    StopTransfers,
    /// The level a new measurement on the rig shown starts from, typed.
    Level,
}

impl StimRow {
    /// The rows in page order.
    pub const ALL: [StimRow; 2] = [StimRow::StopTransfers, StimRow::Level];

    pub fn title(self) -> &'static str {
        match self {
            StimRow::StopTransfers => "Stop transfers with the stimulus",
            StimRow::Level => "Default level",
        }
    }

    /// The hint line under the row.
    pub fn hint(self) -> &'static str {
        match self {
            StimRow::StopTransfers => {
                "On: when this app stops its stimulus while it plays, the transfer \
                 measurements measuring against the stimulus loopback stop with it; one on \
                 another reference keeps running."
            }
            StimRow::Level => {
                "What a new measurement starts at. Type a level in dBFS, at most the max level \
                 below, then Enter."
            }
        }
    }
}

/// The transfer row's value.
pub fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// The level row's value: `−20.0 dBFS`, and what is used instead while the max level in
/// force (`max`) is below it.
pub fn level_value(level: Dbfs, max: Option<Dbfs>) -> String {
    let set = format::dbfs(level.0);
    match max.filter(|m| level.0 > m.0) {
        Some(m) => format!("{set} (used at the max level {})", format::dbfs(m.0)),
        None => set,
    }
}

/// The level row focused: the level set, then the one being typed.
pub fn level_typing(level: Dbfs, max: Option<Dbfs>, typed: &str) -> String {
    if typed.is_empty() {
        format!("{}   new level: ▏", level_value(level, max))
    } else {
        format!("{}   new level: {typed}▏ dBFS", level_value(level, max))
    }
}

/// A level above the max level, refused.
pub fn above_max(max: Dbfs) -> String {
    format!("above the max level {}", format::dbfs(max.0))
}

/// The level row's Enter with nothing typed.
pub const LEVEL_WANTED: &str = "type a level in dBFS (e.g. -30), then Enter";

/// What a dynamics measurement louder than the max level needs before it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BurstFix {
    /// Made from its form: only the max level can change.
    RaiseMax,
    /// Run from its view: the max level, or the measurement.
    RaiseMaxOrEdit,
}

/// A dynamics measurement whose loudest burst is above the max level, refused.
pub fn burst_above_max(name: &str, top: f64, max: Dbfs, fix: BurstFix) -> String {
    let fix = match fix {
        BurstFix::RaiseMax => "raise the max level before running it",
        BurstFix::RaiseMaxOrEdit => "raise the max level or edit it",
    };
    format!(
        "{name}'s loudest burst {} is above the max level {}: {fix}",
        format::dbfs(top),
        format::dbfs(max.0)
    )
}

/// A level-steps measurement whose highest level is above the max level, refused.
pub fn steps_above_max(name: &str, top: f64, max: Dbfs, fix: BurstFix) -> String {
    let fix = match fix {
        BurstFix::RaiseMax => "raise the max level before running it",
        BurstFix::RaiseMaxOrEdit => "raise the max level or edit it",
    };
    format!(
        "{name}'s highest level {} is above the max level {}: {fix}",
        format::dbfs(top),
        format::dbfs(max.0)
    )
}

/// A sweep measurement whose level is above the max level, refused.
pub fn sweep_above_max(name: &str, level: Dbfs, max: Dbfs) -> String {
    format!(
        "{name}'s level {} is above the max level {}: edit it (palette: edit the selected \
         measurement)",
        format::dbfs(level.0),
        format::dbfs(max.0)
    )
}

/// A run set up whose measurement changed or went before Enter: what Enter would play is
/// no longer what the bar shows, so it is disarmed.
pub fn plan_changed(name: &str) -> String {
    format!("{name} changed: arm it again")
}

/// Outputs marked S in Settings on the open audio I/O: a new measurement plays there.
pub fn default_outputs(names: &str) -> String {
    format!("new measurements play on {names}")
}

/// Inputs marked I in Settings: a new measurement starts on them. `now`: the ones the open
/// audio I/O captures; `later`: the ones it does not.
pub fn default_inputs(now: &str, later: &str) -> String {
    let waits = |l: &str| format!("not captured until the audio I/O opens with it: {l}");
    match (now, later) {
        ("", "") => "no default input: new measurements start on the inputs last used".into(),
        (n, "") => format!("new measurements start on {n}"),
        ("", l) => format!("default input {}", waits(l)),
        (n, l) => format!("new measurements start on {n} · {}", waits(l)),
    }
}

/// Outputs named in a list before the rest are counted, and the most their readers' names
/// take: the line stands beside the Enter button, on one line.
const SOURCES_NAMED: usize = 4;
const READERS_CHARS: usize = 40;

/// What reopening the audio I/O (Enter) changes of the outputs read as sources, zero-based:
/// `starts` become sources, `ends` stop being one, read now by the measurements `readers`.
/// `None` when nothing changes.
pub fn sources_note(starts: &[u16], ends: &[u16], readers: &[&str]) -> Option<String> {
    let outs = |c: &[u16]| {
        // One left over is named: counting it is no shorter.
        if c.len() <= SOURCES_NAMED + 1 {
            return crate::rig::stimulus_outputs(c, &[]);
        }
        let named = crate::rig::stimulus_outputs(&c[..SOURCES_NAMED], &[]);
        format!("{named} and {} more", c.len() - SOURCES_NAMED)
    };
    let one =
        |c: &[u16], one: &'static str, more: &'static str| if c.len() == 1 { one } else { more };
    let mut changes = Vec::new();
    if !starts.is_empty() {
        let verb = one(starts, "becomes a source", "become sources");
        changes.push(format!("{} {verb}", outs(starts)));
    }
    if !ends.is_empty() {
        let verb = one(ends, "stops being a source", "stop being sources");
        let short: Vec<String> = readers
            .iter()
            .map(|r| crate::stim_bar::elide(r, crate::stim_bar::SOURCE_CHARS))
            .collect();
        let short: Vec<&str> = short.iter().map(String::as_str).collect();
        let read = crate::stim_bar::names_within(&short, READERS_CHARS)
            .filter(|_| !readers.is_empty())
            .map(|names| {
                let reads = if readers.len() == 1 { "reads" } else { "read" };
                format!(" ({names} {reads} {})", one(ends, "it", "them"))
            })
            .unwrap_or_default();
        changes.push(format!("{} {verb}{read}", outs(ends)));
    }
    (!changes.is_empty()).then(|| format!("on Enter: {}", changes.join(", ")))
}

/// Stimulus outputs (zero-based) of a device that cannot give its outputs as sources.
pub fn stimulus_only(outputs: &[u16]) -> String {
    format!(
        "{} stimulus only, not a source: inputs and outputs run on separate callbacks",
        crate::rig::stimulus_outputs(outputs, &[])
    )
}

/// The daemon disarmed this app's stimulus by itself: the max level brought below the
/// armed level (`max`), or the lease taken over.
pub fn disarmed_by_daemon(max: Option<Dbfs>) -> String {
    match max {
        Some(m) => format!(
            "the stimulus was disarmed: the max level {} is below its level; Space arms it \
             again",
            format::dbfs(m.0)
        ),
        None => "the stimulus was disarmed by the daemon; Space arms it again".to_owned(),
    }
}

/// A level step that cannot go higher.
pub fn at_max(max: f64) -> String {
    format!("at the max level {}", format::dbfs(max))
}

/// What this app's stop did: `stimulus stopped · TF 1, TF 2 stopped`.
pub fn stopped_with(transfers: &[String]) -> String {
    if transfers.is_empty() {
        "stimulus stopped".to_owned()
    } else {
        format!("stimulus stopped · {} stopped", transfers.join(", "))
    }
}

/// The toast after the max level was changed from Settings: a raise adds how the new room is
/// used, `max level raised to −20.0 dBFS · L sets the stimulus level`.
pub fn max_changed(from: Dbfs, to: Dbfs, stopped: MaxLevelStopped, level_key: &str) -> String {
    let said = max_level_changed(from, to, stopped);
    if to.0 > from.0 {
        format!("{said} · {level_key} sets the stimulus level")
    } else {
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_read_like_their_neighbours() {
        assert_eq!(
            StimRow::ALL.map(StimRow::title),
            ["Stop transfers with the stimulus", "Default level"]
        );
        assert_eq!((on_off(true), on_off(false)), ("on", "off"));
        let max = |m| Some(Dbfs(m));
        assert_eq!(level_value(Dbfs(-20.0), max(-20.0)), "−20.0 dBFS");
        assert_eq!(level_value(Dbfs(-20.0), None), "−20.0 dBFS");
        assert_eq!(
            level_value(Dbfs(-20.0), max(-30.0)),
            "−20.0 dBFS (used at the max level −30.0 dBFS)"
        );
        assert_eq!(
            level_typing(Dbfs(-50.0), None, ""),
            "−50.0 dBFS   new level: ▏"
        );
        assert_eq!(
            level_typing(Dbfs(-20.0), None, "-30"),
            "−20.0 dBFS   new level: -30▏ dBFS"
        );
        assert!(StimRow::StopTransfers.hint().contains("stimulus loopback"));
    }

    #[test]
    fn a_level_above_the_max_says_it() {
        assert_eq!(above_max(Dbfs(-40.0)), "above the max level −40.0 dBFS");
        assert_eq!(at_max(-40.0), "at the max level −40.0 dBFS");
    }

    #[test]
    fn measurements_above_the_max_say_what_to_change() {
        assert_eq!(
            burst_above_max("Dyn", -6.0, Dbfs(-10.0), BurstFix::RaiseMax),
            "Dyn's loudest burst −6.0 dBFS is above the max level −10.0 dBFS: raise the max \
             level before running it"
        );
        assert!(
            burst_above_max("Dyn", -6.0, Dbfs(-10.0), BurstFix::RaiseMaxOrEdit)
                .ends_with(": raise the max level or edit it")
        );
        assert_eq!(
            sweep_above_max("Sweep 1", Dbfs(-6.0), Dbfs(-10.0)),
            "Sweep 1's level −6.0 dBFS is above the max level −10.0 dBFS: edit it (palette: \
             edit the selected measurement)"
        );
    }

    #[test]
    fn the_stop_names_the_transfers_it_stopped() {
        assert_eq!(stopped_with(&[]), "stimulus stopped");
        assert_eq!(
            stopped_with(&["TF 1".into(), "TF 2".into()]),
            "stimulus stopped · TF 1, TF 2 stopped"
        );
    }

    #[test]
    fn a_reopen_says_which_outputs_change_as_sources() {
        assert_eq!(sources_note(&[], &[], &[]), None);
        assert_eq!(
            sources_note(&[0, 1, 5], &[2], &[]).as_deref(),
            Some("on Enter: out 1, 2, 6 become sources, out 3 stops being a source")
        );
        assert_eq!(
            stimulus_only(&[0, 1]),
            "out 1, 2 stimulus only, not a source: inputs and outputs run on separate callbacks"
        );
    }

    #[test]
    fn an_ending_source_names_its_readers_and_long_lists_are_counted() {
        let ends = |ends: &[u16], readers: &[&str]| sources_note(&[], ends, readers);
        assert_eq!(
            ends(&[0], &["TF 1"]).as_deref(),
            Some("on Enter: out 1 stops being a source (TF 1 reads it)")
        );
        assert_eq!(
            ends(&[0, 1], &["TF 1", "Room"]).as_deref(),
            Some("on Enter: out 1, 2 stop being sources (TF 1, Room read them)")
        );
        let long = "Main hang left, balcony front row";
        assert_eq!(
            ends(&[0], &[long, long, "TF 1"]).as_deref(),
            Some(
                "on Enter: out 1 stops being a source (Main hang left, balcony… and 2 more \
                 read it)"
            )
        );
        let all: Vec<u16> = (0..8).collect();
        assert_eq!(
            sources_note(&all, &[], &[]).as_deref(),
            Some("on Enter: out 1, 2, 3, 4 and 4 more become sources")
        );
    }

    #[test]
    fn a_raise_says_how_to_use_it() {
        assert_eq!(
            max_changed(Dbfs(-60.0), Dbfs(-40.0), MaxLevelStopped::Nothing, "L"),
            "max level raised to −40.0 dBFS · L sets the stimulus level"
        );
        assert_eq!(
            max_changed(Dbfs(-40.0), Dbfs(-60.0), MaxLevelStopped::Nothing, "L"),
            "max level lowered to −60.0 dBFS"
        );
    }
}
