# Upgrades and versioning

Status: decided by the operator, not built. Each item ends with the question, the
recommendation and the decision; *Order* at the end is the order to build in. File references are to `main` at the commit this note was written on.

## Problem

Almost every file the daemon or app keeps has a version, and a mismatch never deletes
anything. Upgrades are still fragile for two reasons:

1. **Coupling.** A few numbers cover far more than they describe. The rig meters' log
   directory uses the session format, so a change to a measurement field restarts a
   standalone meter's log. One `PROTO_VERSION`, matched exactly, covers app ↔ daemon and
   rig ↔ rig alike.
2. **Old data is set aside, not converted.** The daemon renames the old file and starts
   without it. Getting the data back is a manual step per host: an external Python converter
   before the start, `ac2 session salvage` after it. Some data comes back only in part.

At the last protocol deploy (107 → 110), on each host the operator stopped the daemon, ran
`tools/proto-next/convert.py` on `rig.json` and the recording sidecars, installed the new
build and started it. The new daemon set the format-50 autosave aside as `autosave.v50`.
The 34 measurements and 227 traces came back only through `ac2 session salvage`, run from
another host once the stream had been reopened by hand. SPL 2's per-second history was not
restored. `rig-logs` was set aside as `rig-logs.v50` on pupu, so the rig meter's Leq windows
started again (`docs/rigs/pupu.md:626`).

## Inventory

How often each version changed: `git log -G'<const line>' -- <file>`, counting commits that
changed the line. The repository has about nine weeks of history. Where a file moved, the
count only covers its current path (`rig/file.rs`, `spl_log.rs`, `band_log.rs`).

| file on disk | writer | version (file:line) | changes total / last 30 days | other version → | operator loses / must do |
|---|---|---|---|---|---|
| wire (all sockets) | daemon, CLI, app | `PROTO_VERSION` 110, `ac2-proto/src/lib.rs:26`; exact match at `ctrl/mod.rs:110`, `ctrl/reply.rs:191`, `frame/wire.rs:446,464`, `frame/audio.rs:124` | 110 / 31 | refused (`version_mismatch`) | every host and client upgraded in one visit; rigs refuse each other |
| autosave `session.json` (also saved sessions, `.ac2session`) | ac2d | `ac2-traces/src/session.rs:63` (53), exact match `:585` | 53 / 13 | whole folder renamed `autosave.v<N>` (`ac2d/src/autosave.rs:395-398`); logged only (`:444`), no damage entry | every measurement, trace, walk, plan; brought back by `ac2 session salvage`, in part |
| `rig-logs/session.json` (rig meters' log manifest) | ac2d | the **session** format, through `autosave::restore` (`autosave/rig_logs.rs:50`) | as the session | whole folder renamed `rig-logs.v<N>` | the meters' logs and Leq windows start again; old CSV stays on disk |
| SPL log CSV | ac2d | `ac2-proto/src/spl_log.rs:40` (4) | 2 here (since the move) | file moved to `<dir>.old-version-files/` (`autosave.rs:306-336`) | that meter starts a new log |
| band log CSV | ac2d | `ac2-traces/src/band_log.rs:41` (3) | 2 here | as SPL log | meter starts without band history |
| log mark `.mark` | ac2d | `ac2-traces/src/log_mark.rs:21` (1), check `:124` | 1 | read as unreadable, no mark | gap after a cut is unknown |
| `rig.json` | ac2d | `ac2d/src/rig/file.rs:28` (16) | 15 here / 8 | renamed `rig.json.v<N>`, nothing read (`rig/mod.rs::RigStore::other_version`); logged only | max level back to −50 dBFS (R5), output labels, **rig meters**, monitor at start, cues and peers all gone until converted (`convert.py --rig`) |
| `calibrations.json` | ac2d | `ac2d/src/calstore.rs:31` (5), check `:208-231` | 5 | renamed `.v<N>`, empty writable store | every calibration and mic curve: calibrate again |
| `network.json` | ac2d | `ac2d/src/network_store.rs:22` (2) | 2 | set aside as damaged, network **off** (`:7-9`) | a headless rig is unreachable until someone on the rig turns it on |
| recording sidecar `*.ac2rec.json` | ac2d | `ac2-traces/src/raw/mod.rs:31` (7), check `:437-442` | 7 | skipped by `rec.list` (`:482`), `rec.replay` refused naming the version; sidecar and WAV left as they are (recovery lists through the same check) | recording invisible until converted (`convert.py --recordings`, 4, 5 or 6 -> 7, original kept as `.pre116`) |
| plan files `plans/*.json` | ac2d | `ac2d/src/control/walks.rs:714` (1) | 1 | left in place, reported as damage (`:716-719`) | plan missing from the library |
| `working.json` | ac2d | none; `deny_unknown_fields` (`control/working.rs:44`) | — | set aside with its autosave | origin / unsaved flag |
| RTC vouch | ac2d | `ac2d/src/hostclock/vouch.rs:31` (1) | 1 | ignored (valid for one boot only) | nothing |
| `server.key`, `authorized_clients` | ac2d | none; line grammar (`ac2d/src/keys.rs:1-8`) | — | bad lines dropped; a list without roles set aside whole | clients re-admitted by hand |
| `ui.toml` | app | none; top-level unknown keys warned (`ac2-ui/src/prefs/file.rs:595-599`), nested `deny_unknown_fields` (`prefs/layout.rs:67,113,171,179`) | — | parse failure: whole file set aside `ui.toml.damaged-<time>`, defaults (`prefs/file.rs:786-819`) | app prefs, per-rig stimulus settings, screen |
| mDNS TXT | ac2d | `ac2-discovery/src/lib.rs:35` (`"2"`); the app hides rigs whose advert `proto` differs (`ac2-ui/src/connect.rs:66,98`) | — | rig not listed | — |

Two version changes churn: PROTO (about 3.5 a week overall, 31 in the last 30 days) and the
session format (13 in the last 30 days). `rig.json` follows at 8. The log, mark, sidecar,
calibration and network formats are stable.

The churn has one cause. The session manifest and `rig.json` embed wire types:
`SavedMeasurement` holds `MeasConfig` and `PaneLayout` (`session.rs:74-101`) and `RigMeter`
holds them as well (`rig/mod.rs:39-48`). A wire change to either type therefore bumps PROTO,
the session format and `rig.json` together, and through the session format also `rig-logs`.

A version set-aside also does not reach the app's damage notice. `autosave::restore`
returns no damage for `SessionError::Version` (`autosave.rs:395-398`), and `RigStore::open`
and the calibration store only log a warning. The operator learns about it from the journal.

## Standing rules this note must respect

- CLAUDE.md *Rules*: no compatibility shims; pre-1.0, any wire change bumps
  `PROTO_VERSION`, with no compatibility.
- `docs/design/protocol-next.md:999`: the converter is outside the daemon, and "no reader of
  old shapes enters the daemon".
- The operator's standing positions: before release, no reader chains for old formats (hosts
  run latest); at release, every on-disk format converts automatically and seamlessly.
