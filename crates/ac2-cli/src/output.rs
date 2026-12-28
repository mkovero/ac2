//! Output: one JSON document, JSON lines, or human tables; numbers via `ac2-scene` format.

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use ac2_proto::GridDef;
use ac2_proto::model::layout::{EntryRef, PaneContent, PaneEntry, RigRef};
use ac2_proto::model::{
    Autosave, AutosaveState, Availability, BackendInfo, CalEntry, CalState, CalStatus,
    DelayReference, DepthPolicy, LfWindow, MeasKind, Measurement, Mic, PeakMode, Polarity,
    RecordingEnd, RecordingFile, RecordingRun, SessionFile, SmoothingFraction, SmoothingMode,
    State, Stream, TimingState, TimingStatus, TraceData, TraceKind, TraceMeta, TraceSource,
};
use ac2_proto::units::{MeasId, WallNs};
use ac2_scene::format;
use ac2_scene::meas_list::state_text;
use ac2_scene::time::Freshness;
use comfy_table::{Table, presets};
use serde::Serialize;

use ac2_scene::remote_inputs::StreamInputNames;

mod inputs;
mod trace_out;
pub(crate) use inputs::{
    input_channels, input_kind_text, pair_kind, reference_long, reference_short,
};
pub use inputs::{inputs, inputs_json, kind_word, line_calibration, line_calibrations};
pub use trace_out::{crosstalk_mics, trace_columns, trace_meta, traces};

/// Output sink.
pub struct Out<'a> {
    /// `--json`.
    pub json: bool,
    /// Destination.
    pub w: &'a mut dyn Write,
    /// Reply warnings met on the way, in words; [`crate::run_reporting`] prints them on
    /// stderr once the command is done.
    pub warnings: Vec<String>,
    /// Notes the operator needs while the command still runs.
    pub notices: Notices,
}

/// Where notes go that the operator needs while a command still runs (a wait that would
/// otherwise look hung), not once it is done: stderr, or lines a test reads. Shared, since
/// a client callback that is `Send` writes them.
#[derive(Clone, Debug, Default)]
pub struct Notices(Option<Arc<Mutex<Vec<String>>>>);

impl Notices {
    /// Notes kept for [`Self::lines`] instead of printed.
    pub fn captured() -> Self {
        Self(Some(Arc::default()))
    }

    /// Prints `line` on stderr, or keeps it.
    pub fn say(&self, line: String) {
        match &self.0 {
            None => eprintln!("{line}"),
            Some(kept) => kept.lock().unwrap_or_else(|e| e.into_inner()).push(line),
        }
    }

    /// The lines kept so far.
    pub fn lines(&self) -> Vec<String> {
        self.0.as_ref().map_or_else(Vec::new, |kept| {
            kept.lock().unwrap_or_else(|e| e.into_inner()).clone()
        })
    }
}

impl std::fmt::Debug for Out<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Out").field("json", &self.json).finish()
    }
}

impl<'a> Out<'a> {
    /// A sink.
    pub fn new(json: bool, w: &'a mut dyn Write) -> Self {
        Self {
            json,
            w,
            warnings: Vec::new(),
            notices: Notices::default(),
        }
    }

    /// Prints `value` as pretty JSON, or the human text.
    pub fn emit<T: Serialize + ?Sized>(
        &mut self,
        value: &T,
        human: impl FnOnce() -> String,
    ) -> io::Result<()> {
        if self.json {
            let s = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
            writeln!(self.w, "{s}")
        } else {
            let h = human();
            if h.ends_with('\n') {
                write!(self.w, "{h}")
            } else {
                writeln!(self.w, "{h}")
            }
        }
    }

    /// One JSON line (live views).
    pub fn json_line<T: Serialize + ?Sized>(&mut self, value: &T) -> io::Result<()> {
        let s = serde_json::to_string(value).map_err(io::Error::other)?;
        writeln!(self.w, "{s}")?;
        self.w.flush()
    }
}

