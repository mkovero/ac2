"""Fixture ctrl requests and events (mirror `crates/ac2-proto/src/samples`)."""

from __future__ import annotations

import ac2proto as p
from fixture_frames import (
    INPUTS,
    LOG_GRID,
    PREVIEW_INPUTS,
    PREVIEW_PAIRS,
    TIMING_STATUS,
)


TOKEN = bytes.fromhex("0123456789abcdeffedcba9876543210")

# ketunkolo as pupu knows it (`samples::remote`).
KETUNKOLO = 0x6B657475_6E6B6F6C
KETUNKOLO_INPUT = {"slot": 0, "rig": KETUNKOLO, "rig_name": "ketunkolo", "channel": 0}
KETUNKOLO_PEER = {
    "rig": KETUNKOLO,
    "name": "ketunkolo",
    "ctrl": "tcp://192.168.9.20:47820",
    "key": "rq:rM>}U?@Lns47E1%kR.o@n%FcmmsL/@{H8]yf7",
    "shared_clock": False,
}


# samples::builders::spec(): periodic pink on outputs 1 and 2, the second trimmed.
STIM_SPEC = {
    "signal": {
        "type": "noise",
        "colour": {"type": "periodic_pink", "period": 131072},
        "band": {"highpass": 30.0, "lowpass": None, "order": "fourth"},
        "level": -20.0,
    },
    "routes": [{"output": 0, "trim": 0.0}, {"output": 1, "trim": -22.0}],
}


def req(idx, op, args=None):
    cmd = {"op": op}
    if args is not None:
        cmd["args"] = args
    return {"v": p.PROTO_VERSION, "id": idx, "cmd": cmd}


def osc_message(path, args, append_level):
    return {"path": path, "args": args, "append_level": append_level}


def dmx(pairs):
    """A frame's levels (`DmxLevel`): what is output, or what a test frame holds."""
    return [{"channel": c, "value": v} for c, v in pairs]


def cue_dmx(sets):
    """A cue state's levels (`DmxSet`): `(channel, value, snap)`."""
    return [{"channel": c, "value": v, "snap": snap} for c, v, snap in sets]


LIGHT_CUE = {
    "ok": {
        "osc": osc_message("/light/red", [{"type": "int", "value": 0}], False),
        "dmx": cue_dmx([(12, 0, False), (13, 255, False)]),
    },
    "near": {
        "osc": osc_message(
            "/light/red",
            [{"type": "float", "value": 0.5}, {"type": "str", "value": "near"}],
            False,
        ),
        "dmx": [],
    },
    "over": {
        "osc": osc_message("/light/red", [{"type": "int", "value": 1}], True),
        "dmx": cue_dmx([(12, 255, False), (14, 40, False)]),
    },
    "fault": {"osc": None, "dmx": cue_dmx([(512, 255, True)])},
}

RIG = {
    "rev": 38,
    "osc_target": "192.168.9.20:9000",
    "artnet_target": {"addr": "192.168.9.255:6454", "universe": 1},
    "artnet_fade": 1.5,
    "sacn_target": {
        "dest": {"type": "multicast", "interface": "192.168.9.4"},
        "universe": 1,
        "priority": 100,
    },
    "monitor_at_start": True,
    "resume_stream_at_start": True,
    "resume_stream": {
        "backend": "coreaudio",
        "input_device": {"type": "id", "id": "hw:UMC1820"},
        "output_device": {"type": "default"},
        "input_channels": [0, 1, 2],
        "spare_inputs": 0,
        "output_channels": 2,
        "sample_rate_hz": 48000,
        "buffer_frames": None,
        "loopback": {"output": 1, "input": 0},
        "remote_inputs": [],
        "link_offset": None,
        "stimulus_outputs": [0],
    },
    "resume_not_stored": None,
    "monitor_not_stored": None,
    "resume_progress": {
        "type": "not_resumed",
        "error": "no device hw:UMC1820",
        "capture_only": True,
    },
    "levels": {
        "ballistic": "type1",
        "correlation_window": "short",
        "over_threshold": -1.0,
        "correlation_gate": -50.0,
        "loudness_target": -16.0,
    },
    "zone": {"name": "Europe/Helsinki", "utc_offset_s": 10800},
    "osc": {"sent": 12, "last_error": "Connection refused (os error 111)"},
    "artnet": {"sent": 340, "last_error": None},
    "artnet_socket": {"type": "conforming"},
    "sacn": {"sent": 338, "last_error": None},
    "dmx": dmx([(12, 255), (14, 40)]),
    "cues": [
        {"meas": 4, "subject": {"type": "meter"}, "state": "over"},
        {
            "meas": 4,
            "subject": {"type": "window", "duration": 1800.0, "weighting": "a"},
            "state": "near",
        },
    ],
    "damaged_files": [
        {
            "kind": "rig_settings",
            "cause": {"type": "damaged"},
            "path": "/home/op/.config/ac2/rig.json",
            "set_aside_as": "/home/op/.config/ac2/rig.json.damaged-1790000000",
            "reason": "EOF while parsing an object at line 3 column 0; restored the previous copy",
            "start_max_level": None,
            "at": 1790000000000000000,
        },
        {
            "kind": "rig_settings",
            "cause": {"type": "other_version", "found": 16, "reads": 18},
            "path": "/home/op/.config/ac2/rig.json",
            "set_aside_as": "/home/op/.config/ac2/rig.json.v16",
            "reason": "no max level read: this start began at −50.0 dBFS",
            "start_max_level": -50.0,
            "at": 1790000000000000000,
        },
    ],
}

