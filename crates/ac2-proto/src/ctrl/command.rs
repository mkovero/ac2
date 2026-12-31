//! Every ctrl command and its wire name, mutation flag and lease token.

mod delay;
mod generator;
mod import;
mod meas;
mod meta;
mod role;
pub use role::op_allowed;
mod run;
mod sim;
mod spl;
mod walk;

pub use delay::{DelayFindArgs, DelayInsertArgs, DelayNudgeArgs, DelaySetArgs, DelayTrackArgs};
pub use generator::{GenArmArgs, GenMaxLevelArgs, GenSettingsArgs};
pub use import::{CalCurveImportArgs, CalSplElectricalArgs, TraceImportArgs, TraceTargetArgs};
pub use meas::{
    MeasCoherenceMaskArgs, MeasHoldClearArgs, MeasPhaseReferenceArgs, MeasPolarityArgs,
    MeasVisibleArgs,
};
pub use run::{DynamicsEnvelopeArgs, DynamicsRunArgs, LevelStepsRunArgs, SweepRunArgs};
pub use sim::{SimFitArgs, SimMapArgs, SimRunArgs};
pub use spl::{SplBandHistoryGetArgs, SplBandLogGetArgs};
pub use walk::{
    WalkCaptureArgs, WalkDeleteArgs, WalkGotoArgs, WalkNewArgs, WalkRedoArgs, WalkSkipArgs,
    WalkSwapArgs, WalkUpdateArgs,
};

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use crate::grid::GridId;
use crate::model::{
    ArtnetTarget, AverageMethod, BackendKind, Ballistic, CalRef, ClientRole, ColourFamily,
    CorrelationWindow, DelayReference, Detach, DeviceId, DmxLevel, ExportFormat, GenKey, GenWhich,
    InputSetup, MeasConfig, MicCurveId, NetBind, OscMessage, OutputSetup, OwnedTraces, Pair,
    PaneLayout, PlanSpec, PreviewInput, RecordRequest, RecordingRef, ReplayPace, RigPeer,
    SacnTarget, SessionRef, SplLogWhich, StreamConfig, TraceEdit,
};
use crate::units::{
    Blob, ClientInstance, Db, DbSpl, Dbfs, Dbtp, Hz, LeaseToken, Lufs, MeasId, Rev, RigId, Seconds,
    TraceId, TransferId, Volts,
};

/// Every command. Wire: `{"op": "<group>.<name>", "args": {…}}`; `args` is absent for
/// commands without arguments.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "args", deny_unknown_fields)]
pub enum Command {
    /// Version handshake; the first request of every connection.
    #[serde(rename = "hello")]
    Hello {
        /// Client software name and version, for logs; decoded one line, at most
        /// [`crate::printable::MAX_CLIENT_CHARS`] characters.
        #[serde(deserialize_with = "crate::printable::client_string")]
        client: String,
    },

    // -- stream ------------------------------------------------------------------------
    /// List the daemon's backends and their devices.
    #[serde(rename = "stream.devices")]
    StreamDevices,
    /// Meter every input of a device without opening a stream on it: capture only, the
    /// outputs are never opened. Naming the same device again keeps the preview open;
    /// another device replaces it. Closed by `stream.preview_stop`, `stream.open`,
    /// `stream.detect_loopback` or when not renewed within `expires_in_ms`. The declared
    /// kinds and pairs of the device's inputs travel back in the preview frames' meta so the
    /// rows can be labelled; the meters themselves read dBFS.
    #[serde(rename = "stream.preview")]
    StreamPreview {
        /// Backend.
        backend: BackendKind,
        /// Device.
        device: DeviceId,
        /// What is on the inputs (undeclared inputs are microphones).
        inputs: Vec<PreviewInput>,
        /// Pairs among them; the rules of `stream.inputs` apply.
        pairs: Vec<Pair>,
    },
    /// Close the preview.
    #[serde(rename = "stream.preview_stop")]
    StreamPreviewStop,
    /// Open a device's driver control panel on the daemon's machine (ASIO: rate, buffer,
    /// clock, routing). Answered once shown, or after a short wait while a modal panel stays
    /// open. A change there may reopen the stream at the driver's new settings
    /// (`StopCause::DriverReset`, `OpenStream::driver_change`). `unsupported` without one.
    #[serde(rename = "stream.control_panel")]
    StreamControlPanel {
        /// Backend.
        backend: BackendKind,
        /// Device.
        device: DeviceId,
    },
    /// Play a short band-limited noise burst at `level` on `output` of `output_device` and
    /// find the input of `input_device` it returns on (the same device, or two of one
    /// backend). Needs the stimulus lease and an explicit level; refused while the stimulus
    /// is firing.
    #[serde(rename = "stream.detect_loopback")]
    StreamDetectLoopback {
        /// Lease.
        lease_token: LeaseToken,
        /// Backend.
        backend: BackendKind,
        /// Device listened on.
        input_device: DeviceId,
        /// Device the burst plays on.
        output_device: DeviceId,
        /// Output to play the burst on (zero-based).
        output: u16,
        /// RMS level of the burst, always typed by the operator: there is no default level.
        level: Dbfs,
    },
    /// Open the audio I/O (new epoch).
    #[serde(rename = "stream.open")]
    StreamOpen {
        /// Configuration.
        config: StreamConfig,
    },
    /// Close the audio I/O (new epoch).
    #[serde(rename = "stream.close")]
    StreamClose,
    /// Current stream.
    #[serde(rename = "stream.status")]
    StreamStatus,
    /// Set the kind (and a mic's name and active curve) of the listed inputs (others
    /// unchanged) and the pairs among all inputs (the whole list). A chosen curve must be
    /// stored for the row's mic (unless the row is unchanged). Refused by name: a pair of two
    /// kinds, of an input twice or with itself, or of an input the stream does not capture;
    /// a row's `pair` side is set from the pair list. Last write wins.
    #[serde(rename = "stream.inputs")]
    StreamInputs {
        /// Rows to upsert, one per channel.
        inputs: Vec<InputSetup>,
        /// Every pair.
        pairs: Vec<Pair>,
    },
    /// Set or clear the labels of the listed outputs (others unchanged). Kept by the daemon
    /// with the rig's settings.
    #[serde(rename = "stream.outputs")]
    StreamOutputs {
        /// Rows to upsert, one per channel; a `None` label clears it.
        outputs: Vec<OutputSetup>,
    },

