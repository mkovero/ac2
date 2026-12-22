# Backlog

Work found in use, not yet scheduled into a phase. Newest first. When an item lands, move it
to `backlog-done.md` as one line with the commit.

## Display truth (2026-12-22): every number on screen trusted, in every view

Owner, on a smoothed spectrum of a 1 kHz sine where the plate read H1 −20.4 dBFS, the marks
sat at −20 and the curve peaked at −35: "how I should be able to tell correct value from graph
when legend says one, graph another and harmonics markers third?" and "I need to be able trust
what I see on the screen and understand it. on every measurement type and view pane."
Freeze item 32 (12-12) had reported the same; its fixes (53d3e5352, 9e293a03e, 0f0e63671)
moved the readout and the marks and left the curve. The rules and the plan are in
`display-truth.md`: truth matrix (every pane × view × element), truth tests per pane family
on the real daemon with known signals, fixes per family closed only by those tests and the
same situation on the rig, then a rig check page. A defect the owner saw is closed only when
the same situation, set up again, no longer shows it.

Folded in (each a display-truth defect):
- Spectrum tone under smoothing drawn ~15 dB low; raw bin peak up to ~1.4 dB under the
  plate's between-bins estimate (Hann). Decided shape: tones and harmonics drawn from the
  plate's estimate, the floor between them from the bins, smoothed as set.
- Smoothing against readouts in the other views (transfer, RTA, …): never checked.
- Cursor between column centres reads ~0.6 dB off.
- Dynamics `drift` with peak onset reads −0.8…−2.6 dB where the recording shows −0.15 dB
  (noted 2026-11-20, never in this backlog).
- Level-steps THD at the floor printed as plain numbers where the sweep marks `<`; the two
  floor tests differ.
- Sweep summary prints `max reference H3 −179.8 dB 0.000000 %`.

Found lost by the 12-22 check of every owner finding (about 70 of ~90 landed; these did not),
friction, after display truth:
- A refused dynamics run shows only as a toast; the pane still says "no run yet".
- `ac2 trace show` cannot print a stored dynamics or level-steps table.
- The output list starts at out 1 and hides out 6 below the fold.
- Dialog rows that appear or vanish (Output 3, Crosstalk 2) shift the Down count.
- Sweep durations: no 10 s step (6 s, then 12 s).
Need a design choice first: a silent loopback between generator runs reads only "needs a
stimulus" and the app shows nothing; no view shows whether a spare input is fed; "below the
input's own floor" when the noise equals an unused input's floor (item 17); a sweep on a
remote mic takes its curve from this rig's input table. To check on the rig: the capture-key
hint (now built from the key table).

Where it stands, 2026-12-22 ~04:00 UTC:
- **On main 44c6eddcc, Linux CI running, not yet deployed:** batch 7 (app navigation: Ctrl+K
  finds measurements and traces by name and Enter acts as a row click; another rig's branch
  starts folded the first time the app lists it, never the rig shown; a compared curve's row
  changes no pane; K sets the smoothing of every shown curve of the pane, hidden ones left
  alone, the legend names smoothings that differ) and batch 4 (Settings › Audio I/O bound row,
  typed twice; a transfer's tree row and title say averaging, then settled; the sweep pane
  shows its run summary and the dynamics pane each verdict). Two review rounds each. Round 1
  of batch 7 found folding the shown rig made the tree two headings and no rows again (fixed);
  batch 4's toast called a lost answer "bound not changed" though the daemon may have raised
  it (now "not confirmed"). N5 (tone under smoothing) moved into the spectrum family below;
  N6 (level axis left on the floor after pink → sine) not reproduced off the rig.
