# Display truth matrix

Every pane × view × element that shows a value: the quantity it shows, where the value is
computed, the processing on the way, and which rule of [display-truth.md](display-truth.md)
it could break. Read from the code at `36e453aeb`; nothing was run. A risk marked
*unverified* was not proved from the code; the rest name the lines that prove them.

Paths are under `crates/`. `scene/` = `ac2-scene/src/`. Rules: R1 one axis one quantity,
R2 every reading of a point agrees, R3 processing says so, R4 tones vs noise, R5 no false
precision, R6 same quantity reads the same everywhere, R7 state visible.

## 1. Spectrum family

### 1.1 Spectrum (narrowband)

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| curve | dBFS (or dB SPL) per N Hz bin, tone or density | `ac2d/src/jobs/spectrum.rs:665` `live_levels`; drawn `scene/spectrum/draw.rs:172`, thinned `scene/spectrum.rs:377` `max_per_pixel` | time averaging (FIFO/exp); when smoothing is on, `LinearSmoother::smooth_into` (`ac2-core/src/smoothing.rs:388`) **power-averages the bins, tone included** (`spectrum.rs:669-673`), then column max (tone) / mean (density) (`:677-678`); glide `drawn_value` (`scene/spectrum.rs:301`) | **R4 broken**: a sine's power is spread over the 1/6-oct kernel, so the drawn tone sits ~15 dB under its level on an axis still called "tone". **R2** with plate/H1 (row below). |
| axis unit | `dBFS per 11.7 Hz bin (tone, 1/6 oct smoothed)` | `scene/spectrum/units.rs:108-165` `level_unit_forms`; picked from the first trace, `scene/spectrum/legend.rs:44-68` | narrow panes use shorter forms that drop the smoothing (`units.rs:113-115, 135-137`); mixed quantities read `mixed units` (`legend.rs:47-53`) | **R3**: smoothing vanishes in narrow panes and in mixed panes. **R1**: a power-averaged sine is not a tone level. |
| H1…Hn marks | tone level, dBFS | `scene/spectrum/harmonics.rs:459-484` `harmonics_of`, `mark_at` `:510-523` | smoothed: placed at the plate's level (`read_at`, `:470-478`), off the curve; unsmoothed: at `t.value(nearest_column)`, the raw column max | **R2**: smoothed marks float above the drawn curve (the "markers in empty space" fix hides, not cures, the R4 break); unsmoothed marks sit on the curve and disagree with the plate by the scallop loss (1.2). |
| harmonics plate (H1 level, Hn re H1, THD, THD+N, noise) | dBFS, dB re fundamental, % | `ac2d/src/jobs/spectrum.rs:478-505` → `ac2-core/src/harmonics.rs:290` `read_harmonics`; text `scene/spectrum/harmonics.rs:130-180, 356-374` | unsmoothed, time-averaged spectrum; main-lobe power sum (between-bins estimate); head says `levels unsmoothed`; below floor `< x` via `distortion::reading_text` | R3 kept for the plate. **R2** vs curve at H1 (smoothed: ~15 dB; unsmoothed: ≤1.4 dB). Noise rows: `—` below `NOISE_DB_MIN` (`harmonics.rs:390-397`), a different floor rule from distortion's (R5/R6). |
| cursor readout | level + quantity note (`−20.4 dBFS (tone…)`) | `scene/spectrum/draw.rs:262-276` `column_at` → `t.value(j)` → `level_noted` | one column, the one whose band holds the frequency; no interpolation; reads `value`, not the glide's `drawn_value` | **R2**: the line is per-pixel max with straight segments between column centres, so between centres the cursor reads ~0.6 dB off the line; during a glide it reads the target, not what is drawn. **R5**: no floor, prints any digits. |
| cursor mark / Δ | level, Hz | `scene/spectrum/mark.rs:27-35` `point` | as the cursor | as the cursor |
| tracked peaks (P) rows + boxes | level, Hz | `scene/spectrum/peaks.rs:231-244`; freq `interpolated_freq` `:317`; rows `draw.rs:488` | freq from a parabolic vertex, level from the column (no vertex level) | **R2** small: box at fitted x above the drawn segment; level carries scallop loss vs plate. R5: no floor. |
| peak hold / min-max | level as drawn | `scene/spectrum.rs:315` `peak_value`; `scene/min_max.rs:40,170` | kept from the smoothed live levels; hold decays in the UI | OK: the curve's legend row says `peak hold` / `min/max`; "smoothed" is the curve's own. |
| legend rows | name, `offset +3.0 dB`, STALE, cmp | `scene/spectrum/legend.rs:73-99` `legend_entry` | **no smoothing, averaging or weighting tag**; live caption omits smoothing on purpose (`spectrum.rs:263`) | **R3**: only the axis text says smoothed; with mixed curves nothing says which one is. |
| compared / stored curves | own quantity | `ac2-traces/src/smooth.rs:49,136` | stored traces smoothed by the edit's fraction | as the curve (R4). |