    // -- gen (Q6 lease) -----------------------------------------------------------------
    /// Acquire a stimulus lease of this client's own: liveness only, never refused, takes
    /// nothing from anyone. A lease belongs to one client instance: acquiring again
    /// replaces only the earlier lease of the same connection identity and `instance`.
    #[serde(rename = "gen.acquire")]
    GenAcquire {
        /// The calling process's instance, random per process.
        instance: ClientInstance,
    },
    /// Arm ([`GenArmArgs`]).
    #[serde(rename = "gen.arm")]
    GenArm(GenArmArgs),
    /// Fire the armed live generator `gen` with what it holds: carries nothing to play, so
    /// a fire can never play anything but what was armed. `refused` (detail `not_armed`)
    /// unless `gen` is armed; `refused` on a run's generator, which `sweep.run` /
    /// `dynamics.run` fire, and while a loopback detection's burst plays. Refreshes the
    /// lease. `detach`: a measurement's generator plays on with no client attached, until
    /// `gen.stop` or the time it names (the daemon then stops it); `refused` for an ad-hoc
    /// generator, which lives with its lease.
    #[serde(rename = "gen.fire")]
    GenFire {
        /// Lease.
        lease_token: LeaseToken,
        /// The generator.
        r#gen: GenKey,
        /// Played detached from the firing client; `None`: under the lease's gate.
        detach: Option<Detach>,
    },
    /// Change the armed or firing ad-hoc generator's spec ([`GenSettingsArgs`]).
    #[serde(rename = "gen.settings")]
    GenSettings(GenSettingsArgs),
    /// Refresh the lease.
    #[serde(rename = "gen.refresh")]
    GenRefresh {
        /// Lease.
        lease_token: LeaseToken,
    },
    /// Stop, disarm and release.
    #[serde(rename = "gen.release")]
    GenRelease {
        /// Lease.
        lease_token: LeaseToken,
    },
    /// Fade out and disarm the generators `which` names (`all`: every one, and a
    /// loopback detection's burst); no lease needed, any client may stop any generator.
    #[serde(rename = "gen.stop")]
    GenStop {
        /// Which.
        which: GenWhich,
    },
    /// Set the max level ([`GenMaxLevelArgs`]).
    #[serde(rename = "gen.max_level")]
    GenMaxLevel(GenMaxLevelArgs),

