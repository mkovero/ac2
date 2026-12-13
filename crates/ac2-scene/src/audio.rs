//! An open stream whose audio stopped, in words: the AUDIO STOPPED banner, the app's top
//! bar and the `ac2 status` line all say the same thing (`docs/design/audio-recovery.md`).

use ac2_proto::model::{
    AudioStopped, ClockSource, DriverResetReason, OpenStream, OutputLink, Recovery, SparePort,
    StatedLatency, StopCause,
};
use ac2_proto::units::WallNs;

use crate::format;
use crate::time::local_clock;

/// An attempt that has been opening this long is waiting on an audio host that does not
/// answer (a hung server), which the operator should hear about rather than see "reopening"
/// forever.
pub const SLOW_ATTEMPT_S: f64 = 5.0;

/// The texts of a stopped stream's audio.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioStoppedText {
    /// Banner headline: `AUDIO STOPPED · device not delivering since 20:36`.
    pub banner: String,
    /// Banner detail: where reopening stands, with what the backend said.
    pub detail: String,
    /// Top bar: `audio stopped · reopening (attempt 3, next in 8 s)`.
    pub bar: String,
    /// `ac2 status` line, short: `STOPPED · device not delivering since 20:36 · reopening
    /// (attempt 3, next in 8 s)`; `detail` says the backend's words.
    pub status: String,
}

/// Seconds as the countdown shows them: whole seconds, rounded up, so `next in 0 s` never
/// shows while an attempt is still to come.
fn countdown(s: f64) -> String {
    format!("{} s", s.max(0.0).ceil() as u64)
}

/// The texts for `s`, with `now` on the daemon's clock and `offset_s` the local UTC offset
/// in force at a wall time.
pub fn audio_stopped_text(
    s: &AudioStopped,
    now: WallNs,
    offset_s: impl Fn(WallNs) -> i32,
) -> AudioStoppedText {
    let at = local_clock(s.since, now, offset_s);
    let what = match s.cause {
        StopCause::NotDelivering { .. } => format!("device not delivering since {at}"),
        StopCause::HostEnded => format!("audio host ended the stream at {at}"),
        StopCause::DeviceChanged => format!("device changed at {at}, did not reopen"),
        StopCause::DriverReset { reason } => format!(
            "{} at {at} ({})",
            reset_headline(reason),
            reset_reason_text(reason)
        ),
    };
    let secs = |t: WallNs| (t.0 as f64 - now.0 as f64) / 1e9;
    let (long, short) = match &s.recovery {
        Recovery::Opening { attempt, started } => {
            let waited = -secs(*started);
            if waited >= SLOW_ATTEMPT_S {
                (
                    format!(
                        "reopening: attempt {attempt} has had no answer from the audio host for {}",
                        format::age(waited)
                    ),
                    format!("reopening (attempt {attempt}, no answer)"),
                )
            } else {
                (
                    format!("reopening the audio I/O (attempt {attempt})"),
                    format!("reopening (attempt {attempt})"),
                )
            }
        }
        Recovery::Waiting {
            attempt,
            error,
            next_at,
        } => {
            let next = countdown(secs(*next_at));
            (
                format!("attempt {attempt} failed: {error} · next in {next}"),
                format!("reopening (attempt {attempt}, next in {next})"),
            )
        }
    };
    AudioStoppedText {
        banner: format!("AUDIO STOPPED · {what}"),
        detail: format!("{long} · measurements paused"),
        bar: format!("audio stopped · {short}"),
        status: format!("STOPPED · {what} · {short}"),
    }
}

/// How soon the texts of `s` read differently: the countdown and the slow-attempt note
/// tick by the second.
pub fn changes_in(s: &AudioStopped, now: WallNs) -> f64 {
    match &s.recovery {
        Recovery::Waiting { next_at, .. } => {
            let left = (next_at.0 as f64 - now.0 as f64) / 1e9;
            if left <= 0.0 {
                1.0
            } else {
                let frac = left - left.floor();
                if frac > 0.0 { frac } else { 1.0 }
            }
        }
        Recovery::Opening { .. } => 1.0,
    }
}