### 1.2 Known cases placed

- **Smoothed tone ~15 dB low, H1 mark and plate −20.4 dBFS** — curve
  `ac2d/src/jobs/spectrum.rs:669-678` (power smoothing then column max), plate
  `ac2d/src/jobs/spectrum.rs:478-505` (unsmoothed lobe sum), marks moved to the plate level
  `scene/spectrum/harmonics.rs:470-478`. R4 (cause), R2 (symptom). The fix is upstream: tone
  columns must not be power-smoothed on the tone axis, or the detected tone and harmonics
  drawn from the plate's estimate and only the floor between them smoothed (rule 4 text).
- **Raw bin peak ≤1.4 dB under the plate (Hann)** — curve column max
  `ac2d/src/jobs/spectrum.rs:678` keeps the scallop loss; plate's lobe sum corrects it;
  unsmoothed H1 mark on the column `scene/spectrum/harmonics.rs:523`. R2.
- **Cursor between column centres ~0.6 dB** — `scene/spectrum/draw.rs:271-272` vs
  `scene/spectrum.rs:377-402` and the glide `scene/spectrum.rs:301`. R2.
- The multi-res engine smooths on log columns with a different kernel (`Smoother`,
  `ac2d/src/jobs/spectrum.rs:192-205`) from the fixed engine's `LinearSmoother`; whether the
  two read the same for the same signal — *unverified*.

### 1.3 RTA

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| bars / curve | band level, `dBFS (band)` / dB SPL | `ac2d/src/jobs/rta.rs` (IEC filter bank); `scene/spectrum.rs:190-232` `rta` | time power averaging; no display smoothing (`scene/spectrum/mark.rs:37`) | a tone near a band edge splits between two bands (size *unverified*); no R2 conflict inside the view. |
| caption | `1/3 oct · A-weighted` + cal | `scene/spectrum.rs:214-219` | names fraction and weighting | OK (R3). |
| cursor / peaks | band level at band centre | `scene/spectrum/draw.rs:271`, `peaks.rs:234-237` | step lookup | in line style: same between-centres gap as 1.1 (R2). |
| harmonics | none (`harmonics: None`) | — | — | — |

### 1.4 Spectrograph (2D)

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| colour field | frame levels on 96/oct rows | `scene/spectrograph.rs:146-158` `resample` | **max** of the columns in a row, density included (the spectrum takes the mean) | **R6**: density reads higher here than on the spectrum curve. |
| colour bar / cursor unit | `dBFS (tone)` | `scene/spectrograph.rs:244-272` `quantity`, `unit_noted`; frame `:162-177` has no smoothing field; UI passes `spec_level: None` for RTA (`ac2-ui/src/state/link.rs:706-714`) | — | **R1/R6**: an RTA's band power is labelled `(tone)`. **R3**: a smoothed spectrum's history is labelled plain `(tone)`. |
| cursor | row level at a time slot | `scene/spectrograph.rs:443-460` `value_at`; `scene/spectrograph/plates.rs:53-73` | row max; slot = floor of time back | **R2/R6**: same Hz, same time reads differently on the spectrum cursor (one column) and here (max over the row). |
| legend | shared with spectrum | `scene/spectrograph/plates.rs:87` | — | as 1.1 legend. |

### 1.5 3D spectrograph

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| spikes | skyline cell level | `scene/spectrograph_3d/mod.rs:214-216` (fold ~330) | max over rows, columns and slots | inherits 1.4. |
| cursor | cell level, `history.level_noted` | `scene/spectrograph_3d/cursor.rs:36-53` | max of the decimated cell | **R2/R6**: coarser max than the 2D cursor at the same point; same `(tone)` mislabel. |
| peak points | peak level label; height clamped | `scene/spectrograph_3d/points.rs:66-75` | height `min(level, cell top)` | R2: label vs height can differ (documented intent). |
| level unit | `history.unit()` | `scene/spectrograph_3d/scene.rs:496,632` | — | as 1.4. |

Elements: 1.1 10, 1.3 4, 1.4 4, 1.5 4 — **22**.

## 2. Transfer family

