# Master rack test: the steps, in the app and in the CLI

Run on ketunkolo; the rack returns through pupu. L = `out 5` → `pupu in 5`, R = `out 6` → `pupu in 6`.
The rack itself and what is known of it: [`master-rack.md`](master-rack.md). Both ways were run on the
rack on 2026-12-22 and agree; the numbers below are from those runs.

**About 20 min in the app, 10 min in the CLI.** The app is better for looking and comparing, the CLI for
repeating the same test the same way.

## Before you start

- **Speakers off.** Steps 3 and 6 play up to 0 dBFS.
- Pause the music player: it shares outputs 5 and 6.
- Write down EQ, balance, pan and limiter. The rack stores nothing, and those settings are the result.
- **Stop the sound at any time:** Shift+Esc in the app, Ctrl-C in the CLI or `ac2 gen stop` in another terminal.
- In an app dialog: ↑/↓ row, ←/→ value, Space opens a list of inputs or outputs, Enter creates. Read the name in
  the row; do not count key presses, the lists differ.
- Space arms, Enter plays. Look at the outputs and the level in the bar in between.

## First: the operator raises the max level

Done by the operator, by hand, for this test only; an agent or a script does not do it. Nothing armed or playing.

| App | CLI |
|---|---|
| Shift+O, bottom of the page. **Max level**: click, `0` Enter, `0` Enter. Esc. | `ac2 gen max-level 0dbfs --confirm 0dbfs` |

**Good:** the bar says `max 0.0 dBFS`. It stays there, over a restart too, until the last step.

## 0. New session, audio

| App | CLI |
|---|---|
| Alt+S, Enter: *New session*. Save the old one if asked. | `ac2 session save-as "old name"` if `ac2 session status` says unsaved, then `ac2 session new` |
| Audio I/O page: in 1–8; out 5 and 6 as `stimulus` **and** `source`; `pupu in 5` and `in 6` from *Add an input from another rig*; spare inputs 0. Enter. | `ac2 stream open --backend jack --in 1-8 --outputs 6 --stimulus 5,6 --out-source 5,6 --remote-in pupu:5 --remote-in pupu:6` |
| Name it when saving (step 8). | `ac2 session save-as "rack DATE EQ off pan right"` |

**Good:** both pupu inputs are streaming.

## 1. Is the path right?

| App | CLI |
|---|---|
| Signal *Sine*, level `-40`, outputs: only out 5. Space, Enter, read the *Inputs* meters, Space. Then only out 6. | `ac2 gen sine --freq 1khz --level -40dbfs --out 5 --for 6s`, and `ac2 levels` in another terminal meanwhile. Then `--out 6`. |

**Good:** out 5 raises only `pupu in 5` (−61.5 dBTP), out 6 only `pupu in 6` (−58.2). The other stays near −93.
**If not:** stop. Something is not connected, and step 3 would play up to 0 dBFS into it.

## 2. Noise, nothing playing

| App | CLI |
|---|---|
| Ctrl+M, *Spectrum*. Input `pupu in 5`, name `Noise-L`, window *Blackman-Harris*, averaging *FIFO 32*, Enter. The same for R; only input and name change. | `ac2 meas new spectrum --name "Noise L" --input pupu:5 --window bh4 --average fifo:32 --start`, the same for R with `pupu:6` |
| After 10 s write down *20 Hz – 20 kHz*. Ctrl+1 stores the curve, S stops. | `ac2 meas noise "Noise L"`, `ac2 trace capture "Noise L" --name "Noise L"`, `ac2 meas stop "Noise L"` |

**Good:** L −107.6, R −108.2 dBFS.
**If higher:** look for a hum line in the spectrum.

## 3. Level steps: gain, distortion, limiter threshold

