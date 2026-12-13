//! The bin lock as the stimulus bar and `ac2 gen sine` say it: the frequency a sine plays,
//! whether it sits on the bins of the running spectra, and why not where it does not.
//!
//! The daemon resolves the frequency and judges each spectrum's clock (`GenState::played`,
//! `Generator::bin_lock`); nothing here computes a bin.

use ac2_proto::model::{BinLock, LockOff, LockUnknown, Played};
use ac2_proto::units::Hz;

use crate::format;

/// A locked sine with no spectrum running to lock to.
pub const NO_SPECTRUM: &str = "no spectrum running, played as typed";
/// A locked sine while spectra run, each measured with its own sine as typed: none is
/// counted, so none is locked to.
pub const SPECTRA_AS_TYPED: &str = "played as typed · spectra keep their own sine";
/// Its hover.
const SPECTRA_AS_TYPED_TIP: &str = "every running spectrum is measured with its own sine, \
     its bin lock off: none is locked to, so this sine plays as typed";
/// The hover's line when a spectrum's fit left it out of the lock.
const FIT_OFF_TIP: &str = "a fit kept finding the sine beside its bin: the input runs on \
     another clock, or the acoustic path changes length (a draught, a moving mic); that \
     spectrum stays out of the lock until the sine is fired again";
/// The lock turned off: the sine plays at the frequency typed and never moves.
pub const AS_TYPED: &str = "as typed";
/// On a bin of every spectrum the lock holds, each shown to share the output's clock.
pub const ON_BIN: &str = "on bin";
/// The lock on, nothing firing yet: the daemon picks the bin when the sine fires.
pub const LOCK_ON: &str = "bin lock on";
/// The toggle asked for while the stimulus is no sine.
pub const NOT_A_SINE: &str = "the bin lock is a sine's: choose a sine first";
/// The bar item's hover when nothing fires.
pub const LOCK_TIP: &str = "click to turn the bin lock on or off: on, the sine is played on \
     the nearest bin of the running spectra, where no window leaks it into THD+N; off, as \
     typed";

/// A firing sine as the daemon reports it, with the spectra it judged by name.
#[derive(Clone, Debug, PartialEq)]
pub struct Fired<'a> {
    pub played: Played,
    /// Each running spectrum the lock holds, by its measurement's name.
    pub locks: &'a [(String, BinLock)],
    /// The stream's sample rate, for the hover's FFT.
    pub fs: Option<u32>,
    /// A spectrum runs, held by the lock or not: with none held, it tells "no spectrum"
    /// from spectra that keep their own sine as typed.
    pub spectra_running: bool,
}

/// A sine's frequency and lock as shown: the bar's frequency field and lock item, and the
/// hover that says what was typed and which spectra read between bins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockShown {
    /// `1000.49 Hz`: as played while it fires, as typed otherwise.
    pub freq: String,
    /// `on bin`, `on bin? can't tell — no loopback`, `as typed`, …
    pub state: String,
    pub tip: String,
}

impl LockShown {
    /// `1000.49 Hz · on bin`, the bar's reading and the CLI's line.
    pub fn line(&self) -> String {
        format!("{} · {}", self.freq, self.state)
    }
}

/// Why a spectrum is left out of the lock, after `bin lock does not apply: `.
pub fn off_text(why: LockOff) -> &'static str {
    match why {
        LockOff::OtherClock => "input on another clock",
        LockOff::RemoteInput => "input of another rig",
        LockOff::FitOffBin => {
            "fitted frequency kept off the bin (another clock or a moving acoustic path)"
        }
    }
}

/// `bin lock does not apply: input of another rig`.
fn does_not_apply(why: &str) -> String {
    format!("bin lock does not apply: {why}")
}

/// Why it cannot be told, after `on bin? can't tell — `.
pub fn unknown_text(why: LockUnknown) -> &'static str {
    match why {
        LockUnknown::NoLoopback => "no loopback",
        LockUnknown::DriftSpanShort => "drift not judged yet",
    }
}

