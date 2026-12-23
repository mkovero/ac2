//! The input table (`stream inputs`, `status`): each stream channel's kind and what its
//! numbers are referred to, this rig's inputs from its own tables, another rig's from what
//! that rig declares and applies (`ac2_proto::cal::stream_input`), in the app's words.

use ac2_proto::cal::{StreamInput, stream_input};
use ac2_proto::model::{CalStatus, InputKind, LineCalEntry, Pair, State, remote_slot};
use ac2_proto::units::WallNs;
use ac2_scene::format;
use ac2_scene::remote_inputs::{NOT_IN_STREAM, StreamInputNames};
use ac2_scene::time::ClockOffset;

use super::input_label;

/// The channels the input table lists: every input with a setup row, and every input the
/// open stream captures.
pub(crate) fn input_channels(s: &State) -> Vec<u16> {
    let mut ch: Vec<u16> = s.inputs.iter().map(|i| i.channel).collect();
    if let Some(o) = &s.stream.open {
        ch.extend(o.config.input_channels.iter().copied());
    }
    ch.sort_unstable();
    ch.dedup();
    ch
}

/// What an input carries, in the words the app's rows use: `mic`, `line`, `digital`.
pub fn kind_word(k: &InputKind) -> &'static str {
    match k {
        InputKind::Mic { .. } => "mic",
        InputKind::Line => "line",
        InputKind::Digital => "digital",
    }
}

/// The kind with the mic's name when it has one: `mic MM1`, `mic`, `line`, `digital`.
fn kind_text(k: &InputKind) -> String {
    match k.mic() {
        Some(m) => format!("mic {m}"),
        None => kind_word(k).to_owned(),
    }
}

/// The name of the rig a remote input is on, as the app names it; `None` when the stream
/// does not carry the channel, so no rig is known for it.
fn rig_of(s: &State, i: &StreamInput<'_>) -> Option<String> {
    i.remote()
        .map(|r| ac2_scene::between_rigs::rig_name(&s.remote, r))
}

/// What an input carries ([`kind_text`]). Another rig's input is what that rig declares:
/// `not declared on <rig>` when it declared nothing, `not heard from <rig> yet` before this
/// rig knows that rig's stream, `not in the audio I/O` when the stream does not carry it;
/// never this rig's default for its own undeclared inputs.
pub(crate) fn input_kind_text(s: &State, ch: u16) -> String {
    let i = stream_input(s, ch);
    if !i.is_remote() {
        return kind_text(&ac2_proto::cal::input_kind(&s.inputs, ch));
    }
    let Some(rig) = rig_of(s, &i) else {
        return NOT_IN_STREAM.to_owned();
    };
    match i.kind() {
        Some(k) => kind_text(k),
        None if i.heard() => format!("not declared on {rig}"),
        None => format!("not heard from {rig} yet"),
    }
}

/// A pair's kind: one word when the sides agree, each side's otherwise (a side on another
/// rig is what that rig declares, which this rig cannot make match).
pub(crate) fn pair_kind(s: &State, p: &Pair) -> String {
    let (l, r) = (input_kind_text(s, p.left), input_kind_text(s, p.right));
    if l == r { l } else { format!("L {l} · R {r}") }
}

/// What an input's numbers are referred to, the same for this rig's input and another
/// rig's (that rig's relayed state reads in the words of this rig's own,
/// `ac2_scene::cal::readout_state`): a mic's curve and sensitivity calibration; a line input
/// `dBFS` until its line calibration gives dBu (a console feed metered in dBFS is complete as
/// it is, so it is not called uncalibrated); digital `dBFS`; nothing before another rig is
/// heard. `short`: the status list's short words.
fn reference(s: &State, ch: u16, now: WallNs, short: bool) -> String {
    let i = stream_input(s, ch);
    if !i.heard() {
        return format::NO_VALUE.to_owned();
    }
    let offset = ClockOffset(0);
    // Which calibration holds depends on the open device: without one none is in use, and
    // "uncalibrated" would deny one that is stored.
    let state = if s.stream.open.is_none() {
        format::NO_VALUE.to_owned()
    } else if short {
        ac2_scene::cal::readout_short(i.status, i.calibration, now, offset)
    } else {
        ac2_scene::cal::readout_state(i.status, i.calibration, now, offset)
    };
    match (i.kind(), i.status) {
        (Some(InputKind::Mic { .. }), _) => {
            let curve = if short {
                ac2_scene::cal::curve_short(&i.curve)
            } else {
                Some(ac2_scene::cal::curve_state(&i.curve))
            };
            match curve {
                Some(c) => format!("{c} · {state}"),
                None => state,
            }
        }
        (_, CalStatus::Line { .. }) => state,
        _ => "dBFS".to_owned(),
    }
}

/// [`reference`] in full.
fn reference_text(s: &State, ch: u16, now: WallNs) -> String {
    reference(s, ch, now, false)
}

/// [`reference`] in short, for the status list.
pub(crate) fn reference_short(s: &State, ch: u16, now: WallNs) -> String {
    reference(s, ch, now, true)
}