- The standalone meter runs for years through nightly power cuts with no intervention and
  never shows a stuck value. The daemon never deletes a log file; it sets files aside.
- No compatibility with `ac`. Serde enums, no stringly-typed modes. No feature removed.

Proposals 1, 2 and 5 fit these rules. Proposals 3 and 4 do not: they need **one rule change**,
stated in §3. The operator accepted it; until §3 or §4 is built the rules above stand as written.

## 1. The rig logs get their own version

**Today.** `rig-logs/` is a session directory, and its manifest is a full `Session`
(`control/rig_meas.rs:538-547`). It is read by `autosave::restore`
(`autosave/rig_logs.rs:50`), so any session bump sets the whole directory aside. Each
meter's log then starts anew. The start logs this at info level only
(`rig_meas.rs:492-497`).

On read, only the manifest's `spl_logs` are used. The meters come from `rig.json`
(`rig_meas.rs:405, 416-441, 465`), so the `measurements` written at `:541` are never read
back. The manifest therefore depends on `MeasConfig` and `PaneLayout` without needing either.

None of the last 12 session bumps touched a log row. Log rows have their own versions
(`spl_log.rs:40`, `band_log.rs:41`).

**Proposed.** The directory gets its own manifest under a new name, `rig-logs/logs.json`:

```
{ "format": "ac2-rig-logs", "version": 1,
  "logs": [ { "meas": 3, "file": "spl/…-3.csv", "bands": "spl/…-3.bands.csv" | null } ] }
```

That is `SavedSplLogFile` (`session.rs:133-140`) and nothing else. The `.mark` file stays
implied by `log_mark::rel_of(file)`. The meters, their settings and their layouts stay in
`rig.json`. Its version changes only when the manifest's own shape changes: a new per-meter
file kind (say, a third log beside SPL and bands), a different naming scheme for log files,
or a change to what identifies a meter (`MeasId`). A change to the log rows changes the SPL
or band log version, which costs that one file (`autosave.rs:306-336`), never the directory.

