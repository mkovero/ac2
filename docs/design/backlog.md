# Backlog

Work found in use, not yet scheduled into a phase. Newest first. When an item lands, move it
to `backlog-done.md` as one line with the commit. No status reports here: what is deployed is in
`docs/rigs/pupu.md` *Deploy log*. Checked entry by entry against the code on 2026-12-25.

## Sweep crosstalk: a mic curve put on the undriven input later

- `trace.mic_curve` addresses a trace's one curve, the driven input's. A crosstalk input keeps the
  curve that was in use at the run; one imported later cannot be put on it. Needs the input in the
  command, in `ac2 trace mic` and in the app's *Set trace mic curve…*.

## Display truth (rules and proof: `display-truth.md`)

**Not proven yet: do not call display truth done while anything stands here.** An entry leaves
only with a test against a known signal, or a check on the rig.

- **Spectrograph time axis, what stays off** (fixed 2026-12-28 to about 0.02 s at the default FFT):
  with exponential averaging a sound starts on time and trails off late, for it has no true middle;
  at multi-resolution a click between two bands stands up to 57 ms off. FIFO averaging and the
  RTA's timing are tested in core and scene, not end to end.
- **3D spikes stand at the oldest edge of their row**, the cursor reads its middle: half a row late,
  0.15 s at a 30 s span, about 0.6 s at 120 s. Within rule 8's one row. Moving them puts the
  newest slightly in front of the *now* line and needs the shader and its images changed.
- **Dynamics THD at the attack, bursts under 12 carrier periods** (the default 10 ms at 1 kHz too)
  still hide about -70 dB and lower as `< floor+6 dB`: cutting the window there moves right
  readings by 0.3 dB at 10 periods, 2 dB at 7.
- **Dynamics THD at rest** has the settled one's old fault (the window runs into the next burst). No
  view shows it; it is on the wire and in stored traces.
- **Dynamics, release times with a loud thump** (-15 to -22 dB re the burst, 4 kHz carrier): up to
  5 carrier periods off, for the moving DC leaks into the one-period gain average: recovery
  103.4 ms for 102.0. Nothing says so. A longer average costs time resolution.
- **Dynamics THD near the noise reads high**, for it holds the noise too: 1.3 dB on average where it is
  just shown, 0.4 dB at 10 dB over the noise, nothing from 20 dB.
- **Dynamics tables stored before 2026-12-28** may state input noise as THD, and times off by up to
  2 samples for a zero onset; nothing marks them.
- **Dynamics with a second, slower detector** (programme-dependent release) is not tested.
- **Audit of 2026-12-28, read from the code, not measured.** Of the matrix's 21 risks, 13 are
  fixed or no longer apply. Open:
  - `running` from the flag alone, whatever the audio does: the delete dialogs (`asks.rs`), the Rig
    monitor line (`osc.rs`) and the `ac2` CLI rows (`output.rs`).
  - A measurement no pane draws gets no frames, so its row in the list cannot say `STALE` or name
    a missing operand.
  - Electrical and line calibrations take the level with no check of the noise under the tone; the
    acoustic one refuses under 20 dB.
  - Impulse response, log and ETC: the curve stops at the axis floor, the cursor reads on below
    it (risk 9).
  - RTA: low bands read low after a start or reset and nothing says so (suspicion).
  - Wording: SPL number held beside a live bar (7), averaging not named for a transfer (11), align
    figures weighted (12), `day ≤` unrounded (18), dB signs (19), flying peak unlabelled (21).
  - Not judged: RTA band-edge split, cursor against line in pixels, sweep smoothing at the floor,
    target / EQ / stitch curves, room simulation marks, refusals shown only as a toast, remote
    rigs' clocks, walk stamps.
- **A typed delay doubles once a walk turns tracking on**: tracking keeps the typed value's distance
  from the arrival, and with no arrival found yet that counts as 0, so 2.5 ms typed right becomes
  5.0 ms and the capture reads low in the highs (-14.34 for -14.00 dB at 12 kHz). Documented in
  `protocol.md`. Owner's choice: proposed, a delay typed before any arrival was found is taken as
  the arrival.
- **Not tested on screen against known answers:** room parameters per octave band (the broadband
  column is), a coherence-weighted average, a walk with one mic moved between captures.
- **Delay without the stated device latency, between two rigs**: which latency is in the delay is
  read from the code and tested on simulated devices only. Check on the rack.
- **Rig check**: one screenshot per view on ketunkolo, the situations the owner saw set up again.
  Needs the rig. Include the level axis left on the floor after pink → sine (not reproduced off
  the rig) and the hint that names the capture keys.
- **Settings with no control on purpose or undecided** (audit 2026-12-28, the rest is built): trace
  lock, per-output trim.

