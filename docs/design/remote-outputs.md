# Remote outputs: a rig's output as a source

Status: built, steps 1 to 6 (below) and the delay with the stated latency subtracted
(decision 3).

## Why

A transfer compares a reference (what was sent) with a measured input. The reference is
always an input that hears the played signal: a loopback cable, or on JACK a spare input the
operator links to `ac2:out_N` with a JACK tool. Neither serves the master-rack case
(ketunkolo ADAT out 5/6 → Orion master DA → analog rack → pupu in 5/6):

- A cable loopback on ketunkolo puts ketunkolo's own DA and AD into the reference, which are
  not in the measured chain. Another ADAT pair through the Orion goes through a different
  output stage than the master outputs; giving up one side of the master pair ends stereo
  measurement and any left/right balance check.
- The JACK link is made outside ac2 and exists on Linux only.

So the samples a rig sends to an output are offered as a source, on the rig itself and to a
paired rig, the way an input is: a *remote output* is the twin of a remote input.

## Model

- A stream channel in its own range, `OUT_BASE + n` (`0x4000`; device and spare
  inputs sit below, remote slots at `0x8000`), listed in the stream's input channels. No new
  input kind and no new config field: transfers, spectra, meters, recordings and scenes
  already speak `u16` channels (the argument of `remote-inputs.md` §1).
- It carries the exact `f32` the renderer writes for output `n`: after slots, trims, gates,
  fades and the level clamp (`ac2-audio/src/output/render.rs`). Zeros while nothing owns the
  output. Stream rate.
- In the audio callback the output is rendered first, then the capture block is pushed with
  the output columns appended; the scratch is preallocated, so the callback rule holds.
- Timing: the column at capture index `i` is the sample written at output index `i`. JACK,
  ASIO, one-device Core Audio and the fake backend share one index
  (`q3-loopback-timing.md`, *Mapping*). Core Audio with separate input and output devices
  has no common index: refused there.
- Two outputs of one stream are columns of one block, so they are sample-exact to each
  other. With out 5 as the reference of L and out 6 of R, the gain and delay differences
  between the two transfers are the channel differences of DA, chain and AD only.
- A transfer against it includes the output buffer, the digital link, the DA, the chain, the
  AD and the input buffer. That figure is constant while the stream stays open and may
  change at a reopen.
- It is not the stream's loopback route. The timing monitor fed an output's own samples
  would read locked with zero drift, which says nothing about the output path. The rules
  the loopback gives are generalised instead: the feeding generator of a reference is the
  owner of that reference's output (`control/gen_feed.rs`, `bin_lock.rs`), "nothing plays on
  out 6" when nobody owns it, and a run plays on the output it is referenced to
  (`control/gen_arm.rs`).
- Across rigs it is served like an input (`RemoteInput.channel = OUT_BASE + n`), under the
  clock rule and link offset of any remote input. The measuring session may sit on the
  playing rig (own output as reference, remote measured input) or on the capturing rig (the
  other rig's output as reference, own measured input). On the capturing rig the other
  rig's generator is not known: no finder edges, bin lock or tone from its owner.
- Local use works on every backend. Remote delivery works where remote inputs work: capture
  stamps and clocks that agree, or the operator's shared-clock statement.

## Decided (operator, 2026-12-14)

1. Superseded 2026-12-23: in the app an output marked stimulus (S) is opened as a source too,
   from the next Enter; there is no source mark of its own. The CLI (`stream open`,
   `stream edit`) still opens one explicitly, for an output another app plays on. A source
   whose output is not among the stream's `stimulus_outputs` was opened that way or by a
   session load, and the app's reopen keeps it while its output stays in the stream. Before:
   an output was opened as a source explicitly everywhere.
2. Wording follows inputs: "out 5" on the rig itself, "ketunkolo out 5" from a paired rig;
   the concept is "remote output". No "virtual loopback" in any text.
3. Delay is shown both raw and with the device latency the backend states subtracted. Where
   a backend states none, the raw figure alone. What is subtracted is what is in the delay:
   - reference an output, measured an input of the same rig: that rig's input and output
     latency;
   - reference an output of one rig, measured an input of the other, one of them this rig,
     placed on system time by stamps taken at the converter (JACK): the input and output
     latency of the rig that plays. The listening rig's stamps have its input latency taken
     off already, and the output's column is stamped as an input's. Placed on arrival, by
     other stamps, or with either rig's latency not known: the raw figure alone;
   - reference an input: nothing, both inputs hold the same latency.
4. No line or warning about timing not being monitored: the operator is responsible for the
   devices being in one time domain and marked so.
5. Offered to paired rigs: only outputs opened on the serving rig, delivered on demand, as
   remote inputs are. A paired rig's subscription to an output not opened is taken as one to
   a device input not in the stream is: accepted, and no audio is sent on it until the
   output is opened.

6. Listen, with control in the app (2026-12-20). A generator on an output is run only by the
   daemon the output is local to; its max level and fade-out apply whoever asks, and no
   daemon commands another daemon's generator. The app running a measurement controls the
   output through that daemon, as it already holds several rigs. A continuous measurement
   (transfer, spectrum, meter, recording) on any rig may take another rig's output as its
   reference or source; a run that steps its generator (sweep, level steps, dynamics) lives on
   the daemon the output is local to, its measured inputs local or remote. All five build
   steps are in scope.
7. Session load (2026-12-20). A session loaded over an open stream adds the local outputs its
   measurements read (`OUT_BASE + n`) as output sources the stream lacks, in the one reopen
   the load makes, as remote inputs are taken again at a load. Nothing leaves the stream. An
   output the stream does not open, its loopback output, or any on a replay stays *not
   captured*, said in the daemon log and in the load's reply (warnings
   `output_source_added` / `output_source_not_captured`, PROTO 142), which the CLI and the app
   show. No stream open: nothing is added.