    // -- rig / osc / artnet -------------------------------------------------------------
    /// Set where OSC cues go (`rig.osc_target`), or stop sending (`None`). Kept by the
    /// daemon across restarts.
    #[serde(rename = "osc.target")]
    OscTarget {
        /// The `rig.rev` the edit was made on; another is refused with `conflict`.
        base: Rev,
        /// An IP literal and port (no name lookup); `None`: send nowhere.
        #[serde(with = "crate::model::opt_addr")]
        addr: Option<SocketAddr>,
    },
    /// Send one message to the OSC target now, to check the receiver (setup). Refused
    /// (`invalid`) without a target; `append_level` appends 0 dB SPL.
    #[serde(rename = "osc.test")]
    OscTest {
        /// Message.
        msg: OscMessage,
    },
    /// Set where the rig's Art-Net universe goes (`rig.artnet_target`), or stop sending
    /// (`None`). Kept by the daemon across restarts.
    #[serde(rename = "artnet.target")]
    ArtnetTarget {
        /// The `rig.rev` the edit was made on; another is refused with `conflict`.
        base: Rev,
        /// Address and universe; `None`: send nowhere.
        target: Option<ArtnetTarget>,
    },
    /// Set where the Art-Net universe's frame also goes as sACN (`rig.sacn_target`), or end
    /// that stream (`None`), on `base` (`conflict` otherwise). Kept across restarts.
    #[serde(rename = "sacn.target")]
    SacnTarget {
        /// The `rig.rev` the edit was made on; another is refused with `conflict`.
        base: Rev,
        /// Receiver or multicast interface, universe and priority; `None`: send nowhere.
        target: Option<SacnTarget>,
    },
    /// Set how long the DMX channels take to move to a new cue frame (`rig.artnet_fade`), on
    /// every DMX output (Art-Net and sACN), 0–60 s, 0: they jump; out of range or not finite
    /// is refused (`invalid`). Kept by the daemon across restarts.
    #[serde(rename = "artnet.fade")]
    ArtnetFade {
        /// The `rig.rev` the edit was made on; another is refused with `conflict`.
        base: Rev,
        /// Fade time.
        seconds: Seconds,
    },
    /// Send one frame with these levels merged over the cue frame (each channel at the
    /// higher of the two) to every DMX target (Art-Net, sACN) now, to find a fixture's
    /// channels while the cue lights stay. The cue frame comes back after a few seconds, or
    /// at once when a cue changes state. Refused (`invalid`) without any target.
    #[serde(rename = "artnet.test")]
    ArtnetTest {
        /// Levels.
        channels: Vec<DmxLevel>,
    },
    /// Whether the daemon reopens the last stream's device capture-only when it starts,
    /// so the rig measurements meter with no client connected (`rig.monitor_at_start`).
    #[serde(rename = "rig.monitor_at_start")]
    RigMonitorAtStart {
        /// The `rig.rev` the edit was made on; another is refused with `conflict`.
        base: Rev,
        /// On or off.
        on: bool,
    },
    /// Whether the daemon reopens, when it starts, the stream a client had open when it
    /// stopped (`rig.resume_stream`: outputs, loopback, remote inputs and all), with the
    /// generator disarmed, so the restored measurements run with no client connected
    /// (`rig.resume_stream_at_start`). Turned on with a client's stream open, that stream is
    /// the one kept; turning it on opens nothing; turned off, the kept stream is forgotten.
    #[serde(rename = "rig.resume_stream_at_start")]
    RigResumeStreamAtStart {
        /// The `rig.rev` the edit was made on; another is refused with `conflict`.
        base: Rev,
        /// On or off.
        on: bool,
    },
    /// Set the rig's programme-meter settings (`rig.levels`): bar ballistic, correlator
    /// window, over threshold, correlation gate, loudness target; `None` keeps a value. Every
    /// detector runs all the time, so a change reads settled at once. A threshold outside
    /// −20 … +6 dBTP, a gate outside −120 … 0 dBFS, a target outside −36 … −5 LUFS, or any
    /// not finite, is `invalid`. Kept by the daemon across restarts.
    #[serde(rename = "levels.set")]
    LevelsSet {
        /// The `rig.rev` the edit was made on; another is refused with `conflict`.
        base: Rev,
        /// What the bars read. Under `momentary` / `short_term` each input's `ppm` / `max`
        /// are its true peak in dBTP and the bars read the frame's `loudness`.
        ballistic: Option<Ballistic>,
        /// The correlator's window.
        correlation_window: Option<CorrelationWindow>,
        /// The over threshold.
        over_threshold: Option<Dbtp>,
        /// The correlation gate.
        correlation_gate: Option<Dbfs>,
        /// The loudness target.
        loudness_target: Option<Lufs>,
    },
    /// Clear the max hold of every ballistic and the over count of `channels` (device
    /// inputs; empty: every captured input), on the stream meters and the preview alike.
    /// No state changes: the next meter frame carries the cleared values.
    #[serde(rename = "levels.reset")]
    LevelsReset {
        /// Device input channels; empty = all.
        channels: Vec<u16>,
    },