**Costs and risks.** Small. The write thread (`autosave::Writer`, `Job::Save`) writes a
`Session` today and needs a variant that writes this manifest. The sweep that removes
unnamed files (`set_aside_not_carried`, `autosave.rs:256-269`) must use the new list. The
rig meters' ids still come from `rig.json`, so a `rig.json` set aside without conversion
still orphans the logs (see §4).

**Code.** `ac2-traces`: a `rig_logs` module (manifest type, `read`, `write`, `VERSION`),
reusing the lenient per-file log reading in `session.rs` (`load_inner`, `keep`). `ac2d`:
`RigLogs::read` / `changed` (`autosave/rig_logs.rs`), `rig_logs_manifest` and
`load_rig_meas` (`control/rig_meas.rs:401-555`), and the `Fingerprint` passed with it.
Tests: the existing `crates/ac2d/tests/it/rig_logs.rs` and `power_cut.rs` cases, plus one
where a session bump leaves the rig logs continuing.

**Migration.** The first build with the new manifest finds `rig-logs/session.json` in the
current session format. There are two clean ways:
(a) Ship it in a build that keeps session format 53. That build still reads the old
manifest with today's code and writes `logs.json`. The next build drops the old read. This
needs a deploy before PROTO 111.
(b) Ship it with 111. The new build reads only the `spl_logs` array of an old
`session.json` in `rig-logs/` (three keys whose shape has not changed since the logs got
versions), writes `logs.json`, and sets the old manifest aside. This is a one-time reader of
an old shape, so it falls under the rule question of §3, at its smallest.

**Decision.** Should the rig meters' log directory get a manifest of its own (`ac2-rig-logs`
v1, log index only)? Ship via (a) or (b)?
**Recommendation: yes.** Use (b) with 111 unless a deploy before 111 happens anyway, in
which case use (a).
**Decided: yes, by neither (a) nor (b).** Keeping a rig meter's log across this one change is
not worth a reader or a deploy: 111 goes out as it is, the manifest is built after it with no
reader of the old shape, and the old `rig-logs` is set aside once at the first start of that
build.
**Built.** `rig-logs/logs.json` (`ac2-traces::rig_logs`, previous `logs.prev.json`) names each
rig meter's log files and nothing else; the meters' names and inputs come from `rig.json`. A
folder with `session.json` and no `logs.json` is set aside whole as `rig-logs.session-v<N>`
(`<N>` its session format), one `rig.damaged_files` entry (kind `rig_logs`, cause
`other_version`, found 0, reads 1); held (`autosave.rig_logs_held`) when it cannot be moved.
`convert.py --logs` is retired with it.

## 2. The session format in parts

**Today.** One `VERSION` covers the whole manifest (`session.rs:144-165`). Any mismatch sets
all of it aside. The last 12 bumps by what they changed:

| to | commit | change | part touched |
|---|---|---|---|
| 53 | 988fc9f1 | polarity, coherence mask, phase reference; pane `freq_hz` | measurement + layout |
| 52 | 0a38e54e | pane min/max and harmonics switches | layout |
| 51 | 54b400ab | `MeasConfig.stimulus` | measurement |
| 50 | cd897146 | one name for each thing on the wire | all |
| 49 | d3755555 | transfer resolution in bins | measurement |
| 48 | 9a92f8e5 | transfer grid to 256 kHz, LF window | measurement + traces |
| 47 | 520b910c | Dynamics pane layout | layout |
| 46 | 24b4c663 | dynamics traces | traces |
| 45 | 29a8a359 | P is Peaks (display) | layout |
| 44 | 85507b49 | harmonics plate place | layout |
| 43 | 5ced8c7c | remote inputs | new section + measurement |
| 42 | 0886b19a | 3D spectrograph view | layout |

Six of the 12 touched the layout, five a measurement's config or fields, two the traces, and
one everything. None touched the SPL log index.

**Proposed.** Keep **one manifest file**, with sections versioned on their own, as `rig.json`
already does (`ac2d/src/rig/file.rs:1-12`): `measurements` (config and per-measurement
fields), `layouts` (moved out of `SavedMeasurement` into a map from `MeasId` to `PaneLayout`),
`traces`, `spl_logs`, `walks` + `plans`, and `remote_inputs`, each with `{ "version": n,
"items": [...] }`. A section of another version costs only that section. Items that refer to
it are then dropped one by one by the existing `control/load_check.rs:241-269` salvage,
never the whole autosave. With sections, the bumps above would have cost: layouts only (6 of
12), measurements and what hangs off them (5), traces only (2).

