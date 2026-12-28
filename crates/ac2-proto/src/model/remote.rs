//! Remote inputs (`docs/design/remote-inputs.md`): one rig measuring with another rig's
//! input, the trust between the two rigs and what this rig can say about their clocks.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use super::{CalEntry, CalStatus, Clocks, InputSetup, MicCurveRef, StampSpread};
use crate::units::{DaemonIncarnation, MeasId, RigId, Seconds, StreamEpoch, WallNs};

/// Stream channel of remote input slot 0. A remote input is numbered from here rather than
/// after the device's channels, so a device with another channel count never renumbers it
/// under the measurements, panes and recordings that name it.
pub const REMOTE_BASE: u16 = 0x8000;

/// The remote slot of stream channel `ch`; `None` for a channel of this rig's.
pub fn remote_slot(ch: u16) -> Option<u16> {
    ch.checked_sub(REMOTE_BASE)
}

/// Stream channel of output 0 opened as a source (`docs/design/remote-outputs.md`): the
/// samples the stream hands output `n` arrive as input channel `OUT_BASE + n`. Device and
/// spare inputs lie below it and remote slots from [`REMOTE_BASE`] on, so an output source
/// keeps its number whatever the device's channel count or the remote slots taken. 16384
/// device inputs, or outputs, is far above any interface (a full Dante or MADI frame is a
/// few hundred), so neither range runs into the next.
pub const OUT_BASE: u16 = 0x4000;

/// The output (zero-based) stream channel `ch` carries as a source; `None` for a device,
/// spare or remote input.
pub fn output_source(ch: u16) -> Option<u16> {
    (OUT_BASE..REMOTE_BASE).contains(&ch).then(|| ch - OUT_BASE)
}

/// Output `output` (zero-based) on the rig that plays it, as an output or opened as a
/// source: `out 5`. Another rig names it with its rig ([`remote_name`]).
pub fn output_source_name(output: u16) -> String {
    format!("out {}", u32::from(output) + 1)
}

/// Stream channel `ch` in a sentence, as the operator names it: `input 3`, `out 5`,
/// `remote input 2` (its rig's name needs the stream's table of remote inputs).
pub fn input_words(ch: u16) -> String {
    match (output_source(ch), remote_slot(ch)) {
        (Some(n), _) => output_source_name(n),
        (None, Some(slot)) => format!("remote input {}", u32::from(slot) + 1),
        (None, None) => format!("input {}", u32::from(ch) + 1),
    }
}

/// An input of another rig captured into this stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteInput {
    /// Its stream channel is `REMOTE_BASE + slot` (slot < 0x8000); a slot is never reused
    /// in a stream.
    pub slot: u16,
    /// The rig, by id.
    pub rig: RigId,
    /// The rig's name, kept for display while it is unreachable.
    pub rig_name: String,
    /// Its device input channel (zero-based), as that rig numbers it.
    pub channel: u16,
}

impl RemoteInput {
    /// Its stream channel.
    pub fn stream_channel(&self) -> u16 {
        REMOTE_BASE + self.slot
    }
}

/// Another rig this rig may take audio from (`rig.pair`), as the operator's app paired
/// them: the app held both and gave each the other's key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigPeer {
    /// Its identity.
    pub rig: RigId,
    /// Its name, for display.
    pub name: String,
    /// Its ctrl endpoint (`tcp://host:port`); its data endpoint follows from it
    /// ([`Self::data_endpoint`]).
    pub ctrl: String,
    /// Its server key as the app pinned it (Z85, 40 characters); never replaced silently.
    pub key: String,
    /// The operator states that its interface runs on this rig's sample clock (one word
    /// clock): the pair's timing is then measured, but neither judged nor gated
    /// ([`PeerRelation::SharedClock`]).
    pub shared_clock: bool,
}

impl RigPeer {
    /// Its data endpoint: a rig serves the network's data on the port after its ctrl port,
    /// so the ctrl endpoint names both. `None` for a ctrl endpoint that is not
    /// `tcp://host:port` with a port from 1 to 65534.
    pub fn data_endpoint(&self) -> Option<String> {
        let (host, port) = self.ctrl.strip_prefix("tcp://")?.rsplit_once(':')?;
        let port = port.parse::<u16>().ok().filter(|&p| p != 0)?;
        let data = port.checked_add(1)?;
        (!host.is_empty()).then(|| format!("tcp://{host}:{data}"))
    }
}

