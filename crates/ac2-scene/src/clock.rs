//! A rig's clocks as the Connection page and `ac2 status` say them
//! (`docs/design/multi-rig.md` §4): the capture clock against the clock it was measured
//! against, and the system clock as the OS states it. Nothing is inferred: the OS's bound
//! is said as its bound, never as a "PTP" or "NTP" label, and no figure is shown before a
//! minute of audio.

use ac2_proto::model::{
    ClockBasis, Clocks, DeviceClock, MAX_CORRECTED_ERROR_US, NotCorrectedWhy, RtcState,
    SampleClock, StampMove, StampMoveKind, StampSpread, StampWatch, StampWatchState, SystemClock,
    TimeCorrection,
};

use crate::format;

/// The capture clock: `+6 ppm against the system clock`, `measuring…`, `no audio open`.
///
/// A figure is said against the system clock only when it was measured against the
/// disciplined clock and the OS says that time is corrected
/// ([`SystemClock::correction`]); otherwise the system clock follows nothing but the crystal, so the figure is against this
/// computer's own clock, as one measured against the crystal directly is.
pub fn sample_clock_text(c: Option<&DeviceClock>, system: &SystemClock) -> String {
    match c.map(|c| c.rate) {
        None => "no audio open".into(),
        Some(SampleClock::Measuring) => "measuring…".into(),
        Some(SampleClock::Measured { ppm, against, .. }) => {
            let basis = match (against, system) {
                (ClockBasis::SystemClock, s) if s.correction() == TimeCorrection::Corrected => {
                    "the system clock"
                }
                _ => "this computer's own clock",
            };
            format!("{} ppm against {basis}", format::signed(ppm, 0))
        }
        Some(SampleClock::Synthetic) => "none (a replayed recording)".into(),
    }
}

/// A system time as the one judgement ([`SystemClock::correction`]) has it, the reason
/// carried when it is not corrected, so no reader has a "not corrected, no reason" case to
/// word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimeState {
    Corrected,
    NotCorrected(NotCorrectedWhy),
    /// The OS states nothing.
    NotStated,
}

impl TimeState {
    /// `s` judged. [`SystemClock::not_corrected_why`] names a reason for exactly the times
    /// [`SystemClock::correction`] calls not corrected (the flag, or the stated error past
    /// the bound), so the reason stands for the judgement.
    pub fn of(s: &SystemClock) -> Self {
        match (s.not_corrected_why(), s) {
            (Some(why), _) => Self::NotCorrected(why),
            (None, SystemClock::NotStated) => Self::NotStated,
            (None, SystemClock::Synced { .. } | SystemClock::Unsynced { .. }) => Self::Corrected,
        }
    }
}

/// Why a system time is not corrected, as the OS states it, in the words every place says
/// it with: `unsynchronised` (the kernel's flag), `stated ±1.6 s > 1.5 s` (its stated error
/// past the bound). Short, as a hover names a long rig before it.
pub fn not_corrected_text(why: NotCorrectedWhy) -> String {
    match why {
        NotCorrectedWhy::Unsynchronised => "unsynchronised".to_owned(),
        NotCorrectedWhy::StatedError { error } => format!(
            "stated ±{} s > {} s",
            format::fixed(error.0, 1),
            format::fixed(f64::from(MAX_CORRECTED_ERROR_US) * 1e-6, 1)
        ),
    }
}

/// A rig's system time not corrected, as a reason (a hover, why the clocks cannot be
/// told), short enough beside a long rig name: `pupu's system time unsynchronised`,
/// `pupu's system time stated ±1.6 s > 1.5 s`.
pub fn not_corrected_reason(name: &str, why: NotCorrectedWhy) -> String {
    format!("{name}'s system time {}", not_corrected_text(why))
}

/// A rig's OS stating nothing of its system time, as a reason beside
/// [`not_corrected_reason`]: `pupu's system time not stated by its OS`.
pub fn not_stated_reason(name: &str) -> String {
    format!("{name}'s system time not stated by its OS")
}

