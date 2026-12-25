//! The health meter after the stream line: CPU use, the busiest real-time share, xruns,
//! the link's data rate and the UI's frame rate (`CPU 23 % · app CPU 41 % · DSP 14 % ·
//! 0 xruns · 14 Mbit/s · 60 fps`).
//!
//! The bar holds only what an operator must see at a glance: *DSP* names whose share it is
//! only from the warning, and *overload* shows only while something was lost. Each share
//! and every count since the stream opened are in the detail behind it.
//!
//! Every figure that is missing (one the daemon's system states none of, no stream, the
//! first second) is left out rather than shown as zero: a zero reads as a measurement.

use ac2_proto::frame::{AudioHealth, Busiest, DaemonHealth, LoadOwner, ThreadLoad};
use ac2_proto::units::WallNs;

use crate::format;

/// CPU use, whole host, from which a figure reads as a warning: past it a busy host starts
/// to delay the audio thread's wake-ups.
pub const CPU_WARN: f64 = 0.85;
/// Real-time share from which the DSP figure reads as a warning and names whose it is: past
/// it a pass that runs a little long (a cache miss, an interrupt) misses its period.
pub const DSP_WARN: f64 = 0.70;
/// Once named, the DSP figure keeps its name and colour down to this share: a share
/// hovering at the warning would otherwise put the name on and off every second, moving
/// everything after it on the bar.
pub const DSP_UNWARN: f64 = 0.65;
/// The largest percentage shown in digits; past it a share reads `>999`. A share that far
/// past its period is one figure for an operator, and a figure from another daemon must
/// not print a number as long as the bar.
const PERCENT_MAX: f64 = 999.0;
/// How long the xrun count stays a warning after it rose, seconds.
pub const XRUN_WARN_S: f64 = 5.0;
/// How long *overload* stays on the bar after a lost block or a late hand-off, seconds.
pub const OVERLOAD_WARN_S: f64 = 5.0;
/// The frame rate warns below this share of the rate the UI asked its data at: a UI drawing
/// a third of what arrives is stalling (a blanked screen, a starved compositor), not idle.
pub const FPS_WARN_SHARE: f64 = 1.0 / 3.0;

/// How the UI drew over the last second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiFrames {
    /// Frames drawn per second.
    pub fps: f64,
    /// The longest time between two frames, seconds.
    pub longest_gap_s: f64,
    /// Whether live data arrived over the same second: an idle UI draws only when
    /// something changes, so a low rate means something only while data streams.
    pub streaming: bool,
    /// Frames a second the UI asked its data at.
    pub wanted_fps: f64,
}

/// What the meter is built from.
#[derive(Clone, Copy, Debug)]
pub struct HealthInputs<'a> {
    /// The daemon's figures from its latest keepalive.
    pub daemon: Option<&'a DaemonHealth>,
    /// This machine's host name.
    pub local_host: &'a str,
    /// The network address the link reaches the daemon at; `None` on a local transport.
    pub daemon_addr: Option<&'a str>,
    /// This machine's CPU use, share of capacity, when sampled.
    pub local_cpu: Option<f64>,
    /// Bytes a second received from the daemon over the last second; shown only while the
    /// daemon's figures are.
    pub received_per_s: Option<f64>,
    /// How this window drew over the last second.
    pub frames: Option<UiFrames>,
    /// Seconds since the daemon's xrun count last rose, as this UI saw it.
    pub since_xrun_s: Option<f64>,
    /// Seconds since the daemon's blocks lost last rose ([`overload_count`]), as this UI
    /// saw it.
    pub since_overload_s: Option<f64>,
    /// The unit the data rate was last shown in: it changes only past [`rate_unit`]'s
    /// hysteresis.
    pub rate_unit: Option<RateUnit>,
    /// The DSP figure was last shown named ([`dsp_named`]).
    pub dsp_named: bool,
}

/// One figure of the meter, in spans: the bar gives the number and the unit slots as wide
/// as their widest expected text, so a figure gaining a digit moves nothing after it.
#[derive(Clone, Debug, PartialEq)]
pub struct HealthPart {
    /// What the figure is, before the number (`CPU`, `app CPU`, `DSP`); empty when the
    /// unit names it (`xruns`, `Mbit/s`, `fps`).
    pub label: String,
    pub value: String,
    /// The widest number expected, its digits as `9`; the number sits right-aligned in it.
    pub value_slot: String,
    pub unit: String,
    /// Every unit this figure may show; the unit slot is as wide as the widest.
    pub unit_slot: Vec<String>,
    /// Shown in the warning colour.
    pub warn: bool,
}