/// A host's stamp clock on its system clock (`CLOCK_REALTIME`), fitted over the last minute
/// of paired reads: `system = system_ns + (stamp − epoch_stamp_ns) · (1 + ppm·10⁻⁶)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StampMap {
    /// The stamp the line is anchored at, ns on the stamp clock.
    pub epoch_stamp_ns: u64,
    /// System time at that stamp, ns since the Unix epoch.
    pub system_ns: u64,
    /// The system clock's rate against the stamp clock, ppm.
    pub ppm: f64,
}

impl StampMap {
    /// System time of `stamp_ns`, ns since the Unix epoch.
    pub fn system_of(&self, stamp_ns: u64) -> f64 {
        let dx = stamp_ns as f64 - self.epoch_stamp_ns as f64;
        self.system_ns as f64 + dx * (1.0 + self.ppm * 1e-6)
    }

    /// Stamp-clock time of `system_ns`, ns.
    pub fn stamp_of(&self, system_ns: f64) -> f64 {
        let dy = system_ns - self.system_ns as f64;
        self.epoch_stamp_ns as f64 + dy / (1.0 + self.ppm * 1e-6)
    }
}

/// One run of a rig's capture: a new one on every stream reopen or daemon start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamIncarnation {
    /// The daemon process.
    pub daemon: DaemonIncarnation,
    /// Its stream.
    pub epoch: StreamEpoch,
}

/// What a rig tells a rig admitted to it (`source.state`): its clocks, and what its stream
/// captures with each input's setup and calibration. Nothing else of its state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceState {
    /// The rig.
    pub rig: RigId,
    /// Its name.
    pub name: String,
    /// Its clocks, with its stamp map.
    pub clocks: Clocks,
    /// Its stream; `None` while it has none.
    pub stream: Option<SourceStream>,
}

/// A source rig's stream as a rig taking its audio sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceStream {
    /// The capture's run.
    pub incarnation: StreamIncarnation,
    /// Rate, Hz.
    pub sample_rate_hz: u32,
    /// Device period, frames.
    pub buffer_frames: u32,
    /// It replays a recording: its sample index is the file's, no device clock behind it.
    pub replaying: bool,
    /// Its backend stamps each block's capture time (JACK, Core Audio, fake, replay).
    pub capture_stamps: bool,
    /// What its backend states its device's latency is; `None`: it states no one figure.
    pub device_latency: Option<DeviceLatency>,
    /// The device inputs it captures, each with what is on it.
    pub inputs: Vec<SourceInput>,
}

/// The latency an audio backend states for its device, frames at the stream's rate. Stated,
/// not measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceLatency {
    /// From the converter to the buffer ac2 reads.
    pub input_frames: u32,
    /// From the buffer ac2 writes to the converter.
    pub output_frames: u32,
    /// The capture stamps are the time at the converter, `input_frames` before the buffer
    /// was read (JACK): audio placed by them has the input latency already taken off.
    pub stamps_at_converter: bool,
}

/// A captured input of a source rig.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceInput {
    /// Device input channel (zero-based).
    pub channel: u16,
    /// A spare input: what is routed into it need not come from the device's converters.
    pub spare: bool,
    /// What is on it, as that rig declares it; `None`: undeclared.
    pub setup: Option<InputSetup>,
    /// Which calibration applies there.
    pub cal_status: CalStatus,
    /// The sensitivity calibration applied; `None`: dBFS.
    pub calibration: Option<CalEntry>,
    /// The mic curve applied, with its points.
    pub curve: Option<SourceCurve>,
}

/// A mic curve with its points, so a rig taking the input corrects as its own rig does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceCurve {
    /// Which curve.
    pub reference: MicCurveRef,
    /// Point frequencies, Hz, ascending.
    pub freq: Vec<f64>,
    /// Gain at each, dB.
    pub gain_db: Vec<f64>,
}