MEAS_CONFIG = {
    "name": "Main L",
    "scope": "session",
    "kind": {
        "type": "transfer",
        "config": {
            "reference_input": 0,
            "measurement_input": 1,
            "averaging": {"type": "fifo", "blocks": 8},
            "resolution": {"type": "grid", "grid": "ninety_sixth"},
            "smoothing": {"fraction": "sixth", "mode": "magnitude"},
            "depth": {"type": "fast_lf", "max_settle_s": 1.0},
            "lf_window": "long",
            "peak": "hold",
        },
    },
    "stimulus": {
        "signal": {
            "type": "noise",
            "colour": {"type": "periodic_pink", "period": 65536},
            "band": {"highpass": 40.0, "lowpass": 16000.0, "order": "fourth"},
            "level": -24.0,
        },
        "routes": [{"output": 0, "trim": 0.0}, {"output": 1, "trim": -6.0}],
    },
}

BINS_MEAS_CONFIG = {
    **MEAS_CONFIG,
    "kind": {
        "type": "transfer",
        "config": {**MEAS_CONFIG["kind"]["config"], "resolution": {"type": "bins"}},
    },
}


FINLAND_545_BANDS = [20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0]
FINLAND_545_NIGHT = [74.0, 64.0, 56.0, 49.0, 44.0, 42.0, 40.0, 38.0, 36.0, 34.0, 32.0]

BAND_LEQ_CONFIG = {
    "windows": [
        {
            "band": hz,
            "duration": 3600.0,
            "weighting": "z",
            "limit": night,
            "day_offset": 5.0,
            "warn_margin": 3.0,
            "cue": None,
        }
        for hz, night in zip(FINLAND_545_BANDS, FINLAND_545_NIGHT)
    ]
    + [
        {
            "band": 1000.0,
            "duration": 900.0,
            "weighting": "a",
            "limit": 30.5,
            "day_offset": None,
            "warn_margin": 2.0,
            "cue": LIGHT_CUE,
        }
    ],
    "predicted": {
        "duration": 3600.0,
        "day": None,
        "night": 25.0,
        "warn_margin": 3.0,
        "cue": None,
    },
    "correction": {"impulse": "plus5", "tonal": "none"},
    "transfer": {
        "place": "flat 4 bedroom",
        "measured_at": 1789500000000000000,
        "origin": "measured",
        "bands": [
            {"type": "unchecked", "attenuation": 20.0},
            {"type": "clean", "attenuation": 25.5},
            {"type": "corrected", "attenuation": 30.0, "margin": 5.5},
            {"type": "unusable", "at_least": 35.0},
        ]
        + [{"type": "missing"}] * 24,
    },
}

SPL_MEASUREMENT = {
    "id": 4,
    "config": {
        "name": "FOH SPL",
        "scope": "session",
        "stimulus": None,
        "kind": {
            "type": "spl",
            "config": {
                "input": 1,
                "weighting": "a",
                "time_weighting": "fast",
                "peak_weighting": "c",
                "leq": {
                    "windows": [
                        {
                            "duration": 60.0,
                            "weighting": "a",
                            "limit": None,
                            "warn_margin": 3.0,
                            "cue": None,
                        },
                        {
                            "duration": 1800.0,
                            "weighting": "a",
                            "limit": 99.0,
                            "warn_margin": 3.0,
                            "cue": None,
                        },
                    ],
                    "horizon": 60.0,
                    "peaks": {
                        "lcpeak": {"limit": 135.0, "warn_margin": 3.0, "cue": None},
                        "lafmax": None,
                    },
                },
                "position": {"level": 2.5, "peak": 1.5},
                "bands": BAND_LEQ_CONFIG,
                "cue": LIGHT_CUE,
            },
        },
    },
    "config_rev": 40,
    "edit_rev": 40,
    "rev": 40,
    "running": True,
    "grid_id": None,
    "colour": None,
    "layout": None,
    "offset": 0.0,
    "polarity": "normal",
    "coherence_mask": None,
    "phase_reference": None,
    "visible": True,
    "eq": [],
}

SPL_LOG = {
    "meas": 4,
    "started_at": 1790000000000000000,
    "windows": [
        {
            "duration": 60.0,
            "weighting": "a",
            "judgement": "no_limit",
            "since": 1790000000000000000,
        },
        {
            "duration": 1800.0,
            "weighting": "a",
            "judgement": "over",
            "since": 1790000600000000000,
        },
    ],
    "peaks": {
        "lcpeak": {"judgement": "near", "since": 1790000500000000000},
        "lafmax": {"judgement": "no_limit", "since": 1790000000000000000},
    },
    "alarms": [
        {
            "at": 1790000600000000000,
            "subject": {"type": "window", "duration": 1800.0, "weighting": "a"},
            "kind": "over",
            "level": 99.25,
            "limit": 99.0,
            "position": 2.5,
        },
        {
            "at": 1790000610000000000,
            "subject": {"type": "peak", "quantity": "lcpeak"},
            "kind": "recovered",
            "level": 133.5,
            "limit": 135.0,
            "position": None,
        },
        {
            "at": 1790000620000000000,
            "subject": {"type": "band", "duration": 3600.0, "weighting": "z", "nominal": 63.0},
            "kind": "over",
            "level": 82.5,
            "limit": 80.0,
            "position": None,
        },
        {
            "at": 1790000630000000000,
            "subject": {"type": "predicted"},
            "kind": "over",
            "level": 26.5,
            "limit": 25.0,
            "position": None,
        },
    ],
}