**Where it is awkward.**
- *References.* Layouts name measurements, traces and walks. Traces are owned by
  measurements (`TraceOwner`), and logs belong to measurements. Measurements are the root: if
  their section is lost, nearly everything else is orphaned. A split helps for layout and
  trace changes, not measurement ones (5 of 12).
- *Atomic write.* Several files would lose the single rename that makes a save consistent
  (`save_into`, `session.rs:392`; `ac2_paths::write_atomic`, `ac2-paths/src/lib.rs:202`), and
  a power cut between files leaves a mix of versions. One file with sections keeps the
  single rename. That is why this note proposes sections, not files.
- *Wire coupling remains.* `MeasConfig` and `PaneLayout` are wire types, so a section bump
  is still a PROTO bump.
- *No lock.* Nothing enforces an on-disk version bump the way `WIRE_LOCK` does for the wire
  (I found no such test under `crates/` or `fixtures/`). Per-section versions need one: a
  sample manifest per section, hashed, beside its version.

**Code.** `ac2-traces/src/session.rs` (`Manifest`, `read_manifest_named`, `load_inner`,
`save_into`), `SavedMeasurement.layout` moved, `ac2d` load and save paths (`control/files.rs`,
`autosave.rs`), the CLI salvage reader, and a new format lock test in `ac2-traces`.

**Migration.** One last whole-format bump (54 → sections), set aside as today, or read once
under §3.

**Decision.** Should the session manifest be split into independently versioned sections in
one file?
**Recommendation: yes, but after §3 is decided and together with it.** Without §3, sections
turn "lose everything" into "lose the layouts", which is a real gain for the most frequent
change. With §3, they make each in-daemon reader smaller (one section per bump). On its own,
before §3, it is a large change that still loses data at every layout bump.
**Decided: yes, after §3.**

## 3. The daemon reads the previous session version at start

**Today.** A session of another version is set aside, and the operator runs `ac2 session
salvage <dir>` once the stream is open (`docs/rigs/pupu.md:89-103`). The reader is the CLI's
(`crates/ac2-cli/src/cmd/salvage/read.rs`, 975 lines, near CI's 1000-line limit; the restore
is in `cmd/salvage.rs`, 652 lines). It is a lenient JSON overlay onto current types with
per-version fixups (`panes_of_format_51`, `cue_messages_as_actions`, `transfer_resolution`;
`read.rs:536-613`). It rebuilds the session with client commands, so the daemon checks each
one (`read.rs:1-7`).

What salvage does not bring back today:
- **Per-second Leq history** of session SPL meters (`salvage.rs:234-249`). The meters' Leq
  windows start again.
- **Delay arrival**: the applied delay is set again, so nudges count from 0
  (`salvage.rs:373-376`).
- **Display offset, polarity, coherence mask, phase reference, EQ sets and `next_run`.**
  `OldMeas` has no field for them (`read.rs:39-55, 203-212`), so they are dropped even when
  the old measurement reads whole. Math traces predicting after EQ are skipped
  (`salvage.rs:556-558`). The 110 deploy did not notice, because format 50 had none of these
  except offset and EQ.
- **Walks, plans and remote inputs**: `read` reads `measurements`, `traces` and `spl_logs`
  only (`read.rs:94-155`).
- **Mic curve applied after capture** (`pupu.md:101-102`).
- Running it twice adds copies (`pupu.md:102-103`).

A second, daemon-side `file.salvage` imports trace files and current-version SPL logs as
stopped meters (`ac2d/src/control/files.rs:375-397`). It does not restore measurements.

**Proposed.** At start (and on `session.load`), a manifest of the previous version is
upgraded in the daemon: an `upgrade` step turns the old JSON into the current `Manifest`,
then goes through `load_lenient` and the item-by-item `load_check::salvage` like any
current file. The original is kept beside it as `session.json.v<N>` (copied, not renamed).
Anything older is set aside as today. Because the step works on the manifest and leaves the
log and trace files in place, the things salvage loses come along unchanged: Leq history
(the logs have their own version), the delay arrival (`SavedDelay` read directly), offsets,
EQ sets, walks, plans and remote inputs. It runs without an open stream: measurements that
were running start when their inputs are captured, as after any restart.