/// What a remote input is called: its rig's mic name, if any, then the rig and that rig's
/// input number: `ketunkolo in 1`, `MM1 34804 · ketunkolo in 1`; an output that rig opened
/// as a source by its output number, `ketunkolo out 5`. Daemon and clients name it
/// alike, so a trace the daemon names reads as the input's row does. The rig is written as
/// it is typed ([`rig_as_typed`]).
pub fn remote_name(rig: &str, channel: u16, mic: Option<&str>) -> String {
    let rig = rig_as_typed(rig);
    let (at, mic) = match output_source(channel) {
        // An output has no capsule: a mic name on it would name another input's mic.
        Some(n) => (format!("{rig} {}", output_source_name(n)), None),
        None => (format!("{rig} in {}", u32::from(channel) + 1), mic),
    };
    match mic.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => format!("{m} · {at}"),
        None => at,
    }
}

/// Rig name `rig` as an input of it is typed, `rig in 1` or `rig:1`: quoted when, read word
/// by word in a list of inputs, part of the name would be an input of its own (`out2 rack`,
/// `4 way`, `a,b`) or would end the name early (`hall in 2`, `a:b`). A name holding a quote
/// has no quoted form and is left as it is.
pub fn rig_as_typed(rig: &str) -> Cow<'_, str> {
    let words: Vec<&str> = rig.split_whitespace().collect();
    let digits = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_digit());
    let is = |w: &str, name: &str| w.eq_ignore_ascii_case(name);
    let first_is_input = words.first().is_some_and(|w| {
        w.chars().all(|c| c.is_ascii_digit() || c == '-')
            || w.get(..3).is_some_and(|p| is(p, "out")) && digits(&w[3..])
    });
    let numbered = words
        .windows(2)
        .any(|p| (is(p[0], "in") || is(p[0], "out")) && digits(p[1]));
    if !rig.contains('"') && (rig.contains([',', ':']) || first_is_input || numbered) {
        Cow::Owned(format!("\"{rig}\""))
    } else {
        Cow::Borrowed(rig)
    }
}

/// The name of remote input `i`'s rig: as it answers, else as the stream keeps it (it is
/// named while unreachable too).
pub fn rig_name(r: &RemoteState, i: &RemoteInput) -> String {
    r.rigs
        .iter()
        .find(|x| x.rig == i.rig)
        .map_or_else(|| i.rig_name.clone(), |x| x.name.clone())
}

/// Remote inputs as this rig runs them: the rigs it may take audio from, each remote rig of
/// the stream and each remote input.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteState {
    /// The rigs paired with this one (`rig.pair`, `rig.unpair`).
    pub peers: Vec<RigPeer>,
    /// The rigs the open stream takes inputs from.
    pub rigs: Vec<RemoteRig>,
    /// The open stream's remote inputs, in its `remote_inputs` order.
    pub inputs: Vec<RemoteInputStatus>,
    /// How long audio meeting a remote input waits for it; `None` without a remote input or
    /// before the source rig's period is known.
    pub link_offset: Option<Seconds>,
    /// The running transfer functions between this rig and one remote rig, by measurement.
    pub transfers: Vec<CrossRigTransfer>,
    /// Every paired rig as its levels frames show it, audio or none: alive, its stream, and
    /// the clocks between it and this rig from the timing those frames carry.
    pub standing: Vec<StandingRig>,
}

/// A paired rig as its always-on levels frames (`source/levels`) show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingRig {
    /// The rig.
    pub rig: RigId,
    /// Its name.
    pub name: String,
    /// The connection to it.
    pub link: RemoteLink,
    /// Its audio stream as its levels frames last showed it; `None`: no stream, or no
    /// frame for a second.
    pub stream: Option<StandingStream>,
    /// The clocks between the two rigs from the frames' timing marks, judged as the audio's
    /// are, a verdict held as `docs/design/remote-auto.md` §5.1 says (`clock.span`: how much
    /// of a window the figure covers). Figures to 0.01 ppm and whole seconds, so the entry
    /// changes only when a shown digit does.
    pub clock: PeerClock,
    /// When this rig began pairing the marks counted now (its wall time, placed again only
    /// when off by over 2 s), since both rigs' streams (re)started, the last hole in the
    /// marks of over a minute or the last report the judge could not tell from (marks late
    /// or ahead, a system clock unsynced); `None` while none come and through such a spell.
    pub marks_since: Option<WallNs>,
    /// The minutes counted toward a verdict since a minute closed beyond the rule; `None`
    /// while not counting, or once a verdict is reached.
    pub counting: Option<MinuteCount>,
    /// The cross-rate rule the marks are judged by now; `None` while no marks feed the
    /// windows (no link, no stream on either side, no marks heard).
    pub rule: Option<CrossRule>,
}

