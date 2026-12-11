# Output patching: the operator connects outputs, the generator never does

Which of the stream's outputs reach the device is the operator's choice, made per output, kept with
the stream, and shown wherever outputs are listed. Playing, arming or a route change never makes a
connection. That includes the loopback output. Issue 29 is the reason: on ketunkolo an output the
operator had unpatched to keep it silent was patched again the moment `gen pink --out 5` fired, and
−30 dBFS pink reached the master rack. The level guard bounds the level, not where the signal goes.

## What patches today

Only JACK has a graph. Core Audio, ASIO, replay and the fake backend write straight into device
channels, so `graph_patch()` is `None` for them (the fake backend has one only after
`patch_graph()`, for tests). On JACK, ac2d's `connect_outputs` (`crates/ac2d/src/stream.rs`) takes
the union of every slot's routes, the outputs still fading and the configured loopback output, and
hands it to `JackPatch::connect_only` (`crates/ac2-audio/src/jack_host.rs`). That links `ac2:out_k`
to the k-th physical playback port and removes only the links it made itself. So at rest only the
loopback output is linked, and every other output is linked from its first fire on. After a
reopen, outputs nothing routes to stay unlinked.

Today's rigs:
- pupu: `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7`, resumed from `rig.json` at a
  start. Out 2 drives the Genelec; outs 3/4 drive the Studer VCAs (`studer-std.sh`); out 5 is the
  loopback.
- ketunkolo: `--in 1-8 --outputs 2`, no loopback since 2026-12-11. Its daemon is started by hand.
- CM4 and Pi 4: `--outputs 0` (capture only). Nothing to patch.

## The patch set

A **patch** is one link from output k of the stream to the physical playback port of the same
number, made by ac2. The **patch set** is the list of outputs the operator wants patched. It is
part of the stream's configuration:

```rust
pub struct StreamConfig {
    // ...
    /// Outputs linked to the physical playback port of the same number (zero-based, sorted,
    /// each below `output_channels`). Must be empty on a backend with no graph, where every
    /// output is a device channel already.
    pub patch: Vec<u16>,
}
```

Keeping it in `StreamConfig` puts it wherever a stream is stored, with no new store:
- **Stream open args**: `stream.open`, `session open` and the app's stream dialog carry it.
- **rig.json**: `resume_stream` is a `StreamConfig`, so a restart, a power cut or a resume
  reopens with the same patch set and no person has to do anything. This is what the CM4 needs:
  it reopens on its own. The capture-only monitor stream always has an empty set.
- **Reopens inside one daemon run** (driver reset, JACK server back at another rate, link offset,
  session load with other remote inputs) go through `as_opened()`, which carries the set: the
  fresh ports get the same patches.
- **Session**: the session does not hold the stream, so its format does not change.

Per device: the set belongs to the stream's output device. A stream opened on another device
starts from what its open names. Nothing is carried over between devices, because port k of one
device is another speaker than port k of the next.

A patch changed while the stream runs (`stream.patch`, below) updates the running stream's config,
and so the stored resume stream too. It is written the same way as any other resume change: before
the reply, retried on failure, and shown in the state while the file still holds the old one.

Ports are matched by number, as today. JACK's playback port order can move (pupu's ADAT block):
the state shows the real port name of every link, so a moved port is visible before anything
plays.

## Links ac2 did not make

Every link from an `ac2:out_k` port is shown, but ac2 only ever removes links it made:
- A link to any other port (a spare input, another client, a playback port someone linked with
  JACK tools) is a **found** link. It is listed with its port and never removed.
- `stream.patch` on an output that already has a found link to its own-number playback port takes
  the output into the set as *found* (ac2 did not make the link). A later unpatch of it is refused
  (`LinkNotOurs { output, port }`), so the operator learns that it still sounds and who has to
  remove it.