    // -- meas ---------------------------------------------------------------------------
    /// Create a measurement.
    #[serde(rename = "meas.create")]
    MeasCreate {
        /// Configuration.
        config: MeasConfig,
    },
    /// Replace a measurement's configuration.
    #[serde(rename = "meas.update")]
    MeasUpdate {
        /// Measurement.
        meas: MeasId,
        /// The measurement's `edit_rev` the edit was made on; another (its configuration
        /// was changed since, by anyone) is refused with `conflict` (`stale_meas`), and the
        /// client re-reads it.
        base: Rev,
        /// New configuration.
        config: MeasConfig,
    },
    /// Choose the colour family a measurement's curves are drawn in (`None`: the one its
    /// id gives). Its job and config rev go on. Refused for a math trace, which takes its
    /// owner's. Last write wins; it leaves `edit_rev`.
    #[serde(rename = "meas.colour")]
    MeasColour {
        /// Measurement.
        meas: MeasId,
        /// Family, or `None` for the automatic one.
        colour: Option<ColourFamily>,
    },
    /// Set the panes a client shows while the measurement is selected, or clear them
    /// (`None`). Its job and config rev go on. Last write wins; it leaves `edit_rev`.
    #[serde(rename = "meas.layout")]
    MeasLayout {
        /// Measurement.
        meas: MeasId,
        /// Layout, or `None` for none of its own.
        layout: Option<PaneLayout>,
        /// The client's first screen for a measurement that had no layout, stored so every
        /// client brings the same panes: no operator's change, so a session with no unsaved
        /// changes still has none after it (it is kept by autosave all the same).
        automatic: bool,
    },
    /// Set the display offset of the measurement's live curves, wherever they are drawn.
    /// Its job and config rev go on. Last write wins; it leaves `edit_rev`.
    #[serde(rename = "meas.offset")]
    MeasOffset {
        /// Measurement.
        meas: MeasId,
        /// Offset, finite and at most [`crate::model::Measurement::OFFSET_MAX_DB`] either way.
        offset: Db,
    },
    /// Set a transfer measurement's live-curve polarity ([`MeasPolarityArgs`]).
    #[serde(rename = "meas.polarity")]
    MeasPolarity(MeasPolarityArgs),
    /// Set a transfer measurement's coherence mask ([`MeasCoherenceMaskArgs`]).
    #[serde(rename = "meas.coherence_mask")]
    MeasCoherenceMask(MeasCoherenceMaskArgs),
    /// Set a transfer measurement's phase reference ([`MeasPhaseReferenceArgs`]).
    #[serde(rename = "meas.phase_reference")]
    MeasPhaseReference(MeasPhaseReferenceArgs),
    /// Show or hide a measurement's live curves ([`MeasVisibleArgs`]).
    #[serde(rename = "meas.visible")]
    MeasVisible(MeasVisibleArgs),
    /// Delete a measurement, and say what becomes of the stored traces and math traces
    /// it owns. Refused while a math trace that stays computes from it or from a trace
    /// deleted with it, and while a run of it (a sweep measurement) plays.
    #[serde(rename = "meas.delete")]
    MeasDelete {
        /// Measurement.
        meas: MeasId,
        /// Its stored traces and math traces: kept (moved to the imported group) or deleted.
        traces: OwnedTraces,
    },
    /// Edit a measurement's EQ what-if sets (transfer and sweep measurements). Its job and
    /// config rev go on; replies with the measurement. A `put` names the set's rev it was
    /// made on; every other edit is last write wins. None moves `edit_rev`.
    #[serde(rename = "meas.eq")]
    MeasEq {
        /// Measurement.
        meas: MeasId,
        /// The edit.
        edit: crate::model::EqEdit,
    },
    /// Start the job (refused for a sweep measurement: `sweep.run` plays it).
    #[serde(rename = "meas.start")]
    MeasStart {
        /// Measurement.
        meas: MeasId,
    },
    /// Stop the job.
    #[serde(rename = "meas.stop")]
    MeasStop {
        /// Measurement.
        meas: MeasId,
    },
    /// Reset averages.
    #[serde(rename = "meas.reset")]
    MeasReset {
        /// Measurement.
        meas: MeasId,
    },
    /// Start one of a measurement's holds over ([`MeasHoldClearArgs`]).
    #[serde(rename = "meas.hold_clear")]
    MeasHoldClear(MeasHoldClearArgs),

    // -- delay --------------------------------------------------------------------------
    /// Run the delay finder ([`DelayFindArgs`]).
    #[serde(rename = "delay.find")]
    DelayFind(DelayFindArgs),
    /// Apply a finder result ([`DelayInsertArgs`]).
    #[serde(rename = "delay.insert")]
    DelayInsert(DelayInsertArgs),
    /// Set the delay explicitly ([`DelaySetArgs`]).
    #[serde(rename = "delay.set")]
    DelaySet(DelaySetArgs),
    /// Move the applied delay ([`DelayNudgeArgs`]).
    #[serde(rename = "delay.nudge")]
    DelayNudge(DelayNudgeArgs),
    /// Enable or disable tracking ([`DelayTrackArgs`]).
    #[serde(rename = "delay.track")]
    DelayTrack(DelayTrackArgs),

    // -- trace --------------------------------------------------------------------------
    /// Capture the live result into a trace.
    #[serde(rename = "trace.capture")]
    TraceCapture {
        /// Source measurement.
        meas: MeasId,
        /// Name.
        name: String,
        /// Slot 1…9 to put the trace in (taken from any trace holding it).
        slot: Option<u8>,
    },
    /// List trace metadata.
    #[serde(rename = "trace.list")]
    TraceList,
    /// Get one trace's data.
    #[serde(rename = "trace.get")]
    TraceGet {
        /// Trace.
        trace: TraceId,
        /// The coherence masks to read its peaks and dips under, one set each
        /// ([`TracePeaks::blank_below`](crate::model::TracePeaks::blank_below)), at most
        /// [`TraceData::PEAK_MASKS`](crate::model::TraceData::PEAK_MASKS); empty: no peaks.
        peaks: Vec<Option<f32>>,
    },
    /// Replace a trace's editable properties (the whole value: last write wins).
    #[serde(rename = "trace.update")]
    TraceUpdate {
        /// Trace.
        trace: TraceId,
        /// New properties.
        edit: TraceEdit,
    },
    /// Delete a trace.
    #[serde(rename = "trace.delete")]
    TraceDelete {
        /// Trace.
        trace: TraceId,
    },
    /// Average traces into a new trace.
    #[serde(rename = "trace.average")]
    TraceAverage {
        /// Inputs.
        traces: Vec<TraceId>,
        /// Method.
        method: AverageMethod,
        /// Phase reference.
        reference: DelayReference,
        /// Name of the result.
        name: String,
    },
    /// Import a file the client uploaded in chunks (`file.upload_begin`), so one of any size
    /// arrives, as an export leaves; the upload is used up whether it succeeds or not.
    #[serde(rename = "trace.import")]
    TraceImport(TraceImportArgs),
    /// Generate a target curve as a new target trace (`trace.import` of a target, without a
    /// file), listed under `owner`. Refused (`invalid`) for parameters
    /// [`TargetCurve::check`] refuses, and for an owner `trace.import` refuses.
    #[serde(rename = "trace.target")]
    TraceTarget(TraceTargetArgs),
    /// Apply a curve of the mic library to a stored trace, or remove the one applied
    /// (`curve: None`). A display edit: the stored columns stay as measured
    /// ([`TraceMeta::mic_curve`](crate::model::TraceMeta::mic_curve), a crosstalk input's
    /// [`CrosstalkCurve::mic_curve`](crate::model::CrosstalkCurve::mic_curve)). Refused for
    /// columns that already carry a curve (captured with one) and for targets.
    #[serde(rename = "trace.mic_curve")]
    TraceMicCurve {
        /// Trace.
        trace: TraceId,
        /// Whose mic: a sweep trace's measurement input or one of its crosstalk inputs;
        /// `None`: the trace's own input.
        input: Option<u16>,
        /// The curve to apply; `None` removes.
        curve: Option<MicCurveId>,
    },
    /// Export a trace.
    #[serde(rename = "trace.export")]
    TraceExport {
        /// Trace.
        trace: TraceId,
        /// Format.
        format: ExportFormat,
    },

