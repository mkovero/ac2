//! A run whose measured inputs never carried its stimulus ends "not measured" (the typed
//! reason `NoStimulus` of a level-steps, sweep or dynamics run). The daemon words its
//! detail here, so the CLI, the app's toast and the daemon's log read the same; the wording
//! follows `tf run`'s refusal ("the stimulus does not reach the reference input; not
//! captured").

use crate::format;

/// What a run played and its measured inputs carried none of.
#[derive(Clone, Debug, PartialEq)]
pub enum Stimulus<'a> {
    /// A level-steps run's sine, at the frequencies of the steps played.
    Sine { freqs: &'a [f64], steps: usize },
    /// A sweep: no arrival stood above the input's noise (no cause claimed).
    Sweep,
    /// A dynamics programme: no steady carrier at the pilot.
    Programme,
}

/// A measured input as a run's texts name it: `in Input 2`, another rig's input by its own
/// name (`pupu in 5`).
pub fn input_title(name: &str, remote: bool) -> String {
    if remote {
        name.to_owned()
    } else {
        format!("in {name}")
    }
}

/// `in Input 2 carries no 1000 Hz sine at any of 2 steps: the stimulus does not reach the
/// measured input; not measured`. `inputs` are titles ([`input_title`]).
pub fn text(inputs: &[String], stimulus: &Stimulus<'_>) -> String {
    let several = inputs.len() > 1;
    let who = match inputs {
        [] => "the measured input".to_owned(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    };
    let carry = if several { "carry" } else { "carries" };
    let what = match stimulus {
        Stimulus::Sine { freqs, steps } => {
            let f: Vec<String> = freqs.iter().map(|&f| format::freq_exact(f)).collect();
            let at = match steps {
                1 => "at the one step played".to_owned(),
                n => format!("at any of {n} steps"),
            };
            format!("no {} sine {at}", f.join(" / "))
        }
        // No arrival above the noise says nothing of why: the sweep may reach the input
        // below its noise, so no cause is claimed.
        Stimulus::Sweep => {
            let its = if several { "their" } else { "its" };
            return format!("{who} {carry} no sweep above {its} noise; not measured");
        }
        Stimulus::Programme => "no programme: no steady carrier at the pilot".to_owned(),
    };
    let reach = if several {
        "the measured inputs"
    } else {
        "the measured input"
    };
    format!("{who} {carry} {what}; the stimulus does not reach {reach}; not measured")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_run_says_what_its_input_did_not_carry() {
        let one = [input_title("Input 2", false)];
        assert_eq!(
            text(
                &one,
                &Stimulus::Sine {
                    freqs: &[1000.0],
                    steps: 2
                }
            ),
            "in Input 2 carries no 1000 Hz sine at any of 2 steps; the stimulus does not reach \
             the measured input; not measured"
        );
        assert_eq!(
            text(&[input_title("pupu in 5", true)], &Stimulus::Sweep),
            "pupu in 5 carries no sweep above its noise; not measured"
        );
        assert_eq!(
            text(
                &[
                    input_title("Input 2", false),
                    input_title("pupu in 5", true)
                ],
                &Stimulus::Sweep
            ),
            "in Input 2 and pupu in 5 carry no sweep above their noise; not measured"
        );
        assert_eq!(
            text(&one, &Stimulus::Programme),
            "in Input 2 carries no programme: no steady carrier at the pilot; the stimulus does \
             not reach the measured input; not measured"
        );
        let two = [input_title("Input 2", false), input_title("Input 3", false)];
        assert_eq!(
            text(
                &two,
                &Stimulus::Sine {
                    freqs: &[1000.0, 3000.0],
                    steps: 1
                }
            ),
            "in Input 2 and in Input 3 carry no 1000 Hz / 3000 Hz sine at the one step played; the \
             stimulus does not reach the measured inputs; not measured"
        );
    }
}
