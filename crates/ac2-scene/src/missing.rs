//! What a pane says when its own measurement has nothing to draw. A pane never borrows
//! another measurement's curve or reading to fill the space: it names its own and says why
//! it is empty, in the words the IR view uses ([`crate::ir::missing_text`]).

/// Why a pane's own measurement draws nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing<'a> {
    /// Hidden in this app (it keeps measuring); the key shows it.
    Hidden,
    /// Stopped before its first frame arrived; the key starts it.
    Stopped,
    /// Running: its first `what` is on its way, and `after` says when, if it takes long.
    NotYet {
        what: &'static str,
        after: Option<&'static str>,
    },
    /// An SPL meter without a band meter, in the band view.
    NoBandMeter,
    /// A sweep measurement none of whose runs has been played: the key arms one and Enter
    /// (the stimulus's own key in every keymap) fires it.
    NoRun,
    /// A sweep, dynamics or level-steps measurement with nothing to draw yet while a run of it plays.
    RunPlays,
    /// The same once a sweep has played, while its recording is analysed.
    RunAnalysed,
    /// The pane has no measurement of the `kind` its view draws (`transfer`); the key
    /// makes one. It has no name to say.
    NoMeasurement { kind: &'static str },
    /// The pane's content is rig `name`'s, and `shown` (the rig shown) is not paired with
    /// it: a curve crosses rigs only between paired ones. The pane keeps what it holds and
    /// draws it again once `name` is shown or paired; `key` is where the rig shown is chosen.
    NotPaired { shown: &'a str },
}

/// The text for measurement `name`; `key` shows a hidden one, starts a stopped one or
/// makes the one that is missing.
pub fn missing_text(name: &str, why: Missing<'_>, key: &str) -> String {
    match why {
        Missing::Hidden => format!("{name} hidden — {key} shows it"),
        Missing::Stopped => format!("{name} stopped — {key} starts it"),
        Missing::NotYet { what, after: None } => format!("{name}: no {what} yet"),
        Missing::NotYet {
            what,
            after: Some(after),
        } => format!("{name}: no {what} yet: {after}"),
        Missing::NoRun => format!("{name}: no run yet — {key} arms the sweep, Enter fires it"),
        Missing::RunPlays => format!("{name}: its run plays — drawn once it is stored"),
        Missing::RunAnalysed => {
            format!("{name}: its run has played and is analysed — drawn once it is stored")
        }
        Missing::NoBandMeter => format!(
            "{name}: no band meter — turn it on in the SPL / Leq settings (or `ac2 spl bands set`)"
        ),
        Missing::NoMeasurement { kind } => format!("no {kind} measurement — {key} makes one"),
        Missing::NotPaired { shown } => {
            format!("{name} is not paired with {shown} — {key} shows {name}")
        }
    }
}

/// The text of a pane with no measurement of its kind to show (`what`: `spectrum or RTA
/// measurement`); `reach` is how to make one (the key, or where the command is).
pub fn none_text(what: &str, reach: &str) -> String {
    format!("no {what} — {reach} makes one")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_with_no_measurement_says_how_to_make_one() {
        assert_eq!(
            none_text("spectrum or RTA measurement", "N"),
            "no spectrum or RTA measurement — N makes one"
        );
    }

    #[test]
    fn a_pane_names_its_own_measurement() {
        assert_eq!(
            missing_text("FOH SPL", Missing::Hidden, "A"),
            "FOH SPL hidden — A shows it"
        );
        assert_eq!(
            missing_text("FOH SPL", Missing::Stopped, "S"),
            "FOH SPL stopped — S starts it"
        );
        assert_eq!(
            missing_text(
                "FOH SPL",
                Missing::NotYet {
                    what: "SPL frame",
                    after: None
                },
                "S"
            ),
            "FOH SPL: no SPL frame yet"
        );
        assert_eq!(
            missing_text(
                "FOH SPL",
                Missing::NotYet {
                    what: "Leq windows",
                    after: Some("they show once the meter has measured a second")
                },
                "S"
            ),
            "FOH SPL: no Leq windows yet: they show once the meter has measured a second"
        );
        assert_eq!(
            missing_text("Genelec 1 m", Missing::NoRun, "Space"),
            "Genelec 1 m: no run yet — Space arms the sweep, Enter fires it"
        );
        assert_eq!(
            missing_text("Genelec 1 m", Missing::RunPlays, "Space"),
            "Genelec 1 m: its run plays — drawn once it is stored"
        );
        assert_eq!(
            missing_text("Genelec 1 m", Missing::RunAnalysed, "Space"),
            "Genelec 1 m: its run has played and is analysed — drawn once it is stored"
        );
        assert_eq!(
            missing_text("", Missing::NoMeasurement { kind: "transfer" }, "Ctrl+M"),
            "no transfer measurement — Ctrl+M makes one"
        );
    }

    #[test]
    fn a_pane_of_a_rig_not_paired_names_both_rigs() {
        assert_eq!(
            missing_text(
                "pupu",
                Missing::NotPaired { shown: "kiosk" },
                "the rig drop-down"
            ),
            "pupu is not paired with kiosk — the rig drop-down shows pupu"
        );
    }
}