    // -- cal ----------------------------------------------------------------------------
    /// Calibrate an input against an acoustic calibrator.
    #[serde(rename = "cal.spl")]
    CalSpl {
        /// Input channel.
        channel: u16,
        /// Mic name.
        mic: String,
        /// Calibrator level.
        calibrator_level: DbSpl,
        /// Calibrator frequency.
        calibrator_freq: Hz,
    },
    /// Calibrate an input electrically: the operator measured `volts` (RMS) at the input
    /// while a steady tone of `freq` is on it; the daemon reads the input's level and
    /// stores `20·lg(V_FS / (S · 20 µPa))` with `V_FS = volts / 10^(level/20)` and the mic
    /// sensitivity `S` (`None`: the data-sheet value of `mic`'s curve files, when they
    /// state exactly one), loaded by `loading` when given: `S · Z_in / (Z_in + Z_out)`.
    #[serde(rename = "cal.spl_electrical")]
    CalSplElectrical(CalSplElectricalArgs),
    /// Import a mic curve file into the mic library as `mic`'s curve `label` (default:
    /// the angle the file names, `90°`, else its file stem); a curve with that label is
    /// replaced. With `input`, that input's mic name is set to `mic`, and the curve becomes
    /// its active one when it is the mic's only curve.
    #[serde(rename = "cal.curve_import")]
    CalCurveImport(CalCurveImportArgs),
    /// Rename a curve; inputs that chose it follow.
    #[serde(rename = "cal.curve_rename")]
    CalCurveRename {
        /// The curve.
        curve: MicCurveId,
        /// New label.
        label: String,
    },
    /// Delete a curve. Inputs that chose it keep the label and say it is not stored.
    #[serde(rename = "cal.curve_delete")]
    CalCurveDelete {
        /// The curve.
        curve: MicCurveId,
    },
    /// Calibrate a line input: the operator feeds it a steady tone and measures `volts`
    /// (RMS) there; the daemon reads the tone's level `L` as `cal.spl_electrical` does
    /// (refused without signal, clipped or unsteady) and stores `V_FS = volts / 10^(L/20)`
    /// under the open stream's input device. A `line` input only.
    #[serde(rename = "cal.line")]
    CalLine {
        /// Input channel.
        channel: u16,
        /// Voltage measured, RMS.
        volts: Volts,
    },
    /// List sensitivity and line calibrations and the mic library.
    #[serde(rename = "cal.list")]
    CalList,
    /// Delete a sensitivity or line calibration, on any device (no open stream needed).
    #[serde(rename = "cal.delete")]
    CalDelete {
        /// Entry.
        key: CalRef,
    },

    // -- spl ----------------------------------------------------------------------------
    /// Rows of an SPL meter's per-second log, from row number `from` (rows already dropped
    /// are skipped: the reply says where it starts), at most `max` (capped at
    /// [`crate::model::SplLogPage::MAX_ROWS`]).
    #[serde(rename = "spl.log_get")]
    SplLogGet {
        /// SPL measurement.
        meas: MeasId,
        /// Which log: the current one, or the one `spl.log_new` ended last.
        log: SplLogWhich,
        /// First row wanted.
        from: u64,
        /// Most rows wanted.
        max: u32,
    },
    /// Each Leq window of an SPL meter over a span of its current log, as the meter's job
    /// computed them and its `leq` frames carried them: the newest seconds one by one, or
    /// any span of the whole log at a resolution ([`crate::model::HistorySpan`]).
    #[serde(rename = "spl.history_get")]
    SplHistoryGet {
        /// SPL measurement.
        meas: MeasId,
        /// Which seconds, at which resolution.
        span: crate::model::HistorySpan,
    },
    /// Ends an SPL meter's log and starts a new one: the windows, their states, the alarms,
    /// the run clock and the total start over; the windows and limits are kept. The ended
    /// log stays readable (`spl.log_get` with `log: previous`) until the next `spl.log_new`
    /// of the meter, the meter's deletion or a daemon restart.
    #[serde(rename = "spl.log_new")]
    SplLogNew {
        /// SPL measurement.
        meas: MeasId,
    },
    /// Computes a transfer per band from the meter's mic to the place the band limits are
    /// for (`docs/design/band-leq.md`, *The transfer*) from the band levels of a steady test
    /// signal at FOH and at the place (`at_place`), and the place's background with the
    /// system silent, and stores it in the band meter of `meas` (which must have one); the
    /// reply is the updated measurement. Levels come from band logs or as typed values.
    #[serde(rename = "spl.band_transfer")]
    SplBandTransfer {
        /// SPL meter whose band meter gets the transfer.
        meas: MeasId,
        /// Band levels at FOH (the meter's own mic position).
        foh: crate::model::BandLevelSource,
        /// Band levels at the place the limits are for, the same signal.
        at_place: crate::model::BandLevelSource,
        /// The place's background, the system silent; `None`: every band unchecked.
        background: Option<crate::model::BandLevelSource>,
        /// The operator's name of the place ([`crate::model::BandTransferSet::place`]).
        place: String,
    },