**The rule change.** Pre-release, the daemon would carry readers of old shapes. Proposed
form: *the daemon upgrades in place from the version the hosts last ran, nothing older; the
readers are deleted at the next all-host deploy*. Note that the reader must cover the
**last deployed** version, not N−1 per bump. The 110 deploy jumped session 50 → 53 and
`rig.json` 13 → 16 (`pupu.md:553-562`), because deploys skip versions: 13 session bumps and
31 PROTO bumps in 30 days against a handful of deploys. Plain N−1 would not have saved the
deploy that prompted this note. Either the readers chain from the deployed floor (as
`convert.py` already does for `rig.json`, 11 → 16, `tools/proto-next/convert.py:234-250`),
or every format bump is deployed before the next one.

*Against:* every bump ships a tested reader, with a fixture of the old file. The code near
bumps grows (the calibration store had such a reader, `19a8a352`, removed in `9eb1dfb5` at
about 130 lines). There is a second path to keep correct. It is a step back from "hosts run
latest".
*For:* no manual step and no ordering. The standalone meter survives upgrades unattended,
which its requirement demands. The release requirement (seamless conversion of every format)
gets exercised on real hosts from now on instead of being built at the end. The Python
converter, which is a reader chain already, only outside the tests that cover the daemon,
goes away.

**Code.** Move the version-specific JSON fixups out of `ac2-cli` into `ac2-traces` (a
`session::upgrade` module: old `serde_json::Value` → `Manifest`). `ac2-traces` already
depends on everything the reader uses (`ac2-proto` types, `serde_json`), and `ac2d` links
`ac2-traces`, so no crate-map change is needed. Call it from `session::read_manifest_named`
(`session.rs:558-592`) on `found == floor..VERSION`, and from `autosave::restore`
(`autosave.rs:393-398`) with the copy-aside. The CLI salvage keeps its command-based
restore for files older than the floor and for foreign folders, calling the same upgrade
module. That also takes `read.rs` back under the line limit. Tests: one fixture folder per
supported old version, loaded by a real daemon (the pattern already in
`salvage_rig::formats_50_to_52_come_back_whole`, `pupu.md:571-576`).

**Decision.** Accept the rule change "the daemon upgrades in place from the last deployed
version; readers deleted at the next all-host deploy", for the session format?
**Recommendation: yes, decided together with §4.** Fix the salvage gaps listed above either
way. Salvage is the fallback for anything older, and it currently drops EQ sets and offsets
silently.
**Decided: yes.** The rule becomes: the daemon upgrades in place from the version the hosts
last ran, nothing older; the readers are deleted at the next all-host deploy.

**Built** as *Proposed* and *Code* say, with these differences and details:
- The floor is `ac2_traces::session::FLOOR` beside `VERSION`, today both 54: there is no
  step yet, only the seam. `session::upgrade::STEPS` is a `Steps` of one `Step { from,
  apply: fn(&mut Map<String, Value>) -> Result<(), String> }` per version in
  `FLOOR..VERSION`; `Steps::new` checks that in a `static`, so a bump without a step, or a
  floor raised without dropping the steps below it, does not compile (raising `VERSION` and
  `FLOOR` together without a step is caught by nothing: the floor is the deployed version).
  A step uses checked access only; its `Err` (`UpgradeError::Step`) refuses the manifest,
  and a step that changes `format` or `version` is refused too. A bump adds: its step in
  `STEPS`, a fixture folder `crates/ac2d/tests/data/session-v<N>/` (a session saved by a
  build of N), and nothing else;
  `session_upgrade::every_version_from_the_floor_has_a_step_and_a_fixture_that_restores`
  restores each fixture in a real daemon. At the next all-host deploy `FLOOR` is raised and
  the steps below it deleted.
