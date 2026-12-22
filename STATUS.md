# ac2 — status and where to look

Short orientation; read this instead of the whole of `PLAN.md`. Versions live in the code
(`PROTO_VERSION` in `crates/ac2-proto/src/lib.rs`), not here; what landed when is in
`docs/design/backlog-done.md`.

## Where things stand
- **Current focus (2026-12-22): display truth.** The operator must be able to trust and
  understand every number on every pane and view; today a smoothed spectrum draws a tone
  ~15 dB under its plate value and marks. Rules, plan and proof: `docs/design/display-truth.md`;
  folded-in defects, what is on main, building and queued (spectrum and friction batches
  building; batch 5, the dynamics/steps/sweep family, then one max level replacing the
  bound): `docs/design/backlog.md` top.
- Phases 0–6 (1.0 scope) pass their CI criteria; phase 7 (post-1.0 extras) is in progress.
  Per-phase table with CI and hardware results: `PLAN.md` §9.0.
- Hardware verified on Linux: the `pupu` rig (`docs/rigs/pupu.md`), a Pi 4 kiosk client.
  Windows and macOS: tester guides and builds in `testing/windows/`, `testing/macos/`.
- CI is Linux only; macOS/Windows are frozen until the operator has test machines for them
  (`CLAUDE.md` *Rules*). Rigs run locally built binaries: `docs/rigs/pupu.md` *Deploy log*.
  A session format change on deploy is restored with `ac2 session salvage`; a `rig.json` one
  format version back is upgraded by the daemon at start, the original kept beside it
  (`docs/design/upgrade-versioning.md` §4). The rig meters' logs have a manifest of their own
  (`rig-logs/logs.json`, `ac2-rig-logs` 1, §1), so a session format change leaves them carrying
  on; a `rig-logs` folder of the session format is set aside once as `rig-logs.session-v<N>`.
- Programme metering on the console feed, stages 1–5 landed: input kinds mic / line /
  digital, stereo pairs (mic pairs too: true peak and correlation, no loudness), line
  calibration in dBu (`cal.line`, `stream.inputs`); PPM ballistics, true peak, overs, gated
  correlation, ember goniometer (decay 0.1–2 s), `levels.set` / `levels.reset`; BS.1770-5 /
  R128 loudness per line/digital source (EBU Tech 3341/3342 vectors) and `ac2 levels`; LUFS
  bars and the loudness plate. A Programme pane shows **Meters** (true-peak block, LUFS block,
  correlation strip) or **Goniometer** (square, fills the pane), G steps them, a pair opens
  both panes (PROTO 71, session format 35, rig file 7). A session opens without a reference
  or stimulus (SPL-only rigs). Design: `docs/design/programme-meter.md`, V1–V6, §6.1–§6.3.
- Spare inputs on JACK: extra `ac2:in_K` ports after the physical inputs, never
  auto-connected, metered like any input once the operator routes a source into them; the
  daemon re-makes those routes across its own reopens. Docs: `docs/user-guide.md`
  *Metering other JACK sources*.
- The app paces its own frames (`crates/ac2-ui/src/pace.rs`, no vblank wait), so a blanked
  or absent display no longer drops it to 1 fps (verified on ketunkolo; Pi GLES unverified).
- The app hosts no daemon: it starts the `ac2d` beside it (stopped when it quits, Settings ›
  Connection), one `ac2d` per user by a lock, the simulated rig a spawned
  `ac2d --backend fake --ephemeral`; e2e tests with a daemon are the `ac2-e2e` crate. Design:
  `docs/design/ui-spawns-ac2d.md` (N7); the AppImage and the macOS app bundle carry that `ac2d`.
- **Dynamics measurement** (`docs/design/dynamics.md`) stages 1–2: the programme source, the
  envelope / edge / step analysis, `dynamics.run` and its trace (CSV, session), `ac2 meas new
  dynamics`, `ac2 dynamics run`; the app's Dynamics pane (Steps, Envelopes, Release, Table;
  A/B; `dynamics.table` and on-demand `dynamics.envelope`), form, edit and run (PROTO 97,
  session format 47). A measurement louder than the max level is kept and refused only when
  it runs; `trace.import` reads a chunked upload, so traces of any size round-trip
  (PROTO 98). A run's verdict says from which level it reduces gain and by how much;
  `ac2 dynamics run` prints it and a table of 100 columns per input, every column with
  `--wide`. Stage 3 (repeatability tolerances) open.
