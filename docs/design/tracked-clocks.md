# Tracked clocks: a transfer function with a rig whose interface runs free

Status: **stage 1 built**: tracking on the capture stamps (*TRACKED*). **Not built:** stage 2,
the audio trim and the state LOCKED (§5, §6, and wherever the text below names them). Extends
`remote-inputs.md` (§3.5 there is the background and the measurements; this note puts the
resampler on the taking rig instead of the source).

## What the operator gets

The CM4 with its USB measurement mic (+7.3 ppm, no clock input) stands at FOH. pupu plays pink
noise into the PA and has its loopback. Today pupu can take the CM4's mic for spectrum, RTA
and SPL, but a transfer function between pupu's loopback and that mic stops: *CLOCKS NOT
LOCKED +7.3 ppm*, and nothing the operator can do on site changes that. With this stage:

1. The operator adds the CM4's mic to pupu's session and makes the transfer function, as today.
   Nothing else: no setting, no calibration step, nothing played beyond the measurement's own
   pink noise (operator, 2026-11-25).
2. About 30 s after the stream starts the CM4's heading in the measurement list reads
   *TRACKED +7.3 ppm* and the transfer function averages. pupu resamples the mic's stream onto
   its own sample clock, steered by the capture stamps both rigs already send; the CM4 is
   unchanged.
3. Stage 2, not built: while the transfer function runs with signal, its measured delay trims the resampler; once
   the audio has matched the clock model for half a minute, its pane reads *LOCKED +7.3 ppm*.
   With the noise off it stays LOCKED for about two minutes, then reads TRACKED again.
4. A pair whose clocks agree (both interfaces on the Orion) reads *clocks agree* as today and
   its samples stay bit-exact: tracking starts only where the stamps say the clocks differ.

The delay still includes the unmeasured offset between the rigs (`remote-inputs.md` §4); the
phase above a few kHz under TRACKED wanders over minutes (§4.4), which the Connection page
quantifies.

## 1. Where it runs: the taking rig's joined feed

Rig A takes rig B's input. A resamples B's stream in its joiner (`ac2d::remote::join`, on the
fan-out thread), not B at its source (operator, 2026-11-25). Everything the servo needs is on
A already: B's capture stamps in every frame header (`AudioHeader.capture_ns`), A's own stamps
and stamp line on the fan-out thread, and the transfer function whose delay trims the servo
(§5). So trim needs no channel back to B, and B serves every taker the same raw stream. A pair
whose clocks agree pays the link offset's extra 0.5 ms (§3.3) and nothing else. The servo
re-times B onto **A's sample clock**, whichever of the two runs free; spectrum, RTA and SPL on
B's input are unaffected at a few ppm.

## 2. The servo's time axis on A

`Servo` takes stamps as (device input index, `MediaTime`) and hands out a position in device
input samples for output index k at media time k / rate. On A:

- **Device input index** is B's sample index (the header's `start_sample`).
- **Output index** is A's sample index (the joined feed's); **media time** is A's sample index
  / rate. The servo is unit-agnostic: "media time" here is A's sample time, not system time,
  and `Servo::status(now)` is asked at A's newest sample / rate. `MediaTime` is u64 ns: from
  A's integer index the joiner forms it in u128 (`index · 10⁹ / rate` overflows u64 after
  53 h at 96 kHz); from a placed capture (f64 samples, exact to 2⁵³) it rounds to ns.
- **A placed capture** is B's block capture on A's sample timeline: B's capture time on system
  time, onto A's stamp clock through A's stamp line (`CaptureClock::stamp_line`, a fit of A's
  stamp clock against its system clock over the last minute, refitted every 250 ms), onto A's
  sample index through A's newest stamped block at the nominal rate. That is
  `Joiner::local_of`, as the anchor and the cross-rig rate windows use it today.
- **One stamp a second**, as `stamp_white_s` is defined (the sd of a one-second mean;
  `observe_stamp` weights by the seconds since the last stamp). Second j is `[j·rate,
  (j+1)·rate)` of A's index; a B frame (one channel per rig) belongs to the second its placed
  capture falls in; a second closes when a capture passes its end, and its stamp is the mean of
  its captures paired with the mean of their B indices (rounded to a whole index, the
  placement moved with it at the nominal rate). Over a map linear in B's index the mean
  capture is the map at the mean index whatever the frames' spacing, so the stamp lies on the
  map. Both means are over the same frames, unweighted. Paired with the second's newest index
  instead, the stamp is the map of 0.5 s less half a source period earlier (0.498 s at 256
  frames, 0.49 s at 1024, 0.46 s at 4096, simulated at ±500 ppm), so the placement trails a
  map moving at r samples a second by r times that: 0.17 samples at 7 ppm, 12 at 500 ppm; on
  the mean index, 0.000 samples at every period. The stamp's index and media time are then
  the second's mean, half a second before its newest capture: the servo's `since_stamp_s`
  reads that much older, while what the stamps vouch for (`vouched`, the joiner's
  `since_stamp_s`) still reaches the newest capture. Frames sharing an A block then count as
  often as they occur, whatever the periods or bunching. **Only full seconds are fed** (frames covering ≥ 90 % of a second of B): a one-frame second carries one block's noise
  (≈ 135 µs) weighted as 7 µs. A second cut by a servo reset or by `capture_system_ns` going
  `None` is dropped. The rounding's nominal-rate move leaves the rate's departure times under
  half a sample: 5·10⁻⁴ samples at 1000 ppm.

**What a stamp errs by**: B's stamp path, A's, and the wander between the hosts' system
clocks. On the rigs (`timing-study.md` §7b, servo docs) stamps alone leave a locked interface
on a software-PTP host at 15.9 µs sd, the USB mic on a hardware-PTP host at 7.9 µs sd (a lower
bound), and the hosts' system clocks 9 µs sd apart over an hour: RSS ≈ 20 µs, **an estimate of
20–25 µs sd** over minutes (the rig acceptance measures it, §10). The servo removes the fast
parts; nothing in the stamps removes the slow ones. *Rejected:* a second servo smoothing A's
own stamps (two linear stages remove the same bands as one); a nominal-slope line for A
(assumes a lock no evidence shows, `remote-inputs.md` §3.1).

**The servo's configuration** (design values, checked on the rig in stage 1): `wander_sd_s` =
√(15.5² + 27.8² + 9²) ≈ **33 µs**, `stamp_white_s` = √2 × 5 ≈ **7 µs** (each host's one-second
white part), `acquire_min_s` 0.9 s (two stamps a second apart span 1 s ± one B period: at the
default 1.0 half the time a third would be waited for); the rest default. `Servo::new` checks
them. Acquisition: rate sd under 1 ppm (σ√(2(1 − e^(−T/100 s)))/T at σ = 33 µs, with the white
part) after **23 s** at one stamp a second, not 11.3 s (measured in simulation,
`servo_cross_rig.rs`; the sd read 0.88 / 0.38 / 0.16 ppm at 28 / 100 / 280 s).

**B's capture on system time in the header.** B publishes its stamp map only every 5 s
(`CLOCK_EVERY_S`), so mapping through it steps periodically, which the servo would read as
noise. The header gains **`capture_system_ns: Option<u64>`**, B's capture through B's live
stamp line (as `LevelsMark.system_ns` already is); `None` without capture stamps or line.
`capture_ns` stays (the anchor's `ArrivalReason` tells *no stamps* from *no map yet* by it);
A uses the new field for the anchor, the rate windows and the servo. About 27 bytes a frame
(a named msgpack key and a u64; §8).

## 3. The joiner, tracked

### 3.1 Structure and ownership

The **control thread** decides when tracking *starts* (§4.1) and what relation is *shown*
(§4.3); the **joiner** owns the servo, stamps, engagement, re-acquire, resamplers, trim and
feeder. They talk through one new fan-out message and the existing report:

- `FanoutMsg::Track { rig: RigId, stream: u32 }`: start tracking that rig's stream. The
  fan-out thread calls `Joiner::track`; a `stream` other than the rig's current one is stale,
  and a second `Track` for a started stream is a duplicate: both are ignored.
- **A rig's stream** is bumped exactly where the joiner restarts the rig's rate windows today
  (`restarted` in `Joiner::audio`): any input of the rig (re)anchors — a new incarnation, a
  re-anchor, or a link-offset change. A bump restarts (re-anchors) **every** input of the rig,
  so none keeps a stale `k`; the rig's tracking (servo, resamplers, engagement) is dropped
  with the stream.
- `RigReport` (in the once-a-second `RemoteMsg::Joined`) gains `tracking: TrackReport`:

```rust
pub(crate) struct TrackReport {
    /// This rig's stream in this joiner, counted from 0; bumped on every restart.
    pub(crate) stream: u32,
    /// `None` until `Track` started the servo for this stream.
    pub(crate) servo: Option<ServoReport>,
    /// Since a `Track` for this stream was refused (no servo or resampler at this rate and
    /// period), s (§4.3).
    pub(crate) refused_s: Option<f64>,
}

pub(crate) struct ServoReport {
    /// At A's newest sample.
    pub(crate) status: ac2_resampler::Status,
    /// The joined feed takes this rig's inputs through the resamplers.
    pub(crate) engaged: bool,
    /// The servo's last reset: `Full` (`reset`: the start, a re-acquire) or `Phase`
    /// (`reset_phase`: a GAP, a break on A, an unsynced spell's end), and the s since it.
    /// A `reset_phase` on a servo not acquired since its last reset leaves it unchanged.
    pub(crate) last_reset: (ResetKind, f64),
    /// Since the last stamp fed, s; the joiner's own clock, kept across resets
    /// (`Status::since_stamp_s` is `None` after any).
    pub(crate) since_stamp_s: Option<f64>,
    /// Since the last `Full` reset, s: the relation's minute counts from it (§4.3).
    pub(crate) since_full_s: f64,
    /// Re-acquires since the start.
    pub(crate) reacquired: u32,
    /// How far back from A's newest sample the placement is not vouched for, s (§4.4).
    pub(crate) unvouched_s: f64,
    /// Which rig's stamps stopped, when none are fed (§4.3).
    pub(crate) stamps_from: Option<RigId>,
}

pub(crate) enum ResetKind { Full, Phase }
```

Per rig (`RigState`): one `Servo`, built at `Joiner::new` and idle until `track`;
`JoinSetup.own` names this rig, so a missing stamp line on A reads as A's stamps stopped. Per
remote input (`InputState`): one `Resampler`, all sharing one `Arc<Kernel::measurement()>`
(0.9 MB table) that the control thread builds at the session's first joiner and hands every
later one in `JoinSetup.kernel`, B's samples pushed from `track` on (index =
B index − `base`, `base` being B's index at the resampler's last reset), so the history is full
long before engagement. **Everything allocates at setup**: `Joiner::new` runs on the control
thread (`control/remote.rs`) and builds the kernel, the resamplers, a pull buffer of one A
period per input and the servos; the kernel's last `Arc` clone stays with the session there.
**Retention** (`Resampler::new`'s `max_backlog`), sized before the link offset is known:
`MAX_LINK_OFFSET_S` (0.5 s) + `MAX_HELD_S` (1 s) + one burst after a credit stall (≈ 0.7 s),
within a 2¹⁸-sample ring at 96 kHz (2 MiB per input), 2¹⁷ at 48 kHz: `max_backlog` =
ring − `max_block` (A's period) − taps, since `Resampler::new` rounds the sum up to a power of
two. Cost while tracked: 56 multiply-adds per sample.

`Status` gains **`rate_sd_ppm: Option<f64>`** (√P[RATE][RATE], in ppm) in stage 1: engagement
needs it (§4.1).

### 3.2 The tracked path

Before engagement an input runs exactly as today: the ring at `local = remote + k`, `late()`,
`slip()`, `release()`, bit-exact. On engagement the input switches to the tracked path at the
next released block, the **hand-over block**: its column still comes from the ring, marked
**`count_placed`**. `ColumnMark` gains **`tracked: Option<i64>`** (resampled; the servo's last
acquired rate in ppb, an integer so the marks keep `Eq`), carried on **every** block of a
column the servo placed: the rate at engagement, held until a `Full` reset and then the first
rate acquired after it, so it changes only where the placement does; the recorder turns it
into `RemoteTiming` (§8). Resampled output starts with the next block.

**The count path never stops under the servo.** The ring keeps filling, and on every block
the servo places, `k` is set silently to where the servo placed it (`start − pos`, rounded),
so the ring stays the same audio a sample off at most. Whenever an engaged rig's block is
**not** placed by the servo (acquiring after a reset, the head before the resampler's base,
a pull before the retained input or before the rig's index 0, a pull wholly past what
arrived while the ring holds the whole block, stamps set aside, §4.5), the column comes from
the ring as before any tracking, marked `count_placed`
and never `tracked`; its late and dry rules run loud (late cues) from that block on. A change
between the two paths, either way, is marked **`switched`**: the count path keeps the `k` the
servo last had while the servo moves on with the clock, so across a counted stretch the two
sit apart by the drift over it plus any span the rig lost, and no average spans the change.
A pull that finds none of the block arrived **and** the ring without the whole block either (a
frame later than the link offset) leaves the column the servo's: a gap, still `tracked`, no
switch, since neither path has the audio; it is a stall on the link, not the servo's
placement, so it counts toward neither `NotPlaced` nor the re-anchor (§4.5). Every other
block the servo did not place, once acquired, counts as unplaced (`ServoReport.unplaced_s`):
Measuring at once, Can't tell `NotPlaced` past 10 s (§4.3).

The input's **map** (what a slip reports) is the servo's from the hand-over on. Only the
first placed block after the hand-over carries a **slip**: until then `k` was the anchor's,
and the servo's place differs by the drift since the anchor (0.2 ms at 27 s for +7.3 ppm,
0.2 ms at 82 s for +2.5 ppm; a cross-rig transfer function was stopped by the relation until
then, and `tracking_relocks_after_a_far_jump` covers a move of this size). It moves the
map, not the audio (no sample is lost or doubled over the column), so it is not counted on
the input (`slips`, `last_slip` count audio a single-channel use lost or gained): the
transfer function's `Slipped` alone tells it. After a later
counted stretch the servo places the input where it would have had it throughout **if the
stamps did not move meanwhile**, so what `k` moves by on the return moved the counted audio
only: no slip. A step of system time that stands (§4.5) does move them: the servo then places
the input by the step off where it did, with no slip mark, and what restores a cross-rig
delay is the gate: the transfer function stopped over the step (`StampsStepped`), and its
release relocks (tracking on) or reads `FindAgain` (tracking off), the next find showing the
arrival moved by the step. The count path's own slips while the servo owns the map (its ring
dry or overrun in a counted stretch, k not realigned and drifting at the rig's rate) are
counted and logged, audio a single-channel use lost, but not marked: they move no relation
across the rigs. Only while the column is the servo's are they silent (the ring is a
fallback then), and in the hand-over stretch, where k is still the anchor's, one is marked
as well, the first placed block's slip then moving the map from it.

