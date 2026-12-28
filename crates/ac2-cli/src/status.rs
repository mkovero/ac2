//! `ac2 status` as a terminal operator reads it: the rig and daemon first, then the audio
//! I/O with its real-time load and what overload cost it, the rigs this one takes audio or
//! levels from (each once), the measurements between
//! rigs, the inputs and the autosave, each a section of aligned rows. Trouble starts its
//! line with `!`. The words are `ac2-scene`'s, the short forms where a column has no room
//! for a sentence; `-v` adds the identifiers and the long sentences.

mod layout;

use ac2_proto::Welcome;
use ac2_proto::frame::DaemonHealth;
use ac2_proto::model::{
    AutosaveState, ClockRelation, ClockTrust, CrossTfState, PeerClock, PeerRelation, RemoteInput,
    RemoteLink, RemoteState, State, StopWhy, Stream, TimingState, TrackingMode, output_source,
    remote_slot,
};
use ac2_proto::units::WallNs;
use ac2_scene::across;
use ac2_scene::between_rigs as br;
use ac2_scene::format;
use ac2_scene::time::ClockOffset;

// The input list reads each stream channel as `stream inputs` does: another rig's input by
// what that rig declares and applies, never this rig's table.
use crate::output::{input_channels, input_kind_text, pair_kind, reference_long, reference_short};

pub use layout::{Line, Row, Section, render};

/// The page width the default view keeps to.
pub const PAGE: usize = 100;

/// The daemon's build against this `ac2`'s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Build {
    /// The same build.
    Same,
    /// A local daemon of another build: an older `ac2d` still running after an upgrade.
    Stale { daemon: String, ours: String },
    /// A remote daemon of another build.
    Other { daemon: String, ours: String },
    /// The daemon did not report a build id.
    Unknown,
}

/// What the page is made from.
pub struct Input<'a> {
    pub welcome: &'a Welcome,
    pub stream: &'a Stream,
    pub state: &'a State,
    pub build: Build,
    /// Wall time now, on this machine's clock.
    pub now: WallNs,
    /// The local UTC offset at a wall time, for a time of day.
    pub offset_s: &'a dyn Fn(WallNs) -> i32,
    pub verbose: bool,
    /// The daemon's health from its latest keepalive, when one came in time.
    pub health: Option<&'a DaemonHealth>,
}

/// The status page.
pub fn text(i: &Input<'_>) -> String {
    let remote_inputs = i
        .stream
        .open
        .as_ref()
        .map(|o| o.config.remote_inputs.as_slice())
        .unwrap_or_default();
    let mut sections = [
        header(i),
        audio(i, remote_inputs),
        rigs(i, remote_inputs),
        measurements(i),
        inputs(i, remote_inputs),
        autosave(i),
    ];
    if i.verbose {
        // The rigs' and measurements' lines list facts; an input's calibration line is one.
        for s in sections
            .iter_mut()
            .filter(|s| s.heading == "RIGS" || s.heading == "MEASUREMENTS")
        {
            for r in &mut s.rows {
                r.more = one_fact_per_line(&r.more);
            }
        }
    }
    // `-v` keeps each fact whole on its own line, however long.
    render(&sections, if i.verbose { usize::MAX } else { PAGE })
}