/// The system time, after the words *system time*: `corrected, OS bound ±3.0 ms`,
/// `not corrected (unsynchronised), OS bound ±16.0 s`, `not corrected (stated ±1.6 s >
/// 1.5 s)` (the stated error is the bound), `not stated by this OS`.
pub fn system_clock_text(s: &SystemClock) -> String {
    match (TimeState::of(s), s) {
        (TimeState::NotStated, _) | (_, SystemClock::NotStated) => "not stated by this OS".into(),
        (TimeState::NotCorrected(why @ NotCorrectedWhy::StatedError { .. }), _) => {
            format!("not corrected ({})", not_corrected_text(why))
        }
        (
            TimeState::NotCorrected(why),
            SystemClock::Synced { maxerror_us } | SystemClock::Unsynced { maxerror_us },
        ) => format!(
            "not corrected ({}), OS bound {}",
            not_corrected_text(why),
            bound(*maxerror_us)
        ),
        (
            TimeState::Corrected,
            SystemClock::Synced { maxerror_us } | SystemClock::Unsynced { maxerror_us },
        ) => format!("corrected, OS bound {}", bound(*maxerror_us)),
    }
}

/// The Connection page's line:
/// `clock: +6 ppm against the system clock · system time corrected, OS bound ±3.0 ms`.
pub fn clock_line(c: &Clocks) -> String {
    format!(
        "clock: {} · system time {}",
        sample_clock_text(c.capture.as_ref(), &c.system),
        system_clock_text(&c.system)
    )
}

/// The line with the rig named, for a page listing more than one rig.
pub fn rig_clock_line(rig: &str, c: &Clocks) -> String {
    format!("{rig} · {}", clock_line(c))
}

/// The open stream's capture stamps watched against its frame count, under the clock line
/// of the Connection page and `ac2 status -v`: *capture stamps: scatter ±38 µs ·
/// moves told beyond ±250 µs · 1 move since the stream opened, the last at sample 3456000:
/// −1.33 ms and stayed (the capture path's delay fell)*. `None` while no watched stream is
/// open.
pub fn stamp_line(c: &Clocks) -> Option<String> {
    c.stamp_watch.as_ref().map(stamp_watch_text)
}

/// [`stamp_line`] with the rig named, for a page listing more than one rig.
pub fn rig_stamp_line(rig: &str, c: &Clocks) -> Option<String> {
    stamp_line(c).map(|l| format!("{rig} · {l}"))
}

fn stamp_watch_text(w: &StampWatch) -> String {
    use crate::standing::{spread_text, stamp_time};
    let mut parts = vec![spread_text("", w.spread)];
    parts.push(match (w.state, w.spread) {
        // The bound is figured from the spread taken, not measured, for the stream's first
        // hour: it moves as the spread is measured.
        (StampWatchState::Watching, StampSpread::NotMeasured { .. }) => format!(
            "moves told beyond ±{} for now, from the scatter taken",
            stamp_time(w.break_bound.0)
        ),
        (StampWatchState::Watching, _) => {
            format!("moves told beyond ±{}", stamp_time(w.break_bound.0))
        }
        // No line yet to tell a move against: the stamps move with no frame lost.
        (StampWatchState::Settling, _) => "settling, moves not told yet".to_owned(),
        (StampWatchState::TooOften { unflagged }, _) => format!(
            "moving too often to be watched: {} not flagged as breaks, flagged again after an \
             hour without one or when the stream reopens",
            moves(unflagged)
        ),
    });
    // While settling with none declared, a count of none would read as watched and quiet.
    if w.moves > 0 || w.state != StampWatchState::Settling {
        let count = match w.moves {
            0 => "no moves since the stream opened".to_owned(),
            n => format!("{} since the stream opened", moves(n)),
        };
        parts.push(match w.last_move {
            Some(m) => format!("{count}, the last {}", move_text(m)),
            None => count,
        });
    }
    format!("capture stamps: {}", parts.join(" · "))
}

