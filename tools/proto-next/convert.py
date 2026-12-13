#!/usr/bin/env python3
"""One-shot converter of a host's stored files to the PROTO 111 shapes.

Run once per host with the old daemon stopped, before the first start of a 111 daemon
(a 105 host's files, a 106, 107, 108 or 109 host's rig.json and recordings, and a 110
host's rig.json alike). A 105 host takes every option:

    python3 tools/proto-next/convert.py --rig ~/.config/ac2/rig.json \
        --cal ~/.config/ac2/calibrations.json --plans ~/.local/share/ac2/plans \
        --auth ~/.config/ac2/authorized_clients --recordings ~/.local/share/ac2/recordings

A 106, 107, 108 or 109 host takes `--rig` and `--recordings`: of its files only rig.json and
the raw-capture sidecars changed (a 108 or 109 host's sidecars are reported current). A 110
host takes `--rig` alone. Any host from 108 on takes `--recordings` before the first start
of a 116 daemon: its sidecars are version 6, which that daemon refuses until converted.

The SPL and band logs of a 106 host (SPL log v3, band log v2) are not converted: this
build's daemon sets them aside and its meters start new logs.

A daemon of 106 or later started before that sets an old authorized-clients file aside as
`authorized_clients.damaged-<time>`: convert that file and put it back as
`authorized_clients`, the daemon stopped.

Run it as the daemon's user: a file another user owns is refused, since the rewritten
file would belong to whoever ran this. Run it with that user's environment too: a daemon
holds `ac2d.lock` in its runtime directory (`$AC2_RUNTIME_DIR`, else
`$XDG_RUNTIME_DIR/ac2`, else `$TMPDIR` or `/tmp` + `/ac2-<user>`) while it runs, and the
converter refuses to start while that lock is held, then takes it itself (making the file
when it is missing, as the daemon does) so no daemon starts mid-run. A daemon run with
another runtime directory than this environment names (`sudo -u ac2` without
`XDG_RUNTIME_DIR`), or on Windows, where this is not checked, is not seen.

Stop and disable the units before the run (`systemctl --user disable --now ac2d`), enable
and start them after it, then check each is active (`systemctl --user is-active ac2d`): a
daemon that starts while the converter holds the lock exits as "another ac2d is running",
which its unit counts as a clean exit and does not restart.

Each file is rewritten atomically; the original is kept beside it as `<name>.pre106` (the
name the first run of this converter gave its backups; a sidecar: `<name>.pre116`;
rig.json: `<name>.pre111`; `.1`, `.2`, … appended when an earlier run's backup is there:
none is ever written over).
A file already in the new shape is left alone, so a second run changes nothing and exits 0.
A directory argument (`--plans`) in which no file is of a kind this converts, none
to convert and none already converted, prints `<dir>: nothing to convert` and the run exits
non-zero, the other arguments converted all the same: such a directory is most likely the
wrong path (`~` under `sudo -u` is the invoking user's home), and the files left behind would
be set aside by the new daemon. A directory with every file already converted prints
`<dir>: <n> already converted`. Covers, per file:

- rig.json (rig settings) 11 to 20 -> 21 (18 -> 19: a rig meter's stimulus the spec its
  generator plays; 19 -> 20: a stream to open gains `stimulus_outputs: []`; 20 -> 21: each
  paired rig gains `shared_clock: false`). 11 or 12 -> 13: `monitor_session` ->
  `monitor_stream`; a band transfer's bands tagged by `type`, not `status`; a paired rig without `data` (its data
  endpoint is the port after `ctrl`); a pane layout's `levels` and `plates` written out
  where missing (none set, every plate at its default place and size); every rig id (a
  paired rig's `rig`, a remote input's `rig`, a pane's pinned rig `id`) a decimal string;
  every cue state's DMX level with `snap: false` (it fades, as every level did); a
  `sacn_target` of `null` (no sACN output). A file of format 12 (a 106 daemon's) gets the
  `sacn_target` and the steps after it alone. 13 -> 14 (a 107 daemon's file, and a step of
  every older one): every rig meter's `config` gains `stimulus: null`, a meter keeping no
  stimulus. 14 -> 15 (a 108 daemon's file, and a step of every older one): every
  pane of a rig meter's layout gains `sweep_reference: true`, `min_max: false` and the
  `display` a new pane starts with (`PANE_DISPLAY`: phase wrapped,
  coherence in its own pane, distortion in dB, the whole impulse response at -60 … 3 dB,
  Leq columns without history, the legend shown), what a pane showed before it kept them,
  and a spectrum pane split over its spectrograph
  (`spectrum_spectrograph`, a view no longer offered) shows the curve (`spectrum`).
  15 -> 16 (a 109 daemon's file, and a step of every older one): every pane's
  `display` gains `freq_hz: null`, the frequency axis on the home range of the rig's rate
  (the app kept its zoom to itself before). 16 -> 17 (a 110 daemon's file, and the last
  step of every older one): every rig meter gains `visible: true`, shown (an app hid a
  curve in its own `ui.toml` before, which this does not read).
- calibration store 4 -> 5: an input's `InputKind` tagged by `type`, not `kind`; an
  electrical calibration's `loading` written out (`null`, unloaded) where missing; every
  `calibrated_at` and `imported_at` a decimal string.
- plan files (`plans/*.json`), unversioned -> `version: 1`: a surface tagged by `type`,
  not `kind`.
- authorized clients (text, `<name> <key>` a line) -> `<name> <key> <role>`: every app's key
  becomes `operator` (what every key could do before roles); a rig's `rig=<id>` stays. No
  key is printed.
- raw-capture sidecars (`--recordings DIR`: every `*.ac2rec.json` in it, the daemon's
  recording directory, default `~/.local/share/ac2/recordings`) 4, 5 or 6 -> 7. 4 -> 5 (a
  106 capture): `remote_timing`
  written out, one entry per remote channel from file frame 0, placed `exact`, since a
  recording made before clock tracking never resampled a remote channel. 5 -> 6 (a 107
  capture, or a 106 one after its first step): the generator state, at the start and in
  each timeline change, stamped with revision 0 and no lease, as a state from before the
  daemon stamped them. 6 -> 7 (a capture of 108 to 115, or an older one after its steps):
  the version number alone. The WAV beside it is not touched. A version-3 sidecar (a 105 capture) is refused: those are not converted
  (keep the WAV).

Deleted once every host has been converted.
"""