/// A table with the CLI's style.
pub fn table(header: &[&str]) -> Table {
    let mut t = Table::new();
    t.load_preset(presets::UTF8_HORIZONTAL_ONLY);
    t.set_header(header.iter().copied());
    t
}

/// `12.50 ms`.
pub fn ms(seconds: f64) -> String {
    format::ms(seconds, 2)
}

/// ` · avg FIFO 16 frames`, as the measurement list in the app says it; nothing when off.
fn spec_averaging(a: ac2_proto::model::SpecAveraging) -> String {
    match a {
        ac2_proto::model::SpecAveraging::Off => String::new(),
        a => format!(" · avg {}", ac2_scene::format::spec_averaging(a)),
    }
}

/// One-line description of what a measurement computes (inputs as `names` names them,
/// outputs 1-based).
pub fn meas_kind(k: &MeasKind, names: &StreamInputNames<'_>) -> String {
    match k {
        MeasKind::Transfer { config } => format!(
            "tf ref {} → meas {}{}",
            names.name(config.reference_input),
            names.name(config.measurement_input),
            ac2_scene::meas_list::tf_averaging_note(config)
        ),
        MeasKind::Spectrum { config } => format!(
            "spectrum in {} ({}{}){}",
            names.name(config.input),
            ac2_scene::format::spec_resolution(config.resolution),
            ac2_scene::format::spec_level_shown(config.resolution, config.level)
                .map(|l| format!(" · {l}"))
                .unwrap_or_default(),
            spec_averaging(config.averaging)
        ),
        MeasKind::Rta { config } => format!(
            "rta 1/{} oct in {} ({}){}",
            config.fraction.b(),
            names.name(config.input),
            config.weighting.letter(),
            spec_averaging(config.averaging)
        ),
        MeasKind::Spl { config } => format!(
            "spl in {} (L{}{})",
            names.name(config.input),
            config.weighting.letter(),
            config.time_weighting.letter()
        ),
        MeasKind::Math { config } => {
            let what = match config.domain {
                ac2_proto::model::MathDomain::Transfer => "tf",
                ac2_proto::model::MathDomain::Spectrum => "spectrum",
                ac2_proto::model::MathDomain::Rta => "rta",
            };
            let e = ac2_scene::math::expression(&config.expr, |o| match o {
                ac2_proto::model::Operand::Meas { meas } => format!("#{meas}"),
                ac2_proto::model::Operand::Trace { trace } => format!("trace {trace}"),
                ac2_proto::model::Operand::Eq { set, .. } => format!("EQ {}", set.0),
            });
            match &config.expr {
                ac2_proto::model::MathExpr::Average { method, .. } => {
                    format!("{what} math: {} {e}", method.label())
                }
                ac2_proto::model::MathExpr::Binary { .. } => format!("{what} math: {e}"),
                ac2_proto::model::MathExpr::Align { band, .. } => format!(
                    "{what} alignment: {e} over {}",
                    ac2_scene::align::band_text(*band)
                ),
            }
        }
        MeasKind::Sweep { config } => format!(
            "sweep in {} re in {}, {} – {}, {} s × {} at {} on out {}",
            names.list(&config.measurement_inputs),
            names.name(config.reference_input),
            format::freq_readout(config.sweep.start.0),
            format::freq_readout(config.sweep.end.0),
            format::fixed(config.sweep.duration.0, 1),
            config.repeats,
            ac2_scene::progress::sweep_levels(&config.levels),
            ac2_scene::unit_text::channels_text(&config.outputs)
        ),
        MeasKind::Dynamics { config } => format!(
            "dynamics in {} re in {}, {} carrier, pilot {}, bursts {} × {} lengths on out {}",
            names.list(&config.measurement_inputs),
            names.name(config.reference_input),
            format::freq_readout(config.carrier.0),
            format::dbfs(config.pilot.0),
            config
                .bursts
                .iter()
                .map(|b| format::dbfs(b.0))
                .collect::<Vec<_>>()
                .join(", "),
            config.durations.len(),
            ac2_scene::unit_text::channels_text(&config.outputs)
        ),
        MeasKind::LevelSteps { config } => format!(
            "level steps in {} re in {}, {} at {} on out {}, {:.1} s each",
            names.list(&config.measurement_inputs),
            names.name(config.reference_input),
            config
                .levels
                .iter()
                .map(|l| format::dbfs(l.0))
                .collect::<Vec<_>>()
                .join(", "),
            config
                .frequencies
                .iter()
                .map(|f| format::freq_readout(f.0))
                .collect::<Vec<_>>()
                .join(", "),
            ac2_scene::unit_text::channels_text(&config.outputs),
            config.dwell.0
        ),
    }
}

