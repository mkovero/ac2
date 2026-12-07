# Protocol next: edit tokens, roles, big state, frame meta, log keys

Status: decided, not built. Everything here lands under one protocol version
(`PROTO_VERSION` 105 → 106) and one bump of each file format it touches; there is no reader
for the shapes it replaces. File version numbers below are counted from `main` at 4fb6493c;
a branch that bumps one of them first moves these up by one.

## Problem

Several parts of the protocol carry two jobs in one field or have no way out past a limit:

- A measurement's `config_rev` is both the token frames carry ("the configuration this
  frame was computed under") and the edit token `meas.update` is guarded by. A display-only
  change commits without moving it, so a concurrent whole-config write silently undoes it.
  Every delay step bumps it and resends the whole measurement, EQ sets included.
- `expect_rev` compares against the store's rev, which telemetry moves several times a
  second; it guards nothing in practice.
- Every authorized network client holds full control of the rig.
- On Windows the local pair is loopback TCP: any local process of any user is the operator.
- A snapshot over 4 MiB is refused and the client never syncs; an event over 1 MiB goes as
  `resync_required` but is still held for replay.
- Uploads are held in memory and capped at 64 MiB, below what a download of the same
  session can be.
- Per-frame values sit in static frame metadata, so whole kinds never go as deltas, and
  per-source loudness in `meta` overflows the 8 KiB header on a large interface.
- SPL and band logs are keyed by wall time, which a boot before the clock is set or an NTP
  step makes overlap or run backwards.

## Design

### 1. Measurement edit token and the delay entity

**Edit token.** `Measurement` gains `edit_rev: Rev`: the store rev of the commit that
created the measurement or last changed its `config` (name, kind with every setting,
display ones included, scope). `base` protects a `meas.update`, which replaces the
configuration and nothing else, from being built on a configuration someone else changed;
a commit that leaves the configuration cannot make it stale, so it leaves the token.
`Store::commit` stamps it on the `measurement` set before it clones the change into the
event and the replay queue, comparing the configuration with the stored one (this commit's
rev when new or different, else the stored token), so no command path, present or future,
can move it or forget to. Every reply that carries a measurement reads it back from the
store after the commit (never the clone made before it), so the caller's next `base` is
current. `meas.update.base` is compared against `edit_rev`; a mismatch is `conflict` whose
detail (`stale_meas`) carries the current `edit_rev`. The commands that change other fields
(`meas.colour`, `meas.offset`, `meas.polarity`, `meas.coherence_mask`, `meas.phase_reference`,
`meas.visible`, `meas.layout`, `meas.eq`, `meas.start`, `meas.stop`) take no
`edit_rev` base, are last write wins and leave `edit_rev`, as do the daemon's own commits of
those fields (a job started or restarted on a new grid, a stream reopen, panes pruned when a
measurement or trace they draw goes). Two configuration edits made on one base: the second
is refused. `Measurement` also carries `rev`, the rev of its last commit whatever changed,
stamped in the same place: it orders two copies of the measurement (a reply, the mirror's)
for a client that overlays its own edits, and is never a base.

Every `base` taken today from `config_rev` moves to `edit_rev`: in the daemon the internal
`meas_update` call (`control/walks.rs`) and the `MeasUpdate` that `control/leq.rs` executes
for a band transfer; in the CLI `cmd/leq.rs`, `cmd/osc.rs`, `cmd/bands.rs`, `cmd/math.rs`,
`cmd/meas.rs`; in the app `leq_dialog.rs` (construction and `LeqDialog::rebase`),
`state/queries.rs` and `state/stimulus.rs`. The paths that compare frame stamps keep comparing
`config_rev`: in the app `conn/pacing.rs`, `state/glide.rs`, `state/walk_bar.rs`,
`state/leq.rs`, and the bins-to-`tf` match in `ac2-scene` `tf/bins.rs`.

Because a configuration edit moves `edit_rev`, a second one built from the mirror before the
first one's event arrives (a key repeat) would be refused. The app chains the edits of each
measurement (`meas.update`,
`meas.colour`, `meas.offset`, `meas.polarity`, `meas.coherence_mask`, `meas.phase_reference`,
`meas.visible`, `meas.layout`, `meas.eq`, `meas.start`, `meas.stop`; each
answers with the measurement as committed). An edit that carries a base (`meas.update`,
`meas.eq put`) waits for the replies of the edits of that measurement in flight and takes
its `base` from the newer (by `rev`) of the measurement the last reply carries and the
mirror (the event of a commit may come before its reply); the edits
without a base are last write wins and go at once unless a based edit waits ahead of them,
since the daemon runs one client's requests in the order sent (the app's link puts each
request on the socket as it is made and only awaits the reply apart). Chains are per rig:
an edit waits in the chain of the rig it goes to, and is answered there. The next edit is made
on what the app will have made of the measurement: the newer of the mirror and the last
reply, with the configuration of the newest `meas.update` sent or waiting, so a step key
pressed twice before the first reply steps twice and a toggle pressed twice ends where it
began. A queued edit then only takes the newer `edit_rev` (or, for an EQ `put`, the set's
newer `rev`), and only when its own base was the one the app knew when it was made and the
newer of the two shows what it replaces (the configuration, the set's body) as it was made on: nothing
but this app's own edits came between. Otherwise it goes as made and the daemon refuses
it; a base deliberately older (the SPL / Leq page, below) always goes as made. A
`stale_meas` refusal then means another client or the daemon
changed the configuration in between: the app shows the conflict toast (`<what>: changed
elsewhere — reloaded`, as for any refused base), drops that measurement's queued edits and
warns how many were not sent (`<name>: n later edits not sent — it changed elsewhere, shown
as it is now`). The queued edits are dropped as well when the link goes down or another
daemon incarnation answers (`n measurement edits not sent — the link to the rig went down`):
the ids they name may be another measurement's. Every edit dropped, or refused before it is
sent to a viewer, is answered to what waits for its reply as a refusal would be (the layout
queue, the EQ editor, the SPL / Leq page). A page held open over time (the SPL / Leq page) is made on the `edit_rev` it opened on
and keeps it: a pane laid out, a start or a job restart leaves the token, so only a change
of the configuration refuses its Apply. The one `meas.update` the connection sends on its own (a sweep's stimulus
settings, `conn/stimulus.rs`) is outside the chain and takes the mirror's `edit_rev`; a
refusal there is reported like any failed call.

**`config_rev`** keeps exactly one meaning: the rev from which frames show the last change
of what the measurement's job computes from its configuration. It is later than every
commit before that change and no later than the change's own commit (a kind change that
deletes the delay first may name the rev of a commit it makes on the way). It no longer moves for a delay change.
Display-only and owner-only edits leave it, as today.

**Delay entity.** Delay state leaves `Measurement` (the field `delay` goes) and becomes:

| field | type | meaning |
|---|---|---|
| `meas` | `MeasId` | key; a transfer measurement |
| `rev` | `Rev` | rev of the commit that last moved `applied` or `nudged`; for a delay created with its measurement, that measurement's `config_rev` |
| `applied` | `Seconds` | as today |
| `applied_samples` | `f64` | as today |
| `nudged` | `Seconds` | as today |
| `nudged_samples` | `f64` | as today |
| `tracking` | `bool` | as today |
| `awaiting_pick` | `bool` | as today |

It is fixed in size (about 80 bytes of msgpack), so a tracking step costs one small event.
State gains `delays: Vec<Delay>` sorted by `meas`; the event kind is `delay`
(`Patch<Delay, MeasId>`). The last finding, up to 16 candidates, changes only on
`delay.find`, `delay.set` (typed) and a cross-rig relock, so it becomes a keyed entity of its
own: `DelayFinding` gains `meas: MeasId`, state gains `delay_findings: Vec<DelayFinding>`,
event kind `delay_finding`, deleted when a typed value drops it. A finder result that pauses
tracking commits two events at consecutive revs: `delay` (`awaiting_pick`) then
`delay_finding`.

`delay.insert`, `delay.set`, `delay.nudge` and `delay.track` reply with the new `delay` body
(`ReplyBody::Delay`); `delay.find` keeps its `delay_finding` reply. A typed `delay.set`
commits `delay`, then the `delay_finding` delete. A transfer measurement coming into being
commits `measurement` then `delay` (the first saved change of a clean session commits
`working` between them, so the two are in order but not always at consecutive revs); one going away (or ceasing to be a
transfer) commits deletes of `delay_finding`, `delay` and `measurement` (or the measurement's
new set) in that order. That covers `meas.create`, `meas.delete`, `meas.update` changing
kind to or from transfer, and `file.new` / `file.load`, which commit each measurement's
entities in the same order. Between the two events a client may hold a transfer measurement
without a delay, or a delay whose measurement is gone; mirror and app read a missing delay as
zero and not settled, and ignore a delay without its measurement.

A delay created with its measurement (`meas.create`, a kind change to transfer, a load) takes
`rev` = that measurement's `config_rev`, so `max(m.config_rev, delay.rev)` is the same before
and after the `delay` commit, and a job started ahead of both commits (as `meas.update` starts
a running measurement's job before it commits) stamps a value that settles. `rev` moves only
when `applied` or `nudged` move; `tracking` and `awaiting_pick` commit `delay` without moving
it. A stream reopen at another rate rescales each delay to whole samples at the new rate;
one whose value moved commits under a new `rev` before the jobs start.

**Saved changes and recordings.** `delay` is a saved change as `measurement` is: it marks the
working session changed (the unsaved-changes `conflict` on `file.new` / `file.load`) and
reaches the autosave. `delay_finding` is not: a finding is never saved and a load starts
without one. The raw-capture timeline gains `TimelineChange::Delay(Patch<Delay, MeasId>)`
beside `Measurement`, whose value no longer holds the delay; findings are not in the timeline.
The timeline is a record, never read back as tokens: the measurement in it carries `edit_rev`
as committed and nothing compares it. The capture sidecar's initial state gains `delays`
beside `measurements`; it is a shape change under the raw format version this bump already
set, so no converter step.

**Frames.** The header field stays `config_rev`; its value is the newer of the measurement's
`config_rev` and its delay's `rev` that the frame was computed under. Both are store revs, so
one comparison per entity tells a client what a frame reflects: the configuration when
`stamp.config_rev ≥ m.config_rev`, the delay when `stamp.config_rev ≥ delay.rev`. A job
starts with `max(m.config_rev, delay.rev)` (`job_ctx`, for every start: `meas.start`, a
stream reopen, a file load), and `SetDelay` carries the delay's rev as it carries `rev`
today. The daemon's own equality test of a settled capture (`settled` in
`control/traces.rs`) becomes `stamp.config_rev == max(m.config_rev, delay.rev)` and reads
`awaiting_pick` from the delay entity. `leq_reported` (`control/leq.rs`) is SPL only and
keeps comparing `config_rev`. A transfer's `bins/<meas>/<stage>` frames carry the stamp of
the `tf` emit they belong to (`jobs/bins.rs`), so the same rule holds for them.

