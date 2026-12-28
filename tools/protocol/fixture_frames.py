"""Fixture frames and the shared values they use (mirror `crates/ac2-proto/src/samples`)."""

from __future__ import annotations

import math

import ac2proto as p


NAN = float("nan")
INF = float("inf")
# A remote input's stream channel is this plus its slot.
REMOTE_BASE = 0x8000


# --------------------------------------------------------------------------------------
# Shared values (mirror samples.rs)

LOG_GRID = {"type": "log", "ppo": 48, "k_min": -240, "k_max": 239}
BAND_GRID = {
    "type": "iec_bands",
    "fraction": "third",
    "centres": [19.952623149688797, 1000.0, 20000.0],
}
LIN_GRID = {"type": "linear", "fs": 48000.0, "n": 65536}
LOG_BINS_GRID = {"type": "log_bins", "fs": 48000.0, "n": 65536, "ppo": 96}

WEAK_REFERENCE = 1 << 3
THINNED, OUT_OF_BAND, INSUFFICIENT_RESOLUTION = 1 << 0, 1 << 1, 1 << 7
CLIP, HELD = 1 << 0, 1 << 1
LIMIT, JUDGED, NEAR, OVER, CANNOT_RECOVER, INCOMPLETE, ON_COURSE = (1 << i for i in range(7))


def stamp(grid, protection=WEAK_REFERENCE):
    return {
        "seq": 1234,
        "audio_sample": 48000 * 3600,
        "stream_epoch": 2,
        "daemon_incarnation": 0x5EED5EED5EED5EED,
        "config_rev": 40,
        "config_applied_at": 48000 * 3500,
        "capture_wall_ns": 1790000000123456789,
        "grid_id": None if grid is None else p.grid_id(grid),
        "protection": protection,
    }


# The programme meters' levels and loudness: 16-bit hundredths, as the curves.
LEVELS_I16 = ("peak", "rms", "ppm", "true_peak", "max", "lufs_m", "lufs_s", "lufs_m_max",
              "lufs_s_max", "lufs_i", "lra", "tp_max")


def arr(name, unit, elem=None):
    """The element encoding is fixed per array (docs/protocol.md §5.3)."""
    if elem is None:
        elem = {"mag": "i16", "phase": "i16", "level": "i16", "hold_hi": "i16", "hold_lo": "i16",
                "ir_etc": "i16", "coh": "u16", "ir_linear": "bfp16",
                "gonio_x": "i8", "gonio_y": "i8", "phase_turns": "i8", "overs": "u32", "pair_quiet": "u32"}.get(name, "f32")
        if name.startswith("align_") or name in LEVELS_I16:
            elem = "i16"
        if name in ("range_lo", "range_hi"):
            elem = "i16_mag_offset"
        if name == "range_coh":
            elem = "u8"
    return {"name": name, "unit": unit, "elem": elem}


TIMING_STATUS = {
    "epoch": 3,
    "state": {"type": "locked", "offset": 312},
    "last_lock": {"epoch": 3, "offset": 312, "at_sample": 96000, "at": 1790000000000000000},
    "drift": {"ppm": 0.4, "span": 30.0, "warning": False, "at": 1790000000500000000},
    "internal_reference": True,
}


def frame(topic, kind, grid, meta, arrays, protection=WEAK_REFERENCE):
    """arrays: list of (desc, values). Values are rounded to what the wire carries."""
    n = len(arrays[0][1]) if arrays else 0
    header = {"v": p.PROTO_VERSION, "kind": kind}
    header.update(stamp(grid, protection))
    header["n"] = n
    header["arrays"] = [{**d, "len": len(vals)} for d, vals in arrays]
    header["meta"] = {kind: meta}
    values = {
        d["name"]: [p.wire_value(d, v, vals) for v in vals] for d, vals in arrays
    }
    return {"topic": topic, "header": header, "arrays": values}