## Measuring across rigs and on the master rack

- **Held as features:** dBu outside the meters (a line calibration, `ac2 cal line`, reaches the
  input meters and Programme; spectrum, level steps, sweep and dynamics read dBFS); a dynamic
  range readout.
- **Sweep and dynamics on a remote input are not proven with sound**: the fake rigs share no air,
  so the tests show window and alignment on a local input read through the joined feed
  (`remote_runs.rs`). Needs the rigs.
- **Stale transfer curve, what its mark does not reach yet**: a measurement stopped while part of
  it is stale says `stopped` alone; an EQ response measured from a stale trace carries no mark;
  spectrum / RTA math filtered by a stale stored transfer says it only when captured; a result
  held because two rigs' clocks parted is unmarked.
- **JACK ports are taken by position among all physical ports** (`physical` in `jack_host.rs`): a
  second client with physical ports would shift "output k". Not live on the rigs (only `system`
  has them).

## Band Leq (design `band-leq.md`)

- A recorder's file-time marks for transfer spans; spans of a fast-pace replay.

## Protocol tidy-up

- **`EssSpec.fade_in` is mostly dead on the wire.** The sweep starts below the asked band at
  a rising level, and that extension is the fade-in; the field may still act only where no
  lower start fits. Drop it from `EssSpec` or state where it applies, in the same
  `PROTO_VERSION` bump as the next sweep wire change.

## Performance and platforms

Targets: laptops with integrated GPUs on battery, and a Pi 4 class daemon for SPL (PLAN
§12 decision 4). Measured numbers: PLAN §9.0.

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

## Electrical calibration (`q7-calibration.md` §11)

- **Stored traces do not record the method**: `CalState::Calibrated` names the key and the
  sensitivity, not whether it was electrical or its uncertainty; trace captions say `cal`
  either way. Adding it is a session-format change.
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

- **ac2-e2e `align::alignment_from_an_empty_daemon`**: 3 of 200 runs time out on *the band
  prefilled* or on the -6 dB path. Read, not proven: the dialog asks the daemon for the overlap
  once per pair, so an empty or failed answer leaves the band blank, for a user too.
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
- **ac2d `traces::capture::capture_average_math_export_import`, unaligned capture at 301.6 Hz:
  −6.37 dB (want −6.02 ± 0.3)**, once, at load ~40. Unloaded −0.002 ± 0.028 dB (300 runs,
  max 0.10); 200 runs at load 40–130 did not repeat it; no capture-discontinuity warning.
  A failed band check now prints the blocks and `eff_avg` of the lowest stage and of the
  stage serving the frequency; read them at the next failure. In a normal run the lowest
  (to 257 Hz) holds 12 of 14 blocks and the one serving 301.6 Hz all 7, `eff_avg` 3.92.

## Parked

- **Live data and raw audio over QUIC** (owner 2026-12-26: parked). Measured in a sandbox:
  `tools/experiments/quic-data/README.md` has the tables, the frame layouts, the method and the
  limits. In short, against ZeroMQ over TCP as today:
  - Clean LAN, both ways: a fixed binary frame alone saves 6 % (curves) to 14 % (audio), QUIC
    alone 10–13 %, both 17–19 %, with about 30 % less CPU. Nobody would see a difference.
  - Emulated poor Wi-Fi: the age of a curve (99 %) falls from 671 to 37 ms. 8 audio channels lose
    33 % of their blocks today, 10 % over QUIC with CUBIC, none with BBR.
  - After an outage QUIC with CUBIC can take up to 6 s to recover, with BBR about 0.1 s.
  - Not tested: real Wi-Fi, two machines, TCP with BBR (which may give part of the gain).
  - To take up again: the fixed audio header and live frame at the next wire change that touches
    them, then TCP with BBR on a lossy link, and QUIC only if rigs or phones on Wi-Fi need it.
- **Genelec 1083 on pupu: 2–6 kHz dip of −5…−9.5 dB** (`docs/rigs/pupu.md`). Same within
  ±1.2 dB at 102 and 94 cm, no distortion above 0.15 % with it, confirmed in the direct sound
  by an independent JACK + numpy capture: most likely woofer–tweeter interference off the
  summing axis. Left: heights through the reference axis, 15–30° off axis, rear-panel
  settings, listening position;
  `ac2 ir capture --ref 2 --mic 1 --out 1,2 --level -50dbfs --duration 6s --repeats 2`.
- **Per-device latency offset** (audit 2026-10-20 F4e): a user-entered latency per device for
  a two-device rig without a loopback reference. Parked: the loopback measures that latency,
  and an external reference on the input device needs none; the PA rigs here use loopback.