/// The sensitivity calibration in full, for `status -v`: whose it is and how it was taken,
/// the chain an electrical calibration rests on included. Nothing for an input without one.
pub(crate) fn reference_long(s: &State, ch: u16, now: WallNs) -> Vec<String> {
    let i = stream_input(s, ch);
    let Some(e) = i.calibration.filter(|_| i.heard()) else {
        return Vec::new();
    };
    vec![
        ac2_scene::cal::readout_state(i.status, Some(e), now, ClockOffset(0)),
        ac2_scene::cal::method_detail(e),
    ]
}

/// A pair's line: `in 3+4 · line · pair Main · dBFS`; the sides' references when they differ.
fn pair_line(s: &State, p: &Pair, now: WallNs) -> String {
    let name = p
        .name
        .as_deref()
        .map_or_else(|| "pair".to_owned(), |n| format!("pair {n}"));
    let (l, r) = (
        reference_text(s, p.left, now),
        reference_text(s, p.right, now),
    );
    let reference = if l == r { l } else { format!("L {l} · R {r}") };
    let names = StreamInputNames::of(s);
    let sides = match (remote_slot(p.left), remote_slot(p.right)) {
        (None, None) => format!("{}+{}", names.name(p.left), names.name(p.right)),
        _ => format!("{} + {}", names.name(p.left), names.name(p.right)),
    };
    format!("in {sides} · {} · {name} · {reference}", pair_kind(s, p))
}

/// One line per input, a pair on one line, in the app's words (`ac2_scene::cal`): `in 1 ·
/// mic MM1 · 90° · verified · 94.0 dB SPL at 1.00 kHz · 3 h ago`, `in 3 · line · dBFS`,
/// `in 3+4 · line · pair Main · dBu · full scale +13.0 dBu · just now`, `in 5 · digital ·
/// dBFS`. The age is on this machine's clock.
pub fn inputs(s: &State, now: WallNs) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut shown: Vec<u16> = Vec::new();
    for ch in input_channels(s) {
        if shown.contains(&ch) {
            continue;
        }
        match s.pairs.iter().find(|p| p.left == ch || p.right == ch) {
            Some(p) => {
                shown.extend([p.left, p.right]);
                lines.push(pair_line(s, p, now));
            }
            None => lines.push(format!(
                "{} · {} · {}",
                input_label(&StreamInputNames::of(s), ch),
                input_kind_text(s, ch),
                reference_text(s, ch, now)
            )),
        }
    }
    lines.join("\n")
}

/// Line calibrations, one per line: `in 3 · +13.0 dBu at full scale · 3 h ago · <device>`.
pub fn line_calibrations(l: &[LineCalEntry], now: WallNs) -> String {
    if l.is_empty() {
        return "none".to_owned();
    }
    l.iter()
        .map(|e| {
            format!(
                "{} · {} dBu at full scale · {} · {}",
                input_label(&StreamInputNames::new(&[], None), e.key.channel),
                format::signed(ac2_proto::cal::dbu_fs(e.line.v_fs.0).0, 1),
                format::ago(ac2_scene::time::age_s(
                    e.line.calibrated_at,
                    now,
                    ClockOffset(0)
                )),
                e.key.device.0
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A line calibration just taken: `in 3: 0 dBFS = +13.0 dBu (1.550 V at −9.0 dBFS)`.
pub fn line_calibration(e: &LineCalEntry) -> String {
    format!(
        "{}: 0 dBFS = {} dBu ({} at {})",
        input_label(&StreamInputNames::new(&[], None), e.key.channel),
        format::signed(ac2_proto::cal::dbu_fs(e.line.v_fs.0).0, 1),
        format::volts(e.line.volts.0),
        format::dbfs(e.line.measured.0)
    )
}

/// [`inputs`] as JSON rows.
pub fn inputs_json(s: &State) -> serde_json::Value {
    let remote = s
        .stream
        .open
        .as_ref()
        .map_or(&[][..], |o| o.config.remote_inputs.as_slice());
    let rows: Vec<serde_json::Value> = input_channels(s)
        .into_iter()
        .map(|ch| {
            // Another rig's input carries what that rig declares and applies: no kind when
            // it declared none, never this rig's default row.
            let i = stream_input(s, ch);
            let own = (!i.is_remote()).then(|| ac2_proto::cal::input_setup(&s.inputs, ch));
            let row = own.as_ref().or(i.setup);
            // The number stays the stream channel's, as every JSON number does (an output
            // source's too, from OUT_BASE); another rig's input is also named as the CLI
            // takes it (`rig:3`, its output `rig:out6`).
            let remote = remote_slot(ch)
                .and_then(|sl| remote.iter().find(|x| x.slot == sl))
                .map(|x| {
                    let at = match ac2_proto::model::output_source(x.channel) {
                        Some(n) => format!("out{}", u32::from(n) + 1),
                        None => (u32::from(x.channel) + 1).to_string(),
                    };
                    format!("{}:{at}", x.rig_name)
                });
            serde_json::json!({
                "input": u32::from(ch) + 1,
                "remote": remote,
                "kind": row.map(|r| &r.kind),
                "mic": row.and_then(|r| r.kind.mic()),
                "curve": row.and_then(|r| r.kind.curve()),
                "pair": row.and_then(|r| r.pair),
                "curve_text": ac2_scene::cal::curve_state(&i.curve),
                "curve_applied": i.curve.applied(),
                "sensitivity": i.calibration,
                "cal": i.status,
            })
        })
        .collect();
    serde_json::Value::Array(rows)
}