**Mirror and session file.** `apply_change` gains `Delay` and `DelayFinding` upserts keyed
by `meas`; deletes arrive as events. The saved measurement already keeps its delay apart
(`SavedDelay`), and neither `edit_rev` nor `rev` is saved in a session: a load commits every entity
afresh.

### 2. Retiring `expect_rev`; `base` on `meas.eq put`

`Request.expect_rev` goes, with `Client::call_expect`, the `expect_rev` argument of
`call_warned` / `call_with`, and `Command::is_mutation`. Dedup today stores the reply of
every mutation and of the reads that act, `retry` in `control/request.rs` (built on
`is_mutation` and a list of its own). `pn-edit` replaces both with one exhaustive
`Command::is_read`, true for the pure reads only: `hello`, `state.snapshot`, `state.since`,
`grid.get`, `stream.status`, `trace.list`, `trace.get`, `dynamics.table`,
`dynamics.envelope`, `cal.list`, `spl.log_get`, `spl.history_get`, `spl.band_log_get`,
`file.list`, `rec.list`, `plan.list`, `server.info`, `source.state`,
`file.download_chunk`. Their replies are not stored and a retry executes them again.
`docs/protocol.md` marks each command `read` or `acts` in that one sense (it had marked
the acting reads as reads).
Everything else keeps its stored reply, including the reads that act: `stream.devices`
(drivers load), `stream.preview`, `stream.preview_stop`, `stream.control_panel`,
`stream.detect_loopback`, `delay.find`, `trace.export`, `file.upload_begin`,
`file.upload_chunk`, `file.import`, `file.download_begin`. So a retried upload chunk, import,
device scan or loopback burst is answered from the store, never run twice. The behaviour is
today's; only the predicate is new.

`ErrorCode::Conflict` stays: it is the answer to a stale `base` (`meas.update`, the `rig.rev`
commands, `meas.eq put`) and to unsaved changes on `file.new` / `file.load`.

`EqEdit::Put` gains `base: u32`, the set's `rev` the edit was made on. A mismatch is
`conflict` with detail `eq_conflict {set: EqSetId, rev: u32}`. `trace.update`,
`stream.inputs`, `walk.update` and `plan.save` stay whole-value writes and are documented as
last write wins.

### 3. View-only role

**Roles.** `ClientRole` is an enum tagged by `type`: `operator`, `viewer`, `rig {rig_id:
RigId}`. It replaces `AuthorizedClient.rig: Option<RigId>` with `role: ClientRole`.

**Where it lives.** Every line of the authorized-clients file names its role as a third
field: `operator`, `viewer` or `rig=<16 hex>` (`viewer`, not `view`: the word the app, the
CLI and the wire use for the role). A line without one, or with anything else, is
malformed: as before it is dropped with its reason logged and the file rewritten without it,
so a lost or truncated field locks that client out rather than granting it control. A file
in the shape before roles (at least one two-field line, and every key line two fields or a
rig's) is not read line by line: the daemon sets it aside whole (`.damaged-<time>`, as any
damaged file), starts with no client authorized and reports a damaged file whose reason
names `tools/proto-next/convert.py --auth <the set-aside file>`; there is no version marker,
the role field is the marker. The one-shot deploy converter (`--auth`) adds `operator` to
the two-field lines, keeps `rig=` lines, writes the file and the `.pre106` original it keeps
with mode 600, and prints no key.

`auth.authorize` (today `server.authorize`) takes `role: ClientRole`, typed and required;
`auth.admit_rig` stays the only way to `rig`, and `auth.authorize` refuses `rig`
(`invalid`), and refuses a name that is admitted as a rig (`invalid`), so a rig key never
becomes an app; the rig is revoked with `auth.revoke_rig` first. Authorizing a name already
present otherwise replaces its key and role, as a name given again replaces its key and kind
today, and drops the old key's connections when either changed; there is no `auth.set_role`.
Making the requesting client's own key a viewer is `refused`, as revoking it is: an operator
over the network could otherwise lock itself out.

**Demotion and revocation.** Demoting an operator to viewer does what `auth.revoke` does to
what it holds: its generator lease is released and its stimulus stopped at once (fading out),
with the sweep or dynamics run it started; its transfers are dropped (§5). It is refused its
next command outside the viewer set. So a viewer never holds the generator lease, and no
lease path needs a role check.

**What each role may send.** `Command::allowed(&self, role: &ClientRole) -> bool`, one
exhaustive match without a wildcard, replaces the hand-written rig gate and the source-state
gate in `request.rs`; a new command must decide for every role. An operator may send every
command except `source.state`. A rig may send exactly `hello` and `source.state`. A viewer
may send exactly:

`hello`, `state.snapshot`, `state.since`, `grid.get`, `stream.status`, `trace.list`,
`trace.get`, `trace.export`, `dynamics.table`, `dynamics.envelope`, `cal.list`,
`spl.log_get`, `spl.history_get`, `spl.band_log_get`, `file.list`, `rec.list`, `plan.list`,
`server.info`, `gen.stop`, `file.download_begin` (with `session` nil: the working session
only), `file.download_chunk`, `file.download_end` (with `saved_as` nil: a viewer's export
never changes `working.origin`).

`gen.stop` stays universal: anyone who hears sound may stop it. It does all it does for an
operator, so a viewer's stop also aborts a running sweep or dynamics run and disarms the
generator (open question 8). A viewer holds at most one transfer at a time (`trace.export`
or a download; a snapshot transfer aside). Everything else is refused, including the
commands that read but act on the rig: `stream.devices` (drivers load), `stream.preview`,
`stream.preview_stop`, `stream.control_panel`, `stream.detect_loopback`, `delay.find`,
`file.upload_*`, `file.import`. On the data socket a viewer may subscribe to every topic
except `audio/<channel>` and `source/levels` (rigs only, as today, the gate in `peers.rs`),
`bins/<meas>/<stage>` included, and sends credit and keyframe requests as anyone.

**Refusal.** A viewer's refusal is `refused` with detail `view_only {}`; a rig's keeps its
message. Both are checked in `request.rs` before dedup admission, so a refused request stores
nothing.

**State.** `welcome` gains `role: ClientRole`: the app refuses edits from it.
`server.info`'s `authorized[]` shows each client's role. The ZAP handshake carries no role:
the daemon looks the key's role up in the list at every request (a lookup it already made
for revocation), which is the role fixed at connection as long as it is unchanged and the
new one at once when it changes. A role change drops the key's data connections as a revoke
does, each told `rejoin` first; a command still in flight is checked against the new role (a
viewer's is refused `view_only`). The client answers `rejoin` by stating its subscriptions
and saying `hello` again on the same connection, and learns its role from that `welcome`.
A viewer's transfers are dropped with a demotion or revoke, as its lease is.

**Clients.** The app shows *view only* after the rig's place in the top bar (the hover says
what it means) and takes every request a viewer may not send out before it goes, with one
plain warning (`Request::viewer_may_send`, an exhaustive match over the app's requests);
`ac2-client` refuses such a command unsent with the daemon's own `view_only` error, so the
CLI says the same. Settings › Connection lists each client's role (`laptop · operator`,
`phone · viewer · may only look`), takes a role with the name (`tablet viewer`) and changes
an app's role with ←/→ twice. The CLI's client keys are `ac2 auth add NAME KEY|--refused FP
--role viewer|operator`, `ac2 auth role NAME viewer|operator` (the same key authorized
again), `ac2 auth remove NAME`, `ac2 auth list`; `ac2 server` keeps `info` and `network`.
`--role` is required: nothing defaults to operator. The pairing hint (`ac2 auth pair`, the
app's connect dialog) offers a viewer line.

**Local pair.** The local endpoints (ipc on every platform, §8) are always `operator`: the
OS user is the boundary. `server.network` and the `SessionRef.path` forms stay reserved to
them, as today. `auth.*` is not: a network operator may authorize, demote and revoke clients
and admit or revoke rigs, as it may today; a viewer and a rig may send none of it.

**Limits on a key.** The threat is a holder of a valid viewer or rig key, or of a key
demoted or revoked, on the network. Settled:

- *Logs.* `hello`'s `client` is cut to 64 characters at decode, control and bidi characters
  `?` (`ac2_proto::printable`); a decode error quoted in a log line is cut the same way to
  160. Trace and import file names that reach state go through it too; names are checked by
  `check_name` (one line, no control characters). The revoked-key, wrong-version and
  undecodable-message warnings come once per key and reason from a set of 256 that is never
  cleared (past it, one line says so and the rest go to debug). Audit lines (target
  `ac2d::audit`) go to `ac2d-audit.log` beside the log file, 4 MiB and one `.1`, appended
  across restarts and written under journald too: no client can push them out.
- *Transfers.* A viewer key holds one transfer, a download still being packed counted;
  viewers together hold at most half of the 8 (§5). Every transfer ends at 1 h whatever its
  use (1 GiB at about 2.4 Mbit/s), beside the 2 min idle drop.
- *File slot.* An operator's file command cuts a viewer's download under way (the viewer is
  refused and told to ask again) instead of being refused; a viewer key starts a download
  at most once per 5 s (`refused`, with the seconds left).
- *Subscriptions.* 4096 per data peer (the app holds hundreds); past it the peer is dropped
  and logged once, and must rejoin.
- *`file.list`.* One reading at a time; later requests attach to its answer.
- *Role changes.* A demotion or revoke cancels the key's file jobs: a job re-checks its
  requester's role when it ends, and its result is discarded (staging removed, nothing
  committed). A loopback-detection burst of the key is cut with the fade, as its lease is.
  A `delay.find` is not re-checked: its finding pauses the finder for a pick, and viewers
  read findings anyway.
- *Self lock-out.* `auth.authorize` that changes the caller's own name's key or role is
  refused, as revoking it is; `auth.admit_rig` onto an app's name is `invalid`.
- *What a network client reads.* Host paths become base names in every reply and event to a
  network client (session origin, `file.list`, recordings, replay, damaged files, the
  calibration store error); the local pair reads them whole. A viewer's `server.info` lists
  its own entry only and says `recordings: kept` instead of the directory.
