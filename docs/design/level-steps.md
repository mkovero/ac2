# Level steps: gain, THD and THD+N against level

A measurement kind that steps a sine through a list of levels at one or more frequencies and
stores, for every step and measured input, the gain re the reference, THD and THD+N: the
series a shell loop of `gen sine` and `meas harmonics` calls gave, remembered as one trace.

## Shape

- `MeasKind::LevelSteps { config: LevelStepsConfig }`: reference input, measured inputs (1…8),
  outputs, frequencies (1…8), levels (2…32, play order), dwell (0.5…30 s). Settings only, a
  run kind beside sweep and dynamics: nothing plays until `level_steps.run`; one run at a time
  across the three.
- Each run is one trace (`TraceKind::LevelSteps`) under the measurement, holding a table per
  measured input (`LevelStepsData`). A run that ends early (stop, lease end, stream closed,
  dropout) keeps its finished steps as a trace marked incomplete (`planned` > steps read).
- CLI: `ac2 meas new steps …`, `ac2 steps run M [--now] [--wide] [--json]`; the trace exports
  as CSV with the table in its header lines.

## Playing and reading

- Every level is admitted against the maximum and the output limit before anything plays; a
  list with one refused level is refused whole.
- The daemon's control thread drives the steps. Frequency outer, level inner. A level change
  within a frequency is the output mixer's level ramp (`set_level`, 20 ms), never a step in the
  waveform; a new frequency is a new sine (the slot's fade out and in).
- Each step is read from the sample at which its change has reached the inputs: the stream's
  stated round trip (input + output frames, plus the link offset for another rig's input) plus
  the ramp. From there the job reads `dwell` seconds into a fresh analysis that averages every
  frame of the dwell, so no audio of the step before is in the reading. The wait is the
  stream's own latency and the ramp, not a fixed sleep.
- The analysis is the harmonics plate's: an `n`-point Hann FFT (the largest power of two in
  4096…65536 fitting four times in the dwell), `read_harmonics` (2nd…10th) on the averaged
  periodogram for THD, the `thdn` sine fit for THD+N, both summed over `thdn::band`. Each
  frequency is played on a bin of that FFT; another rig's input is on its own clock, so no bin
  lock holds there and the stored input says so (`remote`).
- Levels read are on the scale levels are played on (0 dBFS is a full-scale sine). `clipped`
  marks a step in which a sample of the input came within 0.01 dB of full scale, as the input
  meters call clipping. No verdict on linearity or clipping is drawn.

## Why control-driven steps

A programme source with sample-exact boundaries was the first idea. Driving the steps through
the existing level path keeps the output's one level guard and ramp in charge of every change,
and reading from the stated latency on makes the step boundary exact enough: the reading is
an average over the whole dwell, which starts only once the ramp has reached the inputs.

## App

Ctrl+M lists the kind (no key of its own); its dialog follows the dynamics dialog
(reference, measured inputs, outputs, frequencies, levels, dwell 1/2/4/8 s, name). The
measurement opens in the Sweep / distortion pane (no pane kind of its own, no layout field):
level on a linear x axis, gain above, THD and THD+N below, one curve set per input ×
frequency, points joined, a figure within the noise a hollow point at its bound. The pane's
keys are their own scope (`level_steps`): G/Shift+G curves ↔ the CLI's table (one text
source, `ac2_scene::distortion::level_steps::table`), ←/→ a level cursor, V/Shift+V the
runs; the curves/table choice and the cursor are per pane and not saved. Space arms the
measurement's own generator at the highest level and first frequency, Enter sends
`level_steps.run`, Esc stops (finished steps kept, incomplete). The stimulus bar shows a
run's list of levels read-only, as for a sweep of several levels.
