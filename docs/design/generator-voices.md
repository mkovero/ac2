# Generators per measurement: each measurement plays its own stimulus where it asks

A measurement that plays owns its **generator**: one signal at a typed level on outputs it
**owns**, each output with an optional trim. Choose a measurement, arm its generator, fire it;
choose another, arm, fire: several generators play at once on distinct outputs. An output belongs
to at most one generator at a time. Measurements that only listen need no generator: they measure
whatever plays, as today. Sweeps, stepped sweeps and dynamics programmes are **run generators** of
their measurements. One ad-hoc generator per client (no measurement) stays for the CLI and the
app's rig settings. Any client may command any generator; the lease only proves a client is alive.

## Why one stimulus is not enough

Today the daemon renders one mono signal to every listed output (`GeneratorSettings`; `ac2-audio`
`output.rs`) under one exclusive lease; a measurement's stimulus plays only once a client arms
settings. A sweep is armed as `gen.arm { Signal::Ess }` and run by `sweep.run`.

A Studer limiter card needs 1 kHz −8 dBFS on out 3 (above threshold) and −30 dBFS on out 4
(below), to see how far a linked channel follows, with the loopback as both transfers' reference,
while another measurement keeps pink noise on a monitor output. `dynamics.md` *Link* asks the same
from the run side: bursts on some outputs while others hold the pilot.

**Depends on the bin lock** (`thdn-off-bin.md` stage 3: `on_bin` in the sine, the daemon resolving
and reporting the played frequency), not on main yet (main: PROTO 118, session 54). It lands first
with its own bumps; this design takes the ones after it.

## A generator per playing measurement

```text
StimSpec   { signal: StimSignal, routes: Vec<Route> }     // MeasConfig.stimulus: Option<StimSpec>
StimSignal (serde tag "type"):
  noise { colour: white | pink | periodic_pink { period }, band: Option<BandLimit>, level: Dbfs }
  sine  { freq: Hz, on_bin: bool, level: Dbfs }
Route      { output: u16, trim: Db }                      // trim ≤ 0, typed; default 0
GenKey     = Meas(MeasId) | Adhoc(Rev)                    // Rev: the client's lease id, never its token
```

