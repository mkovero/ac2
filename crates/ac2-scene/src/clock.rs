//! A rig's clocks as the Connection page and `ac2 status` say them
//! (`docs/design/multi-rig.md` §4): the capture clock against the clock it was measured
//! against, and the system clock as the OS states it. Nothing is inferred: the OS's bound
//! is said as its bound, never as a "PTP" or "NTP" label, and no figure is shown before a
//! minute of audio.

use ac2_proto::model::{ClockBasis, Clocks, DeviceClock, RtcState, SampleClock, SystemClock};

use crate::format;

/// The capture clock: `+6 ppm against the system clock`, `measuring…`, `no audio open`.
///
/// A figure is said against the system clock only when it was measured against the
/// disciplined clock and the OS says that clock is synchronised; unsynced (or not stated),
/// the system clock follows nothing but the crystal, so the figure is against this
/// computer's own clock, as one measured against the crystal directly is.
pub fn sample_clock_text(c: Option<&DeviceClock>, system: &SystemClock) -> String {
    match c.map(|c| c.rate) {
        None => "no audio open".into(),
        Some(SampleClock::Measuring) => "measuring…".into(),
        Some(SampleClock::Measured { ppm, against, .. }) => {
            let basis = match (against, system) {
                (ClockBasis::SystemClock, SystemClock::Synced { .. }) => "the system clock",
                _ => "this computer's own clock",
            };
            format!("{} ppm against {basis}", format::signed(ppm, 0))
        }
        Some(SampleClock::Synthetic) => "none (a replayed recording)".into(),
    }
}

/// The system clock, after the words *system clock*: `synced, OS bound ±3.0 ms`.
pub fn system_clock_text(s: &SystemClock) -> String {
    match s {
        SystemClock::Synced { maxerror_us } => format!("synced, OS bound {}", bound(*maxerror_us)),
        SystemClock::Unsynced { maxerror_us } => {
            format!("unsynced, OS bound {}", bound(*maxerror_us))
        }
        SystemClock::NotStated => "not stated by the OS".into(),
    }
}

/// The Connection page's line:
/// `clock: +6 ppm against the system clock · system clock synced, OS bound ±3.0 ms`.
pub fn clock_line(c: &Clocks) -> String {
    format!(
        "clock: {} · system clock {}",
        sample_clock_text(c.capture.as_ref(), &c.system),
        system_clock_text(&c.system)
    )
}

/// The line with the rig named, for a page listing more than one rig.
pub fn rig_clock_line(rig: &str, c: &Clocks) -> String {
    format!("{rig} · {}", clock_line(c))
}

/// `ac2 status`'s two lines, under the session's clock.
pub fn status_lines(c: &Clocks) -> [String; 2] {
    let text = sample_clock_text(c.capture.as_ref(), &c.system);
    let sample = match c.capture.as_ref().map(|c| c.rate) {
        Some(SampleClock::Measured { .. }) => format!("{text} (last minute)"),
        _ => text,
    };
    [
        format!("sample clock {sample}"),
        format!("system clock {}", system_clock_text(&c.system)),
    ]
}

/// `ac2 status`'s short line: `+1 ppm vs system clock · system clock synced ±2.5 ms`.
pub fn status_short(c: &Clocks) -> String {
    let sample = match c.capture.as_ref().map(|c| c.rate) {
        None => "no audio open".to_owned(),
        Some(SampleClock::Measuring) => "sample clock measuring…".to_owned(),
        Some(SampleClock::Measured { ppm, against, .. }) => {
            let basis = match (against, &c.system) {
                (ClockBasis::SystemClock, SystemClock::Synced { .. }) => "system clock",
                _ => "this computer's clock",
            };
            format!("{} ppm vs {basis}", format::signed(ppm, 0))
        }
        Some(SampleClock::Synthetic) => "no sample clock (a replay)".to_owned(),
    };
    let system = match c.system {
        SystemClock::Synced { maxerror_us } => format!("synced {}", bound(maxerror_us)),
        SystemClock::Unsynced { maxerror_us } => format!("unsynced {}", bound(maxerror_us)),
        SystemClock::NotStated => "not stated".to_owned(),
    };
    format!("{sample} · system clock {system}")
}