### 2.1 Magnitude / phase / coherence

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| magnitude curve | dB re reference | `scene/tf.rs:596` `transfer_scene`, `scene/tf/line.rs` `trace_line`; stored `ac2-traces/src/columns.rs` `display_columns` | daemon smoothing `ac2d/src/jobs/tf_smooth.rs` (power average of \|H\|²); offset added; kept on grid `scene/tf/bins.rs` `kept_on_grid` | smoothing named in legend (`tf.rs:255`) and caption (`tf.rs:278`); not on cursor or extremes (R3). Averaging never named in legend or tree (R3). |
| phase curve | °, unwrapped °, group delay ms | `scene/tf.rs:597-602`; span `scene/trace/display.rs` `group_delay_span` | smoothed only in MagPhase mode; wrap gap > 180° | OK: proved with the magnitude and coherence (below). |
| coherence | γ² | `scene/tf.rs:603, 672` | never smoothed (`ac2-core/src/smoothing.rs:37`) | R3 minor: unsmoothed beside a smoothed magnitude, not said. A mask is: the legend reads `γ² < 0.50 hidden`. |
| hold line | dB | `scene/tf.rs:655`, `scene/trace/display.rs:340` | from `t.hold` + offset | named on the legend row (`peak hold`). **R2**: cursor has no hold row; whether hold is of smoothed data — *unverified*. |
| min/max band | dB | `scene/tf.rs:621` | grid columns | named on the legend row (`min/max`); cursor does not read it (R2 minor). |
| cursor plate | dB, °, ms, γ² | `scene/readout.rs:118` `cursor_readout` (`:144` reads `drawn`) | nearest column of the drawn arrays | agrees at columns; between log columns the straight segment can differ by ≤ one column step (R2, size *unverified*). No smoothing/stale/hold tag on the row (R3/R7). |
| extremes marks + list | Hz, dB | `scene/tf/extremes.rs:62` `extremes` (`own_estimates(&d.magnitude_db)`), `rows` | the drawn (smoothed, offset) magnitude | agree with the curve (R2 OK); list does not say smoothed (R3). |
| comb line | Δf, ms, m | `scene/tf/extremes.rs` `find`, `scene/readout.rs` `comb_text` | from dips of the smoothed curve | smoothing can merge/shift dips (R3, *unverified*). |
| reference delay note | ms, m | `scene/tf.rs:756` | estimated | OK. |
| mark Δ | dB, Hz, ° | `scene/readout.rs` `mark_readout` | difference | OK. |

TF readouts all read the same served (smoothed) columns as the curve: no raw-vs-smoothed
mismatch in the scene (`scene/trace.rs:3`: the scene does no DSP). Proved on the real daemon
by `ac2-e2e/tests/it/truth_transfer.rs`: a known comb unsmoothed and at 1/3, 1/6 and 1/24
octave, the curve against the analytic power average, and the cursor plate (magnitude, every
phase view, coherence in its own view and over the magnitude), the tracked peaks and dips with
their marks, and the legend against the curve.

### 2.2 IR: linear / log / ETC (also the sweep's IR views, `scene/distortion/sweep_ir.rs`)

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| curve + axis title | `Amplitude (FS)` / `dB re peak` / `ETC dB re peak` | `scene/ir.rs:122` `title`, `:154` `ir_values_re`, `:359` `per_pixel` | per-pixel min/max; ETC = Hilbert envelope floored at −200 dB (`ac2-core/src/ir_view.rs:29,113`) | **R2**: log views draw points below the axis on its floor (`ir.rs:541-550`) while the cursor reads the true value. |
| cursor | FS or dB | `scene/ir.rs:261` `cursor_reading` | nearest sample | **R5**: no floor test; reads e.g. −180 dB, or ~−200 dB on ETC silence. |
| arrival marks + list | ms, dB re \|h\| peak | `scene/ir/peaks.rs:145` `mark_arrivals`, `levels` | marks clamped to `m.floor` (`:157-160`); list in dB in the FS view too | R1 acceptable (unit stated); R2/R5: mark at floor vs list value below it. |
| mark / Δ plate | ms, m, dB | `scene/ir/peaks.rs:206` `mark` | \|h\| dB even in linear view | R5: Δ dB has no floor. |
| overlay curves | re lead's peak | `scene/ir/overlay.rs`; `ir.rs:235,510` | cursor reads the lead only | OK. |

Proved on the real daemon by `ac2-e2e/tests/it/truth_ir.rs`: two known arrivals (one inverted)
in the linear, log and ETC displays, at two inserted delays and two zooms: their time and level
drawn, and the title, origin line, cursor, mark and arrival list against the curve; a capture
compared at another inserted delay by its Δt and its level re the lead's peak. The sweep's IR
views (`truth_sweep.rs`): two arrivals, the cursor, and the H2 and H3 marks on their impulses.
Not right: the live IR is estimated through one 4096-sample Hann window, so an arrival far
from the inserted delay is drawn low: 20 ms after it (48 kHz) 3.3 dB (**R3**, not said in the
view; at 3 ms under 0.1 dB).