/// Whole minutes counted toward a held verdict, with the bounds the count is judged by: its
/// own, kept from the minute it began where that is the tighter, not the rule's as it moves.
/// Bounds to 0.1 ppm.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MinuteCount {
    /// Of those counted, beyond the rule.
    pub beyond: u32,
    /// Counted so far.
    pub counted: u32,
    /// Needed for a verdict.
    pub needed: u32,
    /// A minute closing now is beyond when its cross-rig figure exceeds this, ± ppm. Stated
    /// to a tenth of a ppm: a minute within 0.05 ppm of the bound may read either side of it.
    pub bound_ppm: f64,
    /// The count ends at two minutes in a row whose figures lie below this, ± ppm: the same
    /// share of the bound whether it is widened or not. Stated to a tenth of a ppm: a minute
    /// within 0.05 ppm of it may read either side of it.
    pub enter_ppm: f64,
}

/// The cross-rate rule a standing relation is judged by now. The marks' stamps swing with
/// both hosts' wake latency; while the ten-minute window counts, the 40 s and 60 s windows'
/// bounds widen by what a level change within the marks' spread can put on their fit, and
/// the ten-minute window is held to ±2 ppm. Before it counts, the 40 s and 60 s windows are
/// held to ±3 and ±2 ppm. Bounds to 0.1 ppm, the spread to a microsecond.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrossRule {
    /// The 40 s window.
    pub short: WindowBound,
    /// The 60 s window: the one each minute is closed on.
    pub long: WindowBound,
    /// The ten-minute window; `None` while it does not count.
    pub slow: Option<WindowBound>,
    /// How far the marks scatter about their own course.
    pub spread: StampSpread,
    /// Why the unwidened rule is in force; `None` while the widened one is.
    pub strict: Option<StrictReason>,
    /// The ten-minute window read beyond ±2 ppm, and holds the relation *not locked* until it
    /// has read within for over a whole window: since when (the time of `marks_since`).
    pub slow_held: Option<WallNs>,
}

/// A cross-rate window and the bound its figure is judged by.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowBound {
    /// The window's span.
    pub span: Seconds,
    /// Beyond this its figure is beyond the rule, ± ppm.
    pub bound_ppm: f64,
}

/// Why a standing relation is judged by the unwidened rule: what the widening excuses only
/// the ten-minute window can tell, and it does not count yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StrictReason {
    /// The ten-minute window does not yet span ten minutes of marks: since they began, since
    /// either rig's stream (re)started, or since a hole in them.
    SlowFilling,
    /// Less than a window since the last report the judge could not tell from (marks late
    /// or ahead, a system clock unsynced): a system clock may have moved across the window.
    AfterCantTell,
}

/// A paired rig's open stream as its levels frames show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandingStream {
    /// Its nominal sample rate, Hz.
    pub sample_rate_hz: u32,
    /// The device input channels it meters (zero-based).
    pub channels: Vec<u16>,
}

/// A rig the stream takes inputs from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteRig {
    /// The rig.
    pub rig: RigId,
    /// Its name.
    pub name: String,
    /// The connection to it.
    pub link: RemoteLink,
    /// The clocks between the two rigs.
    pub clock: PeerClock,
    /// Audio received from it, bytes per second over the last few seconds.
    pub bytes_per_s: f64,
    /// The data window this rig grants it, bytes.
    pub window: u32,
}

/// The connection to a remote rig.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RemoteLink {
    /// This rig is not paired with it (no `rig.pair` entry): pair the rigs from the app.
    NotPaired,
    /// This rig has no server key yet (its network was never turned on): it has no key to
    /// show another rig.
    NoServerKey,
    /// Connecting.
    Connecting,
    /// Connected and answering.
    Up,
    /// It turned its network off (it said so before the connection ended) and is not heard
    /// since; read until anything answers at its address again.
    NetworkOff,
    /// Not answering since `since`.
    Unreachable {
        /// When it last answered (or when connecting started).
        since: WallNs,
    },
    /// It refused this rig's key: it has not admitted this rig.
    NotAdmitted,
    /// It answers with another key than the one paired: pair the rigs again from the app.
    KeyChanged,
    /// Another rig answers at the paired address.
    OtherRig {
        /// The rig that answered.
        found: RigId,
    },
}