- If something outside ac2 removes a link ac2 made, while ac2's port still exists, that is the
  operator's word: the output leaves the patch set, the change is logged, and the resume store
  is updated. ac2 never puts the link back. A port that goes away with its stream (a reopen, a
  JACK server restart) changes nothing: the set stays as it is and is applied to the new ports.
- At a reopen inside one run, found links on the old ports are made again on the new ones, still
  marked found. The spare inputs already work this way (`link_spares`), because the operator's
  routing would otherwise be lost through ac2's own reopen (question 5).

The backend reports graph changes from JACK's port-connect notification. That runs on JACK's
notification thread, never the process callback. It sets a flag; the control loop then reads the
links again and updates the state.

## Generators on an unpatched output

**Choice: refuse, with a typed detail.** On a backend with a graph, `gen.arm`, `gen.fire`,
`gen.settings`, `meas.update` of an armed stimulus, `sweep.run` and `dynamics.run` are refused if
any output they play on has no link at all: neither a patch nor a found link.

```rust
/// `refused`: `output` has no link from the stream, so a stimulus there reaches nothing and
/// what is measured against it would be read from silence.
OutputUnpatched { output: u16 },
```

The app shows the detail by the output's name ("Genelec is not patched"); the CLI shows its number
and label. Only an output with a link counts. A found link counts too: ketunkolo's digital-only
check (out 5 linked only to a spare input) arms and plays, and is never patched to the DA.

If a link goes away while a generator plays, the generator is not stopped, because nothing is
louder for it. The state shows the output as not patched, and the generator's output chip shows it.

Changing a patch on an output that an armed, firing or fading generator holds is refused, naming
the owner as `OutputOwned { output, owner }`. Making or removing a JACK link cuts the signal with
no fade, which decision 6b rules out. Esc (stop all) is the fast way to silence.

## The loopback output

The loopback output is not patched unless it is in the set. Its rules are the same as for any
output:
- A run whose reference is the loopback plays on the loopback output (`LoopbackNotClaimed`
  already makes sure of that), so if that output is not linked the arm is refused with
  `OutputUnpatched`. No separate refusal is needed.
- A stream may open with a loopback whose output is not linked; a digital loopback can come
  through a found link. While it is not linked, `stream status` and the Audio I/O rows say
  "loopback output not patched: no reference". This is a warning, not a refusal.
- Detection (`detect.rs`) opens its own stream and has never linked its outputs on JACK, so there
  it hears only through links someone else made. This design does not change that (question 7).

## Wire

One `PROTO_VERSION` bump (on top of whatever gen-v4b leaves), with `WIRE_LOCK`, samples and Python
fixtures updated.

- `StreamConfig.patch: Vec<u16>`, a required field. An output not below `output_channels`, or a
  non-empty set on a backend with no graph, is refused: `invalid`, or `PatchNotOffered { backend }`.
- Command `stream.patch { outputs: Vec<OutputPatch> }` with `OutputPatch { output: u16, patched:
  bool }`: rows to change, others left as they are, applied in place with no reopen. Refusals:
  `OutputOwned`, `LinkNotOurs`, `PatchNotOffered`, `invalid` for an output not in the stream,
  `refused` with no stream open.
- State, on the open stream: `outputs: Option<Vec<OutputLinks>>`, which is `None` on a backend
  with no graph, where each output is a device channel:

```rust
pub struct OutputLinks {
    pub output: u16,
    /// In the patch set, and how the link to the own-number playback port came about.
    pub patch: Patch,
    /// Every other link from this output (a spare input, another client); never ac2's.
    pub found: Vec<String>,
}
pub enum Patch {
    Unpatched,
    /// Linked by ac2 to `port`; ac2 removes it on unpatch.
    Made { port: String },
    /// In the set; the link was already there, made outside ac2, and ac2 never removes it.
    Found { port: String },
    /// In the set, but the device has no playback port of this number (yet).
    NoPort,
    /// In the set, but the link failed; tried again at the next reopen or patch command.
    Failed { reason: String },
}
```

## CLI