### 2.3 Alignment

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| phase-difference curves | ° | `scene/align/view.rs:137` `curve` | wrapped | OK. |
| summation curves | dB, axis −30…+3 (`SUM_RANGE`) | same | clipped at the plot edge | R2 minor: cursor reads deeper than drawn. |
| cursor | °, dB | `scene/align/view.rs:68` `cursor_reading` | nearest column | OK. |
| readout plate `residual ±x° · summation a → b (worst …)` | °, dB | `scene/align.rs:131` `readout`; `ac2-core/src/align.rs:39,51` | weighted RMS / mean, weights \|A\|·\|B\|·γ² | **R3**: "weighted" not said. |

Elements: 2.1 10, 2.2 5, 2.3 4 — **19**.

## 3. Sweep / distortion family

### 3.1 Response & distortion

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| fundamental | dB | `scene/distortion/reading.rs:300` `SweepView::level` | stored smoothing `edit.smoothing` (`ac2-traces/src/columns.rs:63`) + offset | smoothing named on run name (`reading.rs:307`). |
| H2…Hn, THD curves | dB or % re fundamental | `scene/distortion.rs:275-300, 550-575` | `smooth_sweep` smooths level and floor (`ac2-traces/src/smooth.rs:107-131`), then `resum_thd` | The run's legend row names the smoothing. How a −∞ floor averages — *unverified*. |
| crosstalk curves | dB or % re fundamental | `scene/distortion.rs`; `SweepData.crosstalk` | `smooth_sweep` leaves them as measured | **R3**: unsmoothed under a run named as smoothed. |
| below-floor orders | dashed at the bound (floor + 6 dB), shading | `scene/distortion.rs:556`; legend `LegendMark::Dashed` (`reading.rs:354`) | `reading` → `DistortionCurve::valid` | see 3.3. |
| cursor plate | dB, % | `scene/distortion.rs:640-665`, `reading_text` (`reading.rs:71`) | `< x` below floor | reference rows (`:659-664`) carry the residue of 3.3 (R5). |
| peaks / dips, mark | Hz, dB | `scene/distortion/peaks.rs` `extremes`, `mark.rs` `readout` | from the drawn fundamental | OK. |
| summary text (CLI `ac2 ir` summary, scene `Summary`) | THD at 100 Hz/1 k/10 k, max per order, reference max, near-reference | `scene/distortion/reading.rs:192` `summary`, `:81` `peak`; printed `ac2-cli/src/cmd/ir/summary.rs:122-147` | valid columns only | **R5 broken** (3.3). |
| near-reference note | text | `reading.rs:259` → `distortion.rs:426` | 6 dB bound | OK. |

Proved on the real daemon by `ac2-e2e/tests/it/truth_sweep.rs`: a comb behind a known square
and cube, swept: the response, H2, H3, THD and the reference's H2 against the analytic path
unsmoothed and at 1/6 and 1/3 octave (with an offset), crosstalk unsmoothed, the cursor in dB
and % (values and bounds), mark, peaks and dips, summary and legend against the curves; and
two levels of one run, the compared one in its own colour with its own distortion.

### 3.2 Room parameters

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| room table (EDT, T20, T30, C50/C80, D50) | s (2 dp), dB, % | `scene/room.rs:207` `room_table`, `:95` `Param::number` | ISO 3382; refusals shown | OK (verified). |

### 3.3 Known cases placed

- **`max reference H3 −179.8 dB 0.000000 %`** — `DistortionCurve::valid`
  (`ac2-proto/src/model/sweep.rs:340`) counts any finite level as distortion when the floor
  is not finite (`!f.is_finite() || …`). A digital loopback has no post-roll noise, so its
  floor is −∞ (`ac2-core/src/sweep/analyse.rs:705`, `sweep/spectral.rs:160`) and the
  numerical residue becomes a `Level`; `peak` (`reading.rs:81`) picks it, `percent_text`
  (`reading.rs:47-54`) clamps to 6 decimals → `0.000000 %`. R5. Same residue in the scene's
  cursor reference rows (`distortion.rs:659-664`).

### 3.4 Level steps

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| table THD | dB / % | `scene/distortion/level_steps.rs:43` `figure`; `ac2-core/src/level_steps.rs:196-202` `thd` | sum of all orders in band, each at its level or its floor | **Fixed** (row 16): a figure only where the summed harmonics stand 6 dB over their summed floors, else a bound; the spectrum's plate has the same rule. |
| table THD+N | dB / % | `ac2-core/src/level_steps.rs:205-209` `thd_n` | a bound only under −144.4 dB | **Fixed** (row 16): the noise is in it, so it has no floor test; under −144.4 dB it reads as a bound. |
| below-floor cell | `< −92.0 dB`, its bound | `scene/distortion/level_steps.rs:49` `reading_of` | `ac2-core/src/harmonics.rs` `thd_bound`: Σ max(power, floor) | OK: table, cursor and the sweep spell it alike. The sweep's bound is floor + 6 dB, this one the sum. |
| cursor rows | dB / % | `level_steps.rs:331` `cursor_rows`, `:53` `reading_of` | — | as table. |
| plotted points | dB / % | `level_steps.rs:360` `figure_y` | a bound drawn hollow | OK. |
| gain, level dBFS | dB | `level_steps.rs:133` `table` | no-sine rows `—` | OK. |