/// What the rig's wall clock is trusted as, and what a power cut does to the Leq windows:
/// `RTC (clock not synced) · Leq windows carry across a power cut unless synced first`. A
/// daemon restart within one boot always carries them (the boot clock spans it), so the
/// line speaks of the cut, after which the windows carry only when the time before and
/// after rests on one base: both synchronised, or the RTC vouching before the cut and the
/// next boot starting on the RTC's time alone. A synchronised clock carries them across a
/// cut either way only with the RTC agreeing; an RTC-trusted one only into a boot that is
/// not synchronised before the meter starts (a boot synchronised first may have had its
/// RTC rewritten). The RTC's state is said as read, never guessed at.
pub fn trust_line(c: &Clocks) -> String {
    const CARRY: &str = "Leq windows carry across a power cut";
    const OVER: &str = "Leq windows start over after a power cut";
    const OVER_UNSYNCED: &str = "Leq windows start over after a cut unless synced first";
    // The cases of `ClockTrust::of`: not stated or synced is `Synced`, unsynced with the RTC
    // agreeing `Rtc`, the rest `Unknown`.
    match (c.system, c.rtc) {
        (SystemClock::NotStated, _) => format!("system clock (OS states nothing) · {CARRY}"),
        (SystemClock::Synced { .. }, rtc) => match rtc {
            RtcState::Valid => format!("synced clock, RTC agrees · {CARRY}"),
            RtcState::Absent => format!("synced clock, no RTC · {OVER_UNSYNCED}"),
            RtcState::Invalid => format!("synced clock, RTC time invalid · {OVER_UNSYNCED}"),
            RtcState::Disagrees { by_s } => format!(
                "synced clock, RTC off by {} s · {OVER_UNSYNCED}",
                by_s.unsigned_abs()
            ),
            RtcState::NotRead => format!("synced clock, RTC not read · {OVER_UNSYNCED}"),
        },
        (SystemClock::Unsynced { .. }, RtcState::Valid) => {
            format!("RTC (clock not synced) · {CARRY} unless synced first")
        }
        (SystemClock::Unsynced { .. }, RtcState::Absent) => {
            format!("clock not trusted: no RTC, not synced · {OVER}")
        }
        (SystemClock::Unsynced { .. }, RtcState::Invalid) => {
            format!("clock not trusted: RTC time invalid · {OVER}")
        }
        (SystemClock::Unsynced { .. }, RtcState::Disagrees { by_s }) => format!(
            "RTC and system clock disagree by {} s · {OVER}",
            by_s.unsigned_abs()
        ),
        (SystemClock::Unsynced { .. }, RtcState::NotRead) => {
            format!("clock not trusted: not synced · {OVER}")
        }
    }
}

/// The hover of [`trust_line`] in the app.
pub const TRUST_TIP: &str = "What the meters' wall times rest on: synced clock, RTC, or nothing";

/// [`trust_line`] with the rig named, for a page listing more than one rig.
pub fn rig_trust_line(rig: &str, c: &Clocks) -> String {
    format!("{rig} · {}", trust_line(c))
}