/// A remote input as this rig runs it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteInputStatus {
    /// Its slot (stream channel `REMOTE_BASE + slot`).
    pub slot: u16,
    /// Its audio.
    pub audio: RemoteAudio,
    /// How its samples are placed against this rig's; `None` before the first frame.
    pub anchor: Option<Anchor>,
    /// A transfer function between this rig and this input averages now: the clocks between
    /// the rigs and how the input is placed allow it.
    pub averages: bool,
    /// Frames that arrived after their samples were needed, since the stream started.
    pub late_frames: u64,
    /// Of those, the ones in the last hour.
    pub late_frames_hour: u32,
    /// Times audio of the input was lost or doubled by a move of the map between the two
    /// rigs' sample indices since the stream started (the hand-over to the servo moves the map
    /// but no audio: not counted).
    pub slips: u32,
    /// The last slip, samples (positive: the remote samples moved later).
    pub last_slip: Option<i64>,
    /// How early remote audio arrived before it was needed, the least over the last minute.
    pub arrival_margin: Option<Seconds>,
    /// What is on it, as its rig declares it.
    pub setup: Option<InputSetup>,
    /// Which calibration its rig applies.
    pub cal_status: CalStatus,
    /// The sensitivity calibration its rig applies.
    pub calibration: Option<CalEntry>,
    /// The mic curve its rig applies.
    pub curve: Option<MicCurveRef>,
}

/// Where a remote input's audio stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RemoteAudio {
    /// Its rig has not answered yet.
    Waiting,
    /// The input is on this rig (a session file loaded on its own source): no audio.
    OnThisRig,
    /// Its rig has no stream.
    NoStream,
    /// Its rig's stream does not capture that input.
    NotCaptured,
    /// Its rig replays a recording: no device clock to pair with.
    Replaying,
    /// Its rig runs another rate.
    RateMismatch {
        /// That rig's rate, Hz.
        theirs_hz: u32,
        /// This rig's rate, Hz.
        ours_hz: u32,
    },
    /// Subscribed; no frame yet.
    Starting,
    /// Audio arrives.
    Streaming,
}

/// How a remote input's samples are placed against this rig's (§4).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Anchor {
    /// On system time: samples captured at the same system time are paired.
    SystemTime,
    /// On arrival: a block is due a link offset after it arrives.
    Arrival {
        /// Why not on system time.
        reason: ArrivalReason,
    },
}

/// Why a remote input is anchored on arrival.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArrivalReason {
    /// A system clock is not stated synced.
    SystemClock,
    /// The source stamps no capture times.
    NoCaptureStamps,
    /// A stamp map is not fitted yet.
    NoStampMap,
    /// Placed on system time its audio would fall outside the link offset of its arrival:
    /// the two system clocks disagree by at least this much (positive: the source's ahead).
    ClocksDisagree {
        /// The disagreement.
        by: Seconds,
    },
}

/// The clocks between this rig and a remote rig (§3.1), as the evidence shows them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerClock {
    /// The relation.
    pub relation: PeerRelation,
    /// The remote rig's sample clock against this rig's, through both system clocks, ppm
    /// over the longest window measured (positive: the remote rig runs fast).
    pub ppm: Option<f64>,
    /// The audio that figure spans.
    pub span: Option<Seconds>,
    /// When the relation last changed.
    pub last_change: Option<WallNs>,
    /// The clock servo re-timing the remote rig's stream onto this rig's sample clock
    /// (`docs/design/tracked-clocks.md`); `Some` once tracking started for its stream.
    pub tracking: Option<Tracking>,
}