Elements: 3.1 8, 3.2 1, 3.4 6 — **15**.

## 4. SPL family

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| big number + caption `LAF · dB SPL` | L{w}{t}, dB SPL / dBFS | `scene/spl.rs:216` `spl_readout`, `:21` `metric_name` | daemon F/S/I; display hold 0.5 s (F/I) / 1 s (S), `SplHold::update` `:55` | **R2/R3**: number is held, the bar under it is live (`bar(m.scale, live_level)`, `:259`); not marked held. **R6**: `format::level` unsigned on dBFS (`3.0`) vs Programme `+3.0 dBFS` (`scene/programme.rs:104`). |
| stats `LAeq / LCpeak / LAFmax / LAFmin` | dB | `scene/spl.rs:241-244` | since meter start | names carry weighting/time; unit only in caption (low). `LCpeak` in dBFS is 0 at a full-scale sine's peak, as the input and Programme meters (R6 OK). |
| state text | STALE / STOPPED / AUDIO STOPPED | `scene/spl.rs:249-255` | — | OK (R7). |
| input meter text | RMS dBFS | `scene/meter.rs:71` `MeterReading::new`, `:99` `with_unit` | RMS bar + unnumbered peak tick | R3/R6: `−12.3 dBFS` without "RMS"; R5: `—` below floor, not `< x`. |
| Leq tiles / columns | LAeq T, `dB SPL (A)` | `scene/leq/tiles.rs:175-188`, `scene/leq/columns.rs` | window; "so far" while filling; held highest-of-last-T | value OK; R6 OK: limit and allowance name the weighting as the value does (`limit 99.0 dB SPL (A)`, `stay ≤ 101.5 (A)`); a column too narrow for it leaves it to the value's unit. |
| Leq history strip + cursor | Leq per window, axis `dB SPL` | `scene/leq/history.rs:457` axis, `:636` `strip_readout` | buckets > 1 s = highest; min/max per pixel (`:334`) | **R1**: A and C windows share one `dB SPL` axis (admitted `:453-456`). R2 small: cursor nearest point vs min/max line. |
| run totals | `LAeq total 97.8` | `scene/leq/run.rs:63-101` | whole run | R6: `short_total` reads `total 97.8`. |
| band bars | band LZeq T, caption `band Leq 1/1 oct, dB SPL` | `scene/band_leq.rs:359` `bar`, `band_leq/draw.rs:100,335`, `bar_range` `:48` | per-row own range; no broadband bar | not on the broadband axis (R1/R3 OK). **R5**: `band_leq/summary.rs:40,43` `day ≤ {} dB` from an unrounded f64. |

Elements: **8**.

## 5. Programme family

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| bar number | TP / Type I / II / VU, in dBTP / dBFS / dBu / dB SPL | `scene/programme.rs:101` `number`, `:263` `unit` | VU falls back to TP with a note (`:68`) | R1 OK: the bar spans the 60 dB under full scale and its ticks are round figures in the number's unit (`programme/scale_cols.rs`), a column with its unit at the head before each run of bars on one scale. dB SPL inputs carry no weighting (`programme.rs:268`). In dB SPL a peak is of the peak pressure, 3.01 dB over the sine's RMS level, as the SPL meter's (R6 OK). |
| `max` | daemon hold since reset | `scene/programme.rs:293` | hold | OK. |
| flying peak marker | ballistic peak, no number | `scene/programme.rs:380` `FlyingPeak::update` | app-side hold 1 s, falls 20 dB/s | R3/R7: second, differently ruled hold, unlabelled. |
| true peak | dBTP | `scene/programme.rs:284` | per frame | OK. |
| correlation chip | ±0.00 / `left quiet` | `scene/programme.rs:437` `chip`, `:463` `window_text` | 0.3 / 1 s, gated | OK. |
| loudness bars | LUFS, `target −23` | `scene/programme/bars.rs:114-159`, `meters.rs:122` | M 400 ms / S 3 s; `below −41` | OK (R5 handled; spelling differs, see 9). |
| loudness plate | Int/Mom/Short/max, LRA LU, TP max dBTP | `scene/programme/loudness_plate.rs:282` `text` | gated; waiting/settling | OK. |
| goniometer | relative level | `scene/gonio.rs:108` `landing_intensity`, `programme/gonio_view.rs:22-34` | auto-gain over 30 dB | R3: auto-gain not stated (title `programme.rs:551` gives pair and window only). |

Elements: **8**.