/// Where a stored trace or math trace is filed: `#3` (measurement 3) or `imported`.
pub fn owner_text(o: ac2_proto::model::TraceOwner) -> String {
    match o {
        ac2_proto::model::TraceOwner::Meas { meas } => format!("#{meas}"),
        ac2_proto::model::TraceOwner::Imported => "imported".into(),
    }
}

/// How current measurement `m` is without its frames: what its rig's `state` says of the audio.
fn freshness(state: Option<&State>) -> Option<Freshness> {
    Freshness::of_no_frame(state.is_some_and(|s| s.stream.stopped.is_some()))
}

/// Measurements table of `s`, with the transfer measurements' delays.
pub fn measurements(s: &State) -> String {
    let (delays, names) = (&s.delays, &StreamInputNames::of(s));
    let mut t = table(&["id", "name", "kind", "state", "delay", "layout", "rev"]);
    for m in &s.measurements {
        t.add_row(vec![
            m.id.to_string(),
            m.config.name.clone(),
            meas_kind(&m.config.kind, names),
            state_text(m, freshness(Some(s))),
            delays
                .iter()
                .find(|d| d.meas == m.id)
                .map_or_else(|| format::NO_VALUE.to_owned(), format::delay_both),
            m.layout.as_ref().map_or_else(
                || format::NO_VALUE.to_owned(),
                |l| format::own_panes(l.panes().len()),
            ),
            m.config_rev.to_string(),
        ]);
    }
    t.to_string()
}

/// One measurement, as a line, with its delay when it is a transfer measurement. `state` is
/// its rig's, `None` where neither another rig's input nor the audio's state needs one.
pub fn measurement(
    m: &Measurement,
    delay: Option<&ac2_proto::model::Delay>,
    state: Option<&State>,
) -> String {
    let names = &state.map_or_else(|| StreamInputNames::new(&[], None), StreamInputNames::of);
    let mut s = format!(
        "{} {}  {}  {}",
        m.id,
        m.config.name,
        meas_kind(&m.config.kind, names),
        state_text(m, freshness(state))
    );
    if let Some(d) = delay {
        // One delay and its offset from the measured arrival, as the app's row says it.
        let without = d.without_stated_latency.map_or_else(String::new, |w| {
            format!(" · {}", format::without_stated_latency(w.applied.0))
        });
        s.push_str(&format!(
            "  {} · {} samples{without}{}",
            format::meas_delay(d.applied.0, d.nudged.0),
            format::fixed(d.applied_samples, 2),
            if d.tracking { ", tracking" } else { "" }
        ));
    }
    if let Some(l) = &m.layout {
        s.push_str(&format!("  {}", format::own_panes(l.panes().len())));
        // Panes numbered in reading order, as the app numbers them.
        for (i, p) in l.panes().iter().enumerate() {
            let mut said = Vec::new();
            if let Some(c) = pane_content(&p.content, m.id, names) {
                said.push(c);
            }
            if !p.levels.is_empty() {
                said.push("level axis set".to_owned());
            }
            if p.plates != Default::default() {
                said.push("plates moved".to_owned());
            }
            if !said.is_empty() {
                s.push_str(&format!(" · pane {}: {}", i + 1, said.join(", ")));
            }
        }
    }
    if let Some(d) = m.config.kind.display() {
        s.push_str(&format!(
            "  {}{} · spectrograph {} s {}",
            d.style.name(),
            match d.peak {
                PeakMode::Off => String::new(),
                p => format!(", {}", p.name()),
            },
            d.spectrograph_span_s,
            d.spectrograph_colours.name()
        ));
    }
    if let MeasKind::Transfer { config } = &m.config.kind
        && config.peak != PeakMode::Off
    {
        s.push_str(&format!("  {}", config.peak.name()));
    }
    if m.offset.0 != 0.0 {
        s.push_str(&format!("  offset {}", format::db_readout(m.offset.0)));
    }
    s
}

