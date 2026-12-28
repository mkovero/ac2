# Display truth: what is on screen can be trusted

The operator reads levels, delays, distortion and timing off the screen to make decisions on
real systems. A view where the curve says one value, the marks another and the plate a third
cannot be used: the operator cannot tell which one is right. This page states the rules every
pane and view keeps, and how they are proved.

## Rules

1. **One axis, one quantity.** Each axis states what it shows (e.g. `dBFS per 1.46 Hz bin
   (tone)`, `dB re reference`, `ms`). Everything drawn against that axis is a value of that
   quantity: curve, marks, cursor, hold lines, targets, compared curves.
2. **Every reading of a point agrees.** At a given x, the drawn curve, the cursor readout, a
   mark placed there and any plate or legend value that names that point read the same value,
   within the drawing's resolution (one pixel, or the stated rounding).
3. **A value from other processing says so.** Smoothed, averaged, held, estimated between
   bins, band-summed: the legend or the plate row names it where the value is shown. A value
   that is not of the axis quantity (a band level, a percentage) carries its own unit and is
   never drawn against the axis.
4. **Tones and noise are different quantities.** A tone's level is independent of the bin
   width; noise per bin is not. Processing that suits one (power-average smoothing for noise)
   must not be applied to the other on the same axis. In tone units a detected tone and its
   harmonics are drawn from the same estimate the plate reads; the floor between them is
   drawn from the bins, smoothed as set.
5. **No false precision.** A value at or below the measurement's floor reads `< x` or
   `can't tell`, never digits beyond what the measurement resolves (no `−179.8 dB`, no
   `0.000000 %`). The floor test is the same in every view that reports the quantity.
6. **The same quantity reads the same everywhere**: same name, unit and rounding in every
   pane, plate, tree row, CLI line and export.
7. **State is visible.** A stopped, stale, refused, not-yet-measured or held value says so
   where it is shown; a refused run is shown on the pane it was meant for, not only in a
   toast.
8. **An event is where it happened.** On a time axis, a sound stands at the time it was heard,
   within the row or point spacing: a value made from a stretch of audio is placed at that
   stretch's effective centre, not at its end or at its arrival in the app. The same event
   stands at the same time in every view with a clock.

## How it is proved

- **Truth matrix** (`display-truth-matrix.md`): every pane × view × element (curve, cursor,
  marks, plate, legend, axis, tree row): the quantity it shows, where its value comes from,
  and which rule could break.
- **Truth tests**, one module per pane family, run on the real daemon (fake backend) into
  `ac2-scene`: known signals (a sine at a known level on and between bins, pink at a known
  density, a known filter, a known delay, a known compressor law) with every element read
  back and compared with each other and with the analytic value (`tools/refgen` where a golden
  vector is needed). A failing test is a defect; the tests stay as guards.
- **Rig check**: the same situations on ketunkolo, one screenshot per view, kept on the
  report page. A defect the operator saw is closed only when the same situation, set up
  again, no longer shows it.