import argparse
import copy
import errno
import json
import os
import shutil
import stat
import sys
import tempfile

try:
    import fcntl
except ImportError:  # Windows: the daemon's lock is not checked there (see above).
    fcntl = None

RIG_FORMAT = "ac2-rig-settings"
CAL_FORMAT = "ac2-calibrations"
PLAN_VERSION = 1
AUTH_HEADER = "# ac2 authorized clients: <name> <Z85 CURVE public key> <operator | viewer | rig=<rig id>>"
AUTH_ROLES = ("operator", "viewer")
RAW_FORMAT = "ac2-raw-capture"
RAW_SUFFIX = ".ac2rec.json"
# Originals of the 106 round's files, of the 116 round's sidecars (an earlier round's
# sidecar backup beside one is `.pre107` or `.pre108`) and of the 111 round's rig.json (an
# earlier round's backup beside one is `.pre109` or `.pre110`).
PRE106 = ".pre106"
PRE111 = ".pre111"
PRE116 = ".pre116"


def retag(obj, old):
    """`obj`, a dict tagged by `old`, tagged by `type` instead (key order kept)."""
    if not isinstance(obj, dict) or old not in obj or "type" in obj:
        return obj
    return {("type" if k == old else k): v for k, v in obj.items()}


def band_transfer_types(node):
    """Every band transfer's bands under `node` tagged by `type`."""
    if isinstance(node, dict):
        for k, v in list(node.items()):
            if k == "transfer" and isinstance(v, dict) and isinstance(v.get("bands"), list):
                v["bands"] = [retag(b, "status") for b in v["bands"]]
            band_transfer_types(v)
    elif isinstance(node, list):
        for v in node:
            band_transfer_types(v)


LAYOUT_LEVELS = ("transfer", "spectrum_dbfs", "spectrum_spl", "distortion")
LAYOUT_PLATES = ("legend", "readout", "mark", "peaks", "harmonics", "loudness")