- `ac2 stream open … --patch 2,5` (also `session open`). `--patch none` names an empty set. On
  JACK with `--outputs` above 0, `--patch` is required (question 3), so an old open line fails
  loudly instead of opening with every output unpatched. On other backends only `none` is
  accepted.
- `ac2 stream patch 3,4 on` / `ac2 stream patch 5 off`: outputs by number or label.
- `ac2 stream status`: one line per output, by label then number, e.g.
  `out 5 loopback   patched → system:playback_5`,
  `out 2 Genelec    not patched; found → ac2:spare_1`,
  `out 3 VCA 1      patched (found, not ac2's) → system:playback_3`.
  On a backend with no graph: `outputs: device channels (no patching on coreaudio)`.

## App

Nothing goes on the top bar. Outputs are shown by name:
- The output rows in Settings › Audio I/O (where output labels are set) get a **patched** toggle,
  the port it links to, and any found links in dim text. The toggle is greyed out while a
  generator holds the output, and its hover says who. On a backend with no graph the column says
  "device channel". No new key; if one is added later, it ships with its keytip.
- The stimulus bar's output chips mark an unpatched output with a dim "not patched", so the
  reason is in view before Arm is pressed. The refusal names the output the same way.
- The stream dialog gets the same toggle per output row, and starts from the current or stored
  stream's set.

## Upgrade, restart and day one

`rig.json` goes from 19 to 20, one step back as usual (`rig/upgrade.rs`, `v19_to_20`). The
original is kept as `rig.json.v19`, and the file is replaced atomically only after that, so a power
cut during the step leaves v19 to be read again at the next start:
- `resume_stream.patch` = **every output of the stored stream** (0 … `output_channels`−1).
- `monitor_stream.patch` = empty.

Why every output (question 1): today any output a generator fires on is patched at that moment, and
the loopback is patched always. With every output patched at rest, every fire sounds exactly where
it sounds today. Outputs nothing plays carry digital zero, which is as silent as being unlinked.
The difference from today is that a patch is now visible, and the operator removes it with
`stream patch … off` or the toggle. A fire never brings it back.

Day one, per host:
- **pupu**: resumes with outs 1–6 patched: loopback out 5, Genelec on 2, Studer VCAs on 3/4 as
  the script plays them. The open lines in `docs/rigs/pupu.md` (step 5, the ketunkolo line) gain
  `--patch 1-6`, and `studer-std.sh`'s `OPEN` gains `--patch 3-5` (that script is outside the
  repo; tell its owner).
- **ketunkolo**: hand-started, so its open line gains `--patch 1,2` if the operator wants today's
  behaviour, or `--patch none`. Its stale `--loopback-out 1` is gone already.
- **CM4 / Pi 4**: `--outputs 0`, so the set is empty and the upgrade writes `patch: []`. Nothing
  changes, and the nightly power cut resumes as before.
- **Non-JACK hosts** (macOS, Windows): the set is always empty and the state is `None`. Arm and
  fire are never refused for patching, because a device channel always reaches the device.

`generator-voices.md`'s *JACK ports* paragraph is replaced in the same step by a pointer here.
`connect_outputs`, `RunningStream::connected` and the fading outputs' part in linking are deleted.
`GraphPatch::connect_only` becomes `set(output, patched)`, `links()` (per output: own patch made or
found, other links) and a graph-changed flag.

## Tests

- `ac2-audio` (fake `patch_graph`, and a `jackd -d dummy` integration test where the suite runs
  JACK): set and clear; a found link is kept on unpatch (`LinkNotOurs`); a link to another client
  is listed and never touched; removing ac2's link from outside raises the flag and the output
  leaves the set; a missing playback port is `NoPort`.