BIN_LAYOUT = {
    "stages": [
        {"first_bin": 88, "bins": 1756, "bin_hz": 11.71875},
        {"first_bin": 88, "bins": 189, "bin_hz": 2.9296875},
        {"first_bin": 1, "bins": 207, "bin_hz": 0.9765625},
    ],
    "blends": [{"lo_hz": 812.5, "hi_hz": 1023.75}, {"lo_hz": 203.125, "hi_hz": 256.0}],
}


def bins_frame():
    """Sixteen bins of stage 1; bins 3 and 9 without a reference (samples::bins_frame)."""
    n = 16

    def val(i, v):
        return NAN if i in (3, 9) else v

    return frame(
        "bins/1/1",
        "bins",
        None,
        {
            "stage": 1,
            "factor": 4,
            "sample_rate_hz": 12000.0,
            "bin_hz": 2.9296875,
            "first_bin": 88,
            "hop": 4096,
            "delay": 0.0125,
            "nudged": 0.0,
            "mic_curve": True,
            "mic_range": {"lo_hz": 20.0, "hi_hz": 20000.0},
            "blocks": 12,
            "eff_avg": 9.5,
        },
        [
            (arr("mag", "db"), [val(i, (25 * i - 300) / 100.0) for i in range(n)]),
            (arr("phase", "deg"), [val(i, float(i * 23 % 360) - 180.0) for i in range(n)]),
            (arr("coh", "coherence"), [val(i, (9000 + 61 * i) / 10000.0) for i in range(n)]),
        ],
    )


def tf_frame():
    n = 480

    def val(i, v):
        return v if 4 <= i < 470 else NAN

    return frame(
        "d/1/tf",
        "tf",
        LOG_GRID,
        {
            "delay": 0.0125,
            "nudged": 0.0,
            "smoothing": {"fraction": "sixth", "mode": "magnitude"},
            "mic_curve": True,
            "mic_range": {"lo_hz": 20.0, "hi_hz": 20000.0},
            "math": {
                "operands": [
                    {"operand": {"type": "meas", "meas": 2}, "status": {"type": "included"}},
                    {"operand": {"type": "trace", "trace": 7}, "status": {"type": "included"}},
                    {
                        "operand": {"type": "meas", "meas": 4},
                        "status": {"type": "refused", "protection": 2},
                    },
                    {"operand": {"type": "meas", "meas": 5}, "status": {"type": "stopped"}},
                ],
                "quantity": "operands",
                "phase": "shared_time_base",
                "align": {
                    "outcome": {
                        "type": "fit",
                        "fit": {
                            "best": {
                                "delay": 0.00421,
                                "delayed": "b",
                                "inverted": False,
                                "residual_deg": 12.5,
                                "score": 0.97,
                            },
                            "other_polarity": {
                                "delay": 0.0098,
                                "delayed": "b",
                                "inverted": True,
                                "residual_deg": 41.0,
                                "score": 0.61,
                            },
                            "runner_up": None,
                            "before": {"mean_db": -7.9, "worst_db": -21.0},
                            "after": {"mean_db": -0.3, "worst_db": -1.25},
                            "columns": 48,
                        },
                    }
                },
                "range": {"type": "percentiles", "positions": 8},
            },
            "unresolved": [
                {"lo_hz": 31.25, "hi_hz": 135.5, "bin_hz": 0.9765625},
                {"lo_hz": 1625.0, "hi_hz": 3250.0, "bin_hz": 23.4375},
            ],
            "bins": BIN_LAYOUT,
            "settling": {"lo_hz": 7.8125, "hi_hz": 68.0},
            "stale": [
                {"lo_hz": 31.25, "hi_hz": 500.0,
                 "age": {"type": "since", "newest": 1_789_999_988_000_000_000}},
                {"lo_hz": 500.0, "hi_hz": 1000.0, "age": {"type": "at_capture", "age": 12.5}},
            ],
            "filled": 0.625,
            "coherence": {"median": 0.8125},
            "peaks": {"max": [[1002.5, 2], [125.25, 1]], "min": [[500.0, 0]], "comb": 996.75},
        },
        [
            (arr("mag", "db"), [val(i, (3 * i - 600) / 100.0) for i in range(n)]),
            (arr("phase", "deg"), [val(i, ((i * 15) % 720) * 0.5 - 180.0) for i in range(n)]),
            (arr("coh", "coherence"), [val(i, (i % 41) * 250 / 10000.0) for i in range(n)]),
            (
                arr("validity", "bitmask", "u32"),
                [THINNED if i < 4 else OUT_OF_BAND if i >= 470 else 0 for i in range(n)],
            ),
            (arr("align_phase_before", "deg"), [val(i, float((i * 7) % 360) - 180.0) for i in range(n)]),
            (arr("align_phase_after", "deg"), [val(i, float(i % 21) - 10.0) for i in range(n)]),
            (arr("align_sum_before", "db"), [val(i, -float(i % 60) / 2.0) for i in range(n)]),
            (arr("align_sum_after", "db"), [val(i, -float(i % 5) / 4.0) for i in range(n)]),
            (arr("range_lo", "db"), [val(i, (3 * i - 900) / 100.0) for i in range(n)]),
            (arr("range_hi", "db"), [val(i, (3 * i - 300) / 100.0) for i in range(n)]),
            (arr("range_coh", "coherence"), [val(i, (i % 37) * 250 / 10000.0) for i in range(n)]),
            (arr("group_delay", "seconds"), [val(i, (i % 50 - 10) / 1024.0) for i in range(n)]),
            # One turn down every 40 columns, one up at 200, each as the step from the last.
            (arr("phase_turns", "turns"), [int(i == 200) - int(i > 0 and i % 40 == 0) for i in range(n)]),
        ],
    )