/// *1 move*, *4 moves*.
fn moves(n: u32) -> String {
    format!("{n} {}", if n == 1 { "move" } else { "moves" })
}

/// A declared move in the daemon's log words: *at sample 3456000: about +1.25 ms and stayed
/// (frames lost, or the capture path's delay rose)*. Stamps earlier against the count
/// cannot be frames lost, which cannot be un-lost: only the capture path's delay falling.
/// A size that rounds to nothing has neither sign nor cause.
fn move_text(m: StampMove) -> String {
    let what = match m.kind {
        StampMoveKind::Stayed { size, approximate } => {
            let about = if approximate { "about " } else { "" };
            let ms = size.0 * 1e3;
            if format::fixed(ms.abs(), 2) == format::fixed(0.0, 2) {
                format!("{about}0.00 ms and stayed")
            } else {
                let cause = if ms > 0.0 {
                    "frames lost, or the capture path's delay rose"
                } else {
                    "the capture path's delay fell"
                };
                format!("{about}{} ms and stayed ({cause})", format::signed(ms, 2))
            }
        }
        StampMoveKind::RanAway { ppm } => format!(
            "ran away from the frame count, {} ppm against the line before",
            format::signed(ppm, 0)
        ),
    };
    format!("at sample {}: {what}", m.told_at.0)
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
        format!("system time {}", system_clock_text(&c.system)),
    ]
}

/// `ac2 status`'s short line: `+1 ppm vs system clock · system time corrected ±2.5 ms`.
pub fn status_short(c: &Clocks) -> String {
    let sample = match c.capture.as_ref().map(|c| c.rate) {
        None => "no audio open".to_owned(),
        Some(SampleClock::Measuring) => "sample clock measuring…".to_owned(),
        Some(SampleClock::Measured { ppm, against, .. }) => {
            let basis = match (against, &c.system) {
                (ClockBasis::SystemClock, s) if s.correction() == TimeCorrection::Corrected => {
                    "system clock"
                }
                _ => "this computer's clock",
            };
            format!("{} ppm vs {basis}", format::signed(ppm, 0))
        }
        Some(SampleClock::Synthetic) => "no sample clock (a replay)".to_owned(),
    };
    let system = match (TimeState::of(&c.system), c.system) {
        (TimeState::NotStated, _) | (_, SystemClock::NotStated) => "not stated".to_owned(),
        (
            TimeState::Corrected,
            SystemClock::Synced { maxerror_us } | SystemClock::Unsynced { maxerror_us },
        ) => format!("corrected {}", bound(maxerror_us)),
        (TimeState::NotCorrected(why @ NotCorrectedWhy::StatedError { .. }), _) => {
            format!("not corrected ({})", not_corrected_text(why))
        }
        (
            TimeState::NotCorrected(why),
            SystemClock::Synced { maxerror_us } | SystemClock::Unsynced { maxerror_us },
        ) => format!(
            "not corrected ({}) {}",
            not_corrected_text(why),
            bound(maxerror_us)
        ),
    };
    format!("{sample} · system time {system}")
}