/// The clock servo of a remote rig whose stream this rig re-times onto its own sample clock.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tracking {
    /// What the servo does.
    pub mode: TrackingMode,
    /// Re-acquires after a rate step since tracking started (per rig: the servo is the
    /// rig's).
    pub reacquired: u32,
    /// How far the relation's stamps scatter about the tracked phase, once the servo has
    /// tracked them a while.
    pub spread: StampSpread,
    /// A stamp counts towards a step of the remote rig's stamps once beyond this, ± s: the
    /// servo's gate, or 2.5 spreads where that is wider, so a latency swing inside the spread
    /// is not taken for a step. The bound a stamp would be judged by now, from the gate of
    /// the last stamp the servo took: `None` while the servo acquires, and until it has
    /// judged a stamp since its last reset or a step.
    pub step_bound: Option<Seconds>,
    /// A bound on how far the servo's placement of the remote rig's audio can be off the
    /// stamps' own line now, s: the largest, over the cross-rate windows that count (begun
    /// after the servo's last full reset), of the window's rate less the servo's, times the
    /// window's span. A rate step is followed by the servo over minutes, and is carried as
    /// this phase lag meanwhile, so a delay measured across the rigs is uncertain by it, on
    /// top of the spread. A bound, not a measurement of the error. `None` while no window
    /// counts, the servo has no rate, or a step holds the stamps aside (the windows then
    /// span the jump, not the clocks' rate).
    pub lag: Option<Seconds>,
}

/// The range a tracked rig's rate can be resampled over, ±ppm: beyond it is another nominal
/// rate or a broken clock, and [`TrackingMode::NotTracked`] or [`TrackingMode::Saturated`]
/// reads the rate against it.
pub const TRACK_RANGE_PPM: f64 = 1000.0;

/// What a remote rig's clock servo does. Rates are the servo's, the remote rig against this
/// rig, ppm (positive: the remote rig runs fast); `phase_sd` the larger of the servo's
/// modelled phase sd and its measured stamp scatter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TrackingMode {
    /// Not yet placing the remote rig's samples from its stamps.
    Acquiring,
    /// Acquired; the rate not yet clear of the floor.
    Deciding {
        /// ppm.
        rate_ppm: f64,
    },
    /// Acquired, not engaged: under the floor, or beyond the resampler's range.
    NotTracked {
        /// ppm.
        rate_ppm: f64,
    },
    /// Engaged, the rate beyond the resampler's ±1000 ppm: steps are clamped.
    Saturated {
        /// ppm.
        rate_ppm: f64,
    },
    /// Engaged: the remote rig's samples are resampled onto this rig's clock.
    Tracking {
        /// ppm.
        rate_ppm: f64,
        /// The phase's uncertainty over minutes.
        phase_sd: Seconds,
    },
    /// Engaged, no stamps for a while: held on the last rate.
    Coasting {
        /// ppm.
        rate_ppm: f64,
        /// The phase's uncertainty over minutes.
        phase_sd: Seconds,
        /// Since the last stamp.
        since_stamp: Seconds,
    },
    /// Engaged, its stamps set aside for a minute after they jumped against the servo's
    /// line: the servo coasts on its last rate, and the inputs are taken by count meanwhile.
    SetAside {
        /// ppm.
        rate_ppm: f64,
    },
}

/// The relation between two rigs' clocks. *Tracked* claims only that this rig re-times the
/// remote rig's samples onto its own clock from both rigs' capture stamps: the phase over
/// minutes is as good as those stamps, the constant offset between the rigs unmeasured.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PeerRelation {
    /// Less than a minute of stream since it started or re-anchored.
    Measuring,
    /// Both system clocks synced, both rigs' own clock lines within ±2 ppm, and the cross-rig
    /// rate within the bounds of its feed: on the joined feed ±3 ppm over 40 s and ±2 ppm over
    /// a minute; on the standing feed the same until its ten-minute window counts, then those
    /// widened by what the marks' spread can put on each window, with the ten-minute window
    /// held to ±2 ppm ([`CrossRule`]).
    Agree,
    /// The rates differ beyond those bounds. On the joined feed held until a minute clean; on
    /// the standing feed held by the minutes behind it, and when the ten-minute window read
    /// beyond, until it has read within for over a whole window.
    NotLocked {
        /// Why.
        reason: NotLockedReason,
    },
    /// The rates differ, and this rig resamples the remote rig's stream onto its own
    /// sample clock, steered by both rigs' capture stamps.
    Tracked,
    /// The evidence cannot say.
    CantTell {
        /// Why.
        reason: CantTellReason,
    },
    /// The operator states that both interfaces run on one sample clock
    /// ([`RigPeer::shared_clock`]): stated, not judged. What the pair's timing measures is
    /// still told ([`PeerClock::ppm`]), but nothing of it is judged, tracked or gated; the
    /// remote rig's inputs are placed by sample count. Only what is a fact rather than a
    /// measurement still shows: another nominal rate, or nothing to join.
    SharedClock,
}

