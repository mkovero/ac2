# ac2 protocol

Normative description of the wire protocol between `ac2d` and its clients. The Rust types
in `crates/ac2-proto` are the implementation; `crates/ac2-proto/tests/it/doc_parity.rs` checks
one direction, code to document: it fails when a name of a type it lists (the type's variants
and fields, one level deep) is missing here, and it checks `PROTO_VERSION`, `MAX_HEADER_BYTES`,
`MAX_N` and the log grid id. A name written here that the code lacks is not caught. Background: PLAN.md §6,
`docs/design/q2-q5-q6-protocol.md`, `docs/design/spike-zmq-curve.md`.

The protocol is transport-agnostic bytes. Under ZeroMQ, ctrl is DEALER ↔ ROUTER (one
message frame per request or reply) and data is DEALER ↔ ROUTER too: the client subscribes
and returns credit on its data DEALER, the daemon sends multipart frames, events and
keepalives to each connection as its credit allows (§5.8).

The local pair is `ipc://` (AF_UNIX) on every OS, Windows included; there is no local TCP.
Its sockets lie in the user's runtime directory: `$AC2_RUNTIME_DIR`, else
`$XDG_RUNTIME_DIR/ac2` (Linux), else `<temp>/ac2-<user>` (macOS), and on Windows
`%LOCALAPPDATA%\ac2\run`. That directory is the trust boundary, since whoever can enter it
can reach the daemon or put a socket in its place, so the daemon does not start, and a
client does not connect, through one that fails its OS's rule:

- Unix: a directory (not a link) of the user's own, mode 700.
- Windows: a directory (not a link or junction) whose real path lies under the user's
  `%LOCALAPPDATA%`. That folder's inherited ACL grants only the user, SYSTEM and
  Administrators, and an AF_UNIX connect needs write access to the socket file, so the
  location is the protection; the daemon sets no ACL of its own.

A socket path holds at most 107 bytes (103 on macOS), the size of `sun_path` less its
terminator; a longer one is refused by name before anything binds, with the advice to set
`AC2_RUNTIME_DIR` to a shorter directory. A directory not there yet is a daemon not running,
as a missing socket is; a client checks it once a daemon answered there. A socket file left
by a daemon that died is replaced at the next bind (libzmq removes it first), and a daemon
that stops in order removes its own; the instance lock (`ac2d.lock` beside the sockets),
not the socket, keeps a second daemon of the user's out.

## 1. Encoding rules

- Ctrl messages and events are **msgpack maps with named fields**; field order carries no
  meaning. Frame headers are the exception: **msgpack arrays**, positional (§5.3), since a
  frame goes out tens of times a second with a payload often smaller than its field names.
  Frame arrays are packed binary, not msgpack (§5.2).
- Unknown fields are refused everywhere (strict in both directions). Fields are never
  defaulted when missing, except that an absent optional field reads as `nil`.
- Enums are snake_case strings (`"db_spl"`) when they carry no data. Enums with data are
  maps tagged by `type` (`{"type": "pink"}`) unless stated otherwise. A
  variant without data of an enum tagged by `type` is `{type: x}` (`[x]` in a positional
  frame header).
- Physical quantities are floats (f64) in the unit their type names: `Hz`, `Seconds`, `Db`
  (ratio), `Dbfs` (0 dBFS = RMS of a full-scale sine), `Dbtp` (true peak re full scale),
  `Lufs` (programme loudness), `DbSpl`, `Dbu` (dB re 0.7746 V RMS), `Volts` (RMS),
  `MvPerPa` (mic sensitivity), `Ohms`, `Phon`, `Degrees`. Sample counts (`Samples`) are
  signed integers; sample indices and `WallNs` (Unix ns, daemon clock) are u64.
- `WallNs`, `RigId` and `GridId` use all 64 bits: u64 integers in msgpack, decimal strings
  (`"1790000000000000000"`, digits only) in every JSON file (§7) and JSON header line, so a
  reader whose JSON numbers are doubles (53 bits) cannot change them. Other integers in
  those files stay numbers.
- Indices on the wire (channels, inputs, outputs, steps, points) are zero-based except
  `DynamicsStatus.step` (1-based; 0 is before the first burst) and the 1-based indices in
  CSV files; counters (`repeat`, `pass`) and line numbers start at 1.
- Opaque bytes (`lease_token`, file content) are msgpack `bin`, never base64. A lease
  token is 16 bytes (u128, big-endian).
- Std `Result` values (the reply `result`) are `{"ok": …}` or `{"err": …}`.

## 2. Version and hello

`PROTO_VERSION = 162`. Every ctrl message of every version is a map containing `v` (u16) and
`id` (u64); that is the only layout fixed across versions. A receiver reads those two
fields first:

- `v` missing → refused as `version_mismatch`; it is never assumed.
- `v` ≠ own version → refused. The daemon answers with a reply at its own version whose
  `result` is `err{code: version_mismatch}` with no detail: the reply's `v` is the daemon's
  version. A client that receives a reply with another `v` treats it as the same refusal
  without decoding the body.
- There is no negotiation, no range of accepted versions and no compatibility layer.
- An envelope (`v`, `id`) that does not parse is dropped without a reply. An envelope that
  parses with a body that does not decode is answered `invalid`. A request without `id` is
  answered as id 0.
- A request of a client that is not an operator is judged by its command's name before its
  arguments are decoded: `refused` when its role may send no such command, whatever the
  arguments hold.
- A connection to the network pair has 5 s to finish its handshake (three round trips and a
  part of a fourth), then it is closed.

The first request on a connection is `hello` {`client`: string, the client software's
name: the daemon keeps at most 64 characters of it, an ellipsis last when cut, control and
bidirectional-format characters read as `?`}; its reply `welcome` carries `server` (`ac2d <version> (build <id>)`), `client_id`
(`ClientId`, a string: the identity the daemon bound to the connection: the ZAP User-Id under CURVE, otherwise a
daemon-assigned id), `daemon_incarnation`, `stream_epoch`, `rev`, `rig_id`, `name` and `role` (`ClientRole`,
§3.5: what this connection may send; `operator` for a local client).
A `hello` that is not the first request gets another `welcome`.

`rig_id` (u64, never 0) is the daemon's identity: random, made once and kept in a file
(`rig-id` in the ac2 config directory, 16 lowercase hex digits and a newline), the same across reconnects,
restarts, renames, address changes and a move between local and network mode, in every
mode. It is not the CURVE key, which a local daemon does not have. A file that cannot be
read is set aside (`damaged_files`, kind `rig_id`) and a new id made, so a client sees a
new rig, never takes it for another. An ephemeral daemon (`ac2d --ephemeral`, the app's
simulated rig) has a new id every start.
`name` is the rig's name (`ac2d --name`, default `ac2 on <hostname>`), display only and read anew on each connect; a network-mode
daemon advertises it over mDNS.

Frame headers carry `v` too; a frame at another version is refused.

## 3. Ctrl

### 3.1 Request and reply

```
Request { v: u16, id: u64, cmd: {op: "<name>", args?: {…}} }
Reply   { v: u16, id: u64, result: {"ok": {type: "<body>", value?: …}} | {"err": ProtoError},
          warnings: [Warning] }
ProtoError { code: ErrorCode, msg: string, detail: ErrorDetail | nil }
Warning { type: "<name>", … }
```

- `warnings` lists what a command did that the caller should know about (a failed
  `stream.open` may still have ended a recording); it is empty for almost every reply, and
  always present. `type` is one of
  `rig_monitor_blind` {meas: [MeasId]} (`stream.close` while rig measurements run),
  `rig_monitor_moved` {meas: [MeasId]} (`stream.open` of another backend or input device
  while they run), `recording_ended` {recording: RecordingRef} (the command closed or
  reopened the stream a recording was recording, which ended it: `stream.open`,
  `stream.close`, `stream.replay`, `file.load`, `file.new`, `file.recover`; never on
  `rec.stop`), `line_level_unusual` {full_scale: Dbu} (`cal.line` stored a full scale
  outside +4 … +30 dBu), `artnet_not_conforming` {from_port: u16, reason:
  `ArtnetBindFailure`} (`artnet.target` set a target while Art-Net's port 6454 could not be
  bound: frames go out from `from_port`, nodes that check the source port drop them, and
  polls go unanswered; `rig.artnet_socket` says the same), `artnet_universe_zero`
  (`artnet.target` set universe 0, which Art-Net 4 deprecates; the target is kept),
  `artnet_cannot_open` {os_error: str} (`artnet.target` set a target, or the same one again,
  but no Art-Net socket could be opened: nothing is sent; `rig.artnet_socket` is
  `cannot_open`),
  `dmx_send_failed` {output: `DmxOutput` (`artnet` \| `sacn`), error: str} (`artnet.test`
  sent its frame to the other output but not to this one), `output_source_added` {output:
  u16} (`file.load` or `file.recover` over an open stream added output `output`, zero-based,
  as a source, as a loaded measurement reads it, and the stream reopened with it; a reopen
  that fails, or a load while the audio is stopped, says nothing of it: the stopped stream's
  configuration shows it among the inputs it is being reopened with),
  `output_source_not_captured` {output: u16, why: `not_an_output` \| `loopback_output` \|
  `replay` \| `separate_clocks`} (a loaded measurement reads output `output` as a source,
  but the stream has no such output, it is the loopback's output, the stream plays a
  recording, or the device's inputs and outputs run on separate callbacks, so no sample
  index is common to both: the measurement reads nothing there) and `resume_not_stored` {error:
  str} (`stream.open`, `stream.close`, `stream.replay`, `rig.resume_stream_at_start` or a
  `file.load` took effect, but the rig settings file does not hold the stream to resume in
  force: on every such reply while `rig.resume_not_stored` is set), and `max_level_not_stored`
  {max_level: Dbfs, not_stored: `MaxLevelNotStored`} (`gen.max_level` lowered the max level but
  the rig settings file could not keep it: in force for this run only; §Max level).
  A client
  shows them to the operator; they change nothing in `result`.

- `args` is absent for commands without arguments.
- `id` is unique per client within the dedup window. The window is keyed by (authorized
  name, key) on the network pair and by connection on the local pair, so a local retry
  across a reconnect executes again. A client starts its ids at a random 63-bit value,
  since processes sharing one key share one window. A copy of an id sent while the request
  still runs (a panel, the delay finder, loopback detection, a file job) runs nothing: when
  the request completes, the reply goes to every connection a copy arrived on, once to
  each. A client waits for a file job (below) while the daemon's keepalives come, resending
  its id once per interval: its reply deadline, but at least 250 ms and at most 5 s, since a
  copy arriving more than 30 s after the reply (the stored reply's lifetime) would run the
  job again. A daemon silent for the client's liveness limit, or a new incarnation, ends
  the wait. Every
  command but a pure read (§3.2 **read**) executes once per id, whichever command it
  carries, a refusal included: its reply is stored, the last 256 stored replies each kept
  30 s, and a copy sent after the reply gets the stored reply. A pure read is not stored: a
  copy of it sent after the reply runs again. Requests refused before
  execution (protocol version, undecodable, revoked key) are not remembered. Revoking a
  client forgets its stored replies and running ids.
- A request without a reply at its deadline is in one of two states, which a client tells
  apart. Never sent, as no connection took it: it is given up with its caller, not kept for
  the next connection, so it was not done and never will be. Sent: a read has only gone
  unanswered, any other command may have been done or may still be.
- Requests wait per client (a network key, or a local connection) and one of each client is
  served in turn, a client's own in the order sent. At most 1024 of one client wait, and
  16 MiB of them. A request past that is `refused` and stays so for its id, except a copy of
  one running or answered (it gets that one's reply) and `gen.stop`, which is always
  taken. 1024 refusals may wait as well; past those a request is dropped unanswered.
- `stream.control_panel`, `delay.find`, `stream.detect_loopback` and the file jobs
  (`file.list`, `file.save`, `file.load`, `file.new`, `file.recover`, `file.salvage`,
  `file.import`, `file.download_begin`, `file.delete`, `file.rename`) run beside the ctrl loop: other requests are
  answered while they run.
- Commits are serial. A request carries no guard of its own: the edits that must not
  overwrite another client's carry a `base` (`meas.update`: the measurement's `edit_rev`;
  `meas.eq` `put`: the set's `rev`; the rig commands: `rig.rev`), and the other whole-value
  writes (`trace.update`, `stream.inputs`, `plan.save`, `walk.update`) are last write wins.
- Largest ctrl message: 4 MiB, checked before parsing. A reply that would be larger is
  sent as `too_large` instead (a client discards an oversize message unread, so it would
  only time out); a larger request is answered `too_large` to its `id` (read from its
  envelope alone), and a client refuses to send one. What can be that large goes another
  way: `trace.export` as a download, `trace.import` from an upload, `dynamics.table` for a
  dynamics trace's step table, a large state as a snapshot transfer (§4.2), and
  `state.since` asks for a snapshot rather than send more than one reply holds.
- Every receiving socket bounds a message part before buffering it (`ZMQ_MAXMSGSIZE`): the
  largest legal part plus 64 KiB of slack (CURVE's framing; a request a little over 4 MiB is
  still read and answered `too_large`). A part past that closes the connection that carried
  it, unanswered. The bound is per part, not per message: a paired client can make the
  daemon hold one message of many parts, as large as it sends. The bounds: ctrl 4 MiB both ways; a data request 4 KiB; a frame or event
  part toward a client or rig 2 MiB. The daemon never sends a frame whose message is over
  2 MiB: it logs and counts it, and the topic's next frame that fits goes instead.

### 3.2 Commands

Lease column: **L** = `lease_token` required (Q6); **read** = a pure read
(`Command::is_read`): it commits nothing, its reply is not stored and a copy of its id sent
after the reply runs it again; **acts** = commits no state but acts (loads drivers, plays,
moves a file), so like every unmarked command its reply is stored and a retry is answered
from the store.

| op | args | reply body | lease |
|---|---|---|---|
| `hello` | `client` | `welcome` | read |
| `stream.devices` | — | `backends` | acts |
| `stream.preview` | `backend: BackendKind`, `device: DeviceId`, `inputs: [PreviewInput]` ({`channel`, `kind: InputKind`}), `pairs: [Pair]` | `preview` | acts |
| `stream.preview_stop` | — | `ack` | acts |
| `stream.control_panel` | `backend: BackendKind`, `device: DeviceId` | `ack` | acts |
| `stream.detect_loopback` | `lease_token`, `backend`, `input_device`, `output_device`, `output: u16`, `level: Dbfs` | `loopback_detection` | L, acts |
| `stream.open` | `config: StreamConfig` | `stream` | |
| `stream.close` | — | `ack` | |
| `stream.status` | — | `stream` | read |
| `stream.inputs` | `inputs: [InputSetup]` (upserted by channel), `pairs: [Pair]` (the whole list) | `inputs` (`inputs`: the whole setup, `pairs`) | |
| `stream.outputs` | `outputs: [OutputSetup]` (upserted by channel; `label: nil` clears) | `outputs` (every label) | |
| `gen.acquire` | `instance: u64` (random per client process) | `lease` (`lease_token`, `expires_in_ms`, `lease: Rev`) | |
| `gen.arm` | `lease_token`, `what: ArmWhat` | `generator` | L, stream open |
| `gen.fire` | `lease_token`, `gen: GenKey`, `detach: Detach \| nil` | `generator` | L, `gen` armed |
| `gen.settings` | `lease_token`, `gen: Rev` (the lease's id: its ad-hoc generator), `spec: StimSpec` | `generator` | L, armed |
| `gen.refresh` | `lease_token` | `lease` | L |
| `gen.release` | `lease_token` | `generator` | L |
| `gen.stop` | `which: GenWhich` | `generator` | universal |
| `gen.max_level` | `max_level: Dbfs`, `confirm: Dbfs \| nil` | `generator` | any client but a viewer |
| `osc.target` | `base: Rev` (`rig.rev`), `addr: "ip:port" \| nil` | `ack` (`rig` event) | |
| `osc.test` | `msg: OscMessage` | `ack` (`rig` event: the sent count) | |
| `rig.monitor_at_start` | `base: Rev` (`rig.rev`), `on: bool` | `ack` (`rig` event) | |
| `rig.resume_stream_at_start` | `base: Rev` (`rig.rev`), `on: bool` | `ack` (`rig` event) | |
| `artnet.target` | `base: Rev` (`rig.rev`), `target: ArtnetTarget \| nil` | `ack` (`rig` event) | |
| `artnet.test` | `channels: [DmxLevel]` | `ack` (`rig` event: the sent count) | |
| `artnet.fade` | `base: Rev` (`rig.rev`), `seconds: f64` | `ack` (`rig` event) | |
| `sacn.target` | `base: Rev` (`rig.rev`), `target: SacnTarget \| nil` | `ack` (`rig` event) | |
| `levels.set` | `base: Rev` (`rig.rev`), `ballistic: Ballistic \| nil`, `correlation_window: CorrelationWindow \| nil`, `over_threshold: Dbtp \| nil`, `correlation_gate: Dbfs \| nil`, `loudness_target: Lufs \| nil` | `ack` (`rig` event) | |
| `levels.reset` | `channels: [u16]` (empty: every captured input) | `ack` | |
| `meas.create` | `config: MeasConfig` | `measurement` | |
| `meas.update` | `meas`, `base: Rev` (the `edit_rev` the edit was made on), `config` | `measurement` | |
| `meas.colour` | `meas`, `colour: ColourFamily \| nil` | `measurement` | |
| `meas.layout` | `meas`, `layout: PaneLayout \| nil`, `automatic: bool` | `measurement` | |
| `meas.offset` | `meas`, `offset: Db` | `measurement` | |
| `meas.polarity` | `meas`, `polarity: normal \| inverted` | `measurement` | |
| `meas.coherence_mask` | `meas`, `below: f64 \| nil` | `measurement` | |
| `meas.phase_reference` | `meas`, `reference: CurveRef \| nil` | `measurement` | |
| `meas.visible` | `meas`, `visible: bool` | `measurement` | |
| `meas.eq` | `meas`, `edit: EqEdit` | `measurement` | |
| `meas.delete` | `meas`, `traces: keep \| delete` (what becomes of the stored traces and math traces it owns) | `ack` | |
| `meas.start` | `meas` | `measurement` | |
| `meas.stop` | `meas` | `measurement` | |
| `meas.reset` | `meas` | `ack` | |
| `meas.hold_clear` | `meas`, `hold: peak \| min_max` | `ack` | |
| `delay.find` | `meas`, `band: FinderBand`, `observation: Seconds \| nil` | `delay_finding` | |
| `delay.insert` | `meas`, `pick: first_arrival \| strongest \| ranked{index}` | `delay` | |
| `delay.set` | `meas`, `delay: Seconds` | `delay` | |
| `delay.nudge` | `meas`, `by: Seconds` | `delay` | |
| `delay.track` | `meas`, `enabled` | `delay` | |
| `trace.capture` | `meas`, `name`, `slot` (1…9 \| nil) | `trace` | |
| `trace.list` | — | `traces` | read |
| `trace.get` | `trace`, `peaks` ([γ² \| nil], at most 16: the coherence masks to read its peaks under) | `trace_data` | read |
| `trace.update` | `trace`, `edit: TraceEdit` (full replacement) | `trace` | |
| `trace.delete` | `trace` | `ack` | |
| `trace.average` | `traces`, `method`, `reference`, `name` | `trace` | |
| `trace.import` | `transfer` (a complete upload, used up), `format: ac2_csv \| analyzer_text \| ir_wav \| auto`, `role: trace \| target`, `ir: IrImport \| nil`, `owner: TraceOwner` | `trace` | |
| `trace.target` | `curve: TargetCurve`, `name`, `owner: TraceOwner` | `trace` | |
| `trace.export` | `trace`, `format: ac2_csv \| ir_wav` | `transfer` (`file_name` the suggested name, `bytes`, `sha256`): fetch with `file.download_chunk`, close with `file.download_end` | acts |
| `trace.mic_curve` | `trace`, `input: u16 \| nil` (nil: the trace's own; else a crosstalk input of a sweep), `curve: MicCurveId \| nil` (nil removes) | `trace` | |
| `cal.spl` | `channel: u16`, `mic`, `calibrator_level: DbSpl`, `calibrator_freq: Hz` | `calibration` | |
| `cal.spl_electrical` | `channel: u16`, `mic`, `connection: in_line \| injected`, `volts: Volts`, `freq: Hz`, `mic_sensitivity: MvPerPa \| nil`, `loading: MicLoading \| nil`, `uncertainty: Db \| nil`, `replace_acoustic: bool` | `calibration` | |
| `cal.curve_import` | `mic`, `label: string \| nil`, `file_name`, `content: bin`, `channel: u16 \| nil` | `mic` | |
| `cal.curve_rename` | `curve: MicCurveId`, `label` | `mic` | |
| `cal.curve_delete` | `curve: MicCurveId` | `ack` | |
| `cal.line` | `channel`, `volts: Volts` | `line_calibration` | |
| `cal.list` | — | `calibrations` (`calibrations`, `line_calibrations`, `mics`) | read |
| `cal.delete` | `key: CalRef` (`type`: `spl` {device, channel, mic} \| `line` {device, channel}) | `ack` | |
| `plan.save` | `plan: PlanSpec` | `plan` | |
| `plan.list` | — | `plans` | read |
| `plan.delete` | `name` | `ack` | |
| `walk.new` | `name`, `plan` (name), `kind: WalkKind` (`live_transfer` \| `sweep`), `meas: [MeasId]`, `points: [WalkPointSpec]` ({`label`, `at: [x, y, z]`}) | `walk` | |
| `walk.update` | `walk: WalkId`, `name`, `points: [WalkPointSpec]` | `walk` | |
| `walk.goto` | `walk`, `step: u16` (zero-based) | `walk` | |
| `walk.capture` | `walk` | `walk` | |
| `walk.skip` | `walk`, `point: u16` (zero-based) | `walk` | |
| `walk.redo` | `walk`, `point: u16` | `walk` | |
| `walk.swap` | `walk`, `points: [u16]` | `walk` | |
| `walk.delete` | `walk` | `ack` | |
| `sim.run` | `request: SimRequest` | `sim` | |
| `sim.fit` | `request: SimFitRequest` | `sim` | |
| `sim.map` | `request: SimMapRequest` | `sim` | |
| `sim.cancel` | — | `sim` | |
| `spl.log_get` | `meas`, `log: SplLogWhich`, `from: u64`, `max: u32` | `spl_log_page` | read |
| `spl.log_new` | `meas` | `ack` | |
| `spl.history_get` | `meas`, `span: HistorySpan` | `spl_history` | read |
| `spl.band_transfer` | `meas`, `foh`, `at_place: BandLevelSource`, `background: BandLevelSource \| nil`, `place: str` | `measurement` (as `meas.update`) | |
| `spl.band_log_get` | `meas`, `from`, `until: WallNs`, `step: u32 \| nil` | `spl_band_log` | read |
| `spl.band_history_get` | `meas`, `windows: [BandWindowId]`, `span: HistorySpan` | `spl_band_history` | read |
| `sweep.run` | `lease_token`, `meas` (a sweep measurement), `name: string \| nil` | `sweep` (the run as started) | L (held for the run), armed |
| `dynamics.run` | `lease_token`, `meas` (a dynamics measurement), `name: string \| nil`, `rests_from: TraceId \| nil` | `dynamics` (the run as started) | L (held for the run), armed |
| `level_steps.run` | `lease_token`, `meas` (a level-steps measurement), `name: string \| nil` | `level_steps` (the run as started) | L (held for the run), armed |
| `dynamics.table` | `trace` (a dynamics trace, else `invalid`) | `dynamics_table` (`DynamicsTable`: `info`, `inputs`, as in `DynamicsData` without `envelopes`, and `judged`, what the rows say taken together: *Dynamics runs*) | read |
| `dynamics.envelope` | `trace` (a dynamics trace), `input: u16` (a measured input, zero-based), `step: u32` (zero-based); else `invalid` | `dynamics_envelope` (`DynamicsEnvelope`: `input`, `step`, `start`, `end`, each edge a `DynamicsEdgeCurve` of parallel f32 arrays {`t`, `gr_db`, `h_db`: four arrays, H2…H5, NaN where blind}) | read |
| `align.overlap` | `a`, `b` (`Operand`s with a transfer curve, live or stored); a curve that is not there or has none: `not_found` / `invalid` | `align_overlap` {`band`: `AlignBand` \| nil} (*Math*, `align`) | read |
| `state.snapshot` | — | `snapshot`, or `snapshot_transfer` when it would not fit one reply (§4.2) | read |
| `state.since` | `rev` | `events`, or `resync_required` when an event after `rev` is no longer replayable or the events would not fit one reply | read |
| `grid.get` | `grid_id` | `grid` | read |
| `file.save` | `session: SessionRef`, `overwrite: bool` | `session_file`; the working state belongs to it, clean | |
| `file.load` | `session: SessionRef`, `discard: bool` | `session_file`; loads disarmed, no owner, new epoch | |
| `file.new` | `discard: bool` | `ack`; every session measurement and trace deleted (rig measurements stay), untitled | |
| `file.recover` | — | `ack`; swaps in the replaced working state | |
| `file.salvage` | `session: SessionRef` | `salvage` | |
| `file.list` | — | `sessions` | read |
| `file.upload_begin` | `file` (its path on the client), `bytes: u64`, `sha256: string` | `transfer` | acts |
| `file.upload_chunk` | `transfer`, `offset: u64`, `data: bin` | `ack` | acts |
| `file.upload_abort` | `transfer` (an upload) | `ack`; the upload and its spool file gone | acts |
| `file.import` | `transfer`, `name`, `overwrite: bool` | `session_file` | acts (writes a file, commits no state) |
| `file.download_begin` | `session: SessionRef \| nil` (nil: the working state) | `transfer` | acts |
| `file.download_chunk` | `transfer` (a download or a snapshot transfer), `offset: u64` | `chunk` (bin) | read |
| `file.download_end` | `transfer`, `saved_as: string \| nil` (nil for a snapshot transfer, else `invalid`) | `ack` | |
| `file.delete` | `name` (a saved session) | `ack`; the session removed from the session directory | acts (writes a file, commits no state) |
| `file.rename` | `name`, `to` | `session_file` (under its new name) | acts (writes a file; the working state's origin follows) |
| `rec.start` | `request: RecordRequest` | `recording` (the run as started) | |
| `rec.stop` | — | `recording` (the run, finished) | |
| `rec.list` | — | `recordings` | read |
| `rec.delete` | `recording: RecordingRef` | `ack`; its audio and sidecar removed | |
| `stream.replay` | `recording: RecordingRef`, `pace: realtime \| fast` | `stream` | |
| `server.info` | — | `server` | read |
| `server.network` | `enabled: bool`, `bind: NetBind \| nil`, `port: u16 \| nil` | `server` | local clients only |
| `auth.authorize` | `name`, `key` (Z85), `role: ClientRole` (`operator` \| `viewer`) | `server` | |
| `auth.revoke` | `name` | `server` | |
| `auth.admit_rig` | `key` (Z85), `rig_id: RigId`, `name` | `server` | |
| `auth.revoke_rig` | `rig_id: RigId` | `server` | |
| `rig.pair` | `peer: RigPeer` | `ack` | |
| `rig.unpair` | `rig_id: RigId` | `ack` | |
| `rig.shared_clock` | `rig_id: RigId, shared: bool` | `ack` | |
| `source.state` | — | `source_state` | read; with `hello`, the only command an admitted rig may send |

`stream.status` returns `state.stream`. `trace.list` returns `state.traces`. `plan.list`
returns `state.plans`. `gen.refresh` checks the lease, moves its deadline out by the lease
expiry and, while the generator fires, keeps the output gate open until that deadline.
`delay.track` sets `delay.tracking` on a transfer measurement and tells its job.

```
ArmWhat = {type: "meas", meas: MeasId} | {type: "adhoc", spec: StimSpec}
BandLimit { highpass: Hz | nil, lowpass: Hz | nil, order: FilterOrder }
```

`gen.arm` arms one generator, silent: `meas` arms what that measurement holds (a sweep's or
dynamics measurement's run, else its stored `stimulus`; `refused` when it keeps none), keyed
`meas`; `adhoc` arms `spec`, keyed by the lease (`adhoc`). Generators play side by side, one
per measurement and one ad-hoc per lease, each on its own outputs: an arm stops no other
generator (it cuts a detection's burst). An arm claims its outputs until the generator is
stopped or disarmed; an arm, a stimulus edit (`meas.update`, `gen.settings`) or a run naming
an output another generator holds is `refused` with detail `output_owned {output, owner}`,
nothing changed. An output a generator left (stopped, disarmed, deleted with its
measurement, its lease ended, its run finished, or a route an edit removed) stays its
claim until it has faded out there: an edit or a run naming it meanwhile is `refused` with
`output_owned` naming that generator (whose measurement may be gone). An arm that only such
fades stand in the way of waits for them, so its reply may come late, with every other
request answered meanwhile; arms waiting are taken in the order they came, and of two on
one output the second is then `refused` with `output_owned`. Every output a waiting arm
names counts as fading for an arm, edit or run that comes later, so it waits behind it or
is `refused` as for a fade. A waiting arm is `refused`, the message naming why, by
`gen.stop{all}`, a `gen.stop` naming its generator, the end of the lease it was sent
under, a session load (`file.load`, `file.new`, `file.recover`), the stream's close or
loss, or a loopback detection begun after it (not the one it cut as it came); and at its
bound (two fades plus two device periods) with `output_owned`. A device that stood still for all that bound has the slots waited on
cut, so the next arm plays alone when the device runs again. A route-set change of a
firing generator fades its whole slot out and back in. A session load that will be refused
stops nothing; one that passes its checks waits, bounded the same way, for the generators
it stops to fade out before it replaces the session; a
stream close fades every generator before it closes. A generator's level is admitted at its arm, every edit and every fire: at
most the max level, and its peak (level × the signal's crest) within the output limit. A
sweep or dynamics run plays beside the other generators, each on its own outputs: a run's
arm claims exactly the outputs its run lists, and stopping, arming, editing or firing any
other generator leaves the run playing. One run plays at a time: `sweep.run` /
`dynamics.run` is `refused`, naming the run, while another sweep or dynamics run is under
way; a second run may be armed meanwhile. A run's generator is armed again only once its
run has ended (`refused` while it plays). A `meas.update` of its measurement meanwhile is stored
for the next run: a run, of any kind, plays and records the settings it started with. An arm is `refused`
without an open stream; a spec with no routes, or a `trim`
above 0 dB or not finite, is `invalid`. A run is checked at the arm as at its run: its level
under the maximum, its outputs those of the stream, and, when its reference input is the
loopback's input, the loopback's output among its outputs, when it is an output source
(`OUT_BASE + n`), output `n` among them (`refused` with detail
`reference_not_played {output}`, since the reference would record silence). `gen.fire`
names the armed generator it fires (`not_armed` for any other); a run's generator fires
only by its run (`sweep.run` / `dynamics.run`), so `gen.fire` of it is `refused`.
`gen.settings` changes the ad-hoc generator of the lease it names; a measurement's generator
follows its measurement: a `meas.update` of the measurement whose live generator is armed
or firing plays the new stimulus as a `gen.settings` would (a level ramps in place, a
signal or band restarts; a change of the outputs or their trims fades out what plays, at the
level it had, on every output, those that stay included, and starts the new spec from silence
on the new ones), and is `refused` whole, the measurement unchanged, when the generator
cannot play it or its last changes still wait for the audio; removing the stimulus, or
deleting the measurement, stops and disarms it. An armed run takes the new run's level on
the outputs it claimed, and claims the run's outputs when it fires; a run playing keeps the
settings it started with. An edit never moves a firing generator's gate: it stays under the
lease that fired it.

The generator state names what plays (`generator.generators`) apart from what was asked:

```
GenKey    = {type: "meas", meas: MeasId} | {type: "adhoc", lease: Rev}
GenState  { key: GenKey, kind: GenKind, outputs: [Route], played: Played | nil,
            armed: bool, firing: bool, detached: Detached | nil }
Detached  { until: WallNs | nil }
Detach    = {type: "until_stopped"} | {type: "for", ms: u64}
GenKind   = {type: "live", spec: StimSpec | nil} | {type: "run", level: Dbfs}
StimSpec  { signal: StimSignal, routes: [Route] }
StimSignal = {type: "noise", colour: NoiseColour, band: BandLimit | nil, level: Dbfs}
           | {type: "sine", freq: Hz, on_bin: bool, level: Dbfs}
NoiseColour = {type: "white"} | {type: "pink"} | {type: "periodic_pink", period: Samples}
Route     { output: u16, trim: Db }
LeaseInfo { lease: Rev, client: ClientId, local: bool }
GenWhich  = {type: "all"} | {type: "gens", gens: [GenKey]}
```

A `GenState` is listed only while armed or firing. Its `key` is `meas` for a measurement's
generator (armed by `gen.arm{what: meas}`) and the lease's own (`adhoc`, the lease's `Rev`)
for an ad-hoc spec. `kind` is `run` {`level`: a sweep's level, a dynamics run's loudest
burst} for a sweep's or dynamics measurement's generator (its measurement says what the run
plays), else `live`, whose `spec` is the ad-hoc spec, or nil for a measurement's (its
`stimulus` says what it plays). A `Route`'s `trim` is the gain on that output relative to
the level, never above 0 dB. `gen.stop{which: all}` stops every
generator; `{gens}` stops only those named, so a stop naming a generator already gone
never cuts what plays now.

`level` is RMS; `band` applies to noise only;
`outputs` are zero-based output channels; a `periodic_pink` `period` is a power of two.

A `sine`'s `freq` is the frequency typed; `on_bin` is its **bin lock**. Locked, the daemon
plays it on the nearest bin (`k · fs / N`, 1 ≤ k < N/2) of the shortest FFT among the
running spectrum measurements that read this sine (§ Harmonics of the generator's sine) and
the lock holds (for a multi-resolution spectrum its longest
window; every length is a power of two, so that bin is a bin of every longer FFT), and
while it fires moves it there again, in place (phase-continuous, same level, a step of
under one bin, no fade), whenever a spectrum starts, stops or changes its resolution or
one's clock judgement changes. A spectrum whose own `stimulus` is a sine with `on_bin`
false is not counted. Unlocked it plays `freq` and never moves. A sweep or dynamics run
ignores the lock. While a sine fires, its `GenState.played` (`Played` {`freq`: Hz played,
`bins_of`: u32 \| nil, the FFT length whose bin it is on; nil played as typed}) says what
plays, and `Generator.bin_lock` ([`SpectrumBinLock`] {`meas`, `lock`: `BinLock`}) judges
each running spectrum that reads a locked sine against the sine it reads; both are
nil/empty otherwise:

```
BinLock = {state: "applies"}
        | {state: "does_not_apply", why: "other_clock" | "remote_input" | "fit_off_bin"}
        | {state: "cant_tell", why: "no_loopback" | "drift_span_short"}
```

`applies`: the input runs in the output's callback, or the loopback drift has been
regressed over at least the judged span (`drift_min_span_s`) without a warning.
`does_not_apply`: the drift warns that output and input are on different clocks
(`other_clock`), the spectrum reads a remote input (`remote_input`), or its THD+N fit kept
the sine on one side of the bin, further than 3σ plus an estimate of the residual tones'
pull plus 10⁻¹¹ relative, 8 fits in a row (`fit_off_bin`: another clock or an acoustic
path whose length changes, which the fit cannot tell apart; kept until the sine it reads
fires anew); such a spectrum does not set the bin. `cant_tell`: no loopback
(`no_loopback`), or its drift not measured yet or not over the judged span (`drift_span_short`); the bin is still taken.
`played` and `bin_lock` move the generator `rev`.

Rules (Q6): each generator command does one thing and none can do another's: `gen.arm`
arms what it names and never emits (a firing generator fades out); `gen.fire` carries no
settings and plays the generator it names as armed; `gen.settings` replaces the spec of the
armed or firing ad-hoc generator and keeps armed and firing exactly as the daemon holds them.
`gen.fire` and `gen.settings` on a lease that is not armed (never armed, or disarmed by the
daemon: a lowered max, a run that has played, a reopened stream) are `refused` with detail
`not_armed`, so a settings change sent just after such a disarm can never arm or fire again.
Every one refreshes the lease. Each answers with the `generator` as committed: its `rev` is
the generator's own revision, the state rev of the last commit that changed its leases,
generators, detecting or bin lock (an audit, a max change or the `limited` count alone
leaves it), whoever made it — a
command, a run, the daemon's own disarm, an expiry. A client takes whichever of a reply and a
published `generator` has the higher `rev`, never comparing values. `generator.leases`
lists the leases, one per client connection that acquired one ([`LeaseInfo`]): a lease's
`lease` is the generator `rev` its `gen.acquire` made, also the acquire's (and every
refresh's) `lease`, and keys its ad-hoc generator (`adhoc`), so a state of an earlier lease
is recognisable. A lease is liveness only: `gen.acquire` is never refused and takes nothing
from anyone, and any client may arm, fire, edit or stop any generator. `gen.stop` and
`gen.release` answer with the `generator` as well. A fire puts the generator's slot under the
firing lease's gate; `gen.refresh` (and every command under the lease) moves the deadline
of every slot that lease fired last. Refresh at least every 0.5 s; 1.5 s after the last
refresh the slots that lease fired fade out (20 ms) on the audio path: a measurement's
generator goes back to armed with its claims, an ad-hoc generator ends (disarmed, claims
released), also the one the lease names when another lease fired it, and a run it fired is
aborted. A tripped slot stays silent through any refresh; only a new fire sounds again.
`gen.release`, turning the network off or moving it (`server.network`), the listener
failing, and `auth.revoke` of the holder's key end a lease the same way (the network ones
with an `expiry` event): that client can no longer refresh or stop what it fired. A lease
belongs to one client instance (the connection and the `instance` its acquire carries), not
to the key: a second acquire by the same instance (a reconnect) ends its previous lease, whose
ad-hoc generator and whatever it fired are faded out and disarmed, so a new lease never
inherits sound; another process with the same key is another instance, whose lease and
generators play on, and nobody else's lease or generator changes.

**Detached fire.** `gen.fire` with `detach` plays a measurement's generator with no client
attached (`refused` for an ad-hoc generator, which lives with its lease; `invalid` for
`for` of 0 ms): no lease gates it, so the end, release or loss of the lease that fired it
leaves it playing. It plays until `gen.stop` (of it, or of everything), or, with `for`, until
the daemon stops it itself `ms` after the fire, as `gen.stop` would (a `stop` event with no
client); its `GenState.detached` says so, with `until` the daemon's wall-clock time of that
stop (nil: only a stop ends it). Everything else holds as for any firing generator: the
maximum level and the output limit, owned outputs, a lowered max level stopping it, a stream
closing, reopening or lost, a session load. Its slot is still gated: the daemon's control
loop moves its deadline on while it runs, so a stuck daemon fades it out on the audio path
(back to armed, as an expiry). A fire without `detach`, of it or after a re-arm, puts it
back under a lease. A daemon restart never resumes it: generators are never stored. A transport hiccup keeps the lease
only by refreshing with the held token. Every acquire, arm, fire, set, stop, release and
expiry is a `generator` event naming the client (`last_action.client`; for `expiry` the
client whose lease expired) and the generator (`last_action.gen`). The output path enforces
each deadline itself; the daemon drains what it did before every command and on its loop,
with the same `expiry` event, so no command acts on, and the state never says, firing while
the output is silent. A rise of the output path's `limited` count is logged. `stream.devices` and
`stream.preview` ask the driver on their own threads, so refreshes are answered while it
takes its time; a `stream.devices` while a listing runs is answered with that listing.
Opening a stream (`stream.open`, a reopen) holds the daemon until the driver answers, and
`stream.open` or `stream.detect_loopback` while a preview is still opening waits for it
up to 1.2 s: that time is not counted against the lease (its deadline moves out by it),
since a refresh that waited unanswered is no sign the holder walked away. A preview still
opening after that wait is closed once it opens, and the request that needed its device is
`refused`, to be asked again. A reopen after a device or configuration change, a stream close and an outage stop every
generator (faded out before the state says disarmed) and clear every claim (`stop` event,
leases unchanged): no stimulus survives the old stream. A
`stream.preview` for another device while one is still opening is `refused`; the same one
asked again is answered with it.

**Max level (`gen.max_level`).** `generator.max_level` (dBFS RMS) is the one limit of
everything the daemon plays: `gen.arm`, `gen.fire`, `gen.settings`, a stimulus edit of a playing
measurement, `sweep.run`, `dynamics.run`, `level_steps.run` and `stream.detect_loopback` above it are
`refused`, and the output path limits every sample to 6 × the max level's RMS in amplitude
(+15.6 dB of crest; at most full scale) on the running stream at once; generators already
refuse a level whose own crest would pass it. Above 0 dBFS (full scale) or not finite is
`invalid`. Any client but a viewer may change it (no lease):

- **Lowering** (`confirm` nil, or anything) applies at once. Each generator armed or playing
  at a level above the new maximum, a sweep or dynamics run with any level above it, and a
  loopback detection's burst above it, is stopped and disarmed
  (faded out, 20 ms): stopping is unambiguous where a quietly lowered level would leave the owner's level and the
  measurement's level disagreeing. One at or below the new maximum carries on untouched.
- **Raising** carries the level twice: `refused` unless `confirm` equals `max_level`. It is
  `refused` while any client's generator is armed or firing, an arm waits for an output's
  fade, an output still fades, a sweep, dynamics or level-steps run goes on or a loopback
  detection plays. It takes force on the open stream, which is not reopened.
- `generator.max_level_by` is who set it last, nil on a rig nobody has set up. `name` is a
  name a person knows: a network client's as the authorized-clients list has it; a local one
  by its program and host (`CLI on pupu`, `app on pupu`). `client` is its `ClientId`, by which
  an app knows its own change; nil once the daemon has restarted.
- Each change is a `generator` event whose `last_action` is `max_level_lowered` or
  `max_level_raised` naming the client, and a line in the daemon's audit log. The daemon keeps
  the value and the name in its rig settings file (atomic write) and starts with them. With no
  value read (no file, one set aside, or the field absent or no level) the daemon starts at
  −50 dBFS and stores that; a level taken from the previous copy of a damaged file, or from a
  file of the format version before, is held to −50 dBFS at most (a lower one is kept), set by
  nobody. A daemon offering only the fake or replay backend (whose outputs
  reach no loudspeaker) starts at −10 dBFS with none stored and never stores a max level: its rig settings
  file keeps the level it held, so a real daemon on the same file later still starts quiet
  (or at what a real rig stored); a level stored by a real rig is read back. A change that cannot be written is `internal` and leaves the
  maximum as it was, except a lowering: it takes force for this run only, the reply carries
  the `max_level_not_stored` warning and `generator.max_level_not_stored` says so
  (`reason`; `restart_takes`, the level the file holds as read whole or last written, or
  nil when the daemon read none there) until a write of the rig settings holds the level in
  force.

**Output labels (`stream.outputs`).** `OutputSetup` = {`channel`: u16 (zero-based), `label`: string |
nil}. Labels name the rig's outputs (`Main L`, `Sub`) for every client; they are kept with
the rig settings (not in sessions) by channel number, whatever the device. A label is 1–32
characters, no control characters, no surrounding space (`invalid` otherwise); `nil` clears
it. `state.outputs` lists the labelled outputs, sorted by channel.

**Rig monitor, OSC and Art-Net cues (`osc.*`, `artnet.*`, `rig.*`).** The `rig` entity (`Rig`) holds what belongs
to the daemon's machine rather than to a session: `rev` (the rev of its last settings change),
`osc_target` (`"ip:port"` \| nil: where OSC cues go; an IP literal, never a name to look up),
`artnet_target` (`ArtnetTarget` \| nil: where the Art-Net universe goes), `sacn_target`
(`SacnTarget` \| nil: where the same universe goes as sACN), `artnet_fade` (f64
seconds, 0–60: how long the DMX channels take to move to a new cue frame; 0 jumps; 1 until
set), `monitor_at_start` (at start the daemon reopens the last stream's device capture-only so the
rig measurements meter with no client connected; the generator stays disarmed),
`resume_stream_at_start` (at start the daemon reopens `resume_stream` whole, the generator
disarmed, so the restored measurements run with no client connected), `resume_stream`
(`StreamConfig` \| nil: the stream a start reopens, as the rig settings file holds it; nil:
nothing to resume), `resume_not_stored` (str \| nil: the last change to the stream to
resume, or to the setting, is in force but could not be written, with the reason; nil when
the file holds what is in force), `monitor_not_stored` (str \| nil: what the monitor at start
opens and meters, a rig meter or the audio configuration, was changed and could not be written,
with the reason: a restart meters as before the change; the daemon writes it again 1 s doubling
to 60 s apart until it can, or never, as for `resume_not_stored`; changes without moving
`rig.rev`), `resume_progress` (`ResumeProgress`: this run's attempts
at the stored stream, below), `levels`
(`LevelsSettings` {`ballistic`: `Ballistic`, `correlation_window`: `CorrelationWindow`,
`over_threshold`: Dbtp, `correlation_gate`: Dbfs, `loudness_target`: Lufs}: the programme meters' settings, below), `osc`,
`artnet` and `sacn` (each an `OutputStatus` {`sent`: packets since the daemon started, u64,
`last_error`: str \| nil, the latest send error as the operating system said it}),
`artnet_socket` (`ArtnetSocket`, tagged by `type`: `closed` (no Art-Net target),
`conforming` (bound to port 6454, the daemon's alone: sends from it and answers ArtPoll),
`not_conforming` {`from_port`: u16, `reason`: `ArtnetBindFailure` (`port_taken`: another
program holds 6454, or on Windows the system reserves it (WSAEACCES says either);
`refused`: the system refused the bind), `os_error`: str}: frames go out
from `from_port`, nodes that check the source port drop them, nothing is answered, 6454 is
tried again every 30 s; `cannot_open` {`os_error`: str}: a target is set but no socket could
be opened at all, nothing is sent, tried again every 30 s), `dmx`
([`DmxLevel`] {`channel`, `value`}: the cue universe's channels above 0, in channel order,
whether or not a target is set), `cues` ([`RigCue`] {`meas`, `subject`:
`CueSubject`, `state`: `CueState`}: every cued subject's state as last sent) and
`zone` (`TimeZone` {`name`: str \| nil, the IANA name when the host has one, nil when the OS
gives only an offset (a POSIX `TZ` rule); `utc_offset_s`: i32, the offset in force now, s
east}: read from the OS at start and once a minute, committed when either part changes,
so a daylight-saving change is an ordinary `rig` event),
`damaged_files` ([`DamagedFile`] {`kind`: `StateFile`, `cause`: `SetAsideCause`, `path`,
`set_aside_as`: str \| nil, `reason`, `start_max_level`: `Dbfs` \| nil, `at`: `WallNs`}:
state files this start did not read, set aside and replaced by their previous copy or a
default; empty on a sound start, kept until the daemon restarts). `SetAsideCause` is tagged
by `type`: `damaged` (torn, garbage, or holding what this build refuses; `reason` says what
was wrong and what was done) or `other_version` {`found`: u32, the format version the file
was written by (one beyond u32 reads as u32::MAX); `reads`: u32, the one version of that
file this build reads} (whole, kept for the build that wrote it; `reason` says what the
daemon did instead). `set_aside_as` nil on an `other_version` entry: the file could not be
renamed aside and is left in place, never written over; `reason` says what the run does
without it (`rig_settings` and `calibrations`: the store read-only for the run, a max level
raise refused; `autosave`: not autosaved for the run, `autosave.state` `off_this_run`;
`rig_logs`: the rig meters meter without a log on disk).
A `plan` is never moved. `start_max_level`: on `rig_settings` from which no max level was
read (either cause), the max level this start began at, a fact of the start that a
later change leaves true; nil otherwise. A `rig_settings` file of the version before
`reads` is upgraded in place and not listed, unless the upgrade fails: then it is listed as
`damaged`.
`StateFile` is `autosave`, `trace`, `spl_log`, `band_log`, `working`, `rig_settings`,
`rig_logs`, `calibrations`, `server_key`, `authorized_clients`, `rig_id`,
`network_settings` or `plan` (a plan file the library left out: another version, unreadable,
misnamed or invalid; left on disk where it is). `CueSubject` is
tagged by `type`: `meter` (the whole meter: the worst state of its limits), `window`
{duration, weighting}, `peak` {quantity}, `band` {duration, weighting, nominal},
`predicted`. `CueState` is `ok` (under the limit, or none), `near`, `over` or `fault` (the rig
cannot judge: no audio, device lost, not calibrated).
`osc.target`, `artnet.target`, `sacn.target`, `artnet.fade`, `rig.monitor_at_start`,
`rig.resume_stream_at_start` and `levels.set` carry the `rig.rev` they were made on; another is
`conflict` with `detail: conflict {rev}` (the current one). `osc.test` sends one message to
the target now (setup); `invalid` without a target, `internal` with the operating system's
reason when the send fails; `append_level` appends 0 dB. `osc.target` refuses an unspecified
address or port 0 (`invalid`), writes the rig settings file before it takes effect, and sends
the current state of every cue to the new target at once. `artnet.target` likewise refuses
an unspecified address, IPv6 or port 0, persists, and sends the current frame at once (a
changed target, or a new one beside an sACN target, gets the frame being output: a fade or
test frame in progress goes on at the new one); a subnet's broadcast address is accepted (Art-Net 4 requires unicast ArtDmx; a broadcast
target is the operator's choice for nodes whose addresses are not known), and universe 0 is
kept with the warning `artnet_universe_zero`. The reply carries `artnet_not_conforming` or
`artnet_cannot_open` while the socket is not on 6454 or not open; the same target again is
not a no-op then: it tries the socket (and 6454) at once instead of at the next 30 s retry.
`sacn.target` refuses a unicast address that is unspecified, multicast, the limited broadcast
or the directed broadcast of a network the host is on (the socket may not broadcast), a
multicast interface that is unspecified, multicast or broadcast, and one the host does not
have (`invalid`), persists, and sends the frame being
output at once. A changed `universe` or `dest` first ends the stream to the old one (three
packets with Stream_Terminated); a fade or test frame in progress goes on at the new one. A
changed `priority` alone is the same stream: no termination, the sequence goes on, and the
next packet carries the new priority.
`artnet.fade` sets `rig.artnet_fade` and `artnet.test` sends a test frame; both apply to every
DMX output (Art-Net and sACN), and `artnet.test` is `invalid` only with neither target set;
it is `internal` only when no output sent its frame, and an output that failed beside one
that sent is the warning `dmx_send_failed`.
`seconds` outside 0–60 or not finite is `invalid`. It applies from the next change of the cue frame (a fade in progress keeps its
length).
**Programme meters (`levels.*`).** `rig.levels` holds what the input meters of §5.4
(`stream_levels`, `preview_levels`) read beyond peak and RMS: `ballistic` is what the bars
read — a peak detector in `ppm`: `true_peak` (BS.1770 Annex 2, 4× oversampled; the
default), `type1` (IEC 60268-10 Type I quasi-peak), `type2` (Type II) or `vu` (IEC 60268-17;
offered on a `line` input with a line calibration only — elsewhere `ppm` carries the true
peak and the row says so); or a loudness window of each bar's source: `momentary` (BS.1770
momentary, 400 ms, LUFS) or `short_term` (3 s), read from the frame's `lufs_m` / `lufs_s` — under
these two every input's `ppm` and `max` carry its true peak and true-peak hold (dBTP), so a
frame stays self-describing, and an input without a source (a mic, a partner not captured, a
rate outside the meter's) reads its true peak; `correlation_window` is the correlator's exponential window, `short` (0.3 s) or `long`
(1 s, the default); `over_threshold` (dBTP, default 0; −20 … +6) is the true peak above which
an over is counted (a sustained clip counts once: the next over only after the true peak fell
1 dB below the threshold); `correlation_gate` (dBFS RMS of a side, default −60; −120 … 0) is
the level below which a pair's side reads *quiet* and no correlation is given;
`loudness_target` (LUFS, default −23, the R128 programme level; −36 … −5) is the level a
loudness bar is drawn around (its span is target −18 … target +9 LU) and lit above, the rig's
so that two clients colour one programme alike. The daemon runs every detector and every
source's loudness all the time and reports the chosen ballistic, so `levels.set` reads a
settled value at once; it keeps the fields given (nil keeps a field), persists the rig
settings first, and refuses a threshold, gate or target outside its range or not finite
(`invalid`).
`levels.reset` clears the max hold of every ballistic and the over count of `channels`
(device inputs; empty = every captured input) on the stream meters and the preview alike,
and resets every loudness source with an input in `channels` (integrated, range, the maxima,
`duration` and `since` restart; momentary and short-term are signal state and carry on);
nothing in the state changes, the next meter frame carries the cleared values.
`artnet.test` sends one frame now, `channels` merged over the cue frame (each channel at the
higher of the two), to find a fixture's channels while the cue lights stay; it jumps, past
the fade. The keepalive repeats it for 5 s, then the cue frame comes back (at once
when a cue changes state meanwhile); `invalid` without a target or with a channel listed
twice, `internal` when the send fails.
Cue rules: a state change is sent at once, and every cued subject's current message is sent
again every second, so a lost datagram heals within a second and a receiver can treat
silence (a few seconds) as a fault. A meter whose job is not running (no stream, the device
lost and being reopened, the meter stopped, or no judgement from it for 3 s: a stalled
device) is `fault` on every cue, with no level appended;
a running meter's subjects follow its judgements (`no_limit` → `ok`, `not_calibrated` →
`fault`), from its first judged second (a cue added while it runs keeps its last state until
then). The meter cue takes the worst state of all its subjects, cued or not, in the order
`over` > `fault` > `near` > `ok`: an overload is a fact about the sound and is never masked by
a limit that cannot be judged. `append_level` appends the level the state was judged on (the
worst subject's for the meter cue), when one is known. A cue that goes away (its measurement
deleted, a session measurement replaced by a load, the cue removed by `meas.update`, the daemon stopping cleanly)
sends its `ok` message once and stops holding its levels. Only subjects with a cue are listed in `rig.cues` or sent; a cue
edit keeps the window's state and history (it changes what is sent, not what is judged).
`rig.osc`, `rig.artnet` and `rig.sacn` are committed when `last_error` is set or cleared, and otherwise at
most every 10 s while the sent counter moves (`rig.cues` and `rig.dmx` changes are committed at
once).
Art-Net: ac2 owns one universe and sends all 512 channels as ArtDmx (OpCode 0x5000, protocol
14, `Sequence` 0) from UDP port 6454 to `artnet_target`. While a target is set, port 6454
is the daemon's alone: bound without address reuse (exclusively on Windows), because two
programs sharing a UDP port do not both get its unicast. On macOS (BSD sockets) another
program that sets SO_REUSEADDR can still bind 6454 on one specific address of the host
beside the daemon's wildcard bind, and then takes the unicast sent to that address (an
ArtPoll unicast there, ArtDmx to the host); broadcast ArtPoll (Art-Net 4 polls the directed
broadcast) and unicast to the host's other addresses still reach the daemon. Linux and
Windows refuse that bind. With another Art-Net program on
the host holding 6454, see `rig.artnet_socket`: quit it or turn its Art-Net off, and the
rig binds 6454 within 30 s. Each channel is the highest
level any cue's current state lists for it (HTP), 0 where none lists it. When the cue frame
changes, every channel fades from the level last output to its new level over `artnet_fade`,
evenly in perceived brightness: with p = (v/255)^(1/2.2), p moves linearly from start to end
and each frame carries round(255·p^2.2); a frame goes out every 25 ms while fading, the last
one exactly the cue frame. A change during a fade starts a new full fade from the levels
output at that moment. With `artnet_fade` 0, the first frame to a target, a test frame, the
cue frame returning after a test and the clean-stop frame, the frame is sent at once with no
fade. A frame that changed (a jump, a fade's last step, the frame to a new target) is sent
twice more 25 ms apart; after that the current frame is sent again every 900 ms while a
target is set (E1.31's keep-alive and Art-Net 4's recommended re-transmit time are both
800–1000 ms; nodes drop a source silent for about 4 s, sACN receivers after 2.5 s). Fade frames count in `rig.artnet.sent` under the same
10 s commit rule. `Sequence` stays 0 (no reordering check): every frame is
the whole universe and is resent within a second, so a reordered datagram heals by itself, and
a restarted daemon is never ignored by a node that remembers a higher sequence. Mix ac2's
universe with a lighting desk at the receiver (an Art-Net input merged HTP, or a node's HTP
merge). A daemon stopping cleanly sends a frame of every cue's `ok` levels three times back
to back (no keep-alive follows to make good a lost one).
ArtPoll: while an Art-Net target is set and 6454 is bound, the rig answers an ArtPoll
(OpCode 0x2000, protocol 14 or later, from any controller; a targeted poll only when its
range holds the universe; never one from 0.0.0.0, the limited broadcast, the directed
broadcast of one of the host's interfaces (listed when the listener starts, and again when
a poll arrives and the list is 30 s old) or a multicast address) with
one ArtPollReply (OpCode 0x2100, 239 bytes) sent unicast to the poller's
address on 6454: Style `StController`, ShortName and LongName the rig name (ASCII, `?` for
anything else), Oem 0x00ff, EstaMan 0, Net/Sub-Net and SwIn from the universe, NumPorts 1
with one DMX input port (the rig's universe goes out: Art-Net calls a port that sends into
the network an input). A source is answered at most once a second and the rig at most 8 times
a second in all, at most 4 of them to sources it has not answered before (so polls from
sources never seen before, however many, leave room for a console already answered that
polls every 2.5–3 s; polls spoofed from addresses already answered can spend the whole
budget); anything else received
(ArtDmx included) is ignored. The rig sends no ArtPoll of its own: it sends to the one
target it is given rather than to subscribers it discovers.
sACN (ANSI E1.31-2018): the same frame (fades, snaps, HTP, test frames, the repeats and the
900 ms keep-alive, the clean-stop frame) goes out as E1.31 data packets (638 bytes: root, framing and
DMP layers, start code 0, 512 slots) from an ephemeral port to port 5568. The CID is derived
from the rig id, so a restarted daemon is the same source; the source name is the rig name.
The sequence number is one count for the rig's packets: from 0 at start, wrapping, and
carried on across a change of universe or destination (a receiver of the new stream takes
any first number). A target removed or moved to
another universe or destination, and a daemon stopping cleanly (after its `ok` frame), end
the stream with three packets carrying
Stream_Terminated (options bit 6). `SacnTarget` = {`dest`: `SacnDest`, `universe`: u16
1–63999, `priority`: u8 0–200 (100 is E1.31's default)}; out of range fails to decode.
`SacnDest` is tagged by `type`: `unicast` {`addr`: IPv4 literal, a receiver} or `multicast`
{`interface`: IPv4 literal, the host's address on the lighting network}: sent to
239.255.(universe ÷ 256).(universe mod 256) out of that interface with TTL 1 (the group
stays on the lighting network) and multicast loopback on (a receiver on the rig's host hears
it). The rig only sends to the group and never joins it, so it emits no IGMP. The interface
is named by its address, so that address must be static; a send that fails drops the socket
and the next packet sets up a new one (an interface re-created under the daemon), except a
send refused for a full send buffer: that frame is lost and the socket kept. Not done:
no universe discovery packets (a source browser does not list the rig), no synchronisation
packets (Synchronization Address 0), IPv4 only.
With `monitor_at_start` on, each `stream.open` that succeeds while rig measurements exist is
recorded in the rig settings (turning it on with a stream open records that one). A daemon
started with it on and a recorded stream opens that device itself, after restoring the
autosave: the same inputs, rate and buffer, no output channels and no loopback, so the
generator has nothing to play on (`gen.arm` is `invalid`) until a client opens a stream of
its own. A failed open is logged and tried again on the audio recovery's backoff (1 s
doubling to 30 s) until it opens or a client opens or closes a stream, never while a client's
device preview is open (its open would close the preview). `stream.close`, and
a `stream.open` of another backend or input device, are allowed while rig measurements
run; the daemon logs a warning and the reply carries one (§3.1): `rig_monitor_blind` (the rig
meters stop metering) or `rig_monitor_moved` (they meter the new device's inputs), each
listing the rig measurements (`meas`).
With `resume_stream_at_start` on, `resume_stream` follows a client's `stream.open`,
`stream.replay` and `stream.close`: after each that opened or closed a stream (whether it
succeeded or not) it is the live stream open then as it opened (outputs, loopback, remote inputs
and all, with the backend, devices, sample rate and buffer it resolved to, never a default), or
nil when none is open, a recording plays, or the close came from a client; a client's
`file.load` that reopens the open stream with other remote inputs moves it too (one whose stream
does not reopen leaves the stored stream as it was). A close (and a replay, once its checks
pass) is written before the stream closes, an open before the reply goes out, so a power cut a
moment later resumes what was in force; a replay refused in its checks forgets nothing. A write
that fails leaves the change in force for this run: every reply that touches it warns
(`resume_not_stored`), `resume_stream` keeps saying what the file holds, `resume_not_stored`
gives the reason, and the daemon writes the change again 1 s doubling to 60 s apart until it
can, or never, when the rig settings store refuses every write (`resume_not_stored` then ends
"until ac2d is restarted"). The monitor at start's capture-only stream is never stored; the
stream the resume reopened is the stored one, and a client's change to it (a session load) moves
it. A command that leaves the stream as it was changes nothing stored. Turning the setting on
opens nothing and takes the stream a client opened, if one is open; turning it off sets
`resume_stream` to nil and ends this run's attempts. The stored stream, its reason and
`resume_progress` change without moving `rig.rev`, so an open or a close never makes a client's
pending rig setting a conflict.
A daemon started with it on and a `resume_stream` first writes the rig settings file; one
that cannot be written resumes nothing (a close it took could not be kept): the monitor at
start stands in where it applies, and `resume_progress` is `not_resumed` with the reason.
Otherwise it opens exactly that stream after restoring
the autosave and before any client, with the generator disarmed (a session never holds it
armed) and the max level computed as at every start; the restored measurements start
on it. A remote input whose rig is not up does not hold the open back: it waits for its rig as
at a client's `stream.open`. A stream that does not open as stored (a device gone or with
fewer channels, a default that resolves to another device now, a backend error) opens
nothing else with outputs; `resume_stream` is kept for the next start either way. Where the
monitor at start applies (on, rig measurements, a recorded stream) its capture-only open
stands in and the stored stream is not tried again in this run; else the audio stays closed
and the stored stream is tried again on the recovery backoff for 120 s after the start, never
while a client's device preview is open (the preview is never closed for it), until it opens
or a client opens or closes a stream; then this run gives up, and where the monitor at start
applies its capture-only attempts take over, without end as with the resume off (a device
that comes later opens capture-only, never with outputs). `ResumeProgress` is `{type:
"idle"}` (resumed, nothing to resume, or a client opened or closed a stream or turned the
setting off since), `{type: "waiting", window_s: u32, error: str}` (the next attempt is due;
the attempts end `window_s` seconds after the daemon's start, a span so that no viewer reads
it against its own clock; `error` is the last one's) or `{type: "not_resumed", error: str,
capture_only: bool}` (given up for this run; `capture_only`: the monitor at start's
capture-only open stands in, or is tried). The setting and the stream are
the current file's word only: a previous copy of the file, read when the file is damaged,
never turns the setting on nor supplies `resume_stream`, and a lost setting reads as off.
The journal says what was reopened (and at which attempt, for a late device) or why not.
A `Cue` = {`ok`, `near`, `over`, `fault`: `CueAction` \| nil} says what each state does;
`CueAction` = {`osc`: `OscMessage` \| nil (sent on entering the state and repeated), `dmx`:
[`DmxSet`] (the levels the state holds while it is current)}. `DmxSet` = {`channel`: u16
1–512, `value`: u8, `snap`: bool}; a channel outside 1–512 fails to decode. A changed cue
frame fades over `artnet_fade`, except a channel whose winning level (the highest; at a tie,
any of them) is a `snap` set: it jumps there at once (a strobe, a relay, a warning lamp).
`DmxLevel` = {`channel`, `value`} is a level with nothing to say about fading. `ArtnetTarget` = {`addr`:
`"ip:port"` (a node's IPv4 address; a subnet's broadcast address is accepted, not
recommended by Art-Net 4; Art-Net's port is 6454),
`universe`: u16 0–32767 (0 deprecated by Art-Net 4), the 15-bit Port-Address: net (bits 14–8) · sub-net (7–4) ·
universe (3–0); above 32767 fails to decode}. The cue sits on each limit (`LeqWindow.cue`, `PeakLimit.cue`, `BandWindow.cue`,
`PredictedWindow.cue`) and on the meter (`SplConfig.cue`). `OscMessage` = {`path`: str (a
leading `/`, then printable ASCII without space or any of `#*,?[]{}`, at most 128 bytes;
anything else fails to decode), `args`: [`OscArg`], `append_level`: bool (append the judged
level, dB SPL, as a trailing float)}; `OscArg` = {`type`: `int` \| `float` \| `str`, `value`:
i32 \| f32 \| str}.

**Server (`server.*`).** `server.info` → `ServerInfo` {`local`, `network`, `interfaces`,
`toggle`, `recordings`}. `local`: `LocalServer` (tagged by `type`) \| nil: `embedded` (in its
client's process; only test daemons, the app spawns `ac2d`) \| `local` {`ctrl`, `data`} (the
pair served for the daemon's whole life, this machine only; the OS user is the trust
boundary); nil to a network client, which has no use for this host's local endpoints.
`network`: `NetworkServer` {`setting` (`NetSettingView`, tagged by `type`: `host`
{`setting`: `NetSetting`} to a client of the local pair \| `peer` {`setting`: `off` \| `on`
\| `fixed`} to a network client, which is told neither where the rig binds nor whether
the setting is kept), `status` (`NetStatusView`, tagged by `type`: `host` {`status`:
`NetStatus`} to a client of the local pair \| `peer` {`status`: `PeerNetStatus`} to a
network client; `NetStatus`: `off` \| `listening` {`ctrl`, `data`} \| `waiting` {`reason`} \|
`failed` {`reason`}; `reason` `NetReason`: `address_in_use` \| `interface_missing` \|
`address_missing` \| `zap_failed` \| `no_server_key` \| `not_handed_over` \| `other`
{`detail`}; `PeerNetStatus` is the same with `reason` a plain `NetReasonKind` string, `other`
without its `detail`: the OS's words about the host stay on it), `server_key` (Z85) \| nil (made
at the first turn-on), `fingerprint` \| nil, `advertised_as`: string \| nil (the mDNS name),
`authorized`: [`AuthorizedClient` {`name`, `key`, `fingerprint`, `role`: `ClientRole`}]
(to a viewer: its own entry only),
`refused`: [`RefusedKey` {`key`: string \| nil (nil: not CURVE), `fingerprint`: string \|
nil, `address`, `count`, `last_at`: WallNs}] \| nil, newest first, at most 32; nil to a
network client, which gets the authorized names and public keys (pairing shows them) but
not who else knocked, or from where}. `toggle` (`NetToggle`, tagged by `type`, per asker):
`allowed` \| `fixed` (`ac2d --listen`) \| `unavailable` {`reason`: `in_process` \|
`no_key_store` (no key files, so no server key) \| `not_local` (the asker is a network
client)}: whether `server.network` from this client may switch the network, the same
answer the command gives it (one function decides both). `NetSetting` is tagged by `type`: `off` {`kept`: `NetChoice` \| nil
(where it was last on, where a turn-on with nil `bind` and `port` goes; nil until it was
first on), `saved`} \| `on` {`choice`: `NetChoice`, `saved`} \| `fixed`
{`listen`: the `ac2d --listen` address as given; nothing is kept, the command line is the
setting}; `saved` (`NetSaved`: `saved` \| `not_saved` {`reason`: `store_read_only` \|
`unreadable` {`detail`} (left as it is, never written over, until a restart reads it) \|
`damaged_in_place` (could not be set aside; each change tries again before it writes) \|
`no_store` \| `write_failed` {`detail`}}) says whether it outlives a restart. `NetChoice`
{`bind`: `NetBind`, `port` (ctrl; data on the next)}. `NetBind` is tagged
by `type`: `all` (every IPv4 interface) \| `interface` {`name`} (resolved at each bind: its
first IPv4 address, else its first global IPv6 one) \| `addr` {`addr`: the address as
text}. `interfaces`: [`NetInterface` {`name`, `addrs`: [address as text], `up`}], the
host's interfaces read at each `server.info`, loopback left out; empty to a network
client. `recordings` (`Recordings`, tagged by `type`): `off` (this daemon does not
record) \| `dir` {`dir`: where `rec.start` records on the daemon host} \| `kept` (it
records; where is not told to a viewer). `auth.authorize` adds `key` under `name` with `role` to the
authorized-clients file (atomic write) and to the running handshake check; `auth.revoke`
removes `name`. `ClientRole` is tagged by `type`: `operator` \| `viewer` \| `rig`
{`rig_id`} (§3.5); `auth.authorize` takes `operator` or `viewer` (`invalid` for `rig`:
a rig is admitted with `auth.admit_rig`, and for a name admitted as a rig: `auth.revoke_rig`
it first). The same key given again with another role changes the role: the key's
connections are dropped by the revoke rule below and come back with the new role, and an
operator made a viewer loses a generator lease it holds then (output fading out, its sweep
or dynamics run aborted, as on lease expiry). Making the requesting client's own key a
viewer is `refused`, as revoking it is; so is any `auth.authorize` that changes the
requesting client's own name's key or role (a name it does not hold may be changed). A revoked or replaced key's requests are `refused`, its data connection is
dropped at once (its subscriptions and audio end) and it cannot connect again. A connection
is bound to the key it authenticated with, so authorizing a different key under a revoked
name does not let a connection made with the old key act again: the rule above holds for
the old key. Both answer the new
`server` info, with the network on or off (the key list is kept either way); an `embedded`
daemon, which has no key files, answers `unsupported`. A name is 1–64 characters
without whitespace. A name given again replaces its key (and kind): the connections of the
key it had are dropped by the same rule. `invalid` for a key already under another name or
a malformed key; `not_found` for revoking an unknown name; `refused` for revoking the
requesting client's own name (that would lock the operator out). Any operator may use them,
local or over the network; a viewer may not (§3.5).

`server.network` {`enabled`, `bind`, `port`} turns the network listener on or off while the
daemon runs; a nil `bind` or `port` keeps the one set before (at first `all` and 47820, data
on the next port). Turning on keeps its choice; turning off keeps the one it was on at (or a
`bind` or `port` given with it) as `kept`, in `network.json` too; a plain turn-off checks
nothing it keeps. Only a client of the local pair may send it (`refused` over the network,
`toggle` `not_local`: a remote app could otherwise cut itself and every other one off); `refused` when `ac2d
--listen` fixed the network for the daemon's life (`setting` `fixed`), `unsupported` on an
`embedded` daemon or one without key files; a port of 0 or 65535 (data needs the next
one) or one the local endpoints use, and an empty interface name or one with control
characters, are `invalid`. The first turn-on makes the server key; when it cannot be made
the turn-on is `refused` with the reason and the setting is left as it was. Turning on binds a new CURVE pair beside the local one, the
stream untouched: an open stream is served to the new pair's clients at once. Turning
off sends every network data connection the `network_off` notice (§5.8), then closes the
pair: their subscriptions end and a lease they held runs out as on any lost connection
(fading out). Turning on at another bind or port moves the pair. The daemon keeps the
setting in `network.json` beside its other settings (`saved`); a damaged file, one of
another version, or one `server.network` would refuse, is set aside (`damaged_files`, kind `network_settings`) and the network
starts off. Answers the new `server` info; `State.server` follows.

**Remote inputs (`auth.admit_rig`, `auth.revoke_rig`, `rig.pair`, `rig.unpair`,
`rig.shared_clock`, `source.state`).** A rig takes another rig's
inputs over a link of its own: it connects to the other rig's ctrl and data endpoints under
CURVE with its own server key pair as the client key. The other rig must first admit that
key with `auth.admit_rig` {`key`, `rig_id`, `name`}: an authorized-clients entry with the
role `rig` {`rig_id`: the admitted rig's id}.
Admitting a key already listed as that rig, under whatever name, is done already: it changes
nothing. Admitting a name already present replaces its entry, admitting the rig's own id is
`invalid`, and so is admitting onto an app's name (`auth.revoke` it first); a replaced or `auth.revoke`d key follows the revoke rule above (requests
`refused`, data connection and audio dropped at once, no reconnect). `auth.revoke_rig` {`rig_id`} removes
every entry admitted as that rig, and only those: an operator's client authorized under the
same name stays (`not_found` when no entry is that rig's). An
admitted rig may send `hello` and `source.state` and nothing else (`refused`), and is sent
only `audio/<channel>` and `source/levels` frames (§5.1) and the §5.8 notices (`network_off`,
`rejoin`); no `ka`. `source.state` → `SourceState` {`rig`, `name`,
`clocks` (`Clocks`, with its `stamp_map`), `stream`: `SourceStream` \| nil
{`incarnation` (`StreamIncarnation` {`daemon`, `epoch`}), `sample_rate_hz`,
`buffer_frames`, `replaying`, `capture_stamps` (whether its backend stamps capture
times), `device_latency`: `DeviceLatency` \| nil {`input_frames`, `output_frames`,
`stamps_at_converter`} (what its backend states, not measured; `stamps_at_converter`: the
capture stamps have `input_frames` taken off already, as JACK's), `inputs`: [`SourceInput`
{`channel`, `spare` (a spare input: not from the device's converters), `setup`: `InputSetup` \| nil,
`cal_status`, `calibration`: `CalEntry` \| nil, `curve`: `SourceCurve` \| nil
{`reference`: `MicCurveRef`, `freq`: [f64], `gain_db`: [f64]}}]}}: all of the stream an
admitted rig sees. `rig.pair` {`peer`: `RigPeer` {`rig`, `name`, `ctrl` (`tcp://host:port`, port 1 … 65534;
its data endpoint is the next port, as a rig serves the network), `key` (the other rig's
server key, Z85), `shared_clock` (the operator states that its interface runs on this
rig's sample clock)}} adds one rig this rig takes inputs from, in place of an entry
for the same rig; a name another paired rig holds is `invalid` (unpair that rig first: an
entry is found by its name, and replacing it would drop that rig and its feed); `rig.unpair` {`rig_id`} removes that rig's entry
(`not_found` when there is none); `rig.shared_clock` {`rig_id`, `shared`} sets that entry's
`shared_clock` (`not_found` when there is none): stated, the pair's relation reads
`shared_clock` and nothing of its timing is judged, tracked or gated. Each leaves the other entries as they are, kept in the rig
settings; the links follow at once. A running stream's joined feed starts over only when
an entry it takes inputs from changed or went; pairing or unpairing another rig leaves it
running. A rig whose network was never turned
on has no key yet, so its links stay `no_server_key`; once it has one they link with the
network off too (a link is an outgoing connection).

The stream carries every output it opened: arming routes the generator to
`settings.outputs` without reopening the stream (same stream epoch; running measurements,
and on JACK every port connection, stay). Re-routing while firing fades out, switches and
fades back in. Arming, firing and re-routing make no port connection. On JACK the daemon
connects only when the stream opens (and reopens as opened): the stream's
`stimulus_outputs` and its loopback output, and only those, to the physical playback ports
of the same number as the device listing names them (output 1 → the first playback port);
it removes the connections it made for outputs no longer chosen and never touches
connections made by anyone else.

#### Measurements (`meas.*`)

`meas.colour` sets the colour family a measurement's curves are drawn in
(`ColourFamily`: `{type: hue, index}` with `index` 0 … 7, or `{type: neutral}` (grey);
nil: the family its id gives). It is `Measurement.colour`, kept in sessions and the
autosave; the job, its averages and `config_rev` are untouched. Families are the display's:
clients take chosen families first and give the others the rest by id. `invalid` for a
math trace (drawn in its owner's colours) and for an index past 7.

`meas.layout` sets the panes a client shows while the measurement is selected, or clears
them (nil). It is `Measurement.layout`, kept in sessions and the autosave (and so in
session archives); the job, its averages and `config_rev` are untouched; `meas.update`
keeps it and `meas.delete` takes it with the measurement. Last write wins: a client puts a
layout it receives for the measurement it has selected on screen and never sends it back.
`automatic` true is a client's first screen for a measurement that had no layout, stored so
every client brings the same panes: no operator's change, so a working state with no unsaved
changes is still not `dirty` after it (the autosave keeps the layout all the same); false is
any other write.
A `PaneLayout` is a tree: `{type: pane, pane: LayoutPane}` or `{type: split, axis: row |
column, ratio, a: PaneLayout, b: PaneLayout}` (`row`: `a` left; `column`: `a` on top;
`ratio`: the share `a` takes, strictly between 0 and 1). `LayoutPane` is {`kind`,
`transfer_view`, `spectrum_view`, `spectrum_camera`, `spl_view`, `sweep_view`,
`programme_view`, `sweep_reference`, `sweep_peaks`, `dynamics`, `chrome`, `min_max`,
`display`, `content`, `levels`, `plates`}
(snake_case enums, `ac2_proto::model::layout`): its kind (`transfer`, `spectrum`, `spl`,
`distortion`, `programme`, `walk`, `dynamics`), the view of each kind it may be turned into (`spectrum_view`:
`spectrum`, `spectrograph` or `spectrograph_3d`; `programme_view`:
`meters` or `goniometer`; a goniometer on a pane that meters no pair draws its meters), its
display switches (`sweep_reference`, bool: the sweep pane draws the reference input's own
harmonics behind the measurement's; `sweep_peaks`, bool: the sweep pane marks and lists
its response's peaks and dips; `min_max`, bool: the min / max band behind the live
curves is on, the switch alone: what a band held is the daemon's, §3.2 *Holds*, kept while
a client subscribes to it, and is in no layout), how it draws (`display`, required:
{`phase_view`: `wrapped` \| `unwrapped` \| `group_delay`;
`coherence_placement`: `pane` \| `overlay_on_magnitude`; `distortion_unit`: `db` \|
`percent`; `ir_axes`: {`time_ms`, `amplitude`: {`lo`, `hi`} or nil for the whole response
and the fitted amplitude, `level_db`: {`lo`, `hi`} dB re the peak}; `leq`: {`style`:
`columns` \| `tiles`, `history` bool}; `legend_hidden` bool; `freq_hz`: {`lo`, `hi`} Hz or
nil for the home range of the rig's rate, the frequency axis of a `transfer`, `spectrum` or
`distortion` pane (nil on every other kind's), the range the operator zoomed to, never cut at
a rig's Nyquist frequency: a client shows it cut there and stores it whole; a client puts one
range on every frequency pane of a layout, stacked panes reading one frequency at one x, and
stores a zoom or pan once it rests, not each step}; an axis not finite with `hi` above `lo`,
a time axis beyond ±86 400 000 ms (a day, the longest capture), an amplitude beyond ±100 FS
or narrower than 1e-6 FS, a level beyond ±300 dB or narrower than 1 dB, or a frequency axis
outside 0.1 Hz … 1 MHz is refused with `invalid`), the
Dynamics pane's view and picks (`dynamics`, required: {`view`: `steps` \| `envelopes` \|
`release` \| `table`; `a`, `b`: a `DynamicsSide`, `{type: default}`, `{type: off}` (B only;
A off is `invalid`) or `{type: curve, rig, trace, input}`; `step`: {`level` dBFS, `burst` s},
finite with the burst above 0, or nil for the middle level and longest burst; `metric`: the
Steps column, `gr_end`, `attack_tau`, `attack_2db`, `settle_0_5db`, `overshoot`,
`release_tau`, `recovery_2db`, `recovery_0_5db`, `thd_attack`, `thd_settled`,
`thd_release`, `thump_start`, `thump_end` or `drift`; `thd`: Envelopes draw THD; `all_levels`:
Release draws every level of A}), where
its 3D spectrograph is seen from (`spectrum_camera`, required: {`yaw_deg` i8 within ±80,
`pitch_deg` u8 within 2 … 75, `zoom_step` i8 within −8 … 4}; a camera outside a range is
refused with `invalid`, never clamped: a rule of `spectrum_camera` alone, other fields state
their own), what it
shows (`content`, required, a tagged map, each reference carrying the rig whose id it is), the
level axis ranges the operator set on it (`levels`: {`transfer`, `spectrum_dbfs`,
`spectrum_spl`, `distortion`}, each {`lo`, `hi`} dB or nil, nil being framed by the client
when the pane first shows a curve) and where its readout plates sit (`plates`: {`legend`,
`readout`, `mark`, `peaks`, `harmonics`, `loudness`}, each {`at`, `scale`}; a `plates` map
holds all six; a pane kind without a plate keeps its slot at the default; `harmonics` is the spectrum's reading
of the generator's sine (§3.2 *Harmonics of the generator's sine*); `loudness` is the Programme pane's loudness
readout, docked beside or above the bars and sized from the room it gets while `at` is nil
(its `scale` then only sizes it once floated): `at` nil for the client's own placement or
[x, y], each in 0 … 1, the plate's top-left corner as a fraction of the room the plot leaves
around the plate, so a dropped plate stays inside its plot at any pane size; `scale` the
plate's text size, 1 being the theme's).

`PaneContent` is one of:

| `type` | fields | on |
|---|---|---|
| `nothing` | — | any pane: nothing picked |
| `curves` | `entries: [PaneEntry]`, 1 … 33, the lead first | `transfer`, `spectrum`, `distortion`, `dynamics` |
| `meter` | `rig`, `meas` | `spl`: its one meter |
| `inputs` | `rig`, `inputs: [u16]`, 1 … 8 zero-based device inputs | `programme` |
| `pair` | `rig`, `left: u16`, `right: u16` | `programme`: the stereo pair it meters |
| `walk` | `rig`, `walk: WalkId` | `walk` |

A `PaneEntry` is {`rig`, `what`}; `what` is `{type: group, meas}` (a measurement's group: its
live curve, its math traces, its shown stored traces, what is filed under it now and later),
`{type: live, meas}` (one live curve, a measurement's or a math trace's) or `{type: trace,
trace}` (one stored trace). The lead names the pane and owns its readouts; the entries after
it are drawn behind it, nearest first, tagged as compared. `rig` is `{type: this_rig}`, the
daemon storing the layout, or `{type: rig, id: RigId, name}`, another rig by its id (never
its CURVE key), whose ids are that daemon's, kept opaque here and resolved by the client;
`name` is for the operator while that rig is absent.

`invalid` for a ratio out of range, for more than 16 panes, for a level range not finite
with `hi` above `lo`, for a plate `at` outside 0 … 1 or a `scale` not finite and positive,
for content on a pane of another kind (the table's last column), for `curves` with no entry,
more than 33 or one twice, for inputs none, more than eight or one twice, for a pair of one
input, and for a `live` or `trace` entry of this rig that a `group` entry in the same pane
already draws (the trace filed under that measurement, its live curve or a math trace it
owns). Ids of this rig are not looked up when stored: deleting a measurement, a trace or a
walk takes its entries out of every layout (an emptied pane becomes `nothing`; one more
`measurement` change per layout it was in), and so does loading a session. Another rig's
entries are kept as they are. The focused pane, a maximised or full-screen pane and the
window are each client's; a session file's layout that is not valid is dropped on load.

`meas.offset` sets the display offset of the measurement's live curves, in dB: display
only (its frames carry the measured levels), drawn in every pane that
draws the curve. It is `Measurement.offset`, kept in sessions and the
autosave; the job, its averages and `config_rev` are untouched. `invalid` unless finite and
within ±200 dB; a session file's that is not is 0 on load.

`meas.polarity`, `meas.coherence_mask` and `meas.phase_reference` set how a transfer
measurement's curves read, display only like the offset, and kept the same way
(`Measurement.polarity`, `.coherence_mask`, `.phase_reference`, in sessions and the
autosave; job, averages, `config_rev` and `edit_rev` untouched). Every client draws the
measurement's panes with them. `polarity` (`normal` \| `inverted`) adds 180° to the live
curve's phase (its legend tags it `inv`). `coherence_mask.below` hides the live curve where
its γ² is under it (nil: nothing hidden), `invalid` unless 0 < below < 1. `phase_reference`
is the curve the panes' phase is drawn relative to (nil: none): `CurveRef` tagged by `type`,
`live` {`meas`} or `trace` {`trace`}; a missing one is `not_found`. All three are `invalid`
on a measurement that is not a transfer one, which always holds `normal`, nil, nil; a
session file's that does not hold them is those on load. A reference whose curve is deleted
later stays and draws no relative phase, as a pane's entry of it would.

`meas.visible` shows or hides the measurement's live curves (`Measurement.visible`, `true`
for a new one), on every client and in every pane that would draw them: display only, the
job runs on and its frames keep coming, so a curve shown again is current at once. Any kind
of measurement takes it; it is kept like the offset (sessions, the autosave, and a rig
meter's in the rig settings; job, averages, `config_rev` and `edit_rev` untouched).

`meas.eq` edits the measurement's EQ what-if sets (`Measurement.eq: [EqSet]`, transfer and
sweep measurements; `docs/design/eq-overlay.md`); the job and `config_rev` are untouched.
`EqEdit` (tagged by `type`): `new` {`name` \| nil (the next free `EQ n`), `realisation` \|
nil (digital at the stream rate), `peak_q` \| nil (`half_gain`), `sections`} — also
predicts the live curve —, `put` {`set`, `base`: u32 (the set's `rev` the edit was made
on; another is `conflict` with `detail: eq_conflict {set, rev}`, the current rev), `body`:
`EqBody`} (replaces what the set holds, `rev` + 1), `delete` {`set`} (its filter curve and predictions go with it), `mark` {`set`,
`clear`} (snapshots the set as `in_console`, or clears it), `predict` {`set`, `curve`:
`Operand` (`meas` = this measurement's live curve, or `trace` = one of its transfer
traces), `on`} (creates or deletes the math trace `curve × EQ`), `copy` {`set`, `to`}.
`EqSet` = {`id`: `EqSetId`, `rev`, `body`, `in_console`: `EqSnapshot` \| nil, `trace`: the
set's filter curve, a locked transfer trace with `source.eq` {`meas`, `set`, `rev`} whose
columns the daemon recomputes on every edit and load (`rev`: the set's rev they are of; a
client refetches the data when it changes)}. `EqBody` = {`name`, `realisation`
(`digital` {`sample_rate_hz`} \| `analog`), `peak_q`: `PeakQ` (`half_gain` \| `minus3db_from_peak` \|
`band_pass`, the default reading of a peaking section's Q), `enabled`, `sections`:
[`EqSection` {`enabled`, `shape`: `EqShape`}]}; `EqSnapshot` = {`set`, `rev`, `body`}.
`EqShape` (tagged by `type`): `peaking` {`f`, `gain`, `bw`, `q_measured`: `PeakQ` \| nil},
`low_shelf` / `high_shelf` {`f`, `gain`, `order`: `first` \| `second` {`slope`:
`ShelfSlope`}, `f_at`: `midpoint` \| `corner`}, `high_pass` / `low_pass` {`f`,
`alignment`: `butterworth` \| `linkwitz_riley` \| `bessel` {`norm`: `phase` \| `delay` \|
`minus3db`}, `order`}, `high_pass_q` / `low_pass_q` {`f`, `q`}, `notch` / `band_pass` {`f`,
`bw`}, `all_pass_1` {`f`}, `all_pass_2` {`f`, `q`}, `gain` {`gain`}, `polarity`, `delay`
{`seconds`}, `biquad` {`b0`, `b1`, `b2`, `a1`, `a2`, `sample_rate_hz`}, `response` {`trace`}.
`Bandwidth`: `q` {`value`} \| `octaves` {`n`}; `ShelfSlope`: `q` {`value`} \| `s` {`value`} \|
`octaves` {`n`}. `invalid` with the section's number and reason for a refused section (f at
or above fs/2, Q outside 0 … 100, gain beyond ±30 dB, an order the alignment lacks, an
unstable biquad, a `response` naming no transfer trace…), for more than 8 sets or 64
sections, and for a `predict` curve not of this measurement. A capture records the marked
snapshots of its measurement in `TraceMeta.eq_in`; a math capture of a prediction records
the set as it was (its columns contain it).

```
MeasConfig     { name: string, kind: MeasKind, scope: MeasScope,
                 stimulus: StimSpec | nil }
MeasKind = {type: "transfer", config: TransferConfig} | {type: "spectrum", config: SpectrumConfig}
         | {type: "rta", config: RtaConfig} | {type: "spl", config: SplConfig}
         | {type: "math", config: MathConfig} | {type: "sweep", config: SweepConfig}
         | {type: "dynamics", config: DynamicsConfig}
         | {type: "level_steps", config: LevelStepsConfig}
TransferConfig { reference_input: u16, measurement_input: u16, averaging: TfAveraging,
                 resolution: TransferResolution, smoothing: Smoothing | nil,
                 depth: DepthPolicy, lf_window: LfWindow, peak: PeakMode }
TransferResolution = {type: "grid", grid: Resolution} | {type: "bins"}
SpectrumConfig { input: u16, resolution: SpecResolution, window: Window,
                 averaging: SpecAveraging, smoothing: SmoothingFraction | nil,
                 level: SpecLevel, display: SpectrumDisplay }
RtaConfig      { input: u16, fraction: BandFraction, f_lo: Hz, f_hi: Hz,
                 weighting: Weighting, averaging: SpecAveraging, display: SpectrumDisplay }
```

An RTA's bands run from the one `f_lo` lies in to the one `f_hi` lies in (20 Hz … 20 kHz in
thirds: 31 bands, the first centred at 19.95 Hz); those not wholly below half the sample rate
are left out. The `grid` of its frames lists them.

`MeasConfig` = {`name`, `kind`, `scope`: `MeasScope`, `stimulus`}. `stimulus` is the stimulus a
live measurement is measured with (transfer, spectrum, RTA and SPL only: any other kind with
one is `invalid`, since a sweep or dynamics measurement plays its own); nothing plays it until
a client arms it with `gen.arm`. `nil` (or absent): none kept. A stimulus is checked when it is
set (`meas.create`, or a `meas.update` that changes it): a finite level ≤ 0 dBFS, at least one
route, outputs listed once each and of the open stream, each trim finite and ≤ 0 dB, a period a
power of two of 1024 … 16777216 samples, frequencies below half the stream's rate (`invalid`),
and a level at most the max level in force (`refused`). One kept from before is not held to a
max lowered since: the arm refuses it then. A `meas.update` changing only `stimulus` leaves the
job running (`config_rev` stays). It is a `StimSpec` (§3.2, generator commands): the signal
with its level (and a noise's band), and the routes with their trims, as the measurement's
generator plays it once armed. The signal has no sweep: a sweep is unrepresentable, and so is a
band on a sine. `name` follows the rule of every name an operator gives (`meas.create`,
`meas.update`, a trace's `TraceEdit.name`, a walk's `name`): not blank, at most 128 characters
(a walk's 64), else `invalid`. A name a session file or the rig settings keep is not held to it
on load; it is checked when renamed. `scope` is `session` (the working session's: saved in
session files, replaced by a load) or `rig` (the rig's, SPL meters only: kept with the daemon's
rig settings, never in a session file; a load, a new session, a salvage or the autosave restore
leaves it running with its log, Leq history and judgements, and a restarted daemon brings it
back with its id). A `meas.update` changing `scope` moves the measurement between them under
the same id; a change to a rig measurement is refused (`refused`) when the rig settings cannot
be written. Session and rig measurements share one id counter; a loaded session file whose ids
rig measurements hold has those measurements (and every reference to them) numbered past the
counter. Its SPL log is kept apart from the autosave (`ac2d --rig-logs`) and carries on after a
restart. Traces are always the session's: a stored trace or math trace filed under a rig
measurement is saved in a session file without an owner (as an import), and a load replaces it
like any other.

`meas.update` carries `base`, the measurement's `edit_rev` the edit was made on. Another
`edit_rev` (its configuration changed since, by any client or the daemon) is `conflict`
with `detail: stale_meas {meas, edit_rev}` (the current `edit_rev`): the client re-reads the
measurement rather than overwrite that change. `edit_rev` is the rev of the commit that
created the measurement or last changed its `config` (name, kind with all its settings,
display ones included, scope); the daemon stamps it on every commit by comparing the
configuration with the stored one, so a commit that leaves it (running, `grid_id`, colour,
offset, polarity, coherence mask, phase reference, shown or hidden, layout, EQ sets: a start or stop, a job restarted or moved to another grid, panes
laid out or pruned) leaves `edit_rev`, and a `meas.update` made before it still goes
through: it writes none of those fields. `meas.colour`, `meas.offset`, `meas.polarity`,
`meas.coherence_mask`, `meas.phase_reference`, `meas.visible`, `meas.layout` and `meas.eq` take no
`edit_rev` base and are last write wins (`meas.eq put` names its set's
`rev`). Every reply that carries a measurement carries it as committed, so a client making
several configuration edits in a row takes the next `base` from the reply before, or from
its mirror when the event came first: the measurement's `rev`, moved by every commit of it,
says which of the two is the newer.

`meas.update` replaces the configuration and restarts a running job (averages start over;
a spectrum's new `resolution` (§3.2 *Spectrum resolution*) or `window` included: frames of
the new `config_rev` carry the new grid's `grid_id`; a spectrum named by a math trace
keeps its `resolution`, `refused` otherwise), except when a transfer or spectrum measurement's configuration differs only in `smoothing`
(and the name): display smoothing then changes in place, averaging goes on, and the first
`tf` / `spec` frame with the new `config_rev` carries it (`TfMeta.smoothing`,
`SpecMeta.smoothing`). Smoothing is fractional-octave (`SmoothingFraction`: `third` \|
`sixth` \| `twelfth` \| `twenty_fourth` \| `forty_eighth`; Hann kernel in log frequency, 1.5×
the nominal width so its noise bandwidth is the nominal one) and applies to transfer
functions and narrowband spectra; RTA bands already are fractional-octave.

- **Transfer** (`TransferConfig.smoothing`: `Smoothing` \| nil; `Smoothing`: `fraction`,
  `mode` `magnitude` \| `magnitude_phase`). Magnitude is power-averaged on the log grid;
  `magnitude_phase` (what the front ends set) also averages the phase, unwrapped within each
  run of valid columns. Unwrapping follows the smaller step between neighbouring columns, so
  a residual delay `τ` with `τ·Δf > ½` between columns (48 ppo: `τ·f > 34`, e.g. 3.4 ms at
  10 kHz) cannot be followed: set the delay first. `magnitude` keeps the measured phase.
- **Spectrum** (`SpectrumConfig.smoothing`: `SmoothingFraction` \| nil). Bin power is
  averaged over the kernel on the linear FFT bins, each bin weighted by its width in log
  frequency (`1/f`); DC and bins narrower than the kernel pass through, and bins without
  power (no finite level) are gaps the kernel never crosses. Smoothing runs on every bin,
  before the bins are gathered into the frame's display columns (§5.4). A smoothed bin is
  no longer the tone level of that bin: frames say so (`SpecMeta.smoothing`) and clients
  label it. A density (`level: density`, below) is smoothed as a density: the kernel
  averages power per hertz.
- **Spectrum and RTA display** (`SpectrumConfig.display`, `RtaConfig.display`:
  `SpectrumDisplay`): how clients draw the measurement, kept with it so every client draws
  it the same and a session file restores it. `style` (`SpectrumStyle`: `line` \| `fill` \|
  `bars`; narrowband curves asked for `bars` draw as `line`), `peak` (`PeakMode`: `off` \|
  `hold` \| `track`: with `hold` the daemon keeps a peak hold (*Holds*, below) and clients
  draw it, with `track` they mark and list the curve's highest peaks and deepest dips, found by
  themselves, and draw no hold), `spectrograph_span_s` (u32: 10 \| 30 \| 60
  \| 120, `invalid` otherwise) and `spectrograph_colours` (`Colormap`: `viridis` \| `magma`
  \| `inferno` \| `cividis` \| `grey` \| `ice`). A configuration that differs only in `display`
  (and the name) changes nothing the daemon computes: the job, its averages and the
  measurement's `config_rev` stay as they are. A math trace on the spectrum pane draws
  with its owner's display.
- **Transfer peak mode** (`TransferConfig.peak`: `PeakMode`, as a spectrum's
  `display.peak`): what clients draw over the live magnitude, the marks their own and the
  hold the daemon's. A configuration that differs only in `peak` (and the name) changes
  nothing of the curve: the job, its averages and the measurement's `config_rev` stay as
  they are. A math trace on the transfer pane draws with its owner's mode.
- **Holds** (`hold/<meas>/peak`, `hold/<meas>/min_max`): the highest level each column of a
  transfer function's magnitude, a spectrum, an RTA or a math trace has had, and the band
  between its lowest and highest. The daemon folds in every result it forms, as its live
  frame draws it (calibration, smoothing, columns), whether or not a client reads that
  frame, so a burst between two frames a client gets is held, and all clients see one hold.
  Columns with a `validity` bit, without a finite level, or of a transfer function with a
  coherence under the measurement's mask (compared as `coh` is carried) add nothing. The
  peak hold is kept while the measurement's peak mode is `hold` (a math trace's: its
  owner's); the band while a client subscribes to it, on the start of which it is empty.
  With neither, nothing is formed for them. A hold starts over with the measurement's
  `config_rev` (not with a delay's), another `reading` (`HoldReading`: unit, spectrum
  level, calibration, mic curve), another grid and a new stream; the band also with the
  coherence mask. It goes on over a stop and a start. `meas.hold_clear` starts it over for
  every client: of a running measurement from the result its job stands at, after any
  `meas.reset` sent before it; of a stopped one it is sent empty (every column NaN). It is
  `invalid` for a kind without a live curve. `meas.reset` alone leaves the holds. A client
  draws a hold over a live curve only when its `config_rev` is not older than the
  measurement's, its `reading` and `grid_id` are the curve's and, for a band,
  `blank_below` is the measurement's mask.
- **SPL** (`SplConfig`): any change on the same `input` — `weighting`, `time_weighting`,
  `peak_weighting`, the Leq windows and peak limits (`leq: LeqConfig`), the measuring-position
  correction (`position`), the name — applies in place; the
  meter, its log and its windows go on (§3.2, SPL log). The meter runs every frequency
  weighting with every time weighting (and the peak with C and Z) all the time and reports
  the configured ones, so the first `spl` frame with the new `config_rev` reads the new
  weighting settled, and its `lmax`, `lmin`, `leq`, `lpeak` and `duration` cover the same
  interval as before the change (since the meter started or `meas.reset`). A new `input`
  restarts the meter.
- **Math trace** (`math`, `MathConfig`: `owner`, `domain`, `expr`, `reference`,
  `smoothing`). Design: `docs/design/math-traces.md`. `owner` (`TraceOwner`, below): the
  measurement it is listed under — front ends give it the one selected when it was made —
  or `imported`; its captures are filed under the same owner. A math trace or a
  measurement that does not exist as owner is `invalid` / `not_found`. A result the daemon computes from operands named
  by id — live measurements and stored traces — and publishes like a measurement of its
  `domain`'s kind: `transfer` (`tf`, combined as complex values), `spectrum` (`spec`, tone
  levels on one bin grid) or `rta` (`rta`, band powers on one band layout). Its `grid_id`
  is the published grid (a transfer result's is known before it runs; a spectrum's is the
  display grid of its operands' FFT, its capture every bin).
  - `expr` (`MathExpr`, tagged by `type`): `binary` {`a`, `op`, `b`}, `average` {`of`:
    2 … 64 distinct operands when created (`meas.update` may leave fewer, and the frames
    then carry no average, `FEW_OPERANDS`), `method` `power` \| `complex` \| `coherence_weighted`} or
    `align` {`a`, `b`, `band`: `AlignBand` {`lo_hz`, `hi_hz`} (0 < `lo_hz` < `hi_hz`), `max_delay`
    (Seconds, 0 < … ≤ 1)}. An operand (`Operand`, tagged by `type`) is `meas` {`meas`},
    `trace` {`trace`} or `eq` {`meas`, `set`} (an EQ set: `B` of a transfer `multiply`
    only; the set's response, or its change `H_now / H_in` when `A` recorded the set in
    console — `TraceMeta.eq_in`, or the set's `in_console` for a live `A`).
  - `align` (transfer only; `docs/design/alignment.md`): the delay and polarity that make
    two systems add in their overlap `band`. Its frame's `math.align` holds the fit
    (`AlignState`, §5.4) and the frame's `align_*` arrays the per-column curves; its `tf`
    curve is the aligned sum `A + B` with the fit applied to the delayed one, phase
    referred to A's delay, coherence none. Needs phase and one time base, as a sum does.
    `align.overlap` {`a`, `b`} proposes a `band`: the widest run of columns where the two
    displayed magnitudes lie within 6 dB of each other and within 20 dB of their own highest
    level; nil without one, on two grids, or while a measurement has no result.
  - `op` (`MathOp`): `divide` (A ÷ B: A relative to B), `multiply` (A × B: the cascade),
    `add` (transfer: the complex sum, what A and B sum to acoustically; levels: the power
    sum `10·lg(10^{a/10} + 10^{b/10})`), `subtract` (transfer: the complex difference;
    levels: the level difference in dB). Levels average on `power` only. A level's
    `multiply` / `divide` is a level through a filter (or with it removed): B is a stored
    `transfer` trace (a captured transfer function or an imported impulse response) and the
    result is A ± B's magnitude in dB per column, phase none. On a spectrum B's magnitude is
    interpolated at each bin; on an RTA each band takes the power mean of B's columns inside
    the band edges (the gain pink noise sees through the filter; B interpolated at the
    centre when no column falls inside, NaN outside B's range). B's scale, mic curve and
    time base do not matter; a live B is `invalid`.
  - `reference` (`MathReference`, tagged by `type`): `operand` {`operand`} = the delay that
    operand was measured with (a live one's newest; kept while it is left out), or `fixed`
    {`delay`}: what the phase of a transfer sum, difference or average is referred to.
  - `smoothing` (`Smoothing` \| nil): transfer and spectrum domains (`invalid` for RTA),
    applied to the result; the operands are combined unsmoothed. Only `smoothing` changes
    in place; any other change restarts the channel.
  - Transfer phase and time base (decision 8a): every operand is converted from its own
    inserted delay, so operands of one stream epoch (live ones, and captures of that
    epoch) combine with their relative arrival. A ratio states `delay` 0 (its phase keeps
    A's arrival relative to B), a cascade `τa + τb`; neither needs a shared time base, and
    without one its phase is of each operand's own alignment (`PhaseBasis`
    `own_alignments`). A sum, difference, `complex` or `coherence_weighted` average needs
    phase in every operand and one time base: `invalid` at create, and at run time an
    operand of another time base is left out as `mismatch`. A `power` average across time
    bases keeps the magnitude only (`no_phase`), as does a ratio or cascade with an
    operand without phase (a target: allowed in `divide` and `multiply` only).
  - Coherence: `divide` and `multiply` carry the lower γ² of the two operands per column; a
    sum or difference none (NaN); an average the plain mean of its operands' — display
    masks, never estimates.
  - Whenever a frame is due the daemon asks every live operand for its current unsmoothed
    result (as `trace.capture` does) and combines it with the stored operands' columns
    (their mic curve baked in, resampled onto a transfer result's grid; spectra and RTA
    bands must share one grid). A live operand stopped, without a usable result, whose
    frame carries `CLIP`, `NO_REFERENCE`, `CHECK_ROUTING` or `NO_SIGNAL`, or that does not
    combine (another scale, grid or time base) is left out of that frame; without both
    operands of a `binary` expression, or two of an `average`, every column is NaN with
    `FEW_OPERANDS`. A column has a value only where every included operand has one
    (otherwise its validity is the union of theirs). The frame's `math` meta says which
    operands went in and what the phase is relative to (§5.4).
  - Refused at create / update: an operand that does not exist (`not_found`), of another
    kind than the domain, a math trace as an operand, live transfer operands on
    different grids, `a` = `b`, a duplicate in an average (`invalid`). While a math trace
    names a measurement, `meas.delete` of it (unless the math trace goes with it: owned by it,
    `traces: delete`) and a `meas.update` that changes its kind,
    grid, FFT length or band layout are `refused`; `trace.delete` of a named trace is
    `refused`; `trace.mic_curve` on it restarts the math trace with the corrected columns.
    `meas.reset` of a math trace is `invalid` (reset its operands).

- **Sweep measurement** (`sweep`, `SweepConfig`: `reference_input`, `measurement_inputs`
  ([u16], 1…16 mics recorded by the same play, each its own trace; none twice, none the
  reference), `crosstalk_inputs` ([u16], may be empty: inputs the operator states are
  undriven, recorded by the same play and read as crosstalk curves on the one measurement
  input's trace, never a trace of their own), `outputs` ([u16], the speaker's and the
  loopback's), `levels: [Dbfs]` (typed,
  no default; 1…16, played in this order, a trace per level; a level may repeat),
  `sweep: EssSpec`, `repeats` (1…8), `gate: Seconds | nil`, `tail: Seconds | nil`,
  `lf_harmonics: LfHarmonics`, `resolution: Resolution`; §3.2 *Sweep runs*). Settings
  only: it publishes no stream, `running` stays false, and `meas.start` / `meas.stop` /
  `meas.reset` of it are `invalid`. `sweep.run` plays it (below); each run is
  a stored `sweep` trace it owns. `meas.update` changes the settings for the next run.
  `invalid` at create / update: no measurement input, more than 16 measurement and crosstalk
  inputs together, one listed twice or equal to the reference, a crosstalk input that is
  also a measurement input, crosstalk inputs with other than one measurement input, outputs
  empty or repeated, repeats outside
  1…8, no level or more than 16, a non-finite or positive level, a gate ≤ 0, a tail above 20 s, sweep parameters the
  generator refuses at the stream's rate (checked again at every run, as are the
  stream's inputs and outputs and the max level).

- **Dynamics measurement** (`dynamics`, `DynamicsConfig`: `reference_input`,
  `measurement_inputs` ([u16], 1…8, each a part of the same trace; none twice, none the
  reference), `outputs` ([u16]), `carrier: Hz` (≥ 20 Hz; snapped at every run to a whole-sample
  period, §3.2 *Dynamics runs*), `onset: DynamicsOnset` (`zero` \| `peak`), `pilot: Dbfs` (the
  rest level), `bursts: [Dbfs]` (1…8, each ≤ 0 and above the pilot), `durations: [Seconds]`
  (1…16, each > 0 and ≤ 10 s; front ends send 1, 3, 10, 30, 100, 300 ms, 1, 3, 10 s), `rest_max:
  Seconds` (2…30 s; front ends send 30 s)). Settings only, as a sweep measurement: no stream,
  `meas.start` / `meas.stop` / `meas.reset` of it are `invalid`; `dynamics.run` plays it and
  each run is one stored `dynamics` trace it owns. `invalid` at create / update: settings
  outside those bounds. A burst above the max level is accepted at create / update (and in a
  loaded session), as a sweep's level is: `dynamics.run` refuses it against the max level in
  force when it plays.

- **Level-steps measurement** (`level_steps`, `LevelStepsConfig`: `reference_input`,
  `measurement_inputs` ([u16], 1…8; none twice, none the reference), `outputs` ([u16], none
  twice), `frequencies` ([Hz], 1…8, each positive, none twice), `levels` ([Dbfs], 2…32,
  finite, played in this order at each frequency), `dwell: Seconds` (0.5…30 s; front ends
  send 2 s)). Settings only, as a sweep measurement: `level_steps.run` plays it and each run
  is one stored `level_steps` trace it owns. `invalid` at create / update: settings outside
  those bounds. A level above the max level is accepted at create / update and refused by
  `gen.arm` and `level_steps.run` against the max level in force.

#### Ownership (`TraceOwner`) and `meas.delete`

Design: `docs/design/measurement-tree.md`. Every stored trace has an owner,
`TraceEdit.owner` (`TraceOwner`, tagged by `type`: `meas` {`meas`} or `imported`), and so
does every math trace (`MathConfig.owner`). A capture is owned by the measurement it came
from, a math capture by the math trace's owner, a sweep run by its sweep measurement, an
average by the owner its inputs share (else `imported`), an import and a generated target
by the `owner` its command names. Moving a
trace is a `trace.update` with another `owner` (allowed on a locked trace); moving a math
trace a `meas.update` with another `MathConfig.owner`. An owner must be an existing
measurement other than a math trace (`not_found` / `invalid`).

`meas.delete {meas, traces}` deletes the measurement and, by `traces` (`OwnedTraces`):
`keep` — its stored traces and math traces stay, their owner becomes `imported` (one `trace` /
`measurement` event each); `delete` — they are deleted with it (locked traces included:
the operator chose to). Refused (`refused`) while a math trace that stays names the
measurement or a trace deleted with it as an operand, and while a run of the measurement
plays or analyses.

#### SPL log and Leq windows (`spl.log_get`, `spl.log_new`, `leq` frames)

Design: `docs/design/leq.md`. `LeqConfig` = {`windows`: [`LeqWindow`] (at most 8, in
display order), `horizon`: Seconds (1 s … 1 h, whole seconds; front ends send 60), `peaks`:
`PeakLimits` {`lcpeak`, `lafmax`: `PeakLimit` \| nil}}. `LeqWindow` =
{`duration`: Seconds (1 s … 24 h, whole seconds), `weighting`: `a` \| `c` \| `z`, `limit`:
DbSpl \| nil, `warn_margin`: Db ≥ 0 (front ends send 3), `cue`: `Cue` \| nil}. `PeakLimit` = {`limit`:
DbSpl, `warn_margin`: Db ≥ 0, `cue`: `Cue` \| nil}. `SplConfig.cue`: `Cue` \| nil, the
meter's own cue (§3.2 *Rig monitor, OSC and Art-Net cues*). `SplConfig.position`: `PositionCorrection` \| nil = {`level`: Db, `peak`: Db, each
within ±30}: the measuring-position correction (`docs/design/leq.md`, *Measuring-position
correction*), added to every level the meter reports while calibrated — `level` to the
energy levels (the time-weighted levels, Leq, the windows, headroom, run totals, LAFmax),
`peak` to the peak levels (`lpeak`, LCpeak) — and to what limits are judged on; uncalibrated
meters ignore it. Front ends create meters with LAeq over 1, 5, 10, 30 and 60 min, no limits
and no correction. A configuration outside these bounds is `invalid` at `meas.create` /
`meas.update`.

Every running SPL meter integrates its input (after the mic curve, when on) into one-second
blocks of A-, C- and Z-weighted energy on a grid of whole seconds from its first sample;
lost samples (a capture discontinuity) move the grid on without energy or measured time.
Each second is a log row, `SplLogRow` = {`second`: u64, `run`: u32, `start`: WallNs,
`clock`: `LogClock`, `gap`: `LogGap` \| nil, `measured`: Seconds (< 1 next to a gap), `laeq`, `lceq`, `lzeq`: Dbfs over the measured time, `lcpeak`, `lafmax`: Dbfs, the
second's highest C-weighted peak (3.01 for a full-scale sine: over 0 dBFS as an RMS level, so
that adding `sensitivity` gives the peak SPL) and A-weighted Fast level (both kept through a
`meas.reset`),
`sensitivity`: Db \| nil (dB SPL of 0 dBFS in force), `position`:
`PositionCorrection` \| nil (the correction in force while calibrated; never included in the
row's levels, which are what was measured)}.

A row is keyed by `second`, a per-log index that only rises, and `run`, the number of the
stretch of the meter's job it belongs to (one open stream in one daemon process; a new log
starts at second 0, run 0). Within a run the index advances by the seconds the audio clock
counted, so a capture gap shows as missing indices and a wall-clock step changes nothing; a
run's first row carries `gap` (`known`: the index moved on by the time the meter was off,
counted on a clock that counts suspend, or on wall clocks of one time base across a reboot;
`unknown`: that time is not known), the other rows nil. A run ends, and the next starts with
the gap the boot clock measured, when the host's boot clock (suspend included) runs more
than 2 s ahead of the audio clock between two blocks. `start` is the wall time as read, an
annotation: `clock` (`LogClock`: {`system_time`, `board_clock`}) says what it rests on when
it was logged. `system_time`: `corrected` (the kernel said the system time was being
corrected: its unsynchronised flag clear and its stated maximum error within 1.5 s, the one
rule every user of `Clocks.system` applies), `not_corrected` (the flag set, or the stated
error past 1.5 s), `counted_back` (logged `not_corrected`, re-stamped from the index distance
to the second the time became corrected within the run) or `not_stated` (the OS says
nothing: macOS, Windows). `board_clock`: `agrees` (the board's RTC vouched for the time:
`Clocks.rtc` `valid`, the clock not stepped since) or `none`. `counted_back` and `not_stated`
never come with `agrees`; a message carrying either pair is refused, never read as another
clock. A client that holds `not_corrected` rows of a run and is served a `corrected` or
`counted_back` row of it fetches the run again. A daemon restarting after a power
cut resumes the index from the log's high-water mark (§7.4) so a `(run, second)` once
served never names another row.

The log belongs to the meter: it survives stopping and starting,
device reopens, config changes and daemon restarts (session files and the autosave carry
it, §7.2), keeps the newest 48 h, and is kept after `meas.reset` (a display
operation). `spl.log_get` returns `SplLogPage` {`meas`, `started_at`: WallNs, `curve`:
`LogCurve`, `from`, `total`, `rows`}: `started_at` is the log's start, which changes when the log starts anew
(`spl.log_new`, or a restart that cannot tell what was served before a cut, §7.4), so a
client paging it that sees it change starts again; rows are numbered from the meter's first
logged second; `from` says where the
returned rows start (later than asked when older rows were dropped), `total` is one past
the newest row, at most 16000 rows per reply. `invalid` for a measurement that is not an
SPL meter. `curve` is the mic curve in every row: `{type: "applied", label, fingerprint}`
(the label it had when the log started; the fingerprint, 16 hex digits, is equal for the same
correction under any label and all zeros for one that is 0 dB everywhere), `{type: "none"}`,
or `{type: "not_recorded"}` for a log no meter has logged into or read back from a file that
does not say. `log` (`SplLogWhich`: `current` \| `previous`) picks the log the meter is writing
or the one `spl.log_new` ended last; `not_found` when there is no previous log.

`spl.log_new` ends the meter's log and starts an empty one: the windows, their judgements,
the alarms, the run clock and the total start over; the windows, limits and horizon are
kept. Rows of the new log are numbered from 0 again. The ended log is kept as the
`previous` log (in memory: until the next `spl.log_new` of the meter, the meter's deletion
or a daemon restart; session files and the autosave carry only the current log), so a
client exports it after the reset without losing the seconds in between. `invalid` for a
measurement that is not an SPL meter.

Every row of a log is of one input at one `sensitivity` with one mic curve. The daemon starts
a new log the same way, and the meter's interval, when another sensitivity (or none, or a
first one) or another mic curve (another fingerprint, or none) comes in force on the meter's
input or the meter is moved to another input; a stopped meter's, when it starts. A log whose
curve is `not_recorded` ends when its meter starts.

A window of N seconds covers the newest N seconds of time, measured or not; its Leq is over
the measured time in it (never extrapolated; `elapsed` < N while it fills after the log's
first second, `measured` < `elapsed` flags it incomplete). Windows rebuild from the log by
index when the meter's job restarts: the rows whose `second` lies within the window before
the current index, never across a gap `unknown` (the windows start over at such a run's
first second, so a level of unknown age is never shown as recent). A limit is judged only while the meter reads dB SPL
(a sensitivity calibration applies), at 0.1 dB resolution. A full window (`elapsed` = N) is
over when the rounded Leq is above the limit, near when within `warn_margin` below it or at
it. A filling window is judged on its budget, the limit as a mean square `P` times its
measured time `M` plus the `r = N − elapsed` seconds left (`docs/design/leq.md`, *Judging a
filling window*): `least` = `10·lg(E / (M + r))` is the Leq it ends at if the rest is
silent, and it is over only when the rounded `least` is above the limit (the energy `E` has
spent the budget: a certainty); else, with the Leq so far above the limit it is near and
`ON_COURSE` (at the same mean power the full window ends over it; `over_in` = `(P·(M + r) −
E) / (E / M)` s until the budget is spent), within the margin near, else ok. Once full
`least` is the Leq and the two rules agree. Headroom: a window filling for at least the
horizon (`r ≥ h`, `h` = horizon) allows the steady level that, held until it is full, spends
its budget exactly: `(P·(M + r) − E) / r`. Otherwise, with `K = N − horizon` newest seconds
staying in the window, energy `E_K` and measured time `M_K`, the steady level allowed for
the horizon is `(P·(M_K + h) − E_K) / h` (the limit itself when `K ≤ 0`). Clients floor it
to 0.1 dB; when it is ≤ 0 the window cannot recover within the horizon and `recover` gives
the time to recover playing at the limit.

States have hysteresis (`docs/design/leq.md`, *Hysteresis*): a judgement rises at once and
is lowered only when the rounded Leq is 0.3 dB under the state's boundary (the limit for
`over`, the limit less `warn_margin` for `near`) or has been under it for 10 s in a row;
until then the frame and the entity keep the higher state.

A peak limit is judged each second on the highest `lcpeak` (`lafmax`) of the newest 10
seconds (`LeqPeak::HOLD_S`), with the position correction's `peak` (`level`) and the
sensitivity added: over when its rounded value is above the limit, near within
`warn_margin` below it or at it, else ok; the hold is its dwell (one second over keeps it
over for 10 s). The `leq` frame's `lcpeak` and `lafmax` (`LeqPeak` \| nil: nil without that
limit) carry {`level`: f64, that held value in the frame's `scale` (an `lcpeak` in dBFS reads
as `spl`'s `lpeak`, §5; NaN before anything was measured), `judgement`: `LeqJudgement`}.

`spl.history_get` returns `SplHistory` {`meas`, `windows`: [`LeqWindow`] (the meter's, in
configuration order), `scale`: `LevelScale`, `step_s`: u32, `first_second`, `last_second`:
u64 \| nil, `log_start`, `log_until`: WallNs \| nil, `second`: [u64], `at`: [WallNs], `leq`:
[[f32]], `over`: [[bool]]}: each window over a span of the meter's current log, as its `leq`
frames carried them. `span` (`HistorySpan`, tagged by `type`) is `newest` {`seconds`: u32},
the newest `seconds` (at most `SplHistory::MAX_POINTS`, 14 400, 4 h; more is `invalid`) a
point a second, or `range` {`from`, `to`: u64, `step_s`: u32}, the seconds whose index lies
in `from ..= to`, anywhere in the log. With `step_s` 1 each second is a point; with more,
each point is a bucket of the indices with the same `second / step_s`, keyed by the newest
second in it (`second[k]` its index, `at[k]` the end of its wall time), `leq[w][k]` window
`w`'s **highest** Leq in the bucket and `over[w][k]` true when it was over in any second of
it — a limit is about the worst moment. A range of more than 14 400 points (`to / step_s −
from / step_s + 1`), `step_s` 0 or `to` < `from` is `invalid`. `step_s` in the reply is 1
for `newest`. `second` and `at` are oldest first; a second without a row has no entry, as no
frame was sent for it, and a bucket without any second neither. `leq[w][k]` is in `scale`
(NaN when nothing was measured in the window), `over[w][k]` whether the window was over its
limit then. `first_second` and `last_second` are the indices of the log's oldest kept and newest
second, `log_start` and `log_until` the wall time of the start of the first and the end of
the last (all nil for an empty log), whatever the span: a client knows the whole extent it
can ask for. The daemon replays the log as the meter's job computed it
(`docs/design/leq.md`, *The history strip*), from the rows of the span and the longest
window before it: a second lost while running is a gap in the windows, a stretch without
rows a restart whose windows were refilled from the rows in their span (never across a gap
`unknown`, where they start over); each second judged
with the window's limit, the row's sensitivity and its position correction, a filling
window on its budget, with the hysteresis above (begun part way through a log, a state held
from before the first row read can be released up to 10 s early; the seconds before the
longest window holds only rows read are left out, unless the span starts at the log's first
row). `leq` includes the row's position correction. Only seconds after the last change of
unit within what was replayed (a calibration, or a change of the position correction) are
returned; `scale` is theirs. The windows are the meter's current ones, also for seconds
logged before they were set. Empty `at` for an empty log or a span without rows. `invalid`
for a measurement that is not an SPL meter. A client that was not connected (an app
restarted) draws the history from `newest` and continues with the frames; a client looking
back over the log asks `range` at its screen's resolution.

##### Downloading a meter's whole log

A client that gathers a meter's log for investigation (another machine, a phone viewer)
reads it with three non-mutating commands, none of which disturbs the meter:

1. **Every second, exactly:** `spl.log_get` with `log: current`, `from: 0`, `max: 16000`,
   then again with `from` = the reply's `from` + its number of rows, until that reaches the
   reply's `total` (or a page is empty). A reply whose `started_at` differs from the first
   one's means the log started anew: start over. The first reply's `from` is the oldest row still
   kept (rows older than 48 h are dropped, so it is above 0 on a long log). New seconds
   keep arriving while paging: `total` grows, and the last page ends at the newest. These
   rows are the record (§7.4 writes them as CSV, as `ac2 spl leq export` does); the log
   `spl.log_new` ended last is read the same way with `log: previous`.
2. **Band levels:** `spl.band_log_get` over `[from, until)` with `step: 1` returns each
   logged second's 28 band levels, at most 3600 rows a reply: walk the span an hour at a
   time.
3. **The windows as the meter judged them:** `spl.history_get` with `range` over
   [`first_second`, `last_second`] (from any first reply) at a `step_s` that keeps it within
   14 400 points, or in slices at `step_s` 1, gives each window's Leq and over-limit state
   without replaying the log client-side.

The meter's `spl_log` entity (§4.1) changes when a window's judgement changes (each window's
`LeqWindowState` {`duration`, `weighting`, `judgement`, `since`}; `LeqJudgement`: `no_limit`
\| `not_calibrated` \| `ok` \| `near` \| `over` \| `cant_tell` (a band window with day and
night limits while the time of day is not known, *Band meter* below)) or a peak limit's (`peaks`: `PeakStates`
{`lcpeak`, `lafmax`: `LeqPeakState` {`judgement`, `since`}}, `no_limit` without that limit),
when the windows change and when the log starts (`started_at`). Going over and recovering
append a `LeqAlarm` {`at`, `subject`: `AlarmSubject` (`window` {`duration`, `weighting`} \|
`peak` {`quantity`: `lcpeak` \| `lafmax`} \| `band` {`duration`, `weighting`, `nominal`: Hz, the
band window's band} \| `predicted` (the band meter's predicted LAeq at the transfer's
place)), `kind`: `over` \| `recovered`, `level` (the
window's Leq or the peak limit's held level, with the correction), `limit`, `position`: Db
\| nil (the correction included in `level`)} to `alarms` (the newest 100).

The `leq` frame's `run` (`LeqRun` \| nil before the log's first second) is the log as a
whole, every second: `started_at` (WallNs of its oldest kept second), `until` (WallNs of the
end of its newest second), `measured` and `gaps` (Seconds: time measured between them, and
time not measured — capture gaps, the meter or the daemon stopped; a gap is never
silence), `trimmed` (bool: the log is at its 48 h retention, so older seconds were or may
have been dropped and `started_at` is the oldest kept), and `laeq`, `lceq`, `lzeq` (f64 in
the frame's `scale`: the energy average over all the measured time, exactly from the
seconds' energies; NaN before anything was measured). The run clock is `until −
started_at`; it carries on across app and daemon restarts as the log does.

#### Band meter (`SplConfig.bands`, `spl.band_transfer`, `spl.band_log_get`, `band_leq` frames)

Design: `docs/design/band-leq.md`. `SplConfig.bands`: `BandLeqConfig` \| nil (nil: no band
meter) = {`windows`: [`BandWindow`] (at most 64, none twice with the same band, duration
and weighting),
`predicted`: `PredictedWindow` \| nil, `correction`: `BandCorrection` {`impulse`: `none` \|
`plus5` \| `plus10`, `tonal`: `none` \| `plus3` \| `plus6`} (STM 545/2015 §13, summed, applied
to the seconds from when it is set), `transfer`: `BandTransferSet` \| nil}. `BandWindow` =
{`band`: Hz (the nominal centre of one 1/3-octave band 20 Hz … 10 kHz: the band shown,
judged and alarmed; every band is integrated and logged whatever the windows), `duration`:
Seconds (whole seconds, 1 s … 24 h), `weighting`: `a` \| `c` \| `z` (the weighting at the
band's exact mid-band frequency added to its unweighted level), `limit`: DbSpl \| nil,
`day_offset`: Db \| nil (nil: `limit` holds day and night; else `limit` is the night's,
22:00–07:00 in the daemon host's time zone, and 07:00–22:00 it is `limit` plus this), `warn_margin`: Db ≥ 0,
`cue`: `Cue` \| nil}; the
limit is at the transfer's place with a transfer, else at the mic. A range of bands is a
front-end convenience that adds one window per band; nothing range-shaped is on the wire. `PredictedWindow` = {`duration`:
Seconds, `day`, `night`: DbSpl \| nil, `warn_margin`: Db, `cue`: `Cue` \| nil} (the A-weighted level predicted at
the place, judged only with a transfer). `BandTransferSet` = {`place`: str (the operator's
name of the place the limits are for, 1 … 40 characters, `receiving room` unless named;
every line naming the place uses it), `measured_at`: WallNs, `origin`: `TransferOrigin`
(`measured`: by `spl.band_transfer`; `estimated`: typed by the operator through
`meas.update`, each band `unchecked` at the guessed attenuation or `missing`), `bands`:
[`BandTransferBand`; 28] (20 Hz … 10 kHz)}; `BandTransferBand` (tagged by `type`):
`unchecked` {`attenuation`: Db} (no background measured), `clean` {`attenuation`} (≥ 10 dB
over the background), `corrected` {`attenuation`, `margin`: Db} (3 … 10 dB over it, the
background subtracted), `unusable` {`at_least`: Db} (< 3 dB over it: a bound), `missing`. A
configuration outside these bounds is `invalid` at `meas.create` / `meas.update`. The presets
(`ac2_proto::model::BandLeqPreset`: STM 545/2015 low frequencies, eleven LZeq 60 min windows
20 … 200 Hz, night 74 … 32 dB, day 5 dB higher, predicted LAeq 60 min ≤ 25 dB at night; living room,
the same eleven windows without limits, predicted day 35, night 30 dB) replace the
windows and the predicted window and keep the correction and the transfer; they
are filled in by the front ends, the daemon sees the values.

A running SPL meter with a band meter filters its input after the mic curve, unweighted,
through the 1/3-octave bank and integrates each band per second on the meter's own second
grid (a gap moves it on without energy). The seconds are logged (§7.4, band log) under the
SPL log's index and run, unweighted, with the period of their local start (in the rig's
`zone`, its offset logged beside it), the correction and the sensitivity in force; each
band window holds every second's energy of its own bands with its weighting and
correction. Without a transfer the limits are judged at the mic as they are; with one each
band's limit at the mic is the place's limit plus the attenuation (the bound for an
unusable band; a missing band has no limit), and the LAeq at the place is predicted from
every second: each band less its attenuation, A-weighted at the band centre, summed (the
estimate from the measured bands; `at_most` with the unusable bands at their bound). A
window with a `day_offset` is judged by the night limits while it holds a night second, else by the
day limits; headroom against the set in force once the horizon (the meter's `leq.horizon`)
has passed. Judging, filling windows, headroom and hysteresis are the Leq windows' (above),
on dB SPL only (the sensitivity; the position correction is not applied to the band meter).
While the daemon's clock is not trusted (`Clocks.system` not corrected, `Clocks.rtc` not `valid`) the time of day is not
known: the period is "can't tell" (nil in the rows and in the frame's `period`
/ `period_after_horizon`), and a window with a `day_offset` (the predicted LAeq with a day
limit other than its night one) holding such a second, or judged while the clock is so, reads
`cant_tell` (`LIMIT` with `CANT_TELL` in its flags) and is not judged; the levels are
logged and shown as ever.
A band of a window going over or recovering, and the predicted LAeq, append an alarm as a
window does. The windows rebuild from the band log by index (as the Leq windows, never across
a gap `unknown`) when the job restarts and
when the configuration changes (not for a change of the correction or the margins alone);
`spl.log_new` starts them over.

`spl.band_transfer` computes a transfer FOH → `place` and stores it in the meter's
`bands.transfer` (then applied as `meas.update`, whose reply it returns; `invalid` for a
`place` outside 1 … 40 characters). `foh`, `at_place`
and `background` are each a `BandLevelSource` (tagged by `type`): `log` {`meas`, `from`,
`until`: WallNs} — the energy average dB SPL of the band seconds of SPL meter `meas`'s current
log starting in [`from`, `until`) (the same meter moved, or another meter), without the
correction; `invalid` when none were logged there or one was uncalibrated — or `levels`
{`levels`: [DbSpl \| nil; 28]} (typed, or read from a text file of `<Hz> <dB>` lines; nil:
not measured). Per band: FOH and the place of the same steady test signal at the same level
(not necessarily at the same time or on synchronised clocks), attenuation = FOH − place,
with the background rules above. `invalid` for a meter without a band meter; for two `log`
spans of the same meter that overlap (one mic cannot be at FOH and at the place, or hear
the signal and the silence, at once); and for a `log` span of a meter without a band meter
and nothing logged there (the message says to turn it on and calibrate).

`spl.band_log_get` reads a span of the band log back: `spl_band_log` = `SplBandLog`
{`meas`, `from`, `until`, `step`, `average`: `BandLogAverage` {`seconds`: u32 (logged in
the span), `measured`: Seconds, `uncalibrated`: u32 (seconds without a sensitivity),
`levels`: [DbSpl \| nil; 28] \| nil (the energy average a `log` source gives the transfer;
nil unless every second is calibrated and something was measured)}, `rows`: [`BandLogSecond`
{`second`: u64, `run`: u32, `start`: WallNs, `clock`: `LogClock`, `gap`: `LogGap` \| nil,
`measured`: Seconds, `utc_offset_s`: i32 (the zone's offset the period was judged in),
`period`: `day` \| `night` \| nil (can't tell), `correction`: Db, `sensitivity`: Db \| nil,
`levels`: [f64 \| nil; 28] (dB SPL with a sensitivity, else dBFS; without the correction)}]}.
`rows` holds every `step`-th logged second (nil: none, the average only). The reply is
bounded: more than 3600 rows is `invalid`, naming the step that fits; `step` 0 and a span
that ends before it starts are `invalid`; a meter that is not an SPL meter `invalid`, an
unknown one `not_found`. A replayed recording's meter logs at the replay's wall time: at
`realtime` pace file second t is the replay's start + t, so its spans are addressable; at
`fast` pace they are not.

`spl.band_history_get` returns `spl_band_history` = `SplBandHistory` {`meas`, `windows`:
[`BandWindowId`] (as asked), `scale`, `step_s`, `first_second`, `last_second`, `log_start`,
`log_until` (of the band log), `second`, `at`, `leq`: [[f32]], `limit`: [[f32]], `over`:
[[bool]]}: the band windows named in `windows` over a span of the meter's current band log,
as its `band_leq` frames carried them. A `BandWindowId` is {`band`: Hz, `duration`: Seconds,
`weighting`}; each must be a window of the meter and named once, at least one and at most
`SplBandHistory::MAX_WINDOWS` (16), else `invalid`. `span`, its bounds, the points, the
buckets of a `range` and the treatment of lost seconds, stops, unknown gaps and changes of
unit are those of `spl.history_get`. `limit[w][k]` is the limit at the mic window `w` was
judged against at that second (in a bucket: at the second of the highest Leq), which steps
when the window enters or leaves the night; NaN when it was not judged (no limit, not
calibrated, time of day unknown). The limits are those configured now, over the whole span.
A meter without a band meter is `invalid`.

The `band_leq` frame (§5.4), once a second while subscribed: one column per window, in
the configuration's order (n = the windows): `leq` (in `scale`, weighted, correction included; NaN before anything was
measured), `limit` (at the mic; NaN: none), `allowed` (headroom; NaN: none), `recover`
(Seconds; NaN: none), `leq_flags` (§5.5, the Leq windows' bits: the judgement and on course).
Meta: `scale` (`db_spl` once calibrated; limits are judged only then), `cal`, `mic_curve`,
`horizon`, `correction` (Db in force), `limits_from` (`BandLimitPlace`: `at_mic` (no
transfer: the limits as typed) \| `transferred` \| `estimated` (an estimated transfer)),
`windows`: [`BandWindowState` {`band`: Hz, `duration`, `weighting`, `elapsed`, `measured`
(Seconds), `period`, `period_after_horizon` (`BandPeriod`: `day` \| `night`), `severity`
(u8 \| nil: its place among the frame's windows from the worst, 0, on: over, near and on
course, near, ok, then how far above its limit it reads at 0.1 dB; windows that stand alike
share a place; nil without a judged limit)}] one per column, in the configuration's order (the front end groups them), `predicted`: `PredictedLeq` {`duration`, `estimate`, `at_most`:
f64 (dB SPL; NaN uncalibrated), `limit`: DbSpl \| nil, `judgement`} \| nil without a transfer
or a predicted window.

#### Devices, preview and loopback detection (`stream.*`)

`stream.devices` answers `[BackendInfo]`, one per backend the daemon offers, the one it was
started on first: `kind: BackendKind` (`jack` \| `coreaudio` \| `asio` \| `fake`; `replay` is the
kind of a replay stream and is never listed), `description` (for the
operator), `availability` (tagged by `type`: `available` \| `unavailable` {`reason`}: why,
in plain words with the remedy, e.g. `No JACK server: start JACK (e.g. `jackd -d alsa`) or
use PipeWire`) and `devices: [DeviceInfo]` (empty while unavailable). A daemon started on
real audio offers its platform's backend (`jack` on Linux, `coreaudio` on macOS, `asio`
on Windows; with no ASIO driver installed, `asio` is `unavailable` with a reason naming
FlexASIO);
one started on the simulated rig offers only that (a simulated device never stands in for
a missing real one).

`DeviceInfo`: `backend`, `host`, `id`, `name` (display name), `input` / `output`:
`DirectionInfo | nil`, `duplex_clock`, `index`, `clock_sources` ([`ClockSource`]: `name`,
`current` (bool); the clocks the driver can run on, e.g. `Internal`, `Word Clock`, `ADAT`,
the one in use marked; ASIO only, empty elsewhere; read-only, set in the driver's control
panel), `notes`. `DirectionInfo`: `max_channels`,
`rates_hz` ([{min, max}]), `buffer_frames` ({min, max} \| nil), `default_rate_hz`,
`default_buffer_frames` (u32 \| nil), `channel_names` ([string], one per channel, \| nil
where the backend does not name channels: JACK gives the port alias or short name, ASIO
the driver's channel name, Core Audio the device's channel name where it has one), `system_default` (bool: the host's default device for this direction), `spare_channels` (u16: spare inputs a stream can
open beyond `max_channels`: ports tied to no physical channel, which the operator connects
other sources to with the host's own tools; spare `k` (zero-based) is input channel
`max_channels + k`; JACK and the simulated rig only, 0 elsewhere and for outputs). A host
whose devices are single-direction lists an interface (or a built-in mic and speakers) as an
input-only and an output-only device, each with `duplex_clock: unknown`.

`StreamConfig`: `backend: BackendKind | nil` (nil = the default backend), `input_device`,
`output_device` (`DeviceSelector`: `default` \| `id` {`id`}), `input_channels` ([u16],
zero-based; spare inputs listed like any other), `spare_inputs` (u16: spare inputs the
stream opens; input channels from the device's `max_channels` up to `max_channels +
spare_inputs` may then be captured; more than `spare_channels`, or a channel past them,
is `unsupported`), `output_channels` (u16, a count), `sample_rate_hz`, `buffer_frames`,
`loopback` ({`output`, `input`} \| nil), `remote_inputs` ([`RemoteInput` {`slot`, `rig`,
`rig_name`, `channel` (the other rig's device input)}]: each is input channel
`REMOTE_BASE + slot`, `REMOTE_BASE` = `0x8000`, listed in `input_channels` like a local
one; at least one local input is required, the loopback input must be local, slots and
rig/channel pairs are unique, an input of this rig is `invalid` ("that input is on this
rig"), a remote rig at another rate or replaying is `refused`; an output opened as a
source is input channel `OUT_BASE + n`, `OUT_BASE` = `0x4000`, `n` the zero-based output,
listed in `input_channels` and captured after the device inputs: it carries exactly the
samples the stream writes to output `n` (after slots, trims, fades and the level clamp) at
the inputs' sample index, does not count as a local input, and is `invalid` with detail
`output_source` {output, refusal} as no output of the stream (`not_an_output`) or as the
loopback input (`loopback`); a backend without one counter for both directions refuses
any as `unsupported`), `link_offset` (s \| nil:
how long the joined feed waits for remote audio; nil = two remote periods, one of this
rig's and 2 ms, at most 0.5 s), `stimulus_outputs` ([u16], zero-based: on a backend whose
outputs are graph ports (JACK) these and the loopback output are connected to the physical
playback ports when the stream opens, and at no other moment). A remote input carries the stream's measurements like a
local one, except calibration (`refused`: set on the rig the input is on); a recording
takes it from the joined feed, its gaps marked; a transfer function with one channel on a remote rig averages only while the two
rigs' clocks agree (`remote.transfers`, §4.1). `OpenStream` adds `backend` (the one used),
`input_device`, `output_device`, `sample_rate_hz`, `buffer_frames`, `clock`, `opened_at`,
`replay` (`ReplayInfo` \| nil: the recording a replay stream plays, §3.2 raw capture
files), `clock_source` (string \| nil: the clock source the device ran on when opened,
ASIO), `driver_change` (`DriverChange` \| nil: {`from_rate_hz`, `from_buffer_frames`},
set when the stream reopened after its driver reset itself at another rate or buffer
size, §4.1.1; nil after a `stream.open`), `driver_reset` (`DriverReset` \| nil:
{`reason`: `DriverResetReason`, `output_stopped`: bool, the generator was emitting and its
output was cut}, set when the stream reopened after a `driver_reset` stop, kept through
later recoveries, nil after a `stream.open`), `stated_latency` (`StatedLatency` \| nil:
{`input_frames`, `output_frames`: the driver's `getLatencies` at the open buffer size,
`driver_buffering`: {`input_frames`, `output_frames`} \| nil, the ASIO 2.3 buffering inside
the driver, part of the two, nil when the driver does not report it}; ASIO only),
`spare_ports` ([{`input`: u16, `port`: string}]: each spare input captured and the full
name of its port in the host's graph, e.g. `ac2:in_19`; empty without spares). JACK ports
are named by input channel (`in_19` is input 19). On its own reopen (a new `stream.open`
on the same daemon, a device change) the daemon reads what is connected to the spare
ports before closing and connects it again to the new ones; after the JACK server or the
daemon restarts it cannot, so the operator keeps such routes in a patchbay. `stream.open` with `backend: replay` is `invalid`: recordings open with
`stream.replay`. Input and output may be two devices of one backend; an output device
without outputs (or an `output_device: default` the host has none for) is `not_found`
when `output_channels > 0`. Two devices open with `clock: unknown`: they may drift, which
the loopback monitor measures while ac2 plays noise or programme (`timing.drift`, §4.1).

While a stream is open the daemon meters every captured input on `stream/levels` (§5.1)
whether or not a measurement runs: per-interval sample peak, 300 ms integrated RMS and clip
(held 1 s), and the programme meters of `rig.levels` (the chosen ballistic's reading, the
true peak, the max hold and the over count per input; the correlation per declared pair whose
both inputs are captured), at most 30 frames per second, published only while subscribed.
Beside them `stream/gonio` carries each such pair's goniometer points (§5.4
`stream_gonio`) at the same rate.

**Driver control panel.** `stream.control_panel` opens the named device's driver
settings window on the daemon's machine (ASIO's `controlPanel`, where pro interfaces set
rate, buffer size, clock and routing), on the driver's own COM thread. While a stream runs
on that driver the call goes to it; with no stream the driver is loaded and stays loaded
(listed in full, every other ASIO driver by name only) until a stream or another panel
needs the process's one driver. A stream open on another ASIO driver makes it
`unsupported`. On `coreaudio` it brings up Audio MIDI Setup (where a Core Audio device's
rate, format and clock source are set) for a device that is present, `not_found`
for one that is not. The reply follows the driver's answer, or a short wait while a modal
panel stays open (`ack`, after 1.2 s); a backend without a panel is `unsupported`. A change there may make
the driver reset the stream (§4.1.1, `driver_reset`).

**Preview.** `stream.preview` opens a device for capture only — no output stream exists,
so nothing can be emitted — and publishes meters of every input on `stream/preview`
(meta names the device; `audio_sample` counts from the preview's start, `stream_epoch` is
the epoch it opened in), with the same programme meters as the stream's over the kinds and
pairs declared, and the pairs' goniometer points on `preview/gonio`. Reply `Preview`: `backend`, `device`, `channels` (inputs metered,
`0 .. channels`), `sample_rate_hz`, `expires_in_ms`. There is one preview per daemon, and
the last caller wins: naming the same device again renews it, another device replaces it,
whichever client asks. It closes on
`stream.preview_stop`, `stream.open`, `stream.detect_loopback`, or when not renewed
within `expires_in_ms` (5 s). Opening it may fail where the host allows a device only one
stream (`unsupported` / `not_found` with the host's reason).

**Loopback detection.** `stream.detect_loopback` needs the stimulus lease (`lease_required`
otherwise) and an explicit `level` (required: there is no default level); a level
above the max level, or a request while the stimulus is armed or firing, is `refused`.
It is allowed with a stream open. The daemon closes the preview, opens `input_device` with every input and `output_device`
with `output + 1` outputs (the same id for one device),
plays a 0.5 s pink-noise burst band-limited to 100 Hz – 10 kHz at `level` (RMS) on `output`
only — faded in and out (20 ms), under the max level and the output path's peak limit —
then closes the stream. Each input's capture is cross-correlated with the burst as emitted
(over delays 0 … 0.5 s). Reply `LoopbackDetection`: `backend`, `input_device`, `output_device`, `output`, `level`,
`ranked: [LoopbackCandidate]` (every input, best first: by normalised correlation, the
earlier arrival first among equally good ones), `loopback: u16 | nil` (the first-ranked
input when its |correlation| ≥ 0.8, else nil), `clock`. `LoopbackCandidate`: `input`,
`delay: Seconds`, `delay_samples: Samples`, `correlation` (−1 … 1), `gain: Db | nil` (nil:
silent input). `clock` (`ClockRelation`) is `single_callback` (capture and playback in one callback, on
one clock) or `unknown` (they may drift). Delays are exact on a `single_callback` clock;
otherwise they share an
unknown offset (the ranking is unaffected). The burst is audited in the daemon log and
shown as generator state: as it starts a `generator` event sets `detecting` (the burst is
pink, `level`, 100 Hz – 10 kHz fourth order, on `output`; it is no generator of its own and
lists none) and `last_action` `loopback_burst` naming the requester; once it has played out
(or the detection ends first) another sets `detecting` false. `gen.stop` meanwhile cuts the burst with
the output's fade, and the detection is `refused`.

#### Delay finder (`delay.find`, `delay.insert`)

`FinderBand` (tagged by `type`): `full` (2–16 kHz), `mid` (300 Hz–3 kHz), `sub`
(20–120 Hz), `custom` {`lo_hz`, `hi_hz`}, `auto` (full → mid → sub, the first band not
refused). `observation` is the measurement block length; nil uses the audio captured so far,
up to the band's default (full 0.25 s, mid 0.5 s, sub and auto 4 s). In the sub band (and a
custom band below 150 Hz) it must be 2, 4 or 8 s; anywhere it is at most 8 s. A finder run
needs live audio: the measurement must be running.

The reply `DelayFinding`:

- `meas` (the transfer measurement it is of), `outcome: DelayOutcome`, `confidence:
  DelayConfidence`, `band: DelayBand`,
  `observation: Seconds` (block analysed), `candidates: [DelayArrival]` (every candidate,
  by delay, ≤ 16), `found_at: WallNs`.
- `DelayOutcome` (tagged by `type`): `accepted` {`first`, `strongest`} | `ambiguous`
  {`reasons: [AmbiguityReason]`, `ranked: [DelayArrival]` (≤ 3, the rule pick first),
  `strongest`} | `no_estimate` {`reasons: [NoEstimateReason]`}.
- `DelayArrival`: `delay`, `delay_samples` (f64, fractional), `level` (dB re the strongest),
  `phase`, `uncertainty_samples` (1 σ), `misfit`, `refined`.
- `DelayConfidence` (nil where the finder refused before reaching it): `psr_db`,
  `psr_acq_db`, `band_snr_db` (Db), `excited_fraction` (0…1), `uncertainty_samples` (of
  the rule pick), `pulse_width_samples`, `period` (Samples).

`DelayBand` is `FinderBand` without `auto` (the band actually analysed). `AmbiguityReason`:
`borderline_level`, `close_arrivals`, `merged_lobe`, `outside_refinement`.
`NoEstimateReason` (tagged by `type`): `no_reference`, `no_signal`,
`observation_too_short` (also: not enough audio captured yet), `insufficient_overlap`,
`insufficient_excitation`, `periodic_excitation` {`period`: Samples}, `low_psr`,
`low_precision`, `peak_at_search_edge`, `low_band_snr`, `generator_stopped`. The last comes
from the daemon, not the finder: the generator stopped within the audio a find would read
(the observation plus the ±1 s search span), so the finder does not run, and the refusal
is in the reply only (the stored finding, an awaited pick and tracking stay as they were).
After the generator starts, a find reads only the audio from 0.1 s after the start; too
little of it yet is `observation_too_short`. "The generator" is the one feeding the
transfer: for a transfer whose `reference_input` is the loopback's input, the generator
playing on the loopback's output (its starts, stops and level or signal changes alone
place edges and restart the averages; with nothing playing there the reference carries
nothing and reads `no_reference`); for any other reference, every generator (ac2 cannot see
that wiring). A refusal is a successful reply
with a `no_estimate` outcome, never an error; errors are kept for requests that cannot run
(not a running transfer measurement, invalid band or observation).

Every finding is stored as the measurement's `delay_finding` entity (§4.1), replacing the
one before; it is never saved in a session. `delay.insert` applies
it: `first_arrival` takes the accepted first arrival or, when ambiguous, the pre-selected
`ranked[0]`; `strongest` the strongest arrival; `ranked{index}` an entry of the ambiguous
list. Inserting from a `no_estimate` finding is `refused`. `delay.set` (an explicit operator
value) deletes the finding; a delay tracking moves keeps it. `delay.nudge` moves the
applied delay by `by` (either sign, fractions of a sample allowed) and keeps the finding
(it refines that delay); like `delay.insert` and `delay.set` it resolves
`awaiting_pick`. A measurement has one delay, `applied`; the daemon keeps its offset from
the arrival apart as `nudged`: the applied delay is the *arrival* plus `nudged`. `delay.insert` sets a new arrival (`nudged` 0); `delay.set`
keeps the arrival and sets `nudged` to the value's distance from it, and `delay.nudge` adds
its step to `nudged` (both refused beyond ±10 s from the arrival); tracking compares the
finder's estimates with the arrival and moves it, keeping `nudged`. A delay set or stepped
before any arrival was known (`nudged` equal to `applied`: an arrival of 0) stands for the
arrival: the first one tracking finds replaces it, with `nudged` 0. A view's shared time
base refers the live curve to the arrival, so a step moves that curve alone, like a
trace's `delay_nudge` (`docs/design/delay-no-resettle.md`, *What the keys mean on the
view*). A capture records the applied delay as `TraceMeta.delay` and `nudged` as its
`edit.delay_nudge` (the trace's offset from that arrival). Delays are not rounded to whole
samples: the finder's fractional estimate is inserted as found, and the delay in samples is
kept to 10⁻⁶ sample, so whole 0.1 ms steps (9.6 samples at 96 kHz) out and back return
exactly to the start. A change of the
delay does not restart the transfer function: each analysis stage keeps its averages,
turned to the new delay, while the change is small next to its window, and only the other
stages show `settling` again (`docs/design/delay-no-resettle.md`).

`Delay` (a transfer measurement's `delay` entity, §4.1; the reply of `delay.insert`,
`delay.set`, `delay.nudge` and `delay.track`): `meas`, `rev` (the rev of the commit that
last moved `applied` or `nudged`; for a delay made with its measurement, that measurement's
`config_rev`), `applied: Seconds`, `applied_samples` (f64: samples at the stream rate,
fraction included), `nudged: Seconds` and `nudged_samples` (f64; the offset of `applied`
from the arrival, which `delay.nudge` steps and `delay.set` move), `tracking` (the
operator's switch), `awaiting_pick`, `without_stated_latency` (`WithoutStatedLatency`
{`applied: Seconds`, `arrival: Seconds`}: `applied` and `applied − nudged` with the device
latency the backend states taken off; a second figure to show, never what is applied. The
key is absent where the backend states no single figure, where the latency is not in the
delay and while `applied` is 0). It is in the delay when the reference is an output source:
the output's rig's stated input and output latency, for a measured input of the same rig
(spare inputs excepted), and for one of another rig when both rigs' stamps are
`stamps_at_converter` and the remote input is placed on system time. It follows the
stream, the measurement and the other rig's statement in commits that do not move `rev`.
`delay.track` and a pick commit the delay without
moving `rev`. An `ambiguous` finding sets `awaiting_pick` (decision 1c), committing the
delay and then the finding at consecutive revs: tracking is paused — it moves nothing —
until the operator resolves it with `delay.insert` or `delay.set`, or runs `delay.find`
again (a new finding that is not ambiguous clears it). The delay commands commit no
measurement: its `config_rev` and `edit_rev` stay.

#### Traces (`trace.*`)

A trace's metadata (`TraceMeta`, §4.1) is mirrored state; its columns leave the daemon only
through `trace.get` (`TraceData`: `meta`, `mag_db`, `phase_deg` (nil = magnitude only),
`coherence` (nil = unknown), `group_delay_s` (of the columns served, §5.4; nil without a
phase), `phase_turns` ([i32]: the whole turns that unwrap `phase_deg`, §5.4; nil without a
phase), `peaks` ([`TracePeaks`] {`blank_below` (γ² \| nil), `peaks` (`CurvePeaks`, §5.4)}: those
of `mag_db`, one per mask of the request, in its order; only a transfer, target or sweep
trace takes any), `sweep` (`SweepData` of a sweep trace, else nil), `sweep_readings`
(`SweepReadings`, §3.2 *Sweeps*: what those curves say; nil without `sweep`), `dynamics`
(`DynamicsData` of a dynamics trace, else nil), `level_steps` (`LevelStepsData` of a
level-steps trace, else nil), `ir` (`TransferIr` of a transfer trace
captured with one, else nil), `ir_peak` (`IrPeak` {`amplitude`, `etc`}, as an `ir` frame's
`peak`, §5.4: of `ir`, or of the sweep's own `ir`; nil without one), column order = the trace's grid, NaN = no value),
`trace.export` and `file.save`. A dynamics trace's `mag_db` is one NaN column at its
carrier; its `phase_deg`, `coherence`, `group_delay_s`, `phase_turns`, `sweep` and `ir` are nil. Columns are stored as
measured: offset, polarity, nudge, smoothing and a mic curve applied after capture are
display edits and are never applied to the stored data.

- **Smoothing.** `TraceEdit.smoothing` (`Smoothing` \| nil; transfer, sweep and spectrum
  traces only — any other kind is `invalid`) is applied by the daemon when it serves
  `trace.get`, with the live job's kernel (a spectrum has no phase: its power is smoothed in
  either `mode`; a spectrum capture starts with `magnitude`; a sweep's `DistortionCurve`s
  (the orders, the reference's and the crosstalk), level and floor, are smoothed as magnitudes in either `mode`, after its mic curve, and
  its THD is then the power sum of the smoothed orders, as measured THD is of the orders);
  coherence is never smoothed.
  `trace.export` and `file.save` write the unsmoothed columns (the setting is listed in the
  CSV header), and `trace.average` and math traces combine unsmoothed columns. A capture
  starts with the smoothing its measurement had; an average starts with the smoothing its
  inputs share (nil when they differ).
- **Mic curve after capture.** `trace.mic_curve {trace, input, curve}` puts the named curve of the
  mic library (`MicCurveId` {`mic`, `label`}) on a stored trace, or removes the applied one
  (`curve: nil`; `not_found` when there is none). It is recorded as `TraceMeta.mic_curve` (`TraceMicCurve`: `mic`, `curve:
  MicCurveRef`, `f_norm: Hz`) and is a display edit: `trace.get` subtracts the curve,
  normalised to 0 dB at `f_norm`, from the magnitude before the smoothing — per column on
  log and linear grids, as the band power average on IEC bands, phase and coherence never —
  and corrects a sweep's distortion (order n at f by c(f) − c(n·f), floors alike, THD
  re-summed from the corrected orders; crosstalk by +c(f), its floor alike, whatever curve
  its undriven input has (`CrosstalkCurve.mic_curve`, taken off by the same rules: −c(f)); the
  impulse response untouched). `input` says whose curve it is: nil, or a sweep's
  `measurement_input`, the trace's own; an undriven input of the sweep's `crosstalk` that
  input's, kept as its `CrosstalkCurve.mic_curve`, and `TraceMeta.crosstalk_mic_rev` counts
  the change, which is how a client knows to get the trace again. Any other input is
  `invalid`. `f_norm` is the
  normalisation frequency of the trace's sensitivity calibration (the calibrator's; 1 kHz
  for an electrical one), else of the newest sensitivity calibration of the mic, else 1 kHz; for a
  crosstalk input that of the mic on that input now, as a run takes it, before the newest. The daemon keeps the curve's points with the trace, so a later change to the
  calibration store does not change it. `trace.export` writes the uncorrected columns and
  names the curve in its `# mic:` line (a crosstalk input's in its `# crosstalk_mic:` line); `trace.average` and math traces combine corrected
  columns, and an average's `mic.curve` names the curve its columns now carry. Refused:
  a trace (or crosstalk input) whose `mic.curve` is set (captured with the curve in its columns: a second
  correction would count it twice) and a locked trace (`refused`), a target (`invalid`),
  a curve not in the mic library (`not_found`).

- `trace.capture` stores the measurement's current `tf`, `spec` or `rta` result, formed
  for the capture whether or not anyone subscribes — the result its next frame carries
  (never older than a frame a client has seen), for a `tf` or `spec` result before its
  display smoothing, for a `spec` result with every FFT bin (grid `linear`) where the live
  frame has display columns (grid `log_bins`) — with columns whose validity mask is set
  stored as NaN.
  A transfer result that is not renewed (its reference silent for longer than the averaging
  span), or renewed only in part since, is stored with `stale` saying which columns and how
  old (`TraceMeta`, §4.1); `invalid` only when there is no result at all. `walk.capture`
  refuses either (`invalid`, naming the age): a point's curve is of that point.
  A transfer capture also keeps the impulse response its `ir` frame would carry, formed
  from the same state: `TraceData.ir` (`TransferIr` {`sample_rate_hz`, `ir`: `TraceIr`},
  `t0` re the trace's `delay`), every sample (as the live `ir`, §5.4: 6144 points at 48 kHz). It is nil
  when the measurement has no IR yet (no block accepted with a reference); traces made by
  `trace.average`, math traces, imports of other formats and targets have none.
  A stopped measurement keeps the result its job had as it stopped (formed after its
  final frames, from the same state, with its IR) and a capture stores that, stamped as
  its final frames; it goes when the measurement starts again, is reset, gets a new
  delay or a configuration that would have restarted a running job's averages (a display
  smoothing change of a transfer keeps it, with the new smoothing, and every final frame
  (`tf`, each bins stage, IR) is sent again in the order sent under the new `config_rev`,
  the `tf` display-smoothed as a running job sends it; a spectrum's smoothing change drops
  it), is deleted, or the stream closes. A second `meas.stop` keeps it. When a stopped
  measurement's kept result goes, its frames (`d/<meas>/…`, `bins/<meas>/…`, `hold/<meas>/…`) are cleared
  from the daemon's latest slots, and a reset of a stopped measurement that kept a result
  or still has frames there, or the audio closing while it kept one, gives it a new
  `config_rev`; a job that sends no final frames leaves its last ones, except a topic
  last sent at an older `config_rev` than its result, which goes from the slots: a client drops each frame it holds of a stopped measurement
  whose `config_rev` stamp is older than the newer of the measurement's `config_rev` and
  its `delay`'s `rev` (frame by frame, so the order a
  frame and the state change arrive in does not matter). A capture of a
  kept result is described as at the stop: `created_at` is the stop's time, and `cal`,
  `mic`, `eq_in` and a math capture's operand names are those of the stop. It needs a result in the current stream epoch (`invalid` otherwise:
  none yet while running, none kept while stopped, SPL measurement). Metadata: `kind` (`TraceKind`, tagged by `type`: `transfer`,
  `target`, `spectrum` {`scale`, `level`: `SpecLevel`}, `rta` {`scale`, `weighting`: `Weighting` \| nil, not recorded: a trace older than the field}), `source.captured` {`meas`, `meas_name`,
  `epoch`, `at_sample`}, `edit.owner` the measurement, `delay` (the delay the DSP used),
  `depth` (transfer),
  `cal` (spectrum / RTA: the calibration the measurement used, picked by the calibration
  matching rules below;
  transfer functions are ratios and always `uncalibrated`), `mic` (the input setup's mic
  name and the mic curve applied to the captured columns as its full `MicCurveRef` — label,
  file, content hash —, nil without a mic name; a sweep
  names no curve, its analysis works on the raw recordings), `mic_curve` (nil: see
  *Mic curve after capture*), `created_at`. A math trace captures as its domain's kind
  (`transfer`, `spectrum` {`scale`, `level`}, `rta` {`scale`, `weighting`}) with `source.math` {`meas`,
  `meas_name`, `epoch`, `at_sample`, `expr`, `operands`: [`NamedOperand` {`operand`,
  `name`}] — the operands that went into the captured result, named as at capture —,
  `phase`: `PhaseBasis`, `level_difference` (bool): the frame's `quantity` was
  `level_difference`}, `delay` its stated delay, `depth` and `mic` nil,
  `uncalibrated`; `refused` when the expression lacks its operands at that moment.
- **Slots.** `TraceEdit.slot` (1…9 or nil), per slot holder: a capture's (`source`
  `captured` or `math`) is the live curve it was taken of (`source.meas`, a measurement or
  a math trace), a trace in the imported group's is that group, any other trace's is its
  `edit.owner`. Each holder's slot N holds at most one trace, so a measurement and a math
  trace made on it each have a slot 1. Capturing or updating into a slot clears it on the
  trace of the same holder that held it (a `trace` event for that one too). Traces filed
  into the imported group (`meas.delete` keeping its traces) keep their slot only where no
  trace of the group holds it already; a session file read with two traces of one holder
  in a slot keeps it on the first (file order) and clears it on the others.
- **Last write wins.** `trace.update` replaces the whole `TraceEdit` and carries no
  `base`: of two clients' edits, the later one stands whole.
- **Lock.** `trace.update` on a locked trace may change only `visible`, `order`, `slot`,
  `owner` and `locked` (not `smoothing`); `trace.delete` and `trace.mic_curve` of a locked trace are
  `refused`.
- **Time base (decisions 8a / 8b).** Captured traces (`captured`, `sweep`) share the
  time base of their stream epoch, and so does a `math` capture whose `phase` is
  `shared_time_base` and whose expression is a sum, difference or average (a ratio or a
  cascade is relative, in no time base); every other source (`imported`, `generated`,
  `average`, other `math`) is independent.
- `trace.average`: ≥ 2 distinct traces of one kind (no targets; a tone and a density
  spectrum are different kinds). Transfer: `power` (RMS
  magnitude, phase of the complex mean), `complex`, `coherence_weighted` (weight
  γ²/(1 − γ²), γ² capped at 0.999); every input's phase is re-referred to `reference`
  (`DelayReference`: `trace` {`trace`} = that input's measured delay, or `fixed` {`delay`})
  before combining, and the result's `delay` is that reference. Phase methods need every
  input captured in the same epoch (`invalid` otherwise); a power average without a shared
  time base, or with an input without phase, keeps the magnitude only. Spectrum / RTA:
  `power` only, all on one grid. A column is valid only where every input is. The result is
  on the first trace's grid (others resampled). `source.average` {`traces`, `method`,
  `reference`, `level_difference` (bool): an input's levels are a difference, so the
  average is one, in dB}.
- `trace.import`: a WAV / RF64 file (`format: ir_wav`, or `auto` on a `RIFF` / `RF64`
  header) is an impulse response (§7.6); `ir` (`IrImport`) says how to read it and is
  `invalid` (problem `bad_options`) on a text file or with `role: target`. Otherwise the
  file text is parsed by `format` (§7.1) and, unless it is an ac2 CSV
  on a known grid, resampled onto a log grid (48 points per octave, 96 when the file is
  denser) — magnitude and coherence linear over log frequency, phase unwrapped first.
  `role: target` keeps the magnitude only and makes `kind: target`. The name is the ac2
  header's `name`, else the file name without extension; `delay` is the ac2 header's
  `delay_ms` (0 for other files). An ac2 sweep export with its analysis facts and impulse
  response imports as a `sweep` trace. `source.imported` {`file_name`, `format`, `notes`,
  `ir_file`, `level_difference`}:
  `notes` lists what the file held that the trace does not keep (`ImportNote`:
  `sweep_off_grid` — distortion is never resampled;
  `mic_curve_not_applied` — the export named a mic curve applied after capture, the
  columns are without it; `crosstalk_mic_curve_not_applied` — it named one of a crosstalk
  input, likewise; `ir_truncated` — an impulse response longer than 65536 samples,
  cut around its peak). `ir_file` (`IrFile` \| nil) are the facts of an imported impulse
  response (§7.6). `level_difference` (bool): the ac2 header's `kind` named a level
  difference, so the levels are in dB, not in the kind's `scale`. The trace is listed under `owner` (`TraceOwner`: a measurement, or
  `imported`): a target loaded for the system being tuned belongs with that system's
  measurement; `not_found` for a measurement that does not exist, `invalid` for a math
  trace (math owns no traces). A refused file is `invalid` with
  `detail: {type: import, line (1-based) | nil, problem: ImportProblem}`.
  `ImportProblem`: `not_text`, `no_data`, `bad_number`, `column_count`, `too_few_columns`,
  `not_ascending`, `out_of_range`, `too_many_rows` (> 65536, IR rows too; a dynamics trace's envelopes > 6 144 000),
  `bad_header`, `bad_coherence`, `not_wav` (not a readable WAV / RF64 file),
  `pick_channel` (a multi-channel file without `ir.channel`, or a channel it lacks),
  `no_impulse` (every sample zero or not finite, fewer than 2), `bad_options` (above, or
  a gate not finite, `pre` < 0 or `post` ≤ 0).
- `trace.target`: a target curve the daemon generates instead of reading a file, as a
  `kind: target` trace under `owner` (as `trace.import`'s), named `name`, `source.generated` {`curve`}, `delay`
  0. `TargetCurve` (tagged by `type`): `flat` (0 dB); `tilt` {`slope_db_per_oct`,
  `pivot: Hz`, `lf_shelf: LfShelf | nil`} — `slope · log₂(f / pivot)` dB plus, with
  `LfShelf` {`gain: Db`, `corner: Hz`}, the cookbook second-order low shelf at slope S = 1
  with half its gain at `corner` (analog prototype); both on the 1/48-octave log grid from
  20 Hz to 20 kHz; `loudness_shift` {`from: Phon`, `to: Phon`} — how the perceived tonal
  balance of a programme balanced at `from` changes when played at `to`: the difference of
  the two ISO 226:2023 equal-loudness-level contours, each referred to its own 1 kHz value
  (`C_from − C_to`, 0 dB at 1 kHz), defined at the standard's 29 one-third-octave
  frequencies (20 Hz … 12.5 kHz) and on the log grid between them linear over log frequency.
  It describes perception, not a response to equalise to. The standard specifies the
  contours up to 90 phon (80 phon from 5 kHz); a level above that is accepted and computed
  by the same formula, and the curve is extrapolated there (clients say so). `invalid`
  outside slope ±6 dB/oct, pivot 20 Hz … 20 kHz, shelf gain ±20 dB, corner 20 … 1000 Hz,
  loudness 20 … 100 phon, or `from` = `to`.
- `trace.export` `format: ir_wav`: the trace's impulse response (a transfer trace's `ir`,
  else a sweep's) as a mono 32-bit float WAV at its sample rate, every stored sample as
  stored (an imported file's samples come back bit-exact; `file_name` `<name>.wav`). A trace
  without one, or with one stored decimated (one point per several samples, longer than
  65536), is `invalid`.

#### Spatial walks (`plan.*`, `walk.*`)

`docs/design/spatial-walk.md`. A **plan** (`PlanSpec`: `name`, `outline` [[x, y]],
`ceiling` m \| nil, `zones` [{`name`, `outline`, `ear_height`, `weight` \| nil, `seats` \|
nil}], `markers` [{`name`, `kind` speaker \| foh \| point, `at` [x, y, z], `heading_deg` \|
nil}], `surfaces` [{`surface`, `material`}]; metres) lives in the daemon's plan library,
one `<name>.json` per plan in its data directory (`plans/`: the plan's fields beside
`version: 1`; a file of no or another version is skipped and logged), mirrored as
`State.plans`.

- `plan.save` checks the plan (`ac2_room::plan::validate`: simple counter-clockwise
  polygons, zones inside the outline, markers inside the room …) and replaces the one of
  that name; `invalid` with the reason, or for a name that is no file name (letters,
  digits, space, `-`, `_`, `.`, not starting with `.`); `refused` for a name another plan
  holds in another case. Last write wins: `plan.save` carries no `base`. `plan.delete` is `not_found` for a name the library lacks; the session's
  copies stay.
- `walk.new` starts a walk (`WalkState`: `id`, `name`, `plan`, `kind` live_transfer \|
  sweep, `mics` [`WalkMic` {`meas`, `input`}], `points` [{`label`, `at`, `step: u16`, `mic:
  WalkMic`, `state` {`type`: pending \| captured {trace, context} \| skipped}}], `step: u16 |
  nil`, `average: MeasId | nil`, `room: WalkRoom | nil`) through 1 … 64 points (unique
  non-empty labels, finite, `z` ≥ 0). The plan is the session's copy when it holds one, else
  the library's, copied into `State.walk_plans` (so a library edit mid-walk changes
  nothing). A **live** walk's `meas` are 1 … 8 session transfer measurements, one per mic,
  each on its own measurement input: mic *k* is `{meas[k], its measurement_input}`. A
  **sweep** walk's `meas` is one session sweep measurement with at most 8 measurement inputs:
  its mics are `{meas, input}` for each of its `measurement_inputs`, in order. No other walk
  may name a measurement (`invalid` otherwise, `refused` for one another walk names).
- **Steps.** The daemon groups the points into steps that place every mic once
  (`ac2_room::steps::group`): one mic takes the points in walking order; with several, the
  first step puts mic *k* at the *k*-th point and each later step pairs the mics with the
  points left so the summed distance each is carried from its last point is least (fewer
  points than mics: the nearest mics go, the others sit out). A point's `step` and `mic`
  say where it belongs and which mic stands (or stood) there; the walk's `step` is where
  the mics are: each stands at its pending point of that step.
- A **move** — `walk.new`, `walk.goto`, `walk.swap`, the advance after `walk.capture` or
  `walk.skip`, `walk.redo` — resets a live walk's measurements' averaging (`meas.reset`)
  and turns their delay tracking on. A sweep walk's move resets nothing: a sweep has no
  running average or tracking, its run at the step is the capture.
- `walk.capture` captures at every pending point of the current step in one step (all or
  none), each by its point's `mic`, each trace named `<label> · <mic>` (the input's mic,
  else the measurement's name) with `position` set, and `captured_unsettled` when the frame
  was not ready: `filled` < 1, a fault refusing its blocks, a delay change after the
  averages restarted (an older config rev) or an arrival awaiting the operator's pick. It
  goes to the next step with a pending point after the current one (wrapping round), `step`
  nil when none is left. `refused` at a step with nothing pending (redo a point), `invalid`
  when `step` is nil. The point's `context` (`CaptureContext` {`at`, `mic: MicState | nil`
  (`MicState` {`name`: string, `curve`: `MicCurveRef` \| nil}),
  `eq_in: [EqMark {set, rev}]`}) records the same facts its trace records (`created_at`,
  `mic`, `eq_in`), so a client can say when a walk's captures were taken on different days
  or, for one mic, under another mic, mic curve or EQ. Calibration and generator level are
  not recorded: a transfer is a ratio of two inputs, and both cancel out of it. A sweep
  walk refuses `walk.capture` (`refused`): its capture is a run of its sweep measurement.
- **Sweep walk capture.** A `sweep.run` of a sweep walk's measurement while its mics stand
  at a step records only the standing mics' inputs (its `measurement_inputs`), plays under
  the lease and the max level as every run, names each trace `<label> · <mic>` (the input's
  mic, else its name as a run names it) with `position` set, and once `done` captures each
  standing point by its trace and goes to the next step with a pending point. A run that is
  refused, fails or is aborted leaves the points pending. While the walk's run plays or is
  analysed, `walk.goto`, `walk.skip`, `walk.redo`, `walk.swap`, `walk.update` and
  `walk.delete` on it are `refused`: the run records the mics where they stood. A run of
  the measurement with every point captured or skipped is an ordinary run.
- `walk.goto` puts the mics at step `step` (`not_found` past the last). `walk.skip` marks
  one point skipped (a captured one's trace becomes `superseded`; `refused` when skipped
  already); when that leaves the current step nothing pending, the walk goes on to the next
  step, else the other mics stay. `walk.redo` makes one point pending again (its trace
  `superseded`) for the mic that captured it (for a mic its step leaves free when a swap
  gave that mic another of the step's points) and goes to its step, where only the mics of
  pending points stand. `walk.swap` moves the mics at `points` (two or more pending points
  of the current step) round by one: each to the next listed point, the last to the first;
  the same exchange applies to the pending points of later steps, so every mic walks on
  from where it now stands (`refused` for a point not pending at the step). `walk.update`
  renames the walk and edits its points by label, grouping them into steps again: a kept
  point keeps its state (a captured one its position and mic too); a captured point cannot
  be taken out (`refused`). Last write wins: `walk.update` carries no `base`.
- The walk's **average** is a power-average math trace of the captured points' traces,
  in point order, owned by the walk's first measurement and named `<walk> · average`: made
  (and started) at the second capture, its `of` updated after every capture, skip and redo
  (as `meas.update`, which restarts it), kept (holding no average) when fewer than two captures are left.
- A sweep walk's **room** (`WalkRoom` {`positions`, `sources` (1), `broadband`, `octave`,
  `third`: [`WalkRoomBand` {`centre: Hz | nil`, `edt`, `t20`, `c80`, `d50`:
  `PositionMean` {`mean`, `min`, `max`, `n`} \| nil}]}, ISO 3382-1) is made from its
  captures' room parameters after every capture, skip and redo: per band (matched by
  mid-band frequency), the arithmetic mean, least and greatest over the positions that
  give the parameter; `n` counts them (a position whose decay refuses it in the band is
  left out), nil when none does. `positions` counts the captures carrying room parameters.
- While a walk names them, its measurements, its average and its points' traces cannot be
  deleted, nor its measurements change kind or measurement inputs (its mics; `refused`). `walk.delete` keeps the traces
  and the average, which becomes an ordinary average of them; the plan copy goes with the
  last walk walking it.

#### Room simulation (`sim.*`)

`docs/design/spatial-walk.md` §7. The daemon simulates a plan with the `ac2-roomsim`
engine (image sources for the early reflections, ray tracing for the late field, per
octave band 125 Hz … 8 kHz) on a worker thread of its own. A simulation is not a
measurement and makes no trace; its latest run or fit is `State.sim`, its latest coverage
map `State.sim_map` (a `sim` event carries the one, a `sim_map` event the other), neither saved with
the session. One runs at a time (runs, fits and maps share the worker).

- `sim.run` {`request`: `SimRequest` {`plan`, `sources` [speaker marker names], `receivers`
  {`type`: `walk` {`walk`} \| `points` {`points` [{`label`, `at`}]}}, `settings`}} simulates
  every source at every receiver. `SimSettings` {`image_order` 0 … 4 (front ends send 3),
  `rays_per_band` 1 … 1 000 000 (front ends send 20 000, per source), `budget` s > 0 … 600
  (front ends send 10; the ray tracing's wall time, shared by the sources), `seed` (front ends send 0; the same seed
  gives the same result)}. At most 64 receivers and 64 source × receiver results. The plan
  is the session's copy when it holds one, else the library's. Surfaces carry their
  `material` by the simulator's name; an untagged wall or ceiling is `plaster_on_masonry`,
  an untagged floor `concrete`. Sources are omnidirectional points; air absorption at
  20 °C, 50 % RH. When a `sim.fit` on an identical plan came before, the run uses its
  fitted absorption (`absorption` `fitted`), else the table's (`assumed`).
- `sim.fit` {`request`: `SimFitRequest` {`walk`, `source`, `settings`}} fits the plan's
  absorption to a **sweep** walk's measured T20 (`WalkRoom`), its receivers the walk's
  captured points: one scale per octave band on every surface's absorption, from the
  Eyring scale, Newton steps on log T20 against log scale, fixed seed, stopping when every
  fitted band is within 3 % or after 6 passes (`budget` per pass). A band the walk gives no
  T20 keeps the table's absorption. `not_found` for an unknown walk.
- Both reply `sim` with the started state (`status` running) and refuse with `detail` `sim`
  {`reason`: `SimRefusal`}, `refused` for `busy` and `invalid` for the rest: `outdoor` (no ceiling), `unknown_material`
  {`surface`, `name`}, `plan` {`reason`} (does not validate), `no_speaker` {`name`},
  `outside` {`name`} (a source or receiver not inside the room), `empty`,
  `not_a_sweep_walk`, `no_measured_t20`, `busy` (one is running), and `invalid` for
  settings out of range.
- `sim.map` {`request`: `SimMapRequest` {`plan`, `sources` [speaker marker names; their
  energies add as power], `spacing` m (front ends send 1.0), `band` Hz \| nil (a nominal octave
  centre 125 … 8000; nil: every band summed, broadband), `window` s (0 … 0.5, front ends send 0.05:
  the direct sound and early reflections), `image_order` (0 … 4, front ends send 2)}} maps the
  direct and early energy over the plan's zones, image sources only (no ray tracing): a
  grid of `spacing` squares over the zones' extent, a cell kept when its centre lies in a
  zone (the first that holds it gives its ear height) and inside the room. The result is
  `SimState.map`: `SimMap` {`spacing`, `origin` [x, y] (centre of column 0, row 0), `band`,
  `window`, `cells` [`SimMapCell` {`col`, `row`, `db`}], `spread`
  (`SimMapSpread` {`median` (the louder of the middle two), `quietest`} dB re the loudest \|
  nil without a cell)} with `db` the cell's level re the
  map's loudest cell, ≤ 0, floored at −40. At most 4096 cells: a finer spacing is refused
  `map_too_fine` {`cells`, `max`}; no zone, or no cell centre in one, `no_zones`; `invalid`
  for a band that is not an octave of the simulation, or a spacing or window out of range.
  The kept fit applies as to `sim.run`. A map's `settings.rays_per_band` is 0 and its
  `sources` carry no receivers.
- `sim.cancel` stops the running simulation (`refused` when none runs) and replies `sim`
  with it `cancelled` {`why`: `operator`}. A run also stops `cancelled` when its plan changes
  or is deleted (`plan_changed`; saving it unchanged does not), when the fit's walk is
  deleted (`walk_deleted`) and at `stream.close` (`stream_closed`).
- Progress: `sim` events (`sim_map` for a map) with `status` `running` {`stage` `image_sources` \|
  `ray_tracing` \| `analysis`, `done`, `total`, `source` (index), `pass` (fit pass, 1-based; 0 for a run)}, at
  most five a second, then `done`, `cancelled` {`why`} or `failed` {`msg`}.
- **`SimState`** {`id: SimId`, `plan`, `kind` {`type`: `run` \| `fit` {`walk`} \| `map`},
  `walk` (`WalkId` \| nil: the walk whose points are the receivers, for a run at a walk and a
  fit), `settings`,
  `status`, `bands` [Hz] (nominal octave centres; every per-band list follows them),
  `absorption` {`type`: `assumed` \| `fitted` {`walk`, `positions`, `bands` [`SimFitBand`
  {`scale` \| nil (nil: assumed), `measured`, `simulated` (s \| nil), `converged`}]}},
  `sources` [`SimSource` {`name`, `at`, `receivers` [`SimReceiver` {`label`, `at`,
  `arrivals` [`SimArrival` {`time` s, `energy` [per band], `level` (Db \| nil:
  its energy over all bands re that of the direct sound, or of the first arrival where the
  room hides it; nil when either is zero), `path` [surfaces, empty
  for the direct sound]}] (the first 48 by time), `late` `SimEchogram` {`bin` s, `energy` [per band
  [≤ 128 bins]]} (the ray-traced late energy), `room`: `RoomAcoustics` (ISO 3382-1, octave
  bands and broadband; no third-octave bands)}], `room`: `WalkRoom` \| nil (the mean over
  the receivers)}] (empty until done), `schroeder` Hz \| nil, `valid_above` Hz \| nil (below
  it the room is modal and the simulation not valid), `eyring` [s] (Eyring's T with air),
  `rays_per_band` (traced, least over the sources), `budget_exhausted`, `lost_rays`, `map`
  (`SimMap` \| nil, a map's)}. The
  room parameters are ac2-core's evaluation of an impulse response synthesised from the
  arrivals and the late field, each band from that band's energy alone: like with like
  with a measured response.
- **Kept fit:** the latest finished `sim.fit` is kept by the daemon for later runs and maps
  of the identical plan and mirrored as `State.sim_fit`: `SimFitKept` {`plan`, `walk`,
  `absorption` (`fitted`)} \| nil, carried by `sim_fit` events (nil: dropped, when its walk
  is deleted or its plan changes or is deleted). Not saved with the session.

#### Sweep runs (`sweep.run`)

Design: `docs/design/sweep-distortion.md`. `sweep.run {lease_token, meas, name}` runs the
sweep measurement `meas` (`MeasKind::Sweep`, `SweepConfig` above) with its settings:
`sweep: EssSpec` {`start: Hz`, `end: Hz`, `duration`, `fade_in`, `fade_out`}, `tail`
(silence recorded after each sweep: the room's decay and its noise, at most 20 s; nil or
shorter = the analysis minimum, ≥ 1 s), `resolution` (`Resolution`, the trace's grid, §3.2
*Resolution*), `lf_harmonics` (`LfHarmonics`, the harmonic windows
at the lowest columns, harmonics below about 1 kHz: `standard` puts every order in one shared
window, short enough for H5 — the lowest floor; `fine` puts each order in the longest window
between its neighbours' impulses, with the fundamental and the floor in that window — finer
low-frequency resolution and lower columns (a 5.5 s sweep from 10 Hz: H2 from 10 Hz where
the shared window stops near 20 Hz), a floor
higher by the window's length over the shared one, and a `post_roll` of at least four of the
longest window; it changes the recording, so it is a setting of the measurement). The emitted sweep keeps the rate but starts up to two
octaves below `start` (a whole number of cycles per rate constant, at least 1 Hz) and fades
in up to `start` in place of `fade_in`, so a path's switch-on transient lies below the
analysed band; responses are reported from `start`. `fade_in` is played only by a run
whose start cannot be extended lower: a start of about 1 Hz, the lowest emitted start, or a
sweep so short that it has one cycle per rate constant (`duration / ln(end / start)`; from
20 Hz to 20 kHz, about half a second). Otherwise the onset fade is derived; `fade_in` and
`fade_out` together must fit in the sweep either way. `name` nil names the trace `Run <number>`. The
run plays the measurement as it is when it starts: an edit while its generator is armed is
what plays.

- Refused (`refused`) when any of its levels is above the max level (nothing plays; the
  message names the level), or while the measurement's generator is not armed
  (`not_armed`: arm it with `gen.arm{what: meas}` first, as any generator is armed before it
  plays), while a loopback detection plays or another sweep or dynamics run is under way
  (one run at a time; the message names it), or without an open stream; with
  `output_owned` when the measurement's outputs changed since the arm and one of the new
  ones is another generator's (the run is refused, the arm and its claims kept; an accepted
  change moves the claims, the outputs left free once faded out); with detail `reference_not_played` when the reference is
  the loopback's input and the loopback's output is not among `outputs`, or an output
  source `OUT_BASE + n` and `n` is not among them. `invalid`: not a
  sweep measurement, inputs not captured, outputs not in the stream, sweep parameters the
  generator refuses at the stream's rate. A sweep walk's run of several levels is `refused`
  (a walk's sweep plays one level).
- The daemon routes the generator to `outputs` and plays, level after level in the order of
  `levels`, `repeats` synchronised sweeps each followed by its silence (`post_roll`, ≥ 1 s
  and ≥ `tail`): each sweep is built at its own level, so the level changes only in the
  silence between sweeps. It records the reference and every measurement input, analyses
  each level's recording against the reference on a job thread as soon as it is in and
  stores one trace of `kind: sweep` per level and measurement input, owned by the
  measurement (source `sweep` {`meas`,
  `meas_name`, `run`, `number` — the measurement's run counter, past every run it made,
  deleted ones included (the session keeps it as `next_run`, §7.2) —, `epoch`, `sweep`,
  `level` — the level the trace was played at —, `repeats`, `lf_harmonics`, `reference_input`,
  `measurement_input` — the trace's own input —, `input_name` — that input's name at the run,
  as every client names it (`MM1 34804`, `pupu in 5`) —, `input_kind` — `mic` \| `line`, the
  input's kind at the run, `line` for any input not a mic (line or digital)}, `delay` = its
  arrival). The traces are named the run's `name`; with several levels each adds ` · ` and
  its level (`Run 1 · −40.0 dBFS`); with several inputs then ` · ` and its input's name (the
  mic name, else the device's channel name, else `Input N`). Each trace carries its own
  input's mic and active mic curve (`mic`, `mic_curve`), as every measurement on that input
  does. One input's refused analysis refuses its level (`msg` names the input, and the level
  when there are several). While it plays
  its generator is `firing`, of kind `run` at the highest of its levels; once the last level's recording is in it is
  disarmed (`last_action` `stop` by the daemon; the lease stays with its holder), its outputs
  free once faded out, so the next sweep or stimulus needs an explicit arm. Other generators
  play, arm, fire and change beside it on their own outputs; a stop of its generator, the end
  of the lease that ran it (after which its generator is armed again with its claims) and a
  closed stream abort it.
- Progress and outcome are the `sweep` entity (§4.1), `SweepRun`: `id`, `meas`, `owner`,
  `name`,
  `reference_input`, `measurement_inputs`, `crosstalk_inputs`, `outputs`, `levels`, `sweep`, `sweep_duration`
  (actual, of each emitted sweep), `post_roll`, `repeats`, `gate`, `lf_harmonics`, `resolution`, `started_at`,
  `clocks_lost` ([rig]: the remote rigs its inputs are on whose clocks stopped allowing
  the run after it started; audio or a link missing only after the recording is complete
  does not count; the phase and delay of what those rigs recorded may be off, and the traces
  the run stores name them, `TraceMeta.clocks_lost`, §4.1), `status` (`SweepStatus`, tagged by
  `type`): `playing` {`level`, `repeat`, both 1-based} → `analysing` → `done` {`traces`: one per
  level and measurement input, level by level in `levels` order, within a level in
  `measurement_inputs` order} or `failed`
  {`reason`, `msg`, `traces`, `missing`: [dBFS]}: the run is incomplete. `SweepFailure`: `stopped` (`gen.stop`, `gen.release`, a second acquire),
  `lease_expired`, `stream_closed`, `dropout` (audio lost while recording), `no_reference`
  (the reference carries no sweep), `analysis`, `no_stimulus` (no measurement input carries the
  sweep above its noise at a level: silent, or no arrival stands above the noise; not
  measured; while one input carries it, the others are stored as read). A stop,
  dropout or refused level ends the run
  there: the audio of the level under way is discarded, the levels recorded before it are
  analysed and stored, and `failed.traces` lists them, ordered as `done`'s (empty when it
  ended in its first level), and `failed.missing` the levels not stored, in `levels` order. A `file.load` discards what is not stored yet.
- `trace.get` of a sweep trace: `mag_db` / `phase_deg` are the fundamental's response (mic re
  reference, phase referred to the arrival; NaN outside the sweep), `coherence` nil, and
  `sweep` (`SweepData`): `harmonics` ([`HarmonicCurve` {`order`, `curve`}], H2…H5), `thd`,
  each `DistortionCurve` {`level_db`, `floor_db`} in dB re the fundamental per grid column
  (harmonic k at k·f is reported at the fundamental f; NaN where that order is not measured);
  `reference_harmonics` ([`HarmonicCurve`] \| nil: the reference input's own H2…H5,
  separated against the emitted sweep as the measurement's are, re its own fundamental; nil
  only for a sweep imported from an export written without them); `crosstalk`
  ([`CrosstalkCurve` {`input`, `name` (as at the run), `mic` (`MicState | nil`), `mic_curve`
  (`TraceMicCurve | nil`), `curve`}], one per crosstalk input in
  `crosstalk_inputs` order, empty for none: `level_db` is the undriven input's response over
  the measurement input's linear window, opened back to the reference's arrival, re the
  measurement's fundamental at the same column, `floor_db` its noise in a window of that length
  re the same fundamental; magnitude only; `mic` and `mic_curve` are the undriven input's as the
  trace's are the measurement input's: set to the curve in use at the run, stored as measured,
  served corrected by both curves; both nil: not corrected for that input's mic (none, or not
  recorded: a sweep stored before session format 65); no command changes them; a digital silence
  reads −200 dB; valid by the
  same rule as a distortion point);
  `ir` (`TraceIr` {`t0`, `dt` re the arrival (the trace's `delay`), `linear`, `etc_db`}, from H5's window to the
  end of the linear window, at most 16384 points, peak-preserving); `info` (`SweepInfo`:
  `sample_rate_hz`, `rate` (L: harmonic k's impulse at −L·ln k), `duration`, `repeats`,
  `arrival`, `reference_level` (loopback gain), `window_pre`, `window_post`, `gate_pre`,
  `gate`, `floor_margin`, `clipped` (a sample of any recorded input — reference, measurement
  or crosstalk — reached full scale)); `room` (`RoomAcoustics | nil`, below; nil only for a
  sweep imported from an export written without it); `unresolved` (`SweepUnresolved | nil`,
  §3.2 *Resolution*; nil only for a sweep imported from an export written without it). A distortion point is valid when
  `level_db ≥ max(floor_db + floor_margin, −144.4 dB)`; otherwise it reads "<" that bound.
  −144.4 dB is what a 24-bit sample resolves: the limit of a path without a finite floor (a
  digital loopback's `floor_db` is −∞ or rounding residue).
  `sweep_readings` (`SweepReadings`) is that rule applied to the curves as served, and is
  stored nowhere: `harmonics`, `thd` and `reference_harmonics` (empty without) hold a
  `CurveReadings` per curve {`below` ([db \| nil] per column: the bound under which the level
  lies within the noise; nil: the column reads its `level_db`, or was not measured where that
  is NaN or +∞), `sample_bound` (the highest of `below` where one of them is what a sample
  resolves, else nil), `highest` ({`freq`, `level`} of the highest valid point outside
  the curve's `unresolved` ranges — `harmonics`, for a crosstalk curve `response` — \| nil),
  `only_unresolved` (valid points lie only inside those ranges, so `highest` is nil)};
  `harmonic_arrivals` ([Seconds], −L·ln k re the arrival, in `harmonics` order); `thd_at`
  ([`DistortionAt` {`at`, `reading`}] at 100 Hz, 1 kHz and 10 kHz; `reading` is `{type:
  not_measured}`, `{type: below_floor, bound}` or `{type: level, level}` of the nearest column
  within 1/12 octave); `near_reference` ([{`order`, `within`, `columns`, `span`}]: the orders
  that somewhere read less than `within` above the reference's own); `lowest_floor` ([db] per
  column: the lowest `floor_db` of the orders, NaN where none has one); `crosstalk` ([{`curve`
  (`CurveReadings`), `at` (`DistortionAt`, 1 kHz), `measured`, `below` (column counts),
  `below_span` (`FreqRange` \| nil)}], in `SweepData.crosstalk` order).
- `RoomAcoustics` (ISO 3382-1 room parameters of the full-rate impulse response, design
  `docs/design/room-metrics.md`): `broadband` (`RoomBand` of the IR as captured), `octave`
  ([`RoomBand`], 63 Hz…8 kHz) and `third` ([`RoomBand`], 50 Hz…10 kHz), each only bands
  whose edges lie inside the sweep's range; `span_end` (`Seconds`, end of the IR analysed re
  the arrival: the end of the silence after the sweep). `RoomBand`: `centre: Hz | nil` (nil =
  broadband), `onset` and `truncation` (`Seconds` re the arrival: the band's trigger and where
  its decay meets the noise), `decay_range` (`Db | nil`: depth of the decay curve there, nil
  without a decay), `edt`,
  `t20`, `t30` (seconds), `c50`, `c80` (dB), `d50` (ratio 0…1), each a `RoomValue` (tagged by
  `type`: `value` {`value`} or `refused` {`reason`}), and `curvature` (`f64 | nil`, percent
  100·(T30/T20 − 1) when both are given). `RoomRefusal` (tagged by `type`): `no_decay`,
  `insufficient_range` {`range`, `needed`} (`Db`; EDT, C50, C80, D50 need 20 dB, T20 35 dB,
  T30 45 dB), `filter_limited` {`bandwidth_decay`} (bandwidth × decay time below 8). A refused
  value is never sent as a number.
- Smoothing, averages and math traces treat a sweep trace as a transfer function (magnitude and
  phase; the distortion stays with the sweep trace).

#### Dynamics runs (`dynamics.run`)

Design: `docs/design/dynamics.md`. `dynamics.run {lease_token, meas, name, rests_from}` plays
the dynamics measurement `meas`'s programme, all in whole carrier periods: a linearity check
(`pilot − 6 dB`, then `pilot`, 2 s each), then for each burst level (outer) and length (inner)
a burst at that level followed by a rest at the pilot, then a 20 ms fade. The carrier is
snapped to the nearest frequency whose period is a whole, even number of samples (a multiple
of 4 for `peak` onset) at the stream's rate; every burst starts and ends on an onset point.
A rest ends at the first onset point after the analysis has seen the processor recover
(gain within 0.05 dB of its baseline, at least 2 s), or at `rest_max`, which the source counts
itself; with `rests_from` (a dynamics trace) the rests are those of that trace, replayed, so
an A/B pair plays an identical programme. The generator's level is the highest burst level
(crest factor √2), checked against the max level at every run. `name` nil names the trace
`Run <number>`.

- Refused (`refused`) above the max level, while the measurement's generator is not armed
  (`not_armed`), while a loopback detection plays or another sweep or dynamics run is under
  way (one run at a time), or without an open stream; `reference_not_played` and
  `output_owned` as for a sweep. `invalid`: not a dynamics measurement, inputs not captured,
  outputs not in the stream, a carrier the stream's rate cannot play (period below 12
  samples), `rests_from` not a dynamics trace or with another step count.
- While it plays its generator is `firing`, `run` at the highest level (the measurement
  names the carrier); other generators arm, fire and change beside it on their own outputs.
  A stop of its generator (or of all), the end of the lease that ran it (expiry, release, a
  gate trip) and a closed stream abort it with the ordinary fade-out; after a lease's end
  its generator is armed again with its claims. When the last rest is in, the
  generator is disarmed (as after a sweep) and one trace of `kind: dynamics` is stored, owned
  by the measurement (source `dynamics` {`meas`, `meas_name`, `run`, `number` — the
  measurement's run counter, as for a sweep run —, `epoch`}), `cal`
  `uncalibrated`, on a one-column grid at the carrier (`log`, 48 per octave) whose column is
  a gap.
- Progress and outcome are the `dynamics` entity (§4.1), `DynamicsRun`: `id`, `meas`,
  `owner`, `name`, `reference_input`, `measurement_inputs`, `outputs`, `carrier` (played),
  `onset`, `pilot`, `bursts`, `durations` (played: whole periods), `rest_max` (played),
  `rests_from`, `longest` (the longest the run can take: every rest at its longest or
  replayed length), `started_at`, `clocks_lost` (as `SweepRun`'s), `status` (`DynamicsStatus`, tagged by `type`): `playing`
  {`step` (1-based; 0 before the first burst), `steps`, `phase` (`DynamicsPhase`: `waiting`
  \| `check` \| `burst` \| `rest`)} → `done` {`trace`} or `failed` {`reason`, `msg`}.
  `DynamicsFailure`: `stopped`, `lease_expired`, `stream_closed`, `dropout`, `no_reference`
  (the reference carries no programme), `pilot_not_below_threshold` (the gain at the pilot
  differs from the gain 6 dB below it), `mismatch` (the reference's edges do not match the
  programme, or its end never came), `no_stimulus` (no measurement input holds a steady
  carrier at the pilot in the linearity check: none carries the programme; not measured).
- `trace.get` of a dynamics trace: `dynamics` (`DynamicsData`): `info` (`DynamicsInfo`:
  `sample_rate_hz`, `carrier`, `period` (samples), `onset`, `pilot`, `bursts`, `durations`,
  `rest_max`, `replayed`, `reference_input`, `steps`: [`DynamicsStep` {`level`, `burst`,
  `rest` (as played), `recovered` (false: the rest reached `rest_max`)}]), `inputs`:
  [`DynamicsInput` {`input`, `name`, `delay` (the processor's envelope delay), `g0` (gain at
  the pilot re the reference; both nil: the input held no carrier in the linearity check, so it
  has no readings and no envelope points; the run goes on while another input does), `rows`: one `DynamicsRow` per step}], `envelopes`: per input
  (as `inputs`), one `DynamicsEdges` {`start`, `end`} per step, each edge a
  `DynamicsEdgeCurve` of parallel f32 arrays of one length {`t` (s from the edge), `gr_db`,
  `h_db` (four arrays, H2…H5 re the fundamental, NaN where blind or not above the
  floor), `thd_db` (their total, by the rule of `DynamicsRow`'s `thd`: the four together against
  their floors together, so not the sum of the `h_db` that read; NaN where blind or not above that
  floor; an empty array in a run stored without it)}, as `dynamics.envelope`. A long run at a
  high carrier holds tens of MB of envelopes, over the ctrl message limit (`too_large`):
  `dynamics.table` reads its step table, `dynamics.envelope` one step's envelopes of one
  input, `trace.export` all of it. `gr_db` is NaN where the input is silent.
  `DynamicsRow`: `gr_end` (nil: no carrier at the burst's end), `gr_settled`
  (nil: no burst at the level settled, or no carrier at this one's end), `settled`, `attack_tau`, `attack_2db`, `settle_0_5db`,
  `overshoot` ({`level`, `at`, `reference`} \| nil), `release_tau`, `recovery_2db`,
  `recovery_0_5db`, `harmonics` ({`attack`, `settled`, `release`, `rest`}, each {`h`: four
  levels, `thd`}), `thump_start`, `thump_end` ({`peak`, `rms`}), `drift` (nil: no carrier at the rest's end). A time is a
  `DynamicsTime` (tagged by `type`): `seconds` {`value`}, `within_period`, `cant_tell`,
  `no_gain_reduction`; a level a `DynamicsLevel`: `db` {`value`}, `below_floor`,
  `cant_tell`. Smoothing, averages and math traces refuse a dynamics trace.
- `dynamics.table`'s `judged` is worked out from the rows when it is asked for and stored
  nowhere: per input (as `inputs`) a `DynamicsJudged` {`steps`, `levels`, `reduction`}.
  `steps`: per step {`baseline`, `flagged`}; `baseline` is where the step's rest left the
  processor (`DynamicsBaseline`, tagged by `type`: `steady`, `moved` {`drift`}: further off
  than its release leaves it, `not_recovered`, `cant_tell`), `flagged` true where it moved or
  that of the step before did, so the step compares with no other run's. `levels`: every level
  played, once each, the quietest first, {`level`, `says`: `no_signal` \| `cant_tell` \|
  `no_gain_reduction` \| `gain_reduction`}. `reduction` (`DynamicsReduction`, tagged by
  `type`): `none` (no level reduces gain), `ringing` {`above`: Db over the baseline at a rest's
  end, 1 dB or more: the path may still ring, so no gain reduction is claimed at any level}, or
  `reached` {`gr`, `level`, `settled`}: the largest settled gain reduction and its level, or
  the largest at a burst's end where none settled (`settled` false).

#### Level-steps runs (`level_steps.run`)

`level_steps.run {lease_token, meas, name}` plays the level-steps measurement `meas`: a sine
at each frequency (outer) stepped through each level (inner, in the order listed), each step
read for `dwell`. Every level is checked against the max level and the output limit (a sine's
peak, level + 3 dB re its RMS) before anything plays: a list with one refused level is
refused whole. The analysis is an `fft`-point Hann FFT, the largest power of two in
4096…65536 that fits four times in the dwell; each frequency is played on the nearest bin of
it (`played`). A level change within a frequency is the output's level ramp (20 ms); a new
frequency is a new sine (fade out, fade in). Each step is read from the sample at which the
change has reached the inputs (the stream's stated round trip, plus the link offset for
another rig's input, plus the ramp) for `dwell`, with an analysis of its own averaging every
frame of the dwell: no audio of the step before is in it. THD is the harmonics plate's sum
(2nd…10th) on that average, THD+N the plate's sine fit, both over `band`. `name` nil names
the trace `Run <number>`.

- Refused (`refused`) as a dynamics run is (one run at a time, `not_armed`, a loopback
  detection, no open stream, `reference_not_played`, `output_owned`), and a level above the
  max level or the output limit. `invalid`: not a level-steps measurement, inputs not captured,
  outputs not in the stream, a frequency at or above 0.45 × the stream's rate.
- While it plays its generator is `firing`, `run` at the highest level (the measurement's
  first frequency as `carrier`). A stop of its generator (or of all), the end of the lease
  that ran it and a closed stream end it with the ordinary fade-out.
- Progress and outcome are the `level_steps` entity (§4.1), `LevelStepsRun`: `id`, `meas`,
  `owner`, `name`, `reference_input`, `measurement_inputs`, `outputs`, `played` ([Hz]),
  `levels`, `dwell`, `started_at`, `clocks_lost` (as `SweepRun`'s), `status` (`LevelStepsStatus`, tagged by `type`):
  `playing` {`step` (0-based, the step playing), `steps`} → `done` {`trace`} or `failed`
  {`reason`, `msg`, `trace` (the steps finished before it ended, stored as an incomplete
  trace; nil when none was)}. `LevelStepsFailure`: `stopped`, `lease_expired`,
  `stream_closed`, `dropout` (audio lost while a step was read), `no_reference` (the
  reference carries no sine at a step), `no_stimulus` (every step played and no measured input
  carried the sine at any: not measured, `trace` nil).
- The trace: `kind: level_steps`, owned by the measurement (source `level_steps` {`meas`,
  `meas_name`, `run`, `number`, `epoch`}), `cal` `uncalibrated`, on a one-column grid at the
  first frequency whose column is a gap. `trace.get`: `level_steps` (`LevelStepsData`):
  `info` (`LevelStepsInfo`: `sample_rate_hz`, `fft`, `band` (`FreqRange`), `dwell`,
  `reference_input`, `planned` (steps the run was to play), `steps`: [`LevelStep` {`freq`
  (played), `level`}], the steps finished, fewer than `planned` when the run ended early),
  `inputs`: [`LevelStepsInput` {`input`, `name` (at the run: `pupu in 5` for another rig's),
  `kind` (`SweepInputKind`), `remote` (another rig's input: its clock is not the output's,
  so the sine is not held on a bin of its analysis), `rows`: one `LevelStepRow` per step}].
  `LevelStepRow`: `reference`, `measured` (the fundamentals, dBFS with 0 dBFS a full-scale
  sine; −400 for none), `gain` (`measured − reference`), `thd`, `thd_n` (`StepLevel`, tagged
  by `type`: `db` {`value`}, `below_floor` {`bound`}, `cant_tell`), `clipped` (a sample of
  the input within 0.01 dB of full scale). Smoothing, averages and math traces refuse a
  level-steps trace.

#### Sessions (`file.*`)

Design: `docs/design/sessions.md`. The **working state** is the measurements and traces the
daemon holds (autosaved, §7.3); a **session** is a saved copy of it — a directory in the
daemon's session directory, a directory on the daemon host, or a session archive on a
client's machine (`.ac2session`: the directory as a gzip-compressed tar, §7.2).

`SessionRef` (tagged by `type`): `name` {`name`} — a directory in the daemon's session
directory (letters, digits, space, `-`, `_`, `.`; not starting with `.`) — `path`
{`path`} — an absolute directory on the daemon host, accepted from local transports only
(`refused` to a network client) — or `upload` {`transfer`} — a complete upload of this
client's (`file.load`, `file.salvage` only; used up by the command). `SessionFile`:
`name`, `path`, `saved_at`, `measurements`, `traces`.

The `working` entity (`WorkingSession`): `origin` (`SessionOrigin` | nil = untitled:
`name` {name}, `path` {path}, `client` {path} — an archive on a client's machine, by the
last component of the path that client named it: the daemon never keeps a client's
folders), `dirty` (the saved content differs from the origin's last save or open:
measurement configurations, delays — not a tracking delay's applied value —,
trace metadata; not running/stopped or SPL logs;
untitled: holds anything), `saved_at` (when the origin's content was saved), `recover`
(`Recoverable` | nil: `replaced_at`, `origin`, `measurements`, `traces` of the state the
last `file.new` / `file.load` replaced while it was dirty). It survives a daemon restart
with the autosave (§7.3).

- `file.save` writes the session measurements' configurations (applied delay, tracking,
  running; never a rig measurement's) and every trace with metadata, edits, slots and columns (format §7.2). Never
  generator state; calibrations belong to the calibration store. An existing session other
  than the working state's origin: `conflict` with `detail: {type: session_exists, name,
  saved_at}` unless `overwrite`. Afterwards `working.origin` is that session, clean.
- `file.load` with the working state dirty and `discard` false: `conflict` with `detail:
  {type: unsaved_changes, origin}`, nothing changed. Otherwise it checks the whole session
  first (a refusal changes nothing), keeps a dirty working state for `file.recover`, then
  stops and disarms every generator, clears every claim and ends every lease, deletes
  every session measurement and every trace (rig measurements stay), starts a new stream epoch newer than every epoch recorded
  in the loaded traces (an open stream reopens without generator routes), and recreates
  the measurements (same ids, restarted when they were running) and traces (same ids).
  `working.origin` becomes the session (`client` {file name} for an upload), clean. Errors:
  `not_found`; `invalid` (not a session, bad name, damaged files or archive); `unsupported`
  with `detail: {type: session_version, found, supported}` for another format version.
- `file.new`: guarded as `file.load`; deletes every session measurement and every trace
  (generator disarmed, the audio I/O stays open, rig measurements stay); untitled.
- `file.recover`: swaps the working state with `working.recover` (which then holds the
  state it replaced, so a second recover undoes the first); `not_found` without one.
- `file.salvage`: imports each `traces/*.csv` of the session — any format version — into
  the working state as `trace.import` of an ac2 CSV would (role from the file; a math
  trace's trace becomes an imported trace), file by file; and each `spl/*.csv` SPL log of
  the version this build reads (§7.4), with its band log (`<name>.bands.csv`) and mark beside
  it, as a stopped SPL meter of session scope named `<name> (salvaged)` (the log header's
  `name`), default configuration on the logged input, holding the log as its current log
  (the header holds no window configuration: limits are set again to judge). A log of
  another version is refused and stays on disk as plain CSV. Reply `salvage` {`version`:
  the manifest's version | nil, `imported`: [TraceMeta], `spl_logs`: [MeasId] (the meters
  made), `refused`: [{file, reason}]}.
- `file.list`: the sessions in the session directory, by name.
- `file.delete` / `file.rename`: a saved session by name only, `name` and `to` one plain
  component (letters, digits, ` `, `-`, `_`, `.`; not starting with `.`, not ending in `.`
  or a space, not a Windows device name such as `CON` or `nul.txt`, on every OS), else
  `invalid`; `not_found` when there is none; `invalid` for a folder that is not a session
  or is a link. `file.delete` of the session `working.origin` names is `refused` (save it
  under another name or start a new one first). `file.rename` never replaces: a name in use
  is `conflict` (`session_exists` when it is a session); renaming the session
  `working.origin` names moves the origin with it. Each is whole or not done after a power
  cut: a delete moves the folder into the staging directory in one step (cleared at
  start), a rename is one rename. Audited (`ac2d.audit`).
- Disk and archive work (`file.save`, `file.load`, `file.new`, `file.recover`,
  `file.salvage`, `file.import`, `file.download_begin`, `file.delete`, `file.rename`,
  `file.list`) runs beside the other commands: lease refreshes,
  `gen.stop` and other clients are answered while it waits on the disk, and its reply
  follows when it is done. One such operation at a time: while one is under way, another
  `file.save` / `file.load` / `file.new` / `file.recover` / `file.salvage` / `file.import` /
  `file.download_begin` / `file.delete` / `file.rename` is `refused` (nothing changed; ask again once it is answered),
  except that an operator's command cuts a viewer's `file.download_begin` under way: the
  viewer is `refused` (ask again), its pack stops, and the operator's command runs. The
  refusal names what the daemon is doing, for which client (a network client by its
  authorized name) and for how long. `file.list` is never
  refused for it: one reading of the directory at a time, and a `file.list` sent while one
  reads is answered from it. A save writes the content as it was when it began
  (edits made meanwhile stay unsaved). A load, new or recover whose working state changed
  (content or saved standing) while it read is refused with `conflict`, nothing changed.
  A salvage imports onto the working state as it is when its read is done.
- Archives and trace files travel in chunks of at most `chunk_bytes` (1 MiB), spooled to
  files in the staging directory `<sessions>/.incoming/` (`up-<transfer>.part`,
  `down-<transfer>.part`): no transfer but a snapshot transfer is held in memory. Upload:
  `file.upload_begin` (at most 1 GiB, else `invalid`; `refused` when the session
  directory's disk has less free than `bytes` plus 1 GiB beside the uploads under way)
  → `transfer` {`transfer`, `file_name`, `bytes`, `sha256`, `chunk_bytes`};
  `file.upload_chunk` in order (`offset` = bytes so far, else `invalid`); a chunk sent again
  whose `offset + len` is the bytes so far and whose bytes are the ones received there is
  `ack` and changes nothing (a retry past the dedup window), a different one `invalid`.
  After the last byte the SHA-256 is checked (`invalid` on a mismatch, the upload dropped).
  A chunk the disk cannot take with 64 MiB left is `refused` and drops the upload.
  `file.upload_abort` ends an upload (`invalid` for a download, `refused` while a file
  operation reads it). Then `file.load` / `file.salvage` with `{type: upload}` or
  `file.import` (stores it as a named session; `session_exists` unless `overwrite`;
  `conflict` when the name holds a folder that is not a session, `overwrite` or not), or
  `trace.import` (reads it as a trace file of at most 512 MiB, else `invalid`, named after the last component of the upload's
  `file` when the file names no trace; the upload is used up whether the import succeeds or
  not, except a refusal with `import` problem `pick_channel` or `bad_options`: the client
  sends `trace.import` again on the same `transfer` with other options, or
  `file.upload_abort` when it gives up). Download: `file.download_begin`
  packs (`file_name` `<name>.ac2session`; `refused` when the disk has less free than the
  session's size plus 64 MiB; an archive over 1 GiB packed is `invalid`, as an upload is),
  `file.download_chunk` reads, and
  `file.download_end` drops it; with `saved_as` after a working-state download, the
  working state's origin becomes `client` {the last component of `saved_as`}, clean if it
  has not changed since the download began. `trace.export` offers its file as such a
  download (no `saved_as`).
  Unpacking accepts regular files at `session.json`,
  `session.prev.json`, `traces/<file>`, `spl/<file>` only, at most 4 GiB and 20 000
  entries, and stops (`refused`) before an entry that would leave the disk less than
  1 GiB. At most 2 transfers per client (a network key, however many connections it
  has, or a local connection), 1 for a viewer and 4 for all viewers, and 8 per daemon
  (snapshot transfers, §4.2, apart), else `refused` with the count. One idle for 2 min,
  or 1 h after it began however busy (1 GiB fits at about 2.4 Mbit/s), is dropped with
  its spool file (`not_found` after); the daemon sees no connection end, so this is what
  frees a vanished client's transfers. A transfer belongs to the client that began it.
  The staging directory is cleared at start.
- To a network client every host path in a reply or event is its last component: a
  session's origin, `file.list`'s `path`, a recording's or replay's `path`, a damaged
  file's `path` and `set_aside_as`, a calibration store error's `path`. The local pair reads
  them whole.
- The daemon also keeps an autosave of the same content (§7.3); its status is the
  `autosave` entity.

#### Raw capture files (`rec.*`, `stream.replay`)

Design: `docs/design/raw-capture.md`; file format §7.5. A daemon has a recording directory
(`ac2d`: `recordings` in the data directory, `--recordings <dir>`); one without (`ac2d --ephemeral`,
or an in-process test daemon not given one) answers `rec.start` `unsupported`, `rec.list` with
nothing and `stream.replay` by name `not_found`.

`RecordRequest`: `inputs` ([u16] stream channels, each captured by the open stream, in
file channel order; a remote input is recorded from the joined feed, its gaps marked), `name` (string \| nil: a file stem like a session name; nil =
`rec-<UTC date>T<hh-mm-ss>`, made unique), `max_duration` (Seconds, 0 < d ≤ 86 400),
`max_bytes` (u64 \| nil, at least one second of audio).

- `rec.start` refuses (`refused`) without an open stream, while another recording runs,
  or when a recording of that name exists (never overwritten); `invalid` for an empty,
  repeated or uncaptured input, a bound out of range, a bad name. The file and sidecar are
  created before the reply; the first captured block after the reply is the file's first
  frame.
- The recording ends with `rec.stop` (everything captured until the request is kept), at
  its bounds, on a write failure (disk full), when the stream closes or reopens (device
  or configuration change, `stream.open`, `stream.replay`, `file.load`; the reply of the
  command that did it carries `recording_ended`, §3.1) and at daemon shutdown; the file and sidecar are always finalised and say why. A daemon that dies while
  recording leaves a sidecar without an end; the next one to start with that directory
  finishes it (`interrupted`) once its audio file has not been written for 30 s, and
  mirrors it as the `recording` entity.
- `rec.stop` without a recording is `refused`.
- Progress and outcome are the `recording` entity (§4.1), `RecordingRun`: `name`, `path`
  (the audio file on the daemon host), `inputs`, `sample_rate_hz`, `stream_epoch`,
  `start_sample` (stream sample of the file's first frame), `started_at`, `started_by`,
  `frames`, `bytes` (file size), `discontinuities`, `remote_gaps` (`RemoteGaps` {`spans`,
  `frames`}: the remote inputs' marked gaps, frames summed over channels), `max_duration`,
  `max_bytes`, `status` (tagged by `type`: `recording` \| `ended` {`reason`:
  `RecordingEnd`}). `frames`, `bytes`, `discontinuities` and `remote_gaps` are updated about once a second while recording. `RecordingEnd`
  (tagged by `type`): `stopped`, `duration_limit`, `size_limit`, `write_failed` {`msg`},
  `stream_closed`, `stream_reopened`, `audio_stopped` (the stream's audio stopped, §4.1.1;
  the file ends at the last audio received), `daemon_shutdown`, `interrupted`.
- `rec.list` → [`RecordingFile`]: `name`, `path`, `sample_rate_hz`, `inputs`, `frames`,
  `started_at`, `discontinuities`, `remote_gaps`, `end` (`RecordingEnd` \| nil while being
  written),
  oldest first.
- `rec.delete`: removes a recording's audio and sidecar; `refused` while it is being
  recorded or replayed (close the audio I/O first), `not_found` when there is none,
  `invalid` when either file is not a regular file (a link is never followed). The sidecar
  is set aside as a hidden `.<name>.ac2rec.json.deleting` first, so the recording leaves
  `rec.list` in one step; a delete cut short is finished at the next start. Audited.
- Every committed change of a measurement, the generator, the input setup or a calibration
  while recording goes into the sidecar's timeline at the newest captured sample. Every
  block that does not follow the previous one (xrun, device gap, capture overflow,
  configuration change, or the recorder falling behind the fan-out by more than 10 s of
  audio) goes into its discontinuity list with the samples lost; the file holds only
  captured frames, never filler.

`RecordingRef` (tagged by `type`): `name` {`name`} in the recording directory, or `path`
{`path`}: the absolute path of the `.wav` or `.ac2rec.json` file, local transports only
(`refused` to a network client). `stream.replay` closes any stream and opens a new epoch on a
`replay` backend: the recorded device's id (so its calibrations apply), the recorded inputs
under their device numbers (an input not recorded cannot be captured), the recorded rate
and period, no outputs (the generator cannot be armed). Running measurements restart on it
as on any reopen; one whose input was not recorded stays stopped. Sample 0 is the file's
first frame; at each recorded discontinuity the sample index jumps by the samples lost and
the block carries the recorded flags (a configuration change replays as a plain
discontinuity), so analyses reset where they reset live. `pace`: `realtime` (one second
per second) or `fast` (as fast as every running measurement takes the audio; nothing is
dropped). The replay starts once the measurements are attached and stops after the last
frame; the stream stays open. `ReplayInfo`: `name`, `path`, `frames`, `end_sample` (one
past the last sample index), `pace`, `recorded_start_sample`, `recorded_at`. Errors:
`not_found` (no such recording), `refused` (still being recorded), `invalid` (a sidecar or
audio file this build does not read, or that disagree).
#### Calibration (`cal.*`, `stream.inputs`)

Design: `docs/design/q7-calibration.md`. Two stores: **sensitivity calibrations**, keyed by
the open stream's capture device, the input channel and the mic name (`CalKey`), so
`cal.spl` needs an open stream; and the **mic library**: named curves per mic (`Mic`
{`name`, `curves: [MicCurveRef]`}), which follow the mic name across inputs and devices.
Each input chooses which of its mic's curves applies (`InputSetup.curve`).

- `cal.spl` reads the input's broadband RMS (uncorrected, τ = 1 s) and stores `CalEntry`
  {`key`, `spl: SplCal` {`sensitivity`: Db (dB SPL of 0 dBFS), `method: CalMethod`, `freq`:
  Hz (the tone read), `measured`: Dbfs, `calibrated_at`}} with `method` `acoustic`
  {`calibrator_level`: DbSpl}. It is `refused` below −80 dBFS, when the input clipped in
  the last 2 s, and while the level is not steady (0.2 s and 1 s readings have not stayed
  within 0.05 dB of each other through the last second of audio). It is `refused` too when, in
  that second, the tone within 3 % of the stated frequency stands less than 20 dB over
  everything else up to half the sample rate but its harmonics 2–10, an offset included: the
  message gives the figure, or the frequency of another tone heard instead, or says that no
  tone stands out. `cal.spl_electrical` (at its `freq`) and `cal.line` (the strongest tone)
  are refused by the same rule. It sets the input's mic name to `mic` (the name is typed once, at
  calibration time). It replaces any calibration of the key, electrical ones included.
- `cal.spl_electrical` reads the level `L` the same way while the operator measures
  `volts` (RMS) at the input, and stores `sensitivity = 20·lg(V_FS / (S · 20 µPa))` with
  `V_FS = volts / 10^(L/20)` (volts at 0 dBFS) and `S` = `mic_sensitivity` (mV/Pa), or, when
  nil, the one value the `stated_sensitivity` of `mic`'s curves states (`invalid` when they
  state none or disagree). With `loading` {`mic_impedance`: Ohms, `input_impedance`: Ohms}
  `S` is the open-circuit sensitivity divided down by the preamp's input,
  `S · Z_in / (Z_in + Z_out)` (`invalid` unless both are finite and above 0); nil: unloaded.
  `method` is `electrical` {`connection`: `in_line` (pins 2–3 with
  the mic connected and powered) | `injected` (a generator in place of the mic), `volts`,
  `full_scale`: Volts (V_FS), `mic_sensitivity`: MvPerPa, `mic_sensitivity_from:
  SensitivitySource` (tagged by `type`: `typed` | `data_sheet` {`label`, `file_name`}),
  `loading`: MicLoading | nil (as given; `mic_sensitivity` stays the open-circuit value and
  `sensitivity` counts the loading), `uncertainty`: Db (± dB; 1 when nil; 0.05–6 accepted)}. `refused` like `cal.spl`,
  and above −3 dBFS or below −70 dBFS (a poor reading); `invalid` for `volts` outside
  0.1 mV–100 V, a mic sensitivity outside 0.1–1000 mV/Pa, or a `freq` outside 20 Hz–20 kHz (any `freq`
  in that range is accepted; the mic curve is normalised at 1 kHz, where data sheets
  state the sensitivity). An existing `acoustic` calibration of the key is `refused`
  unless `replace_acoustic`.
- `cal.curve_import` parses a magnitude file (frequency, gain dB, further columns ignored;
  text lines skipped; whitespace / comma or semicolon + decimal-comma separated) and stores
  it as `mic`'s curve `label` — by default the incidence angle the file's header or name
  states (`90-degree-curve`, `_90Grad`, `0deg` → `90°`, `0°`), else the file stem; a curve
  of that label is replaced. `MicCurveRef` = {`label`, `file_name`, `content_hash` (FNV-1a
  64 hex), `points`, `f_lo`, `f_hi`, `imported_at`, `stated_sensitivity`: f64 mV/Pa | nil
  (as the header states it; used only as `cal.spl_electrical`'s default sensitivity)}; the points stay in the
  daemon. With `input`, that input's mic name becomes `mic`, and the curve becomes its
  active one when it is the mic's only curve. A refused file is `invalid` with `detail:
  {type: mic_curve_file, line: u32 | nil, reason}`, `reason` one of `too_few_points`,
  `too_many_points`, `bad_number`, `missing_gain`, `non_positive_frequency`, `non_finite`,
  `gain_out_of_range` (|gain| > 40 dB), `not_ascending`. Labels are 1–32 characters, not
  `off` / `none`.
- `cal.curve_rename` relabels a curve (`invalid` when the mic has the new label already);
  inputs that chose it follow. `cal.curve_delete` removes it (a mic left without curves is
  deleted, event `mic` `deleted`); inputs that chose it keep the label and show it as not
  stored. `not_found` for an unknown mic or label. Neither needs an open stream.
- `cal.line` (`docs/design/programme-meter.md` §1.1) calibrates a `line` input: the
  operator measured `volts` (RMS) of a steady tone at the input; the daemon measures the
  tone's level `L` as `cal.spl_electrical` does (`refused` below −80 dBFS, when the input
  clipped in the last 2 s, while the level is not steady, when the strongest tone stands less
  than 20 dB over everything else, and when `L` is outside
  −70 … −3 dBFS) and stores `LineCalEntry` {`key: LineCalKey` {device, channel},
  `line: LineCal` {`v_fs`: Volts (`volts / 10^(L/20)`, the volts at 0 dBFS), `volts`,
  `measured`: Dbfs (`L`), `calibrated_at`}} under the open stream's input device,
  replacing the input's earlier one. dBu of 0 dBFS is `20·lg(v_fs / 0.7746 V)`; `invalid`
  when it falls outside −40 … +50 dBu (a unit slip) or when the input is a `mic` or
  `digital` one (named by channel). Stored outside +4 … +30 dBu, where usual line
  interfaces lie, the reply carries `line_level_unusual` {`full_scale`: Dbu}.
- `cal.delete` removes the sensitivity (`spl`) or line (`line`) calibration `key` (any
  device; no open stream needed); `not_found` when there is none. The input setup is not
  changed.
- `InputSetup` = {`channel`, `kind: InputKind`, `pair`: `left` | `right` | nil}; `InputKind`
  is tagged by `type`: `mic` {`mic`: string | nil, `curve: CurveChoice`} | `line` |
  `digital` (`docs/design/programme-meter.md` §1: the kind is declared, never inferred, and
  fixes the dB reference; an input with no row is an unnamed `mic`). `CurveChoice` is
  tagged by `type`: `not_chosen` | `off` | `curve` {`label`}. `Pair` = {`left`, `right`,
  `name`: string | nil} (channels). `stream.inputs` upserts its rows and replaces the pair
  list (last write wins: it carries no `base`); the daemon sets every row's `pair` side from the list. It refuses (`invalid`, naming
  the inputs by channel) a mic row whose chosen label is not stored for its mic (unless the
  row is unchanged), a pair of an input with itself, of two kinds, of an input
  in two pairs, or of an input the open stream does not capture. The daemon chooses a
  mic's only curve on a row where none is chosen (on every change of the setup or the
  library); with several, the row stays `not_chosen` and no curve applies until the
  operator chooses. A new mic name on a row starts `not_chosen`. Mic and pair names are 1–64
  characters. `cal.spl`, `cal.spl_electrical` and `cal.curve_import` with `channel` need a
  `mic` input; an SPL meter (`meas.create` / `meas.start` of a `spl` measurement) needs one
  too and is `invalid` otherwise (*input 3 is a line input; an SPL meter needs a
  microphone*). Transfer, spectrum, RTA and sweeps take any kind.
- When the daemon's calibration store file cannot be read it is never written: `cal.spl`,
  `cal.spl_electrical`, `cal.line`,
  `cal.curve_*`, `cal.delete`, `cal.list` and `stream.inputs` are `refused` with `detail:
  {type: cal_store, path, reason}`.

Which calibration a measurement uses (shown as `CalStatus` in `spl`, `rta` and `spec`
frames): the entry of device + input + the input's mic → `verified`; else `uncalibrated`
(dBFS). A calibration of another mic on the input, or of the same mic on another input or
device, is not used: the reading stays dBFS and dB SPL limits are not judged. A `line` input
uses its line calibration on the same device + input → `line` {`calibrated_at`, `dbu_fs`:
Dbu}, else `uncalibrated`; a `digital` input is always `uncalibrated`. `CalStatus` is
tagged by `type`: `uncalibrated` | `verified` {`calibrated_at`, `basis`} | `line` {`calibrated_at`, `dbu_fs`}; the
age is `capture_wall_ns − calibrated_at`. `basis: CalBasis` (tagged by `type`) says what the calibration rests on:
`acoustic` {`calibrator_level`} | `electrical` {`connection`, `mic_sensitivity`,
`data_sheet`: bool, `loading`: MicLoading | nil, `uncertainty`}. The mic curve is the input's chosen curve of its mic —
only that one; none when not chosen, off, or not stored — normalised to 0 dB at the
calibration's frequency in use (the calibrator's; 1 kHz for an electrical calibration and
uncalibrated). The rules are
the pure functions of `ac2_proto::cal`, which clients use to word what is in use.

#### Resolution and unresolved ranges

`SweepConfig.resolution` (`Resolution`: `twelfth` \| `twenty_fourth` \| `forty_eighth` \|
`ninety_sixth`, 12 … 96 points per octave; front ends default to `forty_eighth`) and
`TransferConfig.resolution` (`TransferResolution`, tagged by `type`: `grid` {`grid`:
`Resolution`} \| `bins`, the analysis's own bins over the `ninety_sixth` grid; default
`{type: grid, grid: forty_eighth}`) set the stored column grid (`bins`: the `ninety_sixth`
one, which a `bins` transfer measures, captures and compares on): a transfer function's is fifteen
octaves, 7.8 Hz … 256 kHz (`{type: log, ppo, k_min: −7·ppo, k_max: 8·ppo − 1}`), the same at
every sample rate (columns above the band a stream's rate measures are invalid), a sweep's covers its
`start … end`. It is not smoothing (a display edit over these columns). `meas.update` with a
new transfer resolution restarts the job (new columns, averages start over); a sweep's
applies to its next run, and stored traces keep their grid.

`Unresolved` {`resolution`, `ranges`: [`FreqRange` {`lo_hz`, `hi_hz`}], ascending, disjoint,
on column edges} lists where one estimate's resolution cell — the bandwidth its analysis
window sets — is wider than one column at that resolution, so the columns there are
interpolation, not detail. Transfer: `TfMeta.unresolved` is [`BinRange` {`lo_hz`, `hi_hz`,
`bin_hz`: Hz}] instead (ascending, disjoint, on column edges; empty: all resolved), each
range with the bin spacing of the coarsest MTW stage serving it, split where another stage
takes over (stages switch over where a bin fills a 1/48-octave column, so at 1/96 the band
just above each crossover is unresolved too; at 96 kHz: below ≈ 135 Hz with 0.98 Hz bins,
≈ 203–406 Hz with 2.9 Hz and ≈ 1.62–3.25 kHz with 23 Hz; with `lf_window: long` the lowest
range ends two octaves lower, with 0.24 Hz bins). There a column holds at most one bin of the
serving stage and many hold none (`THINNED`); in a crossover's blend the deeper stage's bins
fill some of those columns, so the column spacing is not the bin width. A math trace whose
included operands are all live transfers states their ranges, each piece at the coarsest
width among the operands covering it; nil when it includes a stored trace (which keeps no
ranges) or nothing. Sweep
(`SweepData.unresolved`: `SweepUnresolved` {`response`, `harmonics`} \| nil): the response's
cell is 1/(its linear window), set by `gate`; a distortion point's is, on the fundamental's
axis, 1/(k · its harmonic window) for every order k it reports, with `lf_harmonics: fine`
each order's own window where it serves.

#### Spectrum resolution (`SpecResolution`)

`SpectrumConfig.resolution: SpecResolution` (tagged by `type`):

- `fixed` {`fft_len`: a power of two in 64 … 65 536}: one FFT; frames on a `log_bins` grid
  (§6), every column the same bin width `fs / fft_len` and the same window length.
- `multi` {`grid`: `Resolution`}: a multi-resolution spectrum. Six full-rate FFTs of halving
  length, the longest the smallest power of two whose bin is at most 96 000 / 65 536 Hz
  (65 536 points at 88.2/96 kHz, 32 768 at 44.1/48 kHz, 131 072 at 176.4/192 kHz), each
  with its own hop (the daemon's display hop rule: the largest power of two ≤ fs/30,
  clamped to n/8 … n/2) and its own `averaging` (an `fifo` of N frames is N frames of
  every band, so the longest band averages over N times its hop; at most 128 frames,
  `invalid` beyond). Frames are on a `log` grid at `grid`'s points per octave from
  `1000 · 2^−7` Hz (7.8 Hz) to below Nyquist (`k_min = −7·ppo`, `k_max =
  floor(ppo · log2(fs / 2000) − ½)`). Level is the tone level as for `fixed`: band b serves
  alone up to `A_b = 2κ(48)·fs/N_b` (`κ(p) = 1/(2^(1/2p) − 2^(−1/2p))`, so its bin fills
  at most half a 1/48-octave column there), and between `A_b` and `A_{b+1} = 2A_b` the two
  bands' column powers are blended, `(1−w)·P_b + w·P_{b+1}` with `w = f/A_b − 1`. A sine
  reads its level everywhere; broadband noise reads in a bandwidth `ENBW · f / (2κ)` (about
  1/64 octave for Hann) between the first and last anchor, with no step at an anchor, and
  in the band's fixed bin below `A_0` and above `A_5`. A column has no value (NaN) until
  every band behind it has a frame. The design note is `docs/design/multires-spectrum.md`.

A `multi` frame carries `SpecMeta.bands` (`SpecBands` \| nil; nil for `fixed` and math):
`bands` ([`SpecBand`], longest window first) and `unresolved` (`Unresolved`: the columns
whose coarsest contributing bin is wider than a column, at 1/48 only below ≈ 101 Hz at
96 kHz). `SpecBand` {`window`: Seconds (its FFT length / fs), `hop`: Seconds (how often its
columns change), `sole`: Hz (its anchor `A_b`, where it alone serves; the longest band
also alone below it, the shortest above it), `age`: Seconds \| nil (its
newest frame's end before this frame's audio end; nil before its first frame)}. Ages are
exact: every band's frame ends on a multiple of the shortest hop, and a column whose bands
made no new frame since the previous `spec` frame repeats its previous value.

#### When a column's audio was (`SpecMeta.centres`, `RtaMeta.centre`)

A frame's `audio_sample` is the end of its audio; a column shows a whole window of it, and a
sound shows most in the column whose window is centred on it. Every live `spec` and `rta`
frame says how far back that middle is, which is where a spectrograph places the column.

`centres` of `AudioCentre` {`at`: Hz, `age`: Seconds before the audio end, `hop`: Seconds
between the spectra, the stretch around its middle each stands for}: one entry for
one FFT (`at` 0), one per band with a spectrum for `multi` (`at` its `sole`), ascending;
between two entries both are linear in frequency, as the bands' blend is, outside them the
nearest one's. `age` = half the window + `(k − 1) / 2` hops for a FIFO holding `k` spectra +
the time since the newest spectrum's end. An `exponential` average has no middle (it follows a
sound at once, then decays): it counts as its newest spectrum. `RtaCentre` {`age`: Seconds,
`cycles`: f64, `hop`: Seconds, the newest interval's length}: a band centred at `f` is `age + cycles / f` back, half the averaged intervals
and the band filter's delay. On a `multi` tone-level frame the column of a tone drawn at the
level of `harmonics`' `reading` (the fundamental and each resolved harmonic, not a `louder`
one) is as old as the first entry instead: the reading is made from the longest window. A math trace has the mean of its live operands' values; `centres`
is empty and `centre` nil when it has none.

#### Harmonics of the generator's sine (`SpecMeta.harmonics`)

A spectrum reads one firing generator's `sine` (a `GenState` firing whose `spec.signal` is
a sine, or a dynamics run's carrier; not a sweep, not noise): its own measurement's
generator when that fires (its noise or sweep: none); else the generator playing on the
loopback's output when that fires (its noise: none); else the only sine firing on the rig.
With several sines firing and none of the first two, it reads none and every live frame
carries `SpecMeta.no_tone` = `several_tones` (otherwise nil). While it reads a sine,
every live `spec` frame of a spectrum measurement carries `SpecMeta.harmonics`
(`SpecHarmonics`); otherwise, for a math trace, in a captured frame and before the FFT
that is read has a spectrum it is nil. `SpecHarmonics` {`f0`: Hz
(the generator's frequency as played: its `GenState.played`), `on_bin`: bool (`f0` is a bin centre of the FFT read, so the
window leaks nothing), `band`: `FreqRange` (the band THD and THD+N are read in: 20 Hz to
the lower of 20 kHz and fs/2), `reading`: `HarmonicReading`, `thd_n`: `ThdnReading`,
`lobe_kept`: bool (a main lobe of the sine or of a resolved harmonic is kept out of the
frame's smoothing; not for a sine so low for its FFT that its lobe would reach below DC,
which is smoothed with the floor), `louder`: [`LouderBin` {`order`: u8, `at`: `FreqRange`}]
(on a tone-level frame, the tones whose display column measured more than 1 dB above them,
`at` its highest bin, or the column of a `multi` spectrum: that column carries its measured,
unsmoothed level, not the tone's; in a `multi` spectrum the higher of the blended column and
the highest bin of its longest window there)}. The two readings stand on their own: either can be unreadable while the other reads.

The harmonics are taken from the averaged power spectrum at full resolution, before display
smoothing and whatever `level` is: every bin of a `fixed` spectrum's FFT; for `multi` the
bins of its longest window (the ladder's first band, 32 768 points at 48 kHz, 65 536 at
96 kHz). A tone's power is the sum over its window's main lobe, corrected for the part of
the window's energy outside it, so a sine between bins reads its level without scalloping.
A mic curve is applied per bin before reading, as the frame's `level` has it.

`HarmonicReading` is tagged by `type`:

- `read` {`fundamental`: f64, the sine's level in the frame's `scale` (dBFS or dB SPL), what
  the spectrum shows for a tone at `f0` in tone-level mode; `harmonics`: [`HarmonicLevel`],
  orders 2, 3, … up to 10 or the last whose lobe lies below fs/2, in `band` or not; `thd`:
  Db \| nil, the power of the resolved harmonics in `band` re the fundamental, nil unless
  all the harmonics there together stand 6 dB above their floors and `thd` is at least
  −144.4 dB, what a 24-bit sample resolves (the rule of level steps); `thd_bound`: Db \| nil,
  an upper limit of the distortion in `band`: every harmonic listed there at the larger of
  its level and its floor, without `thd` at least −144.4 dB, nil when none lies in `band`}. `HarmonicLevel` {`order`: u8, `level`: Db re the fundamental (dBc), `floor`: Db
  re the fundamental, what the harmonic's lobe would hold from the noise or the
  fundamental's skirt around it, `resolved`: bool, `level` stands 6 dB above `floor`,
  `below`: Db \| nil, the bound under which the harmonic lies when no level of it can be
  told: the larger of `level` and `floor` when not `resolved`, at least −144.4 dB; nil: it
  reads its `level`}. A
  harmonic that is not resolved has `level` = `floor`: it is below that, by how much is not
  known. No ratio is NaN or infinite: a power of exactly zero is sent as −400 dB.
- `settling` {}: the averaged spectrum still holds frames from before the sine last
  changed (since then fewer than N + L samples plus the average's turnover have arrived: L
  the stated round-trip latency, 0.25 s when the backend states none; the turnover is a
  FIFO's frames × hop or three exponential time constants).
- `unreadable` {`reason`: `rectangular_off_bin` (a rectangular window reads a sine only on
  a bin) \| `too_low` (the lobes of DC, the sine and its harmonics leave no bins between
  them at this FFT length) \| `out_of_band` (the sine's lobe reaches fs/2) \|
  `no_fundamental` (the lobe holds no power: digital silence)}.

THD+N is read by fitting the sine (frequency, its rate of change, amplitude, phase, DC) to
the input's own samples, one N-sample block every fourth hop, wherever the sine lies
between bins and whatever clock the input runs on. The fit is subtracted; the residual's
power in `band` (Hann-windowed, a mic curve applied per bin as the frame's `level` has it)
re the fitted sine's, averaged as the spectrum is (FIFO over the same span, or exponential
with the same time constant), is THD+N. `ThdnReading` is tagged by `type`:

- `read` {`ratio`: Db (not below −400), `f_fit`: Hz, the sine's frequency as fitted, in
  the input's clock; `f_fit_sigma`: Hz, its Cramér–Rao spread (one σ) at the residual
  measured; `close_in`: f64 0…1, the share of the residual within ±4 bins of the sine:
  wander or modulation of the sine itself rather than distortion or broadband noise;
  `below`: Db \| nil, −144.4 dB, what a sample resolves, where `ratio` lies under it: THD+N
  is then only known to be below that; nil: it reads its `ratio`}.
- `unreadable` {`reason`: `ThdnUnreadable`, tagged by `type`: `not_steady` {`f_fit`: Hz,
  `why`: `frequency_moving` \| `level_moving` \| `sweeping`} (a sine was fitted but did
  not hold still between fits: its frequency left its prediction, its level its spread, or
  it changes faster than 10 ppm/s, more than any clock drifts; the average starts over) \|
  `off_nominal` {`f_fit`: Hz} (steady, but more than 300 ppm from `f0`, beyond two
  crystals' tolerance) \| `settling` {} (fewer than N + L samples since the sine last
  changed, or no two fits compared yet) \| `no_sine` {} (no sine within 300 ppm or 2 bins
  of `f0` stands 40 dB over the spectrum's median, or it would not fit) \| `too_few_cycles`
  {} (under 8 cycles of `f0` in N samples) \| `out_of_band` {} (`f0` outside `band`, or
  within 2 bins of fs/2)}.

The spectrum's own average still holds what the input was before the sine started or
moved; the harmonics read `settling` until it has turned over. A locked sine (`on_bin`,
§3.2 `GeneratorSettings`) is played on a bin of every spectrum that reads it and the lock
holds (the shortest such FFT); a locked sine no spectrum reads plays as typed.

#### Level over the band (`SpecMeta.noise`)

While no sine fires that the spectrum could read (neither `harmonics` nor `no_tone`), every
live `spec` frame of a spectrum measurement carries `SpecMeta.noise` (`SpecNoise` {`band`: `FreqRange`, `reading`:
`NoiseReading`}); with a sine, for a math trace, and before the FFT that is read has a
spectrum it is nil. `band` is 20 Hz to the lower of 20 kHz and fs/2; when the FFT's bin
width exceeds 20 Hz it starts at the first bin above DC's window lobe instead.
`NoiseReading` is tagged by `type`: `read` {`level`: f64, the band's power, in the frame's `scale`'s tone unit (dBFS or dB
SPL), clamped at −400 for digital silence} or `settling` (the average has not filled since
the measurement started, `reset_average` or the input restarted: FIFO *n* frames,
exponential 5τ, off one frame).

It is read like the harmonics, from the averaged power at full resolution before smoothing
and whatever `level` is (for `multi` the bins of its longest window), mic curve applied:
each bin's power counted by the share of its width inside `band`, the sum divided by the window's equivalent noise bandwidth, so white noise reads
its RMS in the band and a sine its own level with any window.

#### Spectrum level (`SpecLevel`)

`SpectrumConfig.level: SpecLevel` is `tone` or `density`; a change restarts the job (its
averaging starts over). Front ends default it by resolution: `tone` for `fixed`, `density`
for `multi`.

- `tone`: folded bin power `F_k = c_k·|X_k|²` scaled by `2 / S₁²` (`S₁ = Σw`): a sine of
  RMS `a` reads `2a²` (`a²` re ½ FS², the mean square of a full-scale sine: 0 dBFS at full
  scale). Units `dbfs` / `db_spl`.
- `density`: power per hertz of noise bandwidth, keeping the same reference. `fixed`:
  `2·F_k / (fs·S₂)` (`S₂ = Σw²`), i.e. tone power over `ENBW · fs / N`; white noise of
  deviation σ reads `4σ²/fs`. `multi`: each band's mean bin over the column, blended as for
  tone, divided by `B(f) = Σ_b w_b · ENBW · fs / N_b` (continuous through the anchors).
  Units `dbfs_per_hz` / `db_spl_per_hz` (a calibrated input: sensitivity and mic curve
  applied as for tone). A sine reads `level − 10·log10(B)` where a column covers one bin.

Frames carry it (`SpecMeta.level`); a fixed density's display columns are the mean of their
bins (§5.4). Captures carry it in their kind (`TraceKind` `spectrum` {`scale`, `level`}).

#### Averaging depth

`TransferConfig.depth: DepthPolicy` (tagged by `type`): `equal_confidence` (every MTW stage
reaches the same effective-average count) or `fast_lf` {`max_settle_s`: Seconds > 0} (no
decimated stage averages over a longer span; those stages show a higher coherence floor).

#### Longest window

`TransferConfig.lf_window: LfWindow`: `standard` (the deepest MTW stage runs at about 4 kHz,
a window of about 1 s: 1/48 octave is resolved from about 68 Hz) or `long` (a further stage
at about 1 kHz serves the columns below about 68 Hz with a window of about 4 s: 1/48 octave
is resolved from about 17 Hz, and those columns settle four times as slowly). `meas.update`
with a new value restarts the job. Captures record it (`TraceMeta.lf_window`, nil for
other kinds).

### 3.3 Reply bodies

`{type, value}` with `type` one of: `ack` (`{rev}`), `welcome`, `backends`, `preview`,
`loopback_detection`, `stream`,
`lease`, `generator`, `measurement`, `delay`, `delay_finding`, `trace`, `traces`, `trace_data`,
`dynamics_table`, `dynamics_envelope`, `align_overlap`, `calibration`, `line_calibration`, `calibrations`, `mic`, `inputs`, `outputs`, `server`, `source_state`,
`spl_log_page`, `spl_history`, `spl_band_log`, `spl_band_history`,
`snapshot`, `snapshot_transfer`, `events`,
`grid`, `session_file`, `sessions`, `transfer`, `chunk`, `salvage`, `sweep`, `dynamics`, `level_steps`, `recording`,
`recordings`, `plan`, `plans`, `walk`, `sim`.

### 3.4 Errors

`code` is one of `invalid`, `not_found`, `conflict`, `lease_required`,
`refused` (safety: the max level, firing unarmed, …), `resync_required`, `unsupported`,
`internal`, `version_mismatch`, `too_large` (the request, or the reply it would have,
exceeds the 4 MiB ctrl message limit, §3.1).

`detail` (optional, tagged by `type`): `conflict` {rev} (a stale `rig.rev` base),
`stale_meas` {meas, edit_rev} (a stale `meas.update` base: the current `edit_rev`),
`eq_conflict` {set, rev} (a stale `meas.eq` `put` base: the set's current rev),
`resync` {oldest}, `import` {line, problem} (§3.2 traces),
`session_version` {found, supported}, `unsaved_changes` {origin}, `session_exists` {name,
saved_at} (§3.2 sessions), `mic_curve_file` {line, reason} and
`cal_store` {path, reason} (§3.2 calibration), `sim` {reason} (§3.2 room simulation),
`view_only` (with `refused`: the client is a viewer and the command is not one a viewer may
send, §3.5), `restoring` (with `refused`: the daemon is still reading its stored session,
§7.3; it did nothing, send the same command again later), `not_armed` (with `refused`: the generator a fire, settings change or run needs is
not armed), `reference_not_played` {output} (with `refused`: a run whose reference is the
loopback's input does not play on the loopback's `output`, or whose reference is the output
source `OUT_BASE + output` does not play on `output`), `output_owned` {output, owner}
(with `refused`: an arm, stimulus edit or run names an output generator `owner`, a `GenKey`,
holds), `output_source` {output, refusal} (an output opened as a source, input channel
`OUT_BASE + output`, named where it cannot serve; `refusal` (`OutputSourceRefusal`):
`not_an_output` and `loopback` with `invalid` from `stream.open` and `stream.edit`,
`not_an_input` with `refused` from `stream.inputs`, `cal.*`, an SPL meter or a mic curve:
it passes no converter or capsule).

### 3.5 Roles

Every connection has a role, fixed when it connects and carried in `welcome`: a local
client (the local pair: the OS user is the boundary) is an `operator`; a network client has
the role its key is listed with in the authorized-clients file (one line per key: `<name>
<Z85 key> <operator | viewer | rig=<rig id, 16 hex digits>>`; a file whose key lines have
no role is set aside whole and the daemon starts with no client
authorized, a `damaged_files` entry naming the converter). The daemon reads the role from
the list at every request, so a change takes effect on the next one; a change also drops
the key's data connections (§5.8 `rejoin`), so the client says `hello` again and learns it.

- **operator**: every command (`source.state` aside), subject to the lease and to
  `server.network`'s local-only rule.
- **viewer**: what reads the rig without acting on it, and `gen.stop` (anyone who hears
  the output may stop it): `hello`, `state.snapshot`, `state.since`, `grid.get`,
  `stream.status`, `trace.list`, `trace.get`, `trace.export`, `dynamics.table`,
  `dynamics.envelope`, `align.overlap`, `cal.list`, `spl.log_get`, `spl.history_get`, `spl.band_log_get`,
  `spl.band_history_get`, `file.list`, `rec.list`, `plan.list`, `server.info`, `gen.stop`,
  `file.download_chunk`, `file.download_begin` with a nil `session` (the working state),
  `file.download_end` with a nil `saved_as`. Snapshot transfers (§4.2) count against none of
  the transfer limits below. A viewer holds one transfer at a time, a
  download still being packed counted (`refused` for a second `trace.export` or
  `file.download_begin` while one is open), viewers together at most 4 of the 8, and a
  viewer key begins a `file.download_begin` at most once per 5 s (`refused`, with the
  seconds left). An operator's file operation cuts a viewer's download being packed.
  Everything else is `refused` with detail `view_only` before it runs, so it stores and
  changes nothing: no lease (`gen.acquire`, `gen.refresh`), no level, no output, no upload,
  no delete, no `auth.*`. A viewer's data subscriptions are an operator's (`ka`,
  measurement frames, `stream/` meters); `audio/<channel>` and `source/levels` stay a rig's.
- **rig** {`rig_id`}: `hello` and `source.state` only (§3.2 remote inputs).

A demotion or revoke cuts what the key began as an operator: a file operation still running
is answered `refused` when it ends, nothing committed or handed out; a loopback-detection
burst fades out. `gen.stop` with nothing armed, firing or running is an `ack` that changes
nothing (no rev, no `last_action`, no audit line). An authorized-clients file that is not a
regular file of the daemon's user, or that its group or others may write, is not read: no
network client is admitted, and `damaged_files` says why. Refused keys, wrong versions and
undecodable messages are logged once per key and reason; audit lines (who authorized,
revoked, raised a level, stopped the output) go to their own file (user guide, *Logs*).

The classification is one exhaustive match over the commands in `ac2-proto`
(`Command::allowed`), so a new command is placed when it is added.

## 4. State and events

### 4.1 Entities

The mirrored `State` holds: `stream` (`epoch`, `open: OpenStream | nil`, `stopped:
AudioStopped | nil`; §4.1.1),
`measurements` (`id`, `config`, `config_rev` (the rev of the last commit that changed
what its job computes), `edit_rev` (the rev of the commit that created it or last
changed its `config`: the `base` of `meas.update`), `rev` (the rev of its last commit,
whatever changed: which of two copies, a reply and the mirror's, is the newer; never a base), `running`, `grid_id`, `colour`, `layout`, `offset`, `polarity`,
`coherence_mask`, `phase_reference`, `visible`, `eq`),
`delays` (`Delay`, §3.2 delay finder: one per transfer measurement, sorted by `meas`),
`delay_findings` (`DelayFinding`: a transfer measurement's last finding, sorted by `meas`),
`traces` (`TraceMeta`: `id`, `edit` {name, colour, visible, locked, order, offset,
polarity, delay_nudge, slot, smoothing, owner}, `kind`, `source` {captured | imported |
math | eq | average | generated | sweep | dynamics}, `grid_id`, `delay`, `depth`, `lf_window`, `spectrum` (`SpectrumCapture` | nil: a captured spectrum's `window`,
`averaging`, `fft` (`SpecResolution`) `noise` (`SpecNoise` | nil, its band levels at capture) and
`tones` ([`CapturedTone`: `order` (1: the fundamental), `freq`, `level` (in the trace's
scale; nil on a density or before the sine was read), `lobe` (`FreqRange`: the columns whose
centre lies in it are the tone's main lobe), `louder` (`FreqRange` | nil: the column that
stood more than 1 dB above the tone in its live display column; `trace.get` carries it and
the tone's own as measured, and its `level` in none)]: the generator's sine and its resolved harmonics
as read at capture, empty without one; `trace.get`'s columns keep each lobe out of the
trace's smoothing and carry each `level` in the column holding its `freq`, as the live frame
does)), `cal`, `mic`, `mic_curve`, `created_at`,
`eq_in` ([`EqSnapshot`]: the EQ sets marked in the console when captured), `position`
(`TracePosition` | nil: a walk's capture names its point `label`, `at: [x, y, z]`, `plan`
and `walk`), `captured_unsettled` (a transfer curve captured before its averages were full, or a
walk's before its measurement was ready as `walk.capture` says),
`stale` (`StaleCapture` {`columns`: [`AgedRange` {`lo_hz`, `hi_hz`, `age`: s}], `ir`: s \| nil} \| nil:
the part of a transfer capture averaged from before a pause of the signal, with its age at
capture; an average, a math capture or a filtered level made of such traces has the ranges of
all of them, as has the curve of an EQ whose active sections use them),
`clocks_lost` ([str]: the remote rigs, by name, whose clocks did not hold through the run that
recorded it: its phase and delay may be off. A sweep's trace names a rig only when its own
input, or a crosstalk input in it, is on that rig; the levels stored before the clocks were
lost are marked with the rest. Averages, math captures and filter curves made of such traces
have the rigs of all of them. Empty: none, or none known, as for a trace stored before session
format 68),
`superseded` (a redone or skipped point's capture: kept, out of the walk's average),
`crosstalk_mic_rev` (u32: counts the changes `trace.mic_curve` made to its crosstalk inputs'
curves; data got at another count is out of date);
`kind` one of
`transfer`, `target`, `spectrum`, `rta`, `sweep`, `dynamics`, `level_steps`), `generator` (`rev` (its own revision, above), `leases` ([`LeaseInfo`], the lease held, above; `local`: the holder is a client of the local pair, which has
no name of its own: show it as an app on this rig),
`generators` ([`GenState`], each armed or firing, §3.2), `detecting` (a loopback
detection's burst plays), `limited` (samples the open stream's output path has limited
since it opened: a level path gone wrong, counted at the keepalive pace), `bin_lock` (a
firing sine's, §3.2 `GeneratorSettings`),
`max_level`, `max_level_not_stored` (`MaxLevelNotStored` \| nil:
{`reason`: str, `restart_takes`: Dbfs \| nil}; set while `max_level` is in force for this run
only), `max_level_by` ({`name`: str, `client`: `ClientId` \| nil} \| nil, §Max level),
`last_action` {`action`: acquire
\| arm \| fire \| set \| stop \| release \| expiry \| max_level_lowered \|
max_level_raised \| loopback_burst, `client`, `gen`: GenKey \| nil (the generator acted on;
nil for a lease, the max level or a detection), `at`}), `calibrations` (`CalEntry`:
`key` {device, channel, mic}, `spl`: SplCal), `line_calibrations` ([LineCalEntry]), `mics`
(`Mic`: `name`, `curves` [MicCurveRef]), `inputs` ([InputSetup], sorted by channel), `pairs`
([Pair], sorted by left channel), `outputs` ([OutputSetup], the
labelled outputs, sorted by channel), `spl_logs` (`SplLog` per SPL
meter: `meas`, `started_at`, `windows`, `peaks`, `alarms`; §3.2), `timing` (`TimingStatus`: `epoch`,
`state` {no_stimulus | acquiring | locked{offset} | jumped{from, to} | lost}, `last_lock`,
`drift` (`Drift` | nil: `ppm` output-vs-input clock drift from the loopback offset's slope,
`span` s regressed, `warning` true when output and input are on different clocks, `at`
WallNs of the newest window; kept after the stimulus stops and while the stream stays open;
committed when the warning flips, the span first reaches the judged length or the shown value changes: 1 ppm, 0.1 ppm below 10 ppm while warning), `internal_reference`), `clocks` (`Clocks`, what the host can say about its
clocks and nothing inferred from them: `system` {synced{maxerror_us} | unsynced{maxerror_us} |
not_stated} — the system clock as the OS states it (Linux: `adjtimex` read with no mode bits,
`STA_UNSYNC` clear or set; `maxerror_us` the kernel's error bound, which grows by 500 µs a
second between corrections, never the clock's offset; macOS and Windows
state nothing), read every 5 s. Every use of it (log rows, `ClockTrust`, the cross-rig line,
`system_clock_unsynced`) takes one judgement: the system time is corrected only when `synced`
with `maxerror_us` at most 1 500 000, since the kernel leaves its flag clear until the stated
error reaches 16 s, hours after corrections stopped; `rtc` (`RtcState`, read at start and every 60 s, and at
once after a step: the wall clock moved more than 2 s against the boot clock since the RTC
vouched for it; of several RTCs only the one the kernel set the clock from at boot
(`hctosys` 1), else the lowest-numbered, is read, since another, set from the system clock,
agrees by construction: `absent` (no RTC) | `invalid` (it gives no time: the kernel refuses
the read, as a driver does while its chip says it lost power, or what it gives is not a
time) | `disagrees`{`by_s`: its time minus the system clock's, whole s} | `valid` (it vouches
for the clock: within 2 s of it when compared afresh, at start or after a step (a daemon
started again on the same boot takes over the vouch kept in its runtime directory), and since
then, the clock not stepped, within 2 s plus 100 ppm of the time since, the drift of two
free-running crystals) | `not_read` (macOS, Windows; on any OS at start until the first reading, which a stall
puts off a second at a time); on Linux
`/sys/class/rtc/rtc<N>/since_epoch`). An RTC that turns unreadable mid-boot reads `invalid`
while it does, and `valid` again when it reads within that bound, the clock not stepped
meanwhile. What the wall clock the logs and the band meter's day and night rest on is
trusted as (`ClockTrust`, not sent) follows from these two: `synced` (`system` corrected —
`synced` with `maxerror_us` at most 1 500 000 — or not stated) | `rtc` (not corrected, `rtc`
valid) | `unknown`. Log rows see a step at their next
second; the published `rtc` follows at the control thread's next clock tick (within 5 s,
later while an RTC read hangs), which reads the RTC again before it publishes, so a published
`valid` covers a stepped clock for at most that tick; `capture` (`DeviceClock` | nil while no audio I/O is open:
`device`, `rate` {measuring | measured{ppm, span, against} | synthetic}) — the capture
device's sample clock, a least-squares fit of the backend's block stamps against their
sample index over the last 60 s of audio (segments pooled across gaps), `ppm` positive when
the device runs fast against `against`: `system_clock` when the backend's stamp clock was
read beside the disciplined monotonic clock (Linux `CLOCK_MONOTONIC`) over the same minute
and its rate taken out, `host_crystal` when it could not be (macOS host time, the Windows
performance counter: the figure includes that clock's own error); `measuring` until the
fit (and the stamp clock's, for `system_clock`) spans 54 s, `synthetic` for a replay,
whose stamps are its sample index; read every 5 s of audio; `stamp_map` (`StampMap` \| nil
{`epoch_stamp_ns`, `system_ns`, `ppm`}: the capture stream's stamp clock on the system
clock, `system = system_ns + (stamp − epoch_stamp_ns)·(1 + ppm·10⁻⁶)`; nil while no stream
whose stamp clock can be read beside the system clock is open); `stamp_watch` (`StampWatch` \|
nil: the open stream's own capture stamps watched against its frame count, a second's mean at
a time, a move past the bound declared and flagged as a break; nil for a replay and until the
stream's first capture stamp) {`spread` (`StampSpread` {not_measured{taken} (the start value
or what was seen, if more) | measured{spread} | at_ceiling{held, scatter} (the stamps scatter
beyond latency scatter as the rule: the spread held at `held`), ± s}), `break_bound` (± s,
a move told beyond it), `state` {watching | settling (the stream's first 10 s, or 10 s after
a backend's break) | too_often{unflagged} (4 moves in 10 min: moves counted, not flagged,
until an hour passes without one or the stream reopens; `unflagged` since)}, `moves` (u32:
declared since the stream opened, flagged or not), `last_move` (`StampMove` \| nil
{`told_at` (the stream sample it was declared at), `kind` {stayed{size (s, + the stamps later
against the count), approximate (told while the line filled: the size against a few
seconds)} | ran_away{ppm (+ the stamps gaining on the count)}}})}; committed when any
changes),
`remote` (`RemoteState`: `peers` ([RigPeer], as `rig.pair` / `rig.unpair` left them), `rigs`
([`RemoteRig` {`rig`, `name`, `link` {not_paired | no_server_key | connecting | up |
network_off (it sent the `network_off` notice, §5.8, and is not heard since: read until
anything answers there again, a welcome or a failed handshake, or it is followed to another
address; a plain loss reads unreachable) | unreachable{since} | not_admitted |
key_changed | other_rig{found}}, `clock`: `PeerClock`
{`relation` {measuring | agree | shared_clock (stated by the operator, not judged; `ppm` and `span` still say what is measured: the
entry's `shared_clock`; only another nominal rate, nothing to join or no link (none up and
no audio arriving: `bytes_per_s` 0) still read otherwise; a transfer function across the rigs averages whichever way its inputs are
anchored) | not_locked{reason: cross_rate{ppm, over} |
own_clock{rig, ppm} | other_rate{theirs_hz, ours_hz}} | tracked (this rig resamples the rig's
stream onto its own sample clock, steered by both rigs' capture stamps) |
cant_tell{reason: system_clock_unsynced{rig, why: unsynchronised (the kernel's flag set) |
stated_error{error} (the flag clear, the kernel's stated maximum error beyond 1.5 s; s,
rounded up to a tenth)} |
system_clock_not_stated{rig} | not_against_system_clock{rig} | no_capture_stamps |
clocks_disagree{by} | clocks_agree_again (the system clocks agree again, the inputs still
placed on arrival from when they did not, until they re-anchor) | no_audio | no_marks |
no_stream{rig} | link_down (no audio arrives either, or it does but the rig has said nothing of its clocks for a minute) | marks_late{by} | not_steady{low, high, line} | marks_keep_breaking | not_acquired{rig} (a tracked rig's
clock servo has not placed its samples for a minute) | stamps_stopped{rig} (whose capture
stamps stopped over a minute ago) | stamps_stepped{rig} (the tracked rig's stamps jumped
against the servo's line and stayed off, the cause not told: a system clock stepped on either
rig, a rate step, or a stream gap lost on the link; set aside for a minute, then the
inputs re-anchor where they place its capture before this rig's stream) | servo_saturated{rig} (the servo steers at the resampler's limit) |
not_placed{rig} (the servo places the rig's samples outside the audio held of it; after 20 s
its inputs re-anchor, each further re-anchor in the source's run waiting twice as long, to an
hour, until ten clean minutes refill it)}}, `ppm`, `span`, `last_change`, `tracking` (`Tracking`
\| nil: the clock servo, once tracking started for the rig's stream: {`mode` {acquiring |
deciding{rate_ppm} (acquired, the rate not yet clear of the floor) | not_tracked{rate_ppm}
(under the floor or beyond ±1000 ppm, samples untouched) | saturated{rate_ppm} (engaged,
beyond ±1000 ppm: steps clamped) | tracking{rate_ppm, phase_sd} | coasting{rate_ppm,
phase_sd, since_stamp} (no stamps, held on the last rate) | set_aside{rate_ppm} (stamps set
aside for a minute after they jumped: coasting, the inputs taken by count)}, `reacquired` (re-acquires after
a rate step), `spread` (`StampSpread`, as in `stamp_watch`: the relation's stamps about the
tracked phase, both rigs' scatter in one), `step_bound` (Seconds \| nil: a stamp counts
towards a step beyond ± this, the servo's gate or 2.5 spreads, whichever is wider; nil before
the servo judged a stamp), `lag` (Seconds \| nil: a bound, not a measurement, on how far the
servo's placement can be off the stamps' own line now: the largest, over the cross-rate
windows begun since the last full reset, of |window rate − servo rate| × window span; a rate
step is followed over minutes and carried as this phase lag meanwhile, so a delay measured
across the rigs is uncertain by it, on top of the spread; nil while no window counts)}; rates the servo's, the rig against this one, ppm; `phase_sd` s, the larger of
the servo's modelled phase sd and its measured stamp scatter)},
`bytes_per_s`, `window` (bytes of frames the link may have in flight)}], one per rig the
stream's remote inputs are on),
`inputs` ([`RemoteInputStatus` {`slot`, `audio` {waiting | on_this_rig | no_stream |
not_captured | replaying | rate_mismatch{theirs_hz, ours_hz} | starting | streaming}, `anchor`
(nil | system_time | arrival{reason: system_clock | no_capture_stamps | no_stamp_map |
clocks_disagree{by}}: how remote samples are placed against this rig's), `averages` (a
transfer function between this rig and the input averages now: `agree` on an input placed by
system time, `shared_clock` on one placed either way, `tracked`), `late_frames`,
`late_frames_hour`, `slips` (audio lost or doubled by a move of the map; the hand-over to the
clock servo moves the map but no audio and is not counted), `last_slip` (samples, signed),
`arrival_margin` (s),
`setup`, `cal_status`, `calibration`, `curve` (the source rig's, as it states them)}]),
`link_offset` (s \| nil, the offset in use; it grows within the stream when remote frames come late), `transfers` ([`CrossRigTransfer` {`meas`,
`rig` (the remote rig), `side` {reference | measurement} (which channel is remote),
`state` {running | stopped{why: measuring | not_locked | cant_tell | placing, held}} (it
averages while its input's `averages` holds; `placing`: a stated shared clock, the input being
placed, or placed anew under a running transfer, which starts over with a `relock` from it; `held`: the result from before the failed window stands, else nothing is shown),
`anchor` (as `inputs`': how its remote input is placed, or was last; on arrival its delay is
off by the network's transit: longer with the measurement remote, shorter with the reference),
`relock` (`Relock` \| nil {`after` (s stopped), `from` (why), `outcome` {tracking |
tracked{delay, was} | ambiguous | find_again}}; said a minute once settled; `ambiguous`
and `find_again` stay until a pick, a typed delay or a find), `slip` (`DelaySlip` \| nil
{`by` (s)}: the remote audio slipped and the delay moved by exactly that; said a minute),
`gaps` (`GapsSeen` \| nil {`spans`, `missing` (s, summed)}: spans of the remote audio that
never arrived over the last minute of the job's audio, each one restarting the averages; a
span across blocks counts once; a change is sent at most once a second),
`delay_drift` (s per minute \| nil: the delay drifts above 0.05 ms/min over 2 min; with
tracking off the finder watches the arrival for it and moves nothing, except under `shared_clock`),
`late` (remote audio keeps arriving after the link offset: raise it)}], one per transfer
function with exactly one channel on a remote rig), `standing` ([`StandingRig` {`rig`,
`name`, `link` (as `RemoteRig`), `stream` (`StandingStream` \| nil {`sample_rate_hz`,
`channels` (its captured inputs)}: while its `source/levels` frames come), `clock`
(`PeerClock` from the marks on those frames alone, §5.1, by the same windows and rules as
`rigs`, held as §5.1 of `docs/design/remote-auto.md` says. Minutes are measured minutes:
one open across a hole in the marks of a few seconds is dropped and the next starts after
it; a hole of over a minute starts the count again. Each minute is classed by its
cross-rig figure and by the worst own line either rig stated over it: beyond when either is
over its bound (2 ppm for a line; for the cross figure `rule.long` as it stood at the close),
settled when both are below 0.9 of it (1.8 ppm unwidened). `agree` once a minute closes within the
rule with no count running and the judge agreeing, and not while the figure shown is beyond
the rule; between closes once the judge agrees three reports running. A minute closing
beyond starts a count and `measuring` with it, until two consecutive minutes close settled
or the ten counted are all within the rule (until then the count stands: a minute beyond
among ten within shows `not_steady` for the minute before ten all within end it). At ten
counted (a system clock slewed by its time sync moves the marks for minutes): all ten cross
figures beyond with one sign, `cross_rate`; else all ten own lines beyond, one rig and one
sign, `own_clock`; else all ten beyond on one line or the other, each keeping its sign, the
newest minute's reason; else `not_steady{low, high, line: nil}` (the least and the
greatest cross-rig figure, ppm). When the ten cross figures are all within and only an own
line came and went, `not_steady{low, high, line}` names that rig (`line`) and its line's
spread. Three counts started within 30 min show `not_steady` with their spread in place of
`agree` until 30 min pass with none started. A thin minute, more than one minute closed
between two reports, or anything the judge cannot tell clears the count (the minute open
then is dropped); evidence that only stops (`no_marks`, `no_stream`, `link_down`, a hole of
a few seconds) keeps it, and `agree` and a verdict at ten both wait for a minute closing
after it; `marks_keep_breaking` while holes of a few seconds have kept any minute from
closing for 5 min; a respawned link starts it all again; `other_rate` when the two streams' nominal rates differ, nothing
fitted; `no_marks` while frames come without marks or not at all from a rig whose stream
is open; `no_stream` naming the rig without one; `link_down` while the link is not up;
`clocks_disagree` when its marks land in this rig's future for a second; `marks_late{by}`
when they arrive later than the link offset in force (else the longest one, 0.5 s) allows
for 3 s running, until 3 s clean, by `by` s: a slow network and a system clock behind look
the same (`clocks_disagree` held the same way); `ppm` and `span` nil while no marks come;
figures to 0.01 ppm, whole seconds and whole ms; `ppm` is the other rig's sample clock
against this rig's, positive when it runs fast (`cross_rate{ppm}` the same); `ppm` is nil
until a minute closes, after a hole in the marks, a thin minute or one closed across
anything the judge cannot tell, while no link or no marks, and after a restart, until the
next minute closes; otherwise the closed minute's own figure (the one it was classed by, over 60 s), moved between closes
to the live one only when that is more than 1 ppm away, so a steady pair's entry changes
once a minute at most), `marks_since` (`WallNs` \| nil: this rig's wall time less how long the
marks counted now have been paired, placed again only when off by over 2 s; nil while none
come and while the judge cannot tell from them (marks late or ahead, a system clock
unsynced); either rig's new session or daemon, a hole in the marks of over a minute, or the
end of such a spell starts it again; a shorter hole (over 2 s by their own sample index or system time, not by arrival)
breaks the windows and the open minute but not this), `counting` (`MinuteCount` \| nil
{`beyond`, `counted`, `needed`, `bound_ppm`, `enter_ppm`}: while a count runs and has no
verdict, the minutes counted, those of them beyond the rule, the number a verdict needs, the
bound a minute closing now is judged by and the one two minutes in a row must lie below to
end the count, ppm to 0.1; the count's own: the bound it began with where that is the
tighter, so one begun by the unwidened rule keeps 2.0 / 1.8 to its end), `rule`
(`CrossRule` \| nil {`short`, `long` (`WindowBound` {`span` (s), `bound_ppm`}: the 40 s and
60 s windows), `slow` (`WindowBound` \| nil: the ten-minute window, held to ±2 ppm, while it
counts), `spread` (`StampSpread` as in `stamp_watch`: the marks about their own course, to
1 µs), `strict` (`StrictReason` \| nil {`slow_filling` (the ten-minute window not yet
spanning ten minutes of marks: since they began, a new run, a hole) \|
`after_cant_tell` (within a window of the last report the judge could not tell from)}: the
unwidened ±3 / ±2 ppm in force; nil: the bounds widened by what a level change within the
marks' spread can put on each window's fit), `slow_held` (`WallNs` \| nil: the ten-minute
window read beyond ±2 ppm and holds `not_locked` until within for a whole window and 10 s,
since then, placed as `marks_since` is)}: the cross-rate rule in force now, bounds to
0.1 ppm; nil while no marks feed the windows)}], one per paired rig, with or without remote
inputs or audio); committed when any of it changes; the clock relations are reported only,
never corrected for),
`sweep` (`SweepRun` | nil: the latest `sweep.run` run),
`dynamics` (`DynamicsRun` | nil: the latest `dynamics.run` run), `level_steps`
(`LevelStepsRun` | nil: the latest `level_steps.run` run),
`autosave` (`Autosave`: `state` {off | restoring | saved | pending | failed{reason}}, `saved_at: WallNs |
nil`, `log_failures: [LogWriteFailure]`; see §7.3), `recording` (`RecordingRun` | nil: the latest recording, §3.2), `working`
(`WorkingSession`: the working state's session and unsaved changes, §3.2 sessions), `rig`
(`Rig`: rig settings, OSC and Art-Net sending and cue states, §3.2 *Rig monitor, OSC and Art-Net cues*),
`plans` ([PlanSpec], the daemon's plan library, sorted by name; §3.2 *Spatial walks*),
`walks` ([WalkState]), `walk_plans` ([PlanSpec], the session's copies of the plans its
walks walk), `sim` (`SimState` | nil: the latest room simulation run or fit), `sim_map`
(`SimState` | nil: the latest coverage map) and `sim_fit` (`SimFitKept` | nil: the
absorption fit kept for later runs); none saved with the session (§3.2 *Room simulation*),
`server` (`ServerSummary` {`status`: off \| listening \| waiting \| failed, `ctrl` \| nil
(while listening), `port` \| nil (set to; nil while off), `fingerprint` \| nil}: what every
client sees of the network, so a change made elsewhere shows at once; details in
`server.info`).


#### 4.1.1 Audio stopped and recovery

While a stream is open the daemon watches its audio (`docs/design/audio-recovery.md`).
`stream.stopped` is set when the stream stops delivering and stays set until the same
configuration is open again or a client closes the stream; `stream.open` keeps the
stream as last opened throughout. `AudioStopped`: `since` (WallNs, the last audio
received, or the open when none came), `cause` (tagged by `type`): `not_delivering`
{`after_ms`: u32, the silence that counts as stopped: max(1 s, 20 periods)} \| `host_ended`
(the audio host ended the stream: server shut down, device removed) \| `driver_reset`
{`reason`: `DriverResetReason`} (the driver reset or its clock changed, ASIO; the backend
cut the output within the block, over 2 ms; `reason`: `reset_request` (its settings
changed, typically in its control panel, or its clock source) \| `resync_request` (its
clock slipped or relocked) \| `buffer_size_change` \| `rate_change` (`sampleRateDidChange`,
also at the same rate) \| `clock_lost` (a rate of 0)) \| `device_changed`
(a device or configuration change whose reopen failed); `recovery` (tagged by `type`):
`opening` {`attempt`: u32 from 1, `started`: WallNs} \| `waiting` {`attempt`, `error`:
string (what the backend said, e.g. that no JACK server runs), `next_at`: WallNs}.

The daemon tears the stopped stream down off its control thread (closing a client of a hung
server may block) and reopens the same configuration attempt after attempt, backing off
1, 2, 4, 8, 16 then every 30 s, until it succeeds or a client sends `stream.close` or
`stream.open`. Running measurements stay `running` and pause: no frames, nothing averaged
across the gap. When an attempt succeeds the stream gets a new epoch with `stopped: nil`,
the same measurements restart from fresh averages (an SPL meter's log shows the outage as
gap time), and the generator is disarmed (it was disarmed when the audio stopped).

After a `driver_reset` the reopen does not ask for the configuration's rate and buffer
size: it takes the driver's current ones, because the operator changed them in the
driver's panel (setting the old rate back would undo that, or fail for good on a driver
following an external clock at the new rate). A configuration that named a rate or
buffer size names the new one from then on; `OpenStream.driver_change` says what it ran
at before, and the measurements restart at the new rate (delays are re-derived in
samples). Every later recovery reopens the configuration as it then stands.

### 4.2 Snapshot and events

`state.snapshot` → `snapshot` `{state, rev, daemon_incarnation, stream_epoch}` while that
fits one ctrl reply (4 MiB less 4 KiB for the envelope). A larger one is held as a download
and the reply is `snapshot_transfer` {`rev`, `transfer`: `Transfer`}: `transfer.file_name`
is `state-<rev>.msgpack` and its bytes are the msgpack `StateSnapshot` the inline reply
would have carried (to a network client with its host paths cut, as in a reply). The client
fetches it with `file.download_chunk`, checks `sha256`, ends it with `file.download_end`
(nil `saved_as`) and takes the decoded snapshot as it would an inline one; the events it
buffered meanwhile apply after it as usual. A snapshot transfer is outside every transfer
limit (the 8 transfers of §3.2, a viewer's one and the viewers' share of §3.5): it is what
every client, a viewer too, must be able to take. The bytes of one rev are shared by the clients that asked at it; a client
holds at most two (a third `state.snapshot` replaces its older one, so a retry run across a
rev change leaves the first reply's transfer valid), and each is dropped 30 s after its last
chunk, or after its reply if never fetched (`not_found` after).

An event is `{rev, kind, payload}`. `kind` is one of `stream`, `measurement`, `delay`,
`delay_finding`, `trace`,
`generator`, `calibration`, `line_calibration`, `mic`, `inputs`, `outputs`, `spl_log`, `timing`, `clocks`, `remote`, `sweep`, `dynamics`, `level_steps`, `autosave`, `recording`, `working`, `rig`, `plan`, `walk`, `walk_plan`, `sim`, `sim_map`, `sim_fit`, `server`. `payload` is the entity's
full new value (`inputs`: {`inputs`, `pairs`}, both whole lists; `outputs`: the whole list;
`sim`: the `SimState`, which `State.sim` becomes; `sim_map`: the `SimState` of a coverage map or nil, which `State.sim_map` becomes; `sim_fit`: the `SimFitKept` or nil); for keyed entities (`measurement`, `delay` and `delay_finding` (keyed by `MeasId`), `trace`,
`calibration`, `line_calibration` (keyed by `LineCalKey`), `mic` (keyed by name), `spl_log`, `plan` and `walk_plan` (keyed by name), `walk` (keyed by
`WalkId`)) it is `{type: "set", value: <entity>}` or `{type: "deleted", value: <key>}`.
Applying an event is assignment. Events travel on the data socket as
`[b"evt"][msgpack event]` and in `state.since` replies. Largest event: 1 MiB; one that
would be larger is not sent on the data socket, and every connection taking events is sent
`resync_required` ahead of its next event, credit answer or keepalive, within about a
second (the snapshot holds the value); it is not replayed either, so a `state.since` from
before it answers `resync_required`. A `state.since` whose events would not fit one reply
answers `resync_required` too: no event list is cut short. On the data
socket they go outside the byte window, within a bound of their own (§5.8): past it a
connection's events are dropped and it is sent `resync_required`.

Every event takes the next rev. A command changing N entities emits N events with
consecutive revs, in order; clients may observe the states between them. A transfer
measurement comes into being before its delay (`measurement`, then `delay`) and goes after
it (`delay_finding`, `delay`, then `measurement` deleted, or set as no longer a transfer), so
between the two a client may hold a transfer measurement without a delay (read as zero and
not settled) or a delay whose measurement is gone (ignored). `ack.rev` is the
state's rev after the command: its last event's rev, unchanged if it changed nothing.

Reply bodies are not state: a mirror applies events and snapshots only; a reply gives ids
and tells the operator.

### 4.3 Sync procedure (client)

1. On the data DEALER, state the window and subscribe to `evt` and `ka` (§5.8); buffer
   events.
2. Wait for the first `ka`. It is only a hint that the subscription is live: a `ka` also
   goes to a connection not subscribed to it. Steps 4 and 6 repair an event missed before
   the subscription took effect.
3. `state.snapshot` (inline, or fetched from its `snapshot_transfer`) → rev R. Apply
   buffered events with rev > R in order, then live ones. One whose `autosave.state` is
   `restoring` (§7.3) does not hold the session yet: show that, not its measurements and
   traces, and ask again.
4. Event with rev > last + 1 → `state.since(last)`; the `resync_required` notice → back
   to 3.
5. `ka` with another `daemon_incarnation` → drop all state, back to 1.
6. `ka.rev` ahead of the last applied event for > 1 s → `state.since`.

Replay buffer: last 1024 events or 60 s, whichever holds fewer.

## 5. Data frames

### 5.1 Topics

| topic | content |
|---|---|
| `d/<meas>/tf` | transfer function |
| `d/<meas>/ir` | impulse response view |
| `d/<meas>/rta` | fractional-octave RTA |
| `d/<meas>/spec` | narrowband spectrum |
| `d/<meas>/spl` | SPL meter |
| `d/<meas>/leq` | rolling Leq windows of an SPL meter, once a second |
| `d/<meas>/band_leq` | an SPL meter's band meter (1/3-octave band Leq per band window), once a second |
| `d/<meas>/levels` | input meters of the measurement's channels |
| `bins/<meas>/<stage>` | a transfer's bins of one analysis stage (§5.4 `bins`), at the `bins` resolution only, or a transfer math's whose `tf` states a layout; `<stage>` one digit, 0 = full rate |
| `hold/<meas>/<kind>` | a hold over the measurement's live curve (§3.2 *Holds*); `<kind>` `peak` or `min_max` |
| `tf/<meas>/group_delay` | no frames: asks for `group_delay` in the measurement's `d/<meas>/tf` (§5.4) |
| `tf/<meas>/phase_turns` | no frames: asks for `phase_turns` in the same |
| `tf/<meas>/median_coherence` | no frames: asks for `coherence` in the metadata of the same (§5.4) |
| `curve/<meas>/peaks` | no frames: asks for `peaks` in the metadata of the measurement's `d/<meas>/tf`, `spec` or `rta` (§5.4) |
| `stream/levels` | input meters of every input of the open stream |
| `stream/preview` | input meters of every input of the previewed device |
| `stream/gonio` | goniometer points of every pair of the open stream |
| `preview/gonio` | goniometer points of every pair of the previewed device |
| `timing` | loopback timing monitor |
| `evt` | state events (§4.2) |
| `audio/<channel>` | raw capture of device input `<channel>`, to admitted rigs only (below) |
| `source/levels` | input meters of this rig's own captured inputs with a timing mark, to admitted rigs only (below) |
| `ka` | keepalive, every 250 ms to a connection subscribed to it; one a second to one that is not and was sent nothing else in that second (not to admitted rigs) |

A measurement topic is formed and sent only while someone subscribes to it. `tf`, `ir`,
`spec` and `rta` frames come when the result changes (at most at the daemon's publish rate);
`spl` at most 20 times a second (Lmax, Lmin, Lpeak and Leq cover the meter's interval, so
none is lost between frames). An unchanged result (settled, gated, a long hop) is re-sent with a
fresh header every 250 ms, so only a stream without audio goes STALE. A `hold` frame comes
when the hold changed, before the live frame of the same result, and is not re-sent: one
that stands says nothing of the stream.

`<meas>` is the decimal measurement id without sign or leading zeros; a topic has exactly
one spelling. A subscription (§5.8) is one topic or one of the prefixes `d/` (all measurement streams), `d/<meas>/` (one measurement —
the trailing slash keeps `d/1/` from matching `d/12/…`; neither takes a `bins/` stage, a hold, a
group delay, phase turns or peaks, which are subscribed to by their full topic, so a client receives one only while it draws it), `stream/` (both input-meter
topics and the stream's goniometer; the preview's goniometer is under `preview/`, so a
client metering alone does not receive its points). Longest topic: 32 bytes.

An `audio/<channel>` frame carries one device block of raw capture to an admitted rig
(§5.9). Only connections whose key was admitted as a rig receive them; anyone else
subscribing to `audio/` receives nothing.

The kind a topic carries (§5.3 `kind`, and the `meta` key):

| topic | kind |
|---|---|
| `d/<meas>/<stream>` | that stream's kind (`tf`, `ir`, `rta`, `spec`, `spl`, `leq`, `band_leq`, `levels`) |
| `bins/<meas>/<stage>` | `bins` |
| `hold/<meas>/<kind>` | `hold` |
| `tf/<meas>/group_delay`, `tf/<meas>/phase_turns`, `tf/<meas>/median_coherence`, `curve/<meas>/peaks` | none (never sent) |
| `stream/levels` | `stream_levels` |
| `stream/preview` | `preview_levels` |
| `source/levels` | `source_levels` |
| `stream/gonio` | `stream_gonio` |
| `preview/gonio` | `preview_gonio` |
| `timing` | `timing` |
| `ka` | `ka` |
| `evt`, `audio/<channel>` | none (not a frame of §5.2) |

`source/levels` is formed while a stream is open whether or not anyone subscribes, every
second meter frame (15 a second), and sent only to connections admitted as a rig; anyone else subscribing to it
receives nothing. A paired rig subscribes it whenever its link is up, with or without remote
inputs: each frame's `mark` (§5.4) pairs with this rig's own capture at the same system
time, and that pairing over a minute is the clock relation in `remote.standing` (§4.1).
A frame spans the two meter intervals since the one before: `peak`, `true_peak`, `clip` and
`ppm` are the highest of the two, `rms` their mean power; `max`, `overs`, the per-pair arrays
(`pair_corr`, `pair_quiet`, by `meta.pairs`) and the per-source ones (`lufs_m` … `loud_s`, by
`meta.sources`) are the newest interval's, as they hold or run on their own. Its period is two
meter periods, so a reader must not count a ballistic's decay in frames.

### 5.2 Layout

```
part 0   topic (UTF-8)
part 1   body: the msgpack header (≤ 8192 bytes), then, only when the frame has
         arrays, the payload in the same part: deflated (RFC 1951, raw: no zlib or
         gzip wrapper), up to the end of the part
```

A frame goes in one of two forms, the header's second element (`form`):

- **Keyframe** (`form` 0): the full header (§5.3) and the payload in its intra form. It
  needs nothing before it.
- **Delta** (`form` 1): a short header and the payload against the topic's frame of `seq`
  `base`, the frame the receiver applied last. It inherits from that frame everything the
  short header does not carry: kind, incarnation, epoch, `grid_id`, `n`, the arrays and
  the metadata but for the kind's per-frame fields. It carries its own `config_rev` and
  `config_applied_at`: a delay step moves them (§5.3) and continues the chain, its new
  `delay` / `nudged` in the per-frame metadata.

| delta field | type | meaning |
|---|---|---|
| `v` | u16 | protocol version |
| `form` | u8 | 1 |
| `seq` | u64 | this frame's |
| `base` | u64 | `seq` of the frame it applies on |
| `audio_sample` | u64 | as §5.3 |
| `capture_wall_ns` | u64 | as §5.3 |
| `protection` | u32 | as §5.3 |
| `config_rev` | u64 | as §5.3 |
| `config_applied_at` | u64 | as §5.3 |
| `meta` | […] \| nil | the per-frame metadata (below); nil for every other kind |
| `crc` | u32 | CRC of the frame's codes (below) |

The per-frame metadata, an array of these fields in this order; the rest of the kind's
metadata (§5.4) is the base's, and a frame whose rest differs goes as a keyframe:

| kind | per-frame fields |
|---|---|
| `tf` | `filled`, `settling`, `delay`, `nudged`, `align` (the `math.align` of §5.4; nil on a frame of no `math` or no alignment), `coherence`, `peaks` |
| `bins` | `blocks`, `eff_avg`, `delay`, `nudged` |
| `spl` | `level`, `lmax`, `lmin`, `leq`, `lpeak`, `duration` |
| `spec` | `ages` (one `age` per band of `bands`, in its order; empty without `bands`), `harmonics`, `no_tone`, `noise`, `peaks`, `centres` |
| `rta` | `peaks`, `centre` |
| `ir` | `peak` |
| `stream_gonio`, `preview_gonio` | `gains` (each pair's `gain_dbfs`, in `pairs` order) |
| `source_levels` | `mark` |

Every other kind's metadata moves only with its configuration (the levels kinds carry their
readings as arrays, §5.4); `leq` and `band_leq` always go as keyframes. A delta whose
`ages` or `gains` count differs from the base's bands or pairs, or whose `align` is set on
a base of no `math`, is refused as malformed.

The **codes** of a frame are its arrays quantised to their `elem` encoding (below),
concatenated in the header's array order, each code little-endian, a `bfp16` array's
exponent byte first. `crc` is the CRC-32 of the codes (IEEE 802.3, reflected, as zlib's
`crc32`): a keyframe's is checked as it is decoded, a delta's on the codes it makes of its
base. The payload inflates to exactly the codes' size, per array:

| elem | keyframe (intra) | delta |
|---|---|---|
| `i16`, `i16_mag_offset`, `u16` | each code minus the previous column's (the first minus 0), modulo 2¹⁶, as two planes: the low byte of every difference, then the high byte of every difference | each code minus the base's code of the same column, modulo 2¹⁶, as the two planes, not differenced between columns |
| `u8` | each code minus the previous column's (the first minus 0), modulo 2⁸ | each code minus the base's code of the same column, modulo 2⁸ (a held column's γ² repeats, so its byte is 0; NaN in or out is one more byte) |
| `i16` in `deg` | as `i16` | the short way round: (x − b + 18 000) mod 36 000 − 18 000 when both codes are angles (in [−18 000, 18 000)); the NaN code (0x8000) when x is NaN; x − b modulo 2¹⁶ when b is NaN. A frame whose angle array holds any other code goes as a keyframe |
| `bfp16` | the exponent byte, then the mantissas as `i16` intra | the exponent byte, then the mantissas as an `i16` delta if the exponent equals the base's, else as `i16` intra |
| `u32` | as they are | each code XOR the base's |
| `f32`, `i8` | as they are | as they are |

Neighbouring columns of a curve are close, so an intra high plane is mostly 0x00 / 0xff; a
column a deeper analysis stage holds between its hops repeats bit for bit, so its delta is
0. Both deflate to little.

The daemon keeps one chain per topic and connection: the base of a delta is the last frame
of the topic it handed over for that connection. A connection that credit holds back
(§5.8) receives a delta over the longer distance, from the frame it has to the newest;
connections in step share one encode. A frame goes to a connection as a keyframe when it
has no base of the topic yet (its subscription), on its `keyframe` request, after a send
to it that could not complete, at least every 500 ms (the **keyframe interval**: every
topic, the levels topics `stream/levels`, `preview/levels` and `source/levels` included,
so a late subscriber or one that lost a frame holds a usable frame again within it), when
a static field differs from the base's (another `n`, grid, array set, array length, epoch
or static metadata), and when the delta would not be smaller than the last keyframe of
the topic it was sent. One connection's keyframes never go to another.

A receiver applies each topic's frames in the order they arrive. A keyframe replaces the
frame held. A delta applies only on the frame of `seq` `base` of its topic and only if the
codes it makes match `crc`; any other delta is refused, never drawn, and the frame held
stays. A lost frame is always noticed: the next delta names a `base` the receiver does not
hold. From that refusal until a keyframe applies the topic reads as STALE (`ac2-client`:
`TopicFrame::broken` and `stale`): the frame held is the last one received whole, not the
newest sent, and is never shown as live. A receiver that held a frame of the topic and
refuses a delta asks for a keyframe of it (`keyframe`, §5.8), at most once per 250 ms; one
that holds none yet waits for the keyframe without asking. A delta never repairs a gap: a
keyframe does, a round trip after asking and at most the keyframe interval (500 ms) after
the loss in any case.

Columns are in grid order. Invalid values are NaN; where the reason matters a `validity`
bitmask array says why.

Element encodings (`elem`), all little-endian:

| elem | bytes | encoding |
|---|---|---|
| `f32` | 4 | IEEE-754 binary32 |
| `u32` | 4 | unsigned (bitmasks) |
| `i16` | 2 | hundredths of the unit, `round(x × 100)` rounding halves up, clamped to ±32 766; −32 768 = NaN, −32 767 = −∞, 32 767 = +∞. Degrees are wrapped on the hundredths to [−18 000, 18 000), so a phase is in [−180°, 180°) and ±∞ degrees is NaN. Decoded as code ÷ 100 |
| `u16` | 2 | ten-thousandths, `round(x × 10 000)` rounding halves up, clamped to 0 … 10 000; 65 535 = NaN; any other code above 10 000 refuses the frame. Decoded as code ÷ 10 000 |
| `i16_mag_offset` | 2 | an `i16` code minus the `i16` code of the same column's `mag`, modulo 2¹⁶ (as signed: the edge's hundredths of dB from the curve); decoded by adding the `mag` code back, modulo 2¹⁶, then as `i16`. Exact for every pair of codes, NaN and ±∞ included |
| `u8` | 1 | γ² in hundredths rounded down: the largest `k` in 0 … 100 with `k ÷ 100` (as f32) ≤ x, 0 below 0, 100 above 1; 255 = NaN; any other code above 100 refuses the frame. Decoded as code ÷ 100 in f32. A coherence mask in hundredths compares the same on it as on x (0.2996 reads 0.29, below a mask at 0.3); rounding to nearest would lift it over the mask |
| `i8` | 1 | signed; the goniometer's coordinates, −127 … 127 of the pair's auto gain, and whole turns |
| `bfp16` | 2 (+ 1 per array) | block floating point: the array's bytes start with one signed exponent byte `e`, then one `i16` mantissa per element, `round(x × 2^−e)` rounding halves up, clamped to ±32 766, with the `i16` codes of NaN and ±∞. `e` is the smallest integer in [−128, 113] for which every finite \|x\| × 2^−e ≤ 32 765 (from `frexp(peak) = (m, k)`: `k − 14` if `m × 2^15 > 32 765`, else `k − 15`), 0 when no element is finite and non-zero; an exponent above 113 refuses the frame. Decoded as mantissa × 2^e rounded to f32 |

Which arrays use which encoding is fixed by name: `mag`, `phase`, `level` (rta, spec),
`hold_hi`, `hold_lo`,
`ir_etc` and the `align_*` arrays are `i16`; so are the programme meters' levels and
loudness (`peak`, `rms`, `ppm`, `true_peak`, `max`, `lufs_m`, `lufs_s`, `lufs_m_max`,
`lufs_s_max`, `lufs_i`, `lra`, `tp_max`), which a bar or readout shows to 0.1 dB and which
go in a delta as small differences from the frame before; `range_lo` and `range_hi` are
`i16_mag_offset`; `coh` is `u16`; `range_coh` is `u8`; `ir_linear` is `bfp16`; bitmasks,
counts (`overs`) and sides (`pair_quiet`) are `u32`; `gonio_x`, `gonio_y` and `phase_turns` are `i8`;
everything else (`group_delay`, `pair_corr`, `loud_s`, Leq and band Leq windows) is `f32`. A meter's
level below −327.66 dB reads −327.66 (digital silence is −∞, which has its code). Precision: `i16` is within
0.005 dB or 0.005° of the value computed, `u16` within 5·10⁻⁵ of γ² — below the readouts
(0.1 dB, 1°, 0.01) and, for a group delay fitted to the phase over 1/12 octave of
1/48-octave columns, below 13 µs at 20 Hz and 3 µs at 100 Hz, far below the measurement's
own phase noise there. `bfp16` is within 2^(e−1), less than 1/32 765 of the array's peak
(−90.3 dB re peak): a thousandth of a pixel on the linear IR view, 0.03 dB at −40 dB and
0.3 dB at −60 dB on its log view; deeper floors read on `ir_etc`.
Stored traces, captures, exports and math are formed in the daemon from the analysis in
f32, never from frames (design: `docs/design/wire-slim.md`).

### 5.3 Header fields

The keyframe header is an array of these fields in this order; `v` comes first so a frame
of another version is recognised as such before the rest is read, and `form` second. Every struct inside it (array
descriptors, the per-kind metadata of §5.4 and the types they hold) is likewise an array of
its fields in the order listed; an enum with data is an array of its `type` name followed by
its fields (`["verified", calibrated_at, ["acoustic", calibrator_level]]`); the `meta` key
stays a one-entry map `{kind: [...]}`; enums without data stay strings. Nested orders:
`Smoothing` [fraction, mode]; `CalStatus` `uncalibrated` \| `verified`
[calibrated_at, basis] \| `line` [calibrated_at, dbu_fs]; `InputKind`
`mic` [mic, curve] \| `line` \| `digital`; `CalBasis` `acoustic` [calibrator_level] \|
`electrical` [connection, mic_sensitivity, data_sheet, loading, uncertainty] (`loading` nil
or [mic_impedance, input_impedance]); `LeqRun` [started_at,
until, measured, gaps, trimmed, laeq, lceq, lzeq]; `LeqPeak` [level, judgement];
`PositionCorrection` [level, peak]; `TimingStatus` [epoch, state, last_lock,
drift, internal_reference]; `TimingState` `no_stimulus` \| `sweeping` (this rig plays a sweep: nothing is measured, `last_lock` and `drift` are from before it) \| `acquiring` \| `locked`
[offset] \| `jumped` [from, to] \| `lost`; `LastLock` [epoch, offset, at_sample, at];
`Drift` [ppm, span, warning, at]. `tools/protocol/ac2proto.py` (`HEADER`, `META`) is the same
layout as code.

| field | type | meaning |
|---|---|---|
| `v` | u16 | protocol version |
| `form` | u8 | 0 (a keyframe; §5.2) |
| `kind` | FrameKind | `tf`, `bins`, `hold`, `ir`, `rta`, `spec`, `spl`, `leq`, `band_leq`, `levels`, `stream_levels`, `preview_levels`, `source_levels`, `stream_gonio`, `preview_gonio`, `timing`, `ka`; the kind its topic carries (§5.1) and the `meta` key |
| `seq` | u64 | per topic per incarnation, increasing; not contiguous (a frame replaced before it was sent never goes), so a delta names its base's |
| `audio_sample` | u64 | stream sample index (origin = stream open) of the newest sample in the frame |
| `stream_epoch` | u32 | frames from older epochs are discarded |
| `daemon_incarnation` | u64 | random per daemon start |
| `config_rev` | u64 | the newer of the measurement's `config_rev` and its delay's `rev` the DSP actually used, so one number says which configuration and which delay a frame shows: the configuration when ≥ `Measurement.config_rev`, the delay when ≥ `Delay.rev` (`ka`: current state rev) |
| `config_applied_at` | u64 | sample index from which that config took effect |
| `capture_wall_ns` | u64 | daemon wall clock of the newest sample (Unix ns); frame age = now + offset − this |
| `grid_id` | u64 \| nil | column grid (`tf`, `rta`, `spec`); nil otherwise |
| `protection` | u32 | protection bitmask (§5.5) |
| `n` | u32 | columns, ≤ 65536: the element count of the column arrays |
| `arrays` | [[`name`, `unit`, `elem`, `len`]] | one descriptor per array, in payload order; `len` is its element count: `n` for a column array, the metadata's pair count for a per-pair array, its source count for a per-source array (§5.4) |
| `meta` | {kind: […]} | per-kind metadata (§5.4), fields in the order listed there |
| `crc` | u32 | CRC-32 of the frame's codes (§5.2) |

`elem` is `f32`, `u32`, `i16`, `i16_mag_offset`, `u16`, `u8`, `i8` or `bfp16` (§5.2), fixed per array name. `unit` is one of `db`, `dbfs`, `dbtp` (dB true peak), `db_spl`, `dbfs_per_hz`, `db_spl_per_hz` (a spectrum density), `deg`, `coherence`
(γ², 0…1), `full_scale` (linear, full scale = 1), `seconds`, `bitmask` (always
`u32`), `count` (an event count, always `u32`), `gonio_unit` (a goniometer coordinate,
always `i8`), `turns` (whole turns of 360°, always `i8`), `correlation` (a pair's correlation coefficient, −1 … 1), `side` (a pair's
side: 0 none, 1 left, 2 right, 3 both; always `u32`), `lufs` (BS.1770 loudness re full scale),
`lu` (a loudness difference: a range).

In frame age, `offset` is the daemon's clock minus the client's: the maximum, over a 10 s
window, of a `ka`'s `daemon_wall_ns` minus the local wall time it was received at (the
least delayed keepalive bounds it best). A client reads a topic as STALE when nothing new
has come on it for 1 s (3 s for `leq` and `band_leq`, which come once a second), when its
newest frame's age is over that, or when the daemon stopped responding.

### 5.4 Kinds

| kind | arrays (name: unit) | meta |
|---|---|---|
| `tf` | `mag`: db, `phase`: deg, `coh`: coherence, `validity`: bitmask; an alignment's (all four or none) `align_phase_before`, `align_phase_after`: deg (A − B as measured and with the fit applied), `align_sum_before`, `align_sum_after`: db (the summation per column); an average's range across positions (all three or none) `range_lo`, `range_hi`: db, `range_coh`: coherence; while any client subscribes `tf/<meas>/group_delay`, `group_delay`: seconds (below), and while any subscribes `tf/<meas>/phase_turns`, `phase_turns`: turns (below) | `delay`, `nudged` (Seconds: the part of `delay` `delay.nudge` steps added to the arrival; 0 for a math trace), `smoothing`, `mic_curve`, `mic_range` (`FreqRange` \| nil: the lowest and highest point of that mic curve; outside them the curve is held at its end value, so those columns are not corrected; nil without a curve; a transfer math's is the intersection of its included operands' when each states one and they overlap, else nil, and a spectrum or RTA math's is nil), `math` (`MathState` \| nil: a math trace's operands, below), `unresolved` ([`BinRange`] \| nil: where the columns are finer than the bins serving them, with their width, §3.2 *Resolution*), `bins` (`BinLayout` \| nil: at the `bins` resolution, {`stages` ([`BinStage`] {`first_bin`, `bins`, `bin_hz`}, the index is the stage of `bins/<meas>/<stage>`), `blends` ([`FreqRange`]: per hand-over between stage `b` and `b + 1`, where both stages are blended, so the columns are drawn there)}; nil at a grid resolution; a transfer math's (not an alignment's) is its operands' layout when every operand is live, included and at `bins` with one layout (one rate and LF window), whether or not a stage is subscribed, and nil otherwise: with a stored operand, one at a grid resolution or left out, or a stopped one), `settling` (`FreqRange` \| nil: the frequencies whose averages are still filling, the span served by the analysis stages short of their depth; nil once all are full; a math trace's spans its included live operands'), `stale` ([`StaleRange` {`lo_hz`, `hi_hz`, `age`: `StaleAge`}], ascending; empty when nothing is: the columns whose averages hold audio from before a pause of the signal, each range served by one analysis stage or a blend of two. `StaleAge`, tagged by `type`: `since` {`newest`: ns}, the wall time of the newest audio in what is stale, so the age runs on without another frame; `at_capture` {`age`: s}, a math trace's stored operand that was stale when captured. A stage is marked once it has taken no new block for longer than the measurement's averaging span (or four of its deepest stage's hops, if longer), and until its average holds none from before: at every block for a FIFO of new ones, a full depth of new blocks for an exponential average. The highs clear first, the lows last; a math trace marks what any included operand does), `filled` (f32, 0…1: how full the averages are, counted in accumulated blocks of the least full analysis stage, so refused blocks add nothing; a math trace's is the least of its included live operands, 1 for traces), `coherence` (`MedianCoherence` \| nil, below), `peaks` (`CurvePeaks` \| nil, below) |
| `bins` | `mag`: db (20·log10\|H1\|, the mic curve taken off at each bin's frequency), `phase`: deg (arg H1, the delay applied), `coh`: coherence (γ²); element i is bin `first_bin + i` at `(first_bin + i)·bin_hz`; NaN where the reference or the response has no energy (as the column holding that bin reads), and everywhere with `blocks` 0 | `stage`, `factor`, `sample_rate_hz`, `bin_hz`, `first_bin`, `hop` (Samples: between the stage's blocks, at the full rate), `delay`, `nudged`, `mic_curve`, `mic_range` (as that emit's `tf`'s), `blocks` (u64: blocks in the stage's average; 0 when it started over or a cross-rig job stopped), `eff_avg` (f32: effective averages per bin; NaN with `blocks` 0). Per frame: `blocks`, `eff_avg`. The header stamp is that of the `tf` formed in the same emit (`grid_id` nil); a stage is paced by its own `hop` and the 250 ms refresh, so a client draws a stage frame over the shown `tf` only while it is fresh: the same `config_rev`, `delay` and `nudged` as that `tf`, `blocks` > 0, and `audio_sample` at most `hop` + 250 ms (in full-rate samples) behind the `tf`'s for a running curve, equal to it for a stopped one; at a stop the daemon sends a final `tf` and every stage under one stamp (a transfer at any resolution sends its final `tf` and `ir`, subscribed or not, so a client subscribing after the stop gets them). A transfer math's stage is formed only while subscribed, from its operands' unquantised bins of that stage taken with the same answers as the `tf` beside it, combined per bin by the same operation and delay reference as its columns (a bin's phase referred at the bin's own frequency; a live operand's column at the mean frequency of the bins it sums, blend-weighted across a hand-over, so a column holding one bin equals that bin's result, when every included operand is live with one layout; otherwise every operand's column at its centre, as a stored operand's always is, so the operands of one math are referred alike); `delay`, `nudged` and `mic_curve` are the math `tf`'s, `blocks` and `eff_avg` the least of its operands', `hop` the slowest operand's, `mic_range` the intersection of theirs, as the math `tf`'s; an average's range band stays on the grid; a math sends no final frames, so after its `meas.stop` a stage keeps the frame of its last emit |
| `hold` | `hold_hi`: the highest level per column, in the live curve's unit (db for a transfer function's magnitude, else the unit `reading` states), `hold_lo`: the lowest, of a `min_max` only; NaN in a column that has had no level; column i is column i of the live frame with the same `grid_id` | `hold` (`peak` \| `min_max`, the topic's), `reading` (`HoldReading` \| nil: `scale`, `level` (`SpecLevel` \| nil for an RTA), `cal`, `mic_curve`, as the live frame's; nil for a transfer function), `blank_below` (γ² \| nil: the coherence mask a transfer function's band was taken under; nil for a peak hold, which stays when the mask changes). The header stamp is that of the newest result folded in |
| `ir` | `ir_linear`: full_scale, `ir_etc`: db (optional) | `sample_rate_hz`, `t0`, `dt`, `inserted_delay`, `peak` (`IrPeak` {`amplitude`: f64 \| nil, the largest finite absolute sample, nil when every one is zero; `etc`: db \| nil, the highest finite envelope value, nil without an envelope}, of the values as they are decoded from the frame's codes, so a client's dB re the peak has its 0 dB on a point it draws), `stale` (`StaleAge` \| nil: its own average holds audio from before a pause of the signal, one state for the whole response; as the `tf`'s); point i at `t0 + i·dt`, from 42.7 ms before the inserted delay to 85.3 ms after it at every rate (6144 points at 48 kHz, 12288 at 96 kHz). Estimated through a Hann window of its own, the smallest power of two of samples that spans 341 ms, its autocorrelation divided out so a late arrival reads its level; a new one every quarter window (≈ 12 per second), the first one window after a restart. The header stamp is that of the `tf` formed in the same emit (`grid_id` nil); at a transfer's stop the daemon sends a final `ir` under the final `tf`'s stamp (none from a cross-rig transfer whose clocks parted) |
| `rta` | `level`: dbfs or db_spl (band power), `validity`: bitmask | `fraction`, `weighting` (nil only on a math trace: of stored bands whose weighting was not recorded, or without a result), `scale`, `cal`, `mic_curve`, `mic_range` (as `tf`'s), `math` (`MathState` \| nil), `peaks` (`CurvePeaks` \| nil, below), `centre` (`RtaCentre` \| nil, §3.2 *When a column's audio was*) |
| `spec` | `level`: dbfs or db_spl (tone level), dbfs_per_hz or db_spl_per_hz (density; §3.2 *Spectrum level*); smoothed when `smoothing` is set; NaN for no power; on a `log_bins` grid (`fixed`) or a `log` grid (`multi`, §3.2 *Spectrum resolution*): each column the highest level among its bins (tone) or their mean power (density) | `window`, `scale`, `level` (`SpecLevel`), `cal`, `mic_curve`, `mic_range` (as `tf`'s), `smoothing`, `math` (`MathState` \| nil), `bands` (`SpecBands` \| nil), `harmonics` (`SpecHarmonics` \| nil, §3.2 *Harmonics of the generator's sine*), `noise` (`SpecNoise` \| nil, §3.2 *Level over the band*), `peaks` (`CurvePeaks` \| nil, below), `centres` ([`AudioCentre`], §3.2 *When a column's audio was*) |
| `spl` | none (n = 0) | `scale`, `weighting`, `time_weighting`, `peak_weighting`, `level`, `lmax`, `lmin`, `leq`, `lpeak`, `duration`, `cal`, `mic_curve`, `position` (`PositionCorrection` \| nil: included in the levels) |
| `leq` | one column per window of the meter's configuration (`config_rev`), in its order: `leq`: dbfs or db_spl, `elapsed`: seconds, `measured`: seconds, `allowed`: dbfs or db_spl (headroom; NaN without a judged limit or when it cannot recover), `recover`: seconds (to recover at the limit; NaN unless it cannot within the horizon), `least`: dbfs or db_spl (the Leq the window ends at if the rest is silent; the Leq once full), `over_in`: seconds (until a window `ON_COURSE` spends its budget; else NaN), `leq_flags`: bitmask | `scale`, `cal`, `mic_curve`, `horizon`, `logged` (rows logged so far), `run` (`LeqRun` \| nil, §3.2 SPL log), `lcpeak`, `lafmax` (`LeqPeak` \| nil), `position` (`PositionCorrection` \| nil: included in every level) |
| `band_leq` | one column per band window, in configuration order: `leq`: dbfs or db_spl, `limit`: dbfs or db_spl, `allowed`: dbfs or db_spl, `recover`: seconds, `leq_flags`: bitmask | `scale`, `cal`, `mic_curve`, `horizon`, `correction`, `limits_from`, `windows` ([`BandWindowState`]), `predicted` (`PredictedLeq` \| nil); §3.2 *Band meter* |
| `levels` | `peak`: dbfs, `rms`: dbfs, `clip`: bitmask | `channels` (device input per column; length n) |
| `stream_levels` | per input (`len` n): `peak`: dbfs, `rms`: dbfs, `clip`: bitmask, `ppm` (the `ballistic`'s reading; the true peak where VU is chosen but not offered on the input), `true_peak`: dbtp, `max` (highest `ppm` of the chosen ballistic since `levels.reset`), `overs`: count (since `levels.reset`); `ppm` and `max` are dbtp under `true_peak`, `momentary` and `short_term` (each input then reads its true peak) and dbfs under the other ballistics. Per pair (`len` = `pairs`, in its order): `pair_corr`: correlation (f32, −1 … 1 over the rig's window; NaN while a side is under the gate or with no reading yet), `pair_quiet`: side (what is below the gate, 0 none). Per loudness source (`len` = `sources`, in its order): `lufs_m`, `lufs_s`: lufs (momentary, short-term), `lufs_m_max`, `lufs_s_max`: lufs (their maxima since the reset), `lufs_i`: lufs (integrated; NaN for none), `lra`: lu (range; NaN for none), `tp_max`: dbtp (the source's channels' highest true peak since the reset), `loud_s`: seconds (metered time since the reset); below | `channels` (stream channel per column: a device input, or `REMOTE_BASE + slot` for a remote input; length n), `ballistic` (`Ballistic`), `pairs` ([`MeterPair`] {`left`, `right`}: every declared pair whose both inputs are captured), `sources` ([`LoudnessSourceMeta`] {`source`, `since`}, below), `remote` ([`RemoteLevels`] {`channel` (the remote input's stream channel), `state`}, one per remote input among `channels`, in their order). A remote input's column is its rig's own meters, copied from the newest `source_levels` frame that rig sent this one: `peak`, `rms`, `clip`, `ppm`, `true_peak`, `max` and `overs` as that rig carries them, so `max` and `overs` are that rig's, since its own `levels.reset` and against its own threshold (a `levels.reset` here leaves them). `state` is `{type: live, reads, face}` (`reads`: the `Detector` its `ppm` and `max` hold, `true_peak` \| `type1` \| `type2` \| `vu`, which sets their unit, dbtp for `true_peak` and dbfs otherwise, whatever this rig's `ballistic`; `face`: the `MeterFace` that rig's own meters read the input in, `{type: dbfs}` \| `{type: dbu, full_scale}` \| `{type: db_spl, full_scale}` with `full_scale` the dBu or dB SPL of 0 dBFS, for this rig to show the levels in the same unit) or `{type: absent, reason}` (`no_stream`: that rig has no stream open; `not_captured`: its stream does not capture the input; `link_down`; `no_frame`: no `source_levels` frame from it for 1 s), with every level of the column NaN, `overs` 0 and `clip` 0. The meta is static, so a change of `state`, `reads` or `face` goes as a keyframe. Its pairs and loudness are not shown here; the rig's frames come at 15/s, so a value may repeat |
| `preview_levels` | as `stream_levels` | `backend`, `device`, `channels` (device input per column; length n), `inputs` ([PreviewInput] as `stream.preview` declared them), `pairs` ([Pair], as declared: the per-pair arrays follow them), `ballistic`, `sources` (as `stream_levels`; a preview's sources never carry into the stream) |
| `source_levels` | as `stream_levels`, over the rig's own captured inputs (no remote input) | `channels`, `ballistic`, `pairs`, `sources` as `stream_levels`; `reads` (`Detector` per column: what its `ppm` and `max` hold, the `ballistic` where the input reads it, else `true_peak`); `faces` (`MeterFace` per column: what this rig's meters read it in, from its calibration on the stream's device); `sample_rate_hz` (the stream's nominal rate); `mark` (`LevelsMark` \| nil {`sample` (stream sample index of the newest block's first frame), `system_ns` (its capture time on the rig's system clock, ns since the Unix epoch), `breaks` (continuity breaks of the capture so far), `moves` (of those, moves of the capture stamps against the frame count the rig's own watch flagged: it tells one seconds after it, so marks sent meanwhile were stamped on the line from before the move, so a long rate fit over marks from before this count changed reads a rate that is not there)}; nil while the rig stamps no capture times or its stamp clock is not yet mapped onto system time). Per frame: `mark`. Sent at its own cadence (15 frames/s), not the meters' |
| `stream_gonio` | `gonio_x`, `gonio_y`: gonio_unit — every pair's 256 points in turn (n = 256 × pairs), `x = (r − l)/√2`, `y = (l + r)/√2` divided by the pair's auto gain (a mono signal is a vertical line, a left-only one leans left), one pair drawn from a random position in each of 256 bins of the frame's samples | `pairs` ([`GonioPairMeta`] {`left`, `right`, `gain_dbfs`: the auto gain, dBFS of the pair magnitude `√(l² + r²)`}) |
| `preview_gonio` | as `stream_gonio`, for the previewed device's declared pairs | as `stream_gonio` |
| `timing` | none | `status` (TimingStatus), `window` {capture_start, offset, psr, loopback, stimulus} |
| `ka` | none | `rev`, `daemon_wall_ns`, `timing` (TimingState), `generator` {armed, firing} (`armed` and `firing` of any generator, `firing` also while a detection burst plays), `health` (`DaemonHealth`, below) |

A `tf`'s `group_delay` is `−dφ/dω` of its own columns, before any display edit: per column
the slope of a least-squares line through the unwrapped `phase` within `1/(2b)` octave of
it (and at least its two neighbours), each column weighted by `γ²/(1 − γ²)`. `1/b` octave
is 1/12, or the bandwidth of a `magnitude_phase` `smoothing` where that is wider. A
column with a non-zero `validity` or a non-finite value takes no part and has none (NaN);
one that is `THINNED` alone inside an `unresolved` range is left out before neighbours are
counted; NaN too with fewer than three columns to fit. It is computed from the values as
the frame carries them. The array comes and goes with the subscriptions of every client,
so a client may receive it unasked. Subscribing re-sends the newest `tf`, a stopped
measurement's too, as a keyframe with the array and an unchanged `seq`: such a keyframe
replaces the one held. `trace.get`'s `group_delay_s` (§3.2 *Traces*) is the same
calculation.

A `tf`'s `phase_turns` unwraps its `phase`: the whole turns to add to each column so that
every step to the last column with a phase lies in (−180°, 180°], the first column's phase
wrapped into it. A column with a non-zero `validity` or a non-finite value takes no part and
repeats the turns before it; the coherence mask does not count. On the wire each element is
what the column gains on the one before it, the first on 0; their running sum is the turns.
It comes and goes with its subscriptions and re-sends the newest `tf` as `group_delay` does.
`trace.get` gives the turns themselves.

`coherence` (`MedianCoherence` {`median`: f64 \| nil}, on `tf` while any client subscribes
`tf/<meas>/median_coherence`, else nil) is the median γ² of the frame's own `coh` over the
columns that say something about the stimulus: all but those whose `validity` has `THINNED`,
`OUT_OF_BAND`, `SETTLING`, `NO_REFERENCE`, `PROTECTED`, `INSUFFICIENT_RESOLUTION`,
`ABOVE_NYQUIST` or `FEW_OPERANDS`. A column without a value counts as 0, the median of an even
count is the mean of the middle two, and `median` is nil when no column is judged. It re-sends
the newest `tf` as `group_delay` does.

`peaks` (`CurvePeaks`, on `tf`, `spec` and `rta` while any client subscribes
`curve/<meas>/peaks`, else nil) are the marked peaks and dips of the frame's own `mag` or
`level`: `max` and `min`, at most 5 each, every one `[freq, column]` (`freq` Hz: the vertex of
the parabola through the column and its neighbours; the column's own on an `rta` and inside a
`spec`'s `unresolved` ranges), and `comb` (Hz \| nil): on a `tf`, the spacing of four or more
neighbouring dips evenly spaced within 10 %. The level is the array's at `column`. A peak
stands out by at least 6 dB (its topographic prominence) and is the highest within 1/6
octave; a dip is the same upside down. A `tf`'s columns of a γ² below the measurement's
coherence mask hold none, nor do columns with a non-zero `validity`; one that is `THINNED`
alone inside an `unresolved` range is left out before neighbours are counted. From frame to
frame a marked peak keeps its mark until another beats it by 3 dB, and its place in the list
until one below it is more than 1 dB higher; the marks start afresh with the subscription and,
on `spec` and `rta`, with another scale, calibration or mic curve. A mask changed while no
new result comes re-sends the newest frame with its peaks read again and an unchanged `seq`.

A loudness source's readings (BS.1770-5 / EBU Tech 3341 and 3342;
docs/design/programme-meter.md §6.1), its column in the per-source arrays: `lufs_m` and
`lufs_s` (the last 400 ms and 3 s; −∞ on silence and until a window lies wholly after the
source's start or a capture discontinuity), `lufs_i` (gated, since the reset; NaN until a
block passes the −70 LUFS gate), `lra` (the loudness range; NaN until a short-term value
passes its gate; settling while `loud_s` < 60 s), `lufs_m_max`, `lufs_s_max` (−∞ until the
first window after the reset), `tp_max` (the source's channels; −∞ until the first metered
block), `loud_s` (s of metered samples since the reset, gaps excluded: what settling reads,
independent of the wall clock). `LoudnessSourceMeta`: `source` (`LoudnessSource`:
{`type`: `pair`, `left`, `right`} or {`type`: `input`, `channel`}; zero-based device
inputs) and `since` (WallNs: the daemon clock at the reset, for display only; a reset moves
it, so that frame goes as a keyframe). Sources: every
declared pair with both inputs captured and line or digital (stereo, weights 1, 1), then
every captured line or digital input in no pair (weight 1, ascending by channel); none for
a mic input, nor for a pair input whose partner is not captured, nor at a sample rate
outside 44.1 … 192 kHz or not a multiple of 100 Hz. A change of kinds or pairs drops the
sources that changed; new ones start afresh. Nothing is persisted.

`DaemonHealth`: `host` (the daemon's host name as a DNS label, so a client on another
machine names where the figures come from), `cpu` (f64 \| nil: whole-host CPU use over about
the last second, every process on every core, as a share of capacity, 1.0 = every core
busy; nil until sampled twice), `memory` (u64 \| nil: bytes the daemon itself holds, its private
pages: Linux's `RssAnon`, so neither the audio server's shared memory nor the program file is in
it; nil where the system states no such figure, as on every other platform), `audio` (`AudioHealth` \| nil: nil with no stream open).
`AudioHealth`: `load`, `peak` (f64 \| nil: the mean, and the largest single-callback, share
of the block period the daemon's own audio callback took over about the last second;
1.0 = the whole period), `xruns` (u64: xruns the backend reported since the stream opened). The load is
the daemon's callback only, not the whole audio graph (other JACK clients, the driver); a
load is nil when no callback was timed over its span (a replay).
Then the other threads that must keep pace with the audio, each measured on its own (one
saturated thread loses audio however idle the host): `fanout` (`ThreadLoad` \| nil: the
fan-out thread, which pops every block and hands it to the jobs, the stream meters and
other rigs, and handles control messages between hand-offs; its peak is the longest pass,
wake to hand-off done, as a share of its hand-off cadence (the device period while it
hands off every period, else its hand-off period; wakes moved inside a cadence onto a
block's end are not judged on their own, so the peak is a lower bound there and a missed
one adds no late hand-off, while the busy share stays right); nil when it ran no
pass over the span, as while a device stream is reopened), `jobs` (`ThreadLoad` \| nil: the
busiest job thread's busy share, and the longest pass of any job as a share of the audio
that pass took in; nil when no job ran a pass), `queue` (f64 \| nil: the fullest job queue
over about the last second as a share of the audio a job may have queued, 1.0 = it loses
blocks; nil when no queue that can lose blocks was handed audio: no job, or on a replay
only its own jobs, which the fan-out waits for rather than letting them lose blocks),
`busiest` (`Busiest` \| nil: the largest of `load`, `fanout.load`, `jobs.load` and `queue`
— the stream's DSP figure — named; a share that is not a finite number wins; on a tie the
first in that order), `lost_blocks` (u64:
device blocks a job did not receive since the stream opened, summed over the jobs: its
queue was full, so it saw a gap and restarted its averages), `dropped_blocks` (u64: capture
blocks since the stream opened that this rig's capture ring dropped because the fan-out did
not take them in time: the audio is gone for every consumer, each of which sees a
discontinuity; the host reports no xrun for these), `late_handoffs` (u64:
hand-offs since the stream opened that finished after the next one at the cadence was due:
a slow pass, or a wake a whole cadence late), `discontinuities` (u64: capture discontinuities
since the stream opened that no other figure has), `last_discontinuity` (WallNs \| nil: when the
last of them was captured; nil with none).
One break of the capture is counted once, under the figure that says most of it: `xruns` when
the host reported one, in the block that breaks or in the one after it (the report may come one
block late); `dropped_blocks` when this rig's capture ring dropped the block; `moves` of the
clocks' `stamp_watch` when only the capture stamps moved; `discontinuities` for what is left: the
device's frame count jumped, its configuration changed or one of its callbacks was too large to
take. `lost_blocks` is apart from all of these: a job missed audio that was captured. The daemon's
log writes *capture discontinuity* for every break the backend flags, xruns and dropped blocks
included, with the flags beside it. In a replay the recorded breaks are all in `discontinuities`:
its host reports none. A pass's busy time counts in the span it
falls in, so a pass longer than a span is busy in each.
`ThreadLoad`: `load` (f64: busy time over wall time, over about the last second, at most 1.0),
`peak` (f64 \| nil: the longest single pass over the same span as a share of its budget,
as each field states it; nil when no pass had one). `Busiest`: `owner` (`LoadOwner`:
`callback` \| `fanout` \| `job` \| `queue`), `share` (f64).

`cal` is a `CalStatus` (§3.2, calibration); `mic_curve` says the mic curve was applied:
subtracted from `mag` (tf, measurement input only; phase untouched) or `level` (spec per
bin, rta per band as a log-frequency power average), or, for `spl`, run as a minimum-phase
filter before frequency weighting — never on `lpeak`, which stays uncorrected. In dB SPL
`lpeak` is the level of the peak pressure (IEC 61672-1), 3.01 dB over a sine's RMS level; in
dBFS it is 0 at a full-scale sine's peak, as every dBFS peak of `levels`.

`MathState`: `operands` [{`operand`: `Operand`, `status`: `OperandStatus`}], one per operand
of the expression in its order, `quantity` (`operands`: the values are the operands' own
quantity; `level_difference`: one level less another, the `subtract` of spectra or RTA bands,
or any expression with a stored level difference in it, in dB whatever `scale`, `level` and the array's unit name: those are the operands'), and `phase`: `PhaseBasis` (`shared_time_base`: the phase
keeps the operands' relative arrival, referred to `delay`; `own_alignments`: of each operand
as aligned by its own delay, no shared time base; `no_phase`). `OperandStatus` (tagged by
`type`): `included` (went into this frame), `stopped` (not running), `settling` (running
without a usable result: no valid column yet, or no answer in time), `refused`
{`protection`: the operand's fault flags among `CLIP`, `NO_REFERENCE`, `CHECK_ROUTING`,
`NO_SIGNAL`}, `mismatch` (does not combine with the others: another level
scale, RTA weighting (one not recorded differs from any recorded, and combines with another not recorded), spectrum level (`tone` / `density`), grid
or time base). A math trace's own `protection` is always 0: its operands' faults are in their
statuses. `align` (`AlignState` \| nil, an `align` expression's): `outcome` (tagged by
`type`) `fit` {`fit`: `AlignFit`} or `no_fit` {`why`: `AlignNoFit`, tagged by `type`:
`few_operands`, `few_columns` {`found`}, `no_weight`}. `AlignFit`: `best`,
`other_polarity` (\| nil), `runner_up` (\| nil: another delay of the same polarity whose
score is within 0.1 of the best — the band is too narrow to tell), `before`, `after`
(`Summation` {`mean_db`, `worst_db`}: `20·lg(|A+B|/(|A|+|B|))` in the band, its weighted
mean and minimum, before and after the suggestion) and `columns`. `AlignCandidate`:
`delay` (Seconds ≥ 0), `delayed` (`a` \| `b`: the one to delay), `inverted` (its polarity
flipped), `residual_deg` (weighted RMS of the remaining phase difference) and `score`
(weighted mean cosine of it, −1 … 1). `range` (`RangeSpread` \| nil; a transfer average's,
nil for every other expression and for level averages; `docs/design/spatial-walk.md` §10),
tagged by `type`: `too_few` (fewer than 3 positions went in: no band), `envelope`
{`positions`} (3 … 5: lowest to highest level per column) or `percentiles` {`positions`}
(6 on: the 10th to 90th percentile, linear between order statistics at rank `p·(n − 1)`).
Its frame's `range_lo` / `range_hi` arrays are the band's edges, dB, NaN where any included
operand has no level or the average has none, display-smoothed as the curve is, coded as
offsets from the same column's `mag` (`i16_mag_offset`, §5.2);
`range_coh` is the lowest γ² among the included operands that have one (NaN: none has), in
hundredths rounded down (`u8`):
a client leaves a column out of the band where that is below its coherence mask, as it
would blank a single curve there. Live only: a capture of the average keeps no band. A spectrum math result's live frame gathers its bins into display columns like a
spectrum's, each the highest value among its bins (a level difference: the largest in the
column; for a density result the mean power, as a density spectrum's, a difference's the mean
of its bins' power ratios); its capture keeps
every bin. Its `level` is its operands'.

The unit of `level` must match `meta.scale`. A required array missing, an array listed
twice or one that does not belong to the kind refuses the frame.

### 5.5 Bitmasks

Undefined bits refuse the frame.

`validity` (0 = valid): `THINNED` 1, `OUT_OF_BAND` 2, `SETTLING` 4, `NO_REFERENCE` 8,
`NO_MEASUREMENT` 16, `PROTECTED` 32, `BELOW_FLOOR` 64, `INSUFFICIENT_RESOLUTION` 128,
`ABOVE_NYQUIST` 256, `FEW_OPERANDS` 512 (a math trace without the usable operands its
expression needs). An RTA band is `SETTLING`, its level NaN, until its filter has filled after
a start or a gap in the audio (three of its delays); its average begins there.

`protection`: `NO_REFERENCE` 1, `NO_SIGNAL` 2, `CLIP` 4, `WEAK_REFERENCE` 8,
`DISCONTINUITY` 16 (averages restarted after a stream gap), `CHECK_ROUTING` 32 (reference
and measurement identical or near-perfectly correlated at zero lag, or reference silent while
the measurement has signal: the inputs look mis-patched).

`clip`: `CLIP` 1 (clipped in this interval), `HELD` 2 (indicator held).

`leq_flags`: `LIMIT` 1 (the window has a limit), `JUDGED` 2 (and it is judged: dB SPL),
`NEAR` 4, `OVER` 8, `CANNOT_RECOVER` 16, `INCOMPLETE` 32 (part of the window not
measured), `ON_COURSE` 64 (filling, with `NEAR`: the Leq so far above the limit),
`CANT_TELL` 128 (a band window whose day or night limit cannot be told: the time of day is
not known). The judgement is `no_limit` without `LIMIT`, `cant_tell` with `LIMIT` and
`CANT_TELL`, `not_calibrated` with `LIMIT` but not `JUDGED`, else `over`, `near` or `ok`.

### 5.6 Bounds (checked before decoding)

In order: 2 parts; total ≤ 2 MiB; topic valid; `v` and `form` (read on their own); the
header parsed from at most its first 8192 bytes (≤ 8192 bytes); then for a keyframe: `n` ≤ 65536, ≤ 20 arrays, every `len` ≤ 65536 and equal to
the count its array belongs to (`n`, the metadata's pairs or its sources, §5.3), payload
bytes after the header exactly when arrays are listed, the payload inflating to exactly
Σ `len` × element size plus one byte per `bfp16` array (inflation stops there: a
payload that would inflate further is refused, so it cannot be a decompression bomb),
`kind` = the topic's kind (§5.1) = `meta` key, then the per-kind array schema (each array's `elem` as fixed by
its name), `crc`, undefined `u16` codes, `bfp16` exponents and bitmask bits. A delta's
payload is sized by its base: applied, it inflates to exactly the base's codes' size, then
`crc`. A malformed frame is dropped and counted by the client; decoders never panic.

### 5.7 Sizes

Measured on the fake rig (`crates/ac2d/tests/wire_size.rs`, noisy high bands, so dearer
than most real curves); bytes include topic, header and payload, not the transport. The
`spec` rows are at `fixed` resolution:

| frame | as f32 arrays | keyframe | delta |
|---|---|---|---|
| `tf`, 720 columns | | ≈ 2 700 B (header ≈ 180 B) | ≈ 1 350 B |
| `tf`, 720 columns, with its `group_delay` | | ≈ 5 000 B | ≈ 3 450 B |
| `tf`, 720 columns, with its `peaks`; and `phase_turns` | | ≈ 2 950 B; 3 000 B | ≈ 1 550 B; 1 550 B |
| `tf` power average with its range band | | ≈ 4 440 B | ≈ 2 800 B |
| `spec`, 65 536 points (897 columns) | 3 696 B | ≈ 1 590 B | ≈ 1 430 B |
| `spec`, 65 536 points, with its `peaks` | | ≈ 1 750 B | ≈ 1 600 B |
| `spec`, 4 096 points (513 columns) | 2 161 B | ≈ 1 025 B | ≈ 930 B |
| `hold` `peak` of the `tf`, and of the two `spec` above | | ≈ 850 B; 1 480 B, 910 B | ≈ 80 B; 200 B, 80 B |
| `hold` `min_max` of the same | | ≈ 1 600 B; 2 910 B, 1 810 B | ≈ 110 B; 400 B, 100 B |
| `rta`, 1/3 octave (30 bands) | 368 B | ≈ 218 B | ≈ 116 B |
| `band_leq` (11 windows), `leq` (5) | 988 B, 467 B | ≈ 832 B, 379 B | |
| `ir`, 6 144 points at 48 kHz (`ir_linear`, `ir_etc`) | 49 280 B | ≈ 19 500 B | ≈ 18 800 B |
| `ir`, 12 288 points at 96 kHz | 98 432 B | ≈ 38 300 B | ≈ 37 300 B |
| `spl` (no arrays) | 138 B | ≈ 141 B | ≈ 85 B |
| `stream_levels`, 4 inputs, no pairs | | ≈ 477 B | ≈ 87 B |
| `stream_levels`, 8 inputs, 3 pairs, 5 loudness sources | 853 B | ≈ 687 B | ≈ 149 B |
| `source_levels`, as above, with its `mark` | 871 B | ≈ 706 B | ≈ 166 B |
| `stream_gonio`, 3 pairs | 1 565 B | ≈ 1 573 B | ≈ 1 468 B |

The "as f32 arrays" column of the meter rows is what each frame would cost as a keyframe
with its readings in the metadata. With the 500 ms keyframe interval (§5.2)
`stream_levels` of 8 inputs is ≈ 185 B per frame on average (≈ 5.6 kB/s at 30 frames/s),
`source_levels` ≈ 234 B (≈ 3.5 kB/s at its 15 frames/s);
`stream_gonio` (noise: points barely repeat) ≈ 44 kB/s. A rig link carrying another rig's
`source_levels` thus needs ≈ 28 kbit/s per rig.

A `bins` stage frame (§5.4) holds at most 0.45 × 4 096 = 1 843 bins, whatever the rate or
LF window (every stage's window is 4 096 points of its own rate), in three 2-byte arrays:
stage 0 at 48 kHz is 1 756 bins, 10 536 B of codes before compression.

A `tf` stream goes out at its analysis hop (≈ 26 frames/s at 48 kHz, whatever the publish
rate), a math trace's whenever an operand changes (up to the publish rate), a default
`spec` with each new spectrum (every `n/8` samples: ≈ 6 per second at 65 536 points),
re-sent every 0.25 s of audio while nothing changes. About 7 % of a `tf` stream's frames go
as keyframes. A `hold` goes out only when a level in it moved: over steady noise the two
holds of that `tf` and of those two `spec` together are ≈ 33 kB/s (≈ 0.26 Mbit/s) beside
their ≈ 109 kB/s of curves. A session of three transfer functions
and their average, three default spectra and a 4 096-point one, a 1/3-octave RTA, two SPL
meters with band meters and the input meters is ≈ 2.2 Mbit/s at 30 fps and ≈ 2.4 Mbit/s at
60 fps (3.7 with keyframes only; the input meters of four inputs ≈ 27 kbit/s of it); a pane
in its IR view adds `ir` at ≈ 12 frames/s, ≈ 4.0 Mbit/s in all at 30 fps and ≈ 4.2 at
60 fps. Encoding and decoding a 720-column `tf`
frame take ≈ 88 and 25 µs on a desktop core.

### 5.8 Flow control

The data socket is a ROUTER on the daemon and one DEALER per client connection. The
client never sets a routing id: libzmq gives every connection its own, so a reconnect is a
new connection, whose subscriptions bring keyframes. Under CURVE the data ROUTER is
authenticated by the same ZAP handler as ctrl.

Client → daemon, one part, a msgpack map `{v, msg}` with `msg` tagged by `type`:

| `type` | fields | meaning |
|---|---|---|
| `window` | `bytes: u32` | the frame bytes this connection takes in flight, clamped to 20 KiB … 256 KiB; 64 KiB until stated |
| `subscribe` | `sub: string` | receive a topic or prefix (§5.1); its topics' newest frames come at once, as keyframes; repeating a held subscription changes nothing |
| `unsubscribe` | `sub: string` | stop receiving it |
| `keyframe` | `topic: Topic` | the next frame of the topic to this connection goes as a keyframe (a chain broke, §5.2); one request per 250 ms is honoured |
| `credit` | `bytes: u32`, `events: u32` | read since the last credit: frame bytes, each frame at least 64, and messages outside the window |

`v` ≠ the daemon's version: the message is dropped. A client sends `window` and its
subscriptions when it connects and again after every reconnect (a completed handshake).

Daemon → client: frames (§5.2), `[evt][event]`, `[ka][frame]` and notices
`[flow][msgpack {v, msg: {type, …}}]`:

| notice | meaning |
|---|---|
| `resync_required` | events were dropped past the event bound: take a new `state.snapshot` (§4.3) |
| `rejoin` | the daemon holds nothing for this connection (it was dropped as stalled): send `window` and every subscription again |
| `network_off` | the rig's network was turned off (`server.network`): this connection is closed next, sent to network connections only; reconnecting is pointless until it is turned on |
| `refused` | `reason: {kind, …}`: the daemon refused this connection and serves it nothing (below); sent once per refused connection, never to one that did not pass CURVE and ZAP. `kind` `too_many_connections`, `limit: u8`: its network key already holds `limit` live data connections |

Credit:

- **Frames** are charged their bytes, every part, at least 64. The daemon keeps at most
  the window in flight to a connection; a frame larger than the window goes alone. A frame
  that waits for credit is replaced by its topic's newer one, so credit buys the newest
  frame of each topic, never a backlog: on a link of rate R a connection's standing delay
  is at most window ÷ R, plus its turn in the rotation.
- **Rotation.** A connection with credit is sent its topics with a new frame in turn,
  one frame each, from where its last round stopped, each topic at most at the publish
  rate.
- **Events, keepalives, notices** go at once, outside the window: an event can be neither
  replaced nor dropped, and a keepalive must reach a connection whose window frames fill.
  At most 256 are unacknowledged per connection, and at most 4 MiB of them; past either
  its events are dropped and, once it has room again, the first thing it is sent is
  `resync_required`.
- **Credit on receipt.** A client credits every message it reads, frame or not, whether
  or not it uses it (a refused delta consumed link all the same), at least once per read
  burst and whenever half the window is owed.

A connection is dropped (its subscriptions and chains with it) when a send to it fails
because its connection is gone, or when it holds unacknowledged messages and has sent
nothing for 60 s, or when it holds more than 4096 subscriptions, or when its network key
opens a ninth data connection while that one has said nothing for 5 s (a key holds at most
8); one heard from again after that is sent `rejoin`. A ninth connection while all 8 of its
key's have been heard from within 5 s is refused: the daemon keeps no state for it, sends it
`refused` (`too_many_connections`, `limit` 8) once and nothing else, and its next `window`
(after 3 s of silence) is weighed again. The daemon remembers the last 64 connections it told,
so a refused one that keeps asking is not told again. `rejoin` comes only
after the connection sends something, so a client watches for the completed handshake
(ZMQ socket monitor) and sends `window` and its subscriptions on every reconnect, and also
after 3 s with nothing read on its data connection (every connection is sent at least a
`ka` a second): a reconnect the monitor did not report is caught that way. The data
port is ctrl + 1 (§9).

### 5.9 Raw capture frames (`audio/<channel>`)

An `audio/<channel>` frame is three parts, `[topic][msgpack header][f32 LE samples]`, one
per device block of that channel, never deflated. The header is a msgpack map (it has no
`form`): {`v`, `start_sample` (the source rig's sample index of the first frame),
`frames` (≤ 65536), `flags` (u8: `xrun` 1, the source's backend reported an xrun before
the block; `gap` 2, the block does not continue the one before on the source rig;
`stamps_moved` 4, with `gap`: the break is the source's capture stamps moving against its frame
count, declared some seconds after the move began, no frames known lost (a relation tracking
the source treats it as the source's own move, as a move of this rig's own stamps: a step
hold begun within 5 s before it ends, a step counted from within 5 s after it is not
declared); `stamps_moved` without `gap` and other bits refused), `capture_ns` (u64 \| nil: the capture stamp of the first frame on the
source's stamp clock, which its `clocks.stamp_map` puts on system time),
`capture_system_ns` (u64 \| nil: the same capture on the source's system clock through its
live stamp line, which a taker's clock servo steers by; nil without capture stamps or a line
yet), `sample_rate_hz`,
`incarnation` (`StreamIncarnation`)}.

Bounds, checked before decoding: three parts; total ≤ 2 MiB; topic valid; header
≤ 8192 bytes, `v` read on its own first; `frames` ≤ 65536; body exactly `frames` × 4
bytes.

Audio is charged to the same byte window as other frames (§5.8: its bytes, every part, at
least 64). Each admitted rig has a FIFO of its own, so a slow rig never holds back the
others. Its frames are never conflated: the FIFO holds up to the window, and past it the
oldest frames are dropped and counted. A frame larger than the window goes alone. The
receiver sees a loss as a jump in `start_sample`.

A rig's `source/levels` frames are charged to the same window as any topic's frames, outside
the audio FIFO: one waiting for credit is replaced by a newer one. The rig's link returns
credit for them as for audio.

## 6. Grids

A `grid_id` always names the same `GridDef` (it is a content hash, below). `grid.get(grid_id)`
answers the ids this daemon incarnation has published, else `not_found`:

- `{type: "log", ppo, k_min, k_max}`: columns `1000 · 2^(k/ppo)` Hz, `k = k_min…k_max`.
- `{type: "iec_bands", fraction, centres: [Hz]}`: exact IEC mid-band frequencies.
- `{type: "linear", fs, n}`: FFT bins `k · fs / n`, `k = 0…n/2`.
- `{type: "log_bins", fs, n, ppo}`: the bins of an `n`-point FFT at `fs` gathered into
  display columns (the live `spec` frame; the daemon uses `ppo` 96). With `df = fs / n`
  and `r = 2^(1/ppo)`: bins `k < K = ceil(1 / (r − 1))` are one column each (centre
  `k · df`, edges `(k ± ½)·df`, the lowest clamped at 0); from `e = (K − ½)·df` on, a
  column spans `[e, e·r^j)` for the smallest `j ≥ 1` whose span holds at least one bin
  centre not yet taken (`j = 1` except for rounding), holds the bins `k` with `k · df` in
  it, and is centred at the geometric mean of its edges; the last column ends at
  `(n/2 + ½)·df`. Every bin is in exactly one column. 65 536 points at 48 kHz: 897
  columns for 32 769 bins.

`grid_id` = FNV-1a 64 (offset 0xcbf29ce484222325, prime 0x100000001b3) over canonical
bytes: tag byte (1 log, 2 iec_bands, 3 linear, 4 log_bins), then little-endian fields —
log: `ppo` u32, `k_min` i32, `k_max` i32; iec_bands: band designator b u32 (1, 3, 6, 12,
24), centre count u32, each centre f64; linear: `fs` f64, `n` u32; log_bins: `fs` f64, `n`
u32, `ppo` u32. Example (an example grid, not the transfer grid): log 48/−240/239
(480 columns) = `0x79ec3d16ae0e94d0`.

## 7. Files

What a daemon reads of each artefact; any other version is refused:

| artefact | versions read |
|---|---|
| trace CSV (§7.1) | `v1` … `v7` |
| session directory (§7.2) | manifest version 50 only |
| raw capture sidecar (§7.5) | version 13 only; the protocol types it holds must still decode |
| SPL log (§7.4) | `v3` only |
| band log (§7.4) | `v2` only |
| log high-water mark (§7.4) | version 1 only; any other is a missing mark |
| `file.salvage` | `traces/*.csv` of a session (each as a trace CSV above), and `spl/*.csv` with their band logs and marks (each as the log versions above) |

### 7.1 Trace text (`trace.import` / `trace.export`)

**ac2 CSV** (`ac2_csv`, what `trace.export` writes): the first line is exactly
`# ac2 trace export v7` (any other version is `bad_header`, the message naming the file's version and the one this build reads); then
`# key: value` lines with every metadata field (`name`, `kind` (a captured level difference:
`spectrum level difference dB (operands dBFS)`, `rta level …`), `source`, `time_base`,
`delay_ms`, `delay_nudge_ms`, `polarity`, `offset_db`, `smoothing` (display only, not
applied; of a spectrum captured with the generator's tones read, `generator's tones
unsmoothed, rest 1/6 octave, …`), `depth`, `lf_window`, `cal`, `mic` (`name (curve: <label>, …; file …, hash …)`: in the
columns for a capture with a curve, or applied after capture as a display edit, not in the
columns), `mic_curve` (the
JSON `TraceMicCurve`, only when one is applied after capture), `created_ns`, `note`, `grid`
as the JSON `GridDef`); a sweep trace adds `sweep_info` (the JSON `SweepInfo`),
`sweep_ir` (JSON `{t0, dt, points}`), `sweep_unresolved` (the JSON `SweepUnresolved`) and
`room_metrics` (the JSON `RoomAcoustics`); a transfer
trace with an impulse response adds `transfer_ir` (JSON `{sample_rate_hz, t0, dt, points}`), and one with a stale part
`stale_at_capture` (the JSON `StaleCapture`, which the import keeps); a captured
spectrum adds `spectrum` (the JSON `SpectrumCapture`, what the import reads; one without
`tones`, which files written before protocol 144 lack, reads as having none, and the A-weighted
level those may hold is dropped), and for
reading `analysis` (`Blackman-Harris window · FIFO 32 frames · 65536 pt`) and, with band
levels, `band_level` (`20–20000 Hz -107.8 dBFS`, a level at
the reading's floor `below floor`, or `… settling`). Then the
header
`freq_hz,mag_db[,phase_deg][,coherence]` and one row per grid column; a sweep trace
(`kind: sweep`) adds `h2_db,h2_floor_db,…,h5_db,h5_floor_db,thd_db,thd_floor_db` after
`phase_deg` (dB re the fundamental at the row's fundamental frequency), then the reference's
own `ref_h2_db,ref_h2_floor_db,…,ref_h5_db,ref_h5_floor_db`, and after the
frequency rows its impulse response: a line beginning `# impulse response:` (the section
header: the frequency rows end before it, and it is the only line of the file that begins
so), then the header `t_s,linear,etc_db` and `points` rows
(`t_s` = `t0 + i·dt`, for reading; a transfer trace's impulse response is the same table,
`t_s` re its `delay_ms`), then the room parameters as comment lines for reading
(`# band_hz,edt_s,t20_s,t30_s,c50_db,c80_db,d50,decay_range_db,curvature_pct,onset_s,
truncation_s`, one per band, broadband first; a refused value reads `refused:<why>`).
Values are written in their shortest exact form and gaps
as `nan`, so an export re-imports bit for bit onto the grid named in its header. Import
reads `name`, `kind`, `grid`, `delay_ms` and, for a sweep, `sweep_info`, `sweep_ir`,
`room_metrics`, the distortion columns and the impulse response, for a transfer trace
`transfer_ir` and its impulse response (`sweep_ir` on another kind than `sweep`, or
`transfer_ir` on another than `transfer`, is `bad_header`; as a target, nothing of it is
kept); a sweep without its `sweep_info`, `sweep_ir`, impulse response or distortion
columns is `bad_header`.

A dynamics trace (`kind: dynamics`) has no frequency rows: after the common header lines
(without `grid`) come `# dynamics_info:` (the JSON `DynamicsInfo`), `# dynamics_inputs:`
(JSON [{`input`, `name`, `delay`, `g0`}], the last two `null` for an input without signal), then the step table announced by
`# dynamics_steps: {"rows":n}` with the header
`input,step,level_dbfs,burst_s,rest_s,recovered,gr_end_db,gr_settled_db,settled,
attack_tau_s,attack_2db_s,settle_0_5db_s,overshoot_db,overshoot_t_s,overshoot_ref_db,
release_tau_s,recovery_2db_s,recovery_0_5db_s`, then `<w>_h2_db…<w>_h5_db,<w>_thd_db` for
`w` = `attack`, `settled`, `release`, `rest`, then
`thump_start_peak_db,thump_start_rms_db,thump_end_peak_db,thump_end_rms_db,drift_db`; then the
envelopes announced by `# dynamics_envelopes: {"rows":m}` with the header
`input,step,edge,t_s,gr_db,h2_db,h3_db,h4_db,h5_db,thd_db` (a table without the last column
is a run stored before it, and is written so again). Inputs and steps are 1-based; a time cell
reads seconds, `within_period`, `cant_tell` or `no_gain_reduction`, a level cell dB,
`below_floor` or `cant_tell`; `gr_end_db` and `drift_db` read `no_signal` where the input held
no carrier; envelope gaps read `nan`. Import restores the trace exactly.
Import takes at most 6 144 000 envelope rows (128 steps × 8 inputs × 6000 points), its own
cap in place of the 65536-row table cap, in a file of at most 512 MiB.

**Analyzer text** (`analyzer_text`): columns separated by `,`, `;` (decimal commas
allowed), tabs or spaces; UTF-8 or Latin-1; comment lines starting with `#`, `*`, `;`,
`%`, `!` or `//`; non-numeric lines before the first data row are headers, and a header
naming the columns maps them (freq; mag / SPL / dB / level; phase / deg; coh), otherwise
columns are `freq mag [phase] [coherence]`. Coherence where most values exceed 1 is read as
percent. Frequencies must be positive (0 Hz allowed as the first row) and strictly
ascending, every data row must have the first row's column count, and at least two rows
need a magnitude. `auto` picks ac2 CSV when the first line starts with
`# ac2 trace export`.

### 7.2 Session directory (`file.save` / `file.load`)

```
<dir>/session.json           manifest
<dir>/traces/<id>-<hash>.csv one ac2 CSV per trace (a sweep's whole data included)
<dir>/spl/<name>.csv         one SPL log per SPL meter (§7.4)
<dir>/spl/<name>.bands.csv   its band log, when the meter's band meter logged (§7.4)
<dir>/spl/<name>.csv.mark    the SPL log's high-water mark (§7.4)
```

`session.json`: `{format: "ac2-session", version: 54, saved_at, measurements:
[{id, config: MeasConfig, running, delay: {applied, nudged, tracking} | null, colour:
ColourFamily | null, layout: PaneLayout | null, offset: Db, polarity: Polarity,
coherence_mask: f64 | null, phase_reference: CurveRef | null, visible: bool, eq: [EqSet], next_run: u32}], spl_logs:
[{meas, file, bands: file | null}], traces: [{meta: TraceMeta, grid: GridDef, file, mic_curve_points: [[Hz,
dB]] | null, crosstalk_mic_points: [[[Hz, dB]] | null]}], walks: [WalkState], plans: [PlanSpec], remote_inputs: [RemoteInput]}` (JSON, field names as in this
document; `plans` are the session's copies of the plans its walks walk; `remote_inputs` are
the other rigs' inputs the session took, by slot; `mic_curve_points` are the points of
`meta.mic_curve`, a curve applied after capture, and `crosstalk_mic_points` those of each
crosstalk input's `mic_curve`, empty when none has one; `next_run` is the number the
measurement's next sweep or dynamics run takes: past every run it made, deleted ones
included, never lowered, so a run number never names two runs). A trace
file is named by its trace id and a 64-bit FNV-1a hash of its content, so it never changes
once written. A save writes the trace files that are not there yet, then replaces
`session.json` atomically (temporary file + rename), then removes the files no manifest
names: a reader sees the old session or the new one, never a mix. An SPL log's
unterminated last line (an append cut short, §7.3) is not read and is not an error.
`format` and `version` are read first. A manifest from the floor (the session format the hosts
last ran, `ac2_traces::session::FLOOR`) up to the version before this build's is upgraded as
it is read and then checked like a current one; at `file.load` of a folder its original is
first copied beside it as `session.json.v<N>` (never replaced; one that cannot be copied
refuses the load). Any other version is refused (`file.salvage` recovers the traces). Trace files hold the unsmoothed
columns; each trace's display smoothing is its `meta.edit.smoothing`. A directory that
holds other files is never written into.

A session archive (`.ac2session`) is that directory as a gzip-compressed POSIX tar, the
entries at their relative paths (`session.json`, `traces/…`, `spl/…`), regular files only.
A file set aside in place (`<name>.damaged-<time>`, `<name>.v<N>-<time>`) stays on the
disk it was set aside on: it is not packed, and an archive that holds one is refused.

### 7.3 Autosave

A daemon started with an autosave directory (`ac2d` by default: `autosave` in the data
directory; `--autosave <dir>`, `--no-autosave`) writes the measurements and traces there in
the §7.2 format whenever they change: after 1.5 s without further changes, at most 10 s
after the first unwritten one, off the control thread, and once more at shutdown. A write
that would not change what is on disk is skipped. `<dir>` is updated in place: a write adds
only the trace files not there yet, renames `session.json` to `session.prev.json` (the
backup) and puts the new manifest in place; files neither manifest names are removed. A
failed or interrupted write therefore leaves the last good manifest.

Each SPL meter's per-second log is a file in `<dir>/spl/` that the daemon appends to: the
new rows every 30 s, synced to the disk every 5 min, when the log ends or the meter goes,
and at shutdown. A growing log is not a change to write (`spl.log_new`, a new meter or a
loaded session is: the manifest names the new log's file). A file is written whole when its
log starts, after a failed append, and once it holds a day of rows past the 48 h retention
(then it keeps the retained rows; the mark moves with it). A power cut loses at most the
last 5 min of a log; a daemon crash the last 30 s. A cut append leaves at most a partial
last line, which a read leaves out (every whole row before it is read) and the next append
cuts off first. The log's high-water mark (§7.4) is written by the same thread, beside the
log, as the meter's job asks for it.

At start the daemon loads `<dir>/session.json` (else `session.prev.json`, renaming a
damaged `session.json` to `session.damaged.json`) exactly as `file.load` does — disarmed,
no owner, a new stream epoch, no audio I/O opened — logs what it restored, and carries
on appending to the restored logs' files after their last whole line. A manifest of a
session format version from the floor up (§7.2) is read upgraded, its original first copied
beside it as `session.json.v<N>` (`session.prev.json.v<N>` for the previous manifest), never
replaced: a start cut short finds the copy with the same bytes and keeps it; one that cannot
be copied sets the autosave aside as another version. Trace and log files stay where they
are. An autosave of any other session format version is renamed to `<dir>.v<N>`, an
unreadable one to
`<dir>.damaged-<time>` (a linked folder: `<dir>.damaged` at its target), with a warning; neither is deleted.
An SPL or band log of another log version (§7.4) in an autosave that reads is not damage
and is not converted: it is moved whole to `<dir>.old-version-files/` as
`<file>.v<N>-<time>`, plain CSV of its own version, logged and reported in
`rig.damaged_files` (kind `spl_log` / `band_log`, cause `other_version`), and the
meter starts a new log; the band log and high-water mark of such an SPL log, not read, go
to `<dir>.unnamed-files/` and the SPL log's entry names them in its `reason`. The autosave
directory of another session format version, the rig logs directory of another rig logs
format version (below), `rig.json` of a version neither
current nor the previous one, `calibrations.json`, the network setting and a plan file of
another version are reported there too, cause `other_version` (the network setting keeps
its `.damaged-<time>` name). The band log and mark of a damaged SPL log are named the same
way.
The rig meters' logs (`ac2d --rig-logs <dir>`, default `rig-logs` in the data directory) are
kept the same way in a folder of their own, whose manifest `<dir>/logs.json` names files and
nothing else:

```json
{ "format": "ac2-rig-logs", "version": 1,
  "logs": [ { "meas": 3, "file": "spl/3-1795867200000000000.csv",
      "bands": "spl/3-1795867200000000000.bands.csv" } ] }
```

one entry per rig meter with a log (`bands` null without a band log), every path inside the
folder. The meters, their names, inputs and settings are `rig.json`'s, and a log's columns are
its own file's (§7.4), so neither a session format nor a log format change touches this
manifest: its version changes only with its own shape. A write renames `logs.json` to
`logs.prev.json` and puts the new one in place, as the autosave does; a damaged `logs.json` is
renamed `logs.json.damaged-<time>` and `logs.prev.json` read. A folder of another rig logs
version is set aside whole as `<dir>.v<N>` (`-<time>` appended when that name is taken), a
damaged one as `<dir>.damaged-<time>`. A folder with a
`session.json` and no `logs.json` (the rig logs in the session format, before they had a
format of their own) is not read: it is set aside whole once as `<dir>.session-v<N>` (`<N>`
its session format; `-<time>` appended when that name is taken), reported in `rig.damaged_files` (kind `rig_logs`, cause `other_version`
with `found` 0 and `reads` 1), and the rig meters start new logs; one whose `session.json` does
not read is set aside as damaged. Either is held (`autosave.rig_logs_held`) when it cannot be
moved.

An autosave that reads but holds items `file.load` would refuse (a check added since they
were written) costs only those items: each is taken out with what depended on it, kept as a
session of its own in `<dir>.set-aside-<time>`, and reported in `rig.damaged_files` (kind
`autosave`, the reason naming the item); a measurement's traces stay with owner `imported`,
as `meas.delete` with `keep` leaves them. The rest is restored and written back without them.
`--no-restore` starts empty and moves the autosave to `<dir>.unrestored` (`<dir>.unrestored-<time>` when that is taken; an older one is never replaced). Anything at the autosave or rig-logs path that cannot be looked at (a link to nothing, a folder its parent hides, and on Unix a file where a parent directory belongs; Windows reports that path as not there) is not taken for "nothing there": it is left as it is, with or without `--no-restore` (a start that reads it also says why in a `rig.damaged_files` entry). For the autosave, autosave is `off_this_run` (its reason saying what to fix); for the rig logs, `autosave.rig_logs_held` is true and the meters run without logs. A link to a folder reads like the folder; when that folder must be set aside (another version, damaged, `--no-restore`), the folder the link points at is set aside beside itself there and made again empty, and the link stays; an empty folder there is nothing to set aside, and a link into a folder it lies in (`autosave -> .`) is held, never moved. A start without rig meters leaves a rig-logs folder whose manifest reads exactly as it is (rig meters put back carry its logs on). The logs of rig meters no longer in the rig settings are set aside, into `rig-logs.unnamed-files/`, only just before the first write of a run (a meter made); only the journal says so, as nothing is damaged.

Beside the manifest the autosave keeps `working.json` (`{origin, saved_hash, saved_at}`),
written with each autosave, so `working` (origin, dirty) is the same after a restart; an
autosave without it restores untitled (dirty when it holds anything). The state a
`file.new` / `file.load` replaces while dirty is written whole to `<dir>.replaced` (a
session directory with its own `working.json`) for `file.recover`; without an autosave it
is kept in memory.

The read takes time with the session's size. Meanwhile the daemon sends keepalives and
answers `hello`, `state.snapshot` (and the download commands that fetch one) and
`state.since`; `autosave.state` is `restoring` until the whole session is in, and every
other command is `refused` with detail `restoring`. Nothing is written to the autosave
then, and a daemon stopped then leaves it as it was. The audio I/O, the links to other rigs
and systemd's `READY=1` come after it.

The `autosave` entity: `off` (no autosave directory), `restoring` (above), `saved` (the disk holds the current
state; `saved_at` nil until the first write), `pending` (a change is waiting or being
written), `failed{reason}` (the last write failed; shown until a write succeeds, retried
10 s later), `off_this_run{reason}` (the directory is not out of the way and was not read: of another
format version or damaged and could not be set aside, or not moved for `--no-restore`;
nothing is written into it, deleted or moved until it is moved away and ac2d restarted; a
set-aside failure is listed in `rig.damaged_files` too; `reason` is short and names no path). `saved_at` is when the autosave on disk was written (after a restore, when the
restored one was). Status changes are ordinary events, so they bump `rev`.

`log_failures` lists the SPL meters' log files the daemon cannot write at the moment, each
`{meas: MeasId, log: "spl" | "bands", reason, since: WallNs}`: `reason` is short where the
remedy is the same whatever the path (`disk full`, `disk quota exceeded`, `read-only file
system`, `permission denied`), else the file system's message; `since` is the first failed
write of the run. The Leq history in memory is complete; the log on disk misses the seconds
since `since` until a write succeeds (retried every 30 s and with each autosave write), when
the entry goes. An entry also goes with its meter. Each change is an `autosave` event.

`rig_logs_held` is true when the rig meters' log folder was left in place unread at start (of
another format version or damaged, and not set aside; its `rig.damaged_files` entry says
so): every rig meter meters without a log on disk for the run, never retried; clients name
each as `<meter>: no log this run`.

### 7.4 SPL log (CSV)

What sessions store and `ac2 spl leq export` writes: the first line is exactly
`# ac2 spl log v7`, then `# key: value` lines (`meas`, `name`, `input` (1-based), `mic`
(only with one), `zone` (the rig's zone: its IANA name when the host gives one, else the
offset `±hh:mm` in force when the log started; a name is also read from `TZ` when the zone
database has a file of that name, as `EST5EDT`),
`started` (the log's `started_at`, ISO 8601 UTC), `mic_curve` (`none`, or the curve's
fingerprint, a space and its label, §3.2; absent when not recorded)), then the header
`second,run,start_utc,start_ns,system_time,board_clock,gap,measured_s,unit,laeq_1s,lceq_1s,lzeq_1s,lcpeak_1s,lafmax_1s,sensitivity_db,position_db,position_peak_db`
and one row per logged second: the index and run (§3.2 *SPL log*), ISO 8601 UTC time of the
second's start and the same in Unix ns (as read: an annotation), what it rests on as
`system_time` (`corrected`, `not corrected`, `counted back`, `not stated`) and
`board_clock` (`agrees`, `none`; never `agrees` beside `counted back` or `not stated`, a row
that says so is damaged), `gap` (`known` or `unknown` on a run's
first row, empty on the others), the measured time, `dB SPL` or `dBFS`, the five levels in
that unit as measured (4 decimals; `-inf` for digital silence; a full-scale sine's
`lcpeak_1s` is 0.0000 in a `dBFS` row, 3.0103 below the row's `lcpeak`, as the meter shows it), the sensitivity (empty
uncalibrated) and the measuring-position correction in force, energy and peak (empty without
one): a corrected level is the row's level plus the correction, which the row records but
never applies. Rows are in key order (`second` rising; `run` rising, changing only on a row
with a `gap`); a file out of that order is damaged. Wall times may step back or repeat
between rows (a clock set back, a year's end at any offset): nothing is ordered by them.

A meter's band log (`<name>.bands.csv`, kept and appended beside its SPL log by sessions and
the autosave, same 48 h retention): first line exactly `# ac2 band log v4`, the same `# key:
value` lines without `mic_curve` (the SPL log beside it names it), then the header
`second,run,start_utc,start_ns,system_time,board_clock,gap,measured_s,unit,utc_offset_s,period,correction_db,sensitivity_db,z20hz,z25hz,…,z10000hz`
(28 band columns, `z<nominal>hz`) and one row per second with anything measured: the SPL
log's index, run, start, `system_time`, `board_clock` and gap for the same second, measured time, `dB SPL` or
`dBFS`, the zone's offset from UTC the period was judged in (s east, within ±18 h: a
daylight-saving change shows as a new offset between rows), `day` or `night` (the limit set
of the second's local start) or empty (can't tell: the time of day was not known), the §13
correction in force (dB), the sensitivity (empty uncalibrated; 4 decimals), and the 28
unweighted band Leq in the row's unit to 0.01 dB (`-inf` without energy), **without** the
correction: the rating level is the band level plus `correction_db`, which the windows apply
when they are rebuilt from the log. Re-stamping a row to `counted back` changes neither its
`period` nor its `utc_offset_s`.

Beside the SPL log, `<name>.csv.mark` (JSON, written whole: temporary file, synced, renamed,
directory synced) is its high-water mark: `{format: "ac2-log-mark", version: 1,
highest_run, anchor: {boot_id, run, second, boot_ms}}`, the highest run started and where
second `second` ends on the boot clock (`boot_ms`, ms since boot, suspend included: Linux
`CLOCK_BOOTTIME`, macOS `CLOCK_MONOTONIC`, Windows the interrupt time; `boot_id` the
kernel's on Linux, a random id per daemon process elsewhere). It is written as each run
starts and as the index nears the stored one, reserving 600 s ahead of the last row served,
and exactly at the last row served on a clean stop; a run's first rows are served only once
its anchor is written or could not be. The first run of a daemon process starts above the
mark, at the boot clock's distance from the last row when the boot is the same, else at the
wall clocks' distance when the last row's clock and now's rest on one time base and the
wall time now is past the last row's, else one past it with gap `unknown`. The bases: the
corrected time (`system_time` `corrected`, `counted back` or `not stated`) and the RTC
(`board_clock` `agrees` before the cut; after it only `not corrected` with `agrees`, since a
boot corrected before the daemon's first row may have had its RTC rewritten from the
stepped clock); `not corrected` with `none` rests on neither. So RTC to RTC, corrected to
corrected, and corrected-with-RTC to RTC alone (a corrected evening the RTC vouched for,
then a boot whose clock the kernel set from that RTC) measure the gap; corrected without the
RTC to the RTC alone, and the RTC alone to corrected-with-RTC, do not, the two times not
resting on one clock. A gap measured on the RTC is off by at most about 4.5 s plus 100 ppm
of the time since the RTC last vouched afresh: the two crystals' drift over the boot before
the cut (2 s plus 100 ppm), the next boot's fresh vouch (2 s) and the RTC's whole seconds
(±0.5 s). Undetectable (`protocol-next.md` §7): the RTC's drift over the cut; an RTC set
wrong together with the clock while the daemon was down; an RTC that stopped in the minute
before the cut (the gap short by up to about 70 s) or over it without flagging the lost
time; and an RTC rewritten from a synchronised, stepped clock while no rows were logged,
before an unsynchronised boot (the gap off by its earlier error). A mark that is missing, unreadable or below the log's last row leaves unknown
what was served but never written: the log takes a new `started` and the next run's gap is
`unknown`. A mark that cannot be written stops nothing; the fault is logged once per failing
stretch.

Reading takes every whole line: a last line without its newline (an append cut by a power
cut), or zeros or garbage after the last newline, is left out and cut off before the next
append. SPL logs of versions 5 and 6 are read too: neither has a `mic_curve` line, and in a
version 5 one the `lcpeak_1s` of a `dBFS` row is the row's own `lcpeak` (3.0103 for a
full-scale sine). The autosave rewrites one it keeps as version 7 before the first append, every row kept, renamed into place
complete. An SPL log or band log of any other version is refused naming both versions (`a log of
version N; this build reads version M`): a session holding one does not load
(`unsupported`), the autosave sets it aside (§7.3), and `file.salvage` reports it.

### 7.5 Raw capture files (`rec.start`)

Design and replay tolerance: `docs/design/raw-capture.md`. A recording `<name>` is two files
in the recording directory:

- `<name>.wav`: 32-bit IEEE float, little-endian, interleaved, the channels in
  `RecordRequest.inputs` order, exactly the captured values. `WAVE_FORMAT_EXTENSIBLE`
  (float subformat, channel mask 0) with a `fact` chunk; a fixed 116-byte header (`RIFF`,
  `WAVE`, a 28-byte `JUNK` chunk, `fmt ` of 40 bytes, `fact`, `data`). Past 4 GiB the file
  becomes RF64 (EBU Tech 3306): `RIFF` → `RF64`, `JUNK` → `ds64` with the 64-bit sizes, the
  32-bit sizes 0xFFFFFFFF; the audio never moves.
- `<name>.ac2rec.json`: the sidecar, JSON, `format: "ac2-raw-capture"`, `version: 13`
  (another version is refused by name: not listed, not replayed, its files left as they are), `software` {`ac2`, `build`, `protocol`}, `audio`
  {`file`, `sample_rate_hz`, `channels`: [{`input` (stream channel), `remote` (`RemoteInput`
  \| nil: whose input a remote channel was), `name`, `mic`, `roles`: [{type: loopback
  \| reference \| measured \| analysed, `measurement`}]}]}, `device` {`backend`,
  `input_device`, `output_device`, `buffer_frames`, `clock`, `stream_epoch`, `loopback`},
  `start` and `end.at` (`Mark` {`stream_sample`, `wall_ns`, `utc`}), `end` {`at`,
  `frames`, `reason`: RecordingEnd} \| nil while recording, `limits` {`max_duration`,
  `max_bytes`}, `started_by`, `initial` {`measurements`, `generator`, `inputs`,
  `calibrations` (of the recorded inputs on that device)}, `timeline` [{`at_sample`,
  `frame`, `wall_ns`, `change`: {type: measurement \| generator \| inputs \| calibration,
  value}}], `discontinuities` [{`frame` (first file frame after it), `stream_sample`,
  `lost_frames`, `estimated`, `causes`: [xrun \| gap \| overflow \| config_change \|
  recorder_behind \| stamps_moved (the stream's capture stamps moved against its frame count:
  no frames are known lost at this frame, and the move is told some seconds after it began;
  a replay carries it as the live stream flagged it, never tells it anew)]}], `remote_gaps` [{`channel` (file channel), `frame`, `stream_sample`,
  `frames`, `late`}] (samples another rig never delivered; zeros in the file),
  `remote_slips` [{`channel`, `frame`, `stream_sample`, `samples`}] (the remote channel's
  map moved by `samples` from there on), `remote_timing` [{`channel`, `frame`,
  `stream_sample`, `placed`: {type: exact} \| {type: tracked, `ppm`}}] (how the remote
  channel is placed from that frame on: the source's samples as sent, or resampled onto this
  rig's clock at the servo's rate; one at the first frame, then each change). Entity values are the protocol types of `software.protocol` in JSON.

The sidecar is written when recording starts and replaced atomically when it ends. Stream
sample of file frame f: `start.stream_sample + f + Σ lost_frames` of the discontinuities at
or before f.

A WAV from elsewhere (16-, 24- or 32-bit integer PCM or 32-bit float, e.g. a recorder's)
becomes a recording on the client: `ac2 rec import` (`ac2_traces::raw::import_wav`) writes
its samples as above (integer full scale is ±1.0) with a sidecar of `device.backend`
`replay`, `input_device` = `output_device` = `file:<file name>`, `clock` `unknown`,
`buffer_frames` 0, `start` at the import's wall time and stream sample 0, no timeline or
discontinuities, and `end.reason` `stopped`. Calibrations of its replay are keyed by that
device id, so `cal.spl` on a recorded calibrator tone calibrates it.

### 7.6 Impulse response WAV (`ir_wav`)

A RIFF or RF64 WAVE file: PCM 16, 24 or 32 bit or 32-bit float (`WAVE_FORMAT_EXTENSIBLE`
too), any sample rate and channel count. One channel is read: `IrImport.channel`
(0-based; required when the file has several). A file longer than 65536 samples keeps
65536 from 4096 before the peak of `|h|` (note `ir_truncated`).

`IrImport` {`channel: u16 | nil`, `window`, `align`, `resolution`}, nil = defaults:
- `window` (`IrImportWindow`, tagged by `type`): `whole` (default: every sample,
  unwindowed — an exported IR is often windowed already) or `gate` {`pre`, `post`}
  (seconds before and after the peak; half-Hann rise over `pre`, half-Hann fall over the
  last tenth of `post`).
- `align` (`IrAlign`): `peak` (default: time zero is the peak of `|h|`, located between
  samples on the band-limited interpolant; the trace's `delay` is that time re the file's
  first sample, and its phase is the response's own, bulk delay removed) or `start` (time
  zero is the first sample: `delay` 0, the phase carries the file's lead-in).
- `resolution`: the transfer grid of the trace (§3.2 *Resolution*; default `forty_eighth`).

The result is a `transfer` trace: per column the mean over its edges of the zero-padded
FFT's interpolant (power for the magnitude, complex for the phase), NaN above Nyquist; no
coherence. Its `ir` holds every kept sample (`t0` = −the time zero re the first kept
sample, `dt` = 1/fs) and the Hilbert envelope (ETC). `IrFile` {`sample_rate_hz`, `channels`,
`channel`, `frames` (the file's), `kept`, `first` (first kept frame), `peak` (seconds re
the file's first frame), `import` (the `IrImport` used, `channel` filled), `unresolved`
(`Unresolved`: columns narrower than the window's cell `fs / samples`)}.

## 8. Cross-language fixtures

`fixtures/protocol/` holds Rust-encoded (`rust_*.bin`) and Python-encoded (`py_*.bin`)
messages plus expected values (`expected/*.json`). See `tools/protocol/README.md`.

## 9. Discovery (mDNS)

A daemon whose network is on (`ac2d --listen tcp://…` or `server.network`) advertises one
DNS-SD service over mDNS (RFC 6762 / 6763) unless started with `--no-mdns`; it stops when
the network is turned off. Local modes never advertise. A daemon with a server key and a
paired rig also browses for this service, to follow a paired rig to a new address (its
advert carries the pinned key). `--no-mdns` stops that too: such a daemon sends no mDNS at
all, and a paired rig that moved reads `unreachable` until it is paired again at its new
address.

| field | value |
|---|---|
| service type | `_ac2._tcp.local.` |
| instance name | the rig name (`ac2d --name`, default `ac2 on <hostname>`); dots and control characters replaced by `-`, at most 63 bytes |
| port (SRV) | the ctrl (ROUTER) port; the data (ROUTER) port is ctrl + 1 |
| addresses | A / AAAA records of the listening interface (all interfaces for `0.0.0.0`) |

TXT record (all values UTF-8 strings):

| key | meaning |
|---|---|
| `txtvers` | layout of this record, `2`. A reader that does not know the value ignores the advert. |
| `name` | the rig name, as above |
| `v` | daemon version (`ac2d --version`) |
| `proto` | `PROTO_VERSION` the daemon speaks (§2) |
| `fp` | fingerprint of the daemon's CURVE server key: the first 10 bytes of SHA-256 over the 32 raw key bytes as five dash-separated groups of four lowercase hex digits (`1a2b-3c4d-5e6f-7a8b-9c0d`) |
| `key` | the full 40-character Z85 public CURVE server key |

The advert carries no secret and grants nothing. A client connects only with a server key it
pinned after comparing the fingerprint with the one the daemon host shows
(`ac2 auth pair` or a discovered-key pairing dialog), and CURVE fails the handshake when the daemon does not hold that key. Clients
may use `fp` to pick which pinned key belongs to an advert and to warn when a known host
advertises a different fingerprint; they must not pin a key based on an advert alone.
