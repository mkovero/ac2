# Scaling to 64 inputs: on demand, budgets and corner cases

## Summary for the owner

- **Target.** 64 inputs on pupu-class hardware (4-core x86), local, remote or mixed, at 48
  and 96 kHz; 192 and 384 kHz measured. "Handles": no fall-behind, no xrun, bounded memory,
  the app at its frame rate; past that, overload shown, never hidden.
- **Today.** A remote input streams from stream open, used or not: 3.3 Mbit/s per channel
  at 96 kHz. One thread, the fan-out, meters every input. Nothing at 64 channels is
  measured; every 64-channel figure is extrapolated from 8.
- **Your rulings (2026-12-04)**, listed under Decisions: no limit and no refusal for load or
  link; the load is yours to manage and the product shows it: CPU/DSP % and network
  quality on the top bar, overload counted and marked; a rig's clock state where its audio
  is used. Metering full and off the fan-out; audio between rigs only when asked.
- **Build order** (Order steps in brackets):
  1. The remote row reads the other rig's own meters [1a]. The clock relation moves to the
     levels-only (standing) feed, today's deleted only after you read the field comparison
     [1b, 1c]. Remote audio flows only while read, link drops marked and counted [1d];
     recordings state where remote audio starts [1e].
  2. Exact subscriptions, dead takers dropped sooner [3]; meters and the source's encoding
     off the fan-out [4, 5]. One bundle per block per taker; signed plain audio only if
     encryption measures too costly [6, 6b]; remote resampling off the fan-out [7].
  3. **Load shown** [8]: the busiest real-time thread's DSP %, overload counts and network
     quality on the top bar, for this rig and each rig it takes from; a per-link view.
  4. Pickers by rig and channel, rig meters' values from other rigs, log coverage [9–11].
  Also: a simulated-time harness first [0]; idle clock rates [2], may not ship; FFT sharing
  [12]. Clock and joiner parts (1b–1d, 2) are designed in the tracker session's note.
- **Expected** (where overload is expected to begin; M2, M3 measure it; nothing refuses on
  it). 64 local inputs metered at 48 and 96 kHz with a few measurements fit after step 4
  (rests on JACK at 64 ports and ≥ 2 meter workers). pupu's present load (6 Spectra + SPL
  ≈ 6.2 units) beside 64 metered inputs at 96 kHz sits past the expected edge of about 4,
  fitting only at the estimate's low end, the number M2 settles first. Before step 6 a
  taker overloads past about 16 remote channels at 96 kHz/256, a source past about 1
  served; most 192/384 kHz rows overload.
- **What you will notice.**
  - Clock-agreeing rigs: a cross-rig TF starts at once (about a minute after a reopen). A
    tracked (unlocked-clock) rig after idle: 2–3 s; past 1 h idle (provisional) or after a
    step on its stamps, ≈ 23 s.
  - After a reopen (every nightly cut) the first cross-rig phase on an unlocked-clock rig
    waits: the rest of ten minutes of levels-only comparison, then 5–15 min to lock, said
    on the pane. SPL, logs, recordings and single-input spectra start at once.
  - The remote row reads the other rig's meters: reading, max and overs (its threshold,
    since its reset).
  - Asking more than a rig carries runs: the top bar shows load and *overload*; affected
    measurements, recordings and logs carry marked gaps. A source drops its serving first.
  - Idle is not silent: level frames ≈ 0.9 Mbit/s per peer at 64 inputs (estimate).
- **Surprises.** This rig's cue outputs cannot act on another rig's microphone; a remote
  row's max and overs reset on the owning rig. If 6b is built, a third port, 47822, opened
  by hand. Until step 8 overload from another rig's demand shows only in the source's
  journal. Network shows a quality state, never a % of capacity. From 1d a lasting
  remote gap makes a cue read `fault` (today it keeps its last verdict, E6). Recordings
  made before 1e stay listed.
- **Decisions for you:** none; all closed 2026-12-04 (end). One reading awaits your
  confirmation: `remote-auto.md` §2.4's refusal when the link offset does not fit is not
  built.

## Status and sources

Proposal; nothing built. Eighth revision, after six reviews and the owner's answers, a
bench measurement and readings by the session that owns the tracked-clock servo (the
*tracker session*). References are to `main` at this commit. Two data sets:

- **pupu:** 2026-12-04, build da8676b4 (PROTO 113), JACK 96 kHz / 256, 8 local + 1 remote
  input (CM4), 6 Spectrum + 1 SPL + 1 rig SPL meter, one app. Measured.
- **bench:** 12-core Threadripper PRO 3945WX, same build, fake 48 kHz and replay 96–384 kHz,
  8 inputs, IPC clients. Measured. Absolute figures about 7.5× below pupu's.

*X* extrapolated; *provisional* a threshold chosen here, with what sets it. Cited:
`remote-auto.md` (decided 2026-11-19), `remote-inputs.md`, `tracked-clocks.md`,
`flow-control.md`, `upgrade-versioning.md`.

## Problem

The owner: *"I would take a target to be able handle 64io on pupu either locally/remotely
and or both. optimise what one can but most important would be to understand the corner
cases. on demand is a design choice to allow scaling for larger systems."* and *"it makes
no sense to transmit 3.3Mbps when nothing is happening/needed."*

1. **Remote audio streams from open**: joiner and subscriptions built at attach from
   `remote_inputs` (`control/remote.rs:451-510`, `link.rs:405-428`).
2. **Every input fully metered from open** (`control/stream_ctl.rs:154`, `meas_jobs.rs:434`):
   48-MAC true peak at every rate (`ppm.rs:163,244-275`), PPM I/II, VU
   (`programme.rs:114-121`), loudness on non-mic inputs ≤ 192 kHz (`cal/loudness.rs:14-39`).
3. **One thread**, `ac2d-fanout` (`fanout.rs:422-423`), also runs remote resamplers, the
   joiner's copy of local columns (`join.rs:364-375`) and the source tap, one message per
   channel per block (`tap.rs:96-141`). Bench: `Programme::push` 86 % of its busy time.

## Target

**Rigs.** Taker: pupu-class (4-core x86, JACK). Source: pupu-class or a CM4. "Class" is a
label for this note only.

**Cases.** (a) 64 local. (b) 64 on the source, ≤ 8 local on the taker. (c) 32 + 32; 8 local
+ 64 remote; 64 local + 8 remote. Periods 64 / 256 / 1024 (256 unless stated; at 96 kHz
1 500 / 375 / 94 blocks/s). 48 and 96 kHz in full; 192 and 384 kHz by M2 on a subset, each
row expected at about ×2 / ×4 of its 96 kHz cost, overload edges there from measurement.

**Loads.**

| load | what |
|---|---|
| L-idle | stream open, no measurement, one app |
| L-6 | 6 Spectrum + SPL + rig SPL meter |
| L-meter64 | all 64 inputs shown on an app |
| L-rec64 | 64-input recording to disk + L-6 |
| L-meas N | N single-input 65 536-point Spectra, N = 8, 16, 32 |

**Criteria**, 30 minutes on both rigs: no job queue restart (`fanout.rs:894-912`); no
uncounted drop; no xrun; bounded RSS; the app at its frame rate; fan-out < 50 % of a core;
**all daemon threads together < 3 of 4 cores** (one left for JACK, the OS, a local app).
The 50 % and 3-of-4 figures are engineering criteria, stated to be argued.

### Expected verdict per row

Provenance: **P** pupu measured · **B** bench measured · **X** extrapolated · **?** unknown.
Per-measurement cost ≈ 0.07 core at 96 kHz is B (1.0 % max one) × 7.5, not P.

| row | 48 kHz | 96 kHz | 192 / 384 kHz | unmeasured factors |
|---|---|---|---|---|
| 64 local, L-idle / L-6 | pass after step 4 (X) | L-idle pass after step 4: meters ≈ 0.8–1.3 cores over ≥ 2 workers (X); L-6 (≈ 6.2 units) pass only at the low end, past the expected edge of 4 (X) | ×2 / ×4: 384 expected to overload (X) | JACK callback and pop at 64 ports on pupu; fan-out residual; worker count |
| 64 local, L-meter64 | ? | ? | ? | io cost of a 64-input levels frame at 30 fps; the app (M6) |
| 64 local, L-rec64 | ? | ? recorder + 24.6 MB/s disk | overload by bytes/s (X) | recorder thread, pupu's disk |
| 64 local, L-meas 8 | at the expected edge of 8 (X) | ≈ 0.6 core: past the expected edge of 4 (X) | overload | M2 measures the edge |
| 64 local, L-meas 16 / 32 | over (X) | ≈ 1.1 / 2.2 cores of measurements: **does not fit** (X) | does not fit | M2 |
| taker reads 64 remote | overload past ≈ 16 (X from P one channel) | ≈ 16 at 256 frames before step 6 | overload | per-message and per-byte costs |
| source serves 64, pupu-class | overload past ≈ 1 before steps 5–6 (X from B) | same | overload | source fan-out, io+zmq per channel |
| source serves, CM4 | 1 at 96 kHz (P: the only figure seen working) | same | overload | M3 on the CM4 |
| mixed 64 local + 8 remote | pass after steps 4, 7 (X) | ? joiner copies 64 columns per period, stats on 72 | ? | joiner copy |

**L-meas 32 at 96 kHz:** 2.2 cores of measurements + meters 0.8–1.3 + io/zmq 0.5–1.2 +
fan-out residual 0.1–0.18 ≈ 3.6–4.9 cores on a 4-core host: it runs and shows overload.
Relief: one FFT shared per input, window and size (step 12); a coarser FFT the operator picks.

### Where overload is expected to begin

Expectations only (owner, 2026-12-04): nothing refuses on them; step 8 shows the load as it
is. All provisional; the last column says what measures them.