- Every reader takes a `session::upgrade::Reader` (`read_manifest_with`, `load_with`,
  `load_lenient_with`, `list`, the autosave writer's `reads`): the steps, and a
  `before_upgrade` hook given the exact bytes read, once, before they are upgraded. The
  daemon's table comes from its config in one place; `read_manifest`/`load` without one read
  this build's version only (`THIS_VERSION`), for files this build wrote itself (the working
  copy's recovery copy among them: one of another version is set aside as `.v<N>` as
  before, never upgraded and then replaced). The hook is the daemon's
  (`ac2d/src/autosave/upgrade.rs`, `keep`, the `rig.json` one's `keep_copy`): the original
  as `<manifest>.v<N>`, an identical copy there reused, a different one never replaced (the
  copy takes a `-<time>` name). Kept at the autosave's restore and at `file.load` of a
  folder. Restored from `session.json`, a `session.prev.json` of any other version
  (upgraded or not) is kept at once as `session.prev.json.v<N>`, as the first write renames
  over it; when that copy cannot be made the session is restored anyway and writes are held
  (the file noted unmoved) until it is set aside where it lies, the entry saying so. `file.list`, a rename, a download, an upload and the writer's previous-manifest
  read upgrade in memory and keep nothing (an upload's staging folder is removed after). A
  copy that cannot be made (`SessionError::Unkept`) sets the autosave aside as another
  version, the reason saying why, and refuses `file.load` (`refused`).
- A write sweeps trace and SPL files only the replaced manifest named; a replaced manifest
  that does not read (of a version not read, or damaged) sweeps nothing: what it named is not
  known.
- The step table is the daemon config's `session_upgrade` (default `STEPS`): the tests drive
  the seam with a table of their own (`crates/ac2d/tests/it/session_upgrade.rs`), a current
  manifest less a field called the version before.
- The CLI salvage upgrades a manifest from the floor up with the same `STEPS` before its
  lenient read. The fixups of formats before the floor (`cue_messages_as_actions`, `moved`,
  `panes_of_format_51`) moved to `session::upgrade`; none was deleted.
- The trace files stay where they are; a later write sweeps one whose trace is deleted, so
  `session.json.v<N>` may come to name a trace file no longer there. The manifest is what
  is kept whole.

The salvage list above was partly out of date when this was built: offset, polarity,
coherence mask and phase reference were already restored (`read.rs` was 703 lines, the
restore 743). Now salvage restores EQ sets (bypass and console mark; a mark of a set edited
since is reported) and the math traces predicting after them, and an EQ set's curve comes
back with its set; walks, plans, remote inputs and run numbering are reported as one line per
kind with a count; Leq history, the delay arrival and an after-capture mic curve stay
reported per item. A second run makes nothing twice it finds already there (a measurement of
the same settings, a trace of the same name under it); a trace imported beside one of its
name elsewhere is counted.

## 4. The daemon converts `rig.json` itself

**Today.** A `rig.json` of another version is renamed and nothing is read
(`rig/mod.rs`, `RigStore::other_version`; the version 16 file is now upgraded, below). The max level falls back to quiet −50 dBFS
(`open-questions.md:75`, R5), and the rig meters, monitor at start, output labels, cues and
peers are gone. On the standalone meter that means **no meter and no audio**. The repair is
`tools/proto-next/convert.py` (923 lines, a Python chain 11 → 16), run per host with
ordering constraints (`convert.py:1-40`, `pupu.md:578-594`):
- units stopped **and disabled** first; a daemon started during the run exits "another ac2d
  is running", which systemd counts as clean;
- run as the daemon's user **with its environment** (the `ac2d.lock` runtime dir; `sudo -u
  ac2` needs `XDG_RUNTIME_DIR`), or the lock is not seen and `~` names the wrong home;
- before the first start of the new daemon; if the daemon started first, the file is already
  set aside and must be converted and moved back by hand;
- read the output, not the exit code (old sidecars refused → exit 1);
- `sync` on the meter, whose root is otherwise read-only.

`rig.json` is already read section by section (`rig/file.rs:1-12`), so a section that fails
costs only itself. The version gate is what makes a whole-file loss of it.

**Proposed.** On a `rig.json` of a version from the deployed floor up to N−1, the daemon
copies it to `rig.json.v<old>` and applies the per-step JSON transforms in Rust
(`rig/upgrade.rs`, one `fn vN_to_M(&mut Map<String, Value>)` per step, each the size of
`convert.py`'s `rig_15_to_16`). It then reads the result through the usual section reader
and salvage, so damage costs what it costs in a current file, and writes it. Calibrations, network
settings, sidecars and plans get the same treatment when they next change (they rarely do).

**Costs and risks.** As §3: a reader per bump while bumps are frequent (8 in 30 days), and a
fixture per old version. A transform bug could write a wrong max level. The upgraded file
must therefore pass the same checks as an operator-written one, and the max level must be
compared before and after (see the closing section). Safety favours the daemon: today a
missed converter run silently starts the rig at −50 dBFS with no meters.

**Code.** `ac2d/src/rig/upgrade.rs` (`PREVIOUS`, `v16_to_17`, `upgrade`, `keep_original`,
`RigStore::open_previous`), called from `rig/mod.rs::RigStore::open_with`, and from
`rig/mod.rs::sections_of` for the previous copy; tests in
`rig/upgrade_tests.rs` from a real version 16 file (`ac2d/tests/data/rig-v16.json`) and in
`ac2d/tests/it/rig_file.rs` with a real daemon. `convert.py --rig` is retired once the floor
passes 16.

**Decision.** Same rule change as §3, for `rig.json` (and the other daemon-owned files when
they next change)?
**Recommendation: yes, with §3, as one rule change.** If only one is accepted, take this one
first: it is smaller, and losing `rig.json` is what blinds the standalone meter.
**Decided: yes, and built before §3.** **Built** as *Proposed* and *Code* say, with a floor of 16:
one step back only (a compile-time check makes each bump decide its step). The old file is
never moved away: its original is copied to `rig.json.v16` and only then is `rig.json`
replaced atomically, so a cut or failed write leaves the 16 file to be read again. The level
read on its own from the old file must equal the level that results; otherwise the upgrade
is refused, reported as a damaged file, and `rig.json` replaced by a file holding only that
level or the quiet start, whichever is lower. The step 21 → 22 holds the level itself to the
quiet start: the file does not hold what the host's start option allowed. A version 16 previous copy (`rig.json.prev`) is
read the same way when the file is torn or loses a section, a refused one giving only its
carried level; no original is kept for it. An original that cannot be copied leaves the file
as it is and the store read-only, the upgrade in force but not stored, so every settings
change is refused until ac2d restarts with room to write, except a lowering of the max level:
it takes force for that run only, unwritten, and the next start does not know of it and
takes its level as this start did (a raise, even back to that level, stays refused). A
lowering whose write fails on a writable store takes force the same way. A damaged current file (torn, or a
section lost) follows the same order: copied to `rig.json.damaged-<time>` first, then
`rig.json` replaced atomically by what was recovered, never renamed away before it.

## 5. Splitting the protocol version

**Today.** One `PROTO_VERSION`, matched exactly on every envelope and frame
(`ac2-proto/src/lib.rs:24-26`). `WIRE_LOCK` (`fixtures/protocol/WIRE_LOCK`: version + one
SHA-256) is checked by `wire_changes_bump_the_protocol_version`
(`ac2-proto/tests/it/fixtures.rs:221-261`) over every Rust fixture (`:63`). Any encoded change
fails the test until the version is bumped. The rig ↔ rig link (`ac2d/src/remote/link.rs:1-11`)
uses a small part of the wire: `hello`, `source.state` (`SourceState`,
`model/remote.rs:106-119`, the `Access::Rig` command, `ctrl/command/role.rs:41`), audio
frames (`frame/audio.rs`) and source levels, plus data requests and flow notices.

**Options.**
- (a) **Separate exact versions per surface**: `PROTO_CONTROL` (app/CLI ↔ daemon commands,
  events, client frames) and `PROTO_PEER` (the rig link subset above). Each surface gets its
  own lock over its own fixture subset (the samples already split by kind: frames, chains,
  commands, events, data requests). A change to a type both use bumps both. Each surface
  still has exact match and no compatibility code.
- (b) **Capability negotiation** (features listed at `hello`, behaviour per feature):
  compatibility code by definition, untested combinations, and against "no shims". Not
  proposed pre-1.0.
- (c) **Version ranges** (a daemon accepts min..max): the same objection as (b), plus a
  reader per accepted version on the wire.

**What (a) buys, honestly.** Rigs keep taking each other's audio across an app-only wire
change. A peer surface carries `Clocks`, stream and input setup, and nothing of
measurements, layouts or panes, so most of the 31 bumps in 30 days would not touch it.
It does **not** let the standalone meter skip app features: the CM4 runs its own kiosk app,
and any app showing the CM4 talks control to its daemon, so a control bump still needs the
CM4 upgraded before an app of the new version can show it. Nor does it help PROTO 112, whose
clock/sync status changes are mostly peer-surface types (`Clocks`, `SourceState`).
The stored-format coupling (`MeasConfig`, `PaneLayout` in the session and `rig.json`) is
untouched by a wire split.

**Code.** `ac2-proto`: version constants per surface, the check in `ctrl/mod.rs:110`,
`ctrl/reply.rs:191`, `frame/wire.rs:446-468`, `frame/audio.rs:124`; `Welcome` carries both;
the advert's `proto` (`ac2-discovery`) carries both, so the app's filter (`connect.rs:66,98`)
uses control; the fixture test computes a lock per surface; the Python fixtures in
`tools/protocol` follow.

**Decision.** Should the peer surface get its own exact-match version and lock?
**Recommendation: not now; decide at release planning.** Pre-release, all hosts are
upgraded in one visit anyway, and the next wire change (112) would bump the peer version
too. At 1.0 a stable peer surface is what lets mixed rigs work, and (a) is the shape to
take then.
**Decided: not now; at release planning.**

## Fragile, not a versioning matter

**The stream is not reopened after a restart on the x86 rigs.** "Monitor at start"
(`control/rig_meas.rs:670-688`) reopens the device recorded at the last `stream.open`
(`rig/mod.rs:91-94`, recorded only while rig meters exist and the setting is on,
`rig_meas.rs:640-652`). It opens it **capture-only**, without outputs or loopback
(`capture_only`, `rig_meas.rs:119-127`), so the generator cannot play. The CM4 meter needs
nothing more, so it comes back whole. On pupu the rig meter comes back the same way, but
the session's stream (outputs, loopback, more inputs, remote inputs) is not stored anywhere
the daemon reopens: the session manifest has no stream (`session.rs:144-165`). The deployer
types `ac2 stream open …` (`pupu.md:76-79`).

Option: a rig setting "resume stream at start" that reopens the last full `StreamConfig`
with the generator disarmed (outputs open, silent; the max level and its fade apply as
always). With §3, the restored measurements then start without any step.
*Decision:* add it, given that open outputs emit nothing until armed? *Recommendation:*
yes, as an explicit per-rig setting, off by default. **Decided: yes.**

**Max level and calibrations are checked by hand.** Proposals:
- *At start:* a version set-aside of the autosave, rig logs, `rig.json` or calibration
  store becomes a `damaged_files` entry with its own reason, for example a
  `SetAside::OtherVersion` kind, shown in the app and `ac2 status`. Today it is only a log
  line (`autosave.rs:395-398`, `rig/mod.rs::RigStore::other_version`, `calstore.rs:213-226`). A start that
  reads no max level while a set-aside `rig.json` exists says so in the same notice.
- *Deploy check script* (`tools/release/deploy-check.sh`, using the global `--json`,
  `ac2-cli/src/args/mod.rs:62`): capture before the stop, compare after the start, and fail
  loudly on any difference in: PROTO and format versions as expected; max level in force and
  bound unchanged; each input's calibration and active mic curve unchanged; rig meters (ids,
  names, limits), monitor at start and network on unchanged; measurement and trace counts
  unchanged and the same ones running; each rig meter's log continuing (same file, more
  rows, run number +1); no new `*.v<N>`, `*.damaged-*` or `*.unnamed-files` beside the data.

*Decision:* both? *Recommendation:* yes. The notice is small and belongs with whichever
item lands first. The script can be written now and used at the 111 deploy. **Decided: both.**

## Order

Decided; steps 1 to 6 are built, and nothing else here starts without the operator's word. The
cheap items that remove hand work at a deploy and the one dangerous failure come first; the
session work pays off at release and follows.

| step | what | note |
|---|---|---|
| 1 | §4 the daemon converts `rig.json` | **built**; brings the rule change; `convert.py --rig` retired once the floor passes it |
| 2 | deploy check script | **built** (`tools/release/deploy-check.sh`); replaces the checks done by hand |
| 3 | resume the full stream at start | **built** (`rig.resume_stream_at_start`, PROTO 112, `rig.json` 18); per-rig setting, off by default, generator disarmed |
| 4 | set-aside notice in the app and `ac2 status` | **built** (`DamagedFile.cause` `other_version`, PROTO 113) |
| 5 | §1 rig-log manifest | **built** (`rig-logs/logs.json`, `ac2-rig-logs` 1, `ac2-traces/src/rig_logs.rs`); no reader of the old shape: a session-format `rig-logs` is set aside once as `rig-logs.session-v<N>`; no wire change (PROTO 113) |
| 6 | §3 the daemon upgrades the session | **built** (`session::FLOOR`, `session::upgrade`, floor 54 = current: the seam, no step yet); salvage's silent drops fixed or reported |
| 7 | §2 session sections, with the §3 readers | the bump after §3 is in place; needs the on-disk format lock test |
| — | §5 peer protocol version | release planning |