def arrival(delay_samples, level):
    return {
        "delay": delay_samples / 48000.0,
        "delay_samples": delay_samples,
        "level": level,
        "phase": -12.5,
        "uncertainty_samples": 0.25,
        "misfit": 0.125,
        "refined": True,
    }


def finding():
    """samples::finding(): ambiguous, two near-equal arrivals."""
    return {
        "meas": 1,
        "outcome": {
            "type": "ambiguous",
            "reasons": ["borderline_level", "merged_lobe"],
            "ranked": [arrival(600.0, -1.25), arrival(628.5, 0.0)],
            "strongest": arrival(628.5, 0.0),
        },
        "confidence": {
            "psr_db": 18.5,
            "psr_acq_db": 14.0,
            "band_snr_db": 21.25,
            "excited_fraction": 0.875,
            "uncertainty_samples": 0.25,
            "pulse_width_samples": 9.5,
            "period": None,
        },
        "band": {"type": "custom", "lo_hz": 80.0, "hi_hz": 800.0},
        "observation": 0.5,
        "candidates": [arrival(600.0, -1.25), arrival(628.5, 0.0)],
        "found_at": 1790000000000000000,
    }


def _plate(at=None, scale=1.0):
    return {"at": at, "scale": scale}


def _layout_pane(
    kind,
    transfer_view,
    chrome="full",
    content=None,
    transfer_levels=None,
    readout=None,
    programme_view="meters",
):
    return {
        "kind": kind,
        "transfer_view": transfer_view,
        "spectrum_view": "spectrograph_3d",
        "spectrum_camera": {"yaw_deg": -30, "pitch_deg": 20, "zoom_step": 2},
        "spl_view": "meter_leq",
        "sweep_view": "response",
        "programme_view": programme_view,
        "sweep_reference": False,
        "sweep_peaks": True,
        "dynamics": {
            "view": "envelopes",
            "a": {"type": "curve", "rig": {"type": "this_rig"}, "trace": 14, "input": 1},
            "b": {"type": "off"},
            "step": {"level": -8.0, "burst": 1.0},
            "metric": "release_tau",
            "thd": True,
            "all_levels": False,
        },
        "chrome": chrome,
        "min_max": True,
        "display": {
            "phase_view": "group_delay",
            "coherence_placement": "overlay_on_magnitude",
            "distortion_unit": "percent",
            "ir_axes": {
                "time_ms": {"lo": -2.0, "hi": 40.0},
                "amplitude": None,
                "level_db": {"lo": -80.0, "hi": 6.0},
            },
            "leq": {"style": "tiles", "history": True},
            "legend_hidden": True,
            "freq_hz": {"lo": 50.0, "hi": 8000.0},
        },
        "content": content or {"type": "nothing"},
        "levels": {
            "transfer": transfer_levels,
            "spectrum_dbfs": None,
            "spectrum_spl": None,
            "distortion": None,
        },
        "plates": {
            "legend": _plate(),
            "readout": readout or _plate(),
            "mark": _plate(),
            "peaks": _plate(),
            "harmonics": _plate(),
            "loudness": _plate(),
        },
    }


KETUNKOLO = {"type": "rig", "id": 0x0FEDCBA987654321, "name": "ketunkolo"}

# samples::pane_layout(): a transfer pane (level axis zoomed, cursor values dragged to the
# bottom-left at twice the text size) drawing measurement 1's group, another rig's trace 7
# and live curve 4, beside another rig's SPL meter 2 over a Programme pane metering the pair
# of inputs 3 and 4 in its goniometer view.
PANE_LAYOUT = {
    "type": "split",
    "axis": "row",
    "ratio": 0.625,
    "a": {
        "type": "pane",
        "pane": _layout_pane(
            "transfer",
            "phase",
            transfer_levels={"lo": -24.0, "hi": 12.0},
            readout=_plate([0.0, 1.0], 2.0),
            content={
                "type": "curves",
                "entries": [
                    {"rig": {"type": "this_rig"}, "what": {"type": "group", "meas": 1}},
                    {"rig": KETUNKOLO, "what": {"type": "trace", "trace": 7}},
                    {"rig": KETUNKOLO, "what": {"type": "live", "meas": 4}},
                ],
            },
        ),
    },
    "b": {
        "type": "split",
        "axis": "column",
        "ratio": 0.5,
        "a": {
            "type": "pane",
            "pane": _layout_pane(
                "spl",
                "magnitude",
                "no_grid",
                content={"type": "meter", "rig": KETUNKOLO, "meas": 2},
            ),
        },
        "b": {
            "type": "pane",
            "pane": _layout_pane(
                "programme",
                "magnitude",
                content={"type": "pair", "rig": {"type": "this_rig"}, "left": 2, "right": 3},
                programme_view="goniometer",
            ),
        },
    },
}


