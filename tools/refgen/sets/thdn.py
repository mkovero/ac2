"""THD+N by sine fit (docs/design/thdn-off-bin.md §4): parameters and analytic expectations
for `ac2_core::sine_fit` and `ac2_core::thdn`.

No sample vectors: each case is a sum of tones x(t) = Σ a_k cos(2π f_k t/fs + θ_k) (plus, for
the drift case, a linear frequency change), synthesised in f64 by the Rust tests from the
rows here. The expectations are the model's own figures, computed with mpmath at 50 digits:

- a pure sine leaves nothing: the residual is the fit's arithmetic, bounded by `limit_db`;
- THD+N in the band 20 Hz…20 kHz is Σ_{20 Hz ≤ f_k ≤ 20 kHz, k ≠ fundamental} a_k²/2 over
  a_0²/2, THD the same over the harmonics alone (no noise is in those cases);
- a linear frequency change ρ puts the phase π ρ t² / fs² (t in samples from the block's
  centre) into the block; a fit of frequency and phase removes its constant and linear
  parts, and what is left has the variance of t² over the block, (N²−1)(N²−4)/180 in the
  discrete sum, so the four-parameter residual re the tone is (π ρ / fs²)² of that.

Spacing (§4): every component is ≥ 8 bins from the fundamental, from every other and from a
band edge, so the Hann window of the residual's spectrum leaks < −150 dBc across an edge or
into the fit's columns.
"""

import pathlib
import sys

import mpmath as mp
import numpy as np

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))
import generate as g  # noqa: E402

mp.mp.dps = 50

FS = 96000
N = 65536
BAND = (20, 20000)
BIN = mp.mpf(FS) / N
SPACING_BINS = 8


def db(x) -> float:
    return float(10 * mp.log10(x))


def in_band(f) -> bool:
    return BAND[0] <= f <= BAND[1]


def check_spacing(freqs) -> None:
    """§4's spacing rule over the components and the band edges."""
    edges = list(BAND)
    for i, f in enumerate(freqs):
        for e in edges:
            assert abs(f - e) >= SPACING_BINS * BIN, (f, e)
        for h in freqs[i + 1:]:
            assert abs(f - h) >= SPACING_BINS * BIN, (f, h)


def rows(tones) -> np.ndarray:
    """(frequency Hz, peak amplitude, phase rad) per tone, the fundamental first."""
    return np.array([[float(f), float(a), float(p)] for f, a, p in tones], dtype=np.float64)


def band_ratio(tones) -> mp.mpf:
    a0 = tones[0][1]
    return mp.fsum(a * a / 2 for f, a, _ in tones[1:] if in_band(f)) / (a0 * a0 / 2)


def gen_thdn_fit() -> g.VectorSet:
    vs = g.VectorSet(
        name="thdn_fit",
        description=(
            "THD+N by sine fit: tone sets (frequency, peak amplitude, phase per row, the "
            "fundamental first) and the analytic residual, THD and THD+N in 20 Hz-20 kHz"
        ),
        function="gen_thdn_fit",
        parameters={
            "fs": FS,
            "n": N,
            "band_hz": list(BAND),
            "model": "x[n] = sum a_k cos(2 pi f_k n / fs + theta_k), n = 0..N-1",
            "drift_model": (
                "x[n] = a cos(2 pi (f t / fs + rho t^2 / (2 fs^2)) + theta), "
                "t = n - (N-1)/2"
            ),
        },
        references=[
            "docs/design/thdn-off-bin.md §2.1, §4",
            "IEEE Std 1057-2017 §4.1 (sine fitting)",
        ],
    )

    # 1. Pure sines: off-bin, low, high, on a bin. The arithmetic floor is lower than this.
    pure = {
        "pure_1000": mp.mpf(1000),
        "pure_997": mp.mpf(997),
        "pure_20_5": mp.mpf("20.5"),
        "pure_19999": mp.mpf(19999),
        "pure_on_bin": 683 * BIN,
    }
    for name, f in pure.items():
        vs.add(name, rows([(f, mp.mpf("0.5"), mp.mpf("0.3"))]), unit="Hz, FS, rad",
               description=f"pure sine at {float(f):.6f} Hz")
        vs.scalars[f"{name}_limit_db"] = -190.0 if f > 10000 else -200.0

    # 2. Harmonics, two of them above 20 kHz: they count in neither figure.
    f0 = mp.mpf("6007.3")
    dbc = {2: -70, 3: -85, 4: -60, 5: -90}
    a0 = mp.mpf("0.5")
    tones = [(f0, a0, mp.mpf(0))]
    for k, d in dbc.items():
        tones.append((k * f0, a0 * mp.power(10, mp.mpf(d) / 20), mp.mpf(k) / 7))
    check_spacing([t[0] for t in tones])
    vs.add("harmonics", rows(tones), unit="Hz, FS, rad",
           description="6007.3 Hz with H2..H5 at -70, -85, -60, -90 dBc; H4, H5 above 20 kHz")
    vs.scalars["harmonics_thd_db"] = db(band_ratio(tones))
    vs.scalars["harmonics_thdn_db"] = db(band_ratio(tones))

    # 3. Deterministic noise: incommensurate tones across and outside the band.
    golden = (1 + mp.sqrt(5)) / 2
    tones = [(mp.mpf(1000), a0, mp.mpf("0.1"))]
    f = mp.mpf("7.5")
    k = 0
    while f < 44000:
        near = [t[0] for t in tones] + list(BAND)
        if all(abs(f - h) >= SPACING_BINS * BIN for h in near):
            level = -70 - 20 * mp.frac(k * golden)
            tones.append((f, a0 * mp.power(10, level / 20), mp.frac(k * mp.sqrt(2)) * 2 * mp.pi))
            k += 1
        f = f * mp.mpf("1.37") + mp.sqrt(3)
    check_spacing([t[0] for t in tones])
    vs.add("noise_tones", rows(tones), unit="Hz, FS, rad",
           description="1000 Hz with incommensurate tones from 7.5 Hz to 44 kHz at -70..-90 dBc")
    vs.scalars["noise_tones_thdn_db"] = db(band_ratio(tones))

    # 6. Drift: 1 ppm/s at 1 kHz.
    rho = mp.mpf("1e-3")
    nn = mp.mpf(N)
    var_t2 = (nn * nn - 1) * (nn * nn - 4) / 180
    rms = mp.pi * rho / mp.mpf(FS) ** 2 * mp.sqrt(var_t2)
    vs.add("drift", rows([(mp.mpf(1000), a0, mp.mpf("0.7"))]), unit="Hz, FS, rad",
           description="1000 Hz changing at rho Hz/s (scalar drift_rho)")
    vs.scalars["drift_rho"] = float(rho)
    vs.scalars["drift_four_parameter_db"] = db(rms * rms)
    vs.scalars["drift_five_parameter_limit_db"] = -200.0
    return vs


GENERATORS = [gen_thdn_fit]