CAL_AT = 1_789_000_000_000_000_000

def mic(name, curve):
    return {"type": "mic", "mic": name, "curve": curve}


INPUTS = {
    "inputs": [
        {"channel": 1, "kind": mic("M30 #1234", {"type": "curve", "label": "0°"}), "pair": None},
        {"channel": 2, "kind": mic(None, {"type": "not_chosen"}), "pair": None},
        {"channel": 3, "kind": mic("ECM", {"type": "off"}), "pair": None},
        {"channel": 4, "kind": {"type": "line"}, "pair": "left"},
        {"channel": 5, "kind": {"type": "line"}, "pair": "right"},
        {"channel": 6, "kind": {"type": "digital"}, "pair": None},
    ],
    "pairs": [{"left": 4, "right": 5, "name": "Main"}],
}

PREVIEW_INPUTS = [
    {"channel": 0, "kind": {"type": "line"}},
    {"channel": 1, "kind": {"type": "line"}},
]
PREVIEW_PAIRS = [{"left": 0, "right": 1, "name": None}]
PAIR_SOURCE = {"source": {"type": "pair", "left": 0, "right": 1}, "since": 1_789_999_955_000_000_000}
PAIR_01 = {"left": 0, "right": 1}
# Per source: momentary, short-term, their maxima, integrated, range, max true peak, duration.
PAIR_LOUDNESS = [-23.25, -22.75, -18.5, -20.125, -23.0, 6.25, -1.25, 45.0]
SILENT_LOUDNESS = [-INF, -INF, -INF, -INF, NAN, NAN, -INF, 0.0]