/// What a driver did that reset the stream, as every surface names it: `driver asked to
/// resync`.
pub fn reset_reason_text(r: DriverResetReason) -> &'static str {
    match r {
        DriverResetReason::ResetRequest => "driver asked to be reset",
        DriverResetReason::ResyncRequest => "driver asked to resync",
        DriverResetReason::BufferSizeChange => "driver changed its buffer size",
        DriverResetReason::RateChange => "driver signalled a sample-rate change",
        DriverResetReason::ClockLost => "driver reports no sample rate",
    }
}

/// The kind of event a reset reason is: the clock moved, the clock went away, or the
/// driver reset its settings.
fn reset_headline(r: DriverResetReason) -> &'static str {
    match r {
        DriverResetReason::ResetRequest | DriverResetReason::BufferSizeChange => {
            "audio driver reset"
        }
        DriverResetReason::ResyncRequest | DriverResetReason::RateChange => "audio clock changed",
        DriverResetReason::ClockLost => "audio clock lost",
    }
}

/// A driver reset in one sentence, for a toast and the stream's note: `Audio clock
/// changed (driver asked to resync): output stopped`. `output_stopped`: the generator was
/// emitting, so its output was cut and stays stopped until started again.
pub fn driver_reset_line(r: DriverResetReason, output_stopped: bool) -> String {
    let h = reset_headline(r);
    let mut c = h.chars();
    let h: String = c
        .next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default();
    let line = format!("{h} ({})", reset_reason_text(r));
    if output_stopped {
        format!("{line}: output stopped")
    } else {
        line
    }
}

/// The driver reset the stream reopened after, if any (see [`driver_reset_line`]).
pub fn driver_reset_text(o: &OpenStream) -> Option<String> {
    o.driver_reset
        .map(|d| driver_reset_line(d.reason, d.output_stopped))
}

/// A driver's latency statement at rate `rate_hz`: `stated latency: 288 frames in / 320
/// out / 608 total = 6.00 / 6.67 / 12.67 ms (driver buffering: 32 frames in / 64 out)`.
/// The total is the least a loopback through the converters can measure, so it is the
/// number a measured offset is held against. Buffering a driver does not report says so
/// rather than reading as none.
pub fn stated_latency_text(l: &StatedLatency, rate_hz: u32) -> String {
    let buffering = match l.driver_buffering {
        Some(b) => format!("{} frames in / {} out", b.input_frames, b.output_frames),
        None => "not reported".into(),
    };
    let total = u64::from(l.input_frames) + u64::from(l.output_frames);
    let ms = |frames: u64| {
        if rate_hz == 0 {
            "—".to_owned()
        } else {
            format::fixed(frames as f64 * 1000.0 / f64::from(rate_hz), 2)
        }
    };
    format!(
        "stated latency: {} frames in / {} out / {total} total = {} / {} / {} ms (driver \
         buffering: {buffering})",
        l.input_frames,
        l.output_frames,
        ms(u64::from(l.input_frames)),
        ms(u64::from(l.output_frames)),
        ms(total),
    )
}

/// A stream's sample rate, as every text says it: `96 kHz`, `44.1 kHz`. A whole number
/// of kHz has no decimal: two rates are compared at a glance across the bar, the list's
/// rig headings and the lines between rigs, and `48.0` beside `48` reads as two.
pub fn rate_text(hz: u32) -> String {
    let k = f64::from(hz) / 1000.0;
    format!(
        "{} kHz",
        format::fixed(k, if k.fract() == 0.0 { 0 } else { 1 })
    )
}

/// The running stream's audio settings in words: the app's top bar, `ac2 stream status`.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamLine {
    /// `Fireface USB · 44.1 kHz · 512 frames · driver changed from 48 kHz`.
    pub full: String,
    /// The same without the device: `44.1 kHz · 512 frames`.
    pub short: String,
    /// What the driver did under the stream, as `full` ends: `driver changed from 48 kHz`.
    pub change: Option<String>,
    /// The driver changed the rate or buffer size under the stream (its control panel),
    /// or reset or changed its clock: the operator should notice, since every measurement
    /// restarted and a generator that was playing stopped.
    pub changed: bool,
    /// The longer story: the change, the reset, the clock source and the driver's stated
    /// latency, when there is any.
    pub detail: Option<String>,
}