/// What a pane of measurement `own`'s layout shows, as `ac2 meas list` words it: nothing
/// for a pane drawing `own`'s group alone (its own pane), else what it holds.
fn pane_content(c: &PaneContent, own: MeasId, names: &StreamInputNames<'_>) -> Option<String> {
    let rig = |r: &RigRef| match r {
        RigRef::ThisRig => String::new(),
        RigRef::Rig { name, .. } => format!(" of {name}"),
    };
    let entry = |e: &PaneEntry| {
        let what = match e.what {
            EntryRef::Group { meas } => format!("{meas}"),
            EntryRef::Live { meas } => format!("live {meas}"),
            EntryRef::Trace { trace } => format!("trace {trace}"),
        };
        format!("{what}{}", rig(&e.rig))
    };
    // Another rig's channels are named among its own stream, which this rig does not hold.
    let other = StreamInputNames::new(&[], None);
    let names_on = |r: &RigRef| match r {
        RigRef::ThisRig => *names,
        RigRef::Rig { .. } => other,
    };
    let inputs = |v: &[u16], r: &RigRef| {
        let n = names_on(r);
        v.iter().map(|c| n.name(*c)).collect::<Vec<_>>().join(", ")
    };
    Some(match c {
        PaneContent::Nothing => "nothing picked".to_owned(),
        PaneContent::Curves { entries }
            if entries.len() == 1
                && entries[0].rig == RigRef::ThisRig
                && entries[0].what == (EntryRef::Group { meas: own }) =>
        {
            return None;
        }
        PaneContent::Curves { entries } => format!(
            "draws {}",
            entries.iter().map(entry).collect::<Vec<_>>().join(", ")
        ),
        PaneContent::Meter { rig: r, meas } if *meas == own && *r == RigRef::ThisRig => {
            return None;
        }
        PaneContent::Meter { rig: r, meas } => format!("shows meter {meas}{}", rig(r)),
        PaneContent::Inputs { rig: r, inputs: v } => {
            format!("meters inputs {}{}", inputs(v, r), rig(r))
        }
        PaneContent::Pair {
            rig: r,
            left,
            right,
        } => format!(
            "meters the pair of inputs {}, {}{}",
            names_on(r).name(*left),
            names_on(r).name(*right),
            rig(r)
        ),
        PaneContent::Walk { rig: r, walk } => format!("shows walk {walk}{}", rig(r)),
    })
}

/// `yes` / `no`.
pub fn yes(b: bool) -> String {
    if b { "yes" } else { "no" }.to_owned()
}