def layout_fields(node):
    """Every pane layout under `node` (a map with `chrome` and `content`) with its `levels`
    and `plates`, as a layout that never set them reads."""
    if isinstance(node, dict):
        if "chrome" in node and "content" in node:
            node.setdefault("levels", {k: None for k in LAYOUT_LEVELS})
            node.setdefault("plates", {k: {"at": None, "scale": 1.0} for k in LAYOUT_PLATES})
        for v in node.values():
            layout_fields(v)
    elif isinstance(node, list):
        for v in node:
            layout_fields(v)


def dmx_snaps(node):
    """Every cue state's DMX levels under `node` (a `CueAction`: `osc` and `dmx`) with
    `snap: false`."""
    if isinstance(node, dict):
        if "osc" in node and isinstance(node.get("dmx"), list):
            for d in node["dmx"]:
                if isinstance(d, dict):
                    d.setdefault("snap", False)
        for v in node.values():
            dmx_snaps(v)
    elif isinstance(node, list):
        for v in node:
            dmx_snaps(v)


def dec(v):
    """A u64 as the files now hold it: its decimal string (a JSON number read by Python is
    exact, so nothing is lost here)."""
    return str(v) if isinstance(v, int) and not isinstance(v, bool) else v


def rig_ids(node):
    """Every rig id under `node` as a decimal string: a pinned rig of a pane
    (`{"type": "rig", "id": ...}`) and the `rig` of a paired rig or a remote input."""
    if isinstance(node, dict):
        if node.get("type") == "rig" and "id" in node:
            node["id"] = dec(node["id"])
        if "rig" in node:
            node["rig"] = dec(node["rig"])
        for v in node.values():
            rig_ids(v)
    elif isinstance(node, list):
        for v in node:
            rig_ids(v)


def wall_times(node, keys):
    """Every value under `node` keyed by one of `keys` as a decimal string."""
    if isinstance(node, dict):
        for k, v in node.items():
            if k in keys:
                node[k] = dec(v)
            else:
                wall_times(v, keys)
    elif isinstance(node, list):
        for v in node:
            wall_times(v, keys)


def electrical_loading(node):
    """Every electrical calibration under `node` with its `loading`, `null` where missing."""
    if isinstance(node, dict):
        if node.get("type") == "electrical" and "mic_sensitivity_from" in node:
            node.setdefault("loading", None)
        for v in node.values():
            electrical_loading(v)
    elif isinstance(node, list):
        for v in node:
            electrical_loading(v)


def convert_rig(doc):
    """The rig settings document in format 21; raises ValueError on another version."""
    if doc.get("format") != RIG_FORMAT:
        raise ValueError(f"not {RIG_FORMAT}")
    version = doc.get("version")
    if version == 21:
        return None
    if version == 20:
        return rig_20_to_21(doc)
    if version == 19:
        return rig_20_to_21(rig_19_to_20(doc))
    if version == 18:
        return rig_20_to_21(rig_19_to_20(rig_18_to_19(doc)))
    return rig_20_to_21(rig_19_to_20(rig_18_to_19(convert_rig_to_18(doc))))


def convert_rig_to_18(doc):
    """`doc`, of format 11 to 17, in format 18."""
    version = doc.get("version")
    if version == 17:
        return rig_17_to_18(doc)
    if version == 16:
        return rig_17_to_18(rig_16_to_17(doc))
    if version == 15:
        return rig_17_to_18(rig_16_to_17(rig_15_to_16(doc)))
    if version == 14:
        return rig_17_to_18(rig_16_to_17(rig_15_to_16(rig_14_to_15(doc))))
    if version == 13:
        return rig_17_to_18(rig_16_to_17(rig_15_to_16(rig_14_to_15(rig_13_to_14(doc)))))
    if version == 12:
        return rig_17_to_18(rig_16_to_17(rig_15_to_16(rig_14_to_15(rig_13_to_14(rig_12_to_13(doc))))))
    if version != 11:
        raise ValueError(f"format version {version!r}; this converter reads 11 to 20")
    out = {}
    for key, value in doc.items():
        out["monitor_stream" if key == "monitor_session" else key] = value
    band_transfer_types(out.get("meters"))
    layout_fields(out.get("meters"))
    out["peers"] = [
        {k: v for k, v in p.items() if k != "data"} if isinstance(p, dict) else p
        for p in out.get("peers", [])
    ]
    rig_ids(out.get("peers"))
    rig_ids(out.get("meters"))
    rig_ids(out.get("monitor_stream"))
    dmx_snaps(out.get("meters"))
    out["version"] = 12
    return rig_17_to_18(rig_16_to_17(rig_15_to_16(rig_14_to_15(rig_13_to_14(rig_12_to_13(out))))))