- **Generators per measurement** (`docs/design/generator-voices.md`, steps V1a–V9; no trims,
  V10 *Link* and V11 tones not built): each measurement owns its generator, several play at
  once on outputs of their own (an output is one generator's, held until its fade ends; an arm
  waits for that fade); any client commands any generator, the lease only proves a client alive
  (no takeover); `--detach` leaves one playing with no client until stopped or its `--for`
  ends. Sweep, dynamics and level-steps runs are run generators beside the others, one run at a
  time. Each transfer reads the generator feeding the loopback, a spectrum says when several
  tones play (PROTO 131–135). `ac2 gen arm | fire | run | stop | list` by measurement
  (`docs/user-guide.md` *Generators by measurement from the command line*); the app's bar
  follows the focused measurement, armed or playing, with a chip per other generator.
- **Sweeps** (`docs/design/sweep-distortion.md`): a run plays a list of levels, a trace per
  level, a run stopped part-way keeping the levels it finished (PROTO 136, session format 58);
  inputs the operator names as undriven read as crosstalk curves on the measurement input's
  trace (`--crosstalk`, the dialog's crosstalk rows; PROTO 137, session format 59).
  **Level steps** (`docs/design/level-steps.md`), a measurement kind of its own: a sine stepped
  through levels at one or more frequencies, gain, THD and THD+N per step and input, one trace
  per run; `ac2 meas new steps`, `ac2 steps run`, the Sweep / distortion pane against level
  (PROTO 138, session format 60).
- **3D spectrograph** (`docs/design/spectrograph-3d.md`): v1a + v1b landed
  (PROTO 86, session format 42, rig file 10): a fourth spectrum view (G) drawing the
  spectrograph's history as a skyline of spikes, camera on ←/→, PageUp/PageDown, I/O, Home
  and the mouse, the *ice* colour map, Settings › Display › 3D quality. Skyline goldens are
  their own test binary (`ac2-plot --test skyline`, GL in CI). Bloom (v1b) done. x86 / Apple
  desktops only: on the CM4 (V3D) every test passes but Bare is 8–10× over a frame, so V3D
  has no 3D view (G skips it, a layout's 3D pane draws the 2D spectrograph with a note);
  RTX 2070 Full 1.57 ms GPU at 1080p.
  Stereo as a lake mirror: the first live spectrum compared into the pane's measurement
  (**C**) hangs mirrored below the floor, no gap. Spike spacing in five steps, **K** looser /
  **Shift+K** tighter, kept in `ui.toml` (`spike_spacing`). Design doc *Stereo: the lake
  mirror*, `docs/user-guide.md` *3D spectrograph*.
- **Many rigs in one app** (tabs, mixed panes, remote inputs, clocks across PTP
  hosts): `docs/design/multi-rig.md`, decisions N1–N6. Stage 1a (wire and files) landed: a
  daemon keeps its identity in `rig-id`, the hello carries `rig_id` and `name` (`ac2d
  --name` in every mode), every layout pane names its rig (PROTO 72, session format 36, rig
  file 8). Stage 1b landed: the app's state is split into one `RigState` per daemon
  (`AppState.rig` the active one, `background` the others; each owns its link, its events
  and requests carry its `RigId`, `ui.toml` remembers devices per rig), still with one rig.
  Stage 1c landed: Connect… (drop-down or palette) adds a rig, the top-bar drop-down
  switches between them, `ui.toml` remembers the rigs and connects them again at start,
  each rig keeps its own screen across a switch (a dragged-in curve of another rig titled
  `pupu · …`, *unreachable · retrying* / *not connected*), Shift+Esc stops every rig and quit releases them all in parallel. Stage 1d
  landed: the measurement list offers the rig shown's measurements and meters, then those of
  each rig its daemon is paired with, under a heading per rig with its session rate (N8,
  2026-11-19: a rig merely held is the drop-down's; a dragged-in curve whose pairing was removed reads
  *not paired*), a row of a paired rig's dragged onto a pane pins the pane to it (panes have
  no chip), a list row chosen never
  takes another rig's pane, `ui.toml` keeps each pinned pane's rig by id (resolved when that
  rig is held again, any address), and a stored layout reads `ThisRig`/`Rig` panes for the
  rig it belongs to. Stage 2 landed (PROTO 84): the daemon's `clocks` entity (capture clock
  ppm over the last minute, against the disciplined system clock where the backend's stamp
  clock can be read beside it — JACK on Linux, PROTO 85 — else against the computer's own
  clock; the system clock as `adjtimex` states it, *not stated* off Linux), shown per rig on Settings › Connection and by `ac2 status`,
  and a stimulus-bar chip per background rig whose stimulus is armed or playing
  (`▶ kettu −24 dBFS`). Stage 3 landed (PROTO 88, session format 43, rig file 11;
  `docs/design/remote-inputs.md`, timing study `timing-study.md`): a session takes another
  rig's input (`auth admit-rig` on the giving rig, `auth peer-add` and `stream open
  --remote-in RIG:IN` on the taking one, or *Add an input from another rig…* in the app),
  streamed raw per device block and joined at a fixed link offset; per remote rig a clock
  relation (*clocks agree within 2 ppm*, *measuring clocks…*, *CLOCKS NOT LOCKED*, *CLOCKS:
  CAN'T TELL*, never *locked*) on the rig's heading in the measurement list, Settings › Connection › Between rigs and
  `ac2 status`. A transfer function with a remote reference or measurement averages only
  while the clocks agree, else holds its last good result (phase faint) and says why; on
  return its delay is tracked again. The working session owns its remote-input table (slot →
  rig and input) whether or not a stream is open; a session load leaves the open audio I/O
  alone and finds each remote input by rig and input (`remote-inputs.md` §1). Rig acceptance with the operator (§7 there: a cross-rig
  TF on pupu and ketunkolo, then the word clock pull) is open; both rigs run on the Orion's
  word clock / ADAT.
  Proposed, not decided: `docs/design/scale-64io.md` (64 inputs local, remote or both: remote
  audio and timing on demand, full local meters off the fan-out, no limits: load, overload
  and network quality shown, corner cases; eighth revision: owner's decisions all closed
  2026-12-04, one reading of `remote-auto.md` §2.4 awaits confirmation).
  Designed, not built: `docs/design/remote-auto.md` (paired rigs' inputs offered and streamed
  only while used, levels otherwise, the paired rig's own generator driven from the shown rig).
  Tracked clocks stage 1 built (`docs/design/tracked-clocks.md`): a free-running remote
  interface, such as a USB mic, resampled on the taking rig by a clock servo on the capture
  stamps; the rig's heading, pane caption, Connection page and `ac2 status` read *TRACKED
  +7.3 ppm*. Stage 2 (*LOCKED*, a transfer function's delay trimming the resampler) and the
  rig acceptance are open. The operator may state that a paired rig shares this rig's sample
  clock (`ac2 auth peer-shared-clock`, Settings › Connection): that pair's timing is then not
  judged. The link offset widens by itself when remote frames come late, and a cross-rig
  transfer function says its remote input's gaps.
- Open hardware gates (1.0): duplex check and 1 h run on macOS (Windows: done in a VM,
  a real PC and the panel/unplug cases pending, `asio.md` §4c–d), keyboard-only speaker
  tuning per OS, clean install → first measurement < 2 min per OS, signing certificates.

## Pointers by topic
- macOS audio: the `coreaudio` backend over `cahal` (github.com/mkovero/cahal): `docs/design/coreaudio.md`.
- Windows audio: ASIO only over the azo fork, FlexASIO / VB-CABLE in CI: `docs/design/asio.md`.
- Rig monitor (OSC / Art-Net cues from SPL meters kept on the rig): `docs/user-guide.md` *Rig measurements*.
- REW cross-check: `tools/crosscheck`, `docs/rigs/pupu.md`.
- Panes (tiling tree, a measurement's own panes): `PLAN.md` §8.1, `docs/user-guide.md` *Panes: split, close…*.
- Two-system alignment (delay, polarity, summation in an overlap band; Alt+M, `ac2 align`): `docs/design/alignment.md`, `docs/user-guide.md` *Alignment*.
- Power cuts and watchdogs: `docs/design/watchdogs.md`.
- EQ what-if (sets, prediction, console mark, APO text): `docs/design/eq-overlay.md`, `docs/user-guide.md` *EQ what-if*.
- Cursor peak / notch jumps and the mark's Δ / comb readout (Alt+P, Alt+N, Alt+D): `crates/ac2-scene/src/cursor_jump.rs`, `docs/user-guide.md` *Cursor jumps and the mark*.
- Stimulus bar (one row at the window's bottom: state badge, signal **0**, frequency / band / period, level **L** from −50 dBFS, outputs, running time, stop, a chip per other armed or playing generator; remembered per rig in `ui.toml`; not drawn in the stage view, where the level keys do nothing and Space stops a playing generator, never starts one): `crates/ac2-scene/src/stim_bar.rs`, `crates/ac2-ui/src/state/stim_bar.rs`, `crates/ac2-ui/src/view/stim_bar.rs`, `docs/user-guide.md` *Stimulus*.
- Harmonics plate (a fired sine's H1…H10, THD, THD+N on every live spectrum; the bin lock: a sine is sent as typed with `on_bin`, the daemon plays it on a bin of the shortest running spectrum FFT and follows the spectra while it fires, reporting `played` and a `BinLock` per spectrum, `crates/ac2d/src/control/bin_lock.rs`; `ac2 gen sine` locks unless `--as-typed`; in the app the bar's lock item / *Lock sine to FFT bins*, saved with the measurement, text in `crates/ac2-scene/src/bin_lock.rs`; while no sine is read the plate reads the level over the band, rows `20 Hz – 20 kHz` and `A-weighted`, also `ac2 meas noise` and a captured spectrum's `trace show`, PROTO 132): `crates/ac2-scene/src/spectrum/harmonics.rs`, `docs/user-guide.md` *Harmonics of a sine*, *Level over the band*.
- Plates keep their rows on a live reading (operator's rule: no plate changes its row count with the signal, a row without a value stays in its place, dim, reading `—`): the harmonics plate has a row per order, a limit `< …` under the floor and every row kept while the sine is not read (`HarmonicRow.absent`); a peak list has five rows per group and, on a transfer, its comb line, and shows whenever peaks are shown (**P**), with or without peaks (`crates/ac2-scene/src/peak_marks.rs` `list_text`, `list_plate`).
- CLI without keys: `ac2 meas new <kind>` takes the kind first, its help listing that kind's flags; `ac2 tf run` stores one settled transfer capture in one command; `sweep run`, `ir capture` and `dynamics run` play at once with `--now`; `ac2 stream edit` adds or removes spare inputs, remote inputs and stimulus outputs in one reopen, refused while a generator is armed or playing; `status` / `stream status` name the stimulus outputs, loopback and remote inputs; a raised bound (`ac2 gen bound`) reopens the open stream (`docs/user-guide.md` *Command line*).
- A live measurement keeps its stimulus (`MeasConfig.stimulus`, checked in `crates/ac2d/src/control/meas_stimulus.rs`; `ac2 meas new/set --stim …`); the bar follows the focused measurement, armed or playing too, and an edit there applies to that measurement's generator (`crates/ac2-ui/src/state/stim_meas.rs`, `docs/user-guide.md` *A measurement keeps its stimulus*, `docs/design/open-questions.md` N11).

## Where to look
| need | file |
|---|---|
| what to work on next | `docs/design/backlog.md` (open items only) |
| what already landed | `docs/design/backlog-done.md`, `git log` |
| why a decision was made | `docs/design/open-questions.md` (table at top), `docs/design/<topic>.md` |
| scope / architecture | `PLAN.md` — `grep -n '^#' PLAN.md`, then read one section |
| wire format | `docs/protocol.md` — by section, same way |
| user-facing behaviour, keys | `docs/user-guide.md` — by section |
| rig procedures | `docs/rigs/pupu.md` |