- `ac2d` (real daemon, fake backend with a graph):
  - Issue 29 regression: firing on an output linked only to a spare makes no playback link.
  - Arm, fire, run and stimulus edit on an unlinked output are refused with `OutputUnpatched`.
  - A loopback run with its output unlinked is refused.
  - `stream.patch` on a held output is refused with `OutputOwned`.
  - Reopen and resume reapply the set, and found links are carried over a reopen.
  - A patch change reaches the resume store, and a write that fails is retried and shown.
  - Non-graph backend: a non-empty set is refused with `PatchNotOffered`, and the state is `None`.
- `rig.json` 19 → 20: resume set = every output, monitor set empty, `.v19` kept, a cut at each
  write point reads back the same, a v20 file round-trips.
- `ac2-proto`: `WIRE_LOCK`, samples for `stream.patch`, `OutputLinks`, the three details; Python
  fixtures.
- CLI against the real daemon: `--patch` parsing and its requirement on JACK, `stream patch` by
  number and by label, the status lines.
- `ac2-scene`: the Audio I/O row text (patched → port, not patched, found, device channel), the
  greyed-out toggle's hover, and the bar chip's "not patched". e2e: toggle from the app, arm
  refused by name.

## Plan

Two steps, both before gen-v4a/v4b reach main, and deployed together:

| step | scope |
|---|---|
| P1 | `ac2-audio` patch API and graph notification; `ac2d` patch set, refusals, resume, `rig.json` 20 with upgrade; wire bump; CLI; consumers compile (app shows refusals only); rig docs' open lines; the *JACK ports* paragraph in `generator-voices.md` |
| P2 | `ac2-scene` / `ac2-ui`: Audio I/O toggle and links, stream dialog toggle, bar chip mark; e2e |

P1 alone fixes the safety problem and shows the state in the CLI. P2 makes it visible where the
operator works. Splitting keeps each step one agent's worth. Loc-check is in both briefs; P1
dispatches all-OS CI (backend code).

## Questions for the owner

1. **What patch set does the upgrade give a stored resume stream?** (a) loopback output only;
   (b) every output of the stream; (c) the loopback plus the outputs that stored measurements and
   rig meters play on. *Recommend (b)*: every fire sounds where it does today, nothing new sounds
   at rest (unplayed outputs carry zeros), and every patch is visible and removable. (a) silences
   pupu's Genelec and the Studer outputs until someone patches them; (c) misses ad-hoc CLI
   generators.
2. **A generator on an output with no link?** (a) refuse with `OutputUnpatched`; (b) allow and warn
   visibly. *Recommend (a)*: a measurement of silence reads like a result. A found link counts as a
   link, so digital-only checks still work.
3. **`stream open` on JACK with outputs and no `--patch`?** (a) required (`--patch none` allowed);
   (b) defaults to none; (c) defaults to all. *Recommend (a)*: old scripts fail at the open with a
   clear message, instead of opening unpatched (b), or patching what nobody named (c).
4. **ac2's link removed outside ac2?** (a) the output leaves the set; (b) stays in the set as
   "link removed" and is made again at the next reopen; (c) made again at once. *Recommend (a)*:
   ac2 never undoes what an operator did with other tools; (b) and (c) are issue 29 again.
5. **Found links at a reopen inside one run?** (a) made again on the new ports, still marked found,
   like spare inputs; (b) left to end, and logged. *Recommend (a)*: ac2's own reopen should not
   lose the operator's routing. It recreates exactly what was there and never adds a link.
6. **Patch target by number or by port name?** (a) same number as today, with the real port shown;
   (b) store the playback port's name. *Recommend (a)*: one rule, which survives a JACK restart.
   Any other routing is a found link made with JACK tools.
7. **Detection burst on JACK** (its own stream, never linked today)? (a) leave it, documented;
   (b) the detect command gains its own `patch` for the burst; (c) detection refused on JACK while
   its output has no link. *Recommend (a)* now, and (b) as a later step if detection on JACK is
   wanted: today it is safe because nothing is linked.
8. **Unpatching a found patch?** (a) refuse with `LinkNotOurs`; (b) remove it anyway. *Recommend
   (a)*: ac2 never removes a link it did not make, and the refusal says the output still sounds.