| dimension | form | expected edge | derivation | measured by |
|---|---|---|---|---|
| remote audio read, per taker link | audio messages/s (channels × rate ÷ period) | 6 000 msg/s before step 6 = 16 channels at 96 kHz/256, 4 at period 64 | link thread 2.8 % of a core per channel at 375 msg/s (P) held under 50 %; and fan-out 21.9 % (P) + resampling 1.75 % per channel (P) under 50 % before steps 4, 7 | M3 |
| channels served, per source | channels sent, each to each rig, at the stream's rate | ≤ 1 at 96 kHz before steps 5–6; M3 after | io+zmq +3.3 points per 48 kHz channel (B) × 7.5 × 2 ≈ 50 % of a core per channel at 96 kHz; tap ≈ 6 % of fan-out per channel | M3 |
| measurement work beside 64 metered inputs | units: 1 = one 65 536-point single-input Spectrum at the stream rate; TF = 2; RTA and delay finder by their FFT size pro rata; SPL 0.1 (no FFT) | 4 at 96 kHz, 8 at 48 kHz | 3 − meters 1.3 − io/zmq 1.2 − fan-out residual 0.18 = 0.32 core ÷ 0.07 ≈ 4; low end of a 4–23 range kept until M2 | M2 |

## Measured scaling

Bench, per-thread % of one core, 20 s windows. L1 = stream open, no measurement, no client.
L2 = 6 Spectrum (65 536 points) on inputs 1–6 + SPL (LAF) on input 7, with 7 IPC frame
clients. All inputs *mic* kind, so no loudness ran. "zmq" = libzmq context threads.
ns/ch-sample = L1 fan-out ÷ (rate × 8). At 96 kHz L2 the bench fan-out is 2.9 % against
pupu's 21.9 %; ratios transfer, absolutes do not.

| rate | load | fanout | io | zmq | meas sum (max one) | src thread | total | ns/ch-sample |
|---|---|---|---|---|---|---|---|---|
| 48k fake | L1 | 1.2 | 0 | 0 | – | 0.7 | 2.0 | 31 |
| 48k fake | L2 | 1.6 | 0.7 | 0.4 | 3.7 (0.6) | 0.8 | 7.3 | – |
| 48k replay | L1 / L2 | 1.2 / 1.7 | 0 / 0.7 | 0 / 0.4 | – / 3.9 (0.6) | 0.3 / 0.2 | 1.5 / 6.9 | 31 |
| 96k replay | L1 / L2 | 2.1 / 2.9 | 0 / 1.0 | 0 / 0.5 | – / 5.9 (1.0) | 0.5 / 0.5 | 2.7 / 11.1 | 27 |
| 192k replay | L1 / L2 | 4.0 / 4.8 | 0 / 1.6 | 0 / 0.8 | – / 9.9 (1.7) | 0.9 / 1.0 | 5.0 / 18.3 | 26 |
| 384k replay | L1 / L2 | 7.9 / 9.1 | 0 / 1.9 | 0 / 0.9 | – / 16.8 (2.8) | 1.7 / 1.9 | 9.7 / 30.9 | 25.7 |

- Fan-out ≈ 26 ns per channel-sample; with no remote input ≈ 60 wakes/s (`fanout.rs:313-317`).
- Remote, one channel at 48 kHz (bench, CURVE on 127.0.0.1): source fan-out +0.4 points, io
  + zmq +3.3; taker fan-out +0.2 to +0.8, link 1.1, zmq 1.6. Remote at 96 kHz not
  measurable: fake only 48 kHz, a replaying rig refused as source
  (`control/remote.rs:193-195`).

## Budgets (extrapolated unless marked)

**Taking rig, 64 local, fan-out, % of a core.**