def levels_arrays(ballistic_unit, peak, rms, clip, ppm, true_peak, mx, overs, corr, quiet, loudness):
    """A levels frame's arrays: per input, per pair (`corr`, `quiet`), per source."""
    names = [("lufs_m", "lufs"), ("lufs_s", "lufs"), ("lufs_m_max", "lufs"), ("lufs_s_max", "lufs"),
             ("lufs_i", "lufs"), ("lra", "lu"), ("tp_max", "dbtp"), ("loud_s", "seconds")]
    return [
        (arr("peak", "dbfs"), peak),
        (arr("rms", "dbfs"), rms),
        (arr("clip", "bitmask", "u32"), clip),
        (arr("ppm", ballistic_unit), ppm),
        (arr("true_peak", "dbtp"), true_peak),
        (arr("max", ballistic_unit), mx),
        (arr("overs", "count"), overs),
        (arr("pair_corr", "correlation"), corr),
        (arr("pair_quiet", "side"), quiet),
    ] + [(arr(name, unit), [src[i] for src in loudness]) for i, (name, unit) in enumerate(names)]


def gonio_points():
    """A mono 1 kHz tone: every point on the vertical axis (samples::frames::gonio_frame)."""
    n = 256
    return [[0, round(127.0 * math.sin(i * 2.0 * math.pi * 7.0 / n))] for i in range(n)]


def gonio_frame(topic, kind):
    pts = gonio_points()
    return frame(
        topic,
        kind,
        None,
        {"pairs": [{"left": 0, "right": 1, "gain_dbfs": -6.0}]},
        [
            (arr("gonio_x", "gonio_unit"), [q[0] for q in pts]),
            (arr("gonio_y", "gonio_unit"), [q[1] for q in pts]),
        ],
        protection=0,
    )