## Build steps

1. `ac2-audio`: output columns in the capture block (request field, renderer scratch,
   render before capture in every backend, refusals). No wire change. Built:
   `DuplexRequest::output_columns`; refusals `RequestError::OutputColumnOutOfRange`,
   `DuplicateOutputColumn` and `Unsupported::OutputColumnsWithoutCommonIndex` (two-device
   Core Audio, the fake's split endpoints); a replay opens no outputs, so the request check
   refuses any column there. Scratch: JACK 8192 frames (the server's period limit), ASIO the
   buffer size (fixed until a reset ends the stream), Core Audio the device's buffer range
   maximum or stated variable maximum; a larger callback drops its capture block, counted.
2. `ac2-proto`, `ac2d`: `OUT_BASE`, stream validation (an output column does not pace the
   stream, is never the loopback input, an SPL or mic input, or calibrated), `PROTO_VERSION`
   and session format steps. Wire-bumping, alone. Built: `OUT_BASE` = `0x4000` and
   `output_source()` in `ac2-proto`; refusals carry `ErrorDetail::OutputSource` {output,
   `OutputSourceRefusal`: `not_an_output`, `loopback`, `not_an_input`} (PROTO 140). The
   stream's block map is its device inputs, then its output sources; a replay numbers a
   recorded output source after the device inputs, as a remote input. No session or
   `rig.json` version step: the channel lives in `input_channels`, which both already hold.
   CLI: `stream open --out-source`, `stream edit --out-source / --add-out-source /
   --remove-out-source`.
3. `ac2d`: feeding generator, bin lock and run check by the reference's output. Built:
   a transfer referenced to a local output source `OUT_BASE + n` takes edges and level
   changes from output `n`'s owner only (`control/gen_feed.rs`, as the loopback's input
   does); a spectrum of one reads `n`'s owner's sine and no other (nothing firing on `n`:
   no tone), and its bin lock applies unless the fit is off the bin, the column being the
   output's own samples (`bin_lock.rs`); a sweep, dynamics or level-steps run referenced
   to it is refused at arm and run unless it plays on `n` (`control/gen_arm.rs`, detail
   `reference_not_played {output: n}`, renamed from `loopback_not_claimed`, PROTO 141). A
   remote output source is a remote slot: its generator stays not known, as for any remote
   input.
4. Cross-rig: served and taken; tests on the simulated rig pair with the session on either
   rig, a stereo pair with zero L/R delay difference, a hold under clocks not agreeing.
   Built: no code change; serving, taking and the clock gate already treat `OUT_BASE + n`
   as any channel (`control/remote.rs` serves the stream's block map, `cross_rig.rs` gates
   by remote slot). Tests in `ac2d/tests/it/remote_outputs.rs`: a transfer referenced to
   the other rig's out 1 and one on the output's rig against a remote input are held while
   the clocks cannot be told (system time not synced) and run once a shared clock is
   stated; the other rig takes outs 1 and 2 and their cable returns, both transfers read
   the cable's delay to the sample. Fake devices of two daemons share no analog path, so a
   delay across the rigs (output on one, its return captured on the other) is not tested.
5. Names and pickers: `ac2-scene`, the app's stream dialog and forms, the CLI (`--ref out6`).
   Built: `ac2-scene` names an output source `out N` (`meter::output_source_name`) in input
   names, labels, list choices, pair sides, *not captured* picks, Programme texts and another
   rig's rows (`ketunkolo out 5`, `… does not capture out 5`); `unit_text::InputChannel`
   parses `out6` / `out 6` (`Output`) and `pupu:out6` / `pupu out 6` (`Remote` with channel
   `OUT_BASE + 5`), refused where an input setup is meant. App: **S** on an output
   row of Audio I/O marks it stimulus and source (decision 1), Enter reopens with it after
   the device inputs; derived from the marks and the open stream, so no `ui.toml`, session
   or layout change. The forms list the stream's inputs, so local and
   remote output sources are offered as reference and input by name. CLI: log lines name an
   output source alone (`re out 6`, `ketunkolo out 2`), no `in` before it. No wire change.

6. Session load (decision 7): `ac2d` `Control::load_output_sources` (`control/load_inputs.rs`)
   picks the outputs; `reopen_at` appends them. Test
   `output_sources::a_loaded_session_adds_the_output_sources_it_reads`. A sweep's measured
   output source is named `out N` in its trace. The load's reply warnings name each output
   added or not captured (PROTO 142); no session or `rig.json` change.

Steps 3–5 can run beside each other after step 2.

## Risks seen in the code

- Callback block sizes vary (`jack_host.rs`, buffer-size change): the scratch is sized for
  the largest block; the Core Audio bound is the HAL's stated range, not verified on a
  device.
- `check_spare_inputs` (`ac2-audio/src/backend.rs`) rejects channels above physical + spare.
- `stream::validate` counts every non-remote channel as pacing the stream.
- Replay of a recording that holds an output column is unverified.
- Code assuming a local channel is below the device channel count was not searched
  exhaustively.
- A sensitivity calibration or mic curve stored on a remote slot not yet in the stream
  (`control/cal.rs`), later bound to another rig's output source, stays stored: SPL runs
  on it are refused at job start, but the calibration data is not cleared.

Decision 3b of `open-questions.md` takes an output opened as a source as a reference, beside a
loopback.