def rig_12_to_13(doc):
    """Format 12 -> 13: the `sacn_target` section, `null` (no sACN output was set)."""
    out = {}
    for key, value in doc.items():
        out[key] = value
        if key == "artnet_fade":
            out["sacn_target"] = None
    out.setdefault("sacn_target", None)
    out["version"] = 13
    return out


def rig_13_to_14(doc):
    """Format 13 -> 14: every rig meter's `config` gains `stimulus`, `null` (a rig meter
    kept none before measurements could keep one), written after `scope` as the daemon
    writes it."""
    out = dict(doc)
    meters = []
    for m in doc.get("meters") or []:
        config = m.get("config") if isinstance(m, dict) else None
        if isinstance(config, dict) and "stimulus" not in config:
            new = {}
            for key, value in config.items():
                new[key] = value
                if key == "scope":
                    new["stimulus"] = None
            new.setdefault("stimulus", None)
            m = {**m, "config": new}
        meters.append(m)
    if "meters" in doc:
        out["meters"] = meters
    out["version"] = 14
    return out


# What a new pane draws with: the display a pane of format 14 showed, before it kept one.
PANE_DISPLAY = {
    "phase_view": "wrapped",
    "coherence_placement": "pane",
    "distortion_unit": "db",
    "ir_axes": {"time_ms": None, "amplitude": None, "level_db": {"lo": -60.0, "hi": 3.0}},
    "leq": {"style": "columns", "history": False},
    "legend_hidden": False,
}


def pane_display(node):
    """`node` with every pane layout under it (a map with `chrome` and `content`) in the 15
    shape: `sweep_reference`, `sweep_peaks`, `min_max` and `display` as a pane showed them
    before it kept them (the reference harmonics on, no peaks on a sweep's response, no
    min/max band, a new pane's display), and the
    spectrum split over its spectrograph, a view no longer offered, as the curve."""
    if isinstance(node, dict):
        out = {k: pane_display(v) for k, v in node.items()}
        if "chrome" in out and "content" in out:
            out.setdefault("sweep_reference", True)
            out.setdefault("sweep_peaks", False)
            out.setdefault("min_max", False)
            out.setdefault("display", copy.deepcopy(PANE_DISPLAY))
            if out.get("spectrum_view") == "spectrum_spectrograph":
                out["spectrum_view"] = "spectrum"
        return out
    if isinstance(node, list):
        return [pane_display(v) for v in node]
    return node


def rig_14_to_15(doc):
    """Format 14 -> 15: every pane of a rig meter's layout in the 15 shape
    (`pane_display`); nothing else changes."""
    out = dict(doc)
    if "meters" in doc:
        out["meters"] = pane_display(doc["meters"])
    out["version"] = 15
    return out


def pane_freq(node):
    """`node` with every pane layout's `display` under it in the 16 shape: `freq_hz`
    `null`, the home range of the rig's rate (the axis was the app's alone before)."""
    if isinstance(node, dict):
        out = {k: pane_freq(v) for k, v in node.items()}
        display = out.get("display")
        if "chrome" in out and "content" in out and isinstance(display, dict):
            out["display"] = {**display, "freq_hz": display.get("freq_hz")}
        return out
    if isinstance(node, list):
        return [pane_freq(v) for v in node]
    return node


def rig_15_to_16(doc):
    """Format 15 -> 16: every pane of a rig meter's layout keeps a frequency axis
    (`pane_freq`, on home); nothing else changes."""
    out = dict(doc)
    if "meters" in doc:
        out["meters"] = pane_freq(doc["meters"])
    out["version"] = 16
    return out


def rig_16_to_17(doc):
    """Format 16 -> 17: every rig meter gains `visible`, `true` (the file kept no hidden
    meter before: an app kept that to itself); nothing else changes."""
    out = dict(doc)
    if "meters" in doc:
        out["meters"] = [
            {**m, "visible": m.get("visible", True)} if isinstance(m, dict) else m
            for m in doc["meters"]
        ]
    out["version"] = 17
    return out