def frames():
    return {
        "tf": tf_frame(),
        "bins": bins_frame(),
        "hold": frame(
            "hold/5/min_max",
            "hold",
            LOG_BINS_GRID,
            {
                "hold": "min_max",
                "reading": {
                    "scale": "dbfs",
                    "level": "density",
                    "cal": {"type": "uncalibrated"},
                    "mic_curve": False,
                },
                "blank_below": None,
            },
            [
                (arr("hold_hi", "dbfs_per_hz"), [NAN if i == 5 else -20.0 - i * 0.25 for i in range(8)]),
                (arr("hold_lo", "dbfs_per_hz"), [NAN if i == 5 else -90.0 - i * 0.25 for i in range(8)]),
            ],
        ),
        "ir": frame(
            "d/1/ir",
            "ir",
            None,
            {"sample_rate_hz": 48000.0, "t0": -0.005, "dt": 1.0 / 12000.0, "inserted_delay": 0.0125,
             "peak": {"amplitude": 1.0, "etc": 0.0},
             "stale": {"type": "since", "newest": 1_789_999_988_000_000_000}},
            [
                (
                    arr("ir_linear", "full_scale"),
                    [0.0, 0.5, -1.0, 0.3, 1.0e-3, -0.0],
                ),
                (arr("ir_etc", "db"), [-60.0, -6.0, 0.0, -12.0, -200.0, -200.0]),
            ],
        ),
        "rta": frame(
            "d/3/rta",
            "rta",
            BAND_GRID,
            {
                "fraction": "third",
                "weighting": "z",
                "scale": "db_spl",
                "cal": {
                    "type": "verified",
                    "calibrated_at": CAL_AT,
                    "basis": {"type": "acoustic", "calibrator_level": 94.0},
                },
                "mic_curve": True,
                "mic_range": {"lo_hz": 20.0, "hi_hz": 20000.0},
                "math": None,
                "centre": {"age": 0.0085, "cycles": 3.125, "hop": 0.0170625},
                "peaks": {"max": [[1002.5, 2], [125.25, 1]], "min": [[500.0, 0]], "comb": None},
            },
            [
                (arr("level", "db_spl"), [NAN, 74.5, 61.25]),
                (arr("validity", "bitmask", "u32"), [INSUFFICIENT_RESOLUTION, 0, 0]),
            ],
        ),
        "spec": frame(
            "d/5/spec",
            "spec",
            LOG_BINS_GRID,
            {
                "window": "hann",
                "scale": "dbfs",
                "level": "density",
                "cal": {"type": "uncalibrated"},
                "mic_curve": False,
                "mic_range": None,
                "smoothing": "sixth",
                "math": {
                    "operands": [
                        {"operand": {"type": "meas", "meas": 3}, "status": {"type": "included"}},
                        {"operand": {"type": "trace", "trace": 8}, "status": {"type": "mismatch"}},
                    ],
                    "quantity": "level_difference",
                    "phase": "no_phase",
                    "align": None,
                    "range": None,
                },
                "bands": {
                    "bands": [
                        {
                            "window": 0.6826666666666666,
                            "hop": 0.08533333333333333,
                            "sole": 202.875,
                            "age": 0.0,
                        },
                        {
                            "window": 0.021333333333333333,
                            "hop": 0.010666666666666666,
                            "sole": 6492.0,
                            "age": None,
                        },
                    ],
                    "unresolved": {
                        "resolution": "forty_eighth",
                        "ranges": [{"lo_hz": 7.8125, "hi_hz": 101.5}],
                    },
                },
                "centres": [{"at": 202.875, "age": 0.3413333333333333, "hop": 0.0853125}],
                "harmonics": {
                    "f0": 1000.0,
                    "on_bin": False,
                    "band": {"lo_hz": 20.0, "hi_hz": 20000.0},
                    "reading": {
                        "type": "read",
                        "fundamental": -12.5,
                        "harmonics": [
                            {"order": 2, "level": -80.25, "floor": -112.0, "resolved": True, "below": None},
                            {"order": 3, "level": -110.5, "floor": -110.5, "resolved": False, "below": -110.5},
                        ],
                        "thd": -80.25,
                        "thd_bound": -80.0,
                    },
                    "thd_n": {
                        "type": "read",
                        "ratio": -74.5,
                        "f_fit": 1000.25,
                        "f_fit_sigma": 0.5e-6,
                        "close_in": 0.125,
                        "below": None,
                    },
                    "lobe_kept": True,
                    "louder": [{"order": 2, "at": {"lo_hz": 1998.0, "hi_hz": 1998.75}}],
                },
                "no_tone": "several_tones",
                "noise": {
                    "band": {"lo_hz": 20.0, "hi_hz": 20000.0},
                    "reading": {"type": "read", "level": -98.25},
                },
                "peaks": None,
            },
            [
                (arr("level", "dbfs_per_hz"), [-120.0, -20.0, INF, NAN]),
            ],
        ),
        "spl": frame(
            "d/4/spl",
            "spl",
            None,
            {
                "scale": "db_spl",
                "weighting": "a",
                "time_weighting": "fast",
                "peak_weighting": "c",
                "level": 94.1,
                "lmax": 101.3,
                "lmin": 40.2,
                "leq": 92.0,
                "lpeak": 112.7,
                "duration": 60.0,
                "cal": {
                    "type": "verified",
                    "calibrated_at": CAL_AT,
                    "basis": {"type": "acoustic", "calibrator_level": 114.0},
                },
                "mic_curve": True,
                "position": {"level": 2.5, "peak": 1.5},
            },
            [],
        ),
        "leq": frame(
            "d/4/leq",
            "leq",
            None,
            {
                "scale": "db_spl",
                "cal": {
                    "type": "verified",
                    "calibrated_at": CAL_AT,
                    "basis": {
                        "type": "electrical",
                        "connection": "injected",
                        "mic_sensitivity": 15.0,
                        "data_sheet": False,
                        "loading": {"mic_impedance": 330.0, "input_impedance": 2000.0},
                        "uncertainty": 1.0,
                    },
                },
                "mic_curve": False,
                "horizon": 60.0,
                "logged": 1800,
                "run": {
                    "started_at": 1_790_000_000_000_000_000,
                    "until": 1_790_001_810_000_000_000,
                    "measured": 1790.0,
                    "gaps": 20.0,
                    "trimmed": False,
                    "laeq": 97.8,
                    "lceq": 110.25,
                    "lzeq": 112.5,
                },
                "lcpeak": {"level": 133.5, "judgement": "near"},
                "lafmax": None,
                "position": {"level": 2.5, "peak": 1.5},
            },
            [
                (arr("leq", "db_spl"), [96.5, 99.25, 101.5]),
                (arr("elapsed", "seconds"), [60.0, 1800.0, 600.0]),
                (arr("measured", "seconds"), [60.0, 1790.0, 600.0]),
                (arr("allowed", "db_spl"), [NAN, NAN, 99.5]),
                (arr("recover", "seconds"), [NAN, 412.0, NAN]),
                (arr("least", "db_spl"), [96.5, 99.25, 93.75]),
                (arr("over_in", "seconds"), [NAN, NAN, 1948.5]),
                (
                    arr("leq_flags", "bitmask", "u32"),
                    [
                        0,
                        LIMIT | JUDGED | OVER | CANNOT_RECOVER | INCOMPLETE,
                        LIMIT | JUDGED | NEAR | ON_COURSE,
                    ],
                ),
            ],
        ),
        "band_leq": frame(
            "d/4/band_leq",
            "band_leq",
            None,
            {
                "scale": "db_spl",
                "cal": {
                    "type": "verified",
                    "calibrated_at": CAL_AT,
                    "basis": {
                        "type": "electrical",
                        "connection": "injected",
                        "mic_sensitivity": 15.0,
                        "data_sheet": False,
                        "loading": {"mic_impedance": 330.0, "input_impedance": 2000.0},
                        "uncertainty": 1.0,
                    },
                },
                "mic_curve": True,
                "horizon": 60.0,
                "correction": 5.0,
                "limits_from": "transferred",
                "windows": [
                    {
                        "band": 50.0,
                        "duration": 3600.0,
                        "weighting": "z",
                        "elapsed": 1800.0,
                        "measured": 1790.0,
                        "period": "night",
                        "period_after_horizon": "night",
                        "severity": 0,
                    },
                    {
                        "band": 63.0,
                        "duration": 3600.0,
                        "weighting": "z",
                        "elapsed": 1800.0,
                        "measured": 1790.0,
                        "period": None,
                        "period_after_horizon": None,
                        "severity": 1,
                    },
                    {
                        "band": 1000.0,
                        "duration": 900.0,
                        "weighting": "a",
                        "elapsed": 900.0,
                        "measured": 900.0,
                        "period": "night",
                        "period_after_horizon": "day",
                        "severity": None,
                    },
                ],
                "predicted": {
                    "duration": 3600.0,
                    "estimate": 23.5,
                    "at_most": 27.25,
                    "limit": 25.0,
                    "judgement": "near",
                },
            },
            [
                (arr("leq", "db_spl"), [58.0, 62.5, 40.0]),
                (arr("limit", "db_spl"), [60.0, 58.0, 46.5]),
                (arr("allowed", "db_spl"), [59.5, NAN, 49.0]),
                (arr("recover", "seconds"), [NAN, 412.0, NAN]),
                (
                    arr("leq_flags", "bitmask", "u32"),
                    [
                        LIMIT | JUDGED | NEAR | ON_COURSE,
                        LIMIT | JUDGED | OVER | CANNOT_RECOVER,
                        LIMIT | JUDGED,
                    ],
                ),
            ],
        ),
        "levels": frame(
            "d/1/levels",
            "levels",
            None,
            {"channels": [0, 1]},
            [
                (arr("peak", "dbfs"), [-0.1, -18.0]),
                (arr("rms", "dbfs"), [-12.0, -30.5]),
                (arr("clip", "bitmask", "u32"), [CLIP | HELD, 0]),
            ],
        ),
        "stream_levels": frame(
            "stream/levels",
            "stream_levels",
            None,
            {
                "channels": [0, 1, 2, REMOTE_BASE, REMOTE_BASE + 1],
                "ballistic": "type1",
                "pairs": [PAIR_01],
                "sources": [PAIR_SOURCE, {"source": {"type": "input", "channel": 2},
                                          "since": 1_790_000_000_000_000_000}],
                "remote": [
                    {"channel": REMOTE_BASE, "state": {"type": "live", "reads": "vu",
                                                       "face": {"type": "dbu", "full_scale": 18.0}}},
                    {"channel": REMOTE_BASE + 1, "state": {"type": "absent", "reason": "no_stream"}},
                ],
            },
            levels_arrays("dbfs", [-6.0, -0.0625, -INF, -9.0, NAN], [-18.5, -3.25, -INF, -21.0, NAN],
                          [0, HELD, 0, 0, 0], [-7.5, -1.25, -INF, -8.5, NAN],
                          [-5.75, 0.5, -INF, -8.5, NAN], [-2.0, 0.25, -INF, 0.75, NAN],
                          [0, 3, 0, 2, 0], [0.875], [0], [PAIR_LOUDNESS, SILENT_LOUDNESS]),
            protection=0,
        ),
        "source_levels": frame(
            "source/levels",
            "source_levels",
            None,
            {
                "channels": [0, 1],
                "ballistic": "type1",
                "pairs": [PAIR_01],
                "sources": [PAIR_SOURCE],
                "reads": ["type1", "true_peak"],
                "faces": [{"type": "dbfs"}, {"type": "db_spl", "full_scale": 127.5}],
                "sample_rate_hz": 96_000,
                "mark": {
                    "sample": 4_800_256,
                    "system_ns": 1_790_000_000_123_456_789,
                    "breaks": 1,
                    "moves": 1,
                },
            },
            levels_arrays("dbfs", [-6.0, -0.0625], [-18.5, -3.25], [0, HELD], [-7.5, -1.25],
                          [-5.75, 0.5], [-2.0, 0.25], [0, 3], [0.875], [0], [PAIR_LOUDNESS]),
            protection=0,
        ),
        "stream_gonio": gonio_frame("stream/gonio", "stream_gonio"),
        "preview_gonio": gonio_frame("preview/gonio", "preview_gonio"),
        "preview_levels": frame(
            "stream/preview",
            "preview_levels",
            None,
            {
                "backend": "jack",
                "device": "jack",
                "channels": [0, 1],
                "inputs": PREVIEW_INPUTS,
                "pairs": PREVIEW_PAIRS,
                "ballistic": "true_peak",
                "sources": [PAIR_SOURCE],
            },
            levels_arrays("dbtp", [-12.0, -40.5], [-20.0, -52.25], [0, CLIP], [-11.75, -40.25],
                          [-11.75, -40.25], [-3.0, -38.0], [1, 0], [NAN], [3], [PAIR_LOUDNESS]),
            protection=0,
        ),
        "timing": frame(
            "timing",
            "timing",
            None,
            {
                "status": TIMING_STATUS,
                "window": {
                    "capture_start": 96000,
                    "offset": 312,
                    "psr": 24.0,
                    "loopback": -20.5,
                    "stimulus": -20.0,
                },
            },
            [],
        ),
        "ka": frame(
            "ka",
            "ka",
            None,
            {
                "rev": 40,
                "daemon_wall_ns": 1790000000123456789,
                "timing": {"type": "locked", "offset": 312},
                "generator": {"armed": True, "firing": True},
                "health": {
                    "host": "pupu",
                    "cpu": 0.25,
                    "memory": 142_000_128,
                    "audio": {
                        "load": 0.125,
                        "peak": 0.5,
                        "xruns": 3,
                        "fanout": {"load": 0.25, "peak": 0.625},
                        "jobs": {"load": 0.375, "peak": None},
                        "queue": 0.0625,
                        "busiest": {"owner": "job", "share": 0.375},
                        "lost_blocks": 12,
                        "dropped_blocks": 5,
                        "late_handoffs": 2,
                        "discontinuities": 4,
                        "last_discontinuity": 1_790_000_000_000_000_000,
                    },
                },
            },
            [],
            protection=0,
        ),
    }