- *`gen.stop`* with nothing armed, firing or running is an `ack` with no commit, event,
  `last_action` or audit line.
- *The authorized-clients file* is refused (no network client admitted, a `damaged_files`
  entry saying why, the file left as it is) unless it is a regular file owned by the
  daemon's user that its group and others cannot write.

### 4. Oversize snapshots and events

**Snapshot.** `state.snapshot` encodes its `StateSnapshot` (redacted first for a network
client, §3's host-path rule, since no reply redaction reaches a transfer's bytes); while the
bytes leave room for the reply envelope (`MAX_CTRL_BYTES` less 4 KiB, `INLINE_BYTES` in
`control/transfer/snapshot.rs`) it replies `snapshot` as before. Over it, the encoded bytes
are held as a download and the reply is `snapshot_transfer {rev: Rev, transfer: Transfer}`
(`ac2_proto::SnapshotTransfer`), where `transfer.file_name` is `state-<rev>.msgpack` and the
bytes are the msgpack `StateSnapshot` the inline reply would have carried
(`encode_snapshot` / `decode_snapshot`). The client (`ac2-client` `snapshot.rs`, behind both
`Client::snapshot` and the mirror's resync) fetches with `file.download_chunk`, ends with
`file.download_end` (nil `saved_as`; a snapshot transfer ended with one is `invalid`), checks
`sha256` and that the decoded snapshot's rev is the reply's, and hands it to the mirror, which
already buffers events newer than the snapshot it awaits. The fetch runs inside `run_sync`;
after every reply of it the mirror takes the answer as liveness (`Mirror::on_answer`) and
the view is published, so a slow link's fetch is not read as daemon silence. Small and big
differ only at that size switch: the same `file.download_chunk` / `file.download_end`, the
same transfer ids (one id space), one client function.

A snapshot transfer stays in memory, outside every transfer quota (§5, `MAX_TRANSFERS`, a
viewer's one transfer and the viewers' share): resyncing is what every client must be able
to do, and a viewer resyncing takes no slot an operator could want. Its bytes are shared by
every client that asked at the same rev and redaction (a network client's bytes differ from
the local pair's); a client (a connection) holds at most two, a third `state.snapshot`
replaces the older, and each is dropped 30 s after its last chunk (or its reply, if never
fetched). `state.snapshot` is a pure read and a retry runs it again; holding two keeps the
first reply's transfer valid when a retry ran it twice across a rev change. Memory is the
distinct revs asked for in 30 s times the state's size, in practice one. A key whose role is
taken down loses its snapshot transfers with its other transfers.

`state.since` whose events would exceed one reply (their encoded sizes against the same
`INLINE_BYTES`) answers `resync_required` (detail `oldest`: the first event it would have
sent); the client takes a snapshot, which goes the transfer path if it must. No entity is
capped and no event list is cut short.

**Events.** An event over `MAX_EVENT_BYTES` is committed (state moved, rev taken) and every
connection taking events is sent `resync_required` with its next message; the snapshot that follows
holds the value, as today. The event is taken out of the store's replay queue as soon as its
encoding is found over the bound (`Store::not_replayable`): the store records its rev as not
replayable, so a `state.since` from before it answers `resync_required` (detail `oldest`: the
rev after it) rather than holding an event no client can take. A maximal finished
`sim.run` is the known case; it is rare and the cost is one snapshot per client.

### 5. Uploads spooled to disk

- **Spool.** An upload is written chunk by chunk to `<sessions>/.incoming/up-<transfer>.part`
  and hashed as it arrives; chunks must arrive in order. A chunk whose `offset` equals the
  bytes received is appended; one whose `offset + len` equals the bytes received and whose
  bytes match the tail already written replies `ack` and changes nothing (a retry past the
  dedup window); anything else is `invalid`. The last chunk checks `sha256`. Downloads (a
  session packed, a trace export) are written to `.incoming/down-<transfer>.part` (a
  session is packed to a staging file first and moved there), so no transfer is held in
  memory except a snapshot. The staging directory is cleared at start, as today.
- **Cap.** `ac2_archive::MAX_ARCHIVE_BYTES` becomes 1 GiB and `MAX_UNPACKED_BYTES` 4 GiB, one
  limit for both directions. `file.upload_begin` refuses (`refused`) when the session
  directory's file system has less free space than `bytes` plus 1 GiB; the unpack checks
  again against the archive's declared unpacked size, so no upload fills the disk the logs
  and the autosave write to. `file.download_begin` and `trace.export` need only the bytes
  they are about to pack plus 64 MiB, checked before packing: a meter whose card is nearly
  full can still have its working session taken off, the case a download is most needed.
  The free space `file.upload_begin` compares with is less the bytes still to come of the
  uploads under way. Each chunk is checked too: one the disk cannot take with 64 MiB left
  (whatever else wrote meanwhile) is `refused` and drops the upload, spool file and all;
  `StorageFull` while writing does the same. A transfer ends at 1 h however busy (1 GiB at
  about 2.4 Mbit/s), beside the 2 min idle drop.
- **Quota.** At most 2 transfers per peer (name and key, or the local connection, as dedup
  keys them; two connections with one key share them), 1 for a viewer, and 8 per daemon;
  over either is `refused` with the count in the message. Viewers together hold at most 4
  (half), as §3.
- **`file.upload_abort {transfer: TransferId}`** replies `ack`, deletes the spool file and
  frees the slot (`invalid` for a download, `refused` while a file job reads the upload: it
  ends with the job). A download ends with `file.download_end` as today. A `trace.import`
  refused with `pick_channel` or `bad_options` keeps its upload; the client retries the
  import on the same `transfer` id, and sends `file.upload_abort` when the operator cancels.
- **Ending.** A peer's transfers are dropped, spool files deleted, after 2 minutes without a
  chunk, on `file.upload_abort`, and when the peer is revoked or demoted. The daemon has no
  signal for a ctrl connection's end, so the idle timeout is what frees a vanished client's
  slots.
- **Dynamics tables.** A `trace.import` of a dynamics export is bounded by the upload cap and
  the dynamics reader's own table limits, which follow the largest run `dynamics.run` can
  make; the 65 536-row trace cap applies to curve tables only.
- **Memory.** `trace.import` still reads its upload whole: every trace reader takes the
  file as bytes (CSV, analyzer text, IR WAV), and a trace file is small beside the cap.
  `file.salvage` reads each trace file of the unpacked session whole for the same reason, and
  a session's JSON is read whole to parse. `ac2-client` holds what it uploads or downloads
  in memory (an archive file read, a folder packed, a download checked before it is
  written), up to the 1 GiB cap.
- **Deleting.** `rec.delete {recording: RecordingRef}` (refused while that recording is
  written or replayed), `file.delete {name: String}` and `file.rename {name: String, to:
  String}` for saved sessions (by name only; renaming the session `working.origin` names
  updates the origin). Decided in `pn-spool`:
  - `file.delete` and `file.rename` are file jobs: refused while any other file job runs
    (one at a time, as the rest), which covers the session a load, save, import or
    download uses.
  - `file.delete` of the session `working.origin` names is `refused`: the working state
    would belong to nothing on disk while `working.dirty` says it is clean. Save it under
    another name or start a new one first.
  - A name is one component by `session::validate_name`, now the same on every OS: no
    trailing `.` or space, no Windows device name (`CON`, `nul.txt`, `COM1`…). The target
    is a real folder holding `session.json` (a recording: regular files), never a link.
  - A session delete renames the folder into the staging directory (one step, directory
    synced), then removes it: a power cut leaves it whole or in staging, cleared at start.
    A recording delete renames its sidecar to a hidden `.<name>.ac2rec.json.deleting`
    (it leaves `rec.list`), removes the audio, then the marker; the next start finishes a
    marker left. A rename checks the name is free and renames once; on Unix a folder
    replaces only an empty one and Windows never replaces, so a session is never
    overwritten. A rename that only changes case on a file system that ignores it is
    allowed.
  - The three are operator commands and audited (`ac2d::audit`, the client named);
    `file.upload_abort` is an operator command too.

### 6. Per-frame metadata and per-source arrays

**Arrays of their own length.** `ArrayDesc` gains `len: u32`, required: the element count
of that array. `n` stays the frame's column count; curve arrays have `len = n`, per-pair and
per-source arrays their own count. The decoder refuses a frame unless every array's `len`
equals the count its name belongs to (`n`, `meta.pairs.len()` or `meta.sources.len()`), every
`len ≤ MAX_N`, and the payload is Σ `len` × element size; only then is any buffer sized from
it. Every `array_size(d.elem, n)` (`frame/wire.rs` encode, delta encode, delta decode and
header size; `frame/decode.rs`) becomes `array_size(d.elem, d.len)`.

**Levels (`stream_levels`, `preview_levels`, `source_levels`).** Per input (`len` = inputs):
`ppm`, `max`, `true_peak`, `overs`, `peak`, `rms`, `clip` as today; `ppm` and `max` are
declared `dbtp` under `true_peak`, `momentary` and `short_term` and `dbfs` under the other
detectors (the true-peak detector's reading is a true peak: `Ballistic::unit` says dBTP). Per pair
(`len` = `pairs.len()`): `pair_corr` (`f32`, unit `correlation`, NaN while a side is under the
gate), `pair_quiet` (`u32`, the raw `Elem::U32`, unit `side`: 0 none, 1 left, 2 right;
`Elem::U8` is the coherence coding and is not used). Per loudness source (`len` = sources):
`lufs_m`, `lufs_s`, `lufs_m_max`, `lufs_s_max` (`f32`, unit `lufs`, −∞ as today), `lufs_i`
(`f32`, `lufs`, NaN for none), `lra` (`f32`, `lu`, NaN for none), `tp_max` (`f32`, `dbtp`),
`loud_s` (`f32`, `seconds`, metered time since the reset). New units: `correlation`, `side`,
`lufs`, `lu`. `meta` keeps only what changes on a configuration change: `channels`,
`ballistic`, `pairs: Vec<MeterPair>` (left, right; `model::Pair` also names the pair, which
the meter path does not know; `preview_levels` keeps its declared `Vec<Pair>`) and
`sources: Vec<LoudnessSourceMeta>` {`source`, `since: WallNs`} (`since` moves on a reset,
which goes as a keyframe). The header no
longer grows per source by more than a pair of channel numbers. `source_levels` carries the
same arrays; its meta keeps `sample_rate_hz` and the timing `mark` beside the fields above.

Decided in `pn-frames`:
- The levels' level and loudness arrays (`peak`, `rms`, `ppm`, `true_peak`, `max`,
  `lufs_m`, `lufs_s`, `lufs_m_max`, `lufs_s_max`, `lufs_i`, `lra`, `tp_max`) are `i16`
  hundredths, not `f32`: the rig requirement of 120–150 B per `source_levels` delta (8
  inputs, 3 pairs, 5 sources) is tighter than this section, and `f32` arrays go intra in a
  delta (≈ 350 B measured). In `i16` a delta carries small differences: 166 B
  (`source_levels`, its `mark` included) and 149 B (`stream_levels`). A bar or readout shows
  0.1 dB; the 0.005 dB step is below it. `pair_corr` and `loud_s` stay `f32` (not dB; a
  metered time passes 327 s), `pair_quiet` `u32`.
- `MAX_ARRAYS` is 20 (was 12): a levels frame has 17 arrays.
- A decoded levels frame keeps `meta` as on the wire (identities) and the readings beside
  it, index-aligned: `pair_levels: Vec<PairLevels {correlation, quiet}>` per `meta.pairs`,
  `loudness: Vec<SourceLoudness>` (no `source`, no `since`) per `meta.sources`.
- Keyframe interval: the existing 500 ms per peer and topic covers the levels topics too
  (the rig asks ≤ 2 s); `source_levels` keeps its own 15/s cadence.
- The client marks a topic `broken` (and STALE) from a refused delta until a keyframe
  applies, so the frame before a loss is never shown as live.
- Publishing cost: a frame's payload is deflated by one compressor per thread, reset per
  frame. A fresh one per frame (its tables are a few hundred kB) cost a levels delta ≈ 40 µs,
  most of its encode; with the kept one a levels frame (quantise, delta, fallback
  keyframe) costs ≈ 8 µs against ≈ 12 µs before the change (release build, desktop core).

**Delta meta.** `PerFrame` covers every kind whose metadata moves every frame; a delta's
`meta` slot carries:

| kind | per-frame part |
|---|---|
| `tf` | `filled`, `settling` (today), `delay`, `nudged`, `math.align: Option<AlignState>` (nil on a frame of no `math`) |
| `bins` | `blocks`, `eff_avg` (today), `delay`, `nudged` |
| `spl` | as today |
| `spec` | `ages: Vec<Option<Seconds>>` (one per band of `bands`), `harmonics` |
| `stream_gonio`, `preview_gonio` | `gains: Vec<f32>` (dBFS, one per pair) |
| `stream_levels`, `preview_levels` | nil (everything moved into arrays) |
| `source_levels` | `mark` (today) |

Everything else in those kinds' meta (`TfMeta.bins` included) is static; a change of it
still goes as a keyframe.
`leq` and `band_leq` stay keyframe-only.

**Delta stamp.** The delta header carries `config_rev` and `config_applied_at` after
`protection`, and the decoder takes them from the delta instead of the base. `fits` no
longer compares them, so a delay step (which moves `stamp.config_rev`, §1) continues the
chain with the new `delay` / `nudged` in the per-frame meta; a configuration change still
breaks it through `grid_id`, `n`, the arrays or the static meta. The delta header ends
`meta, crc` as the keyframe does.

### 7. SPL log v4 and band log v3

**Key.** A log row is keyed by `second: u64`, a per-log index that only rises. Within a
*run* (one stretch of a meter's job on one open stream) the index advances by the seconds the
audio clock counted, so a capture gap shows as missing indices and a wall-clock step changes
nothing. Each run has a number, `run: u32`, rising within the log. An empty log starts at
`second` 0, `run` 0.

**Boot clock.** Every distance below is taken on a clock that counts suspend, never on
`Instant` (which stops during suspend on Linux and macOS): `CLOCK_BOOTTIME` on Linux,
`clock_gettime(CLOCK_MONOTONIC)` on macOS (which, unlike `CLOCK_UPTIME_RAW`, counts sleep
there; `mach_continuous_time` in ms without a timebase conversion), `QueryInterruptTime` on
Windows. A laptop that sleeps for
hours and reopens its stream in the same process sees hours, not seconds. Inside a run the
job compares it with the audio clock at each row: when the boot clock advanced more than 2 s
further than the audio clock since the row before (a suspend or stall the backend did not
report as a discontinuity), the run ends there and a new run starts with the gap the boot
clock measured. The audio clock there is the stream's capture (how far it has
captured), not the job's own progress: the stall meant is the capture's, since a stalled job
or fan-out leaves a backlog that is still metered, and ending the run on it would count the
stall's time twice.

**High-water mark.** Beside each log the daemon keeps `<log>.mark` (atomic write), holding the
highest `run` started and an anchor `(boot id, run, index, boot-clock seconds)`, where the
index is reserved ahead of the last row served. The boot id is the kernel's
(`/proc/sys/kernel/random/boot_id`) on Linux; on macOS and Windows each daemon process
writes a fresh random one, so a new process counts as a new boot there. The anchor is written
at each run start and at each reservation (index + 600); a clean stop writes it exact, at the
last row served. Within a run the boot-clock reading of any row follows from the anchor and
the row's index, so the last row's reading is known without a column for it. The mark
travels with the log (session folder, salvage).

The log's write thread writes the mark, never the job thread or a holder of the shared log
lock, since an fsynced atomic write would stall the once-a-second row. The job asks for the
next reservation a minute before the index reaches the stored mark, and serves a run's first
row only once the write thread has written that run's anchor or reported that it could not.
So a `(run, second)` a client was served is never reused by a different row, whether or not
the row reached the disk.

- **Missing, unreadable or below the log.** A mark that is absent, does not parse, or lies
  below the log's last row leaves the count of rows served but never written unknown. The
  meter starts anyway; the log takes a new `started_at` (so every client drops the rows it
  cached, *Wire* below), the run starts at `last + 1` with gap `unknown`, and the fault is
  logged.
- **Failed write.** A mark that cannot be written (a full or read-only card) stops nothing:
  the meter keeps logging and serving, the uniqueness above is given up until a write
  succeeds, and the fault is logged once per failing stretch.

**Across runs.** Within one daemon process a new run's first index is `last + d`, where
`last` is the last index issued and `d` the whole seconds the boot clock counted between that
row and the run's start; the gap is `known`. The process knows what it served, so a stream
reopen neither jumps the index nor writes the mark. The first run of a new process starts at
`max(mark + 1, last + d)`, where `last` is the log's last row and `d` is taken from:

- the boot clock, when the mark's boot id is the current one: the anchor gives the last row's
  reading; the gap is `known`;
- across boots, the wall-clock distance when both that row's wall time and now are trusted
  (below); the gap is `known`;
- otherwise, or when the distance is ≤ 0, `d` = 1 and the gap is `unknown`.

When `mark + 1` wins over a known `last + d` (after a crash, which left a reservation), the
index overstates the gap by at most the reservation; that only ages old rows out of the
windows sooner and never shows a level as more recent than it is, so the gap stays `known`.
Retention stays by row count.

**Wall time as annotation.** Each row keeps `start_ns` (and `start_utc`) as read, and a
`clock` column naming the time bases it rests on: `synced` (the OS held the clock
synchronised; the RTC not seen to agree), `synced_rtc` (synchronised, and the RTC vouched
for it, *Clock trust*: both bases), `unsynced` (neither), `rtc` (the RTC
alone, *Clock trust*), `derived` (re-stamped from a synchronised time) or `not_stated` (the OS
says nothing: macOS, Windows, a failed `adjtimex`; a desktop OS keeps its clock by network
time without saying so, so it counts as synchronised). When the clock becomes synchronised
during a run, the rows of that run logged `unsynced` or `rtc` are re-stamped from the
boot-clock distance to the sync point and marked `derived`: an RTC's time is off by however
far it drifted, which the synchronisation steps out, so kept as read the run's times would
jump (backwards when the RTC ran fast); the count back on the audio clock is as good as the
crystal the RTC runs on.

**Clock trust.** One notion decides the `clock` column and the band period: the trust,
`ClockTrust::of(Clocks.system, Clocks.rtc)` (derived on both sides, not sent). `synced` while
the OS holds the clock synchronised or states nothing. A meter without network has no
synchronised clock, but the kernel set it from a battery-backed RTC at boot, which kept the
time through the power cut: `rtc` while the clock is unsynced and the RTC vouches for it. Of
several RTCs only the one the kernel set the clock from (`hctosys` 1), else the
lowest-numbered, is read: a SoC's volatile RTC is set from the system clock and agrees by
construction. The RTC is read at start and every 60 s (`Clocks.rtc`: `absent`, `invalid`,
`disagrees{by_s}`, `valid`, `not_read` on macOS and Windows), against the wall and boot
clocks sampled together just before the read; its time reads only while its chip kept it
(Linux `/sys/class/rtc/rtc<N>/since_epoch`: a driver refuses the read while its chip says it
lost power).

*The vouch.* The RTC vouches for the clock when the two are compared and agree within 2 s:
at start, and again after a step. A daemon started again on the same boot (a crash, a unit
restart, a deploy) takes over the vouch an earlier one made: it is kept in the runtime
directory (`rtc-vouch.json`, versioned: the boot's id, the wall clock minus the boot clock at
the vouch, the boot clock's moment of it), taken over when the boot's id is this boot's and
the wall clock has not moved against the boot clock by more than 2 s since (a step while no
daemon ran is a step); a file of another boot, unreadable or malformed is ignored and the RTC
compared afresh. From then on what keeps the clock right is its own
continuity, held against the boot clock: a step is the wall clock moving more than 2 s
against the boot clock since the vouch (both count the same kernel time, which the discipline
daemon steers alike, so nothing else moves them apart). Without network the system clock
(the SoC's crystal) and the RTC (its own) drift apart, 30–50 ppm being usual, more than 2 s
after half a day; that drift is not the clock going wrong, so a later reading stays `valid`
while it is within 2 s plus 100 ppm of the time since the vouch (twice a crystal's usual
±50 ppm). Beyond that the RTC stopped, jumped or runs far off: `disagrees`, and the vouch
ends. A reading within 2 s vouches afresh. A read that gives no time mid-boot publishes
`invalid`, and the trust is `unknown` while it does (the published state is what was read,
and the next boot will not be vouched for by that RTC anyway); the vouch itself stays, since
the clock is as continuous as before, so a later reading within the bound is `valid` again,
the clock not stepped meanwhile. A step ends the vouch: every reading of the trust checks
for it, so log rows see it at their next second; the control thread checks at its clock tick
(every 5 s, later while an RTC read hangs) and then reads the RTC again before it publishes
the clocks: agreeing within 2 s (both set together), it vouches again; else it shows as
`disagrees` and vouches for nothing until it agrees. So a published `valid` covers a stepped
clock for at most one clock tick, and the trust needs no field of its own. Otherwise
`unknown`.

**Gap across a reboot.** Two wall times measure a distance only on one time base: the last
row's `clock` and the new run's share the synchronised clock (`synced`, `synced_rtc`,
`derived`, `not_stated` at both ends) or the RTC (`rtc` or `synced_rtc` before the cut, `rtc`
after it). After the cut the RTC counts only alone: a boot synchronised before the daemon's
first row may have stepped its clock and had the kernel write it to the RTC, so a later
`synced_rtc` rests on the synchronisation, and its RTC is not the one that kept the time
across the cut. The gap by the last row's `clock` (rows) and the new run's (columns):

| last row \ new run | `synced`, `derived`, `not_stated` | `synced_rtc` | `rtc` | `unsynced` |
|---|---|---|---|---|
| `synced`, `derived`, `not_stated` | known | known | unknown | unknown |
| `synced_rtc` | known | known | known | unknown |
| `rtc` | unknown | unknown | known | unknown |
| `unsynced` | unknown | unknown | unknown | unknown |

So `rtc` → `rtc` (the standalone meter), synchronised → synchronised, and `synced_rtc` → `rtc`
(a cabled meter: it boots on the RTC's time, NTP syncs it minutes later with the RTC
agreeing, the power is cut, the next boot starts on the RTC again) are `known`; `synced` →
`rtc` and `rtc` → `synced` or `synced_rtc` are not: the two times rest on clocks that can be
any distance apart, so a gap measured across them could be short and leave old seconds in a
window. The evidence is the row's own `clock`, where the reboot's gap is decided from (the
last row before the cut); the `.mark` beside the log has a version of its own and no part
in it. A known gap is what it always was: unmeasured slots, never silence; a window over it
is incomplete, one shorter than it empty.

A gap measured on the RTC is off by what the RTC and the two boots' clocks allow: the drift
of the system clock against the RTC over the boot before the cut, which the vouch bounds
(2 s plus 100 ppm of the time since the RTC last vouched afresh), the next boot's own fresh
vouch (its clock within 2 s of the RTC), and the RTC's whole seconds (±0.5 s): about 4.5 s
plus 100 ppm of that time (13 s after a day's uptime at the bound, about 8 s at a typical
40 ppm). What remains undetectable: the RTC's drift over the cut, and over every
unsynchronised boot since it last agreed with a synchronised clock (tens of ppm, a minute or
so a month); an RTC set to a wrong time together with the system clock while the daemon was
down, which then agree and are trusted; an RTC that stopped in the minute between its last
read and the cut (the gap comes out short by up to about 70 s), or over the cut without its
chip flagging the lost time (short by however long it stood); and a clock synchronised and
stepped while no rows were logged, the kernel rewriting the RTC from it, before an
unsynchronised next boot: the last row's `rtc` time and the next boot's rest on an RTC set
anew in between, so the known gap is off by the RTC's error before it was set. A time behind the last row's is no distance at all (`unknown`), never
a negative or zero gap. A wall-clock step in a run changes the annotation of later rows
only. Rows re-stamped this way were already served as `unsynced` or `rtc` under the same
`started_at`: a client that holds such rows of a run and is served a `synced`, `synced_rtc`
or `derived` row of that run fetches the run again.

**Windows.** Rolling windows rebuild from the rows whose index lies within the window before
the current index, never across an unknown gap: after a power cut with an unset clock the
windows start over from the first second of the new run. A stream reopen in the same process
(device recovery, configuration change) is a known gap of the boot-clock seconds it took, so
the windows carry over it as they do today, and a suspend ages them by its length. A rebuilt
window never presents a level of unknown age as recent, which is what keeps a standalone
meter from showing a stuck value after a cut. Peak judgement on restart takes the newest
`PEAK_HOLD_S` indices under the same rule.

**Zone.** `Rig` gains `zone: TimeZone`, where `TimeZone` is `{name: Option<String>,
utc_offset_s: i32}`, read from the OS only: the IANA name when the host has one, nil when the
OS gives only an offset (a POSIX `TZ` rule), and the offset in force now. The daemon reads it
at start and once a minute, and commits `rig` when either part changed (a DST change, a host
reconfigured). Both CSV headers gain `# zone: <name or ±hh:mm>`, the offset the one in force
when the log started (a name reads every row right; an offset only the rows before the next
change); band log rows gain
`utc_offset_s`, so a logged `period` can be checked afterwards. Re-stamping a row to
`derived` does not re-judge its `period` or change its `utc_offset_s`.

**Band period without a trusted clock.** Day and night limits are judged in that zone by the
clock as it stands, except while the clock's trust is `unknown`. Then the time of day is not
known: a meter with no RTC and no network, cut every night, restarts its clock from
`fake-hwclock`'s last save and falls behind by each night's off time. In that state the band
period and its limit verdict read "can't tell", in the rows (`period` empty,
`BandLogRow.period` and the band frame meta's `period` / `period_after_horizon` nil) and on
the meter; the levels are logged and shown as ever. Rows re-stamped to `derived` keep their
"can't tell".

**Columns.** SPL log v4 (v3 without `rtc` and `synced_rtc` in `clock`; `tools/proto-next/convert.py --logs`
converts a v3 log, and a band log v2, by writing a copy with the new first line and
replacing the old file with it):
`second,run,start_utc,start_ns,clock,gap,measured_s,unit,laeq_1s,lceq_1s,lzeq_1s,lcpeak_1s,lafmax_1s,sensitivity_db,position_db,position_peak_db`
where `gap` is `known` or `unknown` on a run's first row and empty on the others, with
headers `# ac2 spl log v4`, `# meas`, `# name`, `# input`, `# mic`, `# zone` and `# started:
<utc>`. Band log v3 adds the same `second`, `run`, `clock` and `gap` columns, and
`utc_offset_s` before `period`.

**Wire.** `SplLogRow` gains `second: u64`, `run: u32`, `clock: LogClock` (`synced`,
`synced_rtc`, `unsynced`, `rtc`, `derived`, `not_stated`), `gap: Option<LogGap>` (`known`, `unknown`);
the band log's wire row `BandLogSecond` (the file's row is `ac2_traces::band_log::BandLogRow`,
which gains the same) the same plus `utc_offset_s: i32`, and its `period` becomes
`Option<BandPeriod>` (nil: can't tell). `SplLogPage` gains `started_at: WallNs`, so a
downloader that sees it change mid-download restarts. `HistorySpan::Range` takes `from: u64,
to: u64` as second indices and keeps `step_s`; its buckets are the whole multiples of `step_s`
on the index (`second / step_s`), not on Unix time. `SplHistory` gains `second: Vec<u64>`
beside `at`, and `log_start` / `log_until` become `first_second` / `last_second:
Option<u64>` with the wall annotations beside them. `spl.history_get` has one cap,
`SplHistory::MAX_POINTS = 14 400`, for `Newest.seconds` and for a range's bucket count, and
refuses (`invalid`) above it; `MAX_SECONDS` goes (built in `pn-big`).

**Salvage.** `file.salvage` also reads `spl/*.csv` and `*.bands.csv` of the current log
versions in a session of another format version. Each recovered log becomes a stopped SPL
measurement of session scope, named `<name> (salvaged)`, default configuration on the
logged input, holding the log as its current log. `Salvage` gains `spl_logs: Vec<MeasId>`;
a log of another version is reported in `refused` and stays on disk as plain CSV.

Decided in `pn-logs`:
- **Mark file.** `<log>.mark` is the SPL log's file name plus `.mark` (`spl/<gen>-<meas>.csv.mark`),
  JSON `{format: "ac2-log-mark", version: 1, highest_run, anchor: {boot_id, run, second,
  boot_ms}}`, `boot_ms` in ms where second `second` ends, so a restart on the same boot
  leaves out the whole seconds since that end. The band log shares it (its rows carry the SPL log's keys). A
  mark of another version reads as missing. When a compaction or `spl.log_new` moves the
  log to a new file, the mark is written beside the new file and the old one removed, so a
  mark never lies beside a file it does not bound.
- **Held rows only with a write thread.** A run's first rows wait for its anchor only while
  a write thread keeps the log on disk (the autosave or a rig log directory); a daemon
  without one has nothing a power cut could replay, and serves at once.
- **Can't tell on the wire.** `LeqJudgement` gains `cant_tell`, and `leq_flags` `CANT_TELL`
  128 (with `LIMIT`), so a band frame says it without a new field. It applies to a window
  with a `day_offset`, and to the predicted LAeq when its day limit differs from its night
  one; a window with one limit for both is judged as ever. OSC sends it as `fault`.
- **History buckets.** A bucket's point is keyed by its newest second (`second[k]`, its
  `at[k]` that second's end); `log_start` / `log_until` stay beside `first_second` /
  `last_second` as their wall annotations. A range is inclusive (`from ..= to`); `to <
  from` is `invalid`; the point count is `to / step_s − from / step_s + 1`.
- **Old-version logs at start.** Moved whole into `<autosave>.old-version-files/` as
  `<file>.v<N>-<time>` (`ac2_paths::set_aside_as`), reported in `rig.damaged_files` with
  the reason "… as plain CSV of its own version; the meter starts a new log". A loaded
  session with one is `unsupported`. The converter converts no log: §*Versions and deploy*
  says none (inside sessions).
- **Band row offset.** A band row's `utc_offset_s` beyond ±18 h is damage.
- **Salvage pairing.** The other version's manifest is not read, so `file.salvage` pairs a
  log with its band log and mark by file name. The CLI's local salvage (`ac2 session salvage
  <folder>`, which rebuilds measurements setting by setting over commands) still reports
  logs as not restored: no command loads a log into a meter, and a session of another
  format version holds logs of another log version anyway.
- **The app's history strip** stays on wall time for drawing and asks ranges by index,
  mapping a wall time to an index from the newest second it holds.

### 8. Local pair on ipc everywhere

`Listen::default_local` returns `ipc://<runtime dir>/ctrl.sock` and `data.sock` on every
platform; `LOCAL_PORT` goes, and with it the network port check's guard of the local ports
(`check_port` refuses only 0 and 65535; the app's port field no longer refuses 47822/47823).
`Listen::validate` refuses any local endpoint that is not `ipc://`, and a lock file naming
TCP endpoints is no daemon to the app. There is no second local transport and no fallback.

- **Runtime directory.** `ac2_paths::runtime_dir`: `$AC2_RUNTIME_DIR`; on Windows
  `%LOCALAPPDATA%\ac2\run` (the `directories` crate's `data_local_dir`); elsewhere
  `$XDG_RUNTIME_DIR/ac2`, else `<temp>/ac2-<user>`. The lock, pid and endpoints files lie
  beside the sockets on every OS.
- **Protection** (`ac2_paths::socket_dir`, checked by the daemon before it binds and by a
  client before it connects). Unix: the directory is the user's own, not a link, mode 700
  (made so if the daemon creates it). Windows: the directory is not a reparse point (link or
  junction) and its canonical path starts with the canonical `%LOCALAPPDATA%`. The basis:
  the user profile's ACL, inherited by everything under it, grants only the user, SYSTEM
  and Administrators; Windows' AF_UNIX checks write access to the socket file on `connect`
  and to the directory on `bind`. The daemon neither sets nor reads an ACL (no Win32 binding
  in the workspace), so `AC2_RUNTIME_DIR` on Windows must lie under `%LOCALAPPDATA%` too.
- **Path length.** `sun_path` is 108 bytes on Linux and Windows, 104 on macOS; a socket
  path of more than 107 (103) bytes is refused by name, with the advice to set
  `AC2_RUNTIME_DIR`, before anything binds or connects. No abstract addresses, no autobind.
- **Stale socket.** libzmq's ipc listener unlinks the path before it binds, so a socket file
  left by a daemon that died is replaced. A second daemon is kept out by the instance lock
  (`ac2d.lock`), not by the socket. libzmq leaves the file when the socket closes, so the
  daemon removes its two socket files once its io thread has closed them.
- **Tests across a network.** The e2e link tests that freeze a half-open connection relay
  the daemon's network pair (CURVE on loopback), since the local pair has no TCP to relay.
- **libzmq.** `ac2-zmq`'s build defines `ZMQ_HAVE_IPC` for MSVC targets, so a failed
  `afunix.h` probe in `zeromq-src` 0.3.6 fails the build instead of shipping a libzmq that
  refuses `ipc://`; `ZMQ_HAVE_STRUCT_SOCKADDR_UN` `zeromq-src` defines for Windows itself.
  `links_libzmq_4_3_5_with_curve` asserts `libzmq_has("ipc")` on every platform. With ipc
  on, libzmq's own signaler pairs on Windows use AF_UNIX in the temp directory (TCP if that
  fails); that is internal to the process. `windows-gnu` cannot build it: libzmq includes
  `afunix.h` only under `_MSC_VER`; nothing builds `ac2-zmq` for that target.
- **Floor.** Windows 10 1803 (AF_UNIX).
- **Daemons apart from the user's.** `Listen::apart()` (tests, embedded daemons) names
  socket files by process and count in `<temp>/ac2-apart-<user>`; the app's simulated rig
  binds `<runtime dir>/sim-<pid>-ctrl.sock` and `-data.sock`.
- **Wine.** The Wine runs (`tools/wine-asio`) do not run the daemon; whether Wine's AF_UNIX
  serves libzmq is untried (open).

### 9. Mechanical and small changes

| old | new | crates |
|---|---|---|
| `session.devices`, `.preview`, `.preview_stop`, `.control_panel`, `.detect_loopback`, `.open`, `.close`, `.status`, `.inputs`, `.outputs`, `.replay` | `stream.*` (same suffixes) | proto, ac2d, client, cli, ui, e2e, tools/protocol |
| `State.session`, event kind `session`, `Session`, `SessionConfig`, `SessionEpoch`, `session_epoch` (header, welcome, snapshot) | `State.stream`, `stream`, `Stream`, `StreamConfig`, `StreamEpoch`, `stream_epoch` | same + traces (sidecar) |
| `StandingSession`, `StandingRig.session`, `CantTellReason::NoSession` (`no_session`), `SourceSession`, `SourceState.session`, `RemoteAudio::NoSession` (`RemoteInputStatus.audio` `no_session`) | `StandingStream`, `StandingRig.stream`, `NoStream` (`no_stream`), `SourceStream`, `SourceState.stream`, `RemoteAudio::NoStream` (`no_stream`): one thing, one name | proto, ac2d, scene, ui, cli |
| frame kinds `session_levels`, `session_gonio`; topics `session/levels`, `session/gonio`, `session/preview`, prefix `session/` | `stream_levels`, `stream_gonio`; `stream/levels`, `stream/gonio`, `stream/preview` (the `stream/` input-meters prefix covers the dialog preview), `stream/` | proto, ac2d, client, ui, plot |
| `Result` as `{"Ok"}` / `{"Err"}` | `{"ok"}` / `{"err"}` (snake_case); `CtrlError::MissingVersion` never reaches the wire: a request without `v` is answered `version_mismatch` | proto, tools/protocol |
| tag keys `kind` (`InputKind`, `Surface`), `state` (`Recovery`), `shape` (`TargetCurve`), `status` (`BandTransferBand`) | `type` | proto, traces, ac2d (calstore, plans), ui |
| `TraceEdit.color` | `colour` | proto, ui, cli |
| `cal.spl.input`, `cal.spl_electrical.input`, `cal.curve_import.input` | `channel: u16` (every `cal.*` names the input by `channel`, as `CalKey`; the `ac2 cal` flags follow as `--channel`, lead ruling in `pn-roles`; `meas`, `spl` and `levels` keep `--input`, whose wire fields are not `channel`) | proto, ac2d, cli, ui |
| `rig.unpair.rig` | `rig_id: RigId` | proto, ac2d, cli, ui |
| `server.authorize`, `server.revoke` | `auth.authorize`, `auth.revoke` (the CLI follows as `ac2 auth add / role / remove / list`, lead ruling in `pn-roles`; `ac2 server` keeps `info` and `network`) | proto, ac2d, cli, ui |
| `rig.monitor_start {base, on}` | `rig.monitor_at_start {base, on}` | proto, ac2d, cli, ui |
| `sample_rate: Hz` / `u32` (sweep info, `ir` meta, dynamics, trace, sidecar), `BinsMeta.rate`, `AudioHeader.rate` (`audio/<channel>`), `EqRealisation::Digital.rate`, `EqShape::Biquad.rate` | `sample_rate_hz`; trace export v7, whose reader takes a v6-or-older JSON header line's `sample_rate` / `lo` / `hi` as `sample_rate_hz` / `lo_hz` / `hi_hz` (open question 1) | proto, traces, ac2d, ui, scene |
| `AlignBand.lo/hi`, `FreqRange.lo/hi`, `BinRange.lo/hi` | `lo_hz`, `hi_hz` (`LevelRange.lo/hi`, a dB axis of the layout, and `MicCurveRef.f_lo/f_hi` stay) | proto, core conv, ui, scene |
| `NotLockedReason::OtherRate {theirs, ours}` | `{theirs_hz, ours_hz}` | proto, ac2d, scene |
| `sim` event setting `State.sim_map` | event kind `sim_map: Option<SimState>` (`State::set_sim` goes) | proto, ac2d, client |
| delta header `…, crc, meta` | `…, config_rev, config_applied_at, …, meta, crc` (§6); `pn-shapes` swaps the tail to `meta, crc`, `pn-frames` adds the stamp fields | proto, tools/protocol |
| `RigPeer.data` | dropped; data endpoint is ctrl port + 1 (`RigPeer::data_endpoint`; `rig.pair` refuses a `ctrl` that is not `tcp://host:port` with port 1 … 65534) | proto, ac2d, ui, cli, rig.json |
| `trace.get` dynamics envelopes as points | parallel `f32` arrays as `dynamics.envelope`: `DynamicsData.envelopes` per input, per step a `DynamicsEdges {start, end}` of `DynamicsEdgeCurve`; `DynamicsPoint` and `DynamicsEdge` go; the CSV export keeps its envelope table | proto, ac2d, traces |
| `ErrorDetail::Version {daemon, client}` | dropped (the refusal's own `v` is the daemon's version); client decode of it dropped | proto, client |
| `stream.detect_loopback.level: Dbfs \| nil` | `level: Dbfs` | proto, ac2d, cli, ui |
| `sim.run` / `sim.fit` busy `invalid` | `refused` | ac2d |
| `#[serde(default)]` on `CalEntry.loading`, `PaneLayout.levels`, `.plates` | required | proto |
| `ppm`, `max` declared `dbfs` under loudness ballistics | `dbtp` (§6) | ac2d jobs/meters |
| `WallNs`, `RigId`, `GridId` in JSON files | decimal strings when `is_human_readable()`, integers in msgpack (`units::dec_u64`); the JSON reader also takes an integer, because serde hands a msgpack value inside an internally tagged enum over through its buffered content, which reports itself human-readable; sample indices and frame counts stay numbers (2^53 samples are centuries of audio) | proto units |
| run `number` = highest stored + 1 | per-measurement `next_run: u32` in the session file, never lowered: ac2d keeps it per measurement (not on the wire), every stored run raises it past its number, a deleted run does not lower it; a load takes the file's value, raised past any run the file stores | ac2d, traces |
| loopback burst: no state | a `generator` event as it starts, `firing` true for its length, `last_action.action = loopback_burst` (new `GenAction::LoopbackBurst`); `firing` false after | proto, ac2d, ui |
| a stream reopen silently ends a recording | the reply of the command that caused it carries warning `recording_ended {recording: RecordingRef}` (`file.load`, `file.new`, `stream.open`, `stream.close`) | proto, ac2d, cli, ui |
| `DmxSet {channel, value}` | `+ snap: bool` (jump, no fade) | proto, ac2d artnet, ui |
| `artnet.test` blanks other channels | merged over the cue frame, highest wins | ac2d artnet |
| `cal.line` refuses outside +4 … +30 dBu | refuses outside −40 … +50 dBu; warning `line_level_unusual {full_scale: Dbu}` outside +4 … +30 | proto, ac2d, ui |
| — | `rec.delete`, `file.delete`, `file.rename`, `file.upload_abort` (§5) | proto, ac2d, cli, ui |
| — | one `MAX_POINTS` (§7) | proto, ac2d |

The envelope discriminators stay: `op` / `args` on a command, `kind` on an event and a frame.
They name the message, not a variant of a data type.

Decided in `pn-misc`:
- **Two level types.** `DmxSet {channel, value, snap}` is a cue state's level only (stored in
  `rig.json` and sessions with the cues). A level with nothing to say about fading is
  `DmxLevel {channel, value}`: `rig.dmx` (what the cues make) and `artnet.test.channels` (a
  test frame always jumps). Text: `12=255!` is a snap; a `!` in a test frame is refused.
- **Snap under HTP.** A channel jumps when a set at its winning level snaps; at a tie, one
  snapping set is enough. A cue change whose changed channels all snap is one frame, no
  fade; otherwise the snapping channels go out at once and the rest fade.
- **Test merge.** The test frame is the cue frame (the fade's goal, not the step on the
  wire) with each listed channel raised to its test level.
- **Line range.** Refused outside −40 … +50 dBu (`LINE_DBU_FS_ACCEPTED`), warned outside
  +4 … +30 (`LINE_DBU_FS_USUAL`). A millivolt slip from a mid-range interface (+22 dBu →
  −38) now lands in the warning, not the refusal; volts are still bounded 1 mV … 100 V.
- **Burst as generator state.** The burst's event sets `settings` to the burst (pink, its
  level, 100 Hz – 10 kHz fourth order, `outputs: [output]`, the low-pass as at 48 kHz),
  as a sweep shows its sweep; the operator's earlier generator settings are not kept.
  `firing` goes false once every burst sample has been rendered (the listening tail after
  it is not sound), with `last_action` left at `loopback_burst`; no `stop` audit. `gen.stop`
  counts a detection as something to stop and cuts it (the reply is `refused`, the cut
  message naming `gen.stop`).
- **Which replies warn `recording_ended`.** Any synchronous command but `rec.stop` that ends
  the recording, and a file job's reply (`file.load`, `file.new`, `file.recover`) — so
  `stream.replay` and `file.recover` too. The warning rides a refusal as well (a
  `stream.open` that closed the old stream, then failed), so `Reply.warnings` is no longer
  "on success only". `RecordingRef` is `name` (the stem). A reopen the daemon makes on its
  own (device change, recovery) answers no request and warns nobody; the recording's
  `RecordingEnd` says it.

## Outside this bump

These change nothing on the wire or in a stored format and land on their own branches:

- **Dedup (L-03).** Pure reads are not stored; the reply of a mutation and of a read that
  acts is (`retry` in `control/request.rs`). `pn-edit` turns that into `is_read` (§2).
- **Oversize events (L-02, events).** An event over `MAX_EVENT_BYTES` is not sent; every
  event connection is sent `resync_required` ahead of its next event, credit answer or
  keepalive; §4 adds that its rev is not replayable.
- **Event byte bound (L-10).** Events kept for replay are bounded by bytes as well as count;
  a `state.since` reaching past what the bound kept answers `resync_required`, as for count.
- **`ZMQ_MAXMSGSIZE` and the epoch (L-12).** Every socket sets `ZMQ_MAXMSGSIZE` to its
  message bound; the stream epoch is incremented checked, and a session whose traces
  record an epoch at or past half the range refuses to load.
- **Runtime directory (T-02, Unix).** `Instance::lock` creates the directory, sets it to 0700
  itself, then `lstat`s it: a directory, not a symlink, owned by the effective uid, no group
  or other bits. The daemon refuses to start only when it cannot set the mode or the
  directory is not the user's, so a systemd `RuntimeDirectory=` created at 0755 still starts.
  `ac2-client` and the app's spawner checking the same before connecting is still to do,
  on that branch. Deploy check per host
  anyway: units that create the directory set `RuntimeDirectoryMode=0700`.
- **T-04** a `SessionRef.path` is mirrored to other clients as its base name only; **T-07**
  network off stops a network client's stimulus at once; **D-05** a client resends on `ka`
  silence; **`meas.create`** checks the name as `meas.update` does.
- **S-11.** Device open, enumeration, preview and the reopen after a file load run off the
  ctrl loop; their reply follows when the work ends, and leases keep being refreshed.
- **Art-Net and sACN (Q-01).** Art-Net binds UDP 6454 and answers ArtPoll; sACN (E1.31)
  output beside it. Its wire part (a target type and its command) goes in the PROTO of that
  branch, not this one.
- **ISO 226:2023 (Q-06).** Equal-loudness contours from Table 1 and Formula (1); valid to
  90 phon up to 4 kHz and 80 phon from 5 kHz, informative above.

## Implementation order

One integration branch, `proto-next`, takes each feature branch in turn; each is built and
tested alone (quick tier) before the next starts. The first branch bumps `PROTO_VERSION` to
106; later branches refresh `fixtures/protocol/WIRE_LOCK` under 106. Each stored format is
bumped once (table below), by the first branch that changes its shape; a later branch that
changes it again does so under the same number and extends the converter. Nothing deploys
until the last has landed.

1. `pn-stream`: `session.*` to `stream.*` alone (largest diff, no logic), with the standing
   names (`StandingSession`, `NoSession`, `SourceSession`); `jobs/meters.rs` builds both the `stream_levels`
   and the `source_levels` meta.
2. `pn-names`: the pure renames of §9 (tag keys, `colour`, `channel`, `rig_id`, `auth.*`,
   `rig.monitor_at_start`, unit suffixes with `OtherRate`'s `theirs_hz` / `ours_hz`,
   snake_case `Result`). `TransferResolution` is
   already tagged `type`, and the `sample_rate_hz` of `SourceLevelsMeta` and the standing
   entries already carry the suffix; `BinsMeta.rate` joins the sample-rate renames.
3. `pn-shapes`: the §9 rows that change a shape but not frames or files: `sim_map`, dynamics
   envelopes as arrays, `RigPeer`, the `Version` detail, required `level`, busy `refused`,
   required `serde` fields.
4. `pn-files`: string integers in JSON files and `next_run`. Every file it touches was
   already bumped by an earlier step (session 50, rig.json 12, sidecar 4, calibration store
   5, trace export v7) and changes shape under that number; the converter writes rig ids
   and calibration times as strings. CLI `--json` output and the recorded daemon fixtures
   follow, being JSON.
5. `pn-edit`: §1, §2 (`edit_rev`, delay entity, `expect_rev` gone, `eq put` base); bins
   frames take the `tf` stamp already, so they follow without a change of their own.
6. `pn-roles`: §3 (needs the `auth.*` names of 2). The data socket's rig gate already
   keeps `source/levels` and `audio/<channel>` from every non-rig, a viewer included.
   Lead rulings taken with it: the CLI's client-key commands move to `ac2 auth add / role /
   remove / list` (no `ac2 server authorize` kept), and the `ac2 cal` flags whose wire field
   is `channel` are `--channel` (no `--input` kept).
7. `pn-ipc`: §8 (done); then an all-OS CI run (`-f all_os=true`) and the Wine AF_UNIX proof.
8. `pn-big`: §4 and the one history cap; snapshot transfers exempt from `MAX_TRANSFERS`
   (done). The history cap of §7 (`SplHistory::MAX_POINTS = 14 400` for both spans,
   `newest` above it `invalid`, `MAX_SECONDS` gone) is built here, ahead of the rest of §7:
   `newest {seconds}` returned `seconds + 1` points (both ends of the span kept), so it
   returns exactly `seconds` now and 14 400 fits the cap.
9. `pn-spool`: §5; then an all-OS CI run for the free-space query per OS.
10. `pn-frames`: §6 with the `dbtp` tagging and the delta header,
    `crates/ac2d/tests/wire_size.rs` rerun. `PerFrame` (now `frame/per_frame.rs`) carries
    `bins` and `source_levels` and its match is exhaustive; this step adds `delay` /
    `nudged` to `bins` and gives `source_levels` the levels arrays (done).
11. `pn-logs`: §7; then an all-OS CI run for the boot clock, boot id, RTC, zone and
    `adjtimex` code per OS.
12. `pn-misc`: `DmxSet.snap`, the `artnet.test` merge, the `cal.line` range, the loopback
    burst event, `recording_ended`.

## Versions and deploy

Every serde writer of the workspace was walked; stored formats that change shape:

| format | from → to | why | deploy action |
|---|---|---|---|
| `PROTO_VERSION` | 105 → 106 | everything above | daemon, CLI, apps together |
| session format (`ac2-traces::session::VERSION`) | 49 → 50 | stream names, tag keys, `lo_hz` / `hi_hz`, `sample_rate_hz`, `next_run`, string integers, log versions and marks | autosave of 49 set aside at start (its logs stay plain CSV); save or export first; old saved sessions reach 106 by `file.salvage` |
| `working.json` (autosave folder) | unversioned | `saved_at`, `replaced_at` as strings | set aside with its autosave |
| rig meter logs (`rig_logs`) | session format 49 → 50 | as the session | not read back; the meters start new logs, old CSV stays on disk |
| raw capture sidecar | 3 → 4 | stream names, `sample_rate_hz`, string integers, measurement without `delay`, initial `delays`, `TimelineChange::Delay` (§1) | old captures not replayed; keep the WAV |
| raw capture sidecar (PROTO 107, `docs/design/tracked-clocks.md`) | 4 → 5 | `remote_timing` | converter (`--recordings`: each remote channel placed `exact` from frame 0; 3 refused) |
| SPL log | v2 → v3 | §7 | none (inside sessions) |
| band log | v1 → v2 | §7 | none (inside sessions) |
| calibration store | 4 → 5 | `InputKind` tag, string `calibrated_at` and `imported_at`, required `loading` | converter (adds `loading` where missing, writes the times as strings) |
| rig settings (`rig.json`) | 11 → 12 | `RigPeer`, `DmxSet.snap`, stream config names, tag keys, unit suffixes, required layout fields, string integers | converter |
| rig settings (`rig.json`, PROTO 107) | 12 → 13 | `sacn_target` | converter (`--rig`: `sacn_target` `null`) |
| rig settings (`rig.json`, PROTO 108) | 13 → 14 | a rig meter's `config.stimulus` | converter (`--rig`: `stimulus` `null`) |
| rig settings (`rig.json`, PROTO 109) | 14 → 15 | a pane layout's `sweep_reference`, `sweep_peaks`, `min_max` and `display` (phase view, coherence placement, distortion unit, IR axes, Leq layout, legend hidden); the `spectrum_spectrograph` view gone | converter (`--rig`: `sweep_reference` `true`, `sweep_peaks` `false`, `min_max` `false`, `display` a new pane's (wrapped, coherence in its pane, dB, whole IR at −60 … 3 dB, Leq columns, legend shown), `spectrum_spectrograph` → `spectrum`) |
| session format (PROTO 109) | 51 → 52 | a pane layout as in `rig.json` 15 | autosave of 51 set aside at start; `ac2 session salvage` reads it whole (split view → curve view) |
| rig settings (`rig.json`, PROTO 110) | 15 → 16 | a pane layout's `display.freq_hz` (the frequency axis) | converter (`--rig`: `freq_hz` `null`, the home range) |
| session format (PROTO 110) | 52 → 53 | a measurement's `polarity`, `coherence_mask` and `phase_reference`; a pane layout as in `rig.json` 16 | autosave of 52 set aside at start; `ac2 session salvage` reads a 50, 51 or 52 one whole (live curves as measured, panes on the home range) |
| rig settings (`rig.json`, PROTO 111) | 16 → 17 | a rig meter's `visible` (its live curves shown or hidden, `meas.visible`) | converter (`--rig`: `visible` `true`) |
| session format (PROTO 111) | 53 → 54 | a measurement's `visible` | autosave of 53 set aside at start; `ac2 session salvage` reads a 50 to 53 one whole, shown (a 53 one with its polarity, coherence mask and phase reference) |
| authorized clients | grammar | role on every line (§3) | converter adds `operator` |
| plan files (`plans/*.json`) | unversioned → `version: 1` | `Surface` tag `type` | converter |
| trace export | v6 → v7 | sweep info, `ir` header and dynamics info carry `sample_rate_hz`, `lo_hz` / `hi_hz`, `type` tags; a `mic_curve` header's `imported_at` a string | none: older exports are refused (open question 1) |
| network settings | 2, unchanged | no affected type | — |
| `ui.toml` | unchanged | its own file types; rig ids already hex strings; PROTO 111: its `hidden` names are no longer read (hiding is the daemon's) | — |

CLI `--json` output and selftest reports follow the wire types and are not read back.

The next round adds `rtc` and `synced_rtc` to the logs' `clock` column (§7, *Clock trust*): SPL log v3 → v4
and band log v2 → v3. The logs are carried over, not set aside: `convert.py --logs <dir>`
rewrites each one's first line, streaming the rows into a new file that replaces it
atomically (every row keeps its clock; the `.mark` beside it has its own version and is
left alone), its original kept beside it as `<name>.v<old>-<time>` (a hard link, else a
synced copy renamed into that name), the name the autosave's sweep keeps forever. The
backup keeps the old inode alive, so each log is on disk twice until its backup is deleted
by hand, once the new daemon has run and every meter's log is seen to continue; a log
without room for its copy plus 64 MiB is refused with a message, the others converted, and
the run exits non-zero. It refuses to run while a daemon holds `ac2d.lock` in the runtime
directory its environment names, and holds that lock itself while it runs (making the file
when the runtime directory is empty after a reboot). The units are stopped before it and
started after it, and each is checked active afterwards: a daemon started while the
converter holds the lock exits as another running, which its unit counts as a clean exit.
The session format stays 50: a
session names its log files and holds neither a clock value nor a log version, and a
version-50 reader of either build refuses a log of the other version by its own first line.

At deploy every host stops and disables the old daemon, saves or exports what it wants to
keep, runs `tools/proto-next/convert.py` once as the daemon's user (it rewrites `rig.json`,
the calibration store, the authorized-clients file and the plan files, keeping each original
as `<name>.pre106`, and is deleted after the deploy: no reader of old shapes enters the
daemon), checks the unit's runtime directory (§8), then installs daemon, CLI and apps together, since no client speaks an older PROTO
and 106 both. A standalone meter's files are converted and synced before its new binary is in
place. The steps per host kind, verification, recovery and rollback are in
`docs/rigs/pupu.md`, *Deploying PROTO 106*; the 107 round's (rig settings, sidecars and logs
in one converter run) in *Deploying PROTO 107*.

## Open questions

1. **Trace export v6.** Decided: no reader for older exports; the reader reads v7 only and
   refuses any other version with `bad_header`.
2. **Re-stamping on disk.** Rows already appended to the autosave's log file before the sync
   keep `unsynced` there until the next whole write. Recommendation: accept it; the next
   generation carries `derived`.
3. **Zone name.** `chrono` gives no IANA name. Recommendation: `iana-time-zone`, already in
   `chrono`'s `clock` tree, as a direct dependency of `ac2d`.
4. **Salvaged logs as measurements.** The header holds no window configuration.
   Recommendation: default configuration, as §7; the operator re-applies limits to judge.
5. **Windows ipc.** Whether `zeromq-src` 0.3.6 compiles libzmq's Windows ipc path cleanly
   with the define, and the ipc tests pass on the Windows runner: the all-OS CI run of
   `pn-ipc` decides. The Wine AF_UNIX proof is still to do.
6. **Frame header name.** `config_rev` now covers the delay too. Recommendation: keep the
   name; the protocol text states the rule.
7. **`not_stated` as trusted** across boots. Recommendation: accept it; the alternative
   marks every restart on macOS and Windows `unknown`, and no meter runs there.
8. **A viewer's `gen.stop`.** Stopping the generator also aborts a running sweep or dynamics
   run and disarms the generator, for whoever sends it (§3). Recommendation: keep it; a
   viewer who hears sound it should not may end all of it, and the operator re-arms.

## Decided in review

1. **Where a daemon given no session directory saves.** `DaemonConfig::new` names no real
   directory: a daemon given none (the app's simulated rig, `ac2d --ephemeral`, every
   in-process test daemon) makes one of its own under the system temp dir, closed to other
   users, and removes it when it stops; one left by a killed daemon of the same user (its
   pid no longer running) is removed when the next such daemon starts. Only a daemon that keeps state (`ac2d` without
   `--ephemeral`) uses the user's session directory, so only it clears that directory's
   staging at start. An ephemeral daemon's log and audit trail stay in the log directory as
   `ac2d-sim.log` and `ac2d-sim-audit.log`, files of their own; it takes no lock, keeps no
   key, rig id, calibration store, rig settings, autosave, recordings or plans. No `ac2`
   command runs a daemon in its own process (`ac2 selftest duplex` opens the audio
   directly); the CLI's in-process daemons are its tests, which get the temp directory too.
2. **Rows held for an anchor the write thread never reports** (§7, a hung disk): at most
   600 per log (a reservation's length) are held; past that the oldest held row is dropped,
   its run's gap moving to the first row kept (an `unknown` gap to it whatever its run), and
   the log shows a gap there. When the anchor comes, rows held at or past its reservation
   wait on for a mark that covers the newest of them. Serving them
   without the anchor could hand a second out twice after a power cut; dropping never does.
   Live levels and the windows go on meanwhile; the drop is logged once per wait.
3. **A mark write that fails** reserves nothing: the reservation stored before stands, and
   the write is tried again 10 s on (not every second), until one is written.
4. **Windows after an unknown gap.** The floor below which no window reaches is restored
   with the log: the newest row whose gap is `unknown`. A restart that knows its own gap
   (same boot, trusted clocks) never makes a level from before an earlier unknown gap recent.
5. **The loopback burst** is cut by whatever stops the stimulus (`gen.stop`, a lease
   released, expired or taken over, the global maximum lowered, a session loaded), and a
   burst whose requester no longer holds the lease never shows as firing.
6. **A session half replaced by `file.import`** (a stop between parking the old one and
   renaming the new one in) is put back at the next start when its name is still free,
   whatever it holds. `file.import` replaces only a folder with a session manifest; a
   folder without one is refused with `conflict` even with `overwrite`.
7. **A delay set to the value it holds** moves neither its `rev` nor drops a stopped
   transfer's kept result.
8. **File names inside a session archive** follow the rule session names follow: no Windows
   device name, no `:`, no trailing dot or space (`ac2_archive::windows_device` is the one
   device-name rule), and no set-aside name (`<name>.damaged-<time>`, `.v<N>-<time>`):
   a save keeps such a file in the folder for the operator, so it is neither packed nor
   unpacked, and an archive carrying one is refused.
9. **The converter runs as the daemon's user.** It refuses any file another user owns
   (nothing written, no backup made), rather than rewriting it as itself: the rewritten file
   would be the runner's, and the daemon admits no network client while the
   authorized-clients file is another user's. Modes are kept, except that the
   authorized-clients file and its backup are always 600. Its check
   (`tools/proto-next/test_convert.py`, run by CI's protocol job) converts a file of every
   format it converts as the 105 daemon wrote them (`samples/old`) and compares with
   `samples/new`, which the 106 daemon loads whole (`ac2d` test `converted`).
10. **A band log's file name** is its SPL log's stem with `.bands.csv`, in the autosave as in
   a saved session, so `file.salvage` pairs them without the manifest; a band log without its
   SPL log is listed among the refused files.
11. **A viewer sees who did what.** §3 limits what a viewer may send and reads host paths as
   base names, but sets no rule on client names or peer endpoints in state: the generator
   owner, `last_action.client`, an edit's owner and `rig.peers` stay visible to a viewer, who
   is trusted to watch the rig. What §3 bounds per key, a key's data connections join: at
   most 8 at once (an app, a CLI command, reconnects whose old connection has not stalled
   out). A ninth takes the place of the key's connection heard from longest ago only when
   that one has said nothing for 5 s (a live client is heard at least every 3 s), so a
   reconnect gets in once its old connection fell quiet; while all 8 are live the ninth is
   refused (left unknown, sent nothing, warned once per key) rather than evicting a live one
   that would come back and evict another.
12. **A rejoin's `hello`** lost on the way (no reply, a transport error) is asked again
   500 ms after each failure until a welcome comes: the role the client shows is the
   welcome's, and a stale one must not stay. The first failure is logged. One the daemon
   answers with an error (a revoked key, a refusal) is not asked again: the client shows
   what it shows for a daemon that refuses it. The `hello` runs beside the sync task, which
   goes on applying events and keepalives while it waits.
13. **Stale socket files.** The daemon holding the instance lock removes the files at its own
   endpoints before it binds; the app removes a simulated rig's files once it killed the rig
   or saw it end, and at start removes those of every app (`sim-<pid>-…`) no longer running.
14. **A `TZ` value** (`Europe/Helsinki`, `EST5EDT`) is a zone name only when the zone
   database has a file of that name, as the C library reads `TZ`; else it is a rule, or
   names no zone (`Foo`), and the header gives the offset.

## Finding map

| id | section |
|---|---|
| S-04, S-06 | §2 |
| S-05, S-07 | §1 |
| T-01 | §3 |
| L-01, L-02 (replay) | §4 |
| L-06, L-08, T-05, L-09 | §5 |
| D-01, L-04, C-08e | §6 |
| F-01, F-02, F-03, L-11 | §7 |
| T-02 (Windows) | §8 |
| N-01 … N-12, N-15, S-08, D-06, C-05, F-04, F-07, Q-02, Q-03, Q-05, T-06, S-10 | §9 |
| L-02 (notice), L-03, L-10, L-12, T-02 (Unix), T-04, T-07, L-07, D-05, S-11, Q-01, Q-06, `meas.create` name | outside this bump |