def delay():
    """samples::delay(): the delay of measurement()."""
    return {
        "meas": 1,
        "rev": 42,
        "applied": 0.0125,
        "applied_samples": 600.25,
        "nudged": 0.25 / 48000.0,
        "nudged_samples": 0.25,
        "tracking": True,
        "awaiting_pick": False,
        "without_stated_latency": {"applied": 0.0045, "arrival": 0.0045 - 0.25 / 48000.0},
    }


def measurement():
    return {
        "id": 1,
        "config": MEAS_CONFIG,
        "config_rev": 40,
        "edit_rev": 43,
        "rev": 43,
        "running": True,
        "grid_id": p.grid_id(LOG_GRID),
        "colour": {"type": "hue", "index": 5},
        "layout": PANE_LAYOUT,
        "offset": 0.0,
        "polarity": "inverted",
        "coherence_mask": 0.5,
        "phase_reference": {"type": "live", "meas": 2},
        "visible": False,
        "eq": [],
    }


MATH_MEASUREMENT = {
    "id": 6,
    "config": {
        "name": "FOH average",
        "scope": "session",
        "stimulus": None,
        "kind": {
            "type": "math",
            "config": {
                "owner": {"type": "meas", "meas": 1},
                "domain": "transfer",
                "expr": {
                    "type": "average",
                    "of": [
                        {"type": "meas", "meas": 1},
                        {"type": "meas", "meas": 2},
                        {"type": "trace", "trace": 7},
                    ],
                    "method": "coherence_weighted",
                },
                "reference": {"type": "operand", "operand": {"type": "meas", "meas": 2}},
                "smoothing": {"fraction": "third", "mode": "magnitude_phase"},
            },
        },
    },
    "config_rev": 62,
    "edit_rev": 62,
    "rev": 62,
    "running": True,
    "grid_id": p.grid_id(LOG_GRID),
    "colour": None,
    "layout": None,
    "offset": 0.0,
    "polarity": "normal",
    "coherence_mask": None,
    "phase_reference": None,
    "visible": True,
    "eq": [],
}


ALIGN_MEASUREMENT = {
    **MATH_MEASUREMENT,
    "id": 9,
    "config": {
        "name": "Sub ↔ Main",
        "scope": "session",
        "stimulus": None,
        "kind": {
            "type": "math",
            "config": {
                "owner": {"type": "meas", "meas": 1},
                "domain": "transfer",
                "expr": {
                    "type": "align",
                    "a": {"type": "trace", "trace": 7},
                    "b": {"type": "meas", "meas": 1},
                    "band": {"lo_hz": 60.0, "hi_hz": 120.0},
                    "max_delay": 0.05,
                },
                "reference": {"type": "operand", "operand": {"type": "trace", "trace": 7}},
                "smoothing": None,
            },
        },
    },
}


SWEEP = {"start": 20.0, "end": 20000.0, "duration": 5.0, "fade_in": 0.01, "fade_out": 0.01}

SWEEP_MEASUREMENT = {
    "id": 7,
    "config": {
        "name": "Genelec 1 m",
        "scope": "session",
        "stimulus": None,
        "kind": {
            "type": "sweep",
            "config": {
                "reference_input": 1,
                "measurement_inputs": [0, 2],
                "crosstalk_inputs": [],
                "outputs": [0, 1],
                "levels": [-50.0, -40.0],
                "sweep": SWEEP,
                "repeats": 2,
                "gate": 0.005,
                "tail": 3.0,
                "lf_harmonics": "fine",
                "resolution": "twenty_fourth",
            },
        },
    },
    "config_rev": 66,
    "edit_rev": 66,
    "rev": 66,
    "running": False,
    "grid_id": None,
    "colour": {"type": "neutral"},
    "layout": None,
    "offset": 0.0,
    "polarity": "normal",
    "coherence_mask": None,
    "phase_reference": None,
    "visible": True,
    "eq": [],
}