| App | CLI |
|---|---|
| Ctrl+M, *Level steps*. Reference `out 5` (the output follows), measurement `pupu in 5`, levels `-60 -54 -48 -42 -36 -30 -24 -18 -12 -6 0`, name `Steps-L`, Enter. | `ac2 meas new steps --name "Steps L" --ref out5 --meas pupu:5 --out 5 --freq 1khz --levels -60dbfs,-54dbfs,-48dbfs,-42dbfs,-36dbfs,-30dbfs,-24dbfs,-18dbfs,-12dbfs,-6dbfs,0dbfs` |
| Space, Enter. 25 s. G shows the table. | `ac2 steps run "Steps L" --now --name "Steps L 1"` |
| **Wait 10 s**, then R with `out 6`, `pupu in 6`. | the same |

**Good:** `gain … dB at every level (within 0.1 dB)`: nothing limits up to 0 dBFS.
**Limiting:** the gain column starts to fall. The level where it does is the threshold.
**A first step 1–3 dB low:** the limiter was still releasing from the other channel. Wait and run again.

## 4. Transfer: frequency response and phase

| App | CLI |
|---|---|
| Ctrl+M, *Transfer*. Reference `out 5`, measurement `pupu in 5`, name `TF-L`, LF window **4 s**, Enter. | `ac2 meas new tf --name "TF L" --ref out5 --meas pupu:5 --resolution 1/48 --long-lf --stim pink --stim-level -20dbfs --stim-out 5` |
| Bar: signal *Pink*, level `-20` (a new transfer starts from the last sine). | in the line above |
| Space, Enter. When it has settled: X finds the delay. Wait until it has settled again, about 20 s. With the 1 s LF window the line below about 70 Hz stays broken however long you wait. Ctrl+1 while it still plays. Space. | `ac2 tf run "TF L" --name "TF L pink -20"` does all of it |

**Good:** flat, coherence 1.00, phase near ±180° (this rack), delay about 8.8 ms and the same for L and R.
The delay moves up to about 0.1 ms each time the audio is opened, and it was 7.4–7.5 ms until 12-20 (one audio
buffer less, cause not known yet). L against R is not affected: both move together.

## 5. Sweep: distortion over frequency, crosstalk

| App | CLI |
|---|---|
| Shift+S. Reference `out 5`, measurement `pupu in 5`, crosstalk `pupu in 6`, level `-30, -20, -10`, to `40k`, duration 10 s, name `Sweep-L`, Enter. | `ac2 meas new sweep --name "Sweep L" --ref out5 --meas pupu:5 --crosstalk pupu:6 --out 5 --level -30dbfs,-20dbfs,-10dbfs --from 20hz --to 40khz --duration 10s` |
| Space, Enter. 45 s for three levels. Wait 10 s before R. | `ac2 sweep run "Sweep L" --now --name "Sweep L"` |

**Good:** the response as in step 4; the harmonics above the grey noise area; crosstalk far below.
`<` means: weaker than can be measured here, and not more than the number.
**"audio was lost during the sweep":** run it again and use the new run.

## 6. Dynamics: does it limit, how fast

| App | CLI |
|---|---|
| Ctrl+M, *Dynamics*. Reference `out 5`, measurement `pupu in 5`, pilot `-30`, bursts `-20, -10, 0`, lengths `10ms, 100ms, 1s`, name `Dyn-L`, Enter. | `ac2 meas new dynamics --name "Dyn L" --ref out5 --meas pupu:5 --out 5 --carrier 1khz --pilot -30dbfs --bursts -20dbfs,-10dbfs,0dbfs --durations 10ms,100ms,1s --rest-max 10s` |
| Space, Enter. 25 s; longer when it limits. G steps through the views. | `ac2 dynamics run "Dyn L" --now --name "Dyn L 1"` |

**Good:** the same answer as step 3: `no gain reduction at any level`, or `gain reduction from … dBFS up`.
**Do not trust it** when *gain drift* is several dB, or the times read `can't tell`.

The rest makes no sound: the operator can do the last step (*Last: the operator puts the max level back*) now.

## 7. Compare

