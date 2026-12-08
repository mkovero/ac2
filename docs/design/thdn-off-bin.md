# THD+N of a sine at any frequency (off-bin, unlocked, cross-clock)

Status: design, not built. Answers the field observation of 2026-12-08: a 1 kHz sine from
`ac2 gen sine --freq 1khz` on a 65 536-point spectrum at 96 kHz (bin 682.67) reads
`THD+N < −31.2 dB · window leakage (sine between bins)` on the harmonics plate, while H2, H3
and THD read fine. With `--lock <meas>` (sine moved to 1000.49 Hz, a bin centre) THD+N is
valid. Operator decision: build a THD+N that reads any steady sine, **and** keep the bin
lock as an option.

## 1. Why the current reading stops at −31 dB

`ac2_core::harmonics::read_harmonics` reads everything from the averaged power spectrum:

- fundamental = main-lobe sum / `captured` (the window's energy fraction inside ±K bins);
- `thd_n` = Σ of every bin outside the lobes of DC and the fundamental, re the fundamental;
- `leakage` = 1 − `captured`: the part of the fundamental's own power the window spreads
  outside its lobe. It is part of `thd_n`, so `thd_n` can never read below it.

On a bin every other bin sits in a null of the window transform and `leakage` is exactly 0.
Between bins it is not: Hann's sidelobes start at −31.5 dB and fall only 18 dB/octave, so
at 0.33 bin off-centre the energy outside ±2 bins is ≈ −31 dB of the tone. Summed over the
whole spectrum that skirt *is* the THD+N figure. BH4 (−92 dB sidelobes, ±4 bins) moves the
limit to roughly −85…−90 dB; the flat-top (HFT95, −95 dB) similarly; rectangular is
refused outright (`Unreadable::RectangularOffBin`). No window that also serves as the
display window reaches a modern converter's −110…−120 dB, and the spectrum's power average
has thrown away the phase needed to separate the tone from its own skirt.

H2/H3 survive because the skirt has fallen by another 60 dB or more 682 bins away, and each
harmonic's floor is measured locally beside its lobe.

## 2. Candidate methods

Notation: block x[n], n = 0…N−1, fs = 96 kHz, N = 65 536 (T = 0.683 s), frame hop N/8
(≈ 11.7 frames/s, `SpecAveraging` doc in `ac2-proto/src/model/dsp.rs`).

### (a) Least-squares sine fit and subtraction (IEEE 1057 3-/4-parameter)

Model x[n] ≈ A·cos(ω n′) + B·sin(ω n′) + C, with n′ = n − (N−1)/2.

- **3-parameter** (ω known): linear least squares in A, B, C. Exact only if ω is right. A
  frequency error δf leaves a linearly growing phase error whose part the fit cannot absorb
  has variance (2π δf T)²/12 of the tone, so the residual floor is
  `10·lg((2π δf T)²/12)` dBc. For −140 dBc at T = 0.683 s that needs |δf| ≤ 8·10⁻⁸ Hz.
  On a shared clock the generator's f64 phase accumulator meets that (its step error is
  ~10⁻¹⁶ relative); across clocks it does not: 10 ppm at 1 kHz (0.01 Hz) leaves −38 dBc.
- **4-parameter**: ω is a fourth unknown, solved by Gauss–Newton with the extra column
  ∂x/∂ω = n′·(−A sin ω n′ + B cos ω n′). Starting from an ω within a fraction of a bin it
  converges quadratically; 2–4 iterations from the nominal frequency, 1–2 when warm-started
  from the previous frame's ω. The fitted ω is then accurate to the Cramér–Rao bound, whose
  phase error contributes a residual of order (noise power)/N per bin — far under the noise
  it comes from, so the estimate never sets the floor.
- Centring the time index (n′) makes the ω column orthogonal to the phase columns to first
  order: the 4×4 normal equations stay well conditioned (solve by Cholesky on f64, or QR).
- Phase is computed as `2π·frac(f/fs · n′)` style argument reduction so that ω n′ (up to
  ~4·10³ rad) loses no more than ~10⁻¹² rad: residual from synthesis/arithmetic ≈ −240 dBc
  in f64. Sums are pairwise (or Neumaier) so 65 536 terms do not cost bits.
