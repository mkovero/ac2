# THD+N of a sine at any frequency (off-bin, unlocked, cross-clock)

Status: design, not built; operator decisions taken 2026-12-08 (§9). Answers the field
observation of 2026-12-08: a 1 kHz sine from `ac2 gen sine --freq 1khz` on a 65 536-point
spectrum at 96 kHz (bin 682.67) reads `THD+N < −31.2 dB · window leakage (sine between
bins)` on the harmonics plate, while H2, H3 and THD read fine. With `--lock <meas>` (sine
moved to 1000.49 Hz, a bin centre) THD+N is valid. The app already locks by default; the
CLI does not. Operator decision: THD+N that reads any steady sine, **and** the bin lock kept,
on by default everywhere.

## 1. Why the current reading stops at −31 dB

`ac2_core::harmonics::read_harmonics` reads everything from the averaged power spectrum:
fundamental = main-lobe sum / `captured`; `thd_n` = Σ of every bin outside the lobes of DC
and the fundamental; `leakage` = 1 − `captured`, the part of the fundamental's power the
window spreads outside its lobe. `leakage` is inside `thd_n`, so `thd_n` cannot read below it.

On a bin every other bin sits in a null of the window transform and `leakage` is 0. Between
bins Hann's sidelobes start at −31.5 dB and fall only 18 dB/octave: at 0.33 bin off-centre
the energy outside ±2 bins is ≈ −31 dB of the tone, and summed over the spectrum that skirt
*is* the figure. BH4 or the flat-top move the limit to ≈ −90 dB; rectangular is refused
(`Unreadable::RectangularOffBin`). The power average has also discarded the phase needed to
tell the tone from its own skirt. H2/H3 survive because the skirt has fallen ≥ 60 dB more
682 bins away and each harmonic's floor is taken beside its lobe.

## 2. Candidate methods

Block x[n], n = 0…N−1, fs = 96 kHz, N = 65 536 (T = 0.683 s), frame hop N/8.