def rig_17_to_18(doc):
    """Format 17 -> 18: `resume_at_start` off and no `resume_stream` (a converted rig
    resumes no stream at start); nothing else changes."""
    out = dict(doc)
    out["resume_at_start"] = False
    out["resume_stream"] = None
    out["version"] = 18
    return out


def stimulus_as_spec(st):
    """A rig meter's stimulus of format 18 (`signal`, `level`, `band`, `outputs`) as the
    spec its generator plays (`signal` carrying the level, and the band of a noise; `routes`
    at 0 dB trim), as the daemon's own step does; `None` and a spec are left as they are,
    and one that cannot be read too (the daemon reports that meter as damaged)."""
    if not isinstance(st, dict) or "routes" in st:
        return st
    old, level, outputs = st.get("signal"), st.get("level"), st.get("outputs")
    if not isinstance(old, dict) or not isinstance(level, (int, float)) or not isinstance(outputs, list):
        return st
    kind = old.get("type")
    if kind in ("white", "pink", "periodic_pink"):
        colour = {"type": kind, **({"period": old["period"]} if "period" in old else {})}
        signal = {"type": "noise", "colour": colour, "band": st.get("band"), "level": level}
    elif kind == "sine" and "freq" in old:
        signal = {"type": "sine", "freq": old["freq"], "on_bin": old.get("on_bin", True), "level": level}
    else:
        return st
    return {"signal": signal, "routes": [{"output": o, "trim": 0.0} for o in outputs]}


def rig_18_to_19(doc):
    """Format 18 -> 19: a rig meter's stimulus is the spec its generator plays."""
    out = dict(doc)
    if isinstance(doc.get("meters"), list):
        out["meters"] = [
            {**m, "config": {**m["config"], "stimulus": stimulus_as_spec(m["config"].get("stimulus"))}}
            if isinstance(m, dict) and isinstance(m.get("config"), dict)
            else m
            for m in doc["meters"]
        ]
    out["version"] = 19
    return out


def rig_19_to_20(doc):
    """Format 19 -> 20: a stream to open names no stimulus output (`stimulus_outputs: []`)."""
    out = dict(doc)
    for key in ("monitor_stream", "resume_stream"):
        if isinstance(doc.get(key), dict):
            out[key] = {**doc[key], "stimulus_outputs": []}
    out["version"] = 20
    return out


def rig_20_to_21(doc):
    """Format 20 -> 21: no paired rig stated to share this rig's sample clock."""
    out = dict(doc)
    if isinstance(doc.get("peers"), list):
        out["peers"] = [{**p, "shared_clock": False} if isinstance(p, dict) else p for p in doc["peers"]]
    out["version"] = 21
    return out


def convert_cal(doc):
    """The calibration store in format 5; raises ValueError on another version."""
    if doc.get("format") != CAL_FORMAT:
        raise ValueError(f"not {CAL_FORMAT}")
    version = doc.get("version")
    if version == 5:
        return None
    if version != 4:
        raise ValueError(f"format version {version!r}; this converter reads 4")
    out = dict(doc)
    out["inputs"] = [
        {**i, "kind": retag(i.get("kind"), "kind")} if isinstance(i, dict) else i
        for i in doc.get("inputs", [])
    ]
    electrical_loading(out.get("sensitivities"))
    wall_times(out, {"calibrated_at", "imported_at"})
    out["version"] = 5
    return out


def convert_plan(doc):
    """A plan file in version 1; raises ValueError when it is no plan."""
    if not isinstance(doc, dict) or "name" not in doc or "outline" not in doc:
        raise ValueError("not a plan")
    if doc.get("version") == PLAN_VERSION:
        return None
    if "version" in doc:
        raise ValueError(f"plan file version {doc['version']!r}; this converter reads none")
    out = {"version": PLAN_VERSION}
    for key, value in doc.items():
        if key == "surfaces" and isinstance(value, list):
            value = [
                {**s, "surface": retag(s.get("surface"), "kind")} if isinstance(s, dict) else s
                for s in value
            ]
        out[key] = value
    return out