## 6. Dynamics family

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| table / step cells (GR end, overshoot, times, THD, thump) | dB, ms, dB re carrier | `scene/dynamics.rs:488` `value`, `:520` `value_parts` | core analysis; words for can't-tell / below floor (`< floor+6 dB`, `:197`) | R5 OK; R6 spelling (9). |
| `drift` cell | signed dB, 2 dp | `ac2-core/src/dynamics/analyse/step.rs:735`; shown `scene/dynamics.rs:503,523` | gain over **one carrier period ending at `b.end`** (= next burst's first sample, `analyse.rs:813`) re g₀ (pilot-level median before the first burst, `analyse.rs:960-972`) | **R2**: reads −0.8…−2.6 dB where the recording/envelope show −0.15 dB. Every other rest reading keeps p/2 off `b.end` (`step.rs:675, 726`; release points `:321-360`); drift has no guard. Likely mechanism: the window lands on the processor's pre-duck / attack onset for the next, louder burst (grows with the next step's level). *Mechanism unverified*; check: the last step (no next burst, `watch.rs:70`) should read ≈ −0.15. R3: no definition shown. |
| baseline `Moved` | drift vs `2·0.05·τ + 0.1` | `scene/dynamics.rs:626-648` `baselines` | — | inherits drift's fault (false "moved"). |
| envelope plot + cursor | GR dB (positive = reduction), THD | `scene/dynamics/plots.rs:286-298`, `:119` `y_of` | centred boxcar per log-spaced point | **R6**: GR positive-down vs drift signed gain: the same 0.15 dB reads `0.15` and `−0.15`. CLI prints `{:.1} dB` ASCII minus, no `+` (`ac2-cli/src/cmd/dynamics.rs:384, 448-456`) vs scene `Unit::DbRe` (`scene/dynamics.rs:479`). |

**Fixed**: a muted input reads `no signal` (GR end, drift) or `can't tell`, never ±200 dB, a
THD over 0 dB or a time; one silent input no longer fails the run; mains hum is no signal either;
the drift reads wherever it was measured, only the baseline's judgement `can't tell`; a path still 1 dB or more above its baseline after a burst gets no
verdict of gain reduction; recoveries and envelopes end 10 ms before the next burst.

Elements: **4**.

## 7. Walk

| element | quantity / unit | value from | processing | risk |
|---|---|---|---|---|
| progress / average line | counts, `NO AVERAGE · 1 OF 8` | `scene/walk.rs:249` `positions_text`, `:263` `average_text` | daemon average | OK (R7). |
| sweep / move state | text | `scene/walk.rs:121-198` | — | OK. |
| plan scale bar | m | `scene/walk/plan_view.rs:87` | — | OK. |
| room table | EDT/T20 s, C80 dB, D50 %; mean `(n)` + min–max | `scene/room/walk.rs:47` `mean_cell`, `:63` `spread_cell`, legend `:123-140` | mean over positions | OK (R3 stated). |
| sim reflection marks | ms, dB re direct | `scene/room/sim_marks.rs:17-75, 245` | threshold cut | *unverified* against the curve. |

Elements: **5**.

## 8. Math traces

| case | labelled as | value from | risk |
|---|---|---|---|
| spectrum − spectrum (`level difference`) | **SpecMeta with the operand scale (dBFS/SPL) and `level: Tone`** | `ac2d/src/jobs/math/combine.rs:575-584`; meaning `scene/math.rs:56` | **R1/R6** (verified): a level difference is drawn on the dBFS axis; cursor reads `−3.0 dBFS (tone)` instead of `−3.0 dB`. Only the legend tag and expression say "difference". |
| spectrum/RTA math of smoothed operands | `smoothing: None` hard-coded | `combine.rs:583` | R3: result's axis/legend lose the operands' smoothing — whether operands arrive smoothed is *unverified*. |
| spectrum × stored TF (filter) | stays a spectrum, dBFS | `scene/math_drop.rs:111-124` | OK. |
| TF ÷ TF, TF × EQ | `relative`, `cascade`, dB re | `scene/math.rs:56` | OK. |
| mixed scales / levels | operand marked Mismatch, left out; banner | `combine.rs:315-325`; `scene/math.rs:302` | OK on the pane; tree row does not show it (R7, 10). |
| average | `3 of 4 positions · power avg` | `scene/math.rs:285` | OK (R3). |

Elements: **6**. `target_curve*`, `eq*`, `stitch.rs` — *unverified*.

## 9. Shared plates, legends, formatters

`plate.rs` / `legend.rs` only lay out and hit-test; legend text is built per pane
(`scene/tf.rs:227`, `scene/spectrum/legend.rs:73`).

| element | value from | risk |
|---|---|---|
| TF legend row: name, `1/6 oct`, freshness (`scene/time.rs:91`), offset `+3.0 dB` | `scene/tf.rs:227` `legend_entry` | R6: spectrum spells offset `offset +3.0 dB`; R3: TF averaging never tagged. |
| spectrum legend row | `scene/spectrum/legend.rs:73` | R3: no smoothing/averaging/weighting (1.1). |
| dB formatters | `format::db_readout` signed 1 dp (`scene/format.rs:217`); `format::dbfs` signed (`:434`); `scaled_level` (`:444`); `spectrum::level_text` (`spectrum/units.rs:19`); `advice::step_db` 0 dp (`advice.rs:378`); `programme::lufs_text` unsigned; `format::level` unsigned (SPL); CLI dynamics `{:.1}` ASCII | **R6**: the same dBFS level reads `3.0` (SPL pane) and `+3.0 dBFS` (Programme). `format.rs` has **no floor path**: spectrum cursor, peaks, TF cursor, IR cursor and export bypass any floor (R5). |
| % formatters | `distortion::percent_text` 3 sig. fig., max 6 dp (`distortion/reading.rs:47`, shared with CLI); `axis::percent_label`; `health::percent`; CLI capture fill | distortion consistent; 6-dp clamp is the `0.000000 %` path (3.3). |
| floor spellings | `< −72.0 dB` (`distortion/reading.rs:93`, sweep and level steps); `< floor+6 dB` no value (`scene/dynamics.rs:198`, CLI dynamics; the sweep legend's name of the dashed lines); `below −41` (`programme/bars.rs:113`); `—` (noise, `spectrum/harmonics.rs:397`; meters) | **R5/R6**: four spellings, three floor rules. |
| smoothing spellings | `1/6 oct` (`format::smoothing`), `smoothed 1/6 oct` (`meas_list.rs:184`, `trace_list.rs:138`), `tone, 1/6 oct smoothed` (axis), `smoothing 1/6 oct` (`tf.rs:279`), export `1/{f} octave, {m}` (`ac2-traces/src/text/export.rs:33`) | R6. |
| export noise / averaging | `ac2-traces/src/text/export.rs:209` `{level:.1} {unit}`; `:187` `exp τ {} s` unrounded | **R3/R5/R6**: A-weighted noise exported as `dBFS` with no weighting, no `NOISE_DB_MIN` floor (scene shows `—`); τ unrounded vs scene 3 dp (`format.rs:333`). |

Elements: **7**.

## 10. Measurement tree rows

| row | shows | value from | risk |
|---|---|---|---|
| measurement | `running`/`stopped`, hidden, delay, tracking, resolution, smoothing, `avg FIFO 16 frames`, offset | `scene/meas_list.rs:109` `meas_row`, `:58` `state_word` | **R7** (verified): state is only `m.running`; `MeasItem` has no freshness, so a running measurement whose audio stopped, whose data is stale or whose run was refused reads `running` (only cross-rig TF gets a cue). R3: TF averaging not named. Whether the UI adds state outside the scene — *unverified*. |
| math | `math (live)` / `math · stopped` + expression | `scene/meas_list.rs:~640` | R7: left-out operand / NO RESULT only on the banner. |
| stored trace | kind · … · smoothing | `scene/trace_list.rs:~185` `parts(true)` | R3: smoothing, delay, no-data are the first parts dropped when narrow. |
| rig tree | pairing refused for rate | `scene/rig_tree.rs:101` | OK. |

Elements: **4**. Toast-only refusals (`scene/toast.rs`) and `not_measured.rs` wording —
*unverified* against R7's "shown on the pane".

## Risk list

Ranked by how likely the operator reads a wrong number off the screen. 1–7 put a wrong or
contradictory number on screen; 8–14 mislabel a right number; 15+ are precision, spelling
and state gaps.

| # | risk | rule | where |
|---|---|---|---|
| 1 | Smoothed spectrum draws a tone ~15 dB under its level while H1 mark and plate read the true −20.4 dBFS; marks float off the curve | R4, R2 | `ac2d/src/jobs/spectrum.rs:669-678`; `scene/spectrum/harmonics.rs:470-478`; stored `ac2-traces/src/smooth.rs:49` |
| 2 | Dynamics `drift` −0.8…−2.6 dB vs −0.15 dB in the recording; also drives false baseline `Moved` — **fixed**: read over the last carrier period that ends 10 ms before the next burst | R2 | `ac2-core/src/dynamics/analyse/step.rs:735` (no p/2 guard at `b.end`); `scene/dynamics.rs:626-648` |
| 3 | Spectrum math "level difference" drawn and read as `dBFS (tone)` | R1, R6 | `ac2d/src/jobs/math/combine.rs:575-584` |
| 4 | Programme bar and ticks on a dBFS scale beside a dBu / dB SPL number — **fixed**: the ticks are in the number's unit, a column per scale | R1, R2 | `scene/programme/scale_cols.rs`; `scene/programme/meters.rs` |
| 5 | Unsmoothed spectrum: curve, H1 mark and peak rows on the raw bin (≤1.4 dB scallop) vs plate's between-bins estimate | R2 | `ac2d/src/jobs/spectrum.rs:678`; `scene/spectrum/harmonics.rs:523`; `scene/spectrum/peaks.rs:243` |
| 6 | Spectrum cursor reads one column (and the glide target) while the line is per-pixel max between centres: ~0.6 dB | R2 | `scene/spectrum/draw.rs:262-272`; `scene/spectrum.rs:301,377-402` |
| 7 | SPL big number held 0.5–1 s, bar under it live, not marked held | R2, R3 | `scene/spl.rs:55,259` |
| 8 | Spectrograph (2D/3D) of an RTA labelled `(tone)`; smoothed history labelled plain `(tone)`; density rows max not mean | R1, R3, R6 | `ac2-ui/src/state/link.rs:706-714`; `scene/spectrograph.rs:146-158,244-272`; `scene/spectrograph_3d/cursor.rs:36-53` |
| 9 | IR log/ETC: curve clamped to the axis floor, cursor prints the true value down to −200 dB | R2, R5 | `scene/ir.rs:261,541-550`; `scene/ir/peaks.rs:157-160` |
| 10 | Leq history: A and C windows on one `dB SPL` axis | R1 | `scene/leq/history.rs:453-457` |
| 11 | Smoothing not named on the spectrum legend, dropped from narrow/mixed axes, not on TF cursor/extremes; TF averaging never named | R3 | `scene/spectrum/legend.rs:73-99`; `scene/spectrum/units.rs:113-137`; `scene/readout.rs:118` |
| 12 | Align readout is a γ²-weighted RMS/mean, not said | R3 | `scene/align.rs:131`; `ac2-core/src/align.rs:39,51` |
| 13 | Export: A-weighted noise labelled `dBFS`, no floor | R3, R5, R6 | `ac2-traces/src/text/export.rs:209` |
| 14 | Leq limit/allowance text without weighting next to `dB SPL (A)` values — **fixed** | R6 | `scene/leq/columns.rs:350,363`; `scene/leq/tiles.rs:181` |
| 15 | Sweep summary / cursor reference rows `−179.8 dB 0.000000 %`: −∞ floor passes the floor test — **fixed**: a level is a figure only above −144.4 dB, what a 24-bit sample resolves | R5 | `ac2-proto/src/model/sweep.rs:340`; `scene/distortion/reading.rs:47-54,81`; `ac2-cli/src/cmd/ir/summary.rs:138-147` |
| 16 | Level-steps THD a plain number once any order resolves (unresolved dropped); THD+N no floor test — **fixed**: THD needs 6 dB over the summed floors, else it reads as a bound; THD+N has the noise in it, so no floor test: it reads as a bound only under −144.4 dB, what a 24-bit sample resolves | R5, R6 | `ac2-core/src/level_steps.rs:196-209`; `scene/distortion/level_steps.rs:43` |
| 17 | No floor path in shared formatters: spectrum cursor/peaks, TF cursor, IR cursor print any digits | R5 | `scene/format.rs:217,434` |
| 18 | Band Leq summary `day ≤ {} dB` unrounded | R5 | `scene/band_leq/summary.rs:40,43` |
| 19 | Four floor spellings, three floor rules; five smoothing spellings; dB sign conventions differ (SPL unsigned vs Programme signed; GR vs drift sign; CLI ASCII) — **fixed for dynamics**: one text for pane and CLI, `gain drift` says which way it counts; the rest stands | R6 | §9; `scene/dynamics/plots.rs:286-298`; `ac2-cli/src/cmd/dynamics.rs:384` |
| 20 | Tree row reads `running` for stale / audio-stopped / refused; math row hides left-out operands | R7 | `scene/meas_list.rs:58,109,~640` |
| 21 | Flying peak (app hold 1 s, 20 dB/s) unlabelled beside `max`; goniometer auto-gain unstated | R3, R7 | `scene/programme.rs:380`; `scene/gonio.rs:108` |

Element count: Spectrum 22, Transfer 19, Sweep/distortion 15, SPL 8, Programme 8,
Dynamics 4, Walk 5, Math 6, Shared plates/formatters 7, Tree rows 4 — **98**.

### Not verified

- Multi-res vs fixed spectrum engines' smoothing kernels agree.
- RTA band-edge split size; TF/Leq cursor-vs-line gap in pixels.
- TF hold of smoothed or raw data; `smooth_sweep`
  with a −∞ floor.
- Whether spectrum math operands arrive smoothed; `target_curve*`, `eq*`, `stitch.rs`.
- Room sim marks; toast-only refusals and `not_measured.rs` vs R7; UI-side tree-row state.