/// Devices table: every device of every available backend, and a line per unavailable
/// backend saying why.
pub fn devices(backends: &[BackendInfo]) -> String {
    let mut t = table(&["backend", "id", "name", "in", "out", "rate", "clock"]);
    let mut unavailable = Vec::new();
    for b in backends {
        if let Availability::Unavailable { reason } = &b.availability {
            unavailable.push(format!(
                "{}: unavailable ({reason})",
                format!("{:?}", b.kind).to_lowercase()
            ));
        }
    }
    for dev in backends.iter().flat_map(|b| &b.devices) {
        let ch = |x: &Option<ac2_proto::model::DirectionInfo>| {
            x.as_ref().map_or_else(
                || format::NO_VALUE.to_owned(),
                |d| {
                    let spare = if d.spare_channels > 0 {
                        format!(" + {} spare", d.spare_channels)
                    } else {
                        String::new()
                    };
                    if d.system_default {
                        format!("{}{spare} (default)", d.max_channels)
                    } else {
                        format!("{}{spare}", d.max_channels)
                    }
                },
            )
        };
        let rate = dev
            .input
            .as_ref()
            .or(dev.output.as_ref())
            .and_then(|d| d.default_rate_hz)
            .map_or_else(
                || format::NO_VALUE.to_owned(),
                |r| format::freq_readout(f64::from(r)),
            );
        t.add_row(vec![
            format!("{:?}", dev.backend).to_lowercase(),
            dev.id.0.clone(),
            dev.name.clone(),
            ch(&dev.input),
            ch(&dev.output),
            rate,
            format!("{:?}", dev.duplex_clock),
        ]);
    }
    let mut out = t.to_string();
    for dev in backends.iter().flat_map(|b| &b.devices) {
        if let Some(clocks) = ac2_scene::audio::clock_sources_text(&dev.clock_sources) {
            out.push_str(&format!("\n{}: clock source {clocks}", dev.name));
        }
    }
    for u in unavailable {
        out.push('\n');
        out.push_str(&u);
    }
    out
}

/// Stream, as lines.
/// The daemon's autosave as one line: `autosave     autosaved 5 min ago`, `saving…`,
/// `failed: <reason>` (in full), `OFF FOR THIS RUN: <reason>`, `off`. The age assumes this machine's clock matches the
/// daemon's.
pub fn autosave(a: &Autosave, now: WallNs) -> String {
    let text = match &a.state {
        AutosaveState::Failed { reason } => format!("FAILED: {reason}"),
        AutosaveState::OffThisRun { reason } => format!("OFF FOR THIS RUN: {reason}"),
        _ => ac2_scene::autosave::autosave_label(a, now, ac2_scene::time::ClockOffset(0))
            .map_or_else(|| "off".to_owned(), |l| l.text),
    };
    format!("autosave     {text}")
}

/// The SPL logs the daemon cannot write, a line each:
/// `log          NOT SAVED: SPL log of Main not saved for 12 min: disk full`. Empty while
/// every log is on disk. A rig meter without a log this run: `log          NOT SAVED: Stage:
/// no log this run`.
pub fn log_failures(a: &Autosave, measurements: &[Measurement], now: WallNs) -> Vec<String> {
    ac2_scene::autosave::log_failure_lines(
        &a.log_failures,
        |m| {
            measurements
                .iter()
                .find(|x| x.id == m)
                .map(|x| x.config.name.clone())
        },
        now,
        ac2_scene::time::ClockOffset(0),
    )
    .into_iter()
    .chain(ac2_scene::autosave::no_log_lines(a, measurements))
    .map(|l| format!("log          NOT SAVED: {l}"))
    .collect()
}