impl HealthPart {
    /// The figure as one string: label, number, unit, each only when it says something.
    pub fn text(&self) -> String {
        [&self.label, &self.value, &self.unit]
            .into_iter()
            .filter(|t| !t.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The meter: its figures in order, and the detail behind them.
#[derive(Clone, Debug, PartialEq)]
pub struct HealthLine {
    pub parts: Vec<HealthPart>,
    /// One line per source; names the host the daemon's figures come from.
    pub detail: String,
}

impl HealthLine {
    /// Every figure, as the bar shows them with room to spare.
    pub fn text(&self) -> String {
        self.join(|_| true)
    }

    fn join(&self, keep: impl Fn(&HealthPart) -> bool) -> String {
        self.parts
            .iter()
            .filter(|p| keep(p))
            .map(HealthPart::text)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// `0.14` → `14 %`.
pub fn percent(share: f64) -> String {
    format!("{} %", percent_digits(share))
}

/// `0.14` → `14`; past [`PERCENT_MAX`], and for a share that is not a number, `>999`.
pub fn percent_digits(share: f64) -> String {
    let pct = share * 100.0;
    if pct <= PERCENT_MAX {
        format::fixed(pct, 0)
    } else {
        format!(">{}", format::fixed(PERCENT_MAX, 0))
    }
}

/// Whether the DSP figure at `share` names whose share it is and warns, `was` whether it
/// did as last shown: from [`DSP_WARN`], and kept down to [`DSP_UNWARN`]. A share that is
/// not a finite number is past any limit as far as an operator can tell.
pub fn dsp_named(share: f64, was: bool) -> bool {
    !share.is_finite() || share >= DSP_WARN || (was && share >= DSP_UNWARN)
}

/// A data rate's unit: bits with decimal prefixes, as network links are rated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RateUnit {
    Bit,
    Kbit,
    Mbit,
}

impl RateUnit {
    const ALL: [Self; 3] = [Self::Bit, Self::Kbit, Self::Mbit];

    fn bits(self) -> f64 {
        match self {
            Self::Bit => 1.0,
            Self::Kbit => 1e3,
            Self::Mbit => 1e6,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bit => "bit/s",
            Self::Kbit => "kbit/s",
            Self::Mbit => "Mbit/s",
        }
    }
}

/// A smaller unit takes over only below this share of the larger one's step: a rate
/// hovering at a step would otherwise flip its unit, and its digits, every second.
const RATE_DOWN: f64 = 0.9;

/// The unit for `bytes_per_s` in bits, given the one shown before: up at each thousand,
/// back down only below [`RATE_DOWN`] of it.
pub fn rate_unit(bytes_per_s: f64, was: Option<RateUnit>) -> RateUnit {
    let b = bits(bytes_per_s);
    let up = RateUnit::ALL
        .into_iter()
        .rev()
        .find(|u| b >= u.bits())
        .unwrap_or(RateUnit::Bit);
    match was {
        Some(w) if w > up && b >= RATE_DOWN * w.bits() => w,
        _ => up,
    }
}

/// Bits a second for `bytes_per_s`.
fn bits(bytes_per_s: f64) -> f64 {
    bytes_per_s.max(0.0) * 8.0
}

/// The number for `bytes_per_s` in `unit`: one decimal under ten.
fn rate_value(bytes_per_s: f64, unit: RateUnit) -> String {
    let v = bits(bytes_per_s) / unit.bits();
    let decimals = if v < 10.0 && unit != RateUnit::Bit {
        1
    } else {
        0
    };
    format::fixed(v, decimals)
}

/// `bytes_per_s` in bits: `14 Mbit/s`, `340 kbit/s`, `800 bit/s`.
pub fn bit_rate(bytes_per_s: f64) -> String {
    let u = rate_unit(bytes_per_s, None);
    format!("{} {}", rate_value(bytes_per_s, u), u.label())
}

fn xruns_unit(n: u64) -> &'static str {
    if n == 1 { "xrun" } else { "xruns" }
}

fn xruns_text(n: u64) -> String {
    format!("{n} {}", xruns_unit(n))
}

/// Whose share, in the bar's and the detail's words.
pub fn owner_text(o: LoadOwner) -> &'static str {
    match o {
        LoadOwner::Callback => "callback",
        LoadOwner::Fanout => "fan-out",
        LoadOwner::Job => "job",
        LoadOwner::Queue => "job queue",
    }
}

const OWNERS: [LoadOwner; 4] = [
    LoadOwner::Callback,
    LoadOwner::Fanout,
    LoadOwner::Job,
    LoadOwner::Queue,
];

/// The count whose rise puts *overload* on the bar: the blocks lost under load
/// ([`blocks_lost`]). A late hand-off is not in it: the block still reached every job, so no
/// audio was lost, and a busy host hands blocks over late often enough that counting them
/// would keep the warning lit. Xruns have their own figure.
pub fn overload_count(a: &AudioHealth) -> u64 {
    blocks_lost(a)
}

/// The blocks shown as lost: the daemon's two counts summed, those a job's full queue did
/// not take and those the capture ring dropped because the fan-out did not take them in
/// time. Either way the audio was lost under load; the wire keeps them apart.
pub fn blocks_lost(a: &AudioHealth) -> u64 {
    a.lost_blocks.saturating_add(a.dropped_blocks)
}

/// How much of the blocks lost [`overload_text`] spells out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverloadForm {
    /// The sum alone, for a hover's short line.
    Short,
    /// With how many of them were dropped at capture, where there is room.
    Split,
}

/// The DSP figure in words: `DSP 82 % fan-out`.
pub fn dsp_text(b: &Busiest) -> String {
    format!("DSP {} {}", percent(b.share), owner_text(b.owner))
}

/// Each real-time share over the last second, in percent, mean and peak where there is
/// one: `% mean/peak: callback 14/28 · fan-out 3/9 · job 6/40 · job queue 2`. Kept to
/// numbers so all four fit a hover line. `None` before any.
pub fn shares_text(a: &AudioHealth) -> Option<String> {
    let pct = percent_digits;
    let pair = |mean: Option<f64>, peak: Option<f64>| match (mean, peak) {
        (Some(m), Some(p)) => Some(format!("{}/{}", pct(m), pct(p))),
        (Some(m), None) => Some(pct(m)),
        (None, _) => None,
    };
    let thread = |t: Option<ThreadLoad>| t.and_then(|t| pair(Some(t.load), t.peak));
    let parts: Vec<String> = [
        (LoadOwner::Callback, pair(a.load, a.peak)),
        (LoadOwner::Fanout, thread(a.fanout)),
        (LoadOwner::Job, thread(a.jobs)),
        (LoadOwner::Queue, pair(a.queue, None)),
    ]
    .into_iter()
    .filter_map(|(o, t)| t.map(|t| format!("{} {t}", owner_text(o))))
    .collect();
    (!parts.is_empty()).then(|| format!("% mean/peak: {}", parts.join(" · ")))
}

/// What overload cost since the stream opened: `0 xruns · 0 blocks lost · 0 late
/// hand-offs`, the blocks lost being [`blocks_lost`]; in the [`OverloadForm::Split`] form,
/// once some were dropped at capture, `3 blocks lost (2 at capture)`.
pub fn overload_text(a: &AudioHealth, form: OverloadForm) -> String {
    let plural = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut lost = plural(blocks_lost(a), "block lost", "blocks lost");
    if form == OverloadForm::Split && a.dropped_blocks > 0 {
        lost = format!("{lost} ({} at capture)", a.dropped_blocks);
    }
    [
        xruns_text(a.xruns),
        lost,
        plural(a.late_handoffs, "late hand-off", "late hand-offs"),
    ]
    .join(" · ")
}

/// The capture discontinuities no xrun or lost block is, since the stream opened, in the
/// daemon log's words: `2 capture discontinuities since audio opened, the last at 4:01`.
/// `now` and the last one's time are on the daemon's clock.
pub fn discontinuities_text(
    a: &AudioHealth,
    now: WallNs,
    offset_s: impl Fn(WallNs) -> i32,
) -> String {
    let n = a.discontinuities;
    let what = if n == 1 {
        "capture discontinuity"
    } else {
        "capture discontinuities"
    };
    let last = match a.last_discontinuity {
        Some(at) if n == 1 => format!(", at {}", crate::time::local_clock(at, now, offset_s)),
        Some(at) => format!(
            ", the last at {}",
            crate::time::local_clock(at, now, offset_s)
        ),
        None => String::new(),
    };
    format!("{n} {what} since audio opened{last}")
}

/// The daemon's memory after its name: `holds 142.0 MB of its own memory`; `None` where
/// its system states no figure.
pub fn memory_text(d: &DaemonHealth) -> Option<String> {
    d.memory
        .map(|b| format!("holds {} of its own memory", crate::recording::bytes(b)))
}

/// A share as a figure: `CPU 23 %`, its number in a slot as wide as `slot`.
fn percent_part(label: String, share: f64, slot: &str, warn: bool) -> HealthPart {
    HealthPart {
        label,
        value: percent_digits(share),
        value_slot: slot.into(),
        unit: "%".into(),
        unit_slot: vec!["%".into()],
        warn,
    }
}

/// The meter for `i`; `None` when there is no figure to show.
pub fn health_line(i: &HealthInputs) -> Option<HealthLine> {
    let mut parts = Vec::new();
    let mut detail = Vec::new();
    let mut overload = false;
    let daemon = i.daemon;
    // Two CPU figures only when the daemon runs on another machine: the same host's twice
    // would say the same thing.
    let remote = daemon.is_some_and(|d| d.host != i.local_host);
    let local_cpu = i.local_cpu.filter(|_| remote);

    if let Some(d) = daemon {
        let mut lines = Vec::new();
        let mut shares = None;
        let mut since_open = None;
        if let Some(c) = d.cpu {
            // The bar says where the daemon runs before this meter, so its CPU needs no
            // place word; host names go to the detail, one can be as long as the bar.
            parts.push(percent_part("CPU".to_owned(), c, "999", c >= CPU_WARN));
            lines.push(format!("CPU {}", percent(c)));
        }
        if let Some(cpu) = local_cpu {
            parts.push(percent_part(
                "app CPU".to_owned(),
                cpu,
                "999",
                cpu >= CPU_WARN,
            ));
        }
        if let Some(a) = d.audio {
            if let Some(b) = a.busiest {
                let named = dsp_named(b.share, i.dsp_named);
                // Shares past 100 % (an overrun pass) still fit, up to `>999`.
                let mut p = percent_part("DSP".to_owned(), b.share, ">999", named);
                lines.push(dsp_text(&b));
                // Named only from the warning: below it whose share it is changes nothing
                // an operator does. Its slot then holds every name, so a change of owner
                // moves nothing after it.
                if p.warn {
                    p.unit = format!("% {}", owner_text(b.owner));
                    p.unit_slot = OWNERS.map(|o| format!("% {}", owner_text(o))).into();
                }
                parts.push(p);
            }
            let warn = i.since_xrun_s.is_some_and(|s| s < XRUN_WARN_S);
            // Four digits of room; a count past that widens its slot once, and the count
            // only grows until the next stream.
            let digits = a.xruns.to_string().len().max(4);
            parts.push(HealthPart {
                label: String::new(),
                value: a.xruns.to_string(),
                value_slot: "9".repeat(digits),
                unit: xruns_unit(a.xruns).into(),
                unit_slot: vec!["xruns".into()],
                warn,
            });
            overload = i.since_overload_s.is_some_and(|s| s < OVERLOAD_WARN_S);
            shares = shares_text(&a).map(|s| format!("  {s}"));
            since_open = Some(format!(
                "  since audio opened: {}",
                overload_text(&a, OverloadForm::Short)
            ));
        }
        if !lines.is_empty() || since_open.is_some() {
            let from = match i.daemon_addr {
                Some(a) if remote && a != d.host => format!("{} ({a})", d.host),
                _ => d.host.clone(),
            };
            detail.push(format!("{from}: {}", lines.join(" · ")));
            detail.extend(shares);
            detail.extend(since_open);
        }
    }

    let mut here = Vec::new();
    if let Some(cpu) = local_cpu {
        here.push(format!("CPU {}", percent(cpu)));
    }
    // Only while the daemon answers: a rate without a link is a zero that says nothing.
    if let Some(r) = i.received_per_s.filter(|_| daemon.is_some()) {
        let unit = rate_unit(r, i.rate_unit);
        parts.push(HealthPart {
            label: String::new(),
            value: rate_value(r, unit),
            // Up to a thousand of a unit before the next; the slot also holds "9.9".
            value_slot: "999.9".into(),
            unit: unit.label().into(),
            unit_slot: RateUnit::ALL.iter().map(|u| u.label().into()).collect(),
            warn: false,
        });
        here.push(format!("{} in", bit_rate(r)));
    }
    if let Some(f) = i.frames.filter(|f| f.streaming) {
        let warn = f.fps < f.wanted_fps * FPS_WARN_SHARE;
        parts.push(HealthPart {
            label: String::new(),
            value: format::fixed(f.fps, 0),
            value_slot: "999".into(),
            unit: "fps".into(),
            unit_slot: vec!["fps".into()],
            warn,
        });
        here.push(format!(
            "{} fps, {} asked · gap {}",
            format::fixed(f.fps, 0),
            format::fixed(f.wanted_fps, 0),
            format::ms(f.longest_gap_s, 0)
        ));
    }
    // Last, so nothing on the bar moves as it comes and goes.
    if overload {
        parts.push(HealthPart {
            label: String::new(),
            value: "overload".into(),
            value_slot: "overload".into(),
            unit: String::new(),
            unit_slot: Vec::new(),
            warn: true,
        });
    }
    if !here.is_empty() {
        let name = if remote { i.local_host } else { "this window" };
        detail.push(format!("{name}: {}", here.join(" · ")));
    }
    (!parts.is_empty()).then(|| HealthLine {
        parts,
        detail: detail.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use ac2_proto::frame::AudioHealth;

    use super::*;

    fn daemon(host: &str, cpu: Option<f64>, audio: Option<AudioHealth>) -> DaemonHealth {
        DaemonHealth {
            host: host.into(),
            cpu,
            memory: None,
            audio,
        }
    }

    /// A stream whose callback is the busiest, with nothing lost.
    fn audio(load: Option<f64>, xruns: u64) -> AudioHealth {
        AudioHealth {
            load,
            peak: load.map(|l| l * 2.0),
            xruns,
            fanout: load.map(|_| ThreadLoad {
                load: 0.03,
                peak: Some(0.09),
            }),
            jobs: None,
            queue: None,
            busiest: load.map(|share| Busiest {
                owner: LoadOwner::Callback,
                share,
            }),
            lost_blocks: 0,
            dropped_blocks: 0,
            late_handoffs: 0,
            discontinuities: 0,
            last_discontinuity: None,
        }
    }

    fn inputs<'a>(d: Option<&'a DaemonHealth>, local_host: &'a str) -> HealthInputs<'a> {
        HealthInputs {
            daemon: d,
            local_host,
            daemon_addr: None,
            local_cpu: None,
            received_per_s: None,
            frames: None,
            since_xrun_s: None,
            since_overload_s: None,
            rate_unit: None,
            dsp_named: false,
        }
    }

    fn streaming(fps: f64) -> UiFrames {
        UiFrames {
            fps,
            longest_gap_s: 0.034,
            streaming: true,
            wanted_fps: 30.0,
        }
    }

    #[test]
    fn a_remote_daemon_names_its_host_beside_this_computers_cpu() {
        let d = daemon("pupu", Some(0.23), Some(audio(Some(0.14), 0)));
        let i = HealthInputs {
            local_cpu: Some(0.41),
            received_per_s: Some(1.8e6),
            frames: Some(streaming(60.0)),
            daemon_addr: Some("192.168.9.27"),
            ..inputs(Some(&d), "ketunkolo")
        };
        let l = health_line(&i).expect("figures");
        assert_eq!(
            l.text(),
            "CPU 23 % · app CPU 41 % · DSP 14 % · 0 xruns · 14 Mbit/s · 60 fps"
        );
        assert!(l.parts.iter().all(|p| !p.warn));
        assert_eq!(
            l.detail,
            "pupu (192.168.9.27): CPU 23 % · DSP 14 % callback\n  \
             % mean/peak: callback 14/28 · fan-out 3/9\n  \
             since audio opened: 0 xruns · 0 blocks lost · 0 late hand-offs\n\
             ketunkolo: CPU 41 % · 14 Mbit/s in · 60 fps, 30 asked · gap 34 ms"
        );
    }

    #[test]
    fn a_daemon_on_this_computer_shows_one_cpu() {
        let d = daemon("ketunkolo", Some(0.23), Some(audio(Some(0.14), 2)));
        // The same host's CPU is not counted twice.
        let i = HealthInputs {
            local_cpu: Some(0.41),
            ..inputs(Some(&d), "ketunkolo")
        };
        assert_eq!(
            health_line(&i).expect("figures").text(),
            "CPU 23 % · DSP 14 % · 2 xruns"
        );
    }

    #[test]
    fn missing_figures_are_left_out_not_zero() {
        assert_eq!(health_line(&inputs(None, "here")), None, "nothing at all");
        let d = daemon("pupu", None, None);
        assert_eq!(
            health_line(&inputs(Some(&d), "here")),
            None,
            "no cpu, no audio I/O"
        );
        let d = daemon("pupu", None, Some(audio(None, 0)));
        let l = health_line(&inputs(Some(&d), "here")).expect("xruns");
        assert_eq!(l.text(), "0 xruns", "no load before the first second");
        let i = HealthInputs {
            frames: Some(UiFrames {
                streaming: false,
                ..streaming(2.0)
            }),
            ..inputs(Some(&d), "here")
        };
        assert_eq!(
            health_line(&i).expect("xruns").text(),
            "0 xruns",
            "an idle UI draws on demand: its rate says nothing"
        );
    }

    #[test]
    fn figures_warn_past_their_limits_and_xruns_only_for_a_while() {
        let d = daemon("pupu", Some(0.9), Some(audio(Some(0.75), 1)));
        let i = HealthInputs {
            local_cpu: Some(0.5),
            frames: Some(streaming(1.0)),
            since_xrun_s: Some(1.0),
            ..inputs(Some(&d), "ketunkolo")
        };
        let l = health_line(&i).expect("figures");
        let warned: Vec<String> = l
            .parts
            .iter()
            .filter(|p| p.warn)
            .map(HealthPart::text)
            .collect();
        assert_eq!(warned, ["CPU 90 %", "DSP 75 % callback", "1 xrun", "1 fps"]);
        let later = HealthInputs {
            since_xrun_s: Some(XRUN_WARN_S + 0.1),
            frames: Some(streaming(25.0)),
            ..i
        };
        let l = health_line(&later).expect("figures");
        assert!(l.parts.iter().filter(|p| p.warn).count() == 2, "{l:?}");
    }

    #[test]
    fn rates_read_in_bits_with_decimal_prefixes() {
        assert_eq!(bit_rate(100.0), "800 bit/s");
        assert_eq!(bit_rate(154.25), "1.2 kbit/s");
        assert_eq!(bit_rate(42_500.0), "340 kbit/s");
        assert_eq!(bit_rate(230_000.0), "1.8 Mbit/s");
        assert_eq!(bit_rate(1_840_000.0), "15 Mbit/s");
    }

    #[test]
    fn a_rate_near_a_step_keeps_its_unit() {
        // Bytes in, bits out: a megabit is 125 000 bytes.
        assert_eq!(rate_unit(125_000.0, None), RateUnit::Mbit);
        assert_eq!(rate_unit(118_750.0, None), RateUnit::Kbit);
        // Down only well below the step.
        assert_eq!(rate_unit(118_750.0, Some(RateUnit::Mbit)), RateUnit::Mbit);
        assert_eq!(rate_unit(112_000.0, Some(RateUnit::Mbit)), RateUnit::Kbit);
        // Up at once.
        assert_eq!(rate_unit(125.0, Some(RateUnit::Bit)), RateUnit::Kbit);
        assert_eq!(rate_unit(2e6, Some(RateUnit::Bit)), RateUnit::Mbit);
        let d = daemon("pupu", None, None);
        let line = |r: f64, was| {
            health_line(&HealthInputs {
                received_per_s: Some(r),
                rate_unit: was,
                ..inputs(Some(&d), "ketunkolo")
            })
            .expect("rate")
        };
        let l = line(120_000.0, Some(RateUnit::Mbit));
        assert_eq!(l.text(), "1.0 Mbit/s");
    }

    #[test]
    fn every_figure_has_a_slot_for_its_widest_number_and_unit() {
        let d = daemon("pupu", Some(0.09), Some(audio(Some(1.0), 12)));
        let l = health_line(&HealthInputs {
            local_cpu: Some(1.0),
            received_per_s: Some(225e3),
            frames: Some(streaming(60.0)),
            ..inputs(Some(&d), "ketunkolo")
        })
        .expect("figures");
        let slots: Vec<(&str, &str, &str, &[String])> = l
            .parts
            .iter()
            .map(|p| {
                (
                    p.label.as_str(),
                    p.value.as_str(),
                    p.value_slot.as_str(),
                    p.unit_slot.as_slice(),
                )
            })
            .collect();
        let s = |v: &[&str]| v.iter().map(|&x| x.to_owned()).collect::<Vec<_>>();
        assert_eq!(slots[0], ("CPU", "9", "999", &s(&["%"])[..]));
        assert_eq!(slots[1], ("app CPU", "100", "999", &s(&["%"])[..]));
        let owners = s(&["% callback", "% fan-out", "% job", "% job queue"]);
        assert_eq!(slots[2], ("DSP", "100", ">999", &owners[..]));
        assert_eq!(slots[3], ("", "12", "9999", &s(&["xruns"])[..]));
        assert_eq!(
            slots[4],
            ("", "1.8", "999.9", &s(&["bit/s", "kbit/s", "Mbit/s"])[..])
        );
        assert_eq!(slots[5], ("", "60", "999", &s(&["fps"])[..]));
        // A count past four digits widens its slot.
        let d = daemon("pupu", None, Some(audio(None, 123_456)));
        let l = health_line(&inputs(Some(&d), "here")).expect("xruns");
        assert_eq!(l.parts[0].value_slot, "999999");
    }
}

#[cfg(test)]
mod load_tests {
    use ac2_proto::frame::{AudioHealth, Busiest, DaemonHealth, LoadOwner, ThreadLoad};

    use super::*;

    /// A stream with a job, whose share is `job`; the fan-out is the busiest when `job` is
    /// lower than its 0.40.
    fn audio(job: f64, lost_blocks: u64, late_handoffs: u64) -> AudioHealth {
        let fanout = ThreadLoad {
            load: 0.40,
            peak: Some(0.95),
        };
        let busiest = if job > fanout.load {
            Busiest {
                owner: LoadOwner::Job,
                share: job,
            }
        } else {
            Busiest {
                owner: LoadOwner::Fanout,
                share: fanout.load,
            }
        };
        AudioHealth {
            load: Some(0.12),
            peak: Some(0.30),
            xruns: 0,
            fanout: Some(fanout),
            jobs: Some(ThreadLoad {
                load: job,
                peak: Some(1.4),
            }),
            queue: Some(0.05),
            busiest: Some(busiest),
            lost_blocks,
            dropped_blocks: 0,
            late_handoffs,
            discontinuities: 0,
            last_discontinuity: None,
        }
    }

    fn daemon(a: AudioHealth) -> DaemonHealth {
        DaemonHealth {
            host: "pupu".into(),
            cpu: Some(0.23),
            memory: None,
            audio: Some(a),
        }
    }

    fn line(d: &DaemonHealth, since_overload_s: Option<f64>) -> HealthLine {
        line_named(d, since_overload_s, false)
    }

    fn line_named(d: &DaemonHealth, since_overload_s: Option<f64>, named: bool) -> HealthLine {
        health_line(&HealthInputs {
            daemon: Some(d),
            local_host: "pupu",
            daemon_addr: None,
            local_cpu: None,
            received_per_s: None,
            frames: None,
            since_xrun_s: None,
            since_overload_s,
            rate_unit: None,
            dsp_named: named,
        })
        .expect("figures")
    }

    #[test]
    fn under_the_warning_nothing_is_named_or_warned_and_no_overload_shows() {
        let l = line(&daemon(audio(0.20, 0, 0)), None);
        assert_eq!(l.text(), "CPU 23 % · DSP 40 % · 0 xruns");
        assert!(l.parts.iter().all(|p| !p.warn));
        let dsp = &l.parts[1];
        assert_eq!(
            (dsp.unit.as_str(), dsp.unit_slot.as_slice()),
            ("%", &["%".to_owned()][..])
        );
        assert_eq!(
            l.detail,
            "pupu: CPU 23 % · DSP 40 % fan-out\n  \
             % mean/peak: callback 12/30 · fan-out 40/95 · job 20/140 · job queue 5\n  \
             since audio opened: 0 xruns · 0 blocks lost · 0 late hand-offs"
        );
    }

    #[test]
    fn from_the_warning_the_dsp_figure_names_whose_share_it_is() {
        let l = line(&daemon(audio(0.82, 0, 0)), None);
        assert_eq!(l.text(), "CPU 23 % · DSP 82 % job · 0 xruns");
        let dsp = &l.parts[1];
        assert!(dsp.warn);
        assert_eq!(
            dsp.unit_slot,
            ["% callback", "% fan-out", "% job", "% job queue"],
            "every owner fits its slot"
        );
        let l = line(&daemon(audio(0.69, 0, 0)), None);
        assert_eq!(
            l.text(),
            "CPU 23 % · DSP 69 % · 0 xruns",
            "under the warning"
        );
        let l = line(&daemon(audio(0.70, 0, 0)), None);
        assert_eq!(l.text(), "CPU 23 % · DSP 70 % job · 0 xruns", "at it");
    }

    #[test]
    fn once_named_the_dsp_figure_keeps_its_name_down_to_65_percent() {
        let held = line_named(&daemon(audio(0.66, 0, 0)), None, true);
        assert_eq!(held.text(), "CPU 23 % · DSP 66 % job · 0 xruns");
        assert!(held.parts[1].warn);
        let dropped = line_named(&daemon(audio(0.64, 0, 0)), None, true);
        assert_eq!(dropped.text(), "CPU 23 % · DSP 64 % · 0 xruns");
        assert!(!dropped.parts[1].warn);
        assert!(dsp_named(0.70, false) && !dsp_named(0.69, false));
        assert!(dsp_named(0.65, true) && !dsp_named(0.6499, true));
        assert!(dsp_named(f64::NAN, false) && dsp_named(f64::INFINITY, false));
    }

    #[test]
    fn a_share_past_999_percent_reads_as_more_than_999() {
        let mut a = audio(1e300, 0, 0);
        a.jobs = Some(ThreadLoad {
            load: 1e300,
            peak: Some(f64::INFINITY),
        });
        a.peak = Some(f64::NAN);
        let l = line(&daemon(a), None);
        assert_eq!(l.text(), "CPU 23 % · DSP >999 % job · 0 xruns");
        assert_eq!(l.parts[1].value_slot, ">999", "the slot holds the cap");
        assert!(
            l.detail
                .contains("callback 12/>999 · fan-out 40/95 · job >999/>999"),
            "{}",
            l.detail
        );
        let mut nan = audio(0.2, 0, 0);
        nan.busiest = Some(Busiest {
            owner: LoadOwner::Job,
            share: f64::NAN,
        });
        let l = line(&daemon(nan), None);
        assert_eq!(l.text(), "CPU 23 % · DSP >999 % job · 0 xruns");
        assert!(l.parts[1].warn, "not a number is named and warned");
        assert_eq!(percent_digits(9.99), "999");
        assert_eq!(percent_digits(9.995), ">999");
    }

    #[test]
    fn overload_shows_for_five_seconds_after_a_count_rose_and_the_detail_counts() {
        let d = daemon(audio(0.20, 12, 3));
        let l = line(&d, Some(0.5));
        assert_eq!(l.text(), "CPU 23 % · DSP 40 % · 0 xruns · overload");
        let with_rate = health_line(&HealthInputs {
            daemon: Some(&d),
            local_host: "pupu",
            daemon_addr: None,
            local_cpu: None,
            received_per_s: Some(1.75e6),
            frames: None,
            since_xrun_s: None,
            since_overload_s: Some(0.5),
            rate_unit: None,
            dsp_named: false,
        })
        .expect("figures");
        assert_eq!(
            with_rate.text(),
            "CPU 23 % · DSP 40 % · 0 xruns · 14 Mbit/s · overload",
            "last, so nothing moves as it comes and goes"
        );
        let warned: Vec<String> = l
            .parts
            .iter()
            .filter(|p| p.warn)
            .map(HealthPart::text)
            .collect();
        assert_eq!(warned, ["overload"]);
        assert!(
            l.detail
                .ends_with("since audio opened: 0 xruns · 12 blocks lost · 3 late hand-offs"),
            "{}",
            l.detail
        );
        let l = line(&d, Some(OVERLOAD_WARN_S - 0.01));
        assert!(l.text().ends_with("overload"));
        let l = line(&d, Some(OVERLOAD_WARN_S));
        assert_eq!(
            l.text(),
            "CPU 23 % · DSP 40 % · 0 xruns",
            "gone after five seconds"
        );
        assert!(
            l.detail.contains("12 blocks lost · 3 late hand-offs"),
            "the counts stay in the detail"
        );
        let one = audio(0.20, 1, 1);
        assert_eq!(
            overload_text(&one, OverloadForm::Short),
            "0 xruns · 1 block lost · 1 late hand-off"
        );
        assert_eq!(overload_count(&one), 1, "a late hand-off loses no audio");
    }

    #[test]
    fn late_hand_offs_alone_are_no_overload_and_a_lost_or_dropped_block_is() {
        let base = audio(0.20, 0, 0);
        let late = audio(0.20, 0, 40);
        assert_eq!(
            overload_count(&late),
            overload_count(&base),
            "late hand-offs rising with nothing lost do not move the count"
        );
        let lost = audio(0.20, 1, 40);
        assert!(overload_count(&lost) > overload_count(&late));
        let dropped = AudioHealth {
            dropped_blocks: 1,
            ..late
        };
        assert!(overload_count(&dropped) > overload_count(&late));
        // With no rise, the bar shows no overload; the late hand-offs stay in the detail.
        let l = line(&daemon(late), None);
        assert!(!l.text().contains("overload"), "{}", l.text());
        assert!(
            l.detail
                .ends_with("since audio opened: 0 xruns · 0 blocks lost · 40 late hand-offs"),
            "{}",
            l.detail
        );
    }

    #[test]
    fn blocks_lost_are_the_jobs_and_the_capture_rings_and_the_long_form_splits_them() {
        let none_at_capture = audio(0.20, 12, 3);
        for form in [OverloadForm::Short, OverloadForm::Split] {
            assert_eq!(
                overload_text(&none_at_capture, form),
                "0 xruns · 12 blocks lost · 3 late hand-offs",
                "none dropped at capture: no parenthesis ({form:?})"
            );
        }
        let at_capture = AudioHealth {
            dropped_blocks: 5,
            ..audio(0.20, 12, 3)
        };
        assert_eq!(blocks_lost(&at_capture), 17);
        assert_eq!(
            overload_text(&at_capture, OverloadForm::Short),
            "0 xruns · 17 blocks lost · 3 late hand-offs"
        );
        assert_eq!(
            overload_text(&at_capture, OverloadForm::Split),
            "0 xruns · 17 blocks lost (5 at capture) · 3 late hand-offs"
        );
        // Dropped at capture alone is overload, and the hover's sum says why.
        let only_capture = AudioHealth {
            dropped_blocks: 1,
            ..audio(0.20, 0, 0)
        };
        assert_eq!(overload_count(&only_capture), 1);
        assert_eq!(
            overload_text(&only_capture, OverloadForm::Split),
            "0 xruns · 1 block lost (1 at capture) · 0 late hand-offs"
        );
        let l = line(&daemon(only_capture), Some(0.5));
        assert!(l.text().ends_with("overload"), "{}", l.text());
        assert!(
            l.detail
                .ends_with("since audio opened: 0 xruns · 1 block lost · 0 late hand-offs"),
            "{}",
            l.detail
        );
    }
}