    /// A span of an SPL meter's band log ([`SplBandLogGetArgs`]).
    #[serde(rename = "spl.band_log_get")]
    SplBandLogGet(SplBandLogGetArgs),
    /// Band windows of an SPL meter over a span of its current band log, as the meter's job
    /// computed them and its `band_leq` frames carried them ([`SplBandHistoryGetArgs`]).
    #[serde(rename = "spl.band_history_get")]
    SplBandHistoryGet(SplBandHistoryGetArgs),

    // -- sweep --------------------------------------------------------------------------
    /// Run a sweep measurement ([`SweepRunArgs`]).
    #[serde(rename = "sweep.run")]
    SweepRun(SweepRunArgs),

    // -- dynamics -----------------------------------------------------------------------
    /// Run a dynamics measurement ([`DynamicsRunArgs`]).
    #[serde(rename = "dynamics.run")]
    DynamicsRun(DynamicsRunArgs),
    /// A dynamics trace's step table, without the envelopes `trace.get` carries.
    #[serde(rename = "dynamics.table")]
    DynamicsTable { trace: TraceId },
    /// One step's envelopes of one measured input of a dynamics trace.
    #[serde(rename = "dynamics.envelope")]
    DynamicsEnvelope(DynamicsEnvelopeArgs),

    // -- alignment -----------------------------------------------------------------------
    /// Where two transfer curves, live or stored, overlap as they are displayed: the band an
    /// alignment of them is offered (`docs/design/alignment.md`).
    #[serde(rename = "align.overlap")]
    AlignOverlap {
        /// One.
        a: crate::model::Operand,
        /// The other.
        b: crate::model::Operand,
    },

    // -- level steps --------------------------------------------------------------------
    /// Run a level-steps measurement ([`LevelStepsRunArgs`]).
    #[serde(rename = "level_steps.run")]
    LevelStepsRun(LevelStepsRunArgs),

    // -- state, grid, file --------------------------------------------------------------
    /// Full state snapshot.
    #[serde(rename = "state.snapshot")]
    StateSnapshot,
    /// Events after `rev`, or `resync_required`.
    #[serde(rename = "state.since")]
    StateSince {
        /// Last applied rev.
        rev: Rev,
    },
    /// Grid definition.
    #[serde(rename = "grid.get")]
    GridGet {
        /// Grid.
        grid_id: GridId,
    },
    /// Save measurements and traces to a session on the daemon host; the working state then
    /// belongs to it, with no unsaved changes. An existing session other than the working
    /// state's own is refused (`conflict`, `session_exists`) unless `overwrite`.
    #[serde(rename = "file.save")]
    FileSave {
        /// Where (`name` or `path`).
        session: SessionRef,
        /// Replace an existing session the working state does not belong to.
        overwrite: bool,
    },
    /// Replace measurements and traces with a saved session; always comes up disarmed with
    /// no generator owner, in a new stream epoch. Refused (`conflict`, `unsaved_changes`)
    /// while the working state has unsaved changes, unless `discard`; what it replaces is
    /// then kept for `file.recover`.
    #[serde(rename = "file.load")]
    FileLoad {
        /// Which.
        session: SessionRef,
        /// Replace unsaved changes.
        discard: bool,
    },
    /// Start an untitled session: every measurement and trace deleted (the audio I/O
    /// stays open). Guarded as `file.load`.
    #[serde(rename = "file.new")]
    FileNew {
        /// Replace unsaved changes.
        discard: bool,
    },
    /// Swap the working state with the one the last `file.new` / `file.load` replaced
    /// (`working.recover`), disarmed as `file.load`.
    #[serde(rename = "file.recover")]
    FileRecover,
    /// Import the trace files of a session — one of another format version too — into the
    /// working state through `trace.import`'s reader, file by file.
    #[serde(rename = "file.salvage")]
    FileSalvage {
        /// Which.
        session: SessionRef,
    },
    /// Sessions in the daemon's session directory.
    #[serde(rename = "file.list")]
    FileList,
    /// Start uploading a file of at most 1 GiB, spooled to the daemon's disk: a session
    /// archive (`.ac2session`) for `file.import`, `file.load` or `file.salvage`, or a trace
    /// file for `trace.import`. `refused` when the disk would keep less than 1 GiB free or
    /// the client's (2, a viewer's 1) or the daemon's (8) transfers are all under way.
    #[serde(rename = "file.upload_begin")]
    FileUploadBegin {
        /// The archive (or session folder) as the client names it: its path on the
        /// client's machine. A loaded upload's `working.origin` is `client` {this}.
        file: String,
        /// Size, bytes.
        bytes: u64,
        /// SHA-256 of the whole archive, hex; checked when the last byte arrives.
        sha256: String,
    },
    /// The next chunk of an upload, in order.
    #[serde(rename = "file.upload_chunk")]
    FileUploadChunk {
        /// Upload.
        transfer: TransferId,
        /// Where it starts: the bytes received so far.
        offset: u64,
        /// At most `chunk_bytes`.
        data: Blob,
    },
    /// Store a complete upload as a session in the daemon's session directory, without
    /// opening it. An existing one is refused (`session_exists`) unless `overwrite`.
    #[serde(rename = "file.import")]
    FileImport {
        /// Upload.
        transfer: TransferId,
        /// Session name.
        name: String,
        /// Replace an existing session.
        overwrite: bool,
    },
    /// Drop an upload not yet used up: its spool file is deleted, its slot freed (`ack`).
    #[serde(rename = "file.upload_abort")]
    FileUploadAbort { transfer: TransferId },
    /// Delete the saved session `name` (`ack`); refused while another file operation runs
    /// and for the session the working state belongs to.
    #[serde(rename = "file.delete")]
    FileDelete { name: String },
    /// Rename the saved session `name` to `to` (replies its `session_file`); never replaces
    /// one. The working state's origin follows. Refused while another file operation runs.
    #[serde(rename = "file.rename")]
    FileRename { name: String, to: String },
    /// Pack a session archive to download: the working state (`None`) or a saved session.
    #[serde(rename = "file.download_begin")]
    FileDownloadBegin {
        /// Which (`name` or `path`); `None`: the working state.
        session: Option<SessionRef>,
    },
    /// A chunk of a download: `chunk_bytes` from `offset` (less at the end).
    #[serde(rename = "file.download_chunk")]
    FileDownloadChunk {
        /// Download.
        transfer: TransferId,
        /// Where it starts.
        offset: u64,
    },
    /// Done with a download. `saved_as`: the client wrote the working state's archive to that
    /// file, which the working state then belongs to (clean unless changed since begun).
    #[serde(rename = "file.download_end")]
    FileDownloadEnd {
        /// Download.
        transfer: TransferId,
        /// The file written, as the client names it.
        saved_as: Option<String>,
    },