/// What the rig's wall clock is trusted as, and what a power cut does to the Leq windows:
/// `RTC (not corrected) · Leq windows carry across a power cut unless corrected first`. A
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
    // Short enough that every line fits a status column beside the longest RTC state.
    const OVER_UNCORRECTED: &str = "Leq windows start over after a cut unless corrected first";
    // The cases of `ClockTrust::of`: not stated or corrected is `Synced`, not corrected with
    // the RTC agreeing `Rtc`, the rest `Unknown`.
    match (c.system.correction(), c.rtc) {
        (TimeCorrection::NotStated, _) => {
            format!("system time not stated by this OS · {CARRY}")
        }
        (TimeCorrection::Corrected, rtc) => match rtc {
            RtcState::Valid => format!("system time corrected, board clock agrees · {CARRY}"),
            RtcState::Absent => format!("corrected, no RTC · {OVER_UNCORRECTED}"),
            RtcState::Invalid => format!("corrected, RTC time invalid · {OVER_UNCORRECTED}"),
            RtcState::Disagrees { by_s } => format!(
                "corrected, RTC off by {} s · {OVER_UNCORRECTED}",
                by_s.unsigned_abs()
            ),
            RtcState::NotRead => format!("corrected, RTC not read · {OVER_UNCORRECTED}"),
        },
        (TimeCorrection::NotCorrected, RtcState::Valid) => {
            format!("RTC (not corrected) · {CARRY} unless corrected first")
        }
        (TimeCorrection::NotCorrected, RtcState::Absent) => {
            format!("time not trusted: no RTC, not corrected · {OVER}")
        }
        (TimeCorrection::NotCorrected, RtcState::Invalid) => {
            format!("time not trusted: RTC time invalid · {OVER}")
        }
        (TimeCorrection::NotCorrected, RtcState::Disagrees { by_s }) => format!(
            "RTC and system time disagree by {} s · {OVER}",
            by_s.unsigned_abs()
        ),
        (TimeCorrection::NotCorrected, RtcState::NotRead) => {
            format!("time not trusted: not corrected · {OVER}")
        }
    }
}