/// `-v`'s lines under a row, split at their ` · ` separators: one fact per line.
fn one_fact_per_line(lines: &[Line]) -> Vec<Line> {
    lines
        .iter()
        .flat_map(|l| {
            // The mark stays with the line's first fact, which says the trouble.
            l.text
                .split(" · ")
                .enumerate()
                .map(|(k, t)| Line::trouble(t, l.trouble && k == 0))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The daemon's version and build, its commit cut to 8 hex digits:
/// `ac2d 0.1.0+202486c6`; as the daemon said it when it says no build id.
fn server_short(server: &str) -> String {
    let Some(id) = crate::cmd::daemon::parse_build_id(server) else {
        return server.to_owned();
    };
    match id.split_once('+') {
        Some((v, hash)) => format!("ac2d {v}+{}", hash.get(..8).unwrap_or(hash)),
        None => format!("ac2d {id}"),
    }
}

fn header(i: &Input<'_>) -> Section {
    let w = i.welcome;
    let mut rows = Vec::new();
    match &i.build {
        Build::Same => {}
        Build::Stale { daemon, ours } => rows.push(
            Row::new([
                "STALE",
                &format!("daemon build {daemon}, this ac2 is {ours}"),
            ])
            .trouble(true)
            .more(Line::trouble(
                "restart it: `ac2 daemon stop && ac2 daemon start`",
                true,
            )),
        ),
        Build::Other { daemon, ours } => {
            rows.push(Row::new(["build", &format!("{daemon} (this ac2: {ours})")]))
        }
        Build::Unknown => rows.push(Row::new([
            "build",
            "unknown (the daemon did not report a build id)",
        ])),
    }
    // The system time's state is said once: by the audio's clock row with a stream open,
    // else here. What a power cut does to the Leq windows follows it where the time rests
    // on an RTC or on nothing; for a synchronised clock, the expected case, in the long
    // view only.
    let c = &i.state.clocks;
    let cut =
        (i.verbose || c.trust() != ClockTrust::Synced).then(|| ac2_scene::clock::power_cut_line(c));
    match (i.stream.open.is_some(), cut) {
        (true, None) => {}
        (true, Some(cut)) => rows.push(Row::new(["time", &cut])),
        (false, cut) => {
            let mut row = Row::new(["time", &ac2_scene::clock::this_rig_line(c)]);
            if let Some(cut) = cut {
                row = row.more(Line::plain(cut));
            }
            rows.push(row);
        }
    }
    if i.verbose {
        rows.push(Row::new(["rig id", &w.rig_id.to_string()]));
        rows.push(Row::new(["client id", &w.client_id.0]));
        rows.push(Row::new([
            "incarnation",
            &format!("{:016x}", w.daemon_incarnation.0),
        ]));
        rows.push(Row::new(["epoch", &w.stream_epoch.to_string()]));
        rows.push(Row::new(["rev", &w.rev.to_string()]));
    }
    Section {
        heading: w.name.clone(),
        summary: Some(Line::plain(if i.verbose {
            w.server.clone()
        } else {
            server_short(&w.server)
        })),
        rows,
    }
}

/// Channels (zero-based) as one-based numbers, a run of consecutive ones as a range:
/// `1–8, 11`.
pub fn channel_ranges(ch: &[u16]) -> String {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for c in ch.iter().map(|c| u32::from(*c) + 1) {
        match runs.last_mut() {
            Some((_, hi)) if *hi + 1 == c => *hi = c,
            _ => runs.push((c, c)),
        }
    }
    runs.iter()
        .map(|&(lo, hi)| match hi - lo {
            0 => lo.to_string(),
            1 => format!("{lo}, {hi}"),
            _ => format!("{lo}–{hi}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A stream channel's name: `3` for this rig's input, `ketunkolo in 1` for another rig's.
fn input_name(r: &RemoteState, remote: &[RemoteInput], ch: u16) -> String {
    ac2_scene::remote_inputs::StreamInputNames::new(remote, Some(r)).name(ch)
}

fn audio(i: &Input<'_>, remote: &[RemoteInput]) -> Section {
    let st = i.state;
    let mut rows = Vec::new();
    let live = i.stream.open.as_ref().filter(|o| o.replay.is_none());
    let at_start = ac2_scene::osc::at_start_text(&st.rig, live).map(|t| Row::new(["at start", &t]));
    let unstored = ac2_scene::rig::max_level_unstored(&st.generator)
        .map(|t| Row::new(["max level", &t]).trouble(true));
    let at_start = at_start.into_iter().chain(unstored);
    let Some(o) = &i.stream.open else {
        let mut rows = Vec::new();
        if i.verbose {
            rows.push(Row::new(["epoch", &i.stream.epoch.to_string()]));
        }
        rows.extend(memory_row(i));
        rows.extend(at_start);
        return Section {
            heading: "AUDIO".into(),
            summary: Some(Line::plain("closed")),
            rows,
        };
    };
    let rate = ac2_scene::audio::rate_text(o.sample_rate_hz);
    let summary = match &o.replay {
        Some(r) => format!("replaying {} ({:?}) · {rate}", r.name, r.pace),
        None => format!(
            "open · {} · {rate} · {} samples",
            o.input_device.0, o.buffer_frames
        ),
    };
    if let Some(s) = &i.stream.stopped {
        let t = ac2_scene::audio::audio_stopped_text(s, i.now, i.offset_s);
        let mut row = Row::new(["audio", &t.status]).trouble(true);
        if i.verbose {
            row = row.more(Line::trouble(t.detail, true));
        }
        rows.push(row);
    }
    if let Some(r) = &o.replay {
        rows.push(Row::new(["file", &r.path]));
        rows.push(Row::new([
            "recorded",
            &ac2_scene::recording::clock(r.frames as f64 / f64::from(o.sample_rate_hz.max(1))),
        ]));
    }
    let local: Vec<u16> = o
        .config
        .input_channels
        .iter()
        .copied()
        .filter(|c| remote_slot(*c).is_none() && output_source(*c).is_none())
        .collect();
    let mut ins = Vec::new();
    if !local.is_empty() {
        ins.push(channel_ranges(&local));
    }
    for c in o.config.input_channels.iter().copied() {
        if output_source(c).is_some() {
            ins.push(input_name(&st.remote, remote, c));
        }
    }
    for x in remote {
        ins.push(input_name(&st.remote, remote, x.stream_channel()));
    }
    let mut in_row = Row::new([
        "in",
        &if ins.is_empty() {
            "none".to_owned()
        } else {
            ins.join(" · ")
        },
    ]);
    if !remote.is_empty() {
        in_row = in_row.more(Line::plain(if i.verbose {
            ac2_scene::cross_rig::link_offset_line(o.config.link_offset, &st.remote)
        } else {
            ac2_scene::cross_rig::link_offset_short(o.config.link_offset, &st.remote)
        }));
    }
    rows.push(in_row);
    if o.replay.is_none() {
        let n = o.config.output_channels;
        let out = if n == 0 {
            "none".to_owned()
        } else if o.output_device != o.input_device {
            format!(
                "{n} · {} (another device: the two clocks may drift)",
                o.output_device.0
            )
        } else {
            n.to_string()
        };
        let out = if n == 0 {
            out
        } else {
            out + &crate::output::stimulus_text(&o.config, &st.outputs)
        };
        rows.push(Row::new(["out", &out]));
    }
    rows.push(clock_row(i, o));
    driver_rows(o, &mut rows);
    load_rows(i, &mut rows);
    rows.extend(memory_row(i));
    rows.extend(at_start);
    Section {
        heading: "AUDIO".into(),
        summary: Some(Line::plain(summary)),
        rows,
    }
}

/// The busiest real-time share, named, with each share under it, and what overload cost
/// since the stream opened: the health meter's figures, which the bar keeps to its hover.
fn load_rows(i: &Input<'_>, rows: &mut Vec<Row>) {
    use ac2_scene::health as h;
    let Some(a) = i.health.and_then(|d| d.audio) else {
        return;
    };
    if let Some(b) = a.busiest {
        let mut row = Row::new(["load", &h::dsp_text(&b)]).trouble(b.share >= h::DSP_WARN);
        if let Some(s) = h::shares_text(&a) {
            row = row.more(Line::plain(s));
        }
        rows.push(row);
    }
    let text = format!(
        "{} since audio opened",
        h::overload_text(&a, h::OverloadForm::Split)
    );
    // Late hand-offs are listed but are no trouble on their own: the block still reached
    // every job, so no audio was lost.
    let lost = a.xruns > 0 || h::blocks_lost(&a) > 0;
    let breaks = h::discontinuities_text(&a, i.now, i.offset_s);
    rows.push(
        Row::new(["lost", &text])
            .trouble(lost)
            .more(Line::trouble(breaks, a.discontinuities > 0)),
    );
}

/// The daemon's own memory; no row where its system states none.
fn memory_row(i: &Input<'_>) -> Option<Row> {
    let text = ac2_scene::health::memory_text(i.health?)?;
    Some(Row::new(["ac2d", &text]))
}

/// The stream's clock domain, its drift, then the sample and system clocks in the
/// Connection page's words.
fn clock_row(i: &Input<'_>, o: &ac2_proto::model::OpenStream) -> Row {
    let t = &i.state.timing;
    let (relation, long) = match o.clock {
        ClockRelation::SingleCallback => ("one clock", "one callback for input and output"),
        ClockRelation::Unknown => (
            "input and output may be on different clocks",
            "the backend does not say they share one",
        ),
    };
    // Only a loopback measures the drift: without one there is nothing to say of it.
    let sweeping = o.config.loopback.is_some() && t.state == TimingState::Sweeping;
    let (drift, warn) = match &t.drift {
        None if sweeping => (None, false),
        None if o.config.loopback.is_none() => (None, false),
        None => match ac2_scene::loopback::returns_nothing(t, o.config.loopback) {
            Some(text) => (Some(text), true),
            None => (
                Some("drift not measured yet (needs ac2's noise or programme)".into()),
                false,
            ),
        },
        Some(d) => (
            Some(format!(
                "drift {}{} ppm over {}{}",
                if sweeping { "before the sweep " } else { "" },
                format::signed(d.ppm, 1),
                format::duration(d.span.0),
                if d.warning {
                    " · WARNING: output and input on different clocks"
                } else {
                    ""
                }
            )),
            d.warning,
        ),
    };
    let mut text = relation.to_owned();
    if sweeping {
        text.push_str(&format!(" · timing {}", ac2_scene::loopback::SWEEPING));
    }
    if let Some(d) = drift {
        text.push_str(&format!(" · {d}"));
    }
    let mut row = Row::new(["clock", &text]).trouble(warn);
    if i.verbose {
        row = row.more(Line::plain(long));
    }
    row = row.more(Line::plain(ac2_scene::clock::this_rig_line(
        &i.state.clocks,
    )));
    if i.verbose {
        for l in ac2_scene::clock::this_rig_details(&i.state.clocks) {
            row = row.more(Line::plain(l));
        }
    }
    row
}

/// A driver-reporting stream's clock source, spare ports, stated latency, and a change
/// or reset the driver made under it.
fn driver_rows(o: &ac2_proto::model::OpenStream, rows: &mut Vec<Row>) {
    if let Some(c) = &o.clock_source {
        rows.push(Row::new(["source", c]));
    }
    for p in &o.spare_ports {
        rows.push(Row::new(["spare", &ac2_scene::audio::spare_port_text(p)]));
    }
    if let Some(l) = &o.stated_latency {
        rows.push(Row::new([
            "latency",
            &ac2_scene::audio::stated_latency_text(l, o.sample_rate_hz),
        ]));
    }
    for n in [
        ac2_scene::audio::driver_reset_text(o),
        ac2_scene::audio::driver_change_text(o),
    ]
    .into_iter()
    .flatten()
    {
        rows.push(Row::new(["NOTE", &n]));
    }
}

/// A relation that stops a cross-rig transfer function, or a tracked rig whose servo holds
/// its rate without stamps (the relation stops within a minute) or clamps it.
fn relation_trouble(c: &PeerClock) -> bool {
    match c.relation {
        PeerRelation::NotLocked { .. } | PeerRelation::CantTell { .. } => true,
        PeerRelation::Tracked => matches!(
            c.tracking.map(|t| t.mode),
            Some(
                TrackingMode::Coasting { .. }
                    | TrackingMode::Saturated { .. }
                    | TrackingMode::SetAside { .. }
            )
        ),
        PeerRelation::Measuring | PeerRelation::Agree | PeerRelation::SharedClock => false,
    }
}

fn link_trouble(l: &RemoteLink) -> bool {
    !matches!(l, RemoteLink::Up | RemoteLink::Connecting)
}

/// Each rig once: its clocks and whether a measurement across it and this rig runs now,
/// with one line per input taken from it; `-v` adds the facts behind the answer, each once.
fn rigs(i: &Input<'_>, remote: &[RemoteInput]) -> Section {
    let r = &i.state.remote;
    let mut rows = Vec::new();
    let at = |t: WallNs| Some(ac2_scene::time::local_clock(t, i.now, |x| (i.offset_s)(x)));
    for (id, name) in across::rigs(r) {
        let (Some(words), Some(answer)) = (
            across::clocks_words(r, id, Some(i.now)),
            across::measure_across(r, id, remote),
        ) else {
            continue;
        };
        let trouble = match (
            r.rigs.iter().find(|x| x.rig == id),
            r.standing.iter().find(|x| x.rig == id),
        ) {
            (Some(x), _) => relation_trouble(&x.clock) || link_trouble(&x.link),
            (None, Some(s)) => relation_trouble(&s.clock) || link_trouble(&s.link),
            (None, None) => false,
        };
        let disagree = across::levels_disagree(r, id);
        let mut row = Row::new([name.as_str(), &words, &across::across_text(&answer)])
            .trouble(trouble || disagree.is_some());
        if let Some(x) = r.rigs.iter().find(|x| x.rig == id) {
            for input in remote.iter().filter(|x| x.rig == id) {
                row = row.more(input_line(r, input, &x.link, i.verbose));
            }
        }
        // Two verdicts on one pair of clocks that disagree are a fault to see at a glance;
        // `-v` says it among the details.
        if let Some(l) = disagree
            && !i.verbose
        {
            row = row.more(Line::trouble(l, true));
        }
        if i.verbose {
            for l in across::rig_details(r, id, remote, &at, Some(i.now)) {
                row = row.more(Line::plain(l));
            }
        }
        rows.push(row);
    }
    Section {
        heading: "RIGS".into(),
        summary: None,
        rows,
    }
}

/// A remote input under its rig: `in 1 streaming · 1 late in last hour · 0 slips` (its
/// mark as the app colours it: a late frame is a fault there too); placed on arrival is said (the normal placing, by capture time, is not, but
/// for `-v`); a link not up says why no audio comes.
pub(crate) fn input_line(
    r: &RemoteState,
    x: &RemoteInput,
    link: &RemoteLink,
    verbose: bool,
) -> Line {
    let name = ac2_scene::remote_inputs::source_row(x.channel, None, None);
    let state = br::input_state(r, x, &|_| None);
    let trouble = state.tone.is_problem();
    let st = r.inputs.iter().find(|s| s.slot == x.slot);
    let text = match (link, st) {
        (RemoteLink::Up, Some(_)) if verbose => format!("{name} {}", state.text),
        (RemoteLink::Up, Some(st)) => {
            let mut t = br::audio_text(st.audio, &br::rig_name(r, x), x.channel);
            if let Some(a @ ac2_proto::model::Anchor::Arrival { .. }) = &st.anchor {
                t.push_str(&format!(", {}", br::anchor_text(a)));
            }
            format!("{name} {t} · {}", br::input_counts_short(st))
        }
        _ => format!("{name}: {}", state.text),
    };
    Line::trouble(text, trouble)
}

/// The transfer functions between rigs: whether each averages and from which rig, then
/// what happened to it and its delay.
fn measurements(i: &Input<'_>) -> Section {
    let st = i.state;
    let r = &st.remote;
    let ours = &i.welcome.name;
    let mut rows = Vec::new();
    for x in &r.transfers {
        let Some(m) = st.measurements.iter().find(|m| m.id == x.meas) else {
            continue;
        };
        let label = &m.config.name;
        let title = ac2_scene::cross_rig::pane_title(label, x, r);
        let side = title
            .strip_prefix(&format!("{label} · "))
            .unwrap_or(&title)
            .to_owned();
        let state = ac2_scene::cross_rig::stop_verdict(x).unwrap_or("averaging");
        let stopped = matches!(
            x.state,
            CrossTfState::Stopped {
                why: StopWhy::NotLocked | StopWhy::CantTell,
                ..
            }
        );
        let mut row = Row::new([label.as_str(), state, &side]).trouble(stopped);
        let lines = ac2_scene::cross_rig::status_lines(x, r, "`ac2 delay find`");
        for l in lines.iter().skip(1) {
            let trouble = l.starts_with("link offset too small")
                || l.contains("slipped")
                || l.contains("averages restarted");
            row = row.more(Line::trouble(l.clone(), trouble));
        }
        if let Some(d) = st.delays.iter().find(|d| d.meas == m.id) {
            let between = ac2_scene::cross_rig::DelayBetween::new(x, r, ours);
            let basis = if i.verbose {
                between.basis_long(d.applied.0)
            } else {
                between.basis_short(d.applied.0)
            };
            row = row.more(Line::plain(format!("delay {basis}")));
            if let Some(w) = d.without_stated_latency {
                let t = ac2_scene::format::without_stated_latency(w.applied.0);
                row = row.more(Line::plain(format!("delay {t}")));
            }
        }
        if i.verbose
            && let Some(b) = ac2_scene::cross_rig::banner(label, x, r, ours)
        {
            let b = b
                .strip_prefix(&format!("{label} "))
                .map_or(b.clone(), str::to_owned);
            row = row.more(Line::plain(b));
        }
        rows.push(row);
    }
    Section {
        heading: "MEASUREMENTS".into(),
        summary: None,
        rows,
    }
}

fn inputs(i: &Input<'_>, remote: &[RemoteInput]) -> Section {
    let s = i.state;
    let mut rows = Vec::new();
    if !s.inputs.is_empty() || i.stream.open.is_some() {
        let name = |ch| input_name(&s.remote, remote, ch);
        let mut shown: Vec<u16> = Vec::new();
        for ch in input_channels(s) {
            if shown.contains(&ch) {
                continue;
            }
            let row = match s.pairs.iter().find(|p| p.left == ch || p.right == ch) {
                Some(p) => {
                    let kind = pair_kind(s, p);
                    shown.extend([p.left, p.right]);
                    let label = match (remote_slot(p.left), remote_slot(p.right)) {
                        (None, None) => format!("{}+{}", name(p.left), name(p.right)),
                        _ => format!("{} + {}", name(p.left), name(p.right)),
                    };
                    let pair = p
                        .name
                        .as_deref()
                        .map_or_else(|| "pair".to_owned(), |n| format!("pair {n}"));
                    let (l, r) = (
                        reference_short(s, p.left, i.now),
                        reference_short(s, p.right, i.now),
                    );
                    let mut row = if l == r {
                        Row::new([label, kind, pair, l])
                    } else {
                        Row::new([label, kind, pair, format!("L {l}")])
                            .more(Line::plain(format!("R {r}")))
                    };
                    if i.verbose {
                        for (side, c) in [("L", p.left), ("R", p.right)] {
                            for l in reference_long(s, c, i.now) {
                                row = row.more(Line::plain(format!("{side} {l}")));
                            }
                        }
                    }
                    row
                }
                None => {
                    let kind = input_kind_text(s, ch);
                    let mut row =
                        Row::new([name(ch), kind, String::new(), reference_short(s, ch, i.now)]);
                    if i.verbose {
                        for l in reference_long(s, ch, i.now) {
                            row = row.more(Line::plain(l));
                        }
                    }
                    row
                }
            };
            rows.push(row);
        }
    }
    Section {
        heading: "INPUTS".into(),
        summary: None,
        rows,
    }
}

fn autosave(i: &Input<'_>) -> Section {
    let st = i.state;
    let a = &st.autosave;
    let (text, failed) = match &a.state {
        AutosaveState::Failed { reason } => (format!("FAILED: {reason}"), true),
        AutosaveState::OffThisRun { reason } => (format!("OFF FOR THIS RUN: {reason}"), true),
        _ => (
            ac2_scene::autosave::autosave_label(a, i.now, ClockOffset(0))
                .map_or_else(|| "off".to_owned(), |l| l.text),
            false,
        ),
    };
    let mut rows = Vec::new();
    for l in ac2_scene::autosave::log_failure_lines(
        &a.log_failures,
        |m| {
            st.measurements
                .iter()
                .find(|x| x.id == m)
                .map(|x| x.config.name.clone())
        },
        i.now,
        ClockOffset(0),
    ) {
        rows.push(Row::new(["log", &format!("NOT SAVED: {l}")]).trouble(true));
    }
    for l in ac2_scene::autosave::no_log_lines(a, &st.measurements) {
        rows.push(Row::new(["log", &format!("NOT SAVED: {l}")]).trouble(true));
    }
    let lines = ac2_scene::autosave::damaged_file_lines(&st.rig.damaged_files);
    for (d, l) in st.rig.damaged_files.iter().zip(lines) {
        let label = ac2_scene::autosave::set_aside_label(d.cause);
        rows.push(Row::new([label, &l]).trouble(true));
    }
    Section {
        heading: "AUTOSAVE".into(),
        summary: Some(Line::trouble(text, failed)),
        rows,
    }
}

#[cfg(test)]
mod tests;