- **The signal carries its level**; only noise has a band (today's loose `band` goes).
- **Trim per route.** The Studer bench is one generator: 1 kHz −8 dBFS on out 3 at 0 dB, out 4 at
  −22 dB, the loopback at 0 dB; one source, so all routes are in phase. A trim never raises: the
  level is the loudest any output gets. The daemon refuses a trim above 0 dB or not finite; the
  mixer clamps a route gain to [0, 1] whatever it is handed.
- **Listening measurements need none.** Eight mic transfers on one pink keep no stimulus; one
  measurement (or an ad-hoc generator) plays the pink and all eight measure against the loopback.
- A sweep or dynamics measurement's run generator is `Meas` too. `GenKey::Adhoc` names the lease by
  its id (the generator `rev` its acquisition made, as `Generator.lease` today); no token appears in
  state or session.

Why per measurement: the measurement already owns its stimulus, so "what plays where" reads off
the measurement list, and a generator never outlives the reason it plays.

## Outputs are owned, never summed

A generator **claims** its routes when armed and **releases** them when stopped or disarmed, once
its fade-out has ended. An arm, a stimulus edit or a run naming an output another generator owns is
refused (`output_owned { output, owner }`, shown as the owner measurement's name).

Arming has two purposes (operator): it **reserves the outputs** for that measurement, and it is the
first of the two steps before sound. The reservation is why an armed generator keeps its claims
until it is stopped or disarmed, including after its client has gone.

An arm blocked only by a fading owner gets a **deferred reply**: the control loop goes on; when the
fade ends the arm re-checks the claims and admission and is taken or refused. Arms already waiting
are taken before a new arm is looked at, so a later arm never takes an output ahead of them; of two
arms waiting on one output the first is taken and the second refused `output_owned`. A stop-all, the
client's lease ending, a session load or a stream close answer it refused, each naming its cause.
An arm still waiting at the bound (twice `FADE_SECONDS` plus two device periods) is re-checked and
taken: on a device that runs, however late, the callback's owner table keeps the new slot off the
outputs until the old slot's fade has ended, so there is no overlap and no step. Only when the
callback rendered nothing since the arm began to wait (a stalled device, on which no fade can end)
are the old slots cut, which steps every output they play, a still-firing generator's included.

**Why no summing.** Every case found so far is one signal per output: the same signal at two levels
is one generator with trims, and several components on one output are a `tones` signal (later
section). Ownership keeps the level rule per generator, the loopback one known signal, and the
callback free of cross-generator arithmetic. Summing can come later behind the same API.

**Claims end with their reason.** Deleting a measurement whose generator is armed or firing stops it
and releases its claims after the fade (a run in progress still refuses the delete, as today).
Session load and stream close stop every generator and clear every claim; a session load waits
for those fades to end, bounded at twice `FADE_SECONDS` like the deferred arm, before the new
session's measurements exist, so a loaded measurement's id never meets a slot still fading for an
old one. Stop-all fades every slot. A stream close requested while the callback runs fades every
slot first (bounded by `FADE_SECONDS`); the hard cut is only for a stream going away with a dead
callback.

**A stalled stream** ends no fade. A stream is stalled when the callback's rendered-frame count has
not moved since the wait began; a slow stream (a late callback, a fade outlasting the bound) is not,
and its slots are never cut: the arm is taken and the fade finishes. At the bound (session load or
deferred arm) on a stalled stream the handle first
makes the old slots unable to sound again: it moves their stop epochs and sets their cut, so a
callback that resumes renders zeros for them (a click on resume is acceptable: the device stood
still). Only then does the handle's own owner table free their outputs; the daemon's timer never
frees an output itself.

**JACK ports.** Ports are connected per route set (`connect_only`, `crates/ac2d/src/stream.rs`):
the loopback output stays connected always, as today, plus the union of all claims; any other port
is disconnected only after its owner's fade-out has ended.

## Clients: anyone may command anything

**No protection between clients** (operator). Any client may arm, fire, edit or stop any generator;
nothing is refused because another client fired it. The daemon keeps, inside the control
side only, which lease last fired each generator, for liveness; the audit log records who
commanded what, as today. No client name appears in generator state, in the UI or in a refusal:
`leases` is the list of connections, nothing more.

**The lease is liveness only.** Every client acquires a lease (`gen.acquire`, never exclusive; the
`force` flag goes) and refreshes it. Each slot has its own gate (in the generator
handle, `GeneratorHandle::fire` / `refresh` / `take_tripped`): a fire puts the slot under the
firing lease's gate, and `gen.refresh` moves the deadline of every slot that lease last fired. An
edit never moves liveness: a restart edit re-issues the fire under the gate it already had, and only
if the generator was firing. If the client vanishes (its deadlines pass, `gen.release`, a network
drop or a revoked key: all the same), its slots fade on the audio thread even with the control
thread stuck and **latch silent**: refresh never reopens a tripped slot, only a new fire (a fresh
generation) does. A trip also moves the slot's stop epoch, so a pending fire is dropped. A trip ends
that lease, as today (`control/generator.rs`). **A measurement's generator returns to plain armed
with its claims** (operator: arming reserves the outputs, and one operator works the rig, so the risk of a later
Enter is accepted as long as armed shows: orange row and bar state); nothing marks why. An ad-hoc generator ends: disarmed, claims released
after the fade, including one the tripped lease fired while the lease naming it is still alive (one
rule, no exceptions). Before executing any command the control loop drains the tripped slots
(`take_tripped`) and clears their lease-to-slot links, so no command acts on a firing state the
audio side has ended. The callback reads the clock once and checks every slot's deadline against it.
Stop never needs a lease. `ac2 gen fire M` holds the foreground and keeps its lease refreshed until
it exits, as `ac2 gen sine` does today.

**No stale-view check.** There is always one operator behind all clients (operator), so arm, fire,
`sweep.run` and `dynamics.run` (`ctrl/command/run.rs`) carry no measurement revision: the runs'
`base` and their `stale_meas` refusal go; runs keep their `lease_token`. A stimulus edit by
`meas.update` is never refused on `base`; `meas.update`'s `base` for the rest of a measurement's
config is out of scope here.

## Arm, fire, edit, stop

```text
gen.arm      { lease_token, what: ArmWhat }   // Meas(MeasId) | Adhoc(StimSpec)
gen.fire     { lease_token, gen: GenKey }
gen.settings { lease_token, gen: Rev, spec }  // an ad-hoc generator
gen.stop     { which: All | Gens(Vec<GenKey>) }
meas.update  { … }                            // a measurement's stimulus, unchanged command
gen.acquire / gen.refresh / gen.release / gen.ceiling
sweep.run / dynamics.run                      // fire of an armed run generator
```

`ArmWhat::Meas` arms what the measurement holds (its stimulus, or its run); `gen.fire` on a run
generator is refused (`sweep.run` / `dynamics.run` fire it). An arm with no routes or without an
open stream is refused. Fire, runs and a deferred arm being taken are refused while `detecting`, as
today. An arm cuts a running burst, as today (no protection between clients: the last command
wins), so the burst never shares an output with a generator.

**Edits while armed or firing** (`meas.update` of the stimulus, `gen.settings` of an ad-hoc one):

- a level edit ramps (the source's fixed-length level ramp);
- a trim edit, a route removed or a route added is a route-set change: the whole slot fades out
  and back in on the new routes, as a route change does today (`output.rs`); no per-route ramps;
- a signal, frequency or band edit is a restart: fade out, install a fresh source and, if it was
  firing and not tripped, re-issue the fire with the new generation (below) under its existing
  gate; fade in at phase 0;
- a removed route's claim is released after the fade; an added route another generator owns
  refuses the whole edit (as `gen.settings` refuses today, `control/generator.rs`);
- an edit leaving no routes is refused like an arm with none (as `check_settings` today), so a slot
  never exists without an owned output;
- the stimulus removed stops and disarms the generator; claims are released after the fade.

**No cross-generator start alignment**: generators fired one after another start where each fire
lands; nothing reads a phase relation between them.

What stays is **stale-start safety**. Each fire message carries the slot, the source generation it
was meant for, the slot's stop epoch and the global epoch (universal stop moves the global one, a
generator's own stop or trip only its slot's). The callback starts the slot only if the installed
source has that generation, neither epoch has moved and the slot's gate deadline is ahead.
Otherwise, or when the source has not arrived within 100 ms (counted in blocks), it drops the fire
and reports it, so the control side clears `firing` and says the fire failed. A slot is audible only
when `run` is set **and** its fire was taken; a full source queue refuses the fire before any
message. A sine starts at phase 0, so all its routes are in phase.

**Stop** of one generator is slot-only: it fades the slot, then hands the source back on the retired
ring (kept and retried next callback if that ring is full), so a stopped generator never resumes.
The stream-stop `cut` stays global.

## Run generators

- **Arm** is `gen.arm { Meas(meas) }` on a sweep or dynamics measurement: it claims the
  outputs the run lists (`SweepConfig.outputs` / `DynamicsConfig.outputs`) and nothing else; the
  daemon never adds an output. An output another generator owns is refused (`output_owned`).
  **A run whose `reference_input` is the loopback input must list the loopback output**, else arm
  and fire are refused (`loopback_not_claimed`): today only the app's form checks it
  (`ac2-ui/src/forms/rows.rs`). Admitted at the run's level (a dynamics programme's highest burst).
- **A run owns its settings** (operator): it plays the run settings stored with its measurement
  (`SweepConfig` / `DynamicsConfig`: range, length, level, outputs), snapshotted when it fires. The
  measurement's live stimulus, which the bar edits, never changes what a run plays.
- **Fire** is `sweep.run` / `dynamics.run`, refused unless that run generator is armed. If the run
  settings changed since the arm, the fire claims and admits again; a refused re-claim refuses the
  run and keeps the old claim, an accepted one swaps it. The run then does what it does today:
  recorder attached first, the train handed to its slot under the gate of the run's lease. A
  finished run disarms and releases its claims after the fade, as today (`sweeps.rs`,
  `dynamics.rs`): the outputs it held free up for whatever is armed next.
- **A gate trip during a run aborts it**: the recorder is detached as `abort_runs(LeaseExpired)`
  does today (`control/generator.rs`); the run generator then follows the vanished-client rule.
- **Other generators keep playing** on their own outputs (operator); stopping a run stops only its
  slot.

`Signal::Ess` **leaves the wire**: a sweep is described only by its `SweepConfig`.

**Link** (`DynamicsConfig.held: Vec<HeldOutput { output, level }>`): the programme source renders
two lanes from one carrier phase, the bursts and a held pilot, and each route picks a lane. Held
outputs are claimed with the run's own; admission checks each held level as an absolute level
(V10, where `held` arrives).

A lowered ceiling that refuses a run generator aborts the run, as any stop of a run does today.

## Detection burst and selftest

The loopback detection burst (`crates/ac2d/src/detect.rs`) and `ac2 selftest`
(`crates/ac2-cli/src/selftest/mod.rs`) open their own streams: no slot, no claim. Their output path
gets the same not-finite check and clamp. Detection stays refused while **any** generator is armed
or firing; the state shows it as its own `detecting` flag, not as a generator. Stop-all (Esc) and
the end of the detecting client's lease still cut the burst, as today (`control/generator.rs`).

## Maximum level

The system maximum (`generator.ceiling`, dBFS RMS, never above `ac2d --max-level`) keeps its
meaning: **no output carries more than it**, checked per generator since an output has one.

**Admission** (daemon: arm, edit, every fire (one compare), ceiling change, a deferred arm when
taken): level ≤ the ceiling and level × the source's crest ≤ full scale, admitted by the output
limit (`max_level.admits_peak`, as today); trims only lower, so the level bounds every route (the
same rule as the handle guard and `validate_level` in `ac2-core`). A lowered ceiling first sets the
handle's RMS ceiling, then stops the firing generators above it and disarms the armed ones above it,
so nothing above it can fire or ramp in between; the others play on. The callback clamp sits at the
peak limit, 6 × the ceiling RMS (`peak_limit_db`), so it does not bound the RMS: admission and the
handle guard enforce the max.

**One level path, guarded in the handle.** Levels live in each source's `LevelControl` atomics in
`ac2-core`, which `ac2-audio` does not depend on. So `ac2-audio` defines a level trait (`LevelSink {
fn set_rms(&self, rms: f64) }`) registered with each source together with its crest; the ac2d
wrapper implements it over `LevelControl`. The handle holds an **RMS ceiling** of its own
(`set_ceiling_rms`), set in `after_open` (`control/stream_ctl.rs`) and on every ceiling change;
`set_max_level` stays the peak limit. `handle.set_level(slot, rms)` checks RMS and peak and only
then calls the sink; `set_source` carries the source's declared RMS and crest and is checked on
them; `set_routes` refuses an output another slot owns. `LevelControl`'s build-time ceiling goes
stale (higher) after a lowering, so the handle is the binding guard; a raise is refused while
anything is armed or playing.

**In the callback** (no allocation, no locks): non-finite samples are zeroed per slot, and written
samples are clamped to the lower of the open `MaxLevel` and `limit_bits`; both are counted. Only
`ac2 selftest` reads `limited_samples` today; the state gets one `limited` count (V2a) and the
daemon a log line on any increase (V4a).

## The mixer in `ac2-audio`

`GeneratorPort` becomes a mixer with **one slot per open output channel**, preallocated at stream
open: one owner per output, so there are never more generators than outputs. Nothing is allocated
afterwards. Per slot: source and retired rings (`rtrb`), a route ring (a `RouteSet` plus each
output's trim as a linear gain and its lane), a `run` atomic, a stop epoch, a source generation, its
gate and trip latch, its own fade envelope (`FADE_SECONDS`), a `CHUNK`-sized scratch per lane, and a
state atomic (silent / fading / active) that tells the control side when a fade-out has ended. The
slot's constant-slew gain carries fades only.

Per chunk: fill each audible slot, apply its envelope, check finiteness, write it to its own routes
(times their trim), clamped; channels no slot owns get zeros. Idle slots cost a flag test. Per
sample, a sine slot is one phase step and one `sin`, a noise slot one RNG draw plus its shaping
filter (pink: a few multiply-adds; band limits: a biquad or two), and each route one multiply. The
handle keeps each output's owner and refuses an overlapping route set. One generator history
remains, written from the **loopback channel's final samples**, so it equals what leaves on the
loopback. The cost counts against the callback's DSP share (`scale-64io.md` §4.4); V1b's bench
confirms it with 64 outputs, each its own firing generator.

## What a measurement is measured against

The reference stays each transfer's **reference input**, as today. What changes is which generator
it hears: for a loopback reference, the **owner of the loopback output**, known to the daemon.

| transfer's reference input | feeding generator | reads |
|---|---|---|
| the loopback input, something owns the loopback | the loopback output's owner | against the loopback; delay-finder edges and tone from that owner |
| the loopback input, nothing owns the loopback | none | **no reference**: *nothing plays on the loopback* |
| another input (a reference mic, a tap) | unknown: ac2 cannot see that wiring | against that input as today; edges from every generator, as today |

- **No trim correction** (operator): a transfer reads what passes the device against its reference.
  In the Studer bench ch2's transfer reads −22 dB plus the card's gain, because the loopback carries
  the tone at 0 dB and out 4 at −22 dB; losing 22 dB on the way is information.
- **Delay finder edges** (today: to every transfer, `jobs/finder.rs`) go to each loopback-referenced
  transfer from the loopback owner only, so N transfers on one generator all get them.
- **THD / THD+N nominal tone** (today: to every spectrum), only from a **firing** sine: a spectrum
  takes its own generator's (its own noise: none); with no generator of its own, the loopback
  owner's (noise there: none); with nothing on the loopback, the only firing sine; with several,
  none and the plate says *several tones playing*; with no sine firing, none and no plate text.
- **Timing monitor** (`q3-loopback-timing.md`): `NoStimulus` follows what is in the history, now the
  loopback channel's samples; a generator on out 4 with nothing on the loopback reads `NoStimulus`,
  as expected (the Studer generator keeps its loopback route).

## State, session and app files

`Generator` keeps `rev`, `ceiling*`, `last_action`; the single `lease/owner/armed/firing/settings`
become `leases: Vec<LeaseInfo { lease: Rev, client, local }>` (the connections) and

```text
generators: Vec<GenState { key: GenKey, kind: GenKind, outputs: Vec<Route>, played: Option<Hz>,
                           armed, firing: bool }>
GenKind = Live { spec: Option<StimSpec> }   // Some for an ad-hoc generator; a measurement's is in it
        | Run { level: Dbfs }
detecting: bool
limited: u64
```

`outputs` carry their trims. `GenAudit` gains `gen: Option<GenKey>`. Refusals: `output_owned
{ output, owner }`, `loopback_not_claimed`. `WIRE_LOCK`, the Python fixtures and
`docs/protocol.md` change in each wire step. Session `VERSION` bump (V3): `MeasConfig.stimulus` is a
`StimSpec`; the daemon's upgrade step (`upgrade-versioning.md` §3) maps a stored stimulus
mechanically (fields into the signal, outputs into routes at 0 dB). `ui.toml`
`[stimulus."<rig>"]` becomes the ad-hoc generator's `StimSpec`.

## App: the stimulus bar and the measurement list

The bar shows the **focused measurement's generator** and its state (else the selected one's, else
this client's ad-hoc one, as today), and **keeps following focus while generators play**
(operator): focusing another measurement shows its generator, whose Space arms and Enter fires it,
while the first plays on. This replaces the decision *frozen while armed or firing*, which existed
because the bar edited the one generator.

```text
[ARMED] Studer link · Sine 1 kHz · −8.0 dBFS · out 3, out 4 −22, loop   ▶ Fire: Enter   ▶ Pink PA −30 ■ · Room RTA armed −40 ■
```

- The focused generator: today's fields; the outputs list takes a trim per ticked output and greys
  outputs another generator owns, naming it on hover.
- **Other armed or firing generators**: a chip each at the right with its own stop (■); a click on
  the chip focuses that measurement. As the bar narrows (`StimBar::narrowed`, `stim_bar.rs`) the
  chips collapse to *+N* before the focused generator's fields give way. An ad-hoc generator is
  named *ad-hoc generator*. Background rigs' chips stay as today.
- **Measurement list** (operator): a measurement whose generator is firing gets a red row
  background, armed an orange one, from the same state-to-tone mapping the bar's badge and edge use
  (`ac2-scene/src/stim_bar.rs`: armed → `Tone::Warn`, firing → `Tone::Fault`; `Tone` in
  `top_bar.rs`), lifted into one function both call. Tested in scene and UI.
- **Keys:** Space and Enter act on the focused generator; **Esc** stops every generator on the shown
  rig (as it stops the stimulus today); **Shift+Esc** stops every rig's. One generator alone stops
  from its chip or the badge. No new key.
- **Nothing else** (operator: no clutter): a listening measurement shows no extra text.
- Refusals name the output and the measurement owning it. Fullscreen shows none of it.

## CLI

```text
ac2 gen arm M | ac2 gen fire M | ac2 gen stop [M…]   # any measurement's; fire holds the foreground
ac2 gen run M                                        # arm + fire in the foreground (Enter fires, Esc stops)
ac2 gen sine 1k -8dbfs --out 3,4@-22db,5             # this client's ad-hoc generator, as today
ac2 gen list                                         # every generator: outputs, trims, level, state
ac2 meas set M --stim sine:1k --stim-level -8dbfs --stim-out 3,4@-22db,5
```

The ad-hoc `ac2 gen sine/pink/white/periodic-pink` **stays**: bench checks and scripts need a tone
without making a measurement. The trim syntax is parsed in the CLI (`@-22db`, unit required).

## Audio safety

- Nothing sounds without an arm and a fire; a fire a stop overtakes is dropped and reported, never
  started later; start, session load and stream reopen come up with nothing armed or claimed.
- Levels and trims are typed with their unit; no default level (the bar starts at −50 dBFS or the
  max, the CLI takes none).
- One owner per output, per-generator admission in daemon and handle, not-finite check and clamp;
  every change a fade; a vanished client's generators fade in the audio path. Tests and
  `ac2 selftest` never fire on real hardware.
- **Remote rigs:** a generator plays on its own daemon's outputs ("wherever" is any output of any
  rig, through that rig's measurements); two rigs are not sample-aligned.

## Tests

- **`tools/refgen` / `ac2-testkit`:** a trimmed-route set (one sine at three trims, sample-exact).
- **`ac2-audio` (fake backend):** each slot on its own routes with trims, other channels zero; route
  gain clamped to [0, 1]; overlapping route set refused; an output freed only after the owner's
  fade-out; fades independent per slot; **stop** and **gate expiry with a fire pending** play
  nothing; a tripped slot stays silent through a refresh and plays only on a fresh generation; a
  fire not dropped by another slot's stop; a stale generation and a source that never arrives drop
  the fire and report it; a stop with the retired ring full retried; a restart edit at phase 0 with
  a fade; one slot's gate expiring leaves others playing; non-finite samples zeroed; `set_level` /
  `set_source` refuse a level over the handle's RMS ceiling through the `LevelSink`; history equals
  a trimmed loopback channel; `rt_alloc` with 64 slots on 64 outputs.
- **`ac2d` (real daemon, fake backend, loopback path):** two measurements on distinct outputs, from
  two clients; client B stops, edits and refires A's generator (no refusal; the audit log names B);
  A's lease lapsing fades only the generators A last fired, and B's `gen.fire` replays one;
  `output_owned` for an arm and a run; a run playing while another generator keeps playing, and
  stopping that run leaving the other playing; a run playing its stored settings after a bar edit; a
  gate trip during a run aborting it (recorder detached, generator armed); a loopback-referenced run
  without the loopback output refused at arm and fire; an arm with no routes refused; release and
  key revoke fading like a vanish; a tripped slot silent after a refresh and playing on a new fire;
  a deferred arm taken after the fade (re-checked), taken at the bound on a slow device with no cut
  and no step, taken ahead of a later arm, and refused by stop-all, lease end, session load and
  stream close, the control loop answering meanwhile; two arms waiting on one output (the second
  `output_owned`); a session load waiting for fades; a stalled stream past the bound, a new arm on the
  same output, the callback resuming → only the new slot's samples; stream close and stop-all fading
  every slot; an ad-hoc generator disarmed at its lease's end; stop-all and the detecting lease's
  end cutting the burst; a restart edit of a tripped slot not re-firing; a trim edit fading the
  whole slot; arm without an open stream and fire/run while `detecting` refused, an arm cutting the
  burst; a finished run disarmed with claims released; a tripped lease ending an ad-hoc generator
  another lease names; each edit kind while firing (level, restart, route removed, route added owned
  → refused, stimulus removed); delete and session load while firing release claims; trim > 0 or NaN
  refused; run re-claim refused (old kept) and accepted (swapped); `gen.fire` on a run generator
  refused; a lowered ceiling stops the firing and disarms the armed generators above it, aborts a
  run above it, and updates the handle's RMS ceiling; `limited` and its log line; `NoStimulus` with
  a generator off the loopback; **two transfers on one generator** both get reference, edges and
  tone; ch2 reads the −22 dB trim uncorrected; *no reference* with nothing on the loopback; stream
  reopen with nothing armed; session upgrade; with JACK (dummy server), the loopback port always
  connected and others kept until their owner's fade ends.
- **`ac2-scene` / `ac2-ui` / `ac2-e2e`:** bar for the focused generator with others' chips, trims,
  owned outputs, chips to *+N* when narrowed, *ad-hoc generator*; list row tones; focus moved while
  one plays; Esc stopping all on the rig; the Studer generator with two transfers beside a second.

## Plan (one agent per step)

The bin lock (`thdn-off-bin.md` stage 3) is on main first. Each step is green on its own and lands
in order; every wire or session step bumps its version, and every brief carries the loc-check
(files over 1000 lines fail CI). Steps touching the render path (V1a, V1b) dispatch all-OS CI.

| step | scope | files to split first | depends |
|---|---|---|---|
| V1a | `ac2-audio`: first commit splits `output.rs` (776) / `generator.rs` (339); then one slot per output, ownership in the handle, trims, not-finite check, clamp and count, fade-end state; today's single generator through one slot; callers (ac2d `stream.rs`, `detect.rs`, ac2-cli `selftest/mod.rs`) pass the output channel count before open | `output.rs`, `generator.rs` | — |
| V1b | `ac2-audio`: gate per slot with trip latch and one clock read per callback, stale-start safety (generation, epochs, deadline, drop reported), retired-ring stop, `LevelSink`, RMS ceiling in the handle, history from the loopback channel; bench 64 outputs firing; ac2d's `LeasedSource` (`stimulus.rs`) deleted and ac2d adapted in the same step | ac2-core `generator.rs` (952) | V1a |
| V2a | wire: `GenKey`, `Route`, `StimSpec`; state as `generators: Vec<GenState>`, `leases`, `detecting`, `limited`, `gen.stop { which }`; old arm and fire kept; consumers adapted | ac2-proto `ctrl/command.rs` (932), ac2-ui `state/stimulus.rs` (929) | V1b |
| V2b | wire: arm and fire by key, runs without `base`; `meas.update` of the armed or firing `Meas` generator's stimulus applies through today's single-generator settings path (level ramp, restart, route change), so the shown level is the played level from V2b on; interim until V4: arming a second `Meas` key fades the first out before the second can fire, and the first ends disarmed (one generator in the daemon); `Signal::Ess` dropped and the single-generator run arm in ac2d (`loopback_not_claimed`); consumers adapted | — | V2a |
| V3 | `MeasConfig.stimulus` as `StimSpec`, session bump + upgrade step, consumers; `ui.toml` ad-hoc spec | — | V2b |
| V4a | `ac2d`: generators per measurement and per client: keys, acquire without `force`, claims and release, arm/fire/stop per slot, V2b's edit path per slot, gate per firing lease and `take_tripped` drain, admission, ceiling, `limited` log; interim: a run needs every other generator stopped, and until V6 the THD tone only when exactly one sine fires, edges from all | ac2d `control/generator.rs` (612), `control/rig_meas.rs` (944) | V3 |
| V4b | `ac2d`: whole-slot fade for trim and route-set edits, claim release after the fade, deferred arm, session load waiting for fades, JACK port union | `control/remote.rs` (957), `control/working.rs` (886), `control/files.rs` (853) | V4a |
| #29 | output enable ([output-patching.md](output-patching.md)): every output enabled or disabled, only enabled ones linked on JACK, the generator never links; replaces V4b's JACK port union; lands with V4a+V4b, before V5 | `stream/outputs.rs`, `ac2-audio/src/patch.rs` | V4b |
| V5 | `ac2d`: runs as run generators: stored settings snapshotted, re-claim rules, gate-trip abort, disarm on finish, others keep playing (lifts V4a's run rule) | — | V4b |
| V6 | `ac2d`: loopback owner as feeding generator, edges per transfer, nominal tone per spectrum (lifts V4a's tone rule) | — | V4b |
| V7 | CLI: `gen arm/fire/stop/run/list` by measurement, trims (until the trim flags exist, `ac2 meas update --stim` replaces the whole spec, so its trims reset to 0 dB); user guide | — | V5, V6 |
| V8 | `ac2-scene`: focused generator, chips (*+N* when narrowed), trims, owned outputs, list row tones from one mapping | ac2-scene `meas_list/tests.rs` (925), `stim_bar.rs` (784) | V4b |
| V9 | `ac2-ui`: bar follows focus while playing, row colours, Esc / chips; e2e; leftover single-generator paths removed | — | V7, V8 |
| V10 | Dynamics *Link* (two lanes, `DynamicsConfig.held`, held claims and admission; ac2-audio test of the lanes) | — | V9 |
| V11 | Tones and multitone (below; its own design pass first) | — | V9 |

## Later: tones and multitone

Lower priority than limiter testing (operator), after the core steps. A `tones { tones: Vec<Tone {
freq, level }>, on_bin }` signal, one generator, on one or more outputs:

- **Two-tone** for limiter gain ripple (sidebands around a high tone) and IMD: SMPTE / DIN (60 Hz +
  7 kHz, 4:1), CCIF (19 + 20 kHz, 1:1). THD / THD+N does not apply to a tones signal.
- **Dense multitone** for frequency response and distortion in one shot: tones on chosen FFT bins
  with crest-reducing phases, responses read on the tone bins and distortion on the empty ones.
- **Level rule:** admission counts the amplitude sum `Σa_i`, not the power sum: tones a bin apart
  beat slowly, their envelope reaching `Σa_i` for hundreds of ms (+3 dB for two equal tones, +9 dB
  for eight). Same-bin components are refused; dense multitone gets a crest rule in its pass.

No open questions remain: every choice above marked (operator) is the operator's decision.