/// Why two rigs read not locked.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotLockedReason {
    /// The two sample clocks differ, seen through the two system clocks.
    CrossRate {
        /// Remote against this rig, ppm.
        ppm: f64,
        /// Over this window.
        over: Seconds,
    },
    /// One rig's interface runs off its own disciplined host clock.
    OwnClock {
        /// Which rig.
        rig: RigId,
        /// Its rate against its system clock, ppm.
        ppm: f64,
    },
    /// The two streams run at different nominal rates.
    OtherRate {
        /// The remote rig's, Hz.
        theirs_hz: u32,
        /// This rig's, Hz.
        ours_hz: u32,
    },
}

/// Why the relation cannot be told.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CantTellReason {
    /// A rig's system time is not corrected ([`SystemClock::correction`](super::SystemClock::correction)).
    SystemClockUnsynced {
        /// Which rig.
        rig: RigId,
        /// Why, as its kernel states it.
        why: super::NotCorrectedWhy,
    },
    /// A rig's OS states nothing about its system clock (macOS, Windows).
    SystemClockNotStated {
        /// Which rig.
        rig: RigId,
    },
    /// A rig's sample clock is measured against its own crystal, not its system clock.
    NotAgainstSystemClock {
        /// Which rig.
        rig: RigId,
    },
    /// The source stamps no capture times (ASIO).
    NoCaptureStamps,
    /// The two system clocks disagree by more than the link offset allows.
    ClocksDisagree {
        /// By at least this much, how far outside the link offset the audio fell
        /// (positive: the source's ahead).
        by: Seconds,
    },
    /// The two system clocks agree again, but the inputs are still placed on arrival from
    /// when they disagreed: they re-anchor on system time once the clocks have agreed for a
    /// while.
    ClocksAgreeAgain,
    /// No audio from the remote rig.
    NoAudio,
    /// The remote rig's levels frames carry no timing marks (its capture is not stamped or
    /// its stamps are not yet on its system clock), or none came for a while.
    NoMarks,
    /// A rig has no audio stream, so no sample clock to relate.
    NoStream {
        /// Which rig.
        rig: RigId,
    },
    /// The link to the remote rig is not up.
    LinkDown,
    /// The remote rig's timing marks arrive later than the link offset allows: the network
    /// holds them, or its system clock is behind this rig's; their age alone cannot tell
    /// which.
    MarksLate {
        /// By at least this much past the link offset.
        by: Seconds,
    },
    /// The levels-fed figure did not stay on one side of the rule, with one sign, over the
    /// minutes a verdict needs: near the bound, or system clocks too noisy to tell.
    NotSteady {
        /// The least and the greatest minute's figure, ppm: the cross-rig rate (the other
        /// rig's sample clock against this rig's), or with `line` that rig's own line.
        low: f64,
        high: f64,
        /// Whose own line (its interface against its system clock) came and went beyond
        /// the rule while the cross-rig figure stayed within it; `None`: the cross-rig
        /// figure is what was not steady.
        line: Option<RigId>,
    },
    /// Holes in the remote rig's timing marks keep every minute from closing: no figure
    /// over a whole minute to judge.
    MarksKeepBreaking,
    /// A tracked rig's clock servo has not placed its samples from its stamps for a minute.
    NotAcquired {
        /// The tracked rig.
        rig: RigId,
    },
    /// A tracked rig's capture stamps stopped coming over a minute ago: its frames carry no
    /// capture time on system time, or this rig's own stamp line is missing.
    StampsStopped {
        /// Whose stamps.
        rig: RigId,
    },
    /// A tracked rig's capture stamps jumped against the servo's line and stayed off, the
    /// cause not told: a system clock on either rig stepped (a step on either moves the
    /// stamps alike), a sample clock changed rate faster than the servo follows, or the
    /// rig's stream gap went unseen (its frame lost on the link). Its stamps are set aside
    /// for a minute, until the stamp lines hold none of it; where they place its capture
    /// before this rig's stream began, its inputs then re-anchor.
    StampsStepped {
        /// The tracked rig.
        rig: RigId,
    },
    /// A tracked rig's clock servo steers at the resampler's limit: its placement is still
    /// moving toward its stamps.
    ServoSaturated {
        /// The tracked rig.
        rig: RigId,
    },
    /// A tracked rig's clock servo places its samples outside the audio this rig holds of
    /// it (before what it retains, or ahead of what arrived): its stamps and its audio
    /// disagree by more than the link offset and the retained audio span. Its inputs
    /// re-anchor on their own after 20 s of it, each further re-anchor of the source's run
    /// waiting twice as long (an hour at most) until ten clean minutes refill it.
    NotPlaced {
        /// The tracked rig.
        rig: RigId,
    },
}