/// The hover of [`trust_line`] in the app.
pub const TRUST_TIP: &str = "What the meters' wall times rest on: corrected time, RTC, or nothing";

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
            stamp_watch: None,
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
            "clock: +6 ppm against the system clock · system time corrected, OS bound ±3.0 ms"
        );
        assert_eq!(
            clock_line(&clocks(
                measured(-8.25),
                SystemClock::Synced { maxerror_us: 504 }
            )),
            "clock: −8 ppm against the system clock · system time corrected, OS bound ±0.5 ms"
        );
        assert_eq!(
            clock_line(&clocks(
                Some(SampleClock::Measuring),
                SystemClock::Unsynced {
                    maxerror_us: 16_000_000
                }
            )),
            "clock: measuring… · system time not corrected (unsynchronised), OS bound ±16.0 s"
        );
        assert_eq!(
            clock_line(&clocks(None, SystemClock::NotStated)),
            "clock: no audio open · system time not stated by this OS"
        );
        assert_eq!(
            clock_line(&clocks(
                Some(SampleClock::Synthetic),
                SystemClock::Synced { maxerror_us: 40 }
            )),
            "clock: none (a replayed recording) · system time corrected, OS bound ±40 µs"
        );
        assert_eq!(
            rig_clock_line("pupu", &clocks(measured(0.2), synced)),
            "pupu · clock: 0 ppm against the system clock · system time corrected, OS bound ±3.0 ms"
        );
    }

    /// Measured against the crystal, or against a system clock the OS says follows
    /// nothing: never said as the system clock's.
    #[test]
    fn a_figure_off_a_synced_clock_is_against_the_computers_own() {
        assert_eq!(
            clock_line(&clocks(on_crystal(8.2), SystemClock::NotStated)),
            "clock: +8 ppm against this computer's own clock · system time not stated by this OS"
        );
        assert_eq!(
            clock_line(&clocks(
                on_crystal(8.2),
                SystemClock::Synced { maxerror_us: 504 }
            )),
            "clock: +8 ppm against this computer's own clock · system time corrected, OS bound ±0.5 ms"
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
                "system time not corrected (unsynchronised), OS bound ±16.0 s".to_string(),
            ]
        );
        let stale = clocks(
            measured(5.6),
            SystemClock::Synced {
                maxerror_us: 1_500_001,
            },
        );
        assert_eq!(
            status_lines(&stale)[1],
            "system time not corrected (stated ±1.6 s > 1.5 s)"
        );
        assert!(
            status_short(&stale).ends_with("system time not corrected (stated ±1.6 s > 1.5 s)"),
            "{}",
            status_short(&stale)
        );
        assert!(
            status_short(&unsynced).ends_with("system time not corrected (unsynchronised) ±16.0 s"),
            "{}",
            status_short(&unsynced)
        );
    }

    #[test]
    fn status_says_what_the_figure_is_against() {
        let c = clocks(measured(6.0), SystemClock::Synced { maxerror_us: 3027 });
        assert_eq!(
            status_lines(&c),
            [
                "sample clock +6 ppm against the system clock (last minute)".to_string(),
                "system time corrected, OS bound ±3.0 ms".to_string(),
            ]
        );
        let c = clocks(Some(SampleClock::Measuring), SystemClock::NotStated);
        assert_eq!(status_lines(&c)[0], "sample clock measuring…");
        assert_eq!(
            status_short(&c),
            "sample clock measuring… · system time not stated"
        );
        let c = clocks(measured(6.0), SystemClock::Synced { maxerror_us: 3027 });
        assert_eq!(
            status_short(&c),
            "+6 ppm vs system clock · system time corrected ±3.0 ms"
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
        let unless = "Leq windows start over after a cut unless corrected first";
        let s = "corrected";
        let os = "system time not stated by this OS";
        let cases = [
            (
                synced,
                RtcState::Valid,
                format!("system time {s}, board clock agrees · {carry}"),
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
                format!("RTC (not corrected) · {carry} unless corrected first"),
            ),
            (
                unsynced,
                RtcState::Absent,
                format!("time not trusted: no RTC, not corrected · {over}"),
            ),
            (
                unsynced,
                RtcState::Invalid,
                format!("time not trusted: RTC time invalid · {over}"),
            ),
            (
                unsynced,
                off,
                format!("RTC and system time disagree by 1800 s · {over}"),
            ),
            (
                unsynced,
                RtcState::NotRead,
                format!("time not trusted: not corrected · {over}"),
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
            "meter · RTC (not corrected) · Leq windows carry across a power cut unless corrected first"
        );
    }

    #[test]
    fn the_trust_tip_is_one_short_line() {
        assert!(TRUST_TIP.chars().count() <= 80, "{}", TRUST_TIP.len());
        assert!(!TRUST_TIP.contains('\n'));
    }

    /// The stamp watch in each of its states, the spread in each of its: a spread not yet
    /// measured and one held at the ceiling say so, and a bound figured from a spread not
    /// measured reads as provisional; a move says its size, sign and cause, one that rounds
    /// to nothing neither.
    #[test]
    fn the_stamp_watch_reads_in_each_state() {
        use ac2_proto::units::SampleIndex;
        let watch = |spread, state, moves, last_move| Clocks {
            stamp_watch: Some(StampWatch {
                spread,
                break_bound: Seconds(250e-6),
                state,
                moves,
                last_move,
            }),
            ..clocks(None, SystemClock::NotStated)
        };
        let measured = StampSpread::Measured {
            spread: Seconds(38e-6),
        };
        let taken = StampSpread::NotMeasured {
            taken: Seconds(100e-6),
        };
        let stayed = |size: f64, approximate| {
            Some(StampMove {
                told_at: SampleIndex(3_456_000),
                kind: StampMoveKind::Stayed {
                    size: Seconds(size),
                    approximate,
                },
            })
        };
        let cases = [
            (
                watch(taken, StampWatchState::Settling, 0, None),
                "capture stamps: scatter not measured yet, taken as ±100 µs · settling, moves not \
                 told yet",
            ),
            (
                watch(measured, StampWatchState::Watching, 0, None),
                "capture stamps: scatter ±38 µs · moves told beyond ±250 µs · no moves since the \
                 stream opened",
            ),
            (
                watch(taken, StampWatchState::Watching, 0, None),
                "capture stamps: scatter not measured yet, taken as ±100 µs · moves told beyond \
                 ±250 µs for now, from the scatter taken · no moves since the stream opened",
            ),
            (
                watch(
                    measured,
                    StampWatchState::Watching,
                    1,
                    stayed(-1.333e-3, false),
                ),
                "capture stamps: scatter ±38 µs · moves told beyond ±250 µs · 1 move since the \
                 stream opened, the last at sample 3456000: −1.33 ms and stayed (the capture \
                 path's delay fell)",
            ),
            (
                watch(
                    measured,
                    StampWatchState::Watching,
                    2,
                    stayed(1.25e-3, true),
                ),
                "capture stamps: scatter ±38 µs · moves told beyond ±250 µs · 2 moves since the \
                 stream opened, the last at sample 3456000: about +1.25 ms and stayed (frames \
                 lost, or the capture path's delay rose)",
            ),
            (
                watch(measured, StampWatchState::Watching, 1, stayed(0.0, false)),
                "capture stamps: scatter ±38 µs · moves told beyond ±250 µs · 1 move since the \
                 stream opened, the last at sample 3456000: 0.00 ms and stayed",
            ),
            // Settling again after a break the backend flagged: the moves before still count.
            (
                watch(measured, StampWatchState::Settling, 3, stayed(2e-3, false)),
                "capture stamps: scatter ±38 µs · settling, moves not told yet · 3 moves since \
                 the stream opened, the last at sample 3456000: +2.00 ms and stayed (frames \
                 lost, or the capture path's delay rose)",
            ),
            (
                watch(
                    StampSpread::AtCeiling {
                        held: Seconds(500e-6),
                        scatter: Seconds(1.8e-3),
                    },
                    StampWatchState::TooOften { unflagged: 4 },
                    9,
                    Some(StampMove {
                        told_at: SampleIndex(96_000),
                        kind: StampMoveKind::RanAway { ppm: 35.4 },
                    }),
                ),
                "capture stamps: scatter ±1800 µs, past the ceiling: taken as ±500 µs · moving \
                 too often to be watched: 4 moves not flagged as breaks, flagged again after an \
                 hour without one or when the stream reopens · 9 moves since the stream opened, \
                 the last at sample 96000: ran away from the frame count, +35 ppm against the \
                 line before",
            ),
            (
                watch(
                    measured,
                    StampWatchState::TooOften { unflagged: 1 },
                    6,
                    None,
                ),
                "capture stamps: scatter ±38 µs · moving too often to be watched: 1 move not \
                 flagged as breaks, flagged again after an hour without one or when the stream \
                 reopens · 6 moves since the stream opened",
            ),
        ];
        for (c, want) in &cases {
            assert_eq!(stamp_line(c).as_deref(), Some(*want));
        }
        assert_eq!(
            rig_stamp_line("cm4", &cases[1].0).as_deref(),
            Some(
                "cm4 · capture stamps: scatter ±38 µs · moves told beyond ±250 µs · no moves \
                 since the stream opened"
            )
        );
        // No watched stream: no line.
        assert_eq!(stamp_line(&clocks(None, SystemClock::NotStated)), None);
    }

    /// The reason carried stands for the one judgement: not corrected exactly where
    /// `correction` says so, on both sides of the bound and with either flag.
    #[test]
    fn time_state_follows_the_judgement() {
        let near = [
            0,
            504,
            MAX_CORRECTED_ERROR_US,
            MAX_CORRECTED_ERROR_US + 1,
            16_000_000,
        ];
        let all = near
            .iter()
            .flat_map(|&us| {
                [
                    SystemClock::Synced { maxerror_us: us },
                    SystemClock::Unsynced { maxerror_us: us },
                ]
            })
            .chain([SystemClock::NotStated]);
        for s in all {
            let want = match s.correction() {
                TimeCorrection::Corrected => "corrected",
                TimeCorrection::NotCorrected => "not corrected",
                TimeCorrection::NotStated => "not stated",
            };
            let got = match TimeState::of(&s) {
                TimeState::Corrected => "corrected",
                TimeState::NotCorrected(_) => "not corrected",
                TimeState::NotStated => "not stated",
            };
            assert_eq!(got, want, "{s:?}");
        }
    }
}