def convert_sidecar(doc):
    """The raw-capture sidecar in version 7; `None` when it is already; raises ValueError on
    another version.

    A version-4 sidecar (a 106 capture) takes every step, 4 -> 5 -> 6 -> 7; a version-5 one
    the last two."""
    if not isinstance(doc, dict) or doc.get("format") != RAW_FORMAT:
        raise ValueError(f"not {RAW_FORMAT}")
    version = doc.get("version")
    if version == 7:
        return None
    if version == 4:
        doc = sidecar_5_to_6(sidecar_4_to_5(doc))
    elif version == 5:
        doc = sidecar_5_to_6(doc)
    elif version != 6:
        raise ValueError(
            f"sidecar version {version!r}; this converter reads 4, 5 and 6 (captures from"
            " before PROTO 106 are not converted: keep the WAV)"
        )
    return sidecar_6_to_7(doc)


def sidecar_4_to_5(doc):
    """Version 4 -> 5: every remote channel (one whose `remote` is set) gets the entry the
    version-5 recorder writes at its first block for a channel the clock servo does not
    steer: from file frame 0, at the recording's first stream sample, placed exactly. A
    recording that wrote no frames gets none, as the recorder writes none before a frame. An
    unfinished one (`end` null) keeps its entries: the daemon's recovery drops those past
    what reached the disk."""
    end = doc.get("end")
    written = end is None or int(end["frames"]) > 0
    start = int(doc["start"]["stream_sample"])
    out = dict(doc)
    out["version"] = 5
    out["remote_timing"] = [
        {"channel": i, "frame": 0, "stream_sample": start, "placed": {"type": "exact"}}
        for i, c in enumerate(doc["audio"]["channels"])
        if written and c.get("remote") is not None
    ]
    return out


def stamped_generator(g):
    """A generator state as PROTO 108 writes it: with the daemon's generator revision and
    the lease it belongs to. A recording made before either was stamped reads revision 0 and
    no lease: nothing orders a recorded state against a live one."""
    if not isinstance(g, dict):
        raise ValueError("a generator state that is not an object")
    out = {"rev": 0, "lease": None}
    out.update(g)
    return out


def sidecar_5_to_6(doc):
    """Version 5 -> 6: the initial generator state and every generator change in the
    timeline stamped as `stamped_generator` says."""
    out = dict(doc)
    out["version"] = 6
    initial = dict(doc["initial"])
    initial["generator"] = stamped_generator(initial["generator"])
    out["initial"] = initial
    timeline = []
    for e in doc.get("timeline", []):
        change = e.get("change") if isinstance(e, dict) else None
        if isinstance(change, dict) and change.get("type") == "generator":
            e = {**e, "change": {**change, "value": stamped_generator(change.get("value"))}}
        timeline.append(e)
    out["timeline"] = timeline
    return out


def sidecar_6_to_7(doc):
    """Version 6 -> 7: the version number alone. Version 7 only adds a discontinuity cause
    (`stamps_moved`) that a version-6 recorder never wrote, so every version-6 document is
    a valid version-7 one as it stands."""
    out = dict(doc)
    out["version"] = 7
    return out


def convert_auth(text):
    """The authorized-clients text with a role on every key line; `None` when every line
    has one. A line that is neither shape is an error naming its line number only: the
    file holds keys."""
    out = []
    changed = False
    for n, line in enumerate(text.splitlines(), 1):
        t = line.strip()
        if t.startswith("# ac2 authorized clients"):
            changed |= t != AUTH_HEADER
            out.append(AUTH_HEADER)
            continue
        if not t or t.startswith("#"):
            out.append(line)
            continue
        f = t.split()
        if len(f) == 2:
            out.append(f"{f[0]} {f[1]} operator")
            changed = True
        elif len(f) == 3 and (f[2] in AUTH_ROLES or f[2].startswith("rig=")):
            out.append(line)
        else:
            raise ValueError(f"line {n}: neither `<name> <key>` nor `<name> <key> <role>`")
    return "\n".join(out) + "\n" if changed else None