| basis | 48k | 96k | 192k | 384k |
|---|---|---|---|---|
| pupu: true peak (self 4.46 %) + `Programme::push` (self 2.50 %) + stats over 17 column passes + loudness ≤ 192k, × 1.12 per input × 64 | ≈ 39 | ≈ 77 | ≈ 155 | ≈ 266 |
| bench: L1 × 8 × 7.5 (upper bound: includes pupu's joiner, loudness, 375 wakes/s) | ≈ 72 | ≈ 126 | ≈ 240 | ≈ 474 |

Loudness divided by 8 (pupu's source count not recorded); 6.6 of pupu's 21.9 points
unattributed. After step 4: ≥ 2 meter workers; fan-out residual estimated 10–18 %.

**Taking rig, 64 remote, 96 kHz:** resampling ≈ 112 % (1.56 % × 1.12 × 64, P per sample);
`Joiner::push` ≤ 28 % (P, upper bound); link thread 2.8–180 % (P one channel; split
unknown); CURVE decrypt of ≈ 26 MB/s on one I/O thread: ?.

**Source rig, serving 64 channels, 96 kHz:** tap on the fan-out up to ≈ 380 % if linear
(B: +0.4 per 48 kHz channel × 7.5 × 2 × 64); io + zmq for 211 Mbit/s: ≈ 50 % per channel
before bundling (B × 7.5 × 2), unknown after; its own meters ≈ 77 % (X). Hand-off order
(`fanout.rs:784-803`) does not keep the tap from making the next pass late; only steps 5, 8
protect the source.

**Network.**

| 64 channels | 48 kHz | 96 kHz | 192 kHz | 384 kHz |
|---|---|---|---|---|
| f32 payload, Mbit/s | 98.3 | 196.6 | 393.2 | 786.4 |
| on the wire at 256 frames (+7.4 % as one channel on pupu, P) | ≈ 106 | ≈ 211 | ≈ 422 | ≈ 845 |
| messages/s per channel-message at 256 / 64 frames | 12 000 / 48 000 | 24 000 / 96 000 | 48 000 / 192 000 | 96 000 / 384 000 |

Idle: `source/levels` ≈ 14 kB/s for 8 inputs (estimate) → ≈ 0.9 Mbit/s per admitted peer at
64 inputs, always on (X).

**Memory ceilings, 64 channels, 96 kHz** (reached only when a consumer stalls): capture
ring 2 s 49 MB (`ac2-audio/src/backend.rs:329`); job queues 2 s 49 MB (`fanout.rs:302`);
joiner's held blocks 1 s 25 MB (`join.rs:59`); tap outbox 2 s 49 MB
(`control/remote.rs:40,431-437`); remote rings 2.2 s 54 MB (`track_input.rs:11`);
`LINK_QUEUE` ≈ 1 MB (`control/remote.rs:46`); peer window 0.25 MB (`flow.rs:29`). **Sum ≈
227 MB**, ×2 / ×4 at 192 / 384 kHz; libzmq pipes, job buffers and both rigs' RAM unknown.

## Standing rules

- No feature removed; when and where things run changes. Nothing refuses for load or link;
  load and overload are shown (4.4).
- Decided designs (`remote-auto.md`, `upgrade-versioning.md`) change only by asking.
- ac2 reads time, never manages it; timing problems are visible.
- The standalone meter survives nightly cuts with no stuck value; an unattended consumer is
  never terminally refused.
- Audio safety: on-demand audio is capture only; nothing here emits sound.
- Wire changes bump `PROTO_VERSION`; on-disk changes follow `upgrade-versioning.md` per file.

## 1. Audio between rigs on demand (step 1)

**Costs accepted by on-demand.**
- *Tracked rig after idle.* The wait is the servo's re-acquire, 2–3 s; after more than 1 h
  idle (provisional, 1d item 6) or a full reset, ≈ 23 s. Today's always-on stream
  has no wait. Phase sd is about 33 µs either way (simulated at the shipped configuration).
- *First engagement after a reopen* (owner, 2026-12-04: nothing flows until asked). Today it
  runs unseen from session open. On demand, the first cross-rig phase measurement on an
  unlocked-clock rig after every reopen (each nightly cut) waits in front of the operator:
  the rest of standing's ten counted minutes, then 300–900 s of engagement (Q2), stage and
  estimate on the pane (Q8); the gated job holds one stream meanwhile (A18). Non-phase
  consumers (SPL, logs, recording, single-input Spectrum) start on arrival. Clock-locked
  (rubidium) pairs never engage. Not chosen: a stream after each reopen until engaged (≈
  15–25 min at 3.3 Mbit/s at 96 kHz), or one channel always on (3.3 Mbit/s per rig).

**Today.**
- Source interest is one prefix count over all peers (`io.rs:47-93`); the tap sends what
  some rig subscribes (`tap.rs:73-93`). The taker subscribes at open, holds until close.
- `k` is per input (`join.rs:121`), from one frame's stamp (`join_anchor.rs:104-109`); a
  column anchoring anew calls `rig.track.bump()`, dropping engagement and `sent`, and
  restarts siblings (`join.rs:727-747`). An empty column writes 0.0 and a gap mark per
  sample (`join.rs:786-791`). Lateness is per input (`join.rs:129-133`); the slip rule fires
  after `DRY_AFTER` 1 s (`join.rs:48,702-717`) and sets `k` to `latest − link/2` while the
  anchor stays `SystemTime` (`join_count.rs:147-174,209-219`).
- `RemoteAudio` (`ac2-proto/src/model/remote.rs:321-345`) has no idle state. The relation
  comes from the audio-fed windows and `rig.since` (`control/remote.rs:699-712`,
  `join.rs:861-863`); `tracked_relation(held, sent, track)` (`remote/tracked.rs:44-118`)
  returns `held` when `!sent` (`:52-60`). The windows also feed the servo's rate-step check
  (`join.rs:503-516`, `remote/track.rs:839-864`). The standing relation runs beside, shown
  only (`control/standing.rs:1-3`); `remote-auto.md` §9 calls that stage 1a.
- No code refuses a start for the link (`control/remote.rs` refuses at 190-195, 404-411,
  899, 932 only). `LINK_QUEUE` drops silently (`link.rs:612-615`).

**Split.** Each sub-step deploys alone; the stream stays always on until 1d. Files per
sub-step: Order.

| sub | what | wire | needs | designed by |
|---|---|---|---|---|
| 1a | row meters from the source's `source/levels` | yes | — | this note; buildable now |
| 1b | standing relation as `held` | only if `CantTellReason::NoAudio` (`model/remote.rs:544`) goes | step 0 | tracker session's note |
| 1c | `k`, incarnation and slip per rig; `k` from a standing offset | no | 1b, step 0's simulated time | tracker session's note |
| 1d | demand count, dead / idle columns, unsubscribe, servo idle handling, unanswered subscribe, per-column gap counts, cue on gaps | `RemoteAudio::Idle`, counts | 1b, 1c | tracker session (joiner, servo); this note (rest) |
| 1e | sidecar "first valid sample" | no | 1d | this note |

### 1a. Row meters from the source's levels

The link subscribes `source/levels` always (`link.rs:402-404`): 15/s, every captured input
of the source, with peak, rms, clip, ppm, true peak, max and overs, one ballistic, pairs,
loudness and a mark (`jobs/meters.rs:26-35,228-252`, `frame/meta.rs:582-594`). Today the
remote row is metered from the joined feed: sample peak, NaN true peak and max, overs 0
(`meters.rs:257-265`), which the scene prints as a blank overs field that reads as none
(`ac2-scene/src/programme.rs:183-185`).
1. **Hand-off.** Today the frame sits in `Standing.levels` on the link thread
   (`standing.rs:261`) and reaches control only in the ≈ 1/s report (`link.rs:500-503`).
   1a adds a shared newest-frame slot per rig, written by the link thread and read by the
   meters job at its own rate, shared as `LevelsPolicy` is (`jobs/programme.rs:57-65`).
2. **Map.** `StreamLevels` (`meters.rs:155-173`) gains, per remote column, its (rig, source
   device channel), from `remote_inputs`, so a column finds its value in the source frame
   by the channel list (`SourceLevelsMeta.channels`).
3. **What is copied.** Peak, rms, clip, ppm, true peak, max and overs of that channel, as
   the source frame carries them. The joined-feed `LevelsMeter` for remote columns
   (`meters.rs:141`) is removed. The source's pairs and loudness are not shown on the remote
   row until step 9's `peer/<rig>/levels`.
4. **Max and overs are the source's own**, exactly as its frame carries them: its holds and
   its count since its own `levels.reset`, against its own over threshold
   (`ac2-proto/src/frame/data.rs:212-217`). The source's max holds every peak, so nothing is
   lost to levels frames replaced under credit. The row says whose: *ketunkolo's max /
   overs*. `levels.reset` on this rig does not touch them: a reset is done on the rig that
   owns the input; a remote reset command is not proposed.
5. **Reads.** The source's `ppm` slot holds the chosen ballistic's reading, except true
   peak where VU is not offered on the input and under a loudness ballistic
   (`data.rs:198-201`). The source frame gains a per-column *reads*, one of the four
   detectors (true peak, PPM I, PPM II, VU), so the row names what the value is (*ketunkolo: true peak*),
   never a ballistic it is not. It also carries each column's face (dBFS, or the dBu or
   dB SPL of 0 dBFS from the source's calibration), and the row reads in the source's unit.
6. **State.** A per-column state: *live*, or *absent* with its reason (no stream on the
   source, not captured, link down, no frame). On the wire per-column state and *reads*
   live in the frame meta, which a delta does not carry, so a state or *reads* change sends
   a keyframe. In the scene *absent* blanks every field of the row, overs and clip included
   (both have no NaN), and reads *no level from ketunkolo: <reason>*.
7. **Freshness.** A column goes *absent* when no frame for its rig arrived for 1 s
   (provisional, the levels period × 15), on 1a's own timer, not standing's `LAPSED` 2 s
   (`standing.rs:46`). Across a link flap: absent after 1 s, live again at the first frame,
   with the source's max and overs as that frame carries them.
8. **Interim topic.** `remote-auto.md` §3 decides that `session/levels` stays local and the
   peer's frame goes to `peer/<rig>/levels` (step 9). Until then the copied values stay a
   column of this rig's `session/levels`, as remote rows are today (15/s into 30/s:
   repeated); stated under engineering in Decisions.
9. **Wire.** New per-column state and *reads* in the levels meta: `PROTO_VERSION` bump and
   `fixtures/protocol/WIRE_LOCK`.

Tests (quick tier, two daemons on the fake, harness as `tests/it/standing.rs:36-43`,
overs as `tests/it/levels.rs:256-279`): an over on the source shows on the taker's row
within 1 s with the source's count; a taker `levels.reset` leaves it; a source reset clears
it on both; a source on VU with an input without VU: the row reads true peak; a loudness
ballistic: true peak, no loudness; source stopped: every field blank and the reason within
1.5 s, live again after; a link flap. (Idle rows: 1d.)

### 1b. Standing relation as `held`, stream still on

Requirements (the design is the tracker session's note):
1. The standing relation heads and gates a joined rig, in the first minute and after
   (`remote-auto.md` §5.1, §9 stage 1b).
2. **Field comparison before deletion.** While the stream is still always on, both the
   audio-fed and the standing relation run on today's hosts (pupu, the CM4, ketunkolo); 1b
   journals both per second for ≥ 24 h, including a nightly cut, with the raw mark pairs
   (`local_at`, remote index) per second, from which Q3's offset and its scatter are
   computed. Standing gates and heads from 1b's deploy; only the deletion of the audio-fed
   windows waits for the owner's reading: verdicts per pair, time to settle, rate scatter.
3. The joiner's own age evidence (`disagree` / `agree_again`, `control/remote.rs:713-719`,
   `remote/join_place.rs:280-300`) stays in the relation while audio flows: an acquired
   servo cannot see a constant offset between system clocks, its stamps pass through them.
4. An idle engaged rig reads *tracked · idle* (`PeerRelation::Tracked`, `RemoteAudio::Idle`),
   never `NotLocked` or FREE (today `!sent` returns `held`, `tracked.rs:57`), **only while
   neither rig's run changed since engagement** (Q9).
5. A mark's stamp is the block's capture stamp, same map (`fanout.rs:765`: `f64`, 256 ns).
6. The heading never says more than marks show: *clocks agree (levels only)*. A rig in
   `remote_inputs` that is not paired reads *not paired with this rig*
   (`control/remote.rs:690-691`).
7. **Decided rule (owner):** no audio flows to measure a clock unasked; engagement runs
   only under a job's demand. When `Track` is sent, and `on_system_time` for dead or
   never-anchored columns: Q2; the wait's display and an earlier start: Q8.

Tests: the 24 h journal (rigs); an engaged rig, marks withheld, audio flowing, servo
acquired: `Tracked`; a system clock 5 ms behind under an acquired servo: not *Tracked*.

### 1c. `k` per rig, from a standing offset

Requirements:
1. `k` belongs to the rig, set once per incarnation (`remote-auto.md` §2.4: a cross-rig
   delay must not shift by a block's stamp error on every stop and start). A new incarnation
   bumps the rig and restarts every column; the `rejoin != incarnation` test moves to the
   rig. A slip applies to all the rig's columns in the same joined block, and is judged
   only on a column that has audio (§2.4): a re-demanded column with a cleared ring is dry
   by construction, and `DRY_AFTER` 1 s is shorter than the 10 s map wait.
2. `k` does not move when the rig's last column goes or returns. A re-demand never calls
   `track.bump()` and never recreates `Agreeing` or `Deciding`.
3. `k` comes from a smoothed standing offset (Q3), with `remote-auto.md` §2.4's
   else-branches (r-a 147-150): before the offset exists the first block is placed on
   system time as built, else on arrival; a later offset does not move it.
4. **Idle.** `k` of an agreeing pair does not move for idle of any length unless a
   *measured* comparison at re-demand (k against the current smoothed standing offset)
   exceeds a bound that includes that comparison's noise; then it is re-anchored and
   marked (Q4). The earlier "standing rate × idle time" rule is deleted: it fires on noise
   (0.37 ppm × 1 h = 1.33 ms, half a block at 256 / 96 kHz).
5. A count slip never leaves a `SystemTime` anchor on an arrival placement (Q5).

Tests (simulated time, step 0, two daemons with ppm-offset fakes): a sibling re-demanded 3×
under a running TF, 0 marks and delay unchanged; agreeing pair idle 2 s, 20 min and 4 h
with ±0.4 ppm of standing-rate noise, delay identical; idle 1 h at 2 ppm, the re-demand
re-anchors once, marked, and the gate treats the column as the new anchor kind says. On
rigs: pupu ↔ CM4 delay across 1 h and 8 h idle within the comparison bound.

### 1d. Demand, column states, idle clock

1. **Demand.** Per remote column, a count of the jobs that read it: measurements (delay
   finder included, `control/meas_jobs.rs:571`), recordings; not rig meters (the owning
   rig's values, by the owner's ruling). One place counts: `job_map` (`control/remote.rs:905`,
   from `meas_jobs.rs:108`, `recording.rs:148`; stops at `meas_jobs.rs:227-252,399`). A
   job the operator started that is gated or holding counts and says so (A18); a stopped
   measurement does not. Closing the app changes nothing. The count is taken once per
   control command after it is dispatched (`control/execute.rs`; the hook is not yet
   located) and drives `Link::set_feed`, which subscribes by difference
   (`link.rs:412-428`). At 0 the channel is unsubscribed at once (linger 0 s).
2. **Column states.** *Dead* (undemanded): no ring; zeros, no marks, out of block stats,
   never shown as a level. *Demanded, not valid*: gap-marked, counted as lost time.
   *Streaming*. Undemand clears the ring only (`InputTrack` per column: Q7). Every missing
   sample, `LINK_QUEUE` drops included, is marked and counted per column. A start is never
   refused for load or the link.
3. **Row.** `RemoteAudio::Idle`; the row's meters stay 1a's.
4. **Unanswered subscribe.** Map wait (10 s) + 2 s (provisional, a few Wi-Fi round trips).
   Before acks (step 6) the taker can tell only what `source/levels` shows: the channel
   absent from the source's captured list (`SourceLevelsMeta.channels`, `meta.rs:582-584`) →
   *ketunkolo does not capture input 3* (`NotCaptured`); no levels at all → *ketunkolo
   starting…* or *no audio open*; captured, levels flowing, no audio → *ketunkolo sends no
   audio for input 3*, which cannot yet tell a lost subscribe from a refusal. An unattended
   consumer retries (E2).
5. **Cue on gaps (E6).** While a cued SPL meter's input second is wholly lost, its report
   carries *can't tell* for the meter subject, so the cue goes `fault` after 3 lost seconds
   (provisional, `STALE`'s 3 s) and returns at the first measured second; the log windows
   keep their judgement over measured time. Code: `jobs/spl.rs`, `control/osc.rs`.
6. **Clock of an engaged rig after idle** (servo handling; design in the tracker's note):
   - the servo coasts while undemanded; *stamps stopped* (`tracked.rs:82-86`) is
     suppressed then; coast ≤ `COAST_S` (60 s): the line continues, as today;
   - up to 1 h idle (provisional): `reset_phase` at re-demand (today only when frames
     return without stamps, `track.rs:637-640`), `last_stamp_at` cleared (as `:624`). It
     keeps the rate and its variance grown by `q_rate` × idle (`ac2-resampler/src/servo.rs:
     483-492,628-632`; (0.1 ppm)²/h, `servo/config.rs:50,176`): from a kept ≤ 0.5 ppm sd
     (`tests/it/servo_cross_rig.rs:94`) idle adds ≤ 0.02 ppm in 2 h. Acquired needs ≥ 0.9 s
     of stamps, phase sd ≤ 100 µs, rate sd ≤ 1 ppm (`servo.rs:574-580`). The first stamp's
     white term is `(stamp_white·fs)²·fs`, ≈ 2.2 ms at 96 kHz (`servo.rs:624-626`); after
     the second, √(33² + 7²) ≈ 34 µs: acquired at the second full second fed, **2–3 s**
     (`tracked.rs:13-14`, `servo.rs:478-482`), the pane *Tracked* meanwhile through
     `PHASE_GRACE_S` 10 s (`tracked.rs:87-93`), as today;
   - past 1 h: `full_reset`, ≈ 23 s from `RATE_PRIOR` (`servo/config.rs:127-130`), the pane
     *measuring ketunkolo's clock…*. Why: the configuration models rate walk at 0.1 ppm/h;
     boards cooling overnight may move more. The bound holds until 2a measures real rate
     walk over idle hours on the two tracked hosts; 2b replaces it;
   - engagement survives both resets; only `drop_stream` clears it (`track.rs:463-466,
     520-552`); phase consumers wait for acquired, others start by count and take the
     hand-over slip, marked; nothing is marked for the idle gap.
7. **Still true after 1d:** the joiner exists from open; the taker's fan-out wakes every
   period and copies local columns (A14) until step 9.

Tests (slow-tier two-daemon e2e; long idles on simulated time): 0 audio frames *encoded* on
the source over 10 min idle; first valid block within link offset + kernel + 2 round trips +
§2's waits, `restarts_averages` on it; tracked 7 ppm source idle 20 min then a TF: acquired
within 3 s of the first stamp, no valid phase before, phase error within 3 × the servo's
phase sd, the pane *Tracked* throughout; idle 2 h: ≈ 23 s, *measuring…*; engaged rig idle
reads *tracked · idle*; a link drop under a Spectrum: gap marks and a count; an unanswered
subscribe reads each of the three texts; a cued meter with its input cut: `fault` within 4
s, back after; idle rows: the source's over shows within 1 s with no audio flowing; a
local-only job unaffected by the joiner (A14).

### 1e. Recordings: first valid sample

Gap ranges already exist (`ac2-traces/src/raw/mod.rs:230-245,316`, filled at
`control/recording.rs:385,432`). New: per remote column `first_valid_sample`, so a cold
column's leading zeros are never read as audio; sidecar version 6 → 7 (`raw/mod.rs:31`). A
v6 sidecar is skipped by `rec.list` (`upgrade-versioning.md:45`), so 1e ships with the
in-daemon v6 → v7 conversion (`:310`; old recordings get no first-valid sample): existing
recordings stay listed. Test: a cold remote recording; a v6 fixture listed, converted once.

### Open design questions for the tracker's note

Facts and requirement each; the answers are that note's, reviewed before 1b–1d.
- **Q1. What feeds `Track::reacquire`, and the life of `rig.short` / `rig.long` across
  idle.** Facts: the audio-fed windows are passed to `Track::frame`
  (`remote/join.rs:503-510`); `reacquire` does a full reset when the servo's rate is more
  than 3 or 2 ppm off a window (`remote/track.rs:839-864`); `take_windows_stale` restarts
  them after a step hold (`track.rs:618,788-790`; `join.rs:511-516`); standing figures live
  on the link and control threads at 1/s, the servo on the fan-out. Requirement: no spurious
  full reset (23 s plus the gate) and no missed rate step under a *Tracked* verdict,
  including a 60 s window straddling an idle gap and the first 40–60 s after re-demand.
- **Q2. When `Track` is sent under standing, and `on_system_time` for dead or never-anchored
  columns.** Facts: `Track` is sent only when `held` is `NotLocked{CrossRate|OwnClock}` and
  every captured input is anchored on system time (`control/remote.rs:728-751`); the
  audio-fed judge says `NotLocked` at 40–60 s (`remote/peer_clock.rs:168-187`), standing
  at ten counted minutes (`remote/standing_verdict.rs:60,513-540`); the servo is fed by
  audio frames only (`join.rs:472-510`). Requirement: engagement only under demand (owner
  ruling); a rig with every column dead never blocks or fakes engagement.
- **Q3. The standing offset.** It does not exist: `remote/standing.rs:127-145` reports rates,
  `marks_for`, `ahead` and minutes. To define: the offset (mean of `local_at − remote
  index` over which window, referred to which instant, rounded how); its hand-off from the
  link thread to the fan-out; the `Anchor` kind it yields (the gate needs `SystemTime`,
  `control/cross_rig.rs:78-90`); whether `decide()`'s age check (`join_anchor.rs:147-171`)
  still runs; `remote-auto.md` §2.4's else-branches (147-150).
- **Q4. The idle rule.** Requirement 1c.4. To define: the bound, its noise allowance (from
  1b's journaled mark pairs once Q3 defines the offset), what is compared when.
- **Q5. A count slip and the anchor kind.** Fact: the slip sets `k` to an arrival placement
  while `i.anchor` stays `SystemTime`, so the gate still runs (`join_count.rs:159-174,
  209-219`): a misreadable delay, today rare, reachable at every re-demand after a drifted
  idle. Requirement: it must not happen; say what the anchor becomes.
- **Q6. An idle engaged rig under standing `NoMarks` or `MarksLate`.** Requirement: never
  `NotLocked` or FREE from absence of evidence; the heading says which evidence is missing.
- **Q7. `InputTrack` state when a ring is cleared at undemand within 60 s**
  (`remote/join.rs:144`). Requirement: a re-demand within `COAST_S` continues the line with
  no unmarked move.
- **Q8. The wait after a reopen.** Requirement: shown with its stage (*comparing clocks
  with ketunkolo, ≈ 7 min left* / *locking to ketunkolo's clock, up to 15 min*) and an
  estimate, never a bare *can't tell*. Question: may standing's raw (pre-hold) judgement
  (`standing_verdict.rs:513-540` holds it ten minutes) send `Track` earlier? It shortens
  the wait with no audio flowing unasked.
- **Q9. A reopen seen only on levels while idle.** Fact: engagement is cleared only by
  `drop_stream`, called only on an audio frame (`join.rs:738`, `join_place.rs:311,313`);
  idle, only standing sees a new run (`remote/standing.rs:12,279`). To define: what clears
  engagement, `k` and `track_sent` then, and what the row reads until the next demand.
  Requirement: not *tracked*.
- **Q10. A capture break on either rig while idle** (`LevelsMark.breaks` moved,
  `meta.rs:603-613`). 1c.4 keeps `k` unless the comparison exceeds its bound, so a smaller
  shift goes unmarked. Should a break force a marked re-anchor at re-demand regardless?

## 2. Timing between rigs without audio (step 2)

**Today.** Each `source/levels` frame (15/s, `meters.rs:26-35`) carries a `LevelsMark`
(`frame/meta.rs:595-613`): the hand-off's newest capture-stamped block, its stamp on the
source's system time, and its count of breaks. `remote/standing.rs` fits the cross-rig rate
on the marks (pupu ↔ ketunkolo: *levels only · clocks agree*). While a servo acquires, audio
is placed by count (`join_place.rs:167`); `DECIDE_S` 60 s is a display fallback, not a wait;
first engagement in simulation: 90 % within 303 s, the last at 615 s, `DECIDE_MAX_S` 900 s
(`tracked.rs:17-21`). The servo is fed per second, at ≥ 0.9 coverage (`track.rs:75,661`).

**Waits before the first valid sample**, every consumer: the subscribe round trip; the ring
fill to link offset + kernel (half length 28, `kernel.rs:41-43`); the stamp map, ≤ 10 s,
just after the source opened (`join_anchor.rs:14,95-98`); the anchor, ≤ 1 s (`:21`).

**The cross-rig gate** applies only to phase consumers (a TF or delay finder with reference
and measured input on different rigs), on the relation of 1b (`control/cross_rig.rs:78-104`).
Every other consumer (rig SPL meter, log, recording, single-input Spectrum or RTA) **never
waits on it**; it starts with `k` on arrival, with its reason (`remote-auto.md` §2.4), and
takes a later re-anchor as one marked realign. Each wait has a maximum: map 10 s, anchor
1 s, re-acquire after idle 3 s, or ≈ 23 s past 1 h idle, a stamp step set aside 60 s
then re-acquire, standing after a reopen ≈ 11 min, first engagement 900 s. After it the
pane reads *can't tell: …* and retries, never sitting in *starting…*.

**Step 2: rate measured while idle.**
- **2a, a shipped shadow stage, built by the tracker session** after its control form is on
  the hosts (that changes the source's stamps). A mark-fed rate estimate runs beside the
  audio-fed servo and is journaled, not used; it also journals the rate change across each
  idle spell on pupu ↔ CM4 and pupu ↔ ketunkolo, which sets 1d's 1 h bound. 2a opens no
  stream itself: it compares with the audio-fed rate only during operator-started jobs.
  This is M5.
- **2b, rate only.** Replaces the configuration's rate-walk model with a measurement: at
  re-demand after idle of any length the servo starts from the mark-fed rate, so only the
  phase is left (2–3 s) and the 1 h bound and its 23 s go. It never places audio. M5's pass:
  mark-fed rate within a bound of audio-fed (bound set by that session), unfed seconds on a
  weak link counted. If it fails, 2b does not ship and 1d's bound stays.
- Rate only (reasoned): a mark is one block's stamp, ≈ 150 µs against ≈ 33 µs per second.

**No marks, no standing relation** without a stream, capture stamps and a map at the source
and a stream at the taker (`track.rs:5-6`): C3, C4.

**Time-base moves vs stamp steps** (C6):
- (i) a time-base move, under the tracker session's control form: a glide, no re-acquire,
  said once: *delay moved 120 µs with ketunkolo's time base*.
- (ii) a GAP-flagged discontinuity (`join.rs:495-499`) or this rig's own break
  (`join.rs:352-356`): `reset_phase`, 2–3 s.
- (iii) a step found on the stamps: set aside `STEP_HOLD_S` 60 s with inputs by count
  (`track.rs:734-746`), then a full reset (`track.rs:598-624`), then ≈ 23 s.

## 3. Local metering: full, off the fan-out (step 4)

**Owner ruling, 2026-12-04:** every input stays fully metered, always.
- ≥ 2 meter workers take the shared batch as jobs do (an `Arc`), split by input groups (one
  worker when the stream captures two inputs or fewer: nothing to split); one
  at 77–126 % of a core would not fit. The fan-out keeps pop, block stats, calibration
  meters, clip end (`fanout_meters.rs`). Nothing changes on screen or wire; both rigs.
- Cheaper without behaviour change (step 12): true peak at the oversampling each rate needs
  (BS.1770 Annex 2 to be checked), SIMD on its 4-lane loop (`ppm.rs:265-270`).

**Set aside: tiered metering** (true peak, ballistics, loudness only on watched inputs). It
would save ≈ 0.8–1.3 cores at 64 × 96 kHz on an unpaired rig, nothing on a rig with an
admitted peer (`source/levels` carries every input's meters, as decided). Ruled out; it
returns only by asking the owner.

## 4. The audio stream between rigs (steps 6, 6b)

**Owner, 2026-12-04:** *"I dont personally require encryption on audio streams, could be
compressed if its easier on cpu, me believes not so obvious at this point, would benefit
from combining different outputs/inputs into same stream, some sort of authentication would
be useful though, no need to be bestest quantum protected security."*

### 4.1 Bundles (step 6)

One frame per block per taker, carrying every captured channel of the source that taker
holds. "Output" between rigs is the loopback or reference capture, read as any input
(`remote-auto.md` §4, §4.3: no generator over the network); no input/output tag.
- **Header** (all of it covered by the tag in 4.2): source incarnation, first sample index,
  frame count, set generation, channel list, part number and part count, byte length.
  Samples channel-major f32, a column one slice the resampler reads in place.
- **Set changes.** The taker's subscribe carries a request id. The source answers on the
  control link with request id, generation and the first sample index it applies from, at a
  block boundary, or an explicit refusal with its reason (not captured, other rate). The taker
  reads each frame's own list, so a channel joins or leaves on an exact sample; frames in
  flight of the old set stay valid for the channels they carry (B2).
- **Two takers, different sets:** one bundle per taker, from one deinterleave per block per
  channel held by anyone.
- **Parts.** A part is at most 256 KiB (provisional: one part then fits today's
  `DATA_WINDOW_MAX`, `flow.rs:29`, and stays far under `MAX_FRAME_BYTES` 2 MiB,
  `frame/mod.rs:19`, `MAX_DATA_PART_BYTES` `flow.rs:48`; set by M3's per-part cost). 64 ×
  1024 × 4 B = 256 KiB is one part, 128 × 1024 × 4 B two. A block's parts are charged
  against the window and dropped **atomically**: a block with a part lost gives no column,
  so a reference and its measured channel never see unequal loss (C11). Step 6 sizes the
  window in time, at least two blocks plus the link offset.
- **Replaces** the per-channel `audio/<ch>` frames (`frame/audio.rs`).

### 4.2 Authentication without encryption (step 6b, built only if M3 requires it)

**Threat model.** Accepted: anyone on the venue network may listen. Not accepted: an
unadmitted host subscribing audio; injected frames taken as the paired rig's. An on-path
host replaying the hello first gets listening plus a drop, both already possible on-path.
Denial of service is out of scope: marked gaps and a reconnect loop.

Control, pairing, set requests, credits, levels and marks keep CURVE in every form
(`link.rs:153-164`). Only frames move.

**Gate (M3).** First M3 measures CURVE on bundled audio and tries the cheap alternatives:
several CURVE connections per link, more libzmq I/O threads (`ZMQ_IO_THREADS`). If io + zmq
stays ≤ 25 % of one core on pupu-class at 64 × 96 kHz served (provisional; set by M3 against
the 3-of-4 criterion), CURVE stays and 6b is **not built**. The deciding figure: bytes/s
and core share through one libzmq I/O thread, source and taker, with and without CURVE,
bundled, 64 × 96 kHz; then with the CM4 as source.

**If built:**
- **Transport:** a NULL-mechanism ZeroMQ server socket inside `ac2-zmq` with **no ZAP
  domain**, so libzmq never asks the handler (`ac2-zmq/src/socket.rs:102-103`); the handler
  keeps refusing every non-CURVE mechanism (`zap.rs:503`). The change: one socket outside
  `SecureContext`'s "ZAP handler first" guarantee, behind a new explicit API with
  application-level tags; framing, reconnect and the credit window reused; its own review.
  Rejected: raw `std::net` TCP, which would rebuild all of that outside `ac2-zmq` and make
  M3 measure something else.
- **Before the hello:** at most 256 B within 2 s (provisional), else closed.
- **Port:** a fixed third port, 47822, next after the two existing; set in `--listen` and
  `rig.json`, named in the daemon's startup port report and firewall advice (`firewall.rs`;
  `docs/install.md:299-304`, one ufw rule per port), and in `docs/rigs`. Automation never
  opens it; the operator does. Taker text: *audio port 47822 on ketunkolo not reachable*.
- **Keys and hello.** Over CURVE, source → taker: a fresh 256-bit stream key and a
  single-use nonce, bound to the taker's admitted key. On the audio socket, taker → source:
  one hello = key id, nonce, tag over both under the domain "ac2 audio hello". The source
  burns the nonce on first use. Source → taker: frames tagged under "ac2 audio frame". A new
  key per stream open, per source incarnation and per rejoin.
- **Tags.** Each frame's tag covers the whole header and the samples. Order on (incarnation,
  sample index, part): the index strictly increases, gaps allowed; anything else is refused.
- **Two takers, one set:** the payload is hashed once, then a per-taker tag over digest +
  header. Under CURVE sharing saves nothing: each connection encrypts its own copy.
- **Bad tag or order:** framing is lost on a byte stream: close, re-key over CURVE, back off
  (250 ms doubling to 5 s), count, show on both rigs.

Forms: CURVE (cipher + MAC pass; content too); an HMAC-SHA-256 tag (`sha2` already a
dependency) or keyed BLAKE3 (new dependency, expected cheaper, unmeasured), one hash pass,
origin, integrity and replay, not listening; admission only fails the threat model. Between
HMAC and BLAKE3 the measured cost decides; not an owner decision.

### 4.3 Compression (measurement M8 only)

No step until measured. Lossless only: measurement audio must arrive bit-exact.
- **First candidate (owner: *"zfs-style lz4 is surprisingly cheap … if 'block size' is
  large enough then it might be worth it"*):** LZ4 per bundle with early abort (stored raw
  when the block does not shrink), with and without a byte shuffle in front. Block = one
  bundle: 64 KiB at 64 channels × 256 frames. Per-channel 1 KiB frames are too small;
  bundling is what makes it possible.
- Others: 24-bit packing of a 24-bit converter's samples (−25 %, almost free); zstd level 1;
  FLAC-style prediction (high cost class).
- Judged on bytes saved on a mixed bundle (live, silent, unpatched; 24-bit data in f32) and
  CPU on all-pink-noise with the abort.
- Expected (reasoned, not measured): large on silent channels; about a quarter with shuffle
  on 24-bit data; nothing on noise. It helps only if M3 shows bytes, not CPU, are the
  bottleneck.

## 4.4 Load shown, overload honest (step 8)

Owner, 2026-12-04: *"its operators responsibility to manage the load, important here that
operator actually understands the load (topbar CPU/DSP %)"*; *"it is not trivial to estimate
network capacity automagically."* Nothing refuses a start for load or link.

**Today** (`ac2-scene/src/health.rs:205-290`; `DaemonHealth`, `meta.rs:716-748`, per
keepalive, `ac2d/src/health.rs:1-6`): *CPU* whole host, warning 85 % (`health.rs:14`), so
four idle cores hide one saturated thread; *app CPU* with a remote daemon; *DSP* the audio
callback's share of the period, 1 s mean, warning 70 % (`health.rs:17`), without fan-out,
meters, jobs or link; *xruns*; *Mbit/s* daemon to app; *fps*. Shown nowhere: a job that
falls behind loses batches and restarts its averages, uncounted (`fanout.rs:7-8,896-900`);
link drops, journal only (`link.rs:612-615`, `peers.rs:167-186`); a paired rig's load.

**Step 8** (`DaemonHealth` grows; PROTO bump). Owner, 2026-12-04: *"dont bloat the top bar,
use mouse hover dialog to dig in with details if needed, show only relevant always"*. So the
bar gains no item: *DSP* changes meaning (item 1), and an item appears only while it has
something to say — *overload* while counts rise, *NET* only when not *good*, a rig taken
from only when its DSP is past the warning or it drops. Everything else below (each share,
counts, every link, Mbit/s between rigs, other rigs' figures) lives in the hover detail of
the item it belongs to. A bar with nothing wrong reads as today's.
1. **DSP %** = the busiest real-time-critical share, named: the largest of the callback
   load, the fan-out's busy share (its hand-off passes and the control messages between
   them, over wall time), the busiest job's, the fullest job queue (share of the audio
   that job may queue: `JOB_QUEUE_S`, a recording's `record::QUEUE_S`; a replay's own jobs
   are waited for, so their queues are no share). The tap runs inside the fan-out pass, so
   its cost is in the fan-out's share until it has a thread of its own (step 5). The stream
   meters' programme detectors run on meter workers (step 4), shown until the next wire
   change as jobs (*job*, their queues in the fullest queue); a *meter* owner of their own
   comes with that change. Until then, plainly: a meter worker behind delays every levels
   frame by up to its queue bound (`JOB_QUEUE_S`, about 2 s), then releases them in order
   with their own stamps; past the bound it loses blocks, which read under *blocks lost*
   even with no measurement running. From 70 % the bar names it (*DSP 82 % fan-out*), and keeps the name
   down to 65 %; the detail lists each. *CPU* stays.
2. **Overload counts**: blocks a job lost and hand-offs finished after the next one at the
   cadence was due (*late hand-offs*: a slow pass, or a wake a whole cadence late); link
   frames dropped per column with NET (item 3). *overload*, last on the bar, in the warning
   colour for 5 s after either rose; the detail: each count since the stream opened. Xruns
   keep their own bar item. History: journal only (as 4.5).
3. **NET**, network quality: one item, the worst link named; each link in the detail. No
   utilisation % (owner: *"percentage is equally difficult"*). Only what the rig measures
   on its own links over the last 10 s: send-queue fill (outbox, peer window; share of
   their bound in time), audio frames dropped, share of audio lost, level frames late (past
   2 of their periods). States, thresholds *provisional*, set by M3 on wired LAN and
   ketunkolo's Wi-Fi: *good* (nothing lost or late, queues < 25 %); *strained* (queues
   ≥ 25 % or level frames late, no audio lost); *dropping* (any audio lost). Mbit/s beside
   it as a plain figure: *NET dropping ketunkolo 2.1 % · 40 Mbit/s*.
4. **Rigs taken from**: each one's DSP %, overload and NET, carried 1/s on the link, since
   this rig's demand causes that load: *ketunkolo DSP 91 % · serving 40 Mbit/s*.
5. **Per-link status view** (`ac2 status`, one app view): who reads what (job, recording,
   which rig), Mbit/s incl. levels, drops per column, servo state.

**Each consumer under overload** (owner's ruling): a measurement's lost blocks gap-marked,
excluded from averages (first: today's restart, `fanout.rs:899`, counted and named); a
recording's sidecar lists gap ranges (today remote gaps only, `raw/mod.rs:221,316`); SPL
meter and log count lost time by C13's coverage rule; a cue reads `fault` (1d item 5). No
silent degradation: no coarser FFT, no thinned metering.

**The source protects its own** (requirement, D21): serving never costs its own jobs; an
unattended meter's log is never the victim; serving degrades first, drops counted on both
rigs. Mechanism chosen by M3: the tap after local jobs (step 5 moves it off the fan-out); a
bounded serve queue per taker dropping oldest (today the tap outbox holds 2 s,
`control/remote.rs:40,431-437`; sized in time by step 3); lower OS priority for tap and I/O
threads than for fan-out and meter workers.

## 4.5 A rig's clock state where it is used (owner, 2026-12-04)

**Today.** A paired rig's heading in the measurement list carries a clock tag after its
rate, `AGREE`, `FREE`, `TRACKED +7.3 ppm`, `TIMING`, `UNKNOWN`, words in the tooltip
(`ac2-scene/src/rig_tree.rs:61-77`, `clock_domain.rs:1-24`), judged from the standing
relation where no stream runs (`clock_domain.rs:8-11,455-475`): an idle rig already shows
it. A cross-rig TF says its relation in title, status, banner and list cue
(`cross_rig.rs:1-5,100,160,204`). Not said: the reason on the heading itself (*clocks not
locked*, *level frames late*, *system clock not synced*), nor the state to single-rig
consumers of remote audio (Spectrum, SPL, recording on a CM4 input).

**Added.** The heading states the current reason in words while it lasts. Every start that
takes a rig's audio says that rig's clock state before it starts and on its pane while it
runs: *CM4: clock not synced to pupu*. When the state clears the words go; history is in
the journal only: no banner, no mark for a recovered event.

## 5. Corner cases

Columns **today / should / shown / test**; the step that makes each true in brackets
([1] = within 1a–1e), one table in groups: A demand starts, B demand ends and is shared,
C clocks, D sources and load, E unattended. Before step 9 there is no picker: a refusal
happens at start, with the same words.

| case | today | should | shown | test |
|---|---|---|---|---|
| **A. Demand starts** | | | | |
| A1 demand starts mid-stream [1d] | — | §2's waits; `restarts_averages` on the first block; a log counts the time before as lost | *audio from ketunkolo starting…*, a phase consumer adding which clock wait | TF 60 s after open, and 2 s after the source opens |
| A2 re-demand while a sibling runs [1c] | rig bump restarts siblings (`join.rs:727-747`) | no bump, same `k` | — | 1c sibling test |
| A3 start after a long idle [1c, 1d, 2] | *stamps stopped* after 60 s (`tracked.rs:82-86`), placement from the coasted line | 1c requirement 4, 1d item 6 | agreeing: nothing; tracked: *Tracked* through 2–3 s; past 1 h *measuring ketunkolo's clock…* (≈ 23 s) | 1c idle tests, 1d 7 ppm test |
| A4 a measurement gains or loses a remote input [1] | moves feeds (`fanout.rs:451-453`) | one stated restart | *restarted: input from ketunkolo added* | set inputs on a running Spectrum |
| A5 inputs of two remote rigs in one job [—] | TF refused (`control/remote.rs:924-932`); recording allowed | keep both | as today | TF refused, recording records |
| A6 source at another rate [1] | refused at config (`control/remote.rs:404-411`) | refused at start; a running consumer when the source reopens at another rate holds with `RateMismatch` and resumes when the rate returns; unattended retries | *ketunkolo runs 48 kHz* | reopen the source at 48 kHz mid-TF |
| A7 periods differ, 1024 / 64 [1] | link offset from the source's period | link offset ≥ source period + taker period + kernel; an operator setting below that is raised and shown | link offset in status | both directions, 30 min: no drop, no restart |
| A8 many starts at once [3] | each subscribe a generation change under a mutex on the source's fan-out (`tap.rs:77-91`) | one request id per command per source; the source's fan-out pass stays under one period while applying it (provisional, M3) | refusals name what did not start | 64 channels in one command and in 64 commands: generations = commands; max pass < 1 period |
| A9 64 channels read at once [6, 8] | 24 000 msg/s at 96k/256; a 256 KiB window = 10.7 ms of 64 × 96 kHz; oldest dropped past it (`peers.rs:167-186`, journal only) | runs: drops marked and counted, nothing refused; step 6 bundles, time-sized window; step 8 shows load and NET (16 an expectation of where overload begins) | *N remote channels at once at 96 kHz on this rig*; drops per column | 64 channels, harness delay 1 / 5 / 20 ms: no drop at 1 ms, counted marked drops at 20 ms |
| A10 a link that cannot carry a start [8] | nothing refuses; §2.4's refusal not built | runs (owner's ruling): nothing judged or refused; gaps marked, counted, shown; network quality on the top bar | *NET dropping ketunkolo 12 % · 18 Mbit/s* | throttled harness link: marks and counts, the job keeps running |
| A11 sweep, walk sweep, sync averaging remote [—] | refused (`remote-auto.md` §4.4) | keep | refusal text | scene |
| A12 delay finder or IR started cold [1] | — | a result only from a window wholly after the later of both columns' first valid samples, past the kernel; a find spanning a realign discarded | *finding delay…* | first result within window + 1 s |
| A13 armed (sweep, generator) [1] | — | armed is not demand | — | arm: 0 subscriptions |
| A14 local-only job while the joiner exists [1] | local feed (`fanout.rs:786-790`) | keep | — | frame timing equal with and without a joiner |
| A15 period 64 at the source [8] | 96 000 msg/s for 64 channels | runs; overload expected past ≈ 4 channels at 96 kHz/64 before step 6; shown | top bar | 64 channels at period 64: counts on both rigs, the source's own meters intact |
| A16 partial start across a job's columns or two rigs [1d] | — | all or nothing per job: a column refused for a reason other than load (not captured, other rate) holds the job with the reason, never a half-fed TF | reason | one column not captured |
| A17 SPL calibration on a remote input [1] | — | refused: calibration is the owning rig's (`remote-auto.md` §2.1) | *calibrate on ketunkolo* | scene |
| A18 a gated job holding a stream for long [1, 8] | — | the job's pane says *holding ketunkolo input 3: <wait>*; from step 8 also in status | pane text | phase consumer on an unacquirable rig |
| **B. Demand ends and is shared** | | | | |
| B1 last consumer stops [1] | — | unsubscribe at once | row *idle* | 0 frames encoded within a round trip |
| B2 start and stop in one control turn; unsubscribe in flight [1, 6] | — | counted after the whole command; frames of the old set judged by generation, never as the new start | — | scripted |
| B3 a job stops while its stream is in a gap [1] | — | demand drops; no wait | — | stop during a source restart |
| B4 two jobs, apps or rigs on one channel [1] | prefix counts (`io.rs:76-93`) | consumers counted per column, one subscription per link | holders in status | stop one of two TFs: audio continues |
| B5 a taker that vanishes [3] | `kill -9`: `EHOSTUNREACH` at once; a power cut: nothing until `STALLED_AFTER` 60 s (`peers.rs:59`) | a peer holding audio with no credit for 10 s (provisional, longer than a Wi-Fi roam; M3) dropped; on reconnect the taker restates current demand only (`link.rs:583`, `:398-410`); an unattended meter resumes with a marked gap | — | black-holed link: encoding stops within 10 s; the log marks the lost time |
| B6 one rig key, several connections [3] | up to 8 (`peers.rs:71`) | one audio stream per key, a newer connection's subscription replacing; two connections with one key live at once from different daemon incarnations → *two daemons use ketunkolo's key*, refused until one is gone 60 s; a reconnect of the same incarnation is a flap, never refused | text on both rigs | cloned key: refusal; flapping link: no refusal |
| B7 session or autosave restored [1] | no demand stored | no stream until a job runs | — | restore: 0 subscriptions |
| B8 back-pressure [3] | outbox non-blocking; per-peer drop-oldest | a slow taker never blocks the source's fan-out or callback | drops in status | stalled taker: source jobs unaffected |
| B9 unsubscribe lost, link drops [1] | rejoin restates `self.channels` | current demand at rejoin | — | drop the link at a stop |
| **C. Clocks** | | | | |
| C1 handover from count to servo inside a measurement [1d] | marked slip, averages restart | once for a non-phase consumer started during an acquire; never for a phase consumer (it waits) | *realigned to ketunkolo's clock at 14:03* | until engaged or 960 s: non-phase 1 slip, phase 0 |
| C3 source has no stream [1] | no marks | non-phase wait with reason and retry; phase *can't tell* at maximum | *ketunkolo has no audio open* | e2e |
| C4 no stamps or no map [1] | no marks | on arrival with its reason; never *clocks agree* | *no capture times from ketunkolo* | stamp-less harness source |
| C5 a stream reopens [1] | windows restart (`remote/standing.rs:12-13`) | standing starts over: agreement in about a minute, `NotLocked` at ten counted minutes; the first phase consumer waits (Q8) | *measuring clocks…* | taker reopen |
| C6 time-base move or stamp step [1d, 2] | §2 (i)–(iii) | as §2; while idle the servo sees none, the next demand per 1d item 6 | (i) once; (ii) nothing (*Tracked* through `PHASE_GRACE_S`); (iii) *measuring ketunkolo's clock…* | (i) controller on the replayer (M7); (ii) GAP discontinuity mid-TF, acquired in 3 s; (iii) stamp step mid-TF, 60 s aside then ≈ 23 s |
| C7 step on the taker; both rigs in one minute [1] | — | as C6 on each; two steps in one minute one break | current state on the heading and using panes (4.5) | replayer, both rigs |
| C8 system clock unsynced after a cut [1] | — | standing *can't tell*; rig meters meter; cross-rig TF gated | reason | harness flag |
| C9 non-phase consumer during a clock problem [1] | — | never waits on the gate | reason | rig meter with map withheld |
| C11 reference and measured input on different rigs [1d, 6] | — | step 1: a gap on the remote column marks that block's TF data, never averaged; step 6: atomic parts give equal loss | — | drop remote frames: TF marks, no bias; drop one part: no column of that block |
| C12 wall-clock step during an unattended log [11] | — | rows monotonic; the step one marked row; no Leq window spans it unmarked (UTC stamps) | marked row | replayer |
| C13 Leq / band-log windows over gapped audio [11] | — | each window states its lost time; below 90 % coverage (provisional) reads *can't tell*; the new column bumps the SPL / band log version (`spl_log.rs:40`, `band_log.rs:41`) | log column | gapped harness |
| C14 xrun or capture break on the taker under a cross-rig TF [1] | `reset_phase` on this rig's break | marked; phase consumer waits 2–3 s (`reset_phase`) | *this rig's capture broke* | harness xrun |
| C15 levels starved on a weak link [1] | newest-replaces slot (`peers.rs:4-10`) | unfed seconds read as standing *can't tell: marks late*, never a clock fault; levels bit rate shown | status | throttled link, 8 peers |
| **D. Sources and load** | | | | |
| D1 prefix over-send [3] | `audio/1` matches `audio/10`–`19` (`io.rs:59-61`), dropped later (`peers.rs:651`) | exact topics | — | encoded = subscribed × blocks |
| D2 source restart, link drop [1] | reconnect 250 ms → 5 s (`link.rs:46-47`) | demand survives; one marked gap; standing restarts only after a reopen | *no audio from ketunkolo* | restart mid-TF |
| D3 a remote input disappears or changes [1d] | identity is rig id + device channel (`remote-auto.md` §2.1) | not captured → `NotCaptured`, owner's ruling; resume only on the same device name and, where known, microphone serial; else hold with the reason | *ketunkolo no longer captures input 3* / *input 3 on ketunkolo is now another device* | shorter map; another device |
| D4 A↔B at 64 [—] | a rig serves only its own inputs (`control/remote.rs:442`) | keep | — | A↔B 32 each, 1 h |
| D5 source protection [5, 8] | any admitted rig may subscribe every channel (`peers.rs:222-228`); the tap shares the fan-out | no limit (owner, 2026-12-04); the source protects its own (4.4): serving degrades first | on the source: *serving 12 channels to pupu, 40 Mbit/s* | D21 |
| D6 384 kHz / 64-frame periods [4] | 6 000 wakes/s with joiner or tap (`fanout.rs:832-835`) | hand on every 2nd period below 1 ms (provisional, M2) | — | JACK dummy, bench |
| D7 per-job deinterleave at 64 [12] | stride over the batch (`fanout.rs:115-119`) | M2 measures | — | M2 |
| D8 memory, stalled taker [3] | ≈ 227 MB; tap hwm set once (`outbox.rs:54-56`) | outbox bound in time; RSS in status | RSS | stalled taker, CM4 included |
| D9 loudness above 192 kHz [4] | none (`loudness.rs:35`) | *loudness not defined at 384 kHz* | text | scene |
| D10 subscribe flood [3] | admitted keys only; 4096 per connection (`peers.rs:64`) | ≤ 10 set requests/s per peer (provisional) | — | flood test |
| D11 naming for 64 [9] | 64-row page unverified | group by device and rig, filter, range pick | — | scene, 64 names |
| D12 meter bridge 64–128 [—] | Programme pane ≤ 8 (`layout.rs:111`) | M6 | — | frame time |
| D13 source's calibration or mic curve changes under a taker's SPL [10] | — | the source's levels carry the revision; the taker's log marks the change row | marked row | change cal mid-log |
| D14 admission removed or network off at the source [1] | `FlowNotice::NetworkOff` | consumer holds with *ketunkolo stopped sharing*; unattended retries | reason | harness |
| D15 mixed PROTO during roll-out [1] | — | rig row *ketunkolo runs another version*; local meters unaffected | heading | two builds |
| D16 taker reopens at another rate or period [8] | — | its demand runs at the new rate; overload shown | top bar | reopen at 192 kHz with 64 remote |
| D17 disk full or slow under a 64-channel recording (88 GB/h at 96 kHz) [—] | — | recorder never back-pressures the fan-out; the file closes valid, RF64 switch tested; drops counted | *recording stopped: disk full* | small scratch disk |
| D18 audio port blocked, CURVE up [6b] | — | *audio port 47822 on ketunkolo not reachable* | text | firewall rule |
| D19 bad tag [6b] | — | closed, re-keyed, backed off, counted on both rigs | counts | harness injector |
| D20 hello replayed by an on-path host [6b] | — | the nonce is single use: a replay after the taker's hello is refused; one sent first takes the stream, the taker's hello then fails and is shown on both rigs | *audio hello refused* | harness race |
| D21 a taker asks 64 channels of a CM4 [5, 8] | the tap on the CM4's fan-out | the CM4's own meter and log lose nothing; serving drops first, counted on both rigs (4.4) | *pupu: ketunkolo DSP 97 % · serving dropped 12 %* | 64 × 96 kHz asked of the CM4 under its rig SPL log: 0 lost seconds in its log |
| D22 overload on a rig nobody looks at [8] | journal only | journaled with counts; detail counts since open; no mark for the past | counts | forced overload, app opened later |
| D23 top bar on a 64-channel session [8] | — | the load figures add no frame time at 30 fps | — | M6 with 64 meters: fps unchanged ± 1 |
| **E. Unattended** | | | | |
| E1 rig meter or log on another rig's input [9, 10] | — | owner's ruling: the owning rig meters and logs it, this rig shows its values | *waiting for ketunkolo: <reason>* while no values | cut both rigs in either order |
| E2 unattended start that would be refused (other rate, not captured, not paired) [1d] | — | never terminal: retry 250 ms doubling to 5 s, lost time counted | *waiting for ketunkolo: <reason>* | harness refusals |
| E3 cuts in each order; source absent for hours [1] | — | retry ≤ every 5 s; one log line per state change; RSS within 10 % over 24 h simulated; nobody subscribed → 0 audio bits | — | accelerated long-absence e2e |
| E4 recording a remote input [1d, 1e] | joined feed (`control/recording.rs:146-149,312-313`) | starts at the operator's start, never waiting; remote columns zeros until valid; first valid sample (1e), gap ranges as today | — | record cold, across a source restart, source absent |
| E5 M2/M3 disturbing a production unit [0] | — | the run aborts on the unit's xrun or drop counter | — | see Measurement plan |
| E6 cue outputs on a remote gap [1d] | a cued meter silent for `STALE` 3 s is `fault` (`control/osc.rs:38-42,144-160`), but a lost second is not silence: skipped (`jobs/spl.rs:381-409`, `ac2-core/src/leq.rs:218-231`), emitted with `measured` 0, no log row (`spl.rs:438`), judged (`:482-487`), reported each second with a cue (`:709-713`): the cue keeps the last verdict | 1d item 5 | `fault` | cut the remote input under a cued meter: `fault` within 4 s, back after |

## Order

Joiner and servo steps (1b–1d, 2, 7, 9): the tracker session's note, built or reviewed by
it; 2a waits for its control form on the hosts; step 0's simulated time before 1c, 1d. On
disk per `upgrade-versioning.md`: `rig.json` converted by the daemon (§4); sessions read the
previous version (§3, not built: a bump sets the autosave aside for salvage); SPL log, band
log and raw sidecar carry their own versions (`spl_log.rs:40`, `band_log.rs:41`,
`raw/mod.rs:31`).

| step | what | acts on | files | wire | on disk |
|---|---|---|---|---|---|
| 0 | harness: configurable fake (rate, ppm offset, channels, period) with capture stamps that match across two daemons (drift model at `ac2-audio/src/fake/mod.rs:25-27`, stamping unchecked); link delay / black-hole shim; journal replayer; simulated time for the joiner and servo | — | `ac2-audio` fake, `ac2-e2e` | no | no |
| 1a | row meters from `source/levels` | the false `overs = 0` | `link.rs`, `jobs/meters.rs`, `control/levels.rs`, `ac2-proto`, `ac2-scene` | yes | no |
| 1b | standing as `held`; field comparison before the audio-fed relation goes | — | `control/remote.rs`, `control/standing.rs`, `remote/tracked.rs`, `remote/join.rs` | maybe | no |
| 1c | `k` per rig from a standing offset; slip per rig | delay moved by stamp error | `remote/join*.rs`, `remote/standing.rs` | no | no |
| 1d | demand, column states, idle servo, unanswered subscribe, gap counts, cue on gaps | 3.3 Mbit/s per idle channel at 96 kHz (P) | §1d, `jobs/spl.rs`, `control/osc.rs`, `remote/track.rs` | yes | no |
| 1e | sidecar first valid sample, v6 → v7 in the daemon | unmarked leading zeros | `ac2-traces` raw, `control/recording.rs` | no | sidecar 7 |
| 2 | 2a shadow mark-fed rate and idle rate walk (tracker session); 2b rate from marks at re-demand, if M5 passes | ≈ 23 s past 1 h idle | `remote/standing.rs`, `remote/track.rs`, `ac2-resampler` servo | no | no |
| 3 | exact interest; one generation per request; audio peers dropped after 10 s without credit; outbox bound in time; one stream per rig key | — | `io.rs`, `tap.rs`, `peers.rs`, `outbox.rs` | no | no |
| 4 | meters off the fan-out, ≥ 2 workers, both rigs | `Programme::push` 86 % of fan-out busy (B) | `fanout.rs`, `jobs/meters.rs`, `jobs/programme.rs` | no | no |
| 5 | tap deinterleave and encode off the source's fan-out, unless M3 shows it may stay | source fan-out per channel (B) | `remote/tap.rs`, `fanout.rs` | no | no |
| 6 | bundles (4.1); request ids and generation acks; window in time; nothing refuses (owner's ruling) | per message (B) | `tap.rs`, `link.rs`, `ac2-proto` frame and flow | yes | no |
| 6b | only if M3 requires: tagged audio on a NULL socket, port 47822 (4.2) | CURVE per byte | `ac2-zmq` (new API, own review), `remote/`, `firewall.rs`, `docs/install.md`, `docs/rigs` | yes | `rig.json` (port), u-v §4 |
| 7 | per-column resampling off the fan-out | `Resampler::pull` 1.56 % per input (P) | `remote/join.rs`, `track_input.rs` | no | no |
| 8 | **load shown** (4.4): DSP % of the busiest real-time thread, overload counts, network quality, the same for each rig taken from; clock state at the point of use (4.5); per-link status view: holders, Mbit/s incl. levels, drops per column, servo state | overload unseen | `health.rs`, `fanout.rs`, `peers.rs`, `ac2-proto` health, `ac2-cli`, `ac2-scene` top bar | yes | no |
| 9 | `remote-auto.md` stage 1b remainder: `InputRef`, joiner built empty, pickers, `peer/<rig>/levels` (1a's copy goes) | taker wakes and local copy | `control/remote.rs`, `remote/join.rs`, `ac2-proto`, `ac2-ui` | yes | session (u-v §3), `rig.json` |
| 10 | rig meters and logs on another rig's microphone: values from the owning rig (owner's ruling) | — | `control/rig_meas.rs`, `jobs/spl.rs` | yes | `rig.json`; SPL log `# rig:` |
| 11 | SPL and band-log lost time and coverage (C12, C13) | — | `ac2-traces` `spl_log`, `band_log` | no | SPL and band log versions |
| 12 | FFT shared across Spectra on one input, window and size; true peak by rate, SIMD | rustfft ≈ 16 % (P); `true_peak_over` 57 % (B) | `jobs/spectrum.rs`, `ac2-core/src/ppm.rs` | no | no |

**Acceptance per step**, against M1–M4 baselines:
- 0: fake at 64 channels, 48–384 kHz, periods 64–1024, two daemons ±7 ppm, matching
  stamps; reproducible shim; PROTO 113 journals replayed; 20 min idle simulated in < 10 s.
- 1a–1e: their tests; 1b's 24 h comparison read by the owner before the audio-fed relation
  is deleted; 1c's on-rig delay across idle.
- 2: 2a journals idle rate walk over ≥ 7 nights; with 2b a re-demand after 4 h idle
  (simulated, then on rigs) is acquired within 3 s of the first stamp.
- 3: encoded = subscribed × blocks; black-hole bound 10 s; B6 tests.
- 4: L-6 and L-meter64 at 64 × 96 kHz: fan-out < 50 %, total < 3 cores.
- 5: D21; source fan-out < 50 % serving 16 channels.
- 6: 64 × 96 kHz remote + L-rec64 on wired LAN: messages/s = blocks/s × parts, no drop at 1 ms
  RTT; a throttled link marks and counts, nothing stops.
- 6b: bad tag closes and re-keys; a replayed hello refused; an unadmitted key gets nothing;
  M3 repeated fits the gate.
- 7: 8 local + 64 remote, L-rec64: taker fan-out < 50 %, < 3 cores, or the edge stated.
- 8: forced overload: each count shows on both rigs' top bars within 2 s; DSP % names one
  saturated thread beside 3 idle cores; network quality turns *dropping* on a throttled
  link; D22, D23.
- 9: `InputRef` round-trips (sessions, CLI); no remote demand → 0 joiner wakes per period.
- 10: a rig meter on a remote input survives cuts in both orders with a marked gap.
- 11: C12 and C13 tests; old logs set aside or read per their version rule.
- 12: two Spectra on one input with one FFT cost about one; results bit-identical to unshared.
- Target: the verdict rows, 30 min each, or their overload edge stated from measurement.

## Measurement plan

All runs depend on step 0. **Leaving rigs alone:** on pupu or the CM4 a second `ac2d`, fake
backend, scratch config, `--no-mdns`, beside the unit, never replacing it or its jackd; under
a CPU quota; aborted on the unit's xrun or drop counter; in a slot the operator gives. A
64-input JACK dummy only on the bench; the CM4 as source needs a port the operator opens.

| run | what | loads | reports |
|---|---|---|---|
| M1 | rate scaling, local (done) | L1, L2 | table above |
| M2 | channel scaling, local; bench, then pupu second daemon | 8/16/32/64 ch × 48/96 kHz × L-idle, L-6, L-meter64 (networked app, CURVE), L-meas 8/16/32 at 256; 192 and 384 kHz at 64 ch L-6; periods 64, 1024 at 96 kHz L-6 | per thread, total cores, RSS, perf split, per-job cost vs channels |
| M2-R | recorder and disk | L-rec64, 5 min each at 48/96/192 kHz and 16 ch at 384 kHz (≈ 7–15 GB a run) on pupu's disk, scratch dir | recorder thread, write rate, RSS |
| M3 | remote | 1/8/32/64 ch at 96 kHz, then rates at 8: two daemons on one host (splits fixed / per message / per byte); bench → pupu and pupu (second daemon) → bench over the rig LAN; CM4 as source; CURVE vs NULL on bundles, more connections, more I/O threads | per thread both ends, drops, credit stalls, RTT, bytes/s per I/O thread (decides 5, 6b) |
| M4 | on rig | pupu with `~/ac2-test/tools/perf` before and after each step | per thread |
| M5 | marks as rate feed | step 2a, 24 h, pupu + CM4 and ketunkolo (Wi-Fi) | mark-fed vs audio-fed rate; rate change across each idle spell (sets 1d's 1 h); whether the 2 ppm bound over 40–60 s holds with marks at 15/s on a weak link; unfed seconds; the servo's real phase sd |
| M6 | app | 64 and 128 meters, 64-row page | frame time |
| M7 | journal replayer | PROTO 113 time-base journals into the standing feed and servo | C6 (i), C7, C12 |
| M8 | lossless compression, offline on the bench | 4.3 candidates on a mixed bundle and on all-pink-noise; rig recordings stay local | ratio, ns per byte, against M3's CURVE cost |

About 60 runs of 30 min (M2-R 5 min), against a full matrix of over 100 h.

## Found on the way

Bench: `--no-mdns` stopped the advert, not the browse (multicast queries sent; it now stops
both); `--listen` is
refused with `--ephemeral` (harnesses use a scratch config); the CLI would not take a remote
stream channel (32769) as `--input`.

## Decisions (all closed 2026-12-04)

Decided before, not asked again: streaming only while a job reads (`remote-auto.md` §2.4);
`k` once per incarnation (§2.4); the relation on the standing feed (§5.1, §9); paired rigs'
levels (§3); no generator over the network (§4); identity by rig + channel (§2.1).
Engineering, stated not asked: linger 0 s; wake pacing; packing; CURVE or tagged audio
(M3); HMAC or BLAKE3 (measured cost); the remote recording's start (E4); Leq windows below
coverage read *can't tell* (C13); a cue reads `fault` on a lasting remote gap (E6); idle
carries levels, ≈ 0.9 Mbit/s per peer at 64 inputs; the kept rate trusted up to 1 h idle
(provisional, set by 2a); 1c.4's measured re-anchor of `k` within an incarnation, marked,
which §2.4 does not list (slip-equivalent); 1a's copy into `session/levels` until step 9.

**The owner's rulings, 2026-12-04:**
- **Local metering:** full, always on, off the fan-out (§3).
- **Audio between rigs:** authenticated, encryption not required (4.2); bundled (4.1);
  nothing flows until asked.
- **Channels served or read:** *"how many it is necessary, its operators responsibility to
  manage the load"*: no limit, no reservation; *Expected* states where overload begins.
- **Edge of local work:** run and show overload (4.4); never refused or silently degraded.
- **Rig meter or log on another rig's microphone:** the owning rig meters, logs and sends
  values (step 10); replaces `remote-auto.md` §2.5 item 1 for them. Cost: this rig's cue
  outputs (OSC, Art-Net, sACN) cannot act on that microphone.
- **A remote input that disappears:** hold with the reason; resume only on the same device
  (and microphone, where known).
- **Link capacity:** *"percentage is equally difficult, so saturation metering could be
  more useful ie. 'network quality'"*: no capacity judgement, no 2 s check, no %; network
  quality (4.4 item 3); gaps marked, counted, shown; nothing stops by itself.
- **Clock state:** *"it should be atleast obvious at the point when audio is needed"*: the
  current state on the heading and wherever the rig's audio is used (4.5); history only in
  the journal.

**Read from the rulings, awaiting the owner's confirmation:** the static refusal of
`remote-auto.md` §2.4 (window arithmetic against the link offset; decided, not built) is not
built, since nothing refuses for the link.

## Unknown

- Unmeasured: any 64-channel figure; remote at 96 kHz; per-message, per-byte and fixed costs
  of io, zmq/CURVE and link; CURVE's share of bundled audio; compression ratios on
  measurement signals; recorder and disk; the app's 64–128 meters; the JACK callback at 64
  ports on pupu; pupu's and the CM4's RAM; the servo's real phase sd on rigs; real rate walk
  over idle hours (2a); the standing windows' scatter (1b's comparison), and whether the
  2 ppm bound over 40–60 s holds with marks on a weak link (M5).
- Not recorded: pupu's loudness source count at measurement.
- Not determined: BS.1770 Annex 2 for true peak above 48 kHz; what an SPL job reports when a
  window has nothing measured (`ac2-core/src/leq/judge.rs:24-27` gives no judgement).