- **Residual** r[n] = x[n] − fit[n] holds everything that is not the fundamental or DC:
  harmonics, noise, hum, intermodulation, phase noise. Its mean square over the fundamental's
  A²+B² over 2 is THD+N (full band).
- **Harmonics in the block**: k·f0 is not orthogonal to f0 over a non-integer number of
  cycles, but the projection is ~1/(2π·cycles) ≈ 2·10⁻⁴ of the harmonic's amplitude: an H2 at
  −60 dBc moves the fitted fundamental by −134 dBc and leaves the residual's power unchanged to
  0.0001 dB. A multi-harmonic fit (fundamental + H2…H10 jointly) removes even that; it is not
  needed for THD+N.
- **Cost** per frame: one Gauss–Newton pass is ~N·(a sin/cos pair + 10 MACs). With a rotation
  recurrence re-seeded every 1024 samples (bounded drift, no libm in the loop) that is
  ≈ 0.1–0.3 ms per iteration on x86, so ≲ 1 ms per frame, ≈ 1 % of a core at 11.7 frames/s;
  pupu-class ARM ~8× that. A frame may also be fitted every k-th hop if a host needs it.

### (b) High-dynamic-range window with a notch band

Compute a second spectrum of the same block with a deep window and sum every bin outside a
notch of ±M bins around f0:

- BH4 (±4 bins, −92 dB): floor ≈ −85…−90 dBc. Not enough.
- 7-term Blackman–Harris / Albrecht (±7 bins, ≈ −180 dB sidelobes, falling 6 dB/oct): floor
  set by the window's own coefficient accuracy and by the notch width; ≈ −160 dBc in f64.
- No frequency estimate needed beyond ±1 bin; robust to slow drift within the block.
- But: it removes ±7 bins (±10 Hz at 1.46 Hz bins) — close-in phase noise and any
  distortion product there are not counted; the noise in the notch must be interpolated
  back in; it costs a full extra FFT per frame and an extra window per FFT length; and
  frequency drift within the block or FM widens the tone beyond the notch with no signal
  that this happened.

### (c) Time-domain notch filter (the analogue analyser's method)

A tuned IIR notch (AES17 style) must track f0 across clocks, has a settling time, trades
depth against Q, and its depth (≈ −120 dB at best in f64 with practical Q) and its ±Q
bandwidth are the same limits as (b) with worse behaviour on retunes. Rejected.

### (d) Fit, subtract, then the residual's own spectrum (recommended)

(a) followed by an FFT of the residual with an internal Hann window. The residual has no
dominant tone left (≤ −140 dBc), so its window leakage is irrelevant and Parseval gives its
power per bin with the existing N·S₂ scaling. This adds what (a) alone lacks:

- **Band limit**: sum the residual's bins over [20 Hz, min(20 kHz, fs/2)] (AES17's
  standard THD+N band) or to Nyquist; the band is a slice, not a filter design.
- **Mic curve**: the job's per-bin gain (as today for `thd_n`) applies to the residual's
  bins and the curve's value at f0 to the fundamental, so an acoustic THD+N reads what the
  displayed curve shows.
- **Averaging**: per frame the fundamental power and the residual's per-bin power are
  averaged with the measurement's own `Averaging` (Off / FIFO / exponential, same length or
  time constant); THD+N = Σ_band ⟨R_k⟩ / ⟨P_f⟩. The fit needs no averaging: each frame's
  phase is its own; only powers are averaged.
- **Harmonics later** (stage 2): H2…H10 read from the residual spectrum, where the
  fundamental's skirt is gone and each harmonic's floor is the true noise.

Residual floor: f64 synthetic ≈ −240 dBc (arithmetic), so the −140 dBc target holds with
~100 dB to spare; tests assert ≤ −200 dBc. Real input is limited by the samples, not the
method: an f32 path (24-bit mantissa) puts quantisation near −150 dBc for a full-scale sine,
a 24-bit converter's own noise at −110…−125 dBc.

### Comparison