def requests():
    """A subset of samples::commands(); `id` is the index in that list."""
    return [
        req(0, "hello", {"client": "ac2-cli 0.0.0"}),
        req(
            2,
            "stream.open",
            {
                "config": {
                    "backend": "coreaudio",
                    "input_device": {"type": "id", "id": "hw:UMC1820"},
                    "output_device": {"type": "default"},
                    "input_channels": [0, 1, 2, 0x8000],
                    "spare_inputs": 0,
                    "output_channels": 2,
                    "sample_rate_hz": 48000,
                    "buffer_frames": None,
                    "loopback": {"output": 1, "input": 0},
                    "remote_inputs": [KETUNKOLO_INPUT],
                    "link_offset": 0.02,
                    "stimulus_outputs": [0],
                }
            },
        ),
        req(
            6,
            "gen.arm",
            {"lease_token": TOKEN, "what": {"type": "adhoc", "spec": STIM_SPEC}},
        ),
        req(
            7,
            "gen.fire",
            {
                "lease_token": TOKEN,
                "gen": {"type": "meas", "meas": 7},
                "detach": {"type": "for", "ms": 10000},
            },
        ),
        req(8, "gen.settings", {"lease_token": TOKEN, "gen": 40, "spec": STIM_SPEC}),
        req(
            11,
            "gen.stop",
            {
                "which": {
                    "type": "gens",
                    "gens": [{"type": "adhoc", "lease": 40}, {"type": "meas", "meas": 7}],
                }
            },
        ),
        req(12, "meas.create", {"config": BINS_MEAS_CONFIG}),
        req(
            18,
            "delay.find",
            {"meas": 1, "band": {"type": "sub"}, "observation": 8.0},
        ),
        req(19, "delay.insert", {"meas": 1, "pick": {"type": "ranked", "index": 1}}),
        req(
            28,
            "trace.import",
            {
                "transfer": 3,
                "format": "ir_wav",
                "role": "trace",
                "ir": {
                    "channel": 1,
                    "window": {"type": "gate", "pre": 0.001, "post": 0.01},
                    "align": "peak",
                    "resolution": "forty_eighth",
                },
                "owner": {"type": "imported"},
            },
        ),
        req(
            31,
            "cal.curve_import",
            {
                "mic": "M30 #1234",
                "label": "0°",
                "file_name": "M30-1234.frd",
                "content": b"20 -0.5\n20000 1.5\n",
                "channel": 1,
            },
        ),
        req(
            33,
            "spl.log_get",
            {"meas": 4, "log": "previous", "from": 120, "max": 3600},
        ),
        req(
            34,
            "sweep.run",
            {"lease_token": TOKEN, "meas": 7, "name": "1083 sweep"},
        ),
        req(41, "stream.inputs", INPUTS),
        req(
            42,
            "cal.delete",
            {"key": {"type": "line", "device": "hw:UMC1820", "channel": 4}},
        ),
        req(
            43,
            "stream.preview",
            {
                "backend": "jack",
                "device": "jack",
                "inputs": PREVIEW_INPUTS,
                "pairs": PREVIEW_PAIRS,
            },
        ),
        req(44, "stream.preview_stop"),
        req(
            45,
            "stream.detect_loopback",
            {
                "lease_token": TOKEN,
                "backend": "jack",
                "input_device": "jack",
                "output_device": "jack",
                "output": 0,
                "level": -30.0,
            },
        ),
        req(46, "trace.mic_curve", {"trace": 8, "input": 5, "curve": {"mic": "M30 #1234", "label": "0°"}}),
        req(48, "cal.curve_delete", {"curve": {"mic": "M30 #1234", "label": "0°"}}),
        req(49, "spl.log_new", {"meas": 4}),
        req(
            50,
            "cal.spl_electrical",
            {
                "channel": 1,
                "mic": "M30 #1234",
                "connection": "in_line",
                "volts": 0.015,
                "freq": 1000.0,
                "mic_sensitivity": 15.0,
                "loading": {"mic_impedance": 330.0, "input_impedance": 2000.0},
                "uncertainty": None,
                "replace_acoustic": False,
            },
        ),
        req(
            51,
            "spl.history_get",
            {
                "meas": 4,
                "span": {
                    "type": "range",
                    "from": 86400,
                    "to": 97199,
                    "step_s": 30,
                },
            },
        ),
        req(52, "delay.nudge", {"meas": 1, "by": -0.25 / 48000.0}),
        req(
            53,
            "rec.start",
            {
                "request": {
                    "inputs": [0, 1],
                    "name": "soundcheck",
                    "max_duration": 600.0,
                    "max_bytes": None,
                }
            },
        ),
        req(55, "rec.list"),
        req(
            56,
            "stream.replay",
            {"recording": {"type": "name", "name": "soundcheck"}, "pace": "fast"},
        ),
        req(57, "gen.max_level", {"max_level": -40.0, "confirm": -40.0}),
        req(
            58,
            "stream.outputs",
            {"outputs": [{"channel": 0, "label": "Main L"}, {"channel": 1, "label": None}]},
        ),
        req(59, "server.info"),
        req(61, "auth.revoke", {"name": "laptop"}),
        req(
            62,
            "auth.admit_rig",
            {"key": "D:)Q[IlAW!ahhC2ac:9*A}h:p?([4%wOTJ%JR%cs", "rig_id": 0x70757075, "name": "pupu"},
        ),
        req(63, "rig.pair", {"peer": KETUNKOLO_PEER}),
        req(64, "source.state"),
        req(
            65,
            "spl.band_transfer",
            {
                "meas": 4,
                "foh": {
                    "type": "log",
                    "meas": 4,
                    "from": 1789500000000000000,
                    "until": 1789500030000000000,
                },
                "at_place": {
                    "type": "levels",
                    "levels": [50.0, 49.0, 48.0] + [None] * 25,
                },
                "background": None,
                "place": "flat 4 bedroom",
            },
        ),
        req(
            66,
            "spl.band_log_get",
            {
                "meas": 4,
                "from": 1789500000000000000,
                "until": 1789500030000000000,
                "step": 10,
            },
        ),
        req(67, "meas.colour", {"meas": 3, "colour": {"type": "hue", "index": 2}}),
        req(68, "file.new", {"discard": False}),
        req(
            72,
            "file.upload_chunk",
            {"transfer": 3, "offset": 1048576, "data": bytes([0x1F, 0x8B, 0x08, 0x00])},
        ),
        req(
            76,
            "file.download_end",
            {"transfer": 4, "saved_as": "/run/media/foh/STICK/friday show.ac2session"},
        ),
        req(
            78,
            "stream.control_panel",
            {"backend": "asio", "device": "Fireface USB"},
        ),
        req(79, "osc.target", {"base": 38, "addr": "[fe80::1]:9000"}),
        req(
            80,
            "osc.test",
            {"msg": osc_message("/light/red", [{"type": "int", "value": 1}], True)},
        ),
        req(81, "rig.monitor_at_start", {"base": 38, "on": True}),
        req(
            82,
            "artnet.target",
            {"base": 38, "target": {"addr": "2.255.255.255:6454", "universe": 18}},
        ),
        req(83, "artnet.test", {"channels": dmx([(12, 255), (13, 40)])}),
        req(84, "artnet.fade", {"base": 38, "seconds": 2.5}),
        req(86, "cal.line", {"channel": 4, "volts": 1.2277}),
        req(
            116,
            "sacn.target",
            {
                "base": 38,
                "target": {
                    "dest": {"type": "unicast", "addr": "192.168.9.40"},
                    "universe": 17,
                    "priority": 120,
                },
            },
        ),
        req(
            89,
            "levels.set",
            {
                "base": 38,
                "ballistic": "short_term",
                "correlation_window": None,
                "over_threshold": -1.0,
                "correlation_gate": None,
                "loudness_target": -16.0,
            },
        ),
        req(90, "levels.reset", {"channels": [0, 1]}),
        req(92, "plan.list"),
        req(93, "plan.delete", {"name": "Club"}),
        req(
            94,
            "walk.new",
            {
                "name": "Mains",
                "plan": "Hall",
                "kind": "live_transfer",
                "meas": [1, 2],
                "points": [
                    {"label": "P1", "at": [5.0, 12.0, 1.2]},
                    {"label": "P2", "at": [12.5, 15.0, 1.2]},
                ],
            },
        ),
        req(96, "walk.goto", {"walk": 1, "step": 1}),
        req(97, "walk.capture", {"walk": 1}),
        req(98, "walk.skip", {"walk": 1, "point": 1}),
        req(99, "walk.swap", {"walk": 1, "points": [2, 3]}),
        req(100, "walk.redo", {"walk": 1, "point": 0}),
        req(
            102,
            "sim.run",
            {
                "request": {
                    "plan": "Hall",
                    "sources": ["Main L"],
                    "receivers": {
                        "type": "points",
                        "points": [{"label": "P1", "at": [5.0, 12.0, 1.2]}],
                    },
                    "settings": {
                        "image_order": 3,
                        "rays_per_band": 20000,
                        "budget": 10.0,
                        "seed": 0,
                    },
                }
            },
        ),
        req(
            103,
            "sim.fit",
            {
                "request": {
                    "walk": 2,
                    "source": "Main L",
                    "settings": {
                        "image_order": 2,
                        "rays_per_band": 5000,
                        "budget": 2.5,
                        "seed": 7,
                    },
                }
            },
        ),
        req(
            104,
            "sim.map",
            {
                "request": {
                    "plan": "Hall",
                    "sources": ["Main L"],
                    "spacing": 1.0,
                    "band": 1000.0,
                    "window": 0.05,
                    "image_order": 2,
                }
            },
        ),
        req(105, "sim.cancel"),
        req(
            106,
            "server.network",
            {"enabled": True, "bind": {"type": "addr", "addr": "192.168.1.20"}, "port": 47830},
        ),
        req(
            107,
            "dynamics.run",
            {"lease_token": TOKEN, "meas": 12, "name": None, "rests_from": 14},
        ),
        req(108, "dynamics.table", {"trace": 14}),
        req(109, "dynamics.envelope", {"trace": 14, "input": 4, "step": 0}),
        req(110, "rig.unpair", {"rig_id": 0x6B657475}),
        req(111, "auth.revoke_rig", {"rig_id": 0x70757075}),
        req(112, "file.upload_abort", {"transfer": 3}),
        req(113, "file.delete", {"name": "thursday soundcheck"}),
        req(114, "file.rename", {"name": "friday show", "to": "friday show final"}),
        req(
            115,
            "rec.delete",
            {"recording": {"type": "name", "name": "rec-2026-11-25T20-14-03Z"}},
        ),
        req(117, "meas.polarity", {"meas": 4, "polarity": "inverted"}),
        req(118, "meas.coherence_mask", {"meas": 4, "below": 0.5}),
        req(
            119,
            "meas.phase_reference",
            {"meas": 4, "reference": {"type": "trace", "trace": 7}},
        ),
        req(120, "meas.visible", {"meas": 4, "visible": False}),
        req(121, "rig.resume_stream_at_start", {"base": 38, "on": True}),
        req(122, "rig.shared_clock", {"rig_id": 0x6B657475, "shared": True}),
        req(123, "level_steps.run", {"lease_token": TOKEN, "meas": 13, "name": "Run 1"}),
        req(124, "meas.hold_clear", {"meas": 1, "hold": "min_max"}),
        req(
            125,
            "align.overlap",
            {"a": {"type": "meas", "meas": 1}, "b": {"type": "trace", "trace": 7}},
        ),
        req(
            126,
            "spl.band_history_get",
            {
                "meas": 4,
                "windows": [
                    {"band": 63.0, "duration": 3600.0, "weighting": "z"},
                    {"band": 1000.0, "duration": 60.0, "weighting": "a"},
                ],
                "span": {"type": "newest", "seconds": 7200},
            },
        ),
    ]