/// `st`: the daemon's state, when fetched: the outputs' labels and a line per remote input.
pub fn stream(s: &Stream, st: Option<&ac2_proto::model::State>) -> String {
    match &s.open {
        None => format!("audio I/O closed (epoch {})", s.epoch),
        Some(o) => match &o.replay {
            Some(r) => format!(
                "audio I/O open (epoch {}): replaying {} ({:?})\n  file   {}\n  input  {} ch {}\n  rate   {}  {} recorded",
                s.epoch,
                r.name,
                r.pace,
                r.path,
                o.input_device.0,
                StreamInputNames::new(&o.config.remote_inputs, None).list(&o.config.input_channels),
                format::freq_readout(f64::from(o.sample_rate_hz)),
                ac2_scene::recording::clock(r.frames as f64 / f64::from(o.sample_rate_hz.max(1)))
            ),
            None => {
                format!(
                    "audio I/O open (epoch {})\n  input  {} ch {}\n  output {} × {}{}{}\n  rate   {}  buffer {} samples",
                    s.epoch,
                    o.input_device.0,
                    StreamInputNames::new(&o.config.remote_inputs, None)
                        .list(&o.config.input_channels),
                    o.output_device.0,
                    o.config.output_channels,
                    if o.output_device != o.input_device && o.config.output_channels > 0 {
                        " (another device: the two clocks may drift)"
                    } else {
                        ""
                    },
                    if o.config.output_channels > 0 {
                        stimulus_text(&o.config, st.map_or(&[], |st| &st.outputs))
                    } else {
                        String::new()
                    },
                    format::freq_readout(f64::from(o.sample_rate_hz)),
                    o.buffer_frames
                ) + &st.map(|st| remote_lines(o, st)).unwrap_or_default()
                    + &driver_lines(o)
            }
        },
    }
}

/// The end of an output line: the stimulus outputs, named as the stimulus bar names them,
/// and the loopback route.
pub(crate) fn stimulus_text(
    c: &ac2_proto::model::StreamConfig,
    labels: &[ac2_proto::model::OutputSetup],
) -> String {
    let mut t = if c.stimulus_outputs.is_empty() {
        " · no stimulus output".to_owned()
    } else {
        format!(
            " · stimulus {}",
            ac2_scene::rig::stimulus_outputs(&c.stimulus_outputs, labels)
        )
    };
    if let Some(l) = c.loopback {
        t.push_str(&format!(
            " · loopback {} → in {}",
            ac2_scene::rig::stimulus_outputs(&[l.output], labels),
            u32::from(l.input) + 1
        ));
    }
    t
}

/// A line per remote input of the stream, as `status` says it under its rig.
fn remote_lines(o: &ac2_proto::model::OpenStream, st: &ac2_proto::model::State) -> String {
    let r = &st.remote;
    let mut t = String::new();
    for x in &o.config.remote_inputs {
        if let Some(rig) = r.rigs.iter().find(|g| g.rig == x.rig) {
            let line = crate::status::input_line(r, x, &rig.link, false);
            t.push_str(&format!(
                "\n  remote {} {}",
                ac2_scene::between_rigs::rig_name(r, x),
                line.text
            ));
        }
    }
    t
}

/// A driver-reporting stream's clock source and stated latency (ASIO, Core Audio), and a
/// change or reset the driver made under it.
fn driver_lines(o: &ac2_proto::model::OpenStream) -> String {
    let mut t = String::new();
    if let Some(c) = &o.clock_source {
        t.push_str(&format!("\n  clock  {c}"));
    }
    for p in &o.spare_ports {
        t.push_str(&format!(
            "\n  spare  {}",
            ac2_scene::audio::spare_port_text(p)
        ));
    }
    if let Some(l) = &o.stated_latency {
        t.push_str(&format!(
            "\n  {}",
            ac2_scene::audio::stated_latency_text(l, o.sample_rate_hz)
        ));
    }
    if let Some(c) = ac2_scene::audio::driver_reset_text(o) {
        t.push_str(&format!("\n  NOTE   {c}"));
    }
    if let Some(c) = ac2_scene::audio::driver_change_text(o) {
        t.push_str(&format!("\n  NOTE   {c}"));
    }
    t
}

/// A stream channel in a line: an input after `in` (`in 2`, `in ketunkolo in 1`); an output
/// source by its name alone (`out 2`, `ketunkolo out 2`), which says what it is already.
pub(crate) fn input_label(names: &StreamInputNames<'_>, i: u16) -> String {
    if names.is_output_source(i) {
        return names.name(i);
    }
    format!("in {}", names.name(i))
}