A single-channel use of the input (SPL, Leq, spectrum, RTA) reads every sample that arrives,
tracked or not. A **cross-rig** use holds no relation over a counted block: Transfer
restarts its averages there, pushes it to neither the averager nor the delay finder, and
restarts the finder's history on `switched`. Two inputs of one remote rig both counted
(`ColumnMark.counted_rig` the same) stand on one k, exact to the sample against each other:
a transfer function between them averages on, restarting once at each change of path. While the servo places, the ring's late and
margin are kept quiet (the tracked path owns them).

On the tracked path, for **every** released A block `[n, n + len)` the joiner asks
`servo.block(n, len)` → `(Pos, Step)`, so the handed positions continue whatever the audio
did; then pulls `available(pos − base, step)` outputs (at most `len`) into the column and marks
the rest missing (zeros, as today's gap). Placement stays in exact arithmetic where it counts:
positions and steps are 64.64 fixed point, `pos − base` an exact shift of one (a position
before `base` is the reset's head), A's index as media time formed in `u128`, and system-time
differences in `i128` before any `f64`. While `block` returns `NotReady::Acquiring` the
block comes from the count path (above).

- **k** follows the servo (above) and feeds only the count path; the system-time anchor's
  check still decides whether an input may be tracked. On the tracked path, **late** = a
  frame of B arriving below what a released block already read of it, whichever path placed
  the block, read from audio that the count path's map, as it stands, says should have
  arrived: the servo's pull reads to the kernel's lookahead past the block, the count
  path's only to its end, and the resampler keeps the furthest read of a released block
  (`InputTrack::read_to`), so one rule counts each frame once (cue *link offset too small*);
  the count path's own *behind* then only tells a dry ring. A servo pull that was not used
  is no read: where the block falls back on the ring, the servo's read counts only if it
  places the block where the map does (within a sample), short by the lookahead alone;
  placed elsewhere (stamps stepped, a restarted source) it read audio no map placed. Every
  move of the map forgets the reads before it (`forget_reads`): a slip and a held slip, a
  realign onto the servo (the block placed there then sets the read again), and a reset of
  the resampler, a re-anchor or a new stream, which start the read over. A frame that never
  comes is loss, a gap, not late. **`arrival_margin`** = (B's newest pushed index − (`pos` + lookahead)) / rate at the
  block's end. **No slip counted per stream** but audio lost (above): the hand-over's mark
  moves the map only.
- **`BeforeHistory`** (`available` with `pos − base` < 27, the kernel's history) after every
  resampler reset is the reset's head: those blocks come from the count path until
  `pos − base` ≥ 27, and count as unplaced like any other (a reset's head lasts while the
  pulls, which trail the pushes by the link offset less the transit, reach back before the
  reset: some ten blocks; one that lasts is a placement before the resampler's input,
  after a step that stands). A position before retained input that had been there (oldest > 0) or
  before the rig's index 0 (`NotReady::OutOfRange`) is the same: the column counted, one
  warning per stream; neither occurs while the servo tracks (retention is 1 s past the link
  offset, the servo errs by µs).
- **A pull past what arrived while the ring holds the block** does occur while the servo
  tracks. Where B's frame edge falls within the kernel's lookahead past A's block end (on the
  count path's map, 28 samples plus the one that map rounds to), the count path holds the
  block with the frame before the edge while the servo also reads into the next. The edge
  walks at the clocks' rate apart (0.34 samples/s at 7 ppm, a period of B in 13 min at 256
  frames), so that window is open about 28/256 ≈ 11 % of the time, in stretches of some 80 s.
  The servo's margin there is the largest of the walk (about 4.8–5.3 ms at 256 frames over
  the steady slack): a next frame held up more than that past steady leaves the servo short
  for that block alone, and the column falls back on the ring for it, `count_placed`, then
  back on the servo, no slip, nothing lost. The ring sits at the servo's place rounded to the
  sample (`realign` every placed block), so the block lies within half a sample of its true
  time, whole samples, not resampled (simulated: within 0.5 sample, `join_fallback_tests`).
  The frame counts late (above), as the same delay at any other phase of the edge would; the
  rig reads Measuring for that block (`unplaced_s`, §4.3). Held up past the next block's
  release as well, that block is the count path's too, a gap where its ring is short, and
  each frame either block read counts late once (at A 1024 and B 256 samples a period, five:
  the second block reads a period of A and the lookahead past the first's end). A host that
  stalls its own audio for some milliseconds holds the frames up so; the event needs no
  fault on the link. A delay that lasts with the edge in the window leaves every block of
  the window's stretch to the ring: the map follows the servo's place to the nearest sample
  on each of them as on the servo's own blocks (a whole sample repeated or skipped as that
  place crosses a half, some every 3 s at 7 ppm, no slip), so each still lies within half a
  sample of its true time (and the block's own walk at the clocks' rate, ppm × its length),
  each counts a late frame and the margin stays the servo's, negative. The blocks count as
  unplaced (§4.3): the edge crosses the window in 28 samples / (ppm × rate), some 80 s at
  7 ppm, so a delay that lasts holds the servo off for `REANCHOR_S` (20 s) and the inputs
  re-anchor on the arrival as it now is, which ends the lateness, at the cost of about a
  second of gap and one slip. At 50 ppm and above the edge leaves the window first. A frame
  held up once or twice never lasts that long and costs nothing beyond its late count.
- **Link-side loss** (a hole in B's `start_sample` without `AudioFlags::GAP`): B's index still
  counts B's samples, so the servo keeps its phase and the resampler its input: zeros hold
  the hole's place, remembered as a hole (eight at once within the retained input), and the
  outputs whose kernel reads into it (padded a sample each side) are marked gap; other inputs
  and the servo are untouched. A ninth hole, or one longer than the retained input, resets
  that input's resampler (`base` = the new start): the reset's head, counted. A frame flagged
  GAP that is itself lost on the link is not told from link loss, as on the exact path.
- **Loss on B** (`AudioFlags::GAP`): `Servo::reset_phase` (rate kept, phase re-acquired from
  two full seconds of stamps: 2–3 s counted, the cut second dropped); every input of that rig
  resets its resampler. The count path meets the gap as before tracking and keeps its `k`.
  A source whose index counts the lost frames (a frame counter's clock jumps by them; so
  does the fake's) puts the samples after the gap at their capture time: the lost span is a
  hole at its own index, marked gap, and no map moves (JACK, the fake, a replay, ASIO with a
  sample position, Core Audio with a valid sample time). One whose index counts on over a
  loss of unknown size (a device restarting its IO: Core Audio's sample time going back or
  valid again elsewhere, an ASIO driver's position restarting) puts the samples after it
  the lost span late: within the link offset's slack nothing is missing; past it the ring is
  dry for 1 s (`DRY_AFTER`) and slips onto B's new capture time, then the only audio a
  single-channel use misses. Frames behind the count path's map within 2 s of a GAP are
  that loss, not late audio: no cue to lengthen the link offset.
- **A break on A** (a local block whose flags break continuity): A's index may have stepped,
  which steps every placed capture. Every servo `reset_phase`s; the resamplers keep their input.
- **A new incarnation** (B's session restarted) or a re-anchor, the joiner's own included
  (§4.5): a new stream, untracked; tracking starts again by §4.1. Cost: another 23 s of acquisition after a source restart.
- **A system clock unsynced** (`system_synced` false, or no `capture_system_ns`): no stamps
  fed (an unsynced clock may step), blocks handed out on the held rate (`Mode::Coasting` after
  3 s); on return the servo `reset_phase`s.

### 3.3 The link offset

A tracked output at position p needs B's samples up to p + 28 (`Kernel::lookahead`): 0.29 ms
at 96 kHz, 0.58 ms at 48 kHz. The servo places B by its smoothed phase, which lies off B's true
capture time by its error (20–25 µs sd estimated, §2), and audio arrives by its true capture
time. So the default link offset (`default_link_offset`, 2 × B's period + A's period + 2 ms)
gains **lookahead + 0.2 ms** (design value) whenever the session has a remote input: 10.5 ms
at 256 frames / 96 kHz (from 10 ms), 66.8 ms at 1024 / 48 kHz (from 66 ms). Unconditionally,
because a link offset that changed at engagement would restart every remote input of the
session (`Joiner::source`). `remote-inputs.md` §4's defaults are updated with it.

## 4. The relation: start, engage, re-acquire

`PeerRelation` gains **`Tracked`** (stage 1) and **`Locked`** (stage 2), both units (§8).

### 4.1 Start and engage

**Start** (control thread, in `remote_publish`, before it publishes): held reads **Not
locked** for B by `CrossRate` or `OwnClock` (not `OtherRate`: the resampler covers ±0.1 %),
every input of B is on `Anchor::SystemTime` (so no *Can't tell* is ever tracked), and no
`Track` was sent for B's current stream: send `FanoutMsg::Track { rig, stream }` and remember
it in `RemoteControl.track_sent: BTreeMap<RigId, u32>`, cleared with the frozen stop reaches
(§4.4) wherever `self.remote.joined = None` (a new joiner counts streams from 0). A sent
`Track` counts as a servo acquiring from that same publish (§4.3), so Not locked never shows
between sending and the next report.

**Order in one push** (joiner): close a second and feed its stamp (§2), the re-acquire check
(§4.2), the engage check; engagement takes effect at the next released block; the report reads
the state after all three.

**Engage** (joiner, at each stamp), sticky for the stream (an interface that locks again
later stays TRACKED near 0 ppm): the servo is acquired and either tier holds on its run of
stamps in a row (`ENGAGE_FAST`, `ENGAGE_SLOW`), with |`rate_ppm`| < 1000 ppm:

| tier | the rate stands beyond | stamps in a row |
|---|---|---|
| fast | max(2 ppm, 6 · `rate_sd_ppm`) | 5 |
| slow | max(0.5 ppm, 4 · `rate_sd_ppm`) | 60 (a minute) |

Why two: the stamp wander's 100 s correlation carries the rate's error from stamp to stamp, so
an excursion of a pair whose clocks agree lasts tens of seconds, and one crossing is not
enough. That risk lives near the floor, where only a long run tells a small offset from
wander; a USB mic's 7 ppm stands over 6 sd from acquisition on, and a minute of stamps would
only add a minute. The fast tier's 2 ppm floor keeps a word-clocked pair's own-line error
(≤ 0.3 ppm) out of it: that would take a 1.7 ppm error, five times the sd it has by then.

Chosen on simulated starts with the cross-rig stamp noise (33 µs wander, 7 µs white, the
`ac2d::remote::stamp_noise` model, half-second frames, `RigTrack` as built), times from the
servo's start:

| true rate | engaged: median | p90 | max (1000 starts) | by the fast tier |
|---|---|---|---|---|
| +7 / −7 ppm | 29 / 30 s | 31 / 31 s | 40 / 45 s | all |
| +3.5 / −3.5 ppm | 59 / 61 s | 77 / 79 s | 102 / 106 s | 997 / 997 |
| +2.5 / −2.5 ppm | 93 / 95 s | 118 / 119 s | 164 / 181 s | 877 / 874 |
| +1 / −1 ppm | 241 / 240 s | 303 / 303 s | 615 / 596 s | 3 / 0 |

False engages, 300 s a start: at 0 ppm none of 10 000 (no stamp of any start cleared the fast
tier; the longest slow run was 35 stamps); at ±0.3 ppm the fast tier none of 5000 (again no
stamp cleared it), the slow one 13 of 5000, a rate 0.3 ppm off that its error carried past the
floor for a minute. Against the rule with 3 sd in the slow tier and no fast one: 16 of the 10
000 at 0 ppm (runs of up to 179 stamps near the floor), 7 ppm at 84 s; 4 sd costs 1 ppm about
50 s (190 → 240 s median). The 200-start regression test runs both: none engaged at 0 ppm,
no fast-tier run at ±0.3 ppm.

`rate_sd_ppm` is 1 ppm at acquisition (`acquire_rate_ppm`), then falls about as
σ√(2(1 − e^(−T/100 s)))/T (σ = 33 µs): 0.83 ppm at 28 s of stamps, 0.37 at 100 s, 0.17 at
280 s. Times:
- **USB mic**, B's own line already `Measured` (B up over a minute): `OwnClock` at the first
  report (≤ 1 s), first full second ≤ 2 s later, acquisition 23 s, ticks ≤ 2 s, five stamps:
  **≈ 30 s**. Measured: the +7 ppm fake pair (`tracked::slow_a_free_running_source_…`) TRACKED
  at 30.2 s, *measuring* throughout before it.
  A B just started has no own line yet and waits for the windows like the next rows.
- **Own lines within ±2 ppm, cross rate 3.5 ppm and more**: the 40 s window (36 s,
  `READY_SHARE` 0.9) then the servo as above: **≈ 95 s** (≈ 65 s from 7 ppm up).
- **Cross rate 2.5 ppm**: the 60 s window (54 s), then the servo: **≈ 150 s**; nearer 1 ppm,
  longer by the table (1 ppm: some 5 min, *measuring* throughout, §4.3).
- **Two interfaces on one word clock** off both hosts by more than the own-line rule (2 ppm
  over a minute, widened by what the rig states its own capture stamps scatter: a stamp
  swing of 120 µs within the minute reads 2 ppm with the sample clock where it was; 5.75 ppm
  at a 60 µs spread, the bare 2 ppm until the spread is measured): `OwnClock`, tracking
  starts, the servo reads near 0 ppm: Measuring until its 3 sd falls inside the floor (some
  6 min; up to the 15 min cap at 0.3 ppm), then *Not locked* as today, never engaged, samples
  untouched.
- **A locked pair with stamps worse than configured** engages only if its servo errs by over
  0.5 ppm for a minute, or 2 ppm for five stamps; it then runs resampled near 0 ppm, where today it would stop.
- **Beyond ±1000 ppm**: never engaged, *CLOCKS NOT LOCKED +1250 ppm* as today.

*What this costs:* where only the windows show the difference, some 20 s more than a servo
running from the stream's start; five stamps beyond acquisition at a few ppm and more, a
minute's run nearer the floor; and a pair that agrees reads *measuring* for minutes before
the held relation. In return agreeing pairs run nothing, and no engagement rests on a servo
that has been following a clock that has since stepped.

### 4.2 Re-acquire after a rate step

A rate step (an interface relocking or falling back, A's or B's) is outside the servo's model
(a crystal drifting 0.1 ppm/h): its rate follows a step over minutes, and its stamp gate is no
detector since the wander model absorbs a ramp in part (the step test's simulation states how
long it takes). The detector is the **cross-rate windows the joiner already keeps**
(`RigState.long`, `.short`: 60 s and 40 s, the relation's own evidence). **One rule, the
joiner's, at each stamp while the servo runs:** for each ready window whose span started after
the servo's last `reset`, if |`rate_ppm` − window ppm| exceeds the relation's bound for it
(3 ppm over 40 s, 2 ppm over 60 s), then `Servo::reset`, `reacquired` + 1, and the placement is
unvouched back to that window's start (§4.4). The window's start comes from a new accessor,
`RateWindow::first() -> Option<(u64, u64)>` in `ac2-core/src/clock_rate.rs` (its oldest point:
B's index and A-local ns; A's index = ns · rate / 10⁹). Both rates are B against A, positive
B fast.

- **After a reset**, a window that spans the step counts again only once it has rolled past the
  reset: 40 s for the short window, 60 s for the long. Restarting the windows instead would
  also blank the relation's evidence. *Cost* (§9): for 40 s after a re-acquire (60 s for steps
  of 2–3 ppm) nothing catches a second step, while the transfer function already runs on a
  servo acquired after 23 s, perhaps while an interface's PLL still settles.
- **Detection time.** A step of Δ in a window moves its least-squares slope by Δ·u²(3 − 2u),
  u the share of the window since the step: the 40 s window crosses 3 ppm 21 s after a 5.6 ppm
  step, 18 s after 7.3 ppm; a 2.5 ppm step crosses the 60 s window's 2 ppm after 43 s (the
  servo following in part adds a little; to be simulated). Then 23 s of acquisition. Simulated: an acquired servo follows a
  5.6 ppm step by 6 % in 20 s and 63 % only after 453 s, the phase error peaking at 0.49 ms.
- **False re-acquires.** Servo rate sd 0.03–0.045 ppm; windows 0.34–0.40 ppm per 60 s
  measured (`peer_clock.rs`), about 0.62–0.73 ppm per 40 s (scaled as T^−1.5, to be
  simulated): bounds at 5–5.9 and 4.1–4.8 sd, about one false re-acquire in a hundred hours at
  the worst figure (Gaussian; steady servo; 40–60 s after a (re)start its sd is 0.5–0.67 ppm,
  a case to simulate), each 23 s of *measuring clocks…* and a stop. The 20 min fake test
  and the rig hour assert **0 re-acquired** (§10). First hardware (2026-11-30: a PC taking a
  Pi's USB microphone, both system clocks PTP-disciplined) did not meet it: 2 in the hour, both
  from the step rule of §4.5, with no step of system time on either host. The hypothesis, not
  yet a reading: the capture stamps (the audio server's filtered cycle time) ran late for
  seconds under host load, a one-signed error on a 1–5 s scale that §2's stamp model does not
  contain. The journal tests it on the next rig hours: a step's line gives its four stamps
  against the line from before them (the size and sign), the hold's end those set aside
  against the coasting line, second by second (how long until back inside the gate).
- A step smaller than the bounds is not caught: it reaches the phase as the filter follows it
  (under TRACKED the delay track and its drift cue show it, `remote-inputs.md` §3.2; under
  LOCKED the audio follows it within seconds).
- A pair that read Agree and goes Not locked needs nothing else: no servo ran, so tracking
  starts fresh on the relation's Not locked.

### 4.3 The relation shown

`PeerClockWatch` keeps its judging and its 60 s Not-locked hold unchanged, on a field of its
own (`held`, what `update`'s hold reads); the published `clock.relation` is then
`tracked_relation(held, sent, track)`, with `Evidence` gaining `track: Option<&TrackReport>`
and `sent: bool` (`Track` sent for the current stream). `judge` is unchanged; `last_change`
follows the published relation, the one the operator sees. In order, first match ("deciding":
acquired, not engaged, |`rate_ppm`| + 3·`rate_sd_ppm` ≥ 0.5 ppm, |rate| < 1000 ppm: the rate
may still engage):

| held / servo | shown | cross-rig transfer function |
|---|---|---|
| *Can't tell* (any reason), or Not locked `OtherRate` | held | stops |
| `Track` not sent | held | as today |
| held *Agree*, not engaged (or no servo reported) | held: an agreeing pair joins bit-exact, so it is not stopped for a minute after a stream bump | runs |
| `Track` refused (`TrackReport.refused_s`), ≥ 60 s ago | **Can't tell** `NotAcquired { rig }`: no servo runs at this rate and period | stops |
| engaged, stamps set aside (`ServoReport.stepped`: a step held, or stamps placing the capture before A's stream, §4.5) | **Can't tell** `StampsStepped { rig }` | stops |
| engaged, `ServoReport.since_stamp_s` > 60 s | **Can't tell** `StampsStopped { rig }` | stops |
| engaged, acquiring after a `Phase` reset < 10 s ago | **Tracked** (its counted columns restart the averages, as a gap does for Agree) | runs |
| `Track` sent; the servo not yet reported, refused < 60 s ago, or acquiring, < 60 s since the `Full` reset (`DECIDE_S`) | **Measuring** (*measuring clocks…*) | waits |
| deciding, < 900 s since the `Full` reset (`DECIDE_MAX_S`) | **Measuring** | waits |
| not engaged | held | as held |
| engaged, acquiring (≥ 10 s after `Phase`, ≥ 60 s after `Full`) | **Can't tell** `NotAcquired { rig }` | stops |
| engaged, \|`rate_ppm`\| ≥ 1000 | held: the windows read Not locked `CrossRate` at that rate, so it stops | stops |
| engaged, `Mode::Saturated` | **Can't tell** `ServoSaturated { rig }`: the servo's rate sits at its limit, so its placement follows no clock | stops |
| engaged, blocks not placed by the servo for > 10 s (`ServoReport.unplaced_s`) | **Can't tell** `NotPlaced { rig }` | stops |
| engaged, the latest block not placed by the servo (≤ 10 s) | **Measuring**: not Tracked over counted columns but through the phase reset's own grace (above); a single block the servo read past a late frame reads so for that block (§3.2) | waits |
| engaged | **Tracked** (stage 2: **Locked** by §6) | runs |

- *Measuring* before engagement is `PeerRelation::Measuring` on the wire: one message, not
  *CLOCKS NOT LOCKED* then TRACKED. A servo still acquiring past 60 s shows the held relation;
  one acquired shows Measuring while its rate may still engage, so a 1 ppm pair reads
  Measuring until TRACKED (simulated: never Not locked on the way in 600 starts at ±1 ppm,
  the slowest of 2000 engaging at 615 s),
  and one whose clocks agree shows the held relation once 3 sd has fallen inside the floor
  (simulated at 0 ppm: median 352 s, 90 % within 456 s). 900 s caps it for a rate that stays
  within a few sd of the floor (0.3 ppm). A GAP on a started, never-engaged pair changes
  nothing shown: the times count from the `Full` reset.
- An engaged rig falls back to held only past 1000 ppm (Not locked there), never while it
  cannot place B: held may read Agree by then (an interface relocked), and Agree would run
  the job over counted columns.
- `StampsStopped { rig }` names whose stamps: B when its frames come without
  `capture_system_ns`, A (this rig) when A's stamp line is missing (`ServoReport.stamps_from`);
  an unsynced system clock is its own Can't tell, held, as today.
- **Coasting** keeps Tracked up to 60 s (design value: 60 s moved the phase 0.5–5 µs
  simulated, 10 µs on real stamps). A rate re-acquire (`Full`) reads Measuring 23 s; a phase
  re-acquire (2–3 s) stays Tracked.

### 4.4 The gate

`control/cross_rig.rs::gate_of` runs a cross-rig transfer function on **Agree** (with
`Anchor::SystemTime`, as today), **Tracked** and **Locked**. `GateBasis` gains
**`unvouched_s: Option<f64>`**, `Some` for an engaged rig; every stop of an engaged rig reaches
back by it plus the lag (`GATE_LAG_S` + link offset), in place of the reason's own span. The
joiner keeps `vouched`, an A sample index: each stamp fed while the servo is acquired advances
it to that stamp's time; a re-acquire sets it back to the start of the window that tripped;
`ServoReport.unvouched_s` = (A's newest − `vouched`) / rate. **The control thread freezes the
cutoff instant** at the transition into a stop (per rig, cleared when the relation runs again),
keeping (when, reach): the figure grows with the clock, so taken back to that instant it asks
for the same cutoff, the gate's `window_s` stays equal from report to report, `sent ==
Some(gate)` dedupes and the job gets one `JobCmd::Clocks(Stop)`, not one a second. A failure
during the stop that reaches more than 1 s before the frozen instant (a re-acquire after a
shallow stop) re-freezes it and sends one new gate. Coasting into Can't tell reaches back past
the last stamp, a re-acquire past the step, each ≤ 60 + 1 + 2.5 s, within the 80 s the 20 s
snapshots reach (`jobs/cross_rig.rs`, five kept). The job keeps the earliest cutoff of
consecutive stops (`set_gate`), so a later stop with a shorter reach loses nothing.

**Phase under TRACKED.** Magnitude and coherence are unaffected. Over minutes the phase errs
by the stamps' slow wander, estimated 20–25 µs sd (§2): 7–9° at 1 kHz, 72–90° at 10 kHz.
Within one 8 s average the servo's fast error is 2 µs or less, so an average is not smeared;
one minute against the next, or a stored trace against a live one, moves. The **marking is the
word TRACKED** (decision 3), the phase drawn normally; the Connection page and `ac2 status` give
*phase over minutes about 30 µs rms (108° at 10 kHz)*: the servo's figure, the larger of
`phase_sd_s` (from the configured 33 µs wander) and the measured `stamp_scatter_s`, so it reads
nearer 30 µs than §2's 20–25 µs estimate, the configuration being set from the larger
measured wanders; stage 1 reads both on the rig and the words carry what the servo reports.
Fading the phase is open (§12).

**The delay track under TRACKED.** The tracker's 0.1-sample fine band is below what the
stamp wander moves in seconds, so each frequent move (`ControlMsg::DelayTracked`) logs at debug,
not info, for a tracked input.

### 4.5 A step of system time

A rig's capture stamps are its system time through its stamp line (`capture_clock`: a
least-squares line over 60 s of (stamp clock, system time) pairs, anchored at the newest). A
step D of either rig's system time (`settimeofday`, `ADJ_SETOFFSET`, chrony's `makestep`,
phc2sys stepping on a large offset) is no step in the stamps: it enters the line as a ramp
over its minute, D·(4u − 3u²) at a share u of the window since the step, peaking at 4D/3
(u = 2/3) and gone once the window has rolled past it. The servo's model has neither a step
nor such a ramp; its gate (4 sd of the innovation, about 40 µs) is the detector:

- **Under the gate** (a step of tens of µs) it is not told from stamp wander: the servo
  follows it as phase (simulated at 20 µs on either rig: no detection, the placement moved
  by 36 µs at most, the line's 4D/3 and the servo's following). The relation stays Tracked;
  the delay track shows it.
- **Beyond the gate**: while acquired, a step is three of the last four stamps outside the
  gate **on one side**, the newest among them (`STEP_STAMPS`, `STEP_OF`), each judged against
  one line: the servo's estimate from before the run of stamps beyond the gate (from before
  the four the run opened in; the run ends once none of the last four is beyond against
  it). Not one: a lone late stamp or a bunched second is one outlier
  (`one_stamp_beyond_the_gate_is_no_step`); not strictly three in a row: a ramp stamp can
  fall inside. One side, against the line from before: once acquired, the servo takes a
  stamp beyond its gate at a limited weight rather than dropping it, so two late seconds pull
  its line and the next good stamp reads beyond on the *other* side of the pulled line.
  Counting that one too would trip a minute's hold on two late seconds that came back
  (`a_late_pair_that_comes_back_is_no_step`). A step displaces every later stamp to one side
  of the line from before it; a disturbance that comes back leaves stamps on both sides of a
  line it pulled, and against the line from before it the ones after it read back inside. A
  stamp counts only when it was beyond the gate as it came *and* is beyond the line from
  before the run on the newest stamp's side, so the rule trips only where three of four
  beyond as they came would, at the same stamp: never sooner, never on more
  (`every_step_found_is_three_of_four_beyond_as_they_came`, 51 scripted and seeded-random
  sequences). A large step, every stamp beyond both ways, trips at its third stamp either
  sign. The line from before the run is dropped after `2 × STEP_OF` stamps, a later stamp
  beyond opening a new run on a newer line (from the oldest stamp of the window beyond as it
  came on its side): an old line's gate has widened with the time it coasted, and a rate the
  servo has since followed would carry steady stamps past it. The line a step puts back is
  so at most `2 × STEP_OF + STEP_OF − 1` = 11 stamps old, and the seconds before the run the
  split fits on start no further back. A rate change under outliers beyond on the other side
  is no step: the windows re-acquire it (§4.2), with no hold. The
  placement is unvouched from the first stamp beyond the gate as it came, `STEP_REACH_S`
  before it. The servo's line from
  before the run is put back (`Servo::snapshot` / `restore`: the handed positions continue and
  steer back to it), so no stamp of the ramp is taken for rate (simulated: the rate back to
  7.000 ppm after it had been pulled to 5.4 by three ramp stamps; fewer than four kept, the
  oldest kept). The stamps are then set aside for the lines' minute (`STEP_HOLD_S` = 60 s
  from detection), the servo coasting and its placement used by nothing: the inputs are
  taken by count, exact samples marked `count_placed` (a recording notes them Exact), since
  a rate step that trips the gate (below) would leave a coast at the old rate drifting by Δ
  for the whole minute. The placement is unvouched back 40 s before the first outlier
  (`STEP_REACH_S`), so the cross-rig transfer function's stop reaches past the step; the
  relation reads **Can't tell `StampsStepped`** and the servo's mode **`SetAside`**, the
  words (*cm4's capture stamps jumped; set aside*) naming no cause and blaming
  no rig: a step of system time on either host moves the stamps alike, a rate step past the
  gate and a stream gap whose GAP frame was lost on the link look the same. (A step on the
  taking rig would move every tracked rig's innovation at once by the same amount; stage 1
  does not compare them, so it never names whose clock stepped.)
- **The windows wait for the stamps.** A step moves the 40 s window's slope by about
  D·τ²·1.25·10⁻⁴ ppm (τ the seconds since the step): past its 3 ppm bound at the second stamp
  for D ≳ 6 ms, at the first for D ≳ 25 ms. So while any of the last four stamps is beyond
  the gate, neither the windows' re-acquire (§4.2) nor an engagement is decided, for at most
  8 s from the run's first outlier (`DEFER_S`, two `STEP_OF` spans: the time three of four can
  take to become a step), then the window rule decides: a real rate step's window evidence
  is still there, a step goes to the detector instead of a re-acquire on its ramp, and stamps
  beyond the gate now and then (one in three: never a step) hold neither an engagement nor a
  re-acquire (`stamps_beyond_the_gate_now_and_then_never_hold_the_servo`). Simulated a
  minute into tracking: +2 ms and −2 ms on B, +2 ms on A, ±50 ms on either rig either way
  round, 1 s on either rig, all detected, none re-acquired on the windows.
- **At the hold's end** the cross-rate windows (which carried the ramp too) start afresh and
  the servo re-acquires **in full** on clean stamps: Measuring for 23 s (not *stamps
  stopped*: the minute without a stamp fed was the hold's), then Tracked, counted in
  `reacquired`, the engagement kept. A step that stands moves where the servo places the
  input by the step (the stamps map both rigs' system times): within the audio held of it
  (older audio up to the 2.2 s retained, future audio up to the link offset) the servo
  places it again, Tracked, and a cross-rig transfer function's release relocks or reads
  `FindAgain` (§3.2), the next find showing the arrival moved by the step (−50 ms on A at
  daemon level). A phase reset would do for a true step, but a
  rate step of a few ppm on exact stamps grows through the gate as a step's ramp does, and the
  two cannot be told apart in the seconds the gate takes; the full re-acquire is right for
  both. Cost: about 85 s without a cross-rig result, against 2–3 s for a phase reset.
  Single-channel uses are untouched throughout: the count path takes the column (§3.2).
- **Beyond the audio held** the servo, acquired afresh, places every block outside it:
  Measuring, then Can't tell `NotPlaced` past 10 s. Its offset from the audio is constant, so
  it would never return; a meter without a clock battery booting and then stepped by NTP
  (seconds to years) must recover unattended. So once that has lasted `REANCHOR_S` (20 s),
  with the count path's ring holding every block throughout (never on a link stall), the
  rig's inputs **re-anchor on their own**, as a new stream of the rig does: tracking state
  dropped, a new anchor, `Track` sent again by the control thread. Each input's map move is
  one slip (counted and marked); the gap is the anchor's wait (about 1 s), the ring's
  content and the re-anchor's block. The truthful outcomes: the clocks back within the link
  offset, `SystemTime` again, tracked after the start rule (§4.1); else
  `Arrival { ClocksDisagree { by } }` with the amount, decided again once the clocks agree
  (below). Each re-anchor of an incarnation doubles the next one's wait (to an hour at
  most, `REANCHOR_MAX_S`), a re-anchor because the clocks agree again keeps the count, and
  only ten minutes of clean placement (`REANCHOR_REFILL_S`) refill it: a later step is met
  at the first wait again, and a clock that keeps stepping away and back costs a meter at
  most a re-anchor an hour each way once the waits have grown, never a loop.
- **The step's journal line, by clock** (`remote/track_parts.rs`). A's capture of sample n
  lands on B's index through four relations, each a line in time (a rate offset) that the
  servo's line sums: **their capture stamps** (A's `capture_ns` against `start_sample`: the
  audio server's cycle time against the device), **their system map** (`capture_system_ns −
  capture_ns`: A's stamp line), **our system map** (B's stamp line at its newest stamped
  block) and **our capture stamps** (that block's stamp against its index). Per second fed,
  the joiner keeps each part's mean over the second's frames (a ring of 20 s, no
  allocation); at a step each part's line is fitted over 4–16 s before the run of stamps
  beyond the gate that the step's four end (a stamp beyond within three seconds of the run
  belongs to it; any other second beyond is left out, as the servo left it out). The WARN
  says how many, and gives, for the mean of the stamps beyond the gate, each part's distance
  from its line, and *unexplained*, the rest: the servo's own error and anything the four do
  not hold. Every signed figure in the line is as the stamps are (+: the capture placed
  later here), so our parts and our newest pair enter negated. A part's line absorbs a
  steady drift of that part over those seconds; the split names what moved against it. The
  largest is named. A part of about the whole is where it moved: a map
  part is that host's stamp line (a step or slew of system time, the fit's ramp), a capture
  stamp part is that host's audio server stamping late or early against its audio for
  seconds (no clock moved; the hypothesis of §4.2), unexplained is the servo. Then our newest
  map pair, off the line of the pairs before it and how far it moved our map (its leverage
  times that: the line is the fit's value at the newest stamp, not the pair's, about 1/60 of
  a pair's error over a full window, and Linux brackets a system pair's reads to 20 µs, so a
  late pair read cannot move the map by a gate's worth); how many of our pairs and of their
  seconds moved a map past ±14 µs in those seconds (half the gate's floor, 4 × the 7 µs
  stamp white noise: a part that size takes a stamp beyond the gate with 2 sd more noise);
  and whether the same stamps, each with both map parts taken out and judged against its own
  gate by the step rule (against the line put back, only stamps beyond the gate as they
  came counting, the newest beyond and three of four on its side), would **still have been a
  step**. *Still a step* points away from the maps, at the capture stamps or the servo, as
  far as the lines over those seconds tell. *No step* is given only when a map's part was
  itself past ±14 µs (a pair or a second of theirs counted, or a mean map part); otherwise
  taking the maps out moved the stamps by no more than the noise, and it reads *can't tell*.
  So does a map gone on its slope past the 2 s bound below in the seconds told (*our map on
  its slope: can't tell*): its part there is the slope's guess. The hold's end gives the
  same split for the mean over its first seconds, against the lines from before the step:
  past the lines' end their error grows with the distance squared over their span, so it
  reaches no further past their end, the step's own seconds included, than the seconds they
  were fitted on (12 of a 16 s fit), and says how many. Each rig's own journal logs its
  map's episodes (*stamp clock map: a pair read … moved the map …*, its end and a line a
  minute while it lasts) when a pair moves its map past the same ±14 µs, so A's journal
  shows A's side by time.
- **This rig's block stamps around a step** (`stamp_trace.rs`, journal only). The fan-out
  keeps every block's capture stamp, callback wake time and index for the last 40 s
  (storage taken at the stream's open: 32 bytes a block, 240 kB at 48 kHz / 256). When any
  tracked rig trips, the journal gets, beside the step's line, this rig's stamps against
  their own line (fitted by least squares over the same seconds before the run the split
  fits on), in 100 ms rows from 3 s before the first second whose stamp counted towards the
  step to 3 s after, 1 s rows for the rest of 10 s either side, and 10 s into the hold the
  seconds the first could not yet see. Each row gives the capture stamp's min / mean / max and the wake's
  least-late value and mean, the wake less its constant offset over the fitted seconds,
  with any xrun, signed as the split signs this rig's part (+ = early: a split of "our
  capture stamps −69 µs" reads as stamp rows about −69). A continuity break in the seconds
  before the run can move the stamps against the sample count, so the line is fitted only
  after the last one there, the header saying so, or not at all with under 4 s left. Each
  line is its own journal event, prefixed `<rig>: step at <s> s:` so one search gives the
  block; a second rig's trip gives the first's later block early, cut short. A step of this
  rig's own stamps trips every rig tracked on them over the same seconds: the first gets the
  trace, each other one line naming it. The fan-out writes a block's ~90 lines at once: the
  capture queue ahead of it holds 2 s of audio, and the lines are about 15 kB, well inside a
  pipe's buffer even if the journal stalls. The block
  index a row is placed by only grows within a stream (a counter going back continues from
  the next index, flagged), and the ring is the fan-out run's, new with each stream open.
  Reading the trace: the capture stamp is the audio server's filtered
  cycle time, the wake an unfiltered read of the same clock, and a wake is only ever late.
  The stamp displaced while the wake's least-late value stays on the line: the server's own
  smoothing holds the offset, and the cycle never moved. Both displaced alike: the cycle's
  timing against the sample count moved. Only this rig's stamps are traced; a trip whose
  main part was a remote rig's own stamps is traced on that rig only if it trips there too.
  A backend without a callback time on its capture stamps' clock, or a replay, has no trace,
  and a trip says so.
  Reading it: a change of a JACK port's latency under a running client is not signalled to
  ac2, and the capture stamps keep the latency read when the stream opened. Such a change
  shows as one trip whose *our capture stamps* part (*their capture stamps* when it happened
  on the other rig) carries a constant new offset that stays through the hold: that says
  the audio path's latency moved, not a clock.
  Load reaches a map mostly through refused reads: a system pair whose two `CLOCK_REALTIME`
  reads lie over 20 µs apart is refused (JACK; the fake backend refuses none, and the count
  then reads *not told*, never 0), and the line goes on its slope from its newest kept pair.
  What that costs is the slope's error times the age, so the WARN gives our map's longest
  age in the step's seconds and our refused reads there; theirs reach no header (*their
  refused pairs not told*), and A's journal tells them: an episode (*stamp clock map: no
  pair kept for … s*) begins once no pair has been kept for 2 s (eight reads) and ends when
  one is kept again; the WARN prints the bound beside the age. The 2 s is an assumption
  about a disciplined clock under correction: its rate is steered by parts per million. The
  line's slope is the rate fitted over its pairs, so a steady correction is already in it;
  what builds up while no pair is kept is the change of the steered rate since those pairs,
  and a rate that has changed by 7 ppm since the pairs the line was fitted on is the ±14 µs
  bound after 2 s.
- **Stamps before A's stream** (a step back on B or forward on A by more than A's stream is
  old): they place the remote capture before A's index 0, which no servo can take. Once
  that has stood a second of consecutive frames (`BEFORE_S`: a stray stamp is no step)
  they are set aside (`ServoReport.stepped`: `StampsStepped`, the inputs counted), in a step's hold or not;
  after `STEP_HOLD_S` (60 s) of it with the ring holding every block, once the stamp line
  holds no ramp of the step, the inputs re-anchor as above. A step of years forward lifts the stamp line
  into a ramp whose seconds lie hours apart: no second fills, *stamps stopped* (Coasting)
  for the line's minute, then the stamps are beyond the gate (set aside, re-acquired,
  placed before the rig's index 0, re-anchored). A second a ramp placed far ahead does not
  hold the stamps after it: only a frame bunched into the second just closed is dropped.
- **One decision per rig.** Whether two rigs' system clocks agree is one fact for every
  input of a rig, so the anchor's choice between system time and
  `Arrival { ClocksDisagree }` is made once per rig and source stream (`join_anchor.rs`):
  the input that starts the rig's stream decides, with the wait kept on the rig: a frame
  outside the anchor's span starts 1 s (`ANCHOR_WAIT`) of reading frames, and the one
  nearest the span decides. Past the link offset a frame may have waited in a queue;
  ahead of this rig's newest block by more than a period it may have been read while this
  rig's own hand-off had fallen behind after a stall, its blocks then catching up:
  neither is the clocks. An input restarted by that stream (within the same source
  stream) takes the decision. A new source stream decides afresh, wait included. Arrival
  for a missing synced clock, map or capture stamps stays each input's own: those are
  facts of the frame. A session lists each channel of another rig once
  (`stream::validate` refuses it twice at stream start, session load and rig file), so
  two inputs never share a channel. Any one input on `ClocksDisagree` is enough for the
  rig to be reported and re-decided.
- **Clocks that agree again.** Inputs on `Arrival { ClocksDisagree }` have no servo (none is
  started off system time), so nothing would see the clocks come back: after a re-anchor a
  step that reverses, a slew into agreement (500 ppm, no step ever seen) or a boot that
  anchored mid-ramp would stay on arrival. So the joiner reads the ages of the rig's frames
  by system time, as the anchor does, on every channel of the rig (its first may not be
  captured), and keeps each second's frame nearest the inner band below, as the anchor
  decides on the frame nearest its span. The shown `by` follows that frame; while it lies
  within the anchor's span the relation reads Can't tell `ClocksAgreeAgain` (the inputs are
  still placed on arrival, so nothing across the rigs may average). Once it has lain in the
  inner band, an eighth of a period in from either edge of the span,
  `[−period + period/8, link − period/8]`, for the wait (a source a little ahead is where
  agreeing clocks sit over a fast link, one standing far behind over a slow one), the
  inputs re-anchor as above, the count of forward re-anchors kept. Delivery only ever adds
  to a frame's age, so the two sides of the band differ. Past the link side a source behind
  cannot be brought inside by delay: frames there beside one inside are queued past the
  link offset, and the frame inside decides. On the read-ahead side two things put frames
  beside ones inside: this rig's own hand-off falling behind by a period or more, which any
  hiccup of it longer than a period does and which reads the hiccup's few frames ahead; and
  a source ahead, whose frames read inside wherever delivery delayed them by its lead less
  a period, the rest ahead. So a second with frames read ahead counts as inside only when
  its frames inside outnumber those read ahead by a tenth of both; frames past the link
  side count for neither, and the margin keeps a sweep exactly half inside from flipping
  with each second's count of frames. The margin removes no boundary: it moves it off the
  shares a sweep of whole periods can hold (halves, thirds, quarters) to 55 %. A second
  that does alternate there costs only time, since the wait needs its whole run inside, and
  the failing seconds read apart. A source ahead by less than a link's delivery jitter
  can still pass where most of its frames are delayed that much, as it would at the
  anchor. The ages of a second sweep about a period (of this rig, or of the source where
  that is longer), so a source coming in from ahead passes once a little over half the
  sweep is inside, not its edge: a slew at 100 ppm with periods of 1024 waits some 100 s
  longer than one frame inside would (simulated: anchors 100 and 106 s later). So there is
  a zone the anchor takes (one frame at or past −period) and the wait does not: a source
  ahead of where the wait passes it by up to a little over half the sweep plus the guard,
  an eighth of this rig's period (about 14 ms at 1024 frames and 48 kHz). A source there
  reads apart every second, by how far the read-ahead frame nearest the band lies outside
  the inner edge, never `ClocksAgreeAgain`, and stays on arrival. `AGREE_S` is 90 s, the
  stamp line's minute and slack, so a step's ramp is behind it. A nearest frame
  standing within the eighth of a period at either edge (0.67 ms at 256 frames, 2.7 ms at
  1024) reads `ClocksAgreeAgain` for as long as it stands there: accepted, as there one
  frame's delivery decides the anchor.
- **No stillness asked.** The frames' ages carry the phase of both rigs' hand-offs: this
  rig's block end, and the source's fan-out timer, which runs at its nominal period on its
  own system clock and which the audio callback cannot wake, so a frame waits from its
  capture end up to a source period. Both phases walk at an audio clock's rate against the
  other clock and wrap by a period; at interfaces 60–100 ppm apart (ordinary) they cover
  several ms in a minute and a half. A slew is a straight walk of the age as well, so no
  reading of the age tells one from the other at any rate. The wait therefore asks the
  band alone. A slew enters the band long before it ends. The anchor fixes the map where
  the clocks stand then, read through the stamp line's fit. A fit whose minute holds a
  bend of the system clocks' offset (a slew's end, or a step's ramp), which no line
  follows, is off by up to about 200 samples at 48 kHz for slews up to 500 ppm; one inside
  a straight stretch of a slew is not. The servo acquires for some 30 s from the anchor
  and takes over where the slew has carried the clocks since.
  So the hand-over moves the map by the drift since the anchor, the slew's rate over the
  acquisition (about 140 samples at 100 ppm, 700, 15 ms, at 500 ppm) and the fit's error at
  the anchor: one marked slip, no audio lost. From there the servo follows the rest of the
  slew as rate, unmarked. The slew's end is a step of that rate: the servo re-acquires, its
  inputs taken by count meanwhile (about 80 s at 100 ppm), then *back on the clock servo*.
  A slew still under way can carry the clocks out of the band again, which leaves through
  the step, `NotPlaced` and re-anchor path below.
- **Stalls and the back-off.** A stall of more than 2 s between the rig's frames drops the
  second it fell in and is not counted into the wait, which runs on from the next fresh
  second (a run started over at each stall would keep a link that stalls now and then on
  arrival for good at the hour's wait). An index that steps back starts the run over, and
  so does one second with no frame inside the inner band. The anchor then lies inside
  its span, so it costs the ring and one slip, no wait. A re-anchor that finds them
  disagreeing after all doubles the wait (to an hour), and so does a disagreement that
  comes before the servo has placed every block cleanly for ten minutes since the inputs
  went back to system time (`AGREE_REFILL_S`, counted as `REANCHOR_REFILL_S` is); after
  that it starts over at 90 s. Time on system time alone would not do: a disagreement the
  wait let through leaves the servo placing outside what arrived, the tracker's own
  re-anchor backs off from 20 s to the hour, and its stays pass ten minutes from the sixth,
  which would reset the wait to 90 s for good. A re-anchor that lands on
  arrival for want of a synced clock, a map or stamps compared nothing and leaves the wait
  alone. A later disagreement leaves through the step, `NotPlaced` and re-anchor path,
  which needs a real step, its hold and 20 s: no flapping at the band's edge.
- **What `SystemClock::Synced` does at a step (Linux):** a step goes through the kernel's
  `timekeeping_update(TK_CLEAR_NTP)`, which sets `STA_UNSYNC`; the discipline daemon (chronyd,
  phc2sys) clears it at its next update, within a second or two. The daemon reads the state
  every 5 s (`SYSTEM_EVERY`), so `Synced` reads `Unsynced` for at most that moment, mostly not
  at all. When it is seen, no stamps are fed while it lasts and the phase re-acquires on its
  return (§3.2); when it is not, the gate above is the detector.

### 4.6 This rig's own time base, measured

Each daemon measures its own time base directly, on the fan-out thread, never in the audio
callback: D, the kernel's steered clock less its free-running one (`time_base`). D changes
only when the system time is steered, so a move of the time base is a move of D off its own
line, read with no audio in it. **Nothing here changes what any relation does**: D is
measured and printed, so that real moves on the rigs show whether it accounts for what the
stamps do before anything acts on it.

- **An open stream.** All of it belongs to the open stream: no stream, no reads and no
  row. A reopened stream starts the detector, L(D) and the hour anew, and its first hourly
  row says so: `the first row since the stream opened, N s ago`. A replay's stamps are its
  sample index, so a replay is not measured.
- **Reads.** D ten times a second (three reads of the clocks' shared page); the detector,
  the stamp clock and the stamp map's pairs once a second. A read whose two free-running
  reads lie farther apart than the bracket allows (a slow read, a preemption) is refused,
  never used, and counted in the hourly row. The detector judges each once-a-second sample
  against the line of the 16 s before it and opens a disturbance beyond max(4 × scatter,
  10 µs). Its size is read over the settle window after the onset only: later, the line
  before the onset is far behind and runs off by its own rate error. A disturbance that
  outlasts the settle window is told `still unsettled after N s` once a settle window; then
  the line is refitted over the last minute of good samples, whatever moved in it, and
  what follows is read against that line. Without the refit a lasting change of rate past
  a ppm or so would keep it open for good: the few samples after each move are held at the
  old line's rate and leave it within those few seconds. `within` in that word is the last
  minute's largest distance from its own line, read before the refit.
- **Which clock the stamps run with** is read beside both clocks: the steered one, the
  free-running one, or not measured with the reason. A class is told and used only once it
  has held for 60 s, the stamp map's window, and a change is logged once.
- **L(D).** D's long line, least squares over the last ten minutes of once-a-second reads,
  fitted only once those reads span the ten minutes (a few refused at the old end allowed).
  Were stamps ever fed with D less L(D) taken out, the stamps would hold the free-running
  clock's time over seconds and glide onto the system time's over that long: ten minutes
  is both how fast a lasting move of the system time would be taken over and that glide's
  duration.
- **The step trace.** Each row of this rig's block stamps around a tracked rig's step gives
  `stamp`, `wake`, `D` (against the detector's line as the trace's first block read it:
  the line before the onset while a disturbance is open, else the newest 16 s line) and
  `stamp less D`: each stamp less D as read at its capture time, D read linearly between
  its ten-a-second reads, both against their own lines over the step's fitted seconds.
  The later block reads against the same lines, all three, and starts a second before the
  first block ended: D is handed to the trace once a second, so the first block's newest
  second may lack `stamp less D`. Where D was read near under 75 % of the fitted blocks
  (the stream's first seconds, refused reads, no stamp clock) there is no `stamp less D`
  column and the header says so. L(D) plays no part: any line taken out of the stamps is
  taken up by their own. The time base moving +x shows as stamp rows of about −x (the rows
  count + = early). The header says which clock the stamps run with and what `stamp less
  D` then shows: on the steered clock, flat through a ramp of stamp and D means the move
  is the time base's and removing D removes it, the ramp still in it means the stamps
  moved on their own; on the free-running clock the stamps do not move with the time base,
  so `stamp less D` shows D's move, same sign as the D column (the time base +x: `D` +x,
  `stamp less D` +x, the stamp rows 0), and proves nothing about the stamps; not measured,
  it cannot say which.
- **The hourly row.** `time base, last hour:` gives D's rate and scatter, the worst miss of
  the 16 s line against the next sample, the spread of the one-minute rates, the refused
  reads, the moves, which clock the block stamps run with and their drift against each.
  Then two figures of the block stamps' one-second means:
  - against the 16 s line before each second, median |miss| × 1.48, as they came and less
    D, both detrended over the fitted seconds (L(D) does not enter here either). Where the
    second is much the smaller, the stamps' scatter is the time base's.
  - against one-minute lines, as a relation's 60 s stamp map line sees them: each minute's
    line through the means as they came and through the means less (D − L(D)), L(D) as it
    stood when the minute began and held through it; each minute's robust sd and largest
    residual, the hour's median sd and worst residual, and the robust spread of the
    minutes' rates, with how many minutes each rests on. A line fitted to the means takes
    up the held L(D) exactly, so the residuals are those of the means less D; L(D) shows in
    the rates, the means' less D plus L(D)'s rate then: their spread is what feeding the
    stamps with D − L(D) would leave the stamp map. The less-D figure begins once L(D) is
    fitted, ten minutes into the stream. A second no later on the stamp clock than the one
    before (the same second again after a stall) is not counted.
- **With stamps on the free-running clock**, a move of the time base reaches a relation
  through the stamp map rather than the stamps: a remote capture's system time is placed
  on this rig's stamp clock through the line of (stamp clock, system time) pairs over 60 s
  anchored at the newest (§4.5), so the move enters as that line's ramp and stays at its
  full size once the window has rolled past it.

### 4.7 A shared clock stated by the operator

Two interfaces on one word clock have no rate between them; what the stamps and system
clocks say of the pair is their own noise, and under host load it can read *not locked*
or *can't tell* of a pair that is locked by wire. The operator may state the shared clock
(`rig.shared_clock`, kept on the `RigPeer`). Then the judge returns `shared_clock` before
any timing rule: no system-clock, own-line, cross-rate, disagreement or lateness reason
applies, no hold keeps *not locked* over it, no `Track` is sent and no servo engages, and the
gate runs however the inputs were placed, by capture time or on arrival, by count from
there: one clock keeps the samples' spacing, and a placement on arrival is off by a constant
only. Facts that are no measurement still show: another nominal rate, nothing to join, no link. The rate
the windows read stays in the published clock (withheld while either system clock is not corrected)
and is said once, as a plain line in the rig's details: a false statement shows by it, and it
gates nothing.

## 5. Audio trim (stage 2)

### 5.1 What the job exports

The servo needs, per observation, the **absolute** delay between its output and the stream,
an uncertainty, its media time and a restart flag (`Servo::observe_audio`). The job's `Finder`
runs the `DelayStream` once per window — 0.25 s in the full band (`track_band`), 0.5 s in Mid,
4 s in Sub — and hands each `FinderResult` to `Tracker::observe`. The tracker is a quantizer
(it holds within 0.1 sample, `FINE_AGREEMENT_SAMPLES`, and reports only at the band's edges),
so the observation is the per-window `Arrival.delay_frac` (the lobe fit against a 1/16-sample
pulse model); its `Arrival.uncertainty` is a heuristic, not a 1-σ (0.35 × pulse width × noise
ratio, floored at 0.1 sample).

**One observation a second.** The servo was validated fed one observation a second, and a
path's jitter is not independent between windows inside one second (draughts and temperature
move a path over a second and more): fed four a second, the filter would count one path error
four times. So the job forms **one observation per second** of A's samples from the accepted
windows whose centres fall in it: `delay` their mean `delay_frac`; `sigma` max(sd / √n,
0.1 sample / √n) for n ≥ 2, the window's own `Arrival.uncertainty` for n = 1, until the rig
log below calibrates it; `at` the mean of their centres. In Sub (4 s windows) that is one
observation per 4 s.

```rust
pub(crate) struct TrimObs {
    pub(crate) rig: RigId,
    pub(crate) meas: MeasId,
    pub(crate) epoch: SessionEpoch,
    /// The observation's time, A's sample index.
    pub(crate) at_sample: u64,
    /// Positive: the remote (resampled) stream lags, seconds.
    pub(crate) delay_s: f64,
    pub(crate) sigma_s: f64,
    /// The finder's history restarted (`Finder::restart`: a stream break) since the
    /// last observation; the joiner also sets it on a feeder switch.
    pub(crate) restart: bool,
}
```

Channel: a `std::sync::mpsc::sync_channel(16)` (design value) made by `Joiner::new`; the
joiner keeps the receiver, the session keeps the sender on the control thread and clones it
into jobs. Jobs `try_send` (a full queue drops the observation; a job never blocks). The joiner
drains it with the link frames and calls `observe_audio` (media time formed as in §2).

**Sign.** The finder's convention is positive = measurement late (`meas[i] ≈ (h ∗
ref)[i − D]`); `observe_audio` wants positive = the servo's output lags. With the remote input
as the measurement (`RemoteSide::Measurement` from `cross_side`), `delay_s = +D / fs`; as the
reference, `delay_s = −D / fs`. The job is told the side with its sender
(`JobCmd::Trim(Some(TrimFeed { side, tx }))`, sent by the control thread when the rig engages;
`JobCmd::Trim(None)` when its stream ends).

**When a window counts** (design values, set from the rig log): the outcome is `Accepted` and
its first arrival is the one the tracker follows; the window lies wholly after the last
averages restart and after the gate last opened; and the excitation is broad,
`Confidence.excited_fraction` ≥ 0.8 and `pulse_width` ≤ 1.5 × `nominal_width` (a dispersive
path's first arrival is timed differently under narrowband programme; pink noise passes, much
music will not, which costs only LOCKED during it). A job with a trim sender runs its
`DelayStream` with tracking off too (`Finder::push` otherwise returns early); its tracker then
never moves the delay.

**Is the per-window delay good enough?** Unmeasured. Stage 2 starts with (1) a rig log of
per-window `delay_frac` and `uncertainty` on a locked pair (pupu loopback against ketunkolo's
mic, pink noise, an hour) against the 5 µs path jitter the servo assumes, and (2) the servo
simulation re-run with observations so formed, which sets §6's bound. If (1) shows well above
5 µs, the finer estimator is new math in `ac2-core::delay`: the change of the cross-spectrum's
phase per bin since the bias was anchored, fitted as a delay, weighted by γ² / (1 − γ²).

### 5.2 Who feeds

The servo has one audio bias per rig (`b`); two transfer functions on one remote rig measure
two paths, and interleaving them would trip the innovation gate at every switch. So **one
feeder per remote rig**, chosen by the joiner: it keeps the current feeder until that one has
sent nothing for 10 s (design value), then takes the lowest `MeasId` that sent within 10 s; the
others' observations are dropped, and the new feeder's first is marked `restart`. A transfer
function with both channels on that rig gets no sender (its delay says nothing of the clocks).

### 5.3 Who owns what

The servo absorbs the clock, B against A; the transfer function's tracker follows the delay on
the servo's output, the path (its slow part in `b`) plus the servo's residual. They do not
fight: the servo sees the finder's absolute per-window results, never the MTW's delay.
`JobCmd::SetDelay` only moves the finder's held delay (`Finder::set_held`), so an operator's
set delay changes nothing it sees; only a stream break restarts the finder (`TrimObs.restart`).
The delay drift cue (`remote-inputs.md` §3.2) keeps its words, *path or clocks*.

## 6. LOCKED, defined (stage 2)

**What LOCKED claims**: *audio and stamps are consistent*. The delay measured on the signal of
a running transfer function has matched the clock model within 10 µs rms over at least 30
observations since the model last anchored on it, none refused. It does not claim the path is
still (motion slower than the bias walk is absorbed into `b`, the delay where it belongs), nor
anything of the interfaces' clock sources. The operator (2026-11-25): once the audio is trimmed
on signal, "locked" is a fair observation. `Status::audio_sd_s` is not that evidence (it reads
about 2 µs whatever the path does), so stage 2 adds to `ac2-resampler`:

- **`Status::audio_used: u32`**: observations taken in `observe_audio`'s `Used` branch since
  the bias was last set;
- **`Status::audio_scatter_s: Option<f64>`**: the rms of their innovations, a plain sum of
  squares and count fed in the `Used` branch and cleared at every `BiasReset` (`reset`,
  `reset_phase`, a `restart`, a refusal). Not a ring, not exponential: it moves slowly once it
  has 30 behind it.

**One rule** (control thread): **Locked** ⇔ the row would read Tracked, `audio_used` ≥ 30,
`audio_scatter_s` ≤ 10 µs and `audio_sd_s` ≤ 10 µs (design values; 36° at 10 kHz). Its
negation is the leave rule; there is no second bound.

- **Against the gate.** The innovation's predicted sd is about 5.5 µs at the 5 µs path
  jitter, so the 5 sd `audio_gate` lies near 27 µs: a path well above 10 µs is refused now and
  then, each refusal resets the bias and `audio_used`, and LOCKED waits for 30 more.
- **Near the bound the word alternates** (one rule, no hysteresis): at 8–10 µs true scatter a
  refusal every few minutes (≈ 140 s at 10 µs), each a half-minute of TRACKED; at count 30 the
  estimate has about 1.3 µs sd. A leave bound would not stop the refusals; so none.
- **Silence.** The scatter freezes and `audio_sd_s` grows from about 2 µs by the rate's
  uncertainty (3.3–5 µs over 110 s) and `b`'s walk (8.7 µs over 110 s), passing 10 µs after
  about **1 min 50 s** (stage 2's simulation states it): a pause between songs keeps LOCKED.
  `audio_hold_s` plays no part (`ServoConfig` is fixed at `Servo::new`).
- **Sub** (one observation per 4 s): two minutes of signal; its coarser timing may keep it
  TRACKED.

**Which panes.** LOCKED is shown for the rig and on the feeding transfer function's pane only.
Another transfer function on the same rig reads TRACKED: its path is not the one trimmed, and
§9's leak can put up to 58 µs of the feeder's path into its clock.

**Path jitter.** `path_jitter_s` is 5 µs (indoor, up to 20 m); outdoors 25–50 µs (servo docs).
Fixed indoors in this stage (decision 2: no setting); outdoors the refusals keep TRACKED. Open
(§12).

## 7. What is shown

Words in `ac2-scene` first, asserted as scene text; short per decision 3, figures only on the
Connection page and in `ac2 status`.

- **The rig's heading**: *TRACKED +7.3 ppm*, *LOCKED +7.3 ppm*, through the rig's clock tag
  (`clock_domain.rs::tag_of`, below) beside the pairing; neither a warning. The ppm is the
  servo's rate, one decimal.
- **Pane status line** (`caption`): *TRACKED +7.3 ppm · cm4*, *LOCKED +7.3 ppm · cm4* (the
  feeder only, §6), in place of *clocks agree · cm4*.
- **Connection › Between rigs** (`between_rigs.rs::relation_with_evidence`):
  *TRACKED +7.3 ppm: cm4 resampled onto pupu's clock from capture stamps; phase over minutes
  about 30 µs rms (108° at 10 kHz)* /
  *LOCKED +7.3 ppm: trimmed on the signal of TF 3, within 6 µs rms of the clock model; phase
  over minutes from capture stamps* /
  *TRACKED +7.3 ppm: no capture stamps for 12 s, holding the rate* (coasting) /
  *measuring clocks… (the clock servo acquiring cm4's clock)* (acquiring or deciding); and on
  the rig's block *0 re-acquired*. The cross-rig rate windows' line stays below it.
- **Clock domains** (`clock_domain.rs`): a tracked rig is its own domain; `pair` maps both
  relations to a new `Differ::Tracked { ppm }` (*resampled onto pupu's clock, +7.3 ppm*).
  **The word LOCKED** (operator, 2026-11-26): *audio trimmed on signal*, everywhere; `tag_of`
  reads `TRACKED` and `LOCKED`, the same words on every surface; remote-auto §10 q1's
  reservation (no drift ≥ 30 min; no tag ever read it) is dropped, in `clock_domain.rs`'s
  module doc and there. `add_beside` already adds a differing standing line (*FREE*) to the
  tip and keeps the stream's tag: no new rule.
- **`ac2 status`**: *between rigs cm4 · TRACKED +7.3 ppm* and the Connection page's line
  indented under it.
- **Can't tell**: *cm4's capture stamps stopped* / *pupu's capture stamps stopped*
  (`StampsStopped`), *cm4's clock not acquired in 60 s* (`NotAcquired`).
- **Servo started, not engaged** (deciding past 60 s, or settled under the floor): the held
  words (*CLOCKS NOT LOCKED +3.1 ppm*, `OwnClock`) as today; the Connection line adds *clock
  servo: cm4 +0.1 ppm against pupu, not tracked*, beyond ±1000 ppm *not tracked: beyond the
  resampler's ±1000 ppm*; an engaged servo past it *tracked but clamped at the resampler's
  ±1000 ppm* (`Saturated`, engaged only).

**Gone for a tracked pair:** *CLOCKS NOT LOCKED +7.3 ppm* on the heading, the pane's *Clocks
not locked: averaging stopped*, and the slip cues; all stay for pairs that are not tracked.

**Every exhaustive `match` on `PeerRelation`** gains the arms (they fail to compile otherwise):
`ac2d/src/control/cross_rig.rs::gate_of`; `ac2-scene/src/clock_domain.rs` `tag_of` and `pair`;
`ac2-scene/src/between_rigs.rs::relation_text`; `ac2-scene/src/cross_rig.rs::clock_words`.
Wildcard matches that need a deliberate look: `between_rigs.rs::relation_with_evidence`,
`cross_rig.rs`'s stop words (`(StopWhy::…, _)`), `remote/standing_verdict.rs` `Raw::of` and
`quantise` (the standing feed never produces either), `remote/peer_clock.rs::update`. Samples:
`ac2-proto/src/samples/remote.rs` gains a tracked rig.

## 8. Wire, files, versions

- **Stage 1, the next free `PROTO_VERSION`:** `AudioHeader.capture_system_ns`;
  `PeerRelation::Tracked`; `CantTellReason::StampsStopped { rig }` and `NotAcquired { rig }`;
  `PeerClock.tracking: Option<Tracking>`, `Some` once `Track` started the servo:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tracking {
    pub mode: TrackingMode,
    /// Per rig: the servo is the rig's.
    pub reacquired: u32,
}

/// Rates are the servo's, B against A, ppm; `phase_sd` the larger of its `phase_sd_s` and
/// `stamp_scatter_s`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TrackingMode {
    Acquiring,
    /// Acquired; the rate not yet clear of the floor.
    Deciding { rate_ppm: f64 },
    /// Acquired, not engaged: under the floor, or beyond the resampler's range.
    NotTracked { rate_ppm: f64 },
    /// Engaged, the rate beyond the resampler's ±1000 ppm: steps are clamped.
    Saturated { rate_ppm: f64 },
    Tracking { rate_ppm: f64, phase_sd: Seconds },
    Coasting { rate_ppm: f64, phase_sd: Seconds, since_stamp: Seconds },
}
```

  (`PeerClock.ppm` keeps the windows' figure, hence `rate_ppm`.) The `PeerRelation` doc line
  *Never locked* (`ac2-proto/src/model/remote.rs`) is rewritten to say what LOCKED claims.
- **Stage 2, the next free `PROTO_VERSION` again:** `PeerRelation::Locked`; `Tracking` gains
  `trim: Option<Trim>` (`None`: no feeder), `Trim { by: MeasId, scatter: Seconds, used: u32,
  refused: u64 }`, same derives.
- With each: `docs/protocol.md`, `fixtures/protocol` and `WIRE_LOCK`, the Python
  cross-language fixtures (`tools/protocol`), and the ac2-remote viewer's pin. `TrackReport`,
  `FanoutMsg::Track`, `TrimObs` and `JobCmd::Trim` are in-process only.
- **`ac2-resampler`**: `Status::rate_sd_ppm` (stage 1); `audio_used`, `audio_scatter_s`
  (stage 2).
- **Session format, rig file: unchanged.** Nothing is set.
- **Recordings** of a remote input are of the joined feed. The raw sidecar (`ac2-traces::raw`,
  `VERSION` 5) carries `remote_timing: Vec<RemoteTiming>` beside `remote_slips`, truncated
  the same way:

```rust
pub struct RemoteTiming {
    /// File channel (zero-based).
    pub channel: u16,
    /// Audio file frame from which it holds.
    pub frame: u64,
    /// The stream sample it holds from.
    pub stream_sample: SampleIndex,
    pub placed: RemotePlacement,
}

#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RemotePlacement {
    /// Integer k: the source's samples as sent.
    Exact,
    /// Resampled onto this rig's clock; the servo's rate then, ppm.
    Tracked { ppm: f64 },
}
```

  A version-4 sidecar (recorded before tracking) is brought to 5 by
  `tools/proto-next/convert.py --recordings`: each remote channel placed `Exact` from frame 0.
  `jobs/record.rs::note_timing` writes an entry at the recording's first block for each
  remote channel (`Exact` when it has no `tracked` mark) and whenever its `tracked` mark
  changes: tracking on or off, the count path taking the channel while the servo does not
  place it (`Exact`, then `Tracked` again: a phase or full re-acquire, a fault), or a new rate
  after a `Full` re-acquire (the mark's rate is held between them, §3.2; link loss writes
  nothing); the gaps are `RemoteGap`s as any.

## 9. Not claimed

- **The constant offset** between the rigs (path, interface latencies): unmeasured,
  as today; the delay readout keeps saying it includes it (operator: no calibration step).
- **Phase above a few kHz over minutes on stamps alone** (§4.4): an estimated 20–25 µs sd.
  LOCKED improves the short term only; the long term is still the stamps'.
- **Path changes faster than the crossover.** The servo cannot tell a path change from clock:
  of a 160 µs change (1 °C over 30 m), 58 µs goes into the clock estimate over a minute, 31 µs
  over twenty (servo tests). The feeder still measures the whole change; anything *else* timed
  against that stream is misled by up to that share, hence §6's TRACKED on other panes.
- **Rate steps smaller than the relation's bounds** under TRACKED, and **a second step within
  40 s of a re-acquire** (60 s for 2–3 ppm), when the servo may have acquired on a PLL still
  settling (§4.2).
- **Mixed sample rates.** The resampler covers ±0.1 %; another nominal rate stays refused.
- **A transfer function across two different remote rigs** stays refused: no trim could be
  attributed, and its phase would carry both rigs' wander. A later stage.
- **Outdoors**, the indoor path jitter (§6).
- **A step of system time under the servo's gate** (tens of µs) is followed as phase, up to
  4/3 of it (§4.5); one beyond it costs a minute of Can't tell `StampsStepped` (the inputs
  counted) and a full re-acquire (23 s Measuring), as does a rate step fast enough to trip
  the gate first. A step that stands moves the placement by the step, with no slip mark (the
  relock or `FindAgain` at the gate's release is what finds the arrival again); past the
  audio held of the input the inputs re-anchor (§4.5), on arrival where the clocks now
  disagree, and back on system time 90 s after they agree again (Can't tell
  `ClocksAgreeAgain` meanwhile). Each further re-anchor of the source's run, either way,
  waits twice as long, to an hour, until ten clean minutes refill it: a clock stepping more
  often than that is Can't tell `NotPlaced` or `ClocksAgreeAgain` between re-anchors.
- **The re-anchor paths are tested in the joiner's simulation** (`remote/join_*_tests.rs`),
  not between two daemons: the daemon test of a step that stands is the 50 ms one, inside
  the audio held, which never re-anchors.
- **The cause of stamps that jumped** is not told: a step of either rig's system time, a
  rate step past the gate and a stream gap whose GAP frame was lost on the link read alike.
- **A word-clocked pair that falsely engages stays resampled** for the rest of its stream
  (engagement is sticky; none of 200 simulated starts at ±0.3 ppm came near the fast tier):
  it then reads TRACKED, its phase carrying the stamps' wander where Agree would have joined it
  bit-exact, until a stream bump.
- **False re-acquires just after a (re)start** are not simulated: 40–60 s after one the
  servo's rate sd is 0.5–0.67 ppm against the windows' 3 and 2 ppm bounds (§4.2), and each
  costs 23 s of Measuring and a stop; the rig hour checks the steady state only.
- **A stored trace made under TRACKED** carries no relation: it does not say its phase was
  placed by stamps, so one compared later against a live or Agree trace moves by the stamps'
  wander unmarked.

## 10. Tests

- **Fake rigs** (`ac2-audio` fake). Today the fake is paced at the nominal rate while its
  stamps follow `true_ns`: at +7 ppm its capture falls 8.4 ms behind its delivery over 20 min,
  late frames a real device never makes. Stage 1 adds:
  - **pacing by `true_ns(frames)`** in `Pace::Realtime`; `true_ns` integrates
    `audio_clock_ppm` plus each `ClockStep` in the fault list from its block on, so it stays a
    pure function of the config, shared by the stamp clock;
  - a **shared signal of true time**, `InputContent::TrueTimeNoise { delay_ns: i64 }`
    (integer, as `InputContent` derives `Eq`; generator `ac2_audio::fake::TrueTimeNoise`):
    white noise defined on a grid at the nominal rate by a counter hash of a fixed seed and the
    grid index, and evaluated at each sample's true time through a 64-tap Kaiser-windowed sinc
    (β 8.6, cutoff 0.435 × rate) from a 1024-phase table, adjacent phases interpolated linearly
    (128 multiply-adds a sample), grid values cached in a ring. Measured: flat within ±1.3 dB
    to 0.39 × rate, −1.6 dB at 0.42, below −87 dB from 0.48; 1 µs a frame in a dev build. A
    grid at 2 × rate would leave 64 taps only 32 samples of span, −16 dB at 0.48 × rate. True
    time is absolute (`system_origin_ns` + `true_ns`, the grid index formed in u128, only the
    fraction in f64), with no per-process epoch: two daemons in two processes sample the same
    signal. Band-limited, so it can be evaluated at any instant (raw noise could not), dense
    in frequency where 200 log-spaced tones would leave the finder's bins unexcited
    (`min_excited_fraction`), and cheap where a multitone would not hold real time at
    `ac2-audio`'s dev opt-level. `ac2d/tests/it/true_time_finder.rs` runs it through
    `DelayStream`: every window `Accepted`, `excited_fraction` ≥ 0.999, the delay within 0.001
    sample, which stage 2's tests need too. A +7 ppm device drifts against a 0 ppm one
    analytically (measured 8.004–8.006 samples over 24 s for 8.005);
  - `FakeFault::NoCaptureStamps { at_block, blocks }` and `FakeFault::ClockStep { at_block,
    ppb: i64 }` (integer: `FakeFault` derives `Eq`); `at_block` is the first frame of that
    callback, frames an `Xrun` lost counted. Stamp wander waits for stage 2.
- **Daemon, two in-process daemons on fake devices** (`ac2d/tests/it/tracked.rs`, all
  `slow_`). Rates sit well clear of every bound (the fakes' stamps are exact):
  - +7 ppm free-running source, its session running 70 s before A takes the input (own line
    `Measured`): TRACKED within the 70 s wait (45 s the slowest simulated start), the transfer
    function runs, its delay within ±0.5 sample of its first value over two minutes, no slip
    (the hand-over is the servo taking over, not loss) and **0 re-acquired**, no gap in the
    recording unless a frame came late (a delivery stall on a loaded machine); a recording
    opens with a `Tracked` entry, and on a host that kept time any entry after it is a
    stretch placed by count and the servo back on the same rate, an entry each way (the last
    may run to the recording's end), no more stretches than late frames, no more audio in
    them than the late frames' (A and B share a period there; with B's period longer one
    late frame stands for several blocks), and under a quarter of the recording in all (§3.2, *a
    pull past what arrived*);
  - an agreeing pair stays Agree, no servo started, its recording placed `Exact`;
  - one run of faults: a source gap (`GAP`, the relation Tracked throughout);
    `NoCaptureStamps` for 75 s (Coasting, Tracked for 60 s, then Can't tell *capture stamps
    stopped*; stamps back: Tracked); `ClockStep` +5.6 ppm (re-acquired once, Measuring,
    Tracked again within 80 s: 21 s detection + 23 s acquisition + ticks and slack);
    a transfer function across the rigs on a fixed delay through all of them: no slip on the
    input but one over the source's own lost frames (where a block of
    it fell to the count path, counted, no larger than the loss), none on the transfer
    function, the set delay unchanged and
    the arrival found within 0.5 sample of where it was before; an SPL meter on the input
    reading through all of them;
  - an SPL meter on the tracked input (`tracked/spl.rs`): stamps stopped with a source gap
    inside (Can't tell `NotAcquired`, Tracked again once they are back), a `SystemTimeStep`
    of −50 ms on the taking rig (Can't tell `StampsStepped` with the mode `SetAside`, no
    *stamps stopped* at the hold's end, then Tracked again): its Leq within 0.2 dB of its first
    seconds', its unmeasured time within 0.1 s of what a recording of the same input marks as
    never arrived (the meter rule itself, on any load); a transfer function across the rigs
    released with `FindAgain`, the arrival found 50 ms (2400 samples) off; a recording through
    it notes Tracked and Exact alternately, each change once.
  - Both meter checks also run in the rides-out test above.
  - The meter rule holds at joiner level only for: a source restart (a new incarnation:
    a new stream, counted until engaged again), a saturated servo.
- **Servo and engage rule, simulated** (`track_tests.rs`, `RigTrack` fed one stamp a second
  with the configured stamp noise): a seconds stamp the mean of its frames for B frames of 256
  and 1024 samples, a bunched frame dropped, a second under 90 % or cut by missing stamps not
  fed; +7 ppm engaging on the fast tier, 1 ppm on the slow one alone; an agreeing pair never
  engaging over 200 starts of 300 s, nor at ±0.3 ppm (a word-clocked pair's own-line error:
  two interfaces on one clock off both system clocks read so); only the cross rate apart
  (2.4 ppm) engaged within 180 s; a pair that agreed then stepped 5.6 ppm engaged; a new
  stream (a source restart) engaged again; the rate-step re-acquire back to the tripped
  window's start; the mark's rate between `Full` resets; +1500 ppm `Saturated` (its relation
  held, Not locked at that rate, row by row below); a rate no servo runs at refused.
- **Joiner unit tests** (`join_track_tests.rs`, `join_fallback_tests.rs`; A 1024 and B 256
  samples a period): a stale or duplicate `Track` ignored; a stream bump re-anchoring every
  input of the rig; link-side loss resets one resampler, not the servo; frames lost past the
  link offset a gap, not late; a stalled frame late, the margin falling by the stall; missing
  stamps coasting and naming whose; a break on A and a gap on B resetting the phase; the
  hand-over block counted, no gap, `tracked` from the next, its slip the drift since the
  anchor; stamps stopped with a gap inside, a gap on B, and a rate re-acquire, left to the
  count path with no lasting gap and **no slip**; a frame later than the link offset kept
  on the servo, a gap, no switch; B's frame edge 9 and 19 samples past A's block end and the
  next frame held up past one block's release (one block) and two (two), placed by count
  within half a sample of the true time, back on the servo, no slip, 1 and 5 late frames
  and one block marked late; a delay that lasts with the edge in the window late-marking
  every block from the stretch's second on, the margin negative throughout, the last whole
  block within half a sample and the block's walk of the true time: at 50, −450, +520 and
  −520 ppm the stretch ends with the window, back on the servo, no slip, no re-anchor; at
  7 ppm with one re-anchor 20 s in, one slip, the margin positive after and nothing placed
  by count again; the map's move onto the servo filling no head the ring never held;
  nothing late after a source's own restart of 0.5, 1.5 and 3 s,
  on the servo or in a counted stretch, after the dry ring's slip once the link's delay rose
  for good, or while a step past the arrival margin leaves the servo's pulls short; a system-time step of 20 µs on either rig followed as
  wander; of +2 ms and −2 ms on B, +2 ms on A, ±50 ms on either rig either way round and
  +1 s on B, a minute into tracking: detected (the estimate from before it put back, no
  re-acquire on the windows), held with the columns counted, then *measuring* and
  re-acquired in full, back on the servo with no slip and Tracked; 1 s the other way (A
  +1 s, B −1 s): Measuring then `NotPlaced`, never Tracked, re-anchored once on its own,
  on arrival 0.93 s apart, about 1 s of gap; A −1 s and B +1 s tracked again, no re-anchor;
  a year forward on A (stamps before A's stream: set aside, re-anchored once) and on B
  (stamps stopped through the ramp, set aside, `NotPlaced`, re-anchored once), each on
  arrival a year apart; a counted or switched column restarting a transfer function's
  averages, a counted one fed to neither the averager nor the finder, a switched one
  restarting the finder, no slip, two counted inputs of one rig averaging on and of two
  rigs not (`transfer_cross_tests.rs`); the recording's entries: Exact while the count path
  takes a column, Tracked again after; a lone stamp beyond the gate no step, and one in three
  holding neither an engagement nor a re-acquire (`track_tests.rs`); a restored servo
  snapshot keeping the handed blocks continuous (`ac2-resampler`). The simulated source
  hands each frame on at the next tick of a timer of its nominal period, so the frames'
  ages carry its hand-off phase walking and wrapping as on a rig. Clocks that agree again
  (`join_redecide_tests.rs`): re-anchored after the wait whatever the hand-offs' phase does
  (100 and 1000 ppm apart either way, periods of 1024 and 4096, the phase's period against
  either edge of the inner band, the wait first and at the hour), and during a slew; a
  second outside the inner band starting the wait over, a stall not counted into it;
  interfaces 100 or 500 ppm apart, the source's period 1024 or 4096, tracked after the wait,
  each hand-over the drift since the anchor to a sample, the anchor's moment being where its
  frame's audio resumes after the restart's gap (up to a link offset and a period past the
  block its slip is marked on); a
  re-anchor with a 100 ppm slew under way, the audio clocks 7 and −100 ppm apart, its
  hand-over the drift, the slew over the acquisition and the fit's error at the anchor to
  a sample.
- **Control unit tests** (`tracked_tests.rs`, `cross_rig_tests.rs`, `remote_ctl_tests.rs`):
  `tracked_relation` row by row (Measuring in the publish that sends `Track`; Tracked through a
  `Phase` reset; `StampsStepped`, `ServoSaturated`, Measuring then `NotPlaced`; the mode
  `SetAside`);
  `gate_of` with `unvouched_s`
  frozen (one `JobCmd::Clocks` per stop); `track_sent` cleared with the joiner.
- Not built in stage 1: a 20-minute daemon run (the rig hour checks it, §10 rig acceptance),
  the +1500 ppm and cross-rate-only cases at daemon level (the fake's stamps follow its own
  rate, so its own line cannot be set apart from the cross rate), and stage 2's tests:
  pink-noise transfer function → LOCKED after 30 observations; generator off → Tracked after
  about 1 min 50 s; white path jitter of 30 µs → refusals, stays TRACKED; **correlated** path
  jitter (Gauss–Markov, 20 µs sd, τ 5 s) → stays TRACKED, its `audio_scatter` reading it; a
  step in the path delay → a bias reset, no phase step, LOCKED again after 30 s; two transfer
  functions on one rig: one feeder, the other's pane TRACKED, the feed kept while the feeder
  has signal and moving with `restart` 10 s after it stops; a remote *reference*: LOCKED
  reached (the sign).
- **Recorder:** a recording started after TRACKED opens with a `Tracked` entry.
- **`ac2-resampler`**: `rate_sd_ppm` (stage 1); `audio_scatter_s` reads injected path jitter,
  not the model's figure; it and `audio_used` clear on every bias reset (stage 2).
- **Scene:** every string of §7; the clock-domain tags `TRACKED` and `LOCKED`; the slip
  and *CLOCKS NOT LOCKED* strings absent for a tracked pair.
- **Rig acceptance (operator present; it emits):** pupu's loopback against the CM4's USB mic,
  pink noise: TRACKED within 30 s; LOCKED within a minute of noise; delay steady and **0
  re-acquired** over an hour (not met on first hardware, 2026-11-30: 2 in the hour, §4.2);
  the phase compared at 1 and 10 kHz minute to minute (the 20–25 µs estimate checked);
  acquisition time and stamp scatter at §2's configuration; noise off,
  Tracked after about two minutes. Before stage 2: §5.1's per-window delay log.

## 11. Stages

Each lands green on its own.

- **1 — tracked on stamps (daemon).** `capture_system_ns` on the wire; the fake's pacing,
  shared signal and two faults; `Status::rate_sd_ppm`; the servo, one stamp a
  second, the resamplers, `FanoutMsg::Track`, `TrackReport`, engage, the tracked path, the
  re-acquire, `vouched`, `RateWindow::first`; `tracked_relation`, `Tracked`, `StampsStopped`,
  `NotAcquired`; `GateBasis.unvouched_s`;
  the link default; the sidecar's `remote_timing`; scene words, clock domains and `ac2
  status`. Testable alone: everything but LOCKED. Delivers the operator's case at stamps-only
  phase quality.
- **2 — audio trim and LOCKED.** Starts with the rig log and the simulation (§5.1); then
  `audio_used` and `audio_scatter_s` in `ac2-resampler`, the per-second observations, `TrimObs`,
  the feeder, LOCKED and its words. Needs stage 1's tracked path.
- **3 — the app.** The heading, the caption and the Connection page's lines placed; snapshot
  for the final look.
- **Later:** a stated absolute offset between rigs (timing study B2/B3); a transfer function
  across two remote rigs (§9); outdoor path jitter (§12).

## 12. Open questions

1. **Fade the phase under TRACKED?** Above about 1.1–1.4 kHz the estimated wander exceeds 10°
   over minutes. *Recommendation:* no; a faint phase reads as *held result* (decision 8b).
2. **LOCKED's bound**, 10 µs rms, re-checked against the rig log. *Recommendation:* one bound;
   a gusty or narrowband case reads TRACKED.
3. **Outdoor path jitter.** *Recommendation:* indoor value now; later estimated from the audio
   innovations (the figure LOCKED reads), so no setting is ever needed.
4. **Stored traces under TRACKED** carry phase good to about 30 µs rms against a later live
   one. *Recommendation:* not in these stages; later record the relation with the trace.
5. **A rate step that read Measuring with no re-acquire counted.** Answered: one block the
   servo read past what had arrived while the ring held it (§3.2, *a pull past what arrived*):
   B's frame edge within the kernel's lookahead past A's block end, open about 11 % of the
   time at 7 ppm in stretches of some 80 s, and the next frame more than about 5 ms later than
   steady. That block comes from the ring within half a sample of its true time and reads
   Measuring (`unplaced_s` ≤ 10 s, §4.3); the servo takes the next. Its frame counts late.
6. **Capture stamps from a line over the source's own sample index** instead of the per-block
   cycle time: a fit of system time against the sample index removes the wake jitter and the
   load-dependent lateness of the cycle time from the stamps, if §4.2's hypothesis holds. It
   changes what capture time means on the wire, the noise model of §2 and the protocol
   version.

## 13. Decisions

Operator, 2026-11-25:
- **Resample on the taking rig**, in its joined feed; the source rig is unchanged.
- **Automatic**: tracking only when the stamp relation reads Not locked by rate with both
  system clocks synced and capture stamps present (system-time anchor); an agreeing pair stays
  bit-exact; once engaged, engaged until the stream restarts or re-anchors.
- **Short words**: *TRACKED* and *LOCKED* with the ppm; figures on the Connection page and in
  `ac2 status` only.
- **No calibration step**: the constant offset stays unmeasured.
- **Audio trim is in the workflow**: the normal measurement's signal trims; nothing extra is
  played.
- **Can't tell stays refused**: no servo without synced clocks and capture stamps.

Operator, 2026-11-26:
- **LOCKED means audio trimmed on signal**, everywhere (§6, §7); `remote-auto.md` §10 q1's
  reservation of LOCKED for no drift ≥ 30 min is dropped.