def sync_dir(d):
    fd = os.open(d, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def keep_original(path, mode, suffix):
    """Copies `path` beside it as `<path><suffix>`, or `<suffix>.1`, `.2`, … when that is
    taken: a backup made by an earlier run is the only copy of what it holds, so it is never
    written over. The copy is on disk before the original is replaced."""
    n = 0
    while True:
        keep = path + suffix + (f".{n}" if n else "")
        try:
            fd = os.open(keep, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            break
        except FileExistsError:
            n += 1
    with os.fdopen(fd, "wb") as out, open(path, "rb") as src:
        shutil.copyfileobj(src, out)
        out.flush()
        os.fsync(out.fileno())
    shutil.copystat(path, keep)
    os.chmod(keep, mode)
    sync_dir(os.path.dirname(os.path.abspath(path)))
    return keep


def check_owner(st):
    """Refuses a file another user owns: the new file is created by whoever runs this, and
    the daemon refuses an authorized-clients file it does not own (every network client
    locked out) and could not rewrite a settings file it does not own."""
    if hasattr(os, "geteuid") and st.st_uid != os.geteuid():
        raise ValueError(
            f"owned by uid {st.st_uid}, not by this user (uid {os.geteuid()}): "
            "run the converter as the daemon's user"
        )


def write_beside(path, text, keep_suffix, mode=None):
    """Writes `text` over `path` atomically, with `mode` (default: its own); the original
    kept beside it as `<path><keep_suffix>` ([`keep_original`]), with the same mode."""
    st = os.stat(path)
    check_owner(st)
    mode = st.st_mode & 0o777 if mode is None else mode
    keep = keep_original(path, mode, keep_suffix)
    d = os.path.dirname(os.path.abspath(path))
    fd, tmp = tempfile.mkstemp(dir=d, prefix=".convert-")
    os.chmod(tmp, mode)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(text)
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, path)
    sync_dir(d)
    print(f"{path}: converted (original kept as {keep})")


# What a rewrite did with a file: `None` when it is no file of a kind this converts.
CONVERTED = "converted"
ALREADY = "already"


def rewrite(path, convert, keep_suffix=PRE106):
    with open(path, encoding="utf-8") as f:
        doc = json.load(f)
    new = convert(doc)
    if new is None:
        print(f"{path}: already converted")
        return ALREADY
    write_beside(path, json.dumps(new, indent=2, ensure_ascii=False) + "\n", keep_suffix)
    return CONVERTED


def rewrite_auth(path, _convert, keep_suffix=PRE106):
    with open(path, encoding="utf-8") as f:
        new = convert_auth(f.read())
    if new is None:
        print(f"{path}: already converted")
        return ALREADY
    # Whoever may write the list may make any key an operator: the daemon refuses one that
    # another user or the group could write.
    write_beside(path, new, keep_suffix, mode=0o600)
    return CONVERTED


def runtime_dir():
    """The daemon's runtime directory as `ac2_paths::runtime_dir` finds it on Unix."""
    for name, sub in (("AC2_RUNTIME_DIR", None), ("XDG_RUNTIME_DIR", "ac2")):
        d = os.environ.get(name)
        if d:
            return os.path.join(d, sub) if sub else d
    user = os.environ.get("USER") or os.environ.get("USERNAME") or "user"
    # Rust's `std::env::temp_dir` on Unix: `$TMPDIR`, else `/tmp`, never probed.
    return os.path.join(os.environ.get("TMPDIR") or "/tmp", f"ac2-{user}")


class DaemonRunning(Exception):
    pass


class ForeignRuntimeDir(Exception):
    pass


def hold_daemon_lock(path):
    """Takes the daemon's instance lock at `path` and returns its descriptor, held until
    closed, or `None` on Windows. The file and its directory (owner-only) are made when
    missing, as the daemon makes them: after a reboot the runtime directory is empty, and a
    lock not held would let a daemon start mid-run. Raises [`DaemonRunning`] while a daemon
    holds it: it appends to its logs and rewrites its files while it runs, so a conversion
    then would lose rows or be written over.

    The directory must be this user's own and no link, as the daemon requires of it
    (`ac2_paths::socket_dir`): the fallback `/tmp/ac2-<user>` can be made first by another
    user, and a lock taken there, or a file created through a link planted there, would be
    another user's to hold or to point anywhere. Raises [`ForeignRuntimeDir`] otherwise."""
    if fcntl is None:
        return None
    d = os.path.dirname(path)
    os.makedirs(d, mode=0o700, exist_ok=True)
    try:
        dfd = os.open(d, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    except OSError as e:
        if e.errno in (errno.ELOOP, errno.ENOTDIR):
            raise ForeignRuntimeDir(f"{d} is not a directory of its own (a link?)") from None
        raise
    try:
        # Checked on the directory opened, so it cannot be swapped between check and use.
        st = os.fstat(dfd)
        if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.geteuid():
            raise ForeignRuntimeDir(f"{d} belongs to another user (uid {st.st_uid})")
        os.fchmod(dfd, 0o700)
        # Never truncated: the file's content is nothing, only its lock counts.
        fd = os.open(
            os.path.basename(path),
            os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW,
            0o600,
            dir_fd=dfd,
        )
    finally:
        os.close(dfd)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        os.close(fd)
        raise DaemonRunning(
            f"an ac2d holds {path}: stop it (`systemctl --user stop ac2d`) and run this again"
        ) from None
    return fd


def main(argv):
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("--rig", action="append", default=[], help="a rig.json to convert")
    ap.add_argument("--cal", action="append", default=[], help="a calibration store to convert")
    ap.add_argument(
        "--plans", action="append", default=[], help="a plan directory: every *.json in it"
    )
    ap.add_argument(
        "--auth", action="append", default=[], help="an authorized-clients file to convert"
    )
    ap.add_argument(
        "--recordings",
        action="append",
        default=[],
        help=f"a recording directory: every *{RAW_SUFFIX} in it",
    )
    args = ap.parse_args(argv)
    if not (args.rig or args.cal or args.plans or args.auth or args.recordings):
        ap.error("nothing to convert: give --rig, --cal, --plans, --auth or --recordings PATH")
    # Taken before anything is listed: a daemon started meanwhile could add a plan that the
    # run would then miss, or rewrite one it is about to rewrite.
    try:
        lock = hold_daemon_lock(os.path.join(runtime_dir(), "ac2d.lock"))
    except (DaemonRunning, ForeignRuntimeDir, OSError) as e:
        print(f"refused: {e}", file=sys.stderr)
        return 1
    try:
        return convert_all(args)
    finally:
        if lock is not None:
            os.close(lock)


def convert_all(args):
    """Every job `args` names, the daemon's lock held: 1 when any failed."""
    # Each job: (file, rewrite, convert, backup suffix, the directory argument it was found
    # under or None).
    jobs = [(p, rewrite, convert_rig, PRE111, None) for p in args.rig]
    jobs += [(p, rewrite, convert_cal, PRE106, None) for p in args.cal]
    jobs += [(p, rewrite_auth, None, PRE106, None) for p in args.auth]
    dirs = []
    for d in args.plans:
        try:
            names = sorted(n for n in os.listdir(d) if n.endswith(".json"))
        except OSError as e:
            print(f"{d}: {e}", file=sys.stderr)
            return 1
        jobs += [(os.path.join(d, n), rewrite, convert_plan, PRE106, d) for n in names]
        dirs.append(d)
    # Taken by suffix, so neither a kept original (`….ac2rec.json.pre116`) nor a recording
    # being deleted (a hidden `.<name>.ac2rec.json.deleting`) is converted. A recording
    # directory with no sidecar is a host that has kept no recording, not a wrong path.
    for d in args.recordings:
        try:
            names = sorted(n for n in os.listdir(d) if n.endswith(RAW_SUFFIX))
        except OSError as e:
            print(f"{d}: {e}", file=sys.stderr)
            return 1
        jobs += [(os.path.join(d, n), rewrite, convert_sidecar, PRE116, None) for n in names]
    failed = False
    # Per directory argument: files of a kind converted here (failed ones too), and those
    # already in the new shape.
    seen = {d: [0, 0] for d in dirs}
    for p, run, convert, keep, d in jobs:
        try:
            done = run(p, convert, keep)
        except (OSError, ValueError) as e:
            print(f"{p}: {e}", file=sys.stderr)
            failed = True
            done = CONVERTED
        if d is not None and done is not None:
            seen[d][0 if done == CONVERTED else 1] += 1
    for d, (to_convert, already) in seen.items():
        # A directory that names no file of these kinds is most likely the wrong path (a
        # `~` that expanded to another user's home): a success here would leave the real
        # files unconverted for the new daemon to set aside, a meter's history lost.
        if to_convert == 0 and already == 0:
            print(f"{d}: nothing to convert", file=sys.stderr)
            failed = True
        elif to_convert == 0:
            print(f"{d}: {already} already converted")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