/// The OS's error bound, µs, as `±3.0 ms`: microseconds under 0.1 ms, seconds from 1 s.
fn bound(us: u32) -> String {
    match us {
        0..100 => format!("±{us} µs"),
        100..1_000_000 => format!("±{} ms", format::fixed(f64::from(us) / 1e3, 1)),
        _ => format!("±{} s", format::fixed(f64::from(us) / 1e6, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ac2_proto::model::DeviceId;
    use ac2_proto::units::Seconds;

    fn clocks(rate: Option<SampleClock>, system: SystemClock) -> Clocks {
        Clocks {
            system,
            rtc: ac2_proto::model::RtcState::NotRead,
            capture: rate.map(|rate| DeviceClock {
                device: DeviceId("system".into()),
                rate,
            }),
            stamp_map: None,
        }
    }

    fn measured(ppm: f64) -> Option<SampleClock> {
        Some(SampleClock::Measured {
            ppm,
            span: Seconds(59.9),
            against: ClockBasis::SystemClock,
        })
    }

    fn on_crystal(ppm: f64) -> Option<SampleClock> {
        Some(SampleClock::Measured {
            ppm,
            span: Seconds(59.9),
            against: ClockBasis::HostCrystal,
        })
    }

    #[test]
    fn each_status_reads_as_stated() {
        let synced = SystemClock::Synced { maxerror_us: 3027 };
        assert_eq!(
            clock_line(&clocks(measured(6.3), synced)),
            "clock: +6 ppm against the system clock · system clock synced, OS bound ±3.0 ms"
        );
        assert_eq!(
            clock_line(&clocks(
                measured(-8.25),
                SystemClock::Synced { maxerror_us: 504 }
            )),
            "clock: −8 ppm against the system clock · system clock synced, OS bound ±0.5 ms"
        );
        assert_eq!(
            clock_line(&clocks(
                Some(SampleClock::Measuring),
                SystemClock::Unsynced {
                    maxerror_us: 16_000_000
                }
            )),
            "clock: measuring… · system clock unsynced, OS bound ±16.0 s"
        );
        assert_eq!(
            clock_line(&clocks(None, SystemClock::NotStated)),
            "clock: no audio open · system clock not stated by the OS"
        );
        assert_eq!(
            clock_line(&clocks(
                Some(SampleClock::Synthetic),
                SystemClock::Synced { maxerror_us: 40 }
            )),
            "clock: none (a replayed recording) · system clock synced, OS bound ±40 µs"
        );
        assert_eq!(
            rig_clock_line("pupu", &clocks(measured(0.2), synced)),
            "pupu · clock: 0 ppm against the system clock · system clock synced, OS bound ±3.0 ms"
        );
    }

    /// Measured against the crystal, or against a system clock the OS says follows
    /// nothing: never said as the system clock's.
    #[test]
    fn a_figure_off_a_synced_clock_is_against_the_computers_own() {
        assert_eq!(
            clock_line(&clocks(on_crystal(8.2), SystemClock::NotStated)),
            "clock: +8 ppm against this computer's own clock · system clock not stated by the OS"
        );
        assert_eq!(
            clock_line(&clocks(
                on_crystal(8.2),
                SystemClock::Synced { maxerror_us: 504 }
            )),
            "clock: +8 ppm against this computer's own clock · system clock synced, OS bound ±0.5 ms"
        );
        let unsynced = clocks(
            measured(5.6),
            SystemClock::Unsynced {
                maxerror_us: 16_000_000,
            },
        );
        assert_eq!(
            status_lines(&unsynced),
            [
                "sample clock +6 ppm against this computer's own clock (last minute)".to_string(),
                "system clock unsynced, OS bound ±16.0 s".to_string(),
            ]
        );
    }

    #[test]
    fn status_says_what_the_figure_is_against() {
        let c = clocks(measured(6.0), SystemClock::Synced { maxerror_us: 3027 });
        assert_eq!(
            status_lines(&c),
            [
                "sample clock +6 ppm against the system clock (last minute)".to_string(),
                "system clock synced, OS bound ±3.0 ms".to_string(),
            ]
        );
        let c = clocks(Some(SampleClock::Measuring), SystemClock::NotStated);
        assert_eq!(status_lines(&c)[0], "sample clock measuring…");
        assert_eq!(
            status_short(&c),
            "sample clock measuring… · system clock not stated"
        );
        let c = clocks(measured(6.0), SystemClock::Synced { maxerror_us: 3027 });
        assert_eq!(
            status_short(&c),
            "+6 ppm vs system clock · system clock synced ±3.0 ms"
        );
    }

    /// One line per state, for every system clock status against every RTC state: what the
    /// time rests on, and whether the windows carry across a power cut. They carry exactly
    /// where the time before the cut and the next boot's rest on one base: a synced one the
    /// RTC agrees with, a desktop's, or an RTC-trusted clock into a boot not synced first.
    /// Every line fits a status column: at most 90 characters.
    #[test]
    fn the_trust_line_says_what_the_time_rests_on_and_what_a_power_cut_does() {
        let unsynced = SystemClock::Unsynced {
            maxerror_us: 16_000_000,
        };
        let synced = SystemClock::Synced { maxerror_us: 3027 };
        let off = RtcState::Disagrees { by_s: -1800 };
        let carry = "Leq windows carry across a power cut";
        let over = "Leq windows start over after a power cut";
        let unless = "Leq windows start over after a cut unless synced first";
        let s = "synced clock";
        let os = "system clock (OS states nothing)";
        let cases = [
            (
                synced,
                RtcState::Valid,
                format!("{s}, RTC agrees · {carry}"),
            ),
            (synced, RtcState::Absent, format!("{s}, no RTC · {unless}")),
            (
                synced,
                RtcState::Invalid,
                format!("{s}, RTC time invalid · {unless}"),
            ),
            (synced, off, format!("{s}, RTC off by 1800 s · {unless}")),
            (
                synced,
                RtcState::NotRead,
                format!("{s}, RTC not read · {unless}"),
            ),
            (
                unsynced,
                RtcState::Valid,
                format!("RTC (clock not synced) · {carry} unless synced first"),
            ),
            (
                unsynced,
                RtcState::Absent,
                format!("clock not trusted: no RTC, not synced · {over}"),
            ),
            (
                unsynced,
                RtcState::Invalid,
                format!("clock not trusted: RTC time invalid · {over}"),
            ),
            (
                unsynced,
                off,
                format!("RTC and system clock disagree by 1800 s · {over}"),
            ),
            (
                unsynced,
                RtcState::NotRead,
                format!("clock not trusted: not synced · {over}"),
            ),
            (
                SystemClock::NotStated,
                RtcState::NotRead,
                format!("{os} · {carry}"),
            ),
            (
                SystemClock::NotStated,
                RtcState::Valid,
                format!("{os} · {carry}"),
            ),
            (
                SystemClock::NotStated,
                RtcState::Absent,
                format!("{os} · {carry}"),
            ),
            (
                SystemClock::NotStated,
                RtcState::Invalid,
                format!("{os} · {carry}"),
            ),
            (SystemClock::NotStated, off, format!("{os} · {carry}")),
        ];
        for (system, rtc, want) in &cases {
            let c = Clocks {
                rtc: *rtc,
                ..clocks(None, *system)
            };
            assert_eq!(trust_line(&c), *want, "{system:?} {rtc:?}");
            assert!(want.chars().count() <= 90, "{want}");
            // Untrusted only where the daemon's trust is `Unknown`.
            let untrusted = c.trust() == ac2_proto::model::ClockTrust::Unknown;
            assert_eq!(
                want.contains("not trusted") || want.contains("disagree"),
                untrusted
            );
        }
        let c = Clocks {
            rtc: RtcState::Valid,
            ..clocks(None, unsynced)
        };
        assert_eq!(
            rig_trust_line("meter", &c),
            "meter · RTC (clock not synced) · Leq windows carry across a power cut unless synced first"
        );
    }

    #[test]
    fn the_trust_tip_is_one_short_line() {
        assert!(TRUST_TIP.chars().count() <= 80, "{}", TRUST_TIP.len());
        assert!(!TRUST_TIP.contains('\n'));
    }
}