def data_requests():
    """samples::data_requests(), the messages a client sends on its data DEALER."""
    return [
        {"type": "window", "bytes": 65536},
        {"type": "subscribe", "sub": "d/"},
        {"type": "subscribe", "sub": "d/12/"},
        {"type": "subscribe", "sub": "stream/"},
        {"type": "subscribe", "sub": "evt"},
        {"type": "subscribe", "sub": "tf/1/group_delay"},
        {"type": "subscribe", "sub": "tf/1/phase_turns"},
        {"type": "subscribe", "sub": "tf/1/median_coherence"},
        {"type": "subscribe", "sub": "curve/1/peaks"},
        {"type": "unsubscribe", "sub": "d/3/tf"},
        {"type": "keyframe", "topic": "d/3/tf"},
        {"type": "credit", "bytes": 9000, "events": 3},
    ]


def notices():
    """samples::notices()."""
    return [
        {"type": "resync_required"},
        {"type": "rejoin"},
        {"type": "network_off"},
        {"type": "refused", "reason": {"kind": "too_many_connections", "limit": 8}},
    ]


def events():
    """A subset of samples::events()."""
    return [
        {
            "kind": "server",
            "rev": 98,
            "payload": {
                "status": "listening",
                "ctrl": "tcp://192.168.1.20:47820",
                "port": 47820,
                "fingerprint": "SHA256:3f1c 9a2e 77b0 51d4",
            },
        },
        {"kind": "server", "rev": 99, "payload": {"status": "off", "ctrl": None, "port": None, "fingerprint": None}},
        {"kind": "measurement", "rev": 43, "payload": {"type": "set", "value": measurement()}},
        {"kind": "measurement", "rev": 44, "payload": {"type": "deleted", "value": 3}},
        {"kind": "delay", "rev": 104, "payload": {"type": "set", "value": delay()}},
        {"kind": "delay", "rev": 105, "payload": {"type": "deleted", "value": 3}},
        {"kind": "delay_finding", "rev": 106, "payload": {"type": "set", "value": finding()}},
        {"kind": "delay_finding", "rev": 107, "payload": {"type": "deleted", "value": 3}},
        {"kind": "plan", "rev": 81, "payload": {"type": "deleted", "value": "Club"}},
        {"kind": "walk", "rev": 83, "payload": {"type": "deleted", "value": 2}},
        {"kind": "walk_plan", "rev": 85, "payload": {"type": "deleted", "value": "Club"}},
        {"kind": "trace", "rev": 46, "payload": {"type": "deleted", "value": 8}},
        {
            "kind": "calibration",
            "rev": 49,
            "payload": {
                "type": "deleted",
                "value": {"device": "hw:UMC1820", "channel": 1, "mic": "M30 #1234"},
            },
        },
        {"kind": "inputs", "rev": 50, "payload": INPUTS},
        {
            "kind": "line_calibration",
            "rev": 74,
            "payload": {"type": "deleted", "value": {"device": "hw:UMC1820", "channel": 4}},
        },
        {
            "kind": "outputs",
            "rev": 64,
            "payload": [{"channel": 0, "label": "Main L"}, {"channel": 3, "label": "Sub"}],
        },
        {"kind": "mic", "rev": 58, "payload": {"type": "deleted", "value": "ECM"}},
        {
            "kind": "measurement",
            "rev": 59,
            "payload": {"type": "set", "value": SPL_MEASUREMENT},
        },
        {
            "kind": "measurement",
            "rev": 62,
            "payload": {"type": "set", "value": MATH_MEASUREMENT},
        },
        {"kind": "spl_log", "rev": 52, "payload": {"type": "set", "value": SPL_LOG}},
        {"kind": "timing", "rev": 54, "payload": TIMING_STATUS},
        {
            "kind": "clocks",
            "rev": 91,
            "payload": {
                "system": {"type": "synced", "maxerror_us": 3027},
                "rtc": {"type": "valid"},
                "capture": {
                    "device": "system",
                    "rate": {"type": "measured", "ppm": 6.25, "span": 59.5, "against": "system_clock"},
                },
                "stamp_map": None,
                "stamp_watch": {
                    "spread": {"type": "measured", "spread": 38e-6},
                    "break_bound": 250e-6,
                    "state": {"type": "watching"},
                    "moves": 1,
                    "last_move": {
                        "told_at": 3456000,
                        "kind": {"type": "stayed", "size": -1.333e-3, "approximate": False},
                    },
                },
            },
        },
        {
            "kind": "clocks",
            "rev": 92,
            "payload": {
                "system": {"type": "unsynced", "maxerror_us": 16000000},
                "rtc": {"type": "disagrees", "by_s": -3600},
                "capture": {"device": "system", "rate": {"type": "measuring"}},
                "stamp_map": None,
                "stamp_watch": {
                    "spread": {"type": "not_measured", "taken": 150e-6},
                    "break_bound": 375e-6,
                    "state": {"type": "settling"},
                    "moves": 0,
                    "last_move": None,
                },
            },
        },
        {
            "kind": "clocks",
            "rev": 93,
            "payload": {
                "system": {"type": "not_stated"},
                "rtc": {"type": "not_read"},
                "capture": {"device": "soundcheck.wav", "rate": {"type": "synthetic"}},
                "stamp_map": None,
                "stamp_watch": None,
            },
        },
        {
            "kind": "clocks",
            "rev": 94,
            "payload": {
                "system": {"type": "not_stated"},
                "rtc": {"type": "not_read"},
                "capture": None,
                "stamp_map": None,
                "stamp_watch": None,
            },
        },
        {
            "kind": "clocks",
            "rev": 115,
            "payload": {
                "system": {"type": "synced", "maxerror_us": 3027},
                "rtc": {"type": "valid"},
                "capture": {
                    "device": "system",
                    "rate": {"type": "measured", "ppm": 6.25, "span": 59.5, "against": "system_clock"},
                },
                "stamp_map": None,
                "stamp_watch": {
                    "spread": {"type": "at_ceiling", "held": 500e-6, "scatter": 2.1e-3},
                    "break_bound": 1.25e-3,
                    "state": {"type": "too_often", "unflagged": 3},
                    "moves": 7,
                    "last_move": {"told_at": 172800000, "kind": {"type": "ran_away", "ppm": -38.5}},
                },
            },
        },
        {
            "kind": "sweep",
            "rev": 55,
            "payload": {
                "id": 3,
                "meas": 7,
                "owner": "alice",
                "name": "1083 sweep",
                "reference_input": 1,
                "measurement_inputs": [0],
                "crosstalk_inputs": [2, 32773],
                "outputs": [0, 1],
                "levels": [-50.0, -40.0],
                "sweep": SWEEP,
                "sweep_duration": 4.75,
                "post_roll": 1.0,
                "repeats": 2,
                "gate": None,
                "lf_harmonics": "standard",
                "resolution": "forty_eighth",
                "status": {"type": "done", "traces": [9, 10]},
                "started_at": 1790000000000000000,
                "clocks_lost": [KETUNKOLO_INPUT["rig"]],
            },
        },
        {
            "kind": "measurement",
            "rev": 66,
            "payload": {"type": "set", "value": SWEEP_MEASUREMENT},
        },
        {
            "kind": "recording",
            "rev": 60,
            "payload": {
                "name": "soundcheck",
                "path": "/home/op/.local/share/ac2/recordings/soundcheck.wav",
                "inputs": [0, 1],
                "sample_rate_hz": 48000,
                "stream_epoch": 2,
                "start_sample": 96000,
                "started_at": 1789999100000000000,
                "started_by": "alice",
                "frames": 480000,
                "bytes": 3840116,
                "discontinuities": 1,
                "remote_gaps": {"spans": 2, "frames": 960},
                "max_duration": 10.0,
                "max_bytes": 1073741824,
                "status": {"type": "ended", "reason": {"type": "duration_limit"}},
            },
        },
        {
            "kind": "working",
            "rev": 67,
            "payload": {"origin": None, "dirty": False, "saved_at": None, "recover": None},
        },
        {"kind": "rig", "rev": 68, "payload": RIG},
        {
            "kind": "measurement",
            "rev": 69,
            "payload": {"type": "set", "value": ALIGN_MEASUREMENT},
        },
        {
            "kind": "autosave",
            "rev": 57,
            "payload": {
                "state": {
                    "type": "failed",
                    "reason": "No space left on device (os error 28)",
                },
                "saved_at": 1790000000000000000,
                "log_failures": [
                    {
                        "meas": 4,
                        "log": "bands",
                        "reason": "disk full",
                        "since": 1790000030000000000,
                    }
                ],
                "rig_logs_held": False,
            },
        },
        {
            "kind": "rig",
            "rev": 109,
            "payload": {
                **RIG,
                "artnet_socket": {
                    "type": "not_conforming",
                    "from_port": 40000,
                    "reason": "port_taken",
                    "os_error": "Address already in use (os error 98)",
                },
            },
        },
        {
            "kind": "rig",
            "rev": 110,
            "payload": {
                **RIG,
                "artnet_socket": {
                    "type": "cannot_open",
                    "os_error": "Cannot assign requested address (os error 99)",
                },
            },
        },
        {
            "kind": "rig",
            "rev": 111,
            "payload": {
                **RIG,
                "resume_not_stored": "Read-only file system (os error 30)",
                "monitor_not_stored": "No space left on device (os error 28)",
                "resume_progress": {
                    "type": "waiting",
                    "window_s": 120,
                    "error": "no such device",
                },
            },
        },
        {
            "kind": "rig",
            "rev": 112,
            "payload": {**RIG, "resume_progress": {"type": "idle"}},
        },
        {
            "kind": "autosave",
            "rev": 113,
            "payload": {
                "state": {
                    "type": "off_this_run",
                    "reason": "autosave folder of another format; move it away, restart ac2d",
                },
                "saved_at": None,
                "log_failures": [],
                "rig_logs_held": True,
            },
        },
        {
            "kind": "autosave",
            "rev": 123,
            "payload": {
                "state": {"type": "restoring"},
                "saved_at": None,
                "log_failures": [],
                "rig_logs_held": False,
            },
        },
    ]