**(a) Least-squares sine fit and subtraction (IEEE 1057).** Model
x[n] ≈ A cos(ω t) + B sin(ω t) + C with t = n − (N−1)/2 scaled to u = 2t/(N−1) ∈ [−1, 1]
(centring makes the frequency column orthogonal to the phase columns to first order;
scaling keeps the normal equations' columns of one magnitude).
- 3-parameter (ω given): linear. A frequency error δf leaves a phase ramp whose unfitted part
  has variance (2π δf T)²/12: −140 dBc needs |δf| ≤ 8·10⁻⁸ Hz. A shared clock meets that, the
  generator's f64 accumulator being exact to ~10⁻¹⁶; 10 ppm at 1 kHz leaves −38 dBc.
- 4-parameter: ω fitted by Gauss–Newton (column ∂x/∂ω), quadratic convergence from within
  ~0.3 bin; the estimate sits at the Cramér–Rao bound, whose residual contribution is of
  order the noise power / N, never the floor.
- 5-parameter (chirp): a fifth column for a linear frequency change ρ (§2.1).
- Residual r = x − fit holds harmonics, noise, hum, IMD, phase noise. Harmonics project onto
  the fundamental's columns by ~1/(2π·cycles): H2 at −60 dBc moves the fitted fundamental by
  −134 dBc and the residual's power by < 0.0001 dB.
- Arithmetic floor in f64: the phase argument (up to ~4·10⁴ rad at 20 kHz) carries ~5·10⁻¹²
  rad of rounding after reduction in cycles, so ≈ −250 dBc at 1 kHz and ≈ −225 dBc at
  20 kHz. Sums pairwise.

**(b) Deep window with a notch.** BH4 (±4 bins) ≈ −90 dBc, not enough. 7-term BH (±7 bins)
≈ −160 dBc; needs only ±1 bin of frequency knowledge, but drops ±10 Hz of close-in noise and
products, needs an extra FFT and window, and FM or drift widens the tone past the notch
unseen.

**(c) Time-domain tuned notch** (the analogue analyser's method): must track f0 across
clocks, settles, trades depth against Q; ≈ −120 dB at best. Rejected.

**(d) Fit, subtract, then the residual's spectrum (recommended).** (a) then an FFT of the
residual with an internal Hann window. The residual has no dominant tone left, so its leakage
is irrelevant and Parseval gives its power per bin with the existing N·S₂ scaling. This
gives the band limit (a slice of bins), the mic curve (the job's per-bin gain, the curve's
value at f0 for the fundamental) and, in stage 2, the harmonics with their true noise floor.

| | (d) fit + residual FFT | (b) BH7 + notch | Hann lobes today |
|---|---|---|---|
| floor, off-bin, f64 | ≈ −250 dBc (1 kHz), −225 (20 kHz) | ≈ −160 dBc | −31 dBc / −90 (BH4) |
| f0 needed | within ~0.3 bin; refined | ±1 bin | exact (on bin) |
| cross-clock, drift | fitted (4/5 parameters) | yes, widens unseen | no |
| close-in noise | counted, reported (§3.3) | ±7 bins lost | ±K bins lost |

**Recommendation: (d).** It reaches the floor the samples allow (f32 input ≈ −150 dBc, a
24-bit converter −110…−125 dBc), needs no notch width, counts every product including
close-in ones, and reads a locked, unlocked or cross-clock sine the same way.

### 2.1 Clock drift inside the block

A linear frequency change ρ (Hz/s) puts a quadratic phase πρt² into the block. The 4-parameter
fit absorbs its constant and linear parts; the rest, t² − T²/12 over t ∈ [−T/2, T/2], has rms
phase **(πρT²/4)·√(4/45)**, and the residual re the fundamental is that rms squared. For
1 ppm/s at 1 kHz (ρ = 10⁻³ Hz/s) and T = 0.683 s: 1.09·10⁻⁴ rad → **−79 dBc**. A servoed
remote input (N10) or a free-running external oscillator warming up can do that.

Recommendation: **always fit 5 parameters** (A, B, C, ω, ρ). On a shared clock ρ̂ ≈ 0 and
costs one column; off it the quadratic term is removed and the remainder (cubic phase) is
below −200 dBc for any plausible ρ. Gate: |ρ̂| beyond 10 ppm/s of f0 is not a clock but a
sweep or a retune → `NotSteady`. What the chirp cannot fit (servo jitter, wow) stays in the
residual and is counted, as an analogue analyser counts it. Readings from inputs not shown to
share the generator's clock (§5.2) carry a hover note saying the frequency and its drift were
fitted; whether the row itself carries a visible qualifier is the one open item (§9).

## 3. Where it lives

### 3.1 `ac2-core` (pure math, `forbid(unsafe_code)`, no I/O)

- `sine_fit` module (`sine_fit.rs` + `sine_fit/tests.rs`): `fit(block, fs, start) ->
  Result<SineFit, FitError>`, `SineFit { f, rho, amplitude, phase, dc, iterations }`,
  `subtract_into`. Caller-owned scratch, no allocation after construction.
- **Start values** (one mechanism for the generator's sine and stage 4):
  - Cold: the frame's own Hann spectrum (computed by the analyzer anyway), the largest bin
    within ±`START_PPM` = 300 ppm of the nominal f0 and at least ±2 bins (two free-running
    ±100 ppm crystals differ by ≤ 200 ppm; ×1.5 margin), refined by the three-bin Hann
    interpolation to ≤ 0.01 bin — inside Gauss–Newton's basin. Without a nominal (stage 4):
    the largest bin in band standing ≥ 40 dB over the spectrum's median.
  - Warm: the previous fit's f and ρ, when that fit passed the gates of §3.3.
- `ThdnAnalyzer` (own module, every file under 1000 lines): owns the fit scratch, the residual
  FFT (realfft) and Hann window, and a `power_average::PowerAverager` (the duration-weighted
  averager the RTA uses, on the same `spectrum::Averaging` values) of **scalars** per fitted
  frame: band residual power, fundamental power, and (stage 2) each harmonic's power. The
  per-bin gain is applied while summing, at push, so nothing per bin is kept between frames.
- `SpectrumAnalyzer::push_with(block, |frame: (&[f64], &[f64])| …)`: the closure sees, for
  each frame formed inside `push`, the ring's two halves in time order — exactly the samples
  that frame's FFT saw. A closure rather than a `frame_samples()` accessor so that it can
  never be read stale: in a multi-resolution spectrum only the longest band's frames call
  it, the others frame on their own hops.
- `read_harmonics` loses `thd_n` and `leakage`; it keeps the harmonic list and THD from the
  displayed spectrum until stage 2, with THD summed only over harmonics inside the band.

### 3.2 `ac2d` (spectrum job, `crates/ac2d/src/jobs/spectrum.rs`)

- Feeds every k-th frame of the one FFT (or of the longest band, the analyzer
  `harmonics()` already reads) to its `ThdnAnalyzer` through `push_with`, on the job thread.
  **k = 4 by default** (a fit per N/2 = 0.34 s at 96 kHz/65 536). Cost per fit: ≲ 1 ms on
  x86 (five-column Gauss–Newton, 1–2 iterations warm, plus one 65 536-point real FFT); on
  pupu, measured ~8× slower, one fit per hop would be **~10–14 % of a core per spectrum**,
  ~3 % at k = 4. Measured on the `--fake-inputs` harness before deploy; k is a constant, not
  a setting, and is lowered only with that measurement.
- `harmonics()` takes THD+N from `ThdnAnalyzer::reading` with the same per-bin gain it builds
  for the mic curve today.

### 3.3 Evidence gates (`ac2-core`)

A figure is shown only when the evidence supports it; otherwise the row says why.
- **Consistent fits:** two successive fitted frames (50 % overlap at k = 4) agree in f within
  3·√2·σ_f plus 10⁻¹¹ relative (arithmetic), σ_f the Cramér–Rao bound
  √(12/((2π)²·SNR·N³))·fs with SNR = A²/2 over the residual's mean square; and in amplitude
  within 3·√2·σ_A (σ_A = √(2σ²/N)) plus 0.01 dB. Else `NotSteady`.
- **Frequency:** fitted f within ±`START_PPM` of the nominal (no longer "one bin"), |ρ̂| within
  10 ppm/s. Else `NotSteady` (the cold start ran and found something else).
- **Cycles:** fewer than 8 cycles in the block leaves the frequency, chirp and DC columns
  poorly separated → `TooFewCycles` (at 65 536/96 kHz: below 11.7 Hz; never in band).
- **Band and Nyquist:** f0 outside 20 Hz…band top, or within 2 bins of fs/2 → `OutOfBand`.
  A fundamental above band top / 2 has no harmonic in band: THD reads *no harmonic in band*,
  THD+N stays defined (the noise in band).
- **Close-in share:** residual power within ±4 bins of f0 over the band residual, reported on
  hover; above one half the row adds `· mostly beside the sine` (modulation or phase noise,
  not harmonics).
- **No sine:** no bin in the cold-start window stands 40 dB above the median → `NoSine`.

### 3.4 Settling after a tone change

`set_tone` today leaves the spectrum's average alone (`jobs/spectrum.rs`, `set_tone`: "the
average still holds what came before … settles as any change of the input does"); that stays
for the plot. The THD+N averager instead **resets** and the row reads *settling* until
N + L samples have passed since the change, L being the session's stated round-trip latency
(output + input, plus a remote input's join offset; 0.25 s when the backend states none), so
that no fitted block holds the old tone, and then until the consistency gate has passed once.
Averaging starts after that. In stage 1 the harmonic rows still come from the display's
average, so they read *settling* until that average has turned over too (FIFO: its frames ×
hop; exponential: 3τ). Stage 2 moves them into the THD+N averager, and they settle together.

### 3.5 Wire (`ac2-proto`; `PROTO_VERSION` bump, `fixtures/protocol/WIRE_LOCK`, `tools/protocol`)

- `HarmonicReading::Read`: `leakage` removed; `thd: Option<Db>` and `thd_bound` banded;
  `thd_n: Db` becomes `ThdnReading::Read { ratio: Db, f_fit: Hz, f_fit_sigma: Hz,
  close_in: f64 }` or `ThdnReading::Unreadable { reason: ThdnUnreadable }`
  (`NotSteady`, `Settling`, `NoSine`, `TooFewCycles`, `OutOfBand`). A failed fit no longer
  takes the harmonic list with it, and vice versa.
- `SpecHarmonics` gains `band: FreqBand { lo: Hz, hi: Hz }` (the real edges: 20 Hz and
  min(20 kHz, fs/2)) and `source: SineSource` (`Generator { nominal: Hz }` | `Found`, stage 4).
- `MeasStimulus`'s sine carries the bin lock (§5.3): a state change as well.
- `docs/protocol.md` spectrum-metadata section updated with the PROTO bump.

### 3.6 Scene (`crates/ac2-scene/src/spectrum/harmonics.rs`)

All new or changed text is made and asserted in `ac2-scene`:
- `THD   −98.1 dB  0.0012 %  (20 Hz–20 kHz)` and `THD+N  −112.4 dB  0.00024 %
  (20 Hz–20 kHz)`: the band text formatted from `band`'s edges (at 32 kHz: *20 Hz–16 kHz*),
  the same on both rows, so THD never exceeds THD+N on one plate.
- `LEAKAGE_MARGIN_DB` and *window leakage (sine between bins)* are deleted.
- Unreadable rows: `THD+N  — · not a steady sine`, `· settling`, `THD  — · no harmonic in
  band`; *fundamental too low for this FFT length* reused for `TooFewCycles` (same meaning).
- Hover: fitted frequency; its offset from the nominal in ppm **only when it exceeds 3σ of
  its own uncertainty** (`f_fit_sigma`), else nothing about ppm; close-in share; and, for an
  input not shown to share the generator's clock, *frequency and drift fitted*.
- **When the plate shows what:** generator firing a sine → the plate is drawn on every
  spectrum; an input that does not carry it reads `no 1000 Hz sine on this input` (replaces
  *no signal at the sine frequency*). Generator off (stage 4) → the plate appears only once a
  found sine has passed the gates on two successive fits and is drawn as *found sine
  997.3 Hz*; when none passes, **no plate at all** (no row, no message: most programme has
  no steady sine and saying so on every frame is noise).
- The CLI prints no harmonic reading today; a CLI THD+N readout is separate work, not here.

## 4. Reference and golden tests

`tools/refgen/sets/thdn.py` (analytic models, never `ac`) emits **parameters and analytic
expectations** (mpmath, 50 digits), not sample vectors; the Rust tests synthesise the f64
blocks from them, so the reference is the model and the files stay small. Spacing rules
for analytic answers: every component ≥ 8 bins from f0, from each other and from a band
edge (Hann's leakage across an edge or into the fit's columns is then < −150 dBc).
Cases (N = 65 536, fs = 96 kHz unless stated):
1. Pure sine at 1000 Hz (bin 682.67), 997 Hz, 20.5 Hz, 19 999 Hz, 1000.49 Hz (on bin):
   residual ≤ −200 dBc (−190 at 19 999 Hz).
2. + H2…H5 at stated dBc, some above 20 kHz: THD and THD+N banded, within 0.01 dB.
3. + deterministic noise (incommensurate tones, stated amplitudes): exact band power.
4. Cold start: nominal 1000 Hz, true f at +250 ppm and offsets 0, 0.25, 0.5 bin →
   converges; true f at +400 ppm → `NoSine` at the nominal.
5. Gates: amplitude step of 0.1 dB between fits → `NotSteady`; two equal tones 3 bins
   apart → `NotSteady`; 1 Hz AM at −60 dBc → close-in share > ½; 9 Hz in a 65 536 block →
   `TooFewCycles`.
6. Drift: ρ = 1 ppm/s at 1 kHz → 4-parameter residual equals the analytic
   20·lg((πρT²/4)·√(4/45)) = −79.2 dBc within 0.05 dB; 5-parameter ≤ −200 dBc.
7. Seeded white noise: THD+N within its frame count's statistical tolerance.
8. Agreement: an on-bin sine read by the lobe method and by the fit give the same
   fundamental within 0.001 dB.

## 5. Bin lock

### 5.1 What exists

- **App:** locks by default. `SineSetting.on_bin` (`DEFAULT_SINE.on_bin: true`),
  `SignalChoice::played` snaps to the bins of `sine_bins()` = `shared_sine_fft_len` of the
  running spectra (`ac2-ui/src/state/stimulus.rs`, `ac2-scene/src/stimulus.rs`), toggled in
  Settings › Audio I/O and stored per rig in `ui.toml` `[stimulus."<rig>"] on_bin`.
- **CLI:** plays as typed unless `--lock <meas>` is given (`ac2-cli/src/cmd/gen_.rs`). The
  field case was the CLI.
- Neither checks the clock: a lock onto bins of an input on another clock is off-bin by the
  ppm, and nothing says so.

### 5.2 Does the lock apply? Three states, from evidence

The evidence is the session's `ClockRelation` (a claim) and `Drift { ppm, span, warning }`
(`ac2-proto/src/model/state.rs`), which exists only with a loopback, a running stimulus and a
long enough span (`multi-device.md` §1).

| state | when | effect |
|---|---|---|
| applies | a local input, and `Drift` exists without `warning`, or `ClockRelation` is `SingleCallback` with no `Drift` warning | snapped; reads *on bin* |
| does not apply | `Drift.warning`, or a remote input (N3, TRACKED/LOCKED included: rates agree only within the servo's bound) | not snapped for that input; bar reads *bin lock does not apply: input on another clock* |
| can't tell | a local input with `ClockRelation::Unknown` and no `Drift` yet | snapped (harmless: THD+N reads correctly either way); bar reads *on bin? can't tell — no loopback* |

Never silently on or off. The fit's own `f_fit` is the after-the-fact evidence: the sine line
says *on bin* only when f_fit lies within 3σ of a bin centre, whatever the lock claimed.
Which FFT: the shortest `shared_sine_fft_len` among the running spectra whose lock applies or
can't tell; its bins are bins of every longer power-of-two FFT.

### 5.3 Surface (decided)

- **Default on** in the app and the CLI.
- **Saved with the measurement:** the lock moves into `MeasStimulus`'s sine (typed frequency
  + `on_bin: bool`), shown on the stimulus bar that follows the focused measurement. The
  per-rig `ui.toml` `on_bin` and its Settings › Audio I/O toggle are **removed, no shim**;
  session VERSION bump, and the wire change of §3.5.
- **Control:** a click on the bar's frequency item and a palette command *Lock sine to FFT
  bins* (on/off, palette title in the command table). **No key.**
- Bar text: `1000.49 Hz · on bin` with the typed value on hover (*typed 1000 Hz; nearest bin
  of the 65 536-point FFT at 96 kHz*), or the "does not apply" / "can't tell" texts above.
- **CLI:** `ac2 gen sine` locks to the running spectra by default (same rule, same
  `nearest_bin`, prints the frequency played and the clock state); `--as-typed` plays the
  frequency typed. `--lock <meas>` is **removed**: with the default, the only thing it added
  was naming one measurement, and the shortest shared FFT already puts the sine on a bin of
  every running spectrum.

## 6. Staged plan

1. **THD+N by fit.** `sine_fit` (5 parameters, cold/warm start), `ThdnAnalyzer` with scalar
   averaging, gates, settling; `push_with`; spectrum job at k = 4; banded THD and THD+N on
   the wire (PROTO bump) and the plate; `leakage` deleted; refgen set. CPU measured on the
   harness before deploy.
2. **Harmonics from the residual.** H2…H10 and THD from the residual spectrum through the
   same averager: floors become true noise; `Unreadable::RectangularOffBin` and the plate's
   window dependence go. PROTO bump.
3. **Bin lock into the measurement** (§5.2–5.3): clock states, bar and palette, `ui.toml`
   field and Settings toggle removed, CLI default and `--as-typed`, `--lock` removed. Session
   VERSION and PROTO bump. Independent of 1–2.
4. **Sines from other oscillators**, automatic when ac2's generator is off: global peak start
   in band, `SineSource::Found`, the plate rules of §3.6.

## 7. Test plan

Quick tier while building, per stage:
- `cargo nextest run -p ac2-core -E 'test(/sine_fit|thdn/)'`: §4 cases; allocation-free
  after construction (the counting-allocator test stays its own file in `tests/`).
- `cargo nextest run -p ac2d -E 'test(/spectrum/)'`: fake backend, unlocked 1 kHz through a
  modelled −110 dBc device → THD+N within 0.2 dB; mic curve; FIFO and exponential; tone
  change → *settling* then a reading. `slow_thdn_exponential_average_settles` (10 s of
  exponential averaging) is full tier.
- `cargo nextest run -p ac2-scene harmonics` / `stimulus`: every string of §3.6 and §5.3.
- `cargo nextest run -p ac2-ui -E 'test(/^ui::/)'`: bar click and palette command toggle the
  measurement's lock; no `on_bin` in `ui.toml`.
- `-p ac2-e2e` panes/harmonics against the real daemon (fake backend), unlocked and locked;
  `-p ac2-cli` gen tests for the default lock, `--as-typed`, and the clock-state line.
- Protocol: `WIRE_LOCK` test and `tools/protocol` fixtures.
- Before main: plate, bar and CLI strings are read by slow CLI/e2e tests, so a **full-tier
  run** on the branch (`cargo nextest run --workspace --profile full` +
  `cargo test --workspace --doc`), the all-OS CI dispatch for the wire change, and
  loc-check on every touched Rust file.

## 8. Risks

- **Stage 4 false finds:** programme with a held note or feedback. The 40 dB-over-median
  start, two consistent fits and the chirp gate keep music off the plate; a sustained pure
  tone in programme does read, as it should.
- **Two tones of similar level** (IMD signals): gated `NotSteady`; IMD is out of scope.
- **The figure changes meaning:** close-in noise now counts and the band is 20 Hz–20 kHz;
  on-bin readings move slightly from today's. The user guide's THD+N paragraph says so.
- **CPU on small hosts:** k = 4 and the harness measurement before deploy; many spectra with
  a sine multiply it.
- **Phase noise of an external oscillator** counts as N (an analogue notch hides it): the
  close-in share on hover and *mostly beside the sine* make that visible.

## 9. Operator decisions

Decided 2026-12-08:
1. Band 20 Hz–20 kHz, text from the real edges (min(20 kHz, fs/2)); THD uses the same band.
2. Bin lock on by default in the app and the CLI; `--as-typed` opts out; `--lock` removed.
3. Bin lock control: bar click and palette command, no key; saved with the measurement;
   `ui.toml` `on_bin` removed without a shim; session VERSION bump.
4. Sines from other oscillators read automatically while ac2's generator is off; not a
   setting.
5. The ppm offset on hover only, and only when it exceeds its own uncertainty.

Open:
- Readings from an input not shown to share the generator's clock (remote input, "can't
  tell", stage 4): hover note only (recommended: the 5-parameter fit removes the drift the
  evidence could not exclude, so the number is not weaker), or also a visible row qualifier
  such as `· other clock`.