| App | CLI |
|---|---|
| L with R: click the stored TF-L curve, C, pick TF-R's, Enter, Esc. A hides the live curves. Click in the plot to read both. | `ac2 math new "TF L pink -20 / TF R pink -20" --name "L vs R"`, `ac2 meas start "L vs R"`, `ac2 trace capture "L vs R" --name "L vs R"`, `ac2 trace show "L vs R" --data` |
| Sweep, dynamics: the same with C. For a sweep, click the R level you want first. | – |
| Level steps: not on one plot; read the two tables. | the same |
| An older test: Ctrl+K `import trace`, its CSV; then Shift+F2 moves it under a measurement. | `ac2 trace import FILE.csv --name "older L"`, then `math` as above |

**Good:** L minus R is one number at every frequency (the pan), equal to the gain difference in step 3.

## 8. Save, export, reopen

| App | CLI |
|---|---|
| Alt+S, *Save as*, a name without a comma. | `ac2 session save` |
| Per curve: click it, Ctrl+K `export trace`, full file name, Enter. The folder is remembered. | `ac2 trace list`, then `ac2 trace export "Steps L 1" --csv steps-L.csv` per curve |
| Alt+S, *New*, then the session under *Recent*. | `ac2 session new`, `ac2 session load "NAME"` |

**Good:** the same number of measurements and curves, and the same numbers as before.
The session holds everything; the CSV files are for other programs.

## Last: the operator puts the max level back, also when you stop early

| App | CLI |
|---|---|
| Shift+Esc. Shift+O, bottom, **Max level**: click, `-10` Enter. | `ac2 gen stop`, `ac2 gen max-level -10dbfs` |

**Good:** `max −10.0 dBFS`. Restarting ac2d does **not** put it back: 0 dBFS stays until it is lowered here.

## Results, 2026-12-22

EQ off, balance off, pan a bit right, limiter pot as the owner left it; fader and LINE GAIN not noted.

| | CLI L | CLI R | App L | App R |
|---|---|---|---|---|
| Noise 20 Hz – 20 kHz, dBFS | −107.6 | −108.2 | −107.6 | −108.0 |
| Gain at 1 kHz, dB | −21.7 | −18.3 | −21.7 | −18.3 |
| Limiting up to 0 dBFS | none | none | none | none |
| THD, 1 kHz at −12 dBFS, dB | −69.2 | −75.1 | −70.7 | −74.8 |
| THD, 1 kHz at 0 dBFS, dB | −60.2 | −58.3 | −60.4 | −58.2 |
| Sweep THD, 1 kHz at −20 dBFS, dB | −72.7 | −77.4 | −74.6 | −78.0 |
| Sweep THD, 1 kHz at −10 dBFS, dB | −70.6 | −74.0 | −70.8 | −74.9 |
| Crosstalk into the other channel, 1 kHz, dB | −56.8 | −64.1 | −56.5 | −63.5 |
| Dynamics, up to 0 dBFS | no gain reduction | no gain reduction | no gain reduction | no gain reduction |

- **L is 3.4 dB below R, the same from 31 Hz to 16 kHz within 0.05 dB**: the pan, a level offset without
  a change of tone.
- Distortion rises at exactly 0 dBFS, on both channels and in both tests.
- Crosstalk is dB re the played channel's own output, as measured; the pan raises L→R and lowers R→L.
- The limiter's threshold is above 0 dBFS in at this pot setting; where, this test cannot say.

### Do the levels wander? 2026-12-23, 3 h of pink noise

Same settings as above. Pink noise on out 5 and 6, 23:26–02:25 UTC, level in band 20 Hz – 20 kHz re the digital
output, 22 s averages; DAC OUT L was also patched to pupu in 3, past the rack.

| | mean, dB | all readings, dB | 5-minute means, dB |
|---|---|---|---|
| L | −21.78 | −21.96 … −21.61 | −21.81 … −21.75 |
| R | −18.32 | −18.51 … −18.14 | −18.34 … −18.31 |
| DAC, no rack | +1.28 | +1.19 … +1.38 | +1.27 … +1.29 |
| L minus R | −3.46 | −3.55 … −3.36 | −3.47 … −3.44 |

- No wander. The spread of single readings is the noise and the reading, not the rack.
- No limiting: −40, −30, −24, −18, −16 and −13 dBFS in random order gave the same gain within 0.04 dB, and so did
  L alone and R alone at −30 and −13. −12.55 dBFS is the highest pink noise ac2 plays without clipping.