    // -- plan ---------------------------------------------------------------------------
    /// Save a room plan to the plan library (`plans/<name>.json` in the daemon's data
    /// directory), replacing the one of that name. Refused with the reason when the plan
    /// does not validate (*edge 3 crosses edge 6*); the name is a file name (letters,
    /// digits, ` `, `-`, `_`, `.`, not starting with `.`). Walks keep the session's copies.
    /// Last write wins.
    #[serde(rename = "plan.save")]
    PlanSave {
        /// The plan.
        plan: PlanSpec,
    },
    /// The plan library.
    #[serde(rename = "plan.list")]
    PlanList,
    /// Delete a plan from the library; the session's copies (its walks' plans) stay.
    #[serde(rename = "plan.delete")]
    PlanDelete {
        /// Plan name.
        name: String,
    },

    // -- walk ---------------------------------------------------------------------------
    /// Start a spatial walk through `points` of plan `plan` (the session's copy, else the
    /// library's, copied in). A live walk's `meas` are its transfer measurements, one per mic
    /// on its own input; a sweep walk's is its one sweep measurement, whose inputs are the
    /// mics (at most [`crate::model::WalkState::MAX_MICS`]). The points are grouped into steps
    /// placing every mic once, mics carried least between steps (`ac2_room::steps`). At the
    /// first step a live walk's averages reset and delay tracking turns on.
    #[serde(rename = "walk.new")]
    WalkNew(WalkNewArgs),
    /// Rename a walk and edit its points, matched by label: a point kept keeps its state,
    /// a new one is pending, and the points are grouped into steps again. A captured point
    /// keeps its place and its mic and cannot be removed (skip or redo it first). Last
    /// write wins.
    #[serde(rename = "walk.update")]
    WalkUpdate(WalkUpdateArgs),
    /// Go to a step of a walk ([`WalkGotoArgs`]).
    #[serde(rename = "walk.goto")]
    WalkGoto(WalkGotoArgs),
    /// Capture the current step of a walk ([`WalkCaptureArgs`]).
    #[serde(rename = "walk.capture")]
    WalkCapture(WalkCaptureArgs),
    /// Skip a point of a walk ([`WalkSkipArgs`]).
    #[serde(rename = "walk.skip")]
    WalkSkip(WalkSkipArgs),
    /// Redo a point of a walk ([`WalkRedoArgs`]).
    #[serde(rename = "walk.redo")]
    WalkRedo(WalkRedoArgs),
    /// Move the mics round between points of a walk's step ([`WalkSwapArgs`]).
    #[serde(rename = "walk.swap")]
    WalkSwap(WalkSwapArgs),
    /// Delete a walk ([`WalkDeleteArgs`]).
    #[serde(rename = "walk.delete")]
    WalkDelete(WalkDeleteArgs),