| | (a)/(d) fit + residual | (b) BH7 + notch | Hann lobes today |
|---|---|---|---|
| f64 floor, off-bin | ≈ −240 dBc | ≈ −160 dBc | −31 dBc (Hann) / −90 (BH4) |
| f0 needed | nominal within ~0.3 bin, ω refined | ±1 bin | exact (on bin) |
| cross-clock (ppm off) | yes, ω fitted | yes | no |
| close-in noise / phase noise | counted | ±7 bins lost | ±K bins lost |
| band limit, mic curve | residual FFT bins | bins | bins |
| cost / frame (96 k, 64 k) | ≲ 1 ms fit + 1 FFT | 1 FFT + window | none |

**Recommendation: (d).** It reaches the floor the samples allow, needs no notch width or
window choice, counts every product the operator would hear including close-in ones, works
the same for a locked, unlocked or cross-clock sine, and its output is a residual spectrum
that the band limit, the mic curve and the averaging slot into as they do today.

## 3. Where it lives

### `ac2-core` (pure math, `forbid(unsafe_code)`, no I/O)

- New module `sine_fit` (`crates/ac2-core/src/sine_fit.rs` + `sine_fit/tests.rs`):
  `fit(x: &[f64], fs, f_guess) -> Result<SineFit, FitError>` with
  `SineFit { f, amplitude, phase, dc, iterations }` and `subtract_into(&mut [f64])`.
  Allocation-free given a caller-owned scratch; argument reduction and the recurrence
  re-seed live here with the comment saying why (phase precision, bounded drift).
- New type `ThdnAnalyzer` (in `harmonics/` or its own module, files under 1000 lines):
  owns the residual FFT (realfft), Hann window, the residual and fundamental averagers (the
  `spectrum::Averaging` semantics reused, not re-implemented), and the band. One call per
  frame: `push_frame(block: (&[f64], &[f64]), f_guess)`, taking the ring as two slices so no
  copy is needed; `reading(gain: Option<&[f64]>) -> Result<Thdn, Unreadable>`.