- **If nothing arrives at all**, look at `ac2 levels` twice: inputs 1–8 that read exactly the same both times mean
  JACK on ketunkolo is stuck (seen three times 2026-12-22 and 23, cause open). First let `~/ac2-test/freeze-watch.py`
  finish saving the card's state (its `freeze-watch.log` says so): a restart destroys that evidence. Then
  `systemctl --user restart jackd`, skip the first seconds, run `python3 ~/.local/state/bbfpro-replay/rep2.py` three
  or four times (`lag64 frac 0.0000` is good), and open the audio again.

### VU meters and the pan pot, 2026-12-23

Pink noise at −20 dBFS, speakers off.

| | R minus L, dB |
|---|---|
| Before, no VU meters (3 h run above) | +3.46 |
| VU meters on DAC OUT | +3.43 |
| Pan switched out, as it looked (10 s) | +0.08 |
| Pan pot cleaned, set back by eye, 70 s | **+3.42** (3.38 … 3.45) |

- **The VU meters do not change the balance.**
- **+3.42 dB is the reference from now on.** Before cleaning, the pot's left end had visible faults; after it, the
  travel looked clean. Whether the occasional jump is gone needs a long run, not done yet.
- EQ pots are not cleaned yet. Heard or seen bad by the owner: bass frequency (R), gain 4 (partly on R), gain 3
  at its left end.
- 2026-12-24: EQ pot cleaning started, the strip's front panel is off. The pots' keyed nuts are stuck, probably in part
  by the panel's original glue; a drop of acetone did not loosen them. No pot is reported out or cleaned yet.
- 2026-12-31: the owner has put the pots back together and measured them electrically, out of the rack (readings not
  noted here). The strip goes back into the rack in 2027; the EQ left/right measurement with sound waits for that.

### Against earlier runs

1 kHz level steps, CLI values. 12-14 had the EQ on. The 12-22 00:50 run had the EQ off and the new threshold pot,
at the first of its positions that did not limit.

| | 12-14 | 12-22 00:50 | 12-22 13:50 |
|---|---|---|---|
| Gain L / R, dB | −28.2 / −25.6 | −20.4 / −18.4 | −21.7 / −18.3 |
| L − R, dB | −2.6 | −2.1 | −3.4 |
| THD L at −24 / −12 / 0 dBFS, dB | −73.0 / −74.7 / −62.2 | −86.2 / −89.5 / −62.3 | −71.8 / −69.2 / −60.2 |
| THD R at −24 / −12 / 0 dBFS, dB | −73.3 / −77.8 / −58.8 | −86.6 / −79.3 / −58.4 | −78.9 / −75.1 / −58.3 |

- L's distortion at −12 dBFS in was −69 to −78 dB in nearly every run that was not limiting; the −89.5 dB of 00:50 is
  the exception, not the normal value. It rose through that night (−89.5, −77.5, −73.5, −72.6 dB in 7 minutes) while
  the threshold pot was moved, so the pot and time cannot be told apart. It is second harmonic (−70.7 dB at −10 dBFS
  in, the third −89 dB), and it moved up to 2.5 dB between two runs 12 minutes apart on 12-22.
- L's gain moved from −20.4 (00:49) to −19.4 (01:31) to −21.7 dB (13:50); R stayed within 0.1 dB. The cause is open:
  only L moving is not what a pan alone is expected to do.
- Below about −30 dBFS in, THD reads a residue of −118 to −130 dBFS at pupu's inputs that is there in some runs
  (12-14, 12-20 until 04:27, 12-22 daytime) and about 10 dB lower in others (12-20 from 06:36, the night of 12-22).
  It has the same level whatever the rack's gain, so it is not rack distortion. Judge the rack's THD from −24 dBFS up.
- L into R crosstalk at 3 kHz is −55.5 dB (12-14: −58.1), at 1 kHz unchanged at −56.5. R into L is −63.5 dB at 1 kHz.
- Response, L and R, is within 0.1 dB of the night run from 20 Hz to 20 kHz.