/// A spectrum left out, in the hover's list: `"Remote mic" (another rig's clock)`.
fn left_out(name: &str, why: LockOff) -> String {
    let why = match why {
        LockOff::OtherClock => "another clock",
        LockOff::RemoteInput => "another rig's clock",
        LockOff::FitOffBin => "fitted off the bin",
    };
    format!("\"{name}\" ({why})")
}

/// The sine typed at `typed` with the lock `on_bin`, as it plays when `fired`.
/// `remote_only`: spectra run and every one is on another rig's input, so stopped the lock
/// already reads as it will once fired (the daemon finds no own-clock spectrum to lock to).
pub fn shown(typed: Hz, on_bin: bool, fired: Option<&Fired<'_>>, remote_only: bool) -> LockShown {
    let typed_text = format::freq_exact(typed.0);
    let Some(f) = fired else {
        let state = match (on_bin, remote_only) {
            (false, _) => AS_TYPED.to_owned(),
            (true, false) => LOCK_ON.to_owned(),
            (true, true) => does_not_apply(off_text(LockOff::RemoteInput)),
        };
        return LockShown {
            freq: typed_text,
            state,
            tip: LOCK_TIP.into(),
        };
    };
    let freq = format::freq_exact(f.played.freq.0);
    if !on_bin {
        return LockShown {
            freq,
            state: AS_TYPED.into(),
            tip: LOCK_TIP.into(),
        };
    }
    let held = f
        .locks
        .iter()
        .filter(|(_, l)| !matches!(l, BinLock::DoesNotApply { .. }));
    let unknown = held.clone().find_map(|(_, l)| match l {
        BinLock::CantTell { why } => Some(*why),
        BinLock::Applies | BinLock::DoesNotApply { .. } => None,
    });
    let on = held.count();
    let out: Vec<String> = f
        .locks
        .iter()
        .filter_map(|(n, l)| match l {
            BinLock::DoesNotApply { why } => Some(left_out(n, *why)),
            BinLock::Applies | BinLock::CantTell { .. } => None,
        })
        .collect();
    let state = match (f.played.bins_of, unknown) {
        _ if f.locks.is_empty() && f.spectra_running => SPECTRA_AS_TYPED.to_owned(),
        _ if f.locks.is_empty() => NO_SPECTRUM.to_owned(),
        (Some(_), None) => ON_BIN.to_owned(),
        (Some(_), Some(why)) => format!("{ON_BIN}? can't tell — {}", unknown_text(why)),
        (None, _) => {
            let why = f.locks.iter().find_map(|(_, l)| match l {
                BinLock::DoesNotApply { why } => Some(*why),
                BinLock::Applies | BinLock::CantTell { .. } => None,
            });
            does_not_apply(why.map_or("no spectrum to lock to", off_text))
        }
    };
    let mut tip = format!("typed {typed_text}");
    if let Some(n) = f.played.bins_of {
        tip += &format!("; nearest bin of the {} FFT", format::fft_len(n));
        if let Some(fs) = f.fs {
            tip += &format!(" at {}", format::freq_edge(f64::from(fs)));
        }
    }
    if f.locks.is_empty() && f.spectra_running {
        tip += "\n";
        tip += SPECTRA_AS_TYPED_TIP;
    }
    if !f.locks.is_empty() {
        tip += &format!(
            "\nbin lock: {on} spectr{} on bins",
            if on == 1 { "um" } else { "a" }
        );
        if !out.is_empty() {
            tip += &format!(
                "; {} read{} between bins",
                out.join(", "),
                if out.len() == 1 { "s" } else { "" }
            );
        }
    }
    if f.locks.iter().any(|(_, l)| {
        *l == BinLock::DoesNotApply {
            why: LockOff::FitOffBin,
        }
    }) {
        tip += "\n";
        tip += FIT_OFF_TIP;
    }
    tip += "\n";
    tip += LOCK_TIP;
    LockShown { freq, state, tip }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fired(hz: f64, bins_of: Option<u32>, locks: &[(String, BinLock)]) -> Fired<'_> {
        Fired {
            played: Played {
                freq: Hz(hz),
                bins_of,
            },
            locks,
            fs: Some(96_000),
            spectra_running: !locks.is_empty(),
        }
    }

    fn named(n: &str, l: BinLock) -> (String, BinLock) {
        (n.to_owned(), l)
    }

    #[test]
    fn every_state_reads_as_the_design_says() {
        let typed = Hz(1000.0);
        let applies = [named("Spectrum", BinLock::Applies)];
        let on = shown(
            typed,
            true,
            Some(&fired(1000.49, Some(65_536), &applies)),
            false,
        );
        assert_eq!(on.line(), "1000.49 Hz · on bin");
        assert!(
            on.tip
                .starts_with("typed 1000 Hz; nearest bin of the 65536 pt FFT at 96 kHz"),
            "{}",
            on.tip
        );
        let cant = [named(
            "Spectrum",
            BinLock::CantTell {
                why: LockUnknown::NoLoopback,
            },
        )];
        assert_eq!(
            shown(
                typed,
                true,
                Some(&fired(1000.49, Some(65_536), &cant)),
                false
            )
            .line(),
            "1000.49 Hz · on bin? can't tell — no loopback"
        );
        let other = [named(
            "Spectrum",
            BinLock::DoesNotApply {
                why: LockOff::OtherClock,
            },
        )];
        assert_eq!(
            shown(typed, true, Some(&fired(1000.0, None, &other)), false).line(),
            "1000 Hz · bin lock does not apply: input on another clock"
        );
        assert_eq!(
            shown(typed, false, Some(&fired(1000.0, None, &[])), false).line(),
            "1000 Hz · as typed"
        );
        assert_eq!(
            shown(typed, true, Some(&fired(1000.0, None, &[])), false).line(),
            "1000 Hz · no spectrum running, played as typed"
        );
        let own = Fired {
            spectra_running: true,
            ..fired(1000.0, None, &[])
        };
        assert_eq!(
            shown(typed, true, Some(&own), false).line(),
            "1000 Hz · played as typed · spectra keep their own sine"
        );
        assert!(
            shown(typed, true, Some(&own), false)
                .tip
                .contains("measured with its own sine"),
        );
        let fit = [named(
            "Spectrum",
            BinLock::DoesNotApply {
                why: LockOff::FitOffBin,
            },
        )];
        let s = shown(typed, true, Some(&fired(1000.0, None, &fit)), false);
        assert_eq!(
            s.line(),
            "1000 Hz · bin lock does not apply: fitted frequency kept off the bin (another \
             clock or a moving acoustic path)"
        );
        assert!(s.tip.contains("until the sine is fired again"), "{}", s.tip);
        assert_eq!(
            shown(typed, true, None, false).line(),
            "1000 Hz · bin lock on"
        );
        assert_eq!(
            shown(typed, false, None, false).line(),
            "1000 Hz · as typed"
        );
        // Stopped with every running spectrum on another rig's input: the lock says what it
        // will say once fired, not `bin lock on`; turned off it is as typed either way.
        assert_eq!(
            shown(typed, true, None, true).line(),
            "1000 Hz · bin lock does not apply: input of another rig"
        );
        assert_eq!(shown(typed, false, None, true).line(), "1000 Hz · as typed");
        let remote = [named(
            "Remote mic",
            BinLock::DoesNotApply {
                why: LockOff::RemoteInput,
            },
        )];
        assert_eq!(
            shown(typed, true, Some(&fired(1000.0, None, &remote)), false).state,
            shown(typed, true, None, true).state,
            "the same sentence firing and stopped"
        );
    }

    #[test]
    fn the_hover_names_the_spectra_left_out() {
        let locks = [
            named("Main", BinLock::Applies),
            named("Sub", BinLock::Applies),
            named(
                "Remote mic",
                BinLock::DoesNotApply {
                    why: LockOff::RemoteInput,
                },
            ),
        ];
        let s = shown(
            Hz(1000.0),
            true,
            Some(&fired(1000.49, Some(65_536), &locks)),
            false,
        );
        assert_eq!(s.state, ON_BIN);
        assert!(
            s.tip.contains(
                "bin lock: 2 spectra on bins; \"Remote mic\" (another rig's clock) reads \
                 between bins"
            ),
            "{}",
            s.tip
        );
    }
}