    // -- sim (docs/design/spatial-walk.md §7) ------------------------------------------------
    /// Simulate the plan's speakers at the receivers ([`SimRunArgs`]).
    #[serde(rename = "sim.run")]
    SimRun(SimRunArgs),
    /// Fit the absorption to a sweep walk's T20, then simulate ([`SimFitArgs`]).
    #[serde(rename = "sim.fit")]
    SimFit(SimFitArgs),
    /// Map the direct and early energy over the plan's zones ([`SimMapArgs`]).
    #[serde(rename = "sim.map")]
    SimMap(SimMapArgs),
    /// Stop the running simulation.
    #[serde(rename = "sim.cancel")]
    SimCancel,

    // -- rec ----------------------------------------------------------------------------
    /// Record inputs of the open stream to a raw capture file (f32 WAV / RF64 and a JSON
    /// sidecar) in the daemon's recording directory. One recording at a time; the reply is
    /// the started run, whose progress and end follow as `recording` events.
    #[serde(rename = "rec.start")]
    RecStart {
        /// What to record and its bounds.
        request: RecordRequest,
    },
    /// End the recording and finalise its file.
    #[serde(rename = "rec.stop")]
    RecStop,
    /// Recordings in the daemon's recording directory.
    #[serde(rename = "rec.list")]
    RecList,
    /// Delete a recording, its audio file and sidecar (`ack`); refused while it is being
    /// recorded or replayed.
    #[serde(rename = "rec.delete")]
    RecDelete { recording: RecordingRef },
    /// How the daemon serves clients (`ServerInfo`) and who may connect.
    #[serde(rename = "server.info")]
    ServerInfo,
    /// Turn the network listener on or off live; the stream and local clients run on.
    /// Local clients only; refused while `ac2d --listen` fixes it. Replies `server.info`.
    #[serde(rename = "server.network")]
    ServerNetwork {
        enabled: bool,
        /// Where to bind; `None` keeps the stored choice (first: every interface).
        bind: Option<NetBind>,
        /// Ctrl port, data on the next (not 0 or 65535); `None` keeps the stored one.
        port: Option<u16>,
    },
    /// Authorize a client key under `name` as an operator or a viewer, network on or off;
    /// written to the authorized-clients file. A name given again takes the new key and
    /// role, and its old connections drop. `invalid`: role `rig` (`auth.admit_rig`), or a
    /// name admitted as a rig.
    #[serde(rename = "auth.authorize")]
    AuthAuthorize {
        /// Name the client's requests will carry (1 … 64 characters, no spaces).
        name: String,
        /// The client's public key (Z85, 40 characters).
        key: String,
        /// What it may do.
        role: ClientRole,
    },
    /// Revoke the client key named `name`: its requests are refused at once,
    /// and it cannot connect again. A client cannot revoke its own key.
    #[serde(rename = "auth.revoke")]
    AuthRevoke {
        /// The authorized name.
        name: String,
    },
    /// Admit another rig's key as a rig, network on or off: it may then take this rig's captured
    /// inputs (`audio/` topics) and read `source.state`, and nothing else. The operator's app,
    /// authorized on both rigs, gives this rig the other's key. Removed with `auth.revoke`
    /// under `name`, which ends its stream at once.
    #[serde(rename = "auth.admit_rig")]
    AuthAdmitRig {
        /// The other rig's server public key (Z85, 40 characters): it connects with it.
        key: String,
        /// The other rig's identity.
        rig_id: RigId,
        /// The name its connections carry (1 … 64 characters, no spaces).
        name: String,
    },
    /// Remove another rig's admission by its identity: every key admitted as that rig
    /// (`auth.admit_rig`) goes, its stream ends at once; an app's key under the same name is
    /// never touched, whatever was authorized since.
    #[serde(rename = "auth.revoke_rig")]
    AuthRevokeRig {
        /// The admitted rig's identity.
        rig_id: RigId,
    },
    /// Pair with one more rig: this rig may take its inputs, at the address and with the key
    /// the app pinned for it. It takes the place of an entry for the same rig; a name another
    /// paired rig holds is `invalid` (unpair that rig first). The other paired rigs stay as
    /// they are (kept in the rig settings file).
    #[serde(rename = "rig.pair")]
    RigPair {
        /// The rig paired with.
        peer: RigPeer,
    },
    /// Unpair one rig: this rig no longer takes its inputs; the other paired rigs stay as
    /// they are.
    #[serde(rename = "rig.unpair")]
    RigUnpair {
        /// The paired rig's identity.
        rig_id: RigId,
    },
    /// State whether a paired rig's interface runs on this rig's sample clock (one word
    /// clock): stated, the pair's timing is neither judged nor gated, and its inputs are
    /// placed by sample count. A rig not paired is `not_found`.
    #[serde(rename = "rig.shared_clock")]
    RigSharedClock {
        /// The paired rig's identity.
        rig_id: RigId,
        /// The operator states the clock is shared.
        shared: bool,
    },
    /// What a rig taking this rig's inputs may know: its clocks with the stamp map, and its
    /// stream's rate and captured inputs with their setup and calibration.
    #[serde(rename = "source.state")]
    SourceState,
    /// Open a stream that plays a recording instead of a device (new epoch): its inputs
    /// are the recorded ones under their device numbers, it has no outputs, and the running
    /// measurements analyse it as they would the device. A replay never reopens itself: it
    /// stops after the last frame.
    #[serde(rename = "stream.replay")]
    StreamReplay {
        /// Which recording.
        recording: RecordingRef,
        /// How fast.
        pace: ReplayPace,
    },
}