/// The driver's change of the stream's settings, when it made one: `the driver changed
/// the rate to 44.1 kHz (was 48 kHz) and the buffer to 512 frames (was 256); measurements
/// restarted at the new settings`.
pub fn driver_change_text(o: &OpenStream) -> Option<String> {
    let d = o.driver_change?;
    let mut what = Vec::new();
    if d.from_rate_hz != o.sample_rate_hz {
        what.push(format!(
            "the rate to {} (was {})",
            rate_text(o.sample_rate_hz),
            rate_text(d.from_rate_hz)
        ));
    }
    if d.from_buffer_frames != o.buffer_frames {
        what.push(format!(
            "the buffer to {} frames (was {})",
            o.buffer_frames, d.from_buffer_frames
        ));
    }
    if what.is_empty() {
        return None;
    }
    Some(format!(
        "the driver changed {}; measurements restarted at the new settings",
        what.join(" and ")
    ))
}

/// A device's clock sources, the one it runs on marked: `Internal (in use) · Word Clock ·
/// ADAT`. `None` for a device that names none (only ASIO and Core Audio name them).
pub fn clock_sources_text(sources: &[ClockSource]) -> Option<String> {
    (!sources.is_empty()).then(|| {
        sources
            .iter()
            .map(|c| {
                if c.current {
                    format!("{} (in use)", c.name)
                } else {
                    c.name.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" · ")
    })
}

/// A spare input and the graph port that feeds it: `in 19 · ac2:in_19`. The port's full
/// name is what the operator's JACK tools list, so it is given whole.
pub fn spare_port_text(p: &SparePort) -> String {
    format!("in {} · {}", p.input + 1, p.port)
}

/// Each output of open stream `o`, one line each, as the stream status lists them:
/// `out 3 · enabled · linked to system:playback_3 · loopback`. On a graph host (JACK) the
/// line says how the output is linked; elsewhere each output is a device channel and only
/// its state is said. A disabled output is written silence whatever links it.
pub fn output_lines(o: &OpenStream) -> Vec<String> {
    (0..o.config.output_channels)
        .map(|k| {
            let on = o.config.enabled_outputs.contains(&k);
            let mut t = format!(
                "out {} · {}",
                k + 1,
                if on { "enabled" } else { "disabled" }
            );
            let link = o
                .links
                .as_ref()
                .and_then(|l| l.iter().find(|l| l.output == k))
                .map(|l| &l.link);
            match link {
                Some(OutputLink::Ours { port, others }) => {
                    t.push_str(&format!(" · linked to {port}"));
                    if !others.is_empty() {
                        t.push_str(&format!(", by others to {}", others.join(", ")));
                    }
                }
                Some(OutputLink::Others { ports }) => {
                    t.push_str(&format!(" · linked by others to {}", ports.join(", ")));
                }
                Some(OutputLink::NotLinked) if on => t.push_str(" · not linked"),
                Some(OutputLink::NoPort) if on => t.push_str(" · no playback port"),
                _ => {}
            }
            if o.config.loopback.is_some_and(|l| l.output == k) {
                t.push_str(" · loopback");
            }
            t
        })
        .collect()
}

/// The stream dialog's note on outputs marked S that the stream it opens keeps disabled
/// (zero-based): on the same device the enabled outputs stay as they are, so the mark
/// enables nothing; `None` when there are none.
pub fn marked_but_disabled(outputs: &[u16]) -> Option<String> {
    let (last, rest) = outputs.split_last()?;
    let (names, verb, it) = if rest.is_empty() {
        (format!("Output {}", last + 1), "is", "it")
    } else {
        let list: Vec<String> = rest.iter().map(|o| (o + 1).to_string()).collect();
        (
            format!("Outputs {} and {}", list.join(", "), last + 1),
            "are",
            "each",
        )
    };
    let stays = if rest.is_empty() { "stays" } else { "stay" };
    Some(format!(
        "{names} {verb} marked S but {stays} disabled: this device keeps the outputs it had \
         enabled. E on the row enables {it} once the audio I/O is open."
    ))
}

/// The stream dialog's note on the loopback's output `output` (zero-based) when the operator
/// disabled it on this device: naming the loopback enables its output, so the stream Enter
/// opens enables it again.
pub fn loopback_enabled(output: u16) -> String {
    format!(
        "The loopback's output {} will be enabled: it carries the reference.",
        output + 1
    )
}

/// The line for open stream `o`.
pub fn stream_line(o: &OpenStream) -> StreamLine {
    let rate = rate_text(o.sample_rate_hz);
    let short = format!("{rate} · {} frames", o.buffer_frames);
    let change = driver_change_text(o);
    let headline = if let Some(d) = o.driver_change
        && d.from_rate_hz != o.sample_rate_hz
    {
        Some(format!("driver changed from {}", rate_text(d.from_rate_hz)))
    } else if change.is_some() {
        Some("driver changed the buffer".to_owned())
    } else {
        o.driver_reset.map(|d| reset_headline(d.reason).to_owned())
    };
    let mut full = format!("{} · {short}", o.input_device.0);
    if let Some(h) = &headline {
        full.push_str(&format!(" · {h}"));
    }
    let reset = driver_reset_text(o);
    let parts: Vec<String> = [
        change.clone(),
        reset.clone(),
        o.clock_source
            .as_ref()
            .map(|c| format!("clock source: {c}")),
        o.stated_latency
            .as_ref()
            .map(|l| stated_latency_text(l, o.sample_rate_hz)),
    ]
    .into_iter()
    .flatten()
    .collect();
    StreamLine {
        full,
        short,
        change: headline,
        changed: change.is_some() || reset.is_some(),
        detail: (!parts.is_empty()).then(|| parts.join(" · ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-10-05 20:36:12 UTC.
    const SINCE: u64 = 1_791_232_572_000_000_000;

    fn at(s: f64) -> WallNs {
        WallNs(SINCE + (s * 1e9) as u64)
    }

    fn utc(_: WallNs) -> i32 {
        0
    }

    #[test]
    fn a_device_not_delivering_names_the_time_and_the_wait_with_the_backends_words() {
        let s = AudioStopped {
            since: at(0.0),
            cause: StopCause::NotDelivering { after_ms: 1000 },
            recovery: Recovery::Waiting {
                attempt: 3,
                error: "No JACK server: start JACK".into(),
                next_at: at(20.0),
            },
        };
        let t = audio_stopped_text(&s, at(12.4), utc);
        assert_eq!(
            t.banner,
            "AUDIO STOPPED · device not delivering since 20:36"
        );
        assert_eq!(
            t.detail,
            "attempt 3 failed: No JACK server: start JACK · next in 8 s · measurements paused"
        );
        assert_eq!(t.bar, "audio stopped · reopening (attempt 3, next in 8 s)");
        assert_eq!(
            t.status,
            "STOPPED · device not delivering since 20:36 · reopening (attempt 3, next in 8 s)"
        );
        assert!((changes_in(&s, at(12.4)) - 0.6).abs() < 1e-6);
    }

    #[test]
    fn an_attempt_without_an_answer_says_so_after_a_while() {
        let s = |started: f64| AudioStopped {
            since: at(0.0),
            cause: StopCause::HostEnded,
            recovery: Recovery::Opening {
                attempt: 1,
                started: at(started),
            },
        };
        let quick = audio_stopped_text(&s(1.0), at(2.0), utc);
        assert_eq!(
            quick.banner,
            "AUDIO STOPPED · audio host ended the stream at 20:36"
        );
        assert_eq!(
            quick.detail,
            "reopening the audio I/O (attempt 1) · measurements paused"
        );
        let hung = audio_stopped_text(&s(1.0), at(13.0), utc);
        assert_eq!(
            hung.detail,
            "reopening: attempt 1 has had no answer from the audio host for 12 s · \
             measurements paused"
        );
        assert_eq!(hung.bar, "audio stopped · reopening (attempt 1, no answer)");
        let changed = AudioStopped {
            cause: StopCause::DeviceChanged,
            ..s(0.0)
        };
        assert_eq!(
            audio_stopped_text(&changed, at(0.5), |_| 7200).banner,
            "AUDIO STOPPED · device changed at 22:36, did not reopen"
        );
    }

    fn open(rate: u32, frames: u32) -> OpenStream {
        use ac2_proto::model::{
            BackendKind, ClockRelation, DeviceId, DeviceSelector, StreamConfig,
        };
        OpenStream {
            config: StreamConfig {
                backend: Some(BackendKind::Asio),
                input_device: DeviceSelector::Default,
                output_device: DeviceSelector::Default,
                input_channels: vec![0, 1],
                spare_inputs: 0,
                output_channels: 2,
                sample_rate_hz: Some(rate),
                buffer_frames: Some(frames),
                loopback: None,
                remote_inputs: Vec::new(),
                link_offset: None,
                enabled_outputs: (0..2).collect(),
            },
            backend: BackendKind::Asio,
            input_device: DeviceId("Fireface USB".into()),
            output_device: DeviceId("Fireface USB".into()),
            sample_rate_hz: rate,
            buffer_frames: frames,
            clock: ClockRelation::SingleCallback,
            opened_at: WallNs(SINCE),
            replay: None,
            clock_source: None,
            driver_change: None,
            driver_reset: None,
            stated_latency: None,
            spare_ports: vec![],
            links: None,
        }
    }

    #[test]
    fn outputs_marked_but_kept_disabled_are_named() {
        assert_eq!(marked_but_disabled(&[]), None);
        assert_eq!(
            marked_but_disabled(&[2]).as_deref(),
            Some(
                "Output 3 is marked S but stays disabled: this device keeps the outputs it had \
                 enabled. E on the row enables it once the audio I/O is open."
            )
        );
        assert!(
            marked_but_disabled(&[0, 2, 3])
                .is_some_and(|t| t.starts_with("Outputs 1, 3 and 4 are marked S but stay disabled"))
        );
    }

    #[test]
    fn the_loopback_output_enabled_again_is_named() {
        assert_eq!(
            loopback_enabled(4),
            "The loopback's output 5 will be enabled: it carries the reference."
        );
    }

    #[test]
    fn each_output_says_whether_it_is_enabled_and_how_it_is_linked() {
        let mut o = open(48_000, 256);
        o.config.output_channels = 5;
        o.config.enabled_outputs = vec![0, 1, 3, 4];
        o.config.loopback = Some(ac2_proto::model::LoopbackRoute {
            output: 4,
            input: 1,
        });
        assert_eq!(
            output_lines(&o),
            [
                "out 1 · enabled",
                "out 2 · enabled",
                "out 3 · disabled",
                "out 4 · enabled",
                "out 5 · enabled · loopback"
            ]
        );
        let link = |output, link| ac2_proto::model::OutputLinks { output, link };
        o.links = Some(vec![
            link(
                0,
                OutputLink::Ours {
                    port: "system:playback_1".into(),
                    others: vec!["ac2:in_19".into()],
                },
            ),
            link(1, OutputLink::NotLinked),
            link(
                2,
                OutputLink::Others {
                    ports: vec!["system:playback_3".into()],
                },
            ),
            link(3, OutputLink::NoPort),
            link(4, OutputLink::NotLinked),
        ]);
        assert_eq!(
            output_lines(&o),
            [
                "out 1 · enabled · linked to system:playback_1, by others to ac2:in_19",
                "out 2 · enabled · not linked",
                "out 3 · disabled · linked by others to system:playback_3",
                "out 4 · enabled · no playback port",
                "out 5 · enabled · not linked · loopback"
            ]
        );
    }

    #[test]
    fn a_stream_as_opened_names_its_device_rate_and_buffer() {
        let l = stream_line(&open(48_000, 256));
        assert_eq!(l.full, "Fireface USB · 48 kHz · 256 frames");
        assert_eq!(l.short, "48 kHz · 256 frames");
        assert!(!l.changed);
        assert_eq!(l.detail, None);
    }

    #[test]
    fn a_rate_the_driver_changed_says_from_what_and_that_measurements_restarted() {
        let mut o = open(44_100, 512);
        o.clock_source = Some("Word Clock".into());
        o.driver_change = Some(ac2_proto::model::DriverChange {
            from_rate_hz: 48_000,
            from_buffer_frames: 256,
        });
        let l = stream_line(&o);
        assert_eq!(
            l.full,
            "Fireface USB · 44.1 kHz · 512 frames · driver changed from 48 kHz"
        );
        assert!(l.changed);
        assert_eq!(
            l.detail.as_deref(),
            Some(
                "the driver changed the rate to 44.1 kHz (was 48 kHz) and the buffer to \
                 512 frames (was 256); measurements restarted at the new settings · clock \
                 source: Word Clock"
            )
        );
    }

    #[test]
    fn clock_sources_mark_the_one_in_use() {
        let k = |name: &str, current| ClockSource {
            name: name.into(),
            current,
        };
        assert_eq!(clock_sources_text(&[]), None);
        assert_eq!(
            clock_sources_text(&[k("Internal", false), k("Word Clock", true)]).as_deref(),
            Some("Internal · Word Clock (in use)")
        );
    }

    #[test]
    fn a_driver_reset_is_named_as_a_settings_change() {
        let s = AudioStopped {
            since: at(0.0),
            cause: StopCause::DriverReset {
                reason: DriverResetReason::ResetRequest,
            },
            recovery: Recovery::Opening {
                attempt: 1,
                started: at(0.0),
            },
        };
        let t = audio_stopped_text(&s, at(0.5), utc);
        assert_eq!(
            t.banner,
            "AUDIO STOPPED · audio driver reset at 20:36 (driver asked to be reset)"
        );
    }

    #[test]
    fn a_buffer_the_driver_changed_alone_says_so() {
        let mut o = open(48_000, 512);
        o.driver_change = Some(ac2_proto::model::DriverChange {
            from_rate_hz: 48_000,
            from_buffer_frames: 256,
        });
        let l = stream_line(&o);
        assert_eq!(
            l.full,
            "Fireface USB · 48 kHz · 512 frames · driver changed the buffer"
        );
        assert_eq!(
            driver_change_text(&o).as_deref(),
            Some(
                "the driver changed the buffer to 512 frames (was 256); measurements \
                 restarted at the new settings"
            )
        );
    }

    #[test]
    fn each_driver_reset_is_named_in_plain_words_with_whether_output_stopped() {
        use ac2_proto::model::DriverReset;
        let line = |r, stopped| driver_reset_line(r, stopped);
        assert_eq!(
            line(DriverResetReason::ResyncRequest, true),
            "Audio clock changed (driver asked to resync): output stopped"
        );
        assert_eq!(
            line(DriverResetReason::RateChange, true),
            "Audio clock changed (driver signalled a sample-rate change): output stopped"
        );
        assert_eq!(
            line(DriverResetReason::ClockLost, true),
            "Audio clock lost (driver reports no sample rate): output stopped"
        );
        assert_eq!(
            line(DriverResetReason::ResetRequest, false),
            "Audio driver reset (driver asked to be reset)"
        );
        assert_eq!(
            line(DriverResetReason::BufferSizeChange, false),
            "Audio driver reset (driver changed its buffer size)"
        );

        // Reopened at the same settings: the stream line still says it, in the warning
        // colour, until a client opens the stream anew.
        let mut o = open(48_000, 256);
        o.driver_reset = Some(DriverReset {
            reason: DriverResetReason::ResyncRequest,
            output_stopped: true,
        });
        let l = stream_line(&o);
        assert_eq!(
            l.full,
            "Fireface USB · 48 kHz · 256 frames · audio clock changed"
        );
        assert!(l.changed);
        assert_eq!(
            l.detail.as_deref(),
            Some("Audio clock changed (driver asked to resync): output stopped")
        );

        // While it reopens: the banner names it with the time.
        let s = AudioStopped {
            since: at(0.0),
            cause: StopCause::DriverReset {
                reason: DriverResetReason::ClockLost,
            },
            recovery: Recovery::Opening {
                attempt: 1,
                started: at(0.0),
            },
        };
        assert_eq!(
            audio_stopped_text(&s, at(0.5), utc).banner,
            "AUDIO STOPPED · audio clock lost at 20:36 (driver reports no sample rate)"
        );
    }

    #[test]
    fn stated_latency_names_driver_buffering_or_that_it_is_not_reported() {
        use ac2_proto::model::DriverBuffering;
        let mut l = StatedLatency {
            input_frames: 288,
            output_frames: 320,
            driver_buffering: None,
        };
        assert_eq!(
            stated_latency_text(&l, 48_000),
            "stated latency: 288 frames in / 320 out / 608 total = 6.00 / 6.67 / 12.67 ms \
             (driver buffering: not reported)"
        );
        l.driver_buffering = Some(DriverBuffering {
            input_frames: 32,
            output_frames: 64,
        });
        assert_eq!(
            stated_latency_text(&l, 48_000),
            "stated latency: 288 frames in / 320 out / 608 total = 6.00 / 6.67 / 12.67 ms \
             (driver buffering: 32 frames in / 64 out)"
        );
        let mut o = open(48_000, 256);
        o.stated_latency = Some(l);
        let line = stream_line(&o);
        assert!(!line.changed);
        assert_eq!(
            line.detail.as_deref(),
            Some(
                "stated latency: 288 frames in / 320 out / 608 total = 6.00 / 6.67 / 12.67 ms \
                 (driver buffering: 32 frames in / 64 out)"
            )
        );
    }
}