- `SpectrumAnalyzer` exposes the samples of the frame it just analysed in time order:
  `frame_samples() -> (&[f64], &[f64])` (the ring's two halves; nothing allocated).
- `read_harmonics` keeps H2…H10 and THD from the displayed spectrum (stage 1); its `thd_n`
  and `leakage` fields go: THD+N comes from `ThdnAnalyzer`. `Unreadable::RectangularOffBin`
  stays only for the harmonic list until stage 2.
- Gates (no misreadable verdicts): the fit is refused as `NotSteady` when it does not
  converge in 8 iterations, when ω moves by more than one bin from the guess, or when the
  residual is above the fundamental (no sine to speak of); `NoFundamental` when the fitted
  amplitude is zero. The analyzer resets its averages when the tone changes (`set_tone`):
  a block straddling a retune is −20 dB garbage and must not sit in a 10 s average.

### `ac2d` (spectrum job, `crates/ac2d/src/jobs/spectrum.rs`)

- When `tone` is set, after each frame the job hands `frame_samples()` of the one FFT (or of
  a multi-resolution spectrum's longest, the same analyzer `harmonics()` already reads) to
  its `ThdnAnalyzer`, guessing f0 from the previous fit (else the generator's nominal
  frequency). The job thread, not the audio callback, runs it.
- `harmonics()` fills `thd_n` from `ThdnAnalyzer::reading` with the same per-bin gain it
  builds for the mic curve today.
- Remote inputs (joined feed, N3/N10) need nothing special: the fitted f absorbs the
  remaining ppm.

### Wire (`ac2-proto`, `PROTO_VERSION` bump; `fixtures/protocol/WIRE_LOCK` updated)

In `HarmonicReading::Read`:

- `leakage: Option<Db>` removed.
- `thd_n: Db` becomes `thd_n: ThdnReading` = `Read { ratio: Db, band: ThdnBand, f_fit: Hz }`
  or `Unreadable { reason: ThdnUnreadable }` (`NotSteady`, `NoFundamental`, `Settling`). A
  failed fit no longer takes the harmonic list with it, and vice versa.
- `ThdnBand` is a serde enum (`Audio` = 20 Hz–20 kHz, `ToNyquist`), not a pair of floats, so
  the band is named on the plate and in the CLI the same way.
- `f_fit` lets the plate say how far the sine sits from the generator's frequency (ppm), the
  evidence that a cross-clock reading is what it is.
- `docs/protocol.md` section on spectrum metadata updated; Python fixtures
  (`tools/protocol`) regenerated.

### Scene (`crates/ac2-scene/src/spectrum/harmonics.rs`)

All new or changed text is produced in `ac2-scene` and asserted there first:

- `THD+N  −112.4 dB  0.00024 %  (20 Hz–20 kHz)` — the band in words, the same everywhere
  the figure appears (plate, CLI `ac2 spec` output, `ac2 status` if listed).
- `LEAKAGE_MARGIN_DB` and the `window leakage (sine between bins)` text are deleted.
- Unreadable THD+N: `THD+N  — · not a steady sine` / `· settling` (vocabulary: *settling*
  as other averaged readings use it).
- The sine line keeps `on bin` / `between bins`; with `f_fit` off the nominal by more than
  0.1 ppm it adds `· +4.2 ppm` (the generator's clock seen through another clock).

## 4. Reference and golden tests

- `tools/refgen/sets/thdn.py` (analytic models, never `ac`): blocks of N = 65 536 at 96 kHz
  for f0 ∈ {1000 Hz (bin 682.67), 997 Hz, 20.5 Hz, 19 999 Hz, bin-centre 1000.49 Hz} with
  (i) pure sine, (ii) sine + H2…H5 at stated dBc, (iii) sine + a deterministic "noise" of
  incommensurate tones with stated amplitudes (exact analytic band power), (iv) sine at
  +10 ppm off nominal, (v) sine + 50 Hz and 100 Hz hum at −90 dBc. Expected THD+N is Σ A_k²/2
  over components in band / (A₀²/2), written with mpmath at 50 digits.
- `ac2-core` tests compare through `ac2-testkit`: (i) ≤ −200 dBc; (ii)–(v) within 0.01 dB;
  fitted f within 10⁻⁹ relative; a seeded white-noise case within the statistical tolerance
  of its frame count.
- Agreement test: an on-bin sine read by the old lobe method (now only for THD) and by the fit
  give the same fundamental within 0.001 dB.

## 5. Bin lock (option)

**Today:** only the CLI locks: `ac2 gen sine --freq 1khz --lock <meas>` snaps to
`SpecResolution::nearest_bin` of that measurement's sine FFT (`crates/ac2-cli/src/cmd/gen_.rs`
`lock`). The app's stimulus bar has no lock; a typed 1 kHz plays 1 kHz.

**What it still buys after the fix:** on a shared clock an on-bin sine needs no frequency
estimate, every harmonic sits on a bin (exact lobe sums with any window, rectangular
included, until stage 2 reads harmonics from the residual), and the displayed spectrum shows
clean single-bin lines. It is the cleanest picture; it is no longer needed for a valid figure.

**Shared clock, decided by the daemon's state, never by a name:** the measurement's input
and the generator's output are in one clock domain when they are the same device, or
devices the multi-device drift detection reports as one domain (`multi-device.md` §1). A
remote input (N3) — including a TRACKED/LOCKED pair, whose rates agree only within the
servo's bound — is *not shared*: a "locked" frequency would sit off-bin by the ppm, so the
lock is shown as not applying.

**Lock to which FFT:** the shortest `sine_fft_len` among the spectra on the shared clock
(`SpecResolution::shared_sine_fft_len`): its bins are bins of every longer power-of-two FFT,
so one sine is on-bin for all of them.

**Proposed surface** (per the standing rule that measurement settings are saved with the
measurement and the bar follows the focused one):

- Bin lock is a setting of the measurement (stored in its config: a session format VERSION
  bump, through the session upgrade path on main; no reader of old formats beyond it).
- The stimulus bar, which follows the focused measurement, shows it beside the frequency:
  `1000.49 Hz · on bin` with the typed value on hover (`typed 1000 Hz, nearest bin of the
  65 536-point FFT at 96 kHz`); when the clock is not shared: `1000 Hz · bin lock off: input
  on another clock` (grey). A click on it toggles.
- Snapping is computed client-side with the proto's `nearest_bin` (CLI and app share it, the
  daemon's `on_bin` confirms it), so the lock itself needs no wire change.
- If it gets a key: a palette command `Lock sine to FFT bin` with key tip, key table row and
  user-guide row in the same change; no new Ctrl chord (blocked on ketunkolo); the key letter
  is the operator's pick from the stimulus-bar scope's free keys.
- CLI: `--lock <meas>` stays; a measurement whose lock is on makes `ac2 gen sine` without
  `--lock` lock to it too, and `--no-lock` overrides once.
- Default: **operator decision** (below). Recommendation: on for a new spectrum whose input
  shares the generator's clock, since nothing is lost and the harmonic list is cleanest;
  ignored (and said so) otherwise.

## 6. Staged plan

1. **THD+N by fit (smallest shippable).** `ac2-core::sine_fit` + `ThdnAnalyzer` + refgen
   set; spectrum job feeds it; wire `ThdnReading` (PROTO bump); scene text; `leakage`
   deleted. Band default per decision 1. Harmonic list unchanged.
2. **Harmonics from the residual.** H2…H10 and THD read from the residual spectrum with an
   internal window: harmonic floors become true noise, `Unreadable::RectangularOffBin`
   and the window dependence of the plate go. PROTO bump.
3. **Bin lock in the app** (measurement setting, stimulus bar, palette/key, session VERSION
   bump; CLI follows the measurement's lock). Independent of 1–2; may ship first if wanted.
4. **(Option, decision 4)** Reading a sine the generator did not play (external oscillator,
   programme test tone): f0 guess from the spectrum's peak (interpolated) instead of
   `firing_sine`, behind an explicit per-measurement setting.

## 7. Test plan

Quick tier while building; per stage:

- `cargo nextest run -p ac2-core sine_fit` / `thdn` — golden vectors, convergence from
  ±0.3 bin, ppm offsets, gates (no tone, two tones of equal level, retune mid-block → reset),
  allocation-free after construction (counting-allocator test stays a separate `tests/` file).
- `cargo nextest run -p ac2d -E 'test(/spectrum/)'` — job with fake backend, off-bin 1 kHz
  sine through a modelled −110 dBc device: THD+N within 0.2 dB of the model; mic curve and
  averaging (FIFO, exponential) applied; sine changed → `settling`.
- `cargo nextest run -p ac2-scene harmonics` — the plate strings above, unreadable cases,
  ppm line; then `-p ac2-e2e` panes/harmonics against the real daemon (fake backend) with
  an unlocked 1 kHz sine.
- Protocol: `WIRE_LOCK` test, `tools/protocol` fixtures.
- Before main: the plate and CLI strings are read by slow CLI/e2e tests, so a **full-tier
  run** on the branch (`cargo nextest run --workspace --profile full` +
  `cargo test --workspace --doc`), and as a wire change the all-OS CI dispatch on the branch.
  loc-check for every touched Rust file.

## 8. Risks

- **Not a steady sine.** Frequency hops, a gated generator, or a block straddling a retune
  make the fit meaningless; the gates and the reset on `set_tone` must catch them, and the
  plate says *not a steady sine* rather than a number.
- **Two sines of similar level** (IMD tests): the fit picks the one nearest the guess; the
  residual then holds the other. Out of scope; gate on residual > fundamental.
- **Behaviour change of the figure:** close-in noise (±K bins) and anything below 20 Hz /
  above 20 kHz move in or out of the sum; readings on a bin will differ slightly from today's.
  Stated in the user guide's THD+N paragraph.
- **CPU on small hosts** (pupu ~8× slower, many spectra): one fit per spectrum with a tone;
  fit every k-th hop as the relief valve; measure with the `--fake-inputs` harness.
- **Phase noise of an external oscillator** is counted as N: correct, but surprising next to
  an analogue analyser whose notch hides it — the user guide says so.

## 9. Operator decisions

1. THD+N band: 20 Hz–20 kHz (AES17 practice, recommended) or to Nyquist (today's sum), or a
   per-measurement choice between the two.
2. Bin lock default: on for a new spectrum on the generator's clock (recommended), or off
   (opt-in as today).
3. Bin lock key: a key letter in the stimulus-bar scope (with tip, table and guide row), or
   palette command and bar click only.
4. Stage 4: read a sine the generator did not play (external oscillator, remote rig's
   generator, test tone in programme) — wanted, and under which setting name?
5. Show the fitted frequency's ppm offset on the sine line (recommended for cross-clock
   evidence), or only on hover.