/// One line for a recording: the indicator's text.
pub fn recording_line(r: &RecordingRun, names: &StreamInputNames<'_>) -> String {
    ac2_scene::recording::recording_label(r, |i| input_label(names, i)).text
}

/// A recording: the indicator and its detail.
pub fn recording(r: &RecordingRun, names: &StreamInputNames<'_>) -> String {
    let l = ac2_scene::recording::recording_label(r, |i| input_label(names, i));
    format!("{}\n  {}", l.text, l.detail)
}

/// `rec list`.
pub fn recordings(l: &[RecordingFile]) -> String {
    if l.is_empty() {
        return "no recordings".to_owned();
    }
    let mut t = table(&[
        "name",
        "started (UTC)",
        "inputs",
        "length",
        "dropouts",
        "remote gaps",
        "ended",
        "path",
    ]);
    for r in l {
        let secs = r.frames as f64 / f64::from(r.sample_rate_hz.max(1));
        t.add_row(vec![
            r.name.clone(),
            utc(r.started_at.0),
            // A file keeps its stream channels, not the rigs its remote inputs came from.
            StreamInputNames::new(&[], None).list(&r.inputs),
            ac2_scene::recording::clock(secs),
            r.discontinuities.to_string(),
            r.remote_gaps.spans.to_string(),
            r.end.as_ref().map_or_else(
                || "recording".to_owned(),
                |e| match e {
                    RecordingEnd::WriteFailed { msg } => format!("write failed: {msg}"),
                    other => format!("{other:?}"),
                },
            ),
            r.path.clone(),
        ]);
    }
    t.to_string()
}

/// Saved sessions table.
pub fn sessions(l: &[SessionFile]) -> String {
    if l.is_empty() {
        return "no saved sessions".to_owned();
    }
    let mut t = table(&["name", "saved (UTC)", "meas", "traces", "path"]);
    for s in l {
        t.add_row(vec![
            s.name.clone(),
            utc(s.saved_at.0),
            s.measurements.to_string(),
            s.traces.to_string(),
            s.path.clone(),
        ]);
    }
    t.to_string()
}

/// The local UTC offset (s) in force at wall time `t`.
pub fn local_offset_s(t: ac2_proto::units::WallNs) -> i32 {
    use chrono::{Local, Offset, TimeZone};
    let ns = i64::try_from(t.0).unwrap_or(i64::MAX);
    Local.timestamp_nanos(ns).offset().fix().local_minus_utc()
}