/// A transfer function with one channel on this rig and one on a remote rig
/// (`docs/design/remote-inputs.md` §3.3–§3.4): it averages only while the clocks between the
/// rigs agree, and says what happened to its delay when they did not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrossRigTransfer {
    /// The measurement.
    pub meas: MeasId,
    /// The remote rig.
    pub rig: RigId,
    /// Which of its channels is the remote rig's.
    pub side: RemoteSide,
    /// Averaging, or why not.
    pub state: CrossTfState,
    /// How its remote input is placed, or was last: on arrival its delay holds the network's
    /// transit too. `None` before the first frame.
    pub anchor: Option<Anchor>,
    /// What the delay did after the last stop; kept a minute once settled, and until the
    /// operator answers while it waits for them.
    pub relock: Option<Relock>,
    /// The remote input slipped in the last minute and the delay moved with it.
    pub slip: Option<DelaySlip>,
    /// Samples of the remote input that never arrived in the last minute (late, lost or
    /// slipped): each restarted the averages; `None`: none.
    pub gaps: Option<GapsSeen>,
    /// A steady drift of the tracked delay above 0.05 ms a minute over 2 minutes: per minute
    /// (positive: growing). A cue, never a refusal: a warm path drifts too.
    pub delay_drift: Option<Seconds>,
    /// The remote input was late twice inside one settle span of this measurement: the link
    /// offset is too small for it to ever settle.
    pub late: bool,
}

/// The remote channel of a cross-rig transfer function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSide {
    /// Its reference.
    Reference,
    /// Its measurement input.
    Measurement,
}

/// Whether a cross-rig transfer function averages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CrossTfState {
    /// The clocks agree: it averages.
    Running,
    /// It does not average.
    Stopped {
        /// Why: the relation between the rigs.
        why: StopWhy,
        /// It shows the result it had before the first window that failed; `false`: none.
        held: bool,
    },
}

/// Why a cross-rig transfer function does not average.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopWhy {
    /// The clocks are being measured (less than a minute of stream).
    Measuring,
    /// The clocks are not locked.
    NotLocked,
    /// The evidence cannot say whether they are.
    CantTell,
    /// The operator states one shared clock, so nothing is judged: the remote input is
    /// being placed against this rig's.
    Placing,
}

/// The averages restarted after a stop; what became of the delay.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relock {
    /// How long it was stopped.
    pub after: Seconds,
    /// Why it stopped (the first reason of the passage).
    pub from: StopWhy,
    /// The delay since.
    pub outcome: RelockOutcome,
}

/// The delay after a stop: the rate returns when the clocks relock, an offset slid in the
/// meantime does not.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RelockOutcome {
    /// Tracking is finding it again from the held delay.
    Tracking,
    /// Tracking agreed on it again.
    Tracked {
        /// The arrival now.
        delay: Seconds,
        /// The arrival held through the stop.
        was: Seconds,
    },
    /// Tracking found it ambiguous: the operator's pick is asked (`delay.awaiting_pick`).
    Ambiguous,
    /// Tracking is off: the delay may have moved and is not touched until a find runs.
    FindAgain,
}

/// A slip of the remote input under a cross-rig transfer function: its delay moved by
/// exactly the slip.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelaySlip {
    /// The delay's move (positive: later).
    pub by: Seconds,
}

/// The gaps of the remote input under a cross-rig transfer function over the last minute of
/// its audio: a span of samples another rig's stream never delivered, counted once however
/// many blocks it crosses.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GapsSeen {
    /// Spans.
    pub spans: u32,
    /// Audio missing in them, summed.
    pub missing: Seconds,
}
