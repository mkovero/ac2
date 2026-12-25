# Backlog

Work found in use, not yet scheduled into a phase. Newest first. When an item lands, move it
to `backlog-done.md` as one line with the commit. No status reports here: what is deployed is in
`docs/rigs/pupu.md` *Deploy log*. Checked entry by entry against the code on 2026-12-25.

## Sweep crosstalk curve, two small errors (owner agreed 2026-12-25)

- **A leak that arrives before the driven input's sound reads low.** Crosstalk is read through the
  driven input's window, which fades in before the arrival (`lin_pre` in `ac2-core`
  `sweep/analyse.rs`). Measured 0.38 dB low at 2 ms early on an 80 Hz–8 kHz, 1 s sweep. By
  calculation, 20 Hz–20 kHz: 0.87 dB at 1 s, 0.21 dB at 2 s, 0.03 dB at 5 s.
  `sweep-distortion.md` says a leak inside the window "reads whole", which is wrong within the fade.
- **A mic curve applied after the capture leaves crosstalk as it was** (`correct_sweep` in
  `ac2-traces` `mic.rs`). Read from the code, not tested. Matters only for an acoustic sweep.

## Display truth (rules and proof: `display-truth.md`)

- **Pane families without a truth test in `ac2-e2e`** (`truth_*.rs` covers spectrum, transfer,
  live impulse response, sweep, and a stored RTA's weighting): live RTA, spectrograph, SPL / Leq,
  Programme, dynamics, level steps.
- **Rig check**: one screenshot per view on ketunkolo, the situations the owner saw set up again.
  Needs the rig. Include the level axis left on the floor after pink → sine (not reproduced off
  the rig) and the hint that names the capture keys.
- **Every setting has a visible control**: done for the Connection page (05828de9e); no record of
  the audit of the other settings.
- Need a design choice first:
  - No view shows whether a spare input is fed. `ac2 status` names its port only; the backend can
    already list the port's sources (`spare_links` in `ac2-audio` `jack_host.rs`).
  - Nothing says that a noise reading is no higher than an unused input's, so it may be the
    interface's own noise and not the device's.

## Remote outputs (`remote-outputs.md`)

- **Delay with the stated device latency subtracted**, beside the raw figure (decision 3). Today
  the stated latency is shown only with the audio I/O, never taken off a delay.

## Measuring across rigs and on the master rack

- **Held as features:** dBu outside the meters (a line calibration, `ac2 cal line`, reaches the
  input meters and Programme; spectrum, level steps, sweep and dynamics read dBFS); a dynamic
  range readout.
- **Sweep and dynamics on a remote input are not proven with sound**: the fake rigs share no air,
  so the tests show window and alignment on a local input read through the joined feed
  (`remote_runs.rs`). Needs the rigs.
- **Trace capture refuses after a long pause**: with programme as the reference, a pause longer
  than the averaging span refuses the capture (`bound` in `ac2d` `jobs/fresh.rs`).
- **JACK ports are taken by position among all physical ports** (`physical` in `jack_host.rs`): a
  second client with physical ports would shift "output k". Not live on the rigs (only `system`
  has them).

## Programme metering (design `programme-meter.md`)

- **Goniometer frames arrive whenever audio is open**, Programme pane or not: the app subscribes to
  all of `stream/` (`Subscription::InputMeters`). Subscribing to `stream/gonio` only while a pane
  shows it would spare bandwidth on a rig with many pairs.

## Band Leq (design `band-leq.md`)

- **Predicted window only from a preset**: its length and day/night LAeq limits are not
  settable in the dialog or `spl bands set`.
- **Warn margin in the CLI is one for all bands** (`spl bands set --warn`); the dialog has one per
  window.
- **Arrows in the Band column shift a little** with the label width ("31.5 Hz" vs "20 Hz"), as in
  the Leq rows. By eye only.
- **Transfer step**: per-band numbers are a text wall (a table would read better); an estimated
  attenuation is CLI-only (`ac2 spl bands estimate`).
- **Band history view** (per-band Leq over time from the band log); a recorder's file-time marks
  for transfer spans; spans of a fast-pace replay.
- **`ac2-core` comments still say "dwelling"** (`band_leq.rs`; never shown to users).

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
- **Not in `ac2 status`**: a count of capture discontinuities with the last one's time (only in the
  log), and ac2d's memory. Xruns, lost blocks, late hand-offs and load are there. Wanted for the
  24 h check (`docs/rigs/pupu.md`) as one command.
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
- **The clipping refusal has no test** (`clipped_until` in `ac2d` `control/cal.rs`). The fake rig
  can clip an input (`ac2-e2e` `window/programme.rs`), so a test is possible.
- **No guided in-line tone**: the operator starts the 1 kHz tone (own source or the
  generator); the dialog could offer to arm a 1 kHz sine under the usual ceiling.

## Windows (2026-10-03, operator's Windows 11 VM, release build of 6c122d5)

- MSI installed cleanly (unsigned: SmartScreen "More info → Run anyway"), Start-menu entry and
  PATH fine; the app ran the simulated rig.
- **ASIO on real hardware**: RME's driver with a Babyface Pro in a Windows 11 VM (USB host
  passthrough) passes the 1 h silent duplex and loopback timing (`asio.md` §4c). Open: the
  driver's control panel during a run, unplugging the device, another program holding the
  driver, and a tester on a real PC (§4d, `testing/windows/README.md`, dev.13 MSI).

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