- **Building:** spectrum family (`truth-f1`: tests first with known sines between and on bins,
  then tones and harmonics drawn from the plate's estimate, cursor and peaks reading what is
  drawn, smoothing named in every legend, RTA history not labelled tone, math difference in dB,
  floor path in the shared formatters); friction batch (`friction-b8`: the five lost items
  above, the "input 16390" text that should say out 5 and how to add it, and three leftovers
  from batch 7's review).
- **Queued, in order:** batch 5 (dialogs keep last-used settings per kind, one input order
  everywhere, Output 2 no longer prefilled with out 6, Connection page grouped with a visible
  shared-clock control and an audit of settings with no visible control, repros of the
  Levels field focus and the CLOCK DRIFT banner on a pair stated to share a clock); dynamics /
  level steps / sweep floor family (`F2`: drift's missing guard at the next burst, a −∞ floor
  passing the floor test, one floor rule and spelling); then **one max level** (below).
  Each batch is done only after a non-emitting UX test on the ketunkolo app shows the seen
  situation gone (owner, 12-22); anything emitting needs the owner's permission.
- **One max level (owner decided 12-22):** "I don't understand two different limits" and
  "normal user does not necessarily know anything about daemon, or its flags, so the max limit
  should be the one that is set from settings audio io page." Since item 21 any paired client
  could raise the bound, so it protected nothing the max level did not. Plan: remove the
  bound and `ac2d --max-level`; one stored max level per rig set on Settings › Audio I/O (new
  rig −50 dBFS, raise typed twice and refused while anything plays, lower applies at once),
  one CLI command `ac2 gen max-level`, who changed it named in words a person knows. Wire and
  rig.json change; ~5–6 h builder. Replaces batch 4's bound row; hosts set once after deploy
  (pupu −20, ketunkolo −10).
- **Challenges:** fixes earlier closed against a narrower restatement of what the owner saw
  (freeze item 32 moved marks only), so briefs now quote the owner and acceptance is the same
  situation reproduced. Several owner findings were lost between batches (the audit above);
  the backlog is the single list. Two builders share one machine, so test runs under load
  show timing flakes (one CLI and one e2e flake on 12-22, both passed on rerun); a real
  failure (an e2e test that dragged a row from a branch batch 7 now folds) was told apart by
  rerunning alone. Snapshot images conflict whenever two app batches merge; they are
  regenerated on the merged code.
- **Owner questions open:** measurement tree default (owner: "should not be collapsed by
  default imo"); keep, remove or hide the A-weighted dBFS row.

## Rack batch rerun (2026-12-14): where the work stands

The rack batch (generators per measurement, level steps, sweep levels, noise rows, CLI runs
without keys, issues #31–#37) is on main and on all four hosts (`docs/rigs/pupu.md` *Deploy
log*, 36934b8b). Rerun set: stream, noise, level steps, transfer, sweep with levels,
dynamics, save, on ketunkolo out 5/6 → rack → pupu in 5/6.

- **CLI-only pass: done**, 5 min 32 s, every step in `ac2` commands typed one at a time; only
  the transfer reference came from outside ac2 (JACK link). Numbers within 0.4 dB of
  2026-12-13.
- **App-only pass: stopped part-way** (stream built in the app, noise rows read: L −107.5 /
  A −110.0, R −108.1 / A −110.5 dBFS; level steps begun). To be run again in full.
- **Built, on branch `rack-batch2`, not on main, no CI run yet:** `ac2 stream edit` changes
  every setting `stream open` sets except the backend; `ac2 tf run` waits when a measurement
  that ran with a silent reference still shows its no-reference banner at the start (it
  refused within a second on the rig).
- **Begun, unfinished, local branch `rb-silent` (one WIP commit, not compiled as a whole):**
  level steps, sweep and dynamics recognise an input that does not carry the stimulus: not
  measured, reason naming input and stimulus, nothing stored, generator released; a
  level-steps row under the noise says so and the run goes on. Seen on the rig with a dead
  chain: `steps run` printed gains of −79 … −141 dB, `sweep run` stored arrivals of 214, 459
  and 152 ms and "max H4 +14.3 dB", `dynamics run` failed with "pilot is not below
  threshold".
- **Remote outputs** (`remote-outputs.md`): designed, decisions and two open questions
  there; not built.
- **Seen in the CLI pass, not acted on:** `meas noise` says "settling false" 4 s after the
  start though 32 averages of 65536 samples need about 22 s; the level-steps table prints
  floor-limited THD as plain numbers where the sweep marks them "<"; the sweep summary
  prints "max reference H3 −179.8 dB 0.000000 %"; the dynamics delay (7.474 ms) differs from
  the finder's (7.536 ms) with no word on why; no view shows whether a spare input is fed.
- **Rig note:** ketunkolo's outputs 5/6 passed nothing until `jackd` and PipeWire were
  restarted there (2026-12-14 18:25 UTC); ac2 emitted and JACK was linked throughout.

## Remote outputs, left after review round 3 (2026-12-20)

- A session load while an audio reopen attempt is in flight (recovery `Phase::Opening`) loses
  the output sources it adds: the attempt installs the config it cloned before the load.
- A rig whose name begins with `outN` prints (`Display`, `remote_name`) unquoted, so the printed
  name reads back as an output plus another input; a `"` inside a space-separated list part is
  not refused.
- Tests: refusals read from the recovery stream (load while stopped); the stopped-load test
  relies on the first 1 s backoff not elapsing.

## Master-rack chain run (2026-12-11), open after the feature freeze

Items found by measuring the master rack across two rigs; the fixes landed in batches deployed
2026-12-13 (`docs/rigs/pupu.md` *Deploy log*). Open:

- **Held as features:** (the generator signal as a reference without a cable, and a
  measurement's stimulus playing on a paired rig: now `remote-outputs.md`); absolute level in dBu from a known input
  full scale; dynamic range readout; polarity self-check of a rig's own DA→AD path.
- **A sweep on a remote mic reads its calibration curve from this rig's own input table**
  (`control/sweeps.rs`), so its level is not to be trusted yet.
- **Sweep and dynamics on a remote input: placement by the clock is checked at the start
  only.** A relation lost during the run ends it only when it shows as a gap, slip or switch
  of the column. Not proven with sound: the fake rigs share no air, so the tests show the
  window and alignment on a local input read through the joined feed.
- **The status line keeps the link offset the stream opened with** after late frames widened
  it (ketunkolo 2026-12-13 18:36 UTC: widened to 10.7 ms in the log, "link offset 9 ms" shown).
- **Trace capture's "no longer renewed" rule** does not look at a math trace's stale operand,
  and with programme as the reference a pause longer than the averaging span refuses the
  capture.
- **An uncabled loopback between generator runs** reads "needs a stimulus" in `status`, not
  "returns nothing"; the app shows neither.
- **JACK ports are taken by position among all physical ports**: a second client with
  physical ports would shift "output k". Not live on the rigs (only `system` has them).

## Programme metering (design `programme-meter.md`)

- **Programme pane polish.** The goniometer frames arrive with the session's input meters whether or not a
  Programme pane shows them (`session/` prefix), a separate subscription would spare the
  bandwidth on a rig with many pairs; *both quiet* never shows (the wire names one quiet
  side, the left first).

## Band Leq (design `band-leq.md`)

- **The daemon drops a frame that fails to encode without a word.** With 22 band windows the
  `band_leq` frame meta passed the old 1 KiB header cap and no band frame arrived, with
  nothing in the log (cap now 8 KiB, `MAX_HEADER_BYTES`). Log once per stream and job when an
  encode or send fails.
- **Predicted window only from a preset**: its length and day/night LAeq limits are not
  settable in the dialog or `spl bands set`.
- **No per-band warn margin beyond the window's own**; a range added with "+ range…" copies
  one margin to every band.
- **+ / − are mouse-only in the dialog**; keys are Insert / Shift+Insert / Delete. Arrows in
  the Band column shift a little with the label width ("31.5 Hz" vs "20 Hz"), as in the Leq rows.
- **Transfer step**: per-band numbers are a text wall (a table would read better); typing an
  estimated attenuation is CLI-only (`ac2 spl bands estimate`).
- **Band history view** (per-band Leq over time from the band log); recorder file-time marks
  for transfer spans; spans of a fast-pace replay.
- **`ac2-core` comments still say "dwelling"** (`band_leq.rs`; never shown to users, the UI
  names the operator's place).

## Protocol tidy-up

- **`EssSpec.fade_in` is mostly dead on the wire.** The sweep starts below the asked band at
  a rising level, and that extension is the fade-in; the field may still act only where no
  lower start fits. Drop it from `EssSpec` or state where it applies, in the same
  `PROTO_VERSION` bump as the next sweep wire change.

## Performance and platforms

Targets: laptops with integrated GPUs on battery, and a Pi 4 class daemon for SPL (PLAN
§12 decision 4). Measured numbers: PLAN §9.0.

- **ac2d holds 666 MB with four transfer measurements** (54 MB with SPL + spectrum only;
  phase 1 run on pupu, `docs/rigs/pupu.md`). Stable over the hour, so not a leak, but large
  for a Pi 4 class daemon: account for the MTW ladders' buffers (and the 65536-point
  spectrum) per job.
- **Audio continuity is not in `ac2 status`**: the xrun count since the session opened, the
  callback load and host CPU reach clients in the keepalive and the app's top bar, but the
  CLI prints none of them, and capture discontinuities are still only logged (`capture
  discontinuity at sample …`). The keepalive's health plus a discontinuity count (and the
  last one's time) in `status` / `--json` would make the 24 h check (`docs/rigs/pupu.md`) one
  command. Memory over time is likewise only a `/proc` sample.
- **Core Audio backend** (`coreaudio.md`, decision H1): stages (a)–(c) built: `coreaudio`
  is the only macOS backend (cpal removed), exact on BlackHole CI (§12, *Settled on CI*),
  Audio MIDI Setup behind P, only the used input streams on. Not yet verified with an audio
  interface. Next: the tester round on the next build (`testing/macos/README.md`, Tests 1–5
  and Test 6: stated vs measured latency, replug object id, rate change, stream usage on a
  multi-stream interface).
- **Per-cycle out − in check against the stated latency in `coreaudio_host`**: a VM overload
  put one impulse 256 frames early; that block was flagged `XRUN | DISCONTINUITY`
  (`coreaudio.md` §12, *Settled on CI*). Today only `coreaudio-loop` sets such round trips
  apart; the engine should check each cycle's output placement against the stated latency
  and flag a cycle that differs.
- **App Nap**: the macOS hand-off timer is not coalesced (kqueue `NOTE_CRITICAL`), but a
  hidden app on battery may still be App Napped; whether that also throttles the `ac2d` the
  app starts beside it (a separate process, `crates/ac2-ui/src/spawn.rs`) is not measured.
  Needs an activity assertion while a session is open.
- **The UI redraws the whole window per data frame**: under a software renderer, 4 live
  measurements cost ≈ 1.7 cores, SPL only ≈ 1.3 (egui has no damage regions). Not measured
  on a real laptop iGPU (PLAN §8.3 frame-time target).
- **Frame size on slow links**: frames are packed (`docs/design/wire-slim.md`): a `tf` frame
  ≈ 2.4 KB, a heavy tuning session ≈ 3.2 Mbit/s at 60 fps. Further cuts listed there.
- **Delay finder full searches run on the transfer job's thread**: every 2 s while tracking,
  about 33 ms on a desktop core, likely 150–250 ms on a Pi; `detect_period` is ~60 % of it.
- **A weighting could reuse the C filter** (A = C + one more section): two biquads per
  sample saved on the SPL path.
- **Pi 4 B**: runs the kiosk (`ac2-ui --remote` under cage on V3D, ~0 % CPU idle; image built
  outside this repo). The aarch64 suites pass under qemu-user. Open, needs the board: a USB
  interface on it, NEON speed of the RTA's 4-band groups and the f32 mic-curve FIR, frame
  time (§8.3), SD-card writes, a measured CPU budget; then an HW gate in PLAN.
- **`ac2-zmq`'s test binary does not link with GNU ld**: `-lsodium` comes before the static
  `libzmq.a` on its link line, so ld drops it (`undefined reference to sodium_init`). Hidden
  on x86_64 Linux (rustc links with rust-lld); seen cross-building for aarch64 and natively on
  a Pi. `crates/ac2-zmq/build.rs` should emit the libraries in dependency order (zmq, then
  sodium); `-fuse-ld=lld` works around it.

## Electrical calibration (`q7-calibration.md` §11)

- **Stored traces do not record the method**: `CalState::Calibrated` names the key and the
  sensitivity, not whether it was electrical or its uncertainty; trace captions say `cal`
  either way. Adding it is a session-format change.
- **Clipping refusal is not exercised end to end**: the fake rig's generator ceiling keeps
  the input below full scale; the clip tracking is covered only by reading.
- **No guided in-line tone**: the operator starts the 1 kHz tone (own source or the
  generator); the dialog could offer to arm a 1 kHz sine under the usual ceiling.

## Windows (2026-10-03, operator's Windows 11 VM, release build of 6c122d5)

- MSI installed cleanly (unsigned: SmartScreen "More info → Run anyway"), Start-menu entry and
  PATH fine; the app ran the simulated rig.
- **ASIO on real hardware**: RME's driver with a Babyface Pro in a Windows 11 VM (USB host
  passthrough) passes the 1 h silent duplex and loopback timing (`asio.md` §4c). Open: the
  driver's control panel during a run, unplugging the device, another program holding the
  driver, and a tester on a real PC (§4d, `testing/windows/README.md`, dev.13 MSI).
- ~~**No stimulus on a WASAPI capture endpoint**~~ — done: Settings › Audio has an
  **Output** device row (default: the input device when it has outputs, else the system
  default output), `ac2 session open --out-device`, and loopback detection plays on the
  output device. The tester guide now chooses the playback endpoint there.
- ~~**Sluggish without a GPU**~~ — done: a CPU adapter (type `Cpu`, or WARP / llvmpipe /
  lavapipe / SwiftShader by name; `ac2_plot::adapter::classify`) paces data and animation
  frames to 30 fps, drops egui's popup/window shadows (no MSAA or blur exists to skip) and
  toasts "software rendering: reduced frame rate" once. A dense 1080p frame is ≈ 20 ms on
  llvmpipe (prepare_bench), so the cap halves the drawing from saturated to ≈ 60 %.

## Flaky tests

- **ac2-ui `measurement_tree_and_delete_choices` on macOS CI**: the `measurement_delete_choices`
  snapshot differed by 14 573 px once (a680dcd); passed on rerun. The live curves behind the
  dialog are not pinned.
- **ac2-e2e `calibration::mic_curves_imported_and_switched_in_the_input_setup`**:
  failed once on its first try in a full workspace run (passed on retry); 10/10 alone.
- **macOS CI "ac2 on BlackHole (Core Audio)"**: `selftest duplex` failed once with
  `config_changed` count 1 (run 39364032668, 1ee6a366); BlackHole reported a configuration
  change mid-run, the levels were exact. Seen once. Also once: "delay finder read −481.0
  samples, expected 480 ± 1" (run 39468724964, 3310ea85; passed on rerun): the right size with
  the opposite sign, as if reference and measurement swapped for that run. Two oddities on
  BlackHole in one day: watch for a third. The −481 is inferred to be the player slipping one
  interleaved sample (`macos-ci-audio.md` Q3); the smoke now plays a pre-rendered file and
  uploads the recording on a wrong delay (`virtual-audio-captures-macOS`) to settle it.
- **ac2d `osc::slow_a_tone_over_the_limit_lights_over_and_back_ok` on macOS CI**: the
  `/w/ok` cue carried 87.0004 against the test's `< 87.0` (run 39383093276); the ok edge
  sits at the limit's hysteresis, so the bound or the edge's comparison is off by rounding.
  Seen once.
- **ac2-cli `json::trace::trace_commands_json` on Windows CI**: `session save-as` exited 3,
  "daemon did not answer `file.save` (3 attempts)" (run 39387937301, c7ba3b04); passed on
  rerun. Seen once.
- **ac2d `remote_stimulus` "timed out waiting for the tone"**: once in a full workspace run
  at load ~30; passed 4/4 alone.
- **ac2d `traces::capture::capture_average_math_export_import`, unaligned capture at 301.6 Hz:
  −6.37 dB (want −6.02 ± 0.3)**, once, at load ~40. Unloaded −0.002 ± 0.028 dB (300 runs,
  max 0.10); 200 runs at load 40–130 did not repeat it; no capture-discontinuity warning.
  Next: log `eff_avg` and the block count the low-frequency stage averaged when the band
  check fails.

- **ac2d `transfer::a_retried_delay_find_runs_once`**: failed once in a local run under load;
  6/6 alone.

## Parked

- **Genelec 1083 on pupu: 2–6 kHz dip of −5…−9.5 dB** (`docs/rigs/pupu.md`). Same within
  ±1.2 dB at 102 and 94 cm, no distortion above 0.15 % with it, confirmed in the direct sound
  by an independent JACK + numpy capture: most likely woofer–tweeter interference off the
  summing axis. Left: heights through the reference axis, 15–30° off axis, rear-panel
  settings, listening position;
  `ac2 ir capture --ref 2 --mic 1 --out 1,2 --level -50dbfs --duration 6s --repeats 2`.
- **Per-device latency offset** (audit 2026-10-20 F4e): a user-entered latency per device for
  a two-device rig without a loopback reference. Parked: the loopback measures that latency,
  and an external reference on the input device needs none; the PA rigs here use loopback.