/// `YYYY-MM-DD hh:mm` UTC of Unix nanoseconds.
pub fn utc(ns: u64) -> String {
    let secs = ns / 1_000_000_000;
    let (y, m, d) = ac2_proto::spl_log::civil_from_days(i64::try_from(secs / 86_400).unwrap_or(0));
    let rem = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/// A wall time in UTC to the second: `2026-12-13 18:11:52`.
pub fn utc_seconds(ns: u64) -> String {
    let secs = ns / 1_000_000_000;
    format!("{}:{:02}", utc(ns), secs % 60)
}

/// Sensitivity calibrations table: what 0 dBFS is, how it was found and how sure.
pub fn calibrations(c: &[CalEntry]) -> String {
    let mut t = table(&[
        "device",
        "in",
        "mic",
        "sensitivity",
        "method",
        "uncertainty",
        "measured",
        "calibrated (UTC)",
    ]);
    for e in c {
        t.add_row(vec![
            e.key.device.0.clone(),
            (u32::from(e.key.channel) + 1).to_string(),
            e.key.mic.clone(),
            format::db_readout(e.spl.sensitivity.0),
            ac2_scene::cal::method_cell(e),
            ac2_scene::cal::uncertainty_cell(e),
            format::dbfs(e.spl.measured.0),
            utc(e.spl.calibrated_at.0),
        ]);
    }
    t.to_string()
}

/// An electrical calibration just taken: the table row, then the numbers it rests on, the
/// notes and what to do with the phantom power now.
pub fn electrical_calibration(e: &CalEntry, c: ac2_proto::model::ElectricalConnection) -> String {
    let mut s = calibrations(std::slice::from_ref(e));
    s.push('\n');
    s.push_str(&ac2_scene::cal::method_detail(e));
    s.push_str(&format!(
        "\n0 dBFS = {} dB SPL on input {} ({})",
        format::level(e.spl.sensitivity.0),
        u32::from(e.key.channel) + 1,
        e.key.mic
    ));
    for n in ac2_scene::cal::electrical_notes(e) {
        s.push_str("\nnote: ");
        s.push_str(&n);
    }
    s.push('\n');
    s.push_str(ac2_scene::cal::electrical_after(c));
    s
}

/// The mic library: one row per curve.
pub fn mics(m: &[Mic]) -> String {
    let mut t = table(&["mic", "curve", "file", "points", "range", "data sheet"]);
    for mic in m {
        for c in &mic.curves {
            t.add_row(vec![
                mic.name.clone(),
                c.label.clone(),
                c.file_name.clone(),
                c.points.to_string(),
                format!(
                    "{} – {}",
                    format::freq_readout(c.f_lo.0),
                    format::freq_readout(c.f_hi.0)
                ),
                c.stated_sensitivity.map_or_else(
                    || format::NO_VALUE.to_owned(),
                    ac2_scene::cal::stated_sensitivity,
                ),
            ]);
        }
    }
    t.to_string()
}

/// Calibration state of a calibrated readout, in words (`ac2-scene` wording); `offset` is
/// the daemon − local clock offset, ns.
pub fn cal_status(cal: CalStatus, mic_curve: bool, now: WallNs, offset: i64) -> String {
    ac2_scene::spl::cal_text(cal, mic_curve, now, ac2_scene::time::ClockOffset(offset))
}

/// `1024 samples (21.33 ms)`.
fn offset_text(n: i64, rate: Option<u32>) -> String {
    match rate {
        Some(r) if r > 0 => format!("{n} samples ({})", ms(n as f64 / f64::from(r))),
        _ => format!("{n} samples"),
    }
}

/// Timing state, in words.
pub fn timing_state(s: &TimingState, rate: Option<u32>) -> String {
    let samples = |n| offset_text(n, rate);
    match s {
        TimingState::NoStimulus => "no stimulus".to_owned(),
        TimingState::Sweeping => ac2_scene::loopback::SWEEPING.to_owned(),
        TimingState::Acquiring => "acquiring".to_owned(),
        TimingState::Locked { offset } => format!("locked, offset {}", samples(offset.0)),
        TimingState::Jumped { from, to } => {
            format!("jumped {} → {}", samples(from.0), samples(to.0))
        }
        TimingState::Lost => "LOST".to_owned(),
    }
}

/// Timing status, as lines.
pub fn timing(t: &TimingStatus, rate: Option<u32>) -> String {
    let sweeping = t.state == TimingState::Sweeping;
    let mut s = format!("timing   {}", timing_state(&t.state, rate));
    if let Some(l) = t.last_lock.filter(|_| sweeping) {
        let offset = offset_text(l.offset.0, rate);
        s.push_str(&format!("\noffset   {offset}, from before the sweep"));
    }
    if let Some(d) = &t.drift {
        s.push_str(&format!(
            "\ndrift    {} ppm over {}{}{}",
            format::signed(d.ppm, 2),
            format::duration(d.span.0),
            if sweeping {
                ", from before the sweep"
            } else {
                ""
            },
            if d.warning { "  WARNING" } else { "" }
        ));
    }
    s.push_str(&format!(
        "\nreference {}",
        if t.internal_reference {
            "internal loopback"
        } else if sweeping {
            "none while a sweep plays"
        } else {
            "none"
        }
    ));
    s
}

#[cfg(test)]
mod tests;
