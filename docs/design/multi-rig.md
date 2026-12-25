# Many rigs in one app: tabs, mixed panes, remote inputs, clocks across hosts

One app connects to any number of daemons. Each is a full rig — session, measurement tree,
stimulus, calibrations — exactly as the single daemon is today; nothing is a watered-down
"viewer" mode. Panes may show any rig's measurement side by side, and (stage 3) a
measurement on one rig may take a microphone or line input from another. Decisions N1–N6 in
`open-questions.md`. Refreshed against PROTO 71 and reviewed again 2026-10-27. Revised 2026-10-23 after an independent review: the state refactor is
the bulk of stage 1, pane references are a wire change, and cross-host timing rests on
backend capture timestamps and resampling, not on the fan-out's wall stamp.

Operator's framing (2026-10-23): keep every connection functionally identical to the first;
switch between them; by default they are sub-sessions with tabs; another daemon's channels
can go into a measurement. Different magic states would confuse, and there is no reason to
cripple the other rigs. The math is the daemon's; the app renders streams. Both rigs in use
(pupu, ketunkolo) take their system clock from PTP.

## What the operator gets

- **Connect…** adds a rig: browse (`_ac2._tcp`, network mode) or a typed address, paired per
  rig as today. This computer's `ac2d` is a rig like any other (*<host>*; the app hosts no
  daemon since [ui-spawns-ac2d.md](ui-spawns-ac2d.md)).
- **Rigs in the top bar**: a drop-down after the session line names the active rig and
  lists the others; a click switches. It is gone in the stage view and full screen like the
  rest of the top bar. There is **no tab-switch key** (operator, 2026-10-23): clicking is
  enough. Slots (K7, Ctrl+1 … 9 capture, 1 … 9 show) are each rig's — a slot is a field of
  the daemon's trace (`TraceMeta.edit.slot`), so every rig has its own 1 … 9 — and act on
  the active rig's slots like every other rig key (operator, 2026-10-27); the drop-down is
  the only rig switch. The active rig is the one the single-rig keys talk to: Space arms
  *its* stimulus, Enter opens *its* session, the tree is *its* tree, 1 … 9 are *its* slots,
  Settings' Audio & I/O is *its* devices. Switching rigs switches all of that; nothing else
  changes. With more than one rig connected the arm line and the
  stimulus banner **name the rig** (*arm pupu's stimulus · Space*): sound must never leave a
  system the operator did not mean.
- **Each rig has its own screen** (*A screen per rig* below): the pane tree on screen is
  the rig shown's, and a pane shows a measurement, input set or pair of that rig or of a
  rig paired with it. A pane's title names the rig when it is not the active one (*pupu ·
  Stage*). Drag works across paired rigs: the measurement list has a heading for the rig shown, then one per rig
  its daemon is paired with (N8, *The list and reach* below). A rig the app merely holds is
  the drop-down's.
- **Remote inputs** (stage 3): a rig's session may include a mic or line input of another
  rig (*ketunkolo · in 3*). It appears on the Audio & I/O page under its rig, with its name,
  kind and calibration as that rig states them, and goes into measurements like a local
  input — a new measurement simply offers the other rigs' channels.
- **Clocks**: the Connection page says, per rig, how its sample clock runs against its system
  clock and what the OS says about that clock; between two rigs, the measured relation of
  their capture streams once a stream exists. A cross-rig measurement states what its time
  axis rests on.

The two rigs in use: a Programme pane with ketunkolo's console-feed loudness beside pupu's
SPL meter at the place, in one layout, on one screen (or one Pi).

## 1. One state per rig, one layout per app (N1)

Today's `AppState` (`ac2-ui/src/state.rs`) mixes two things: what belongs to a rig
(connection, session, tree, selection, stimulus, measurement-bound maps) and what belongs to
the app (layout, view, navigation, prefs, toasts, rasteriser, pane area). Stage 1 splits
it:

```rust
pub struct App {
    rigs: Vec<RigState>,          // in tab order; at least the embedded or first rig
    active: RigId,                // the tab shown
    layout: PaneTree,             // panes with cross-rig sources (§2)
    prefs: UiPrefs,               // app-wide (how the operator likes to read)
    // view, nav, toasts, rasteriser … (app-level as today)
}
```

As built, the app-level struct keeps the name `AppState` (`App` is the eframe app) and holds
the active rig by value, `rig: RigState`, beside `others.background: Vec<RigState>` (`OtherRigs`, `state/rigs.rs`): the
reducer's methods then borrow a rig's fields next to the app's as they borrow any field,
where a `Vec` index would borrow every rig at once. `AppState::active()` is the active
`RigId`, `rigs()` every rig, the active one first; switching the tab swaps a rig in.

`RigId` is a daemon identity the hello reply carries: a random id the daemon makes once and
keeps. It cannot be the CURVE key: a local (ipc) or embedded daemon runs without CURVE and
has none (`server.key` is only loaded in network mode). The daemon loads it at every start,
in every mode: `DaemonConfig.rig_id: RigIdSource::{File(PathBuf), Ephemeral}`. `ac2d` uses
`ac2_paths::rig_id()` (`<config>/rig-id`, created if absent); the app hosts no daemon of
its own ([ui-spawns-ac2d.md](ui-spawns-ac2d.md)), so one machine's one `ac2d` per user has
one id, and the simulated rig (`ac2d --ephemeral`) is `Ephemeral` (random per start;
nothing of it persists, as its calibrations and rig settings do not). The id is
stable across reconnects, address changes, renames and a move from local to network mode;
pairing still keys on the CURVE key, and the Connection page shows that key's fingerprint as
today.

`RigId(u64)` joins the id newtypes in `ac2-proto/src/units.rs` (random, never 0); on the
wire it is a JSON number like `daemon_incarnation`. `<config>/rig-id` holds it as 16
lowercase hex digits and a newline, written with `ac2_paths::write_private_atomic`; an
unreadable file is set aside (`ac2_paths::set_aside_damaged`) and a new id made and logged —
a reconnecting app then sees a new rig, never a wrong one.

The hello reply (`Welcome`, `ac2-proto/src/ctrl/reply.rs`) gains `rig_id: RigId` and
`name: String`. `DaemonConfig` gains `name: String` (default *ac2 on <hostname>*);
`Advertise.name` is taken from it and `--name` no longer requires `--listen`. The app
shows no hello name for the rig on its own host: it heads it *<host>* (ui-spawns-ac2d D10;
the hello name cannot tell a default from a given one); the simulated rig reads its hello
name *Simulated rig*. `ac2 daemon` prints the name and id beside the server line, so
an operator can read a rig's id on its host. `docs/protocol.md` §2 documents both fields. It is re-read
on each connect and is display only. `FakeOptions` (`ac2-client/src/fake.rs`) gains both, so
tests can start two distinguishable fake daemons (its `Welcome` is built in
`fake_session.rs`); `ConnEvent::Connected` and
`ConnState::Connected` carry them.

*The fake daemon named here (`ac2_client::fake`) was a hand-written test aid since removed: these tests run against the real `ac2d` on the simulated rig.*

**Ids are per daemon.** `MeasId`, `TraceId`, input and pair channel numbers and frame topics collide across rigs,
and the app keys a dozen maps by them today (bar origins, traces, edits, peaks,
spectrographs, SPL holds, selection…). Every such key becomes `(RigId, MeasId)` (or lives
inside the `RigState` that owns it), every reducer event names its rig, and the link thread
tags what it delivers with its `RigId`. This namespacing and the `AppState` split **are**
stage 1; the tabs are the small part.

**Which field is whose.** Of today's `AppState` (`ac2-ui/src/state.rs`):

- *The rig's* (`RigState`): `conn`, `mirror`, `data`, `traces`, `tf_display`, `advice`,
  `bar_from`, `spec_glide`, `spec_pacing` (by topic), `edits`, `peaks`, `peak_tracks`,
  `spectrographs`, `spl_hold`, `spectrum_running`, `hidden_meas`, `collapsed`; the selection
  and the P1 bookkeeping (`selected`, `selected_trace`, `selected_live`, `standin`,
  `lost_selection`, `own_panes`, `lost_own_panes`, `own_panes_due`, `layout_queue`,
  `pending`, the `*_on_create` names, `choose_when_open`, `open_session_when_empty`);
  `stimulus`, `sweep`, `armed_with`, `stim_device`, `finder`, `embedded_autosave`;
  `chosen`, `devices`, `devices_for`, `preview_sent_s`; `input_pick` (input numbers are a daemon's);
  `link_wants`; `leq`'s history, spans and logs; `ProgrammeUi`'s flying peaks and rings
  (keyed by input channel, which collide across rigs).
- *The app's* (`App`): `layout`, `pane_area`, `pane_levels`, `spectrum_hold`, `level_set` and
  every other map by `PaneId` (plate hover, pane export, `leq`'s strips and cursor), `view`, `nav`,
  `theme`, `prefs`, `prefs_dirty`, `export_dir`, `local_zone`, `build_id`, `overlay`,
  `help_scroll`, `help_page`, `toasts`, `notices`, `rasterizer`, `now_s`, `quit`,
  `fullscreen`, `panes_only`, `swallow_text`, `pane_auto`, `client_key` (one CURVE identity
  for every rig), `want_connect_dialog`, `tree_reveal`, `settings_reveal`,
  `settings_page_last`, undo.

In the code these names now sit in sub-structs. `RigState` (`ac2-ui/src/state/rig.rs`):
`folded.*` (`state/folded.rs`: `bar_from`, `spec_glide`, `tf_display`, `advice`'s holds,
`peaks`, `peak_tracks`, `spectrographs`, `spl_hold`, `spectrum_running`), `due.*`
(`state/follow.rs`: the `*_on_create` names, `open_session_when_empty`, `choose_when_open`,
`own_panes_due`, `armed_with`), `choice.*` (same file: `chosen`, `own_panes`,
`lost_own_panes`, `standin`, `lost_selection`) and `asked.*` (`state/asked.rs`: `link_wants`,
`preview_sent_s`, `devices_for`). `AppState`: `others.*` (the other rigs), `level_axes.*`
(`state/panes/levels.rs`: `pane_levels`, `spectrum_hold`, `level_set`) and `pane_local.*`
(`state/panes/local.rs`: plate hover). `spec_pacing` and `embedded_autosave` no longer exist.

**Windows.** `overlay` is the app's, but most windows act on one rig: Settings (its session
dialog, connection and rig pages), the measurement forms, delay pick, EQ, Sessions, Delete,
Choose, new log. A window opens for the active rig and remembers it; the rig drop-down is
disabled while a window is open (K9: the window owns the input), so a window never lands on
another rig's state.

**One link per rig.** Today the app has one `Conn` (`app.rs`), one `pump_link`, `Msg::Conn`,
and the reducer returns `Request`s for that link; `wanted_topics` / `sync_link`
(`link_wants.rs`) run over one mirror. `Conn` is already self-contained (own thread, runtime,
inbox, stimulus task) and the frame pacer (`pace.rs`) is shared through an `Arc`, so per-rig
links are cheap: `RigState` owns its `Conn`; `Msg::Conn(RigId, Box<ConnEvent>)`; the reducer
returns `(RigId, Request)`; `wanted_topics` / `sync_link` run per rig over the whole layout
(a pane of rig B on screen while A is active still wants B's topics); every rig's wake goes
through the one pacer, and data arriving from any rig counts as data. `ConnEvent::Connected`
already clears the device list (another daemon has other ports); with the split it resets
that rig's state only.

**Remembered per device.** `UiPrefs.sessions` and `outputs` are keyed by device id strings,
and `jack:system` exists on both rigs in use: they are keyed by `(RigId, device)`. Entries
under the old string keys are dropped on the first save (pre-1.0, no shim).

Keys are routed by **one rule**: a command that resolves to a pane — the focused pane's
scope, or a global command that acts on the most recently used pane of a kind
(`Layout.mru`) — acts on that pane's rig (**R** on a Programme pane of ketunkolo resets
ketunkolo's max and overs; **E** picks the phase reference of that pane's transfer); keys in
the Inputs scope (`input_pick`) and every other command act on the active tab's rig. App-level toggles
(**T** chrome, **W** / **F** view) are not rig commands and are unchanged. No key ever acts
on a rig the operator is neither looking at (tab) nor pointing at (focused pane).

**A screen per rig** (operator, 2026-11-19: "switching rig swaps to that rig's screen").
The app keeps, for each rig held and not shown, the screen it last had: the `Layout`
(split, views, focus, maximised) and the undo steps made on it (`OtherRigs.screens`).
Switching saves the screen left (its own panes pinned to it, as any pane of a rig not
shown) and puts the other rig's up, its pins released; pane ids run on across screens, so
what is kept by pane id (level ranges) stays with its screen. A rig with no screen yet
starts on its selected (else first) measurement, by the code its row uses. A pane showing
another rig's curve is part of the screen it was dragged onto. The switch is no undo
step. The screens live for the run: `ui.toml`'s `[layout]` is the screen up at exit, as
before, and keeping every rig's would be a change of that file's format.

A rig that drops out keeps its tab and its panes: panes grey with *pupu unreachable ·
retrying* and the connection retries as today. Closing a tab closes that connection (its
stimulus stopped and lease released first, `QUIT_GRACE`); its screen goes with it, and a
pane of another screen showing its curve stays, saying *pupu not connected*, until
re-connected or re-pointed. Quit stops every rig's held
stimulus in parallel, each within `QUIT_GRACE`.

### The list and reach (N8)

The list once had a heading per connected rig. On a kiosk holding pupu, its own local
daemon and a CM4 meter, with pupu's daemon paired with the CM4 alone, that read as pupu
being linked to the kiosk's daemon: *rigs this app holds* and *rigs pupu is connected to*
looked the same. The operator's ruling (2026-11-19): connected to pupu, the list shows
only what pupu is connected to; a paired rig's group has its measurement list; a curve
crosses rigs only between paired ones.

- **Paired**, app-side, is read from the mirrored daemon state and matched by `RigId`
  (`AppState::paired_rigs`): the rig shown's `remote.peers` (the rigs it may take inputs
  from, in that order), then every held rig whose own `remote.peers` names the rig shown. A
  pairing is the two daemons', so either side shown lists the other. The admitted-keys list
  (`server.info`) is not used: it is asked for only when a page shows it.
- **The list** (`AppState::list_rows`): the rig shown's root, then a root per paired rig
  with its rows as last read (`rig_lists`, read only for paired rigs). A paired rig the app
  does not hold, or whose link is down, is its heading alone (`rig_tree::rig_away_heading`):
  the app has no measurements of it and connects to no rig on its own.
- **A heading** (`rig_tree::RigRoot`): name, the session's rate (`RigAudio`; *no session* /
  *no audio I/O* in the top bar's words), a clock tag when one is given (`clock`: `AGREE`,
  `FREE`, `TIMING`, `UNKNOWN`, its basis in the heading's tooltip), and for a paired rig the pairing as the rig
  shown's daemon reports it (`rig_tree::pairing_text`: a link that is not up, else the
  first of its inputs whose audio does not stream, in `between_rigs`' words; *paired* when
  the daemon takes no input from it and so reports nothing). A heading gives one verdict on
  the clocks: with a tag, the pairing line says no *clocks agree* / *measuring clocks…* of
  its own (`ClockVerdict::OnTag`; the tag is judged on more evidence than the one daemon's
  verdict and the two could read apart), and keeps the warnings (*CLOCKS NOT LOCKED +5.6
  ppm*, *CLOCKS: CAN'T TELL*, *LINK OFFSET TOO SMALL*), which say why a measurement
  stopped.
- **Reach** (`AppState::rig_in_reach`: the rig shown or one paired with it) is the one rule
  for: which rigs' lists are read (so what a drag offers and Tab steps onto), a row click
  (`Msg::OnRig`), a drop (`drop_row`, `pane_row_from`, `pane_meter_from`), the keys of a
  focused pane of another rig, and what a pane draws. Reach is judged as a pane is drawn,
  against the rig shown, so a screen kept for a rig and the one `ui.toml` restores are
  under the same rule as the screen up. With a screen per rig a switch leaves no pane of
  the rig left behind, so a pane on a rig out of reach arises only from a curve dragged in
  whose pairing was removed since (while the app ran, or between the run that wrote
  `ui.toml` and this one). Such a pane keeps its `View` untouched and reads
  `Missing::NotPaired`; layout prefs and stored measurement layouts are written as before,
  so the pane draws again once the two rigs are paired.

### Stimulus awareness

Stimulus runs per rig under its own lease. The top bar shows the active rig's stimulus as
today and names the rig when more than one is connected. **Shift+Escape stops every rig's
stimulus** and is in stage 1 with the tabs: the moment two rigs can play, a stop that needs
a tab switch first is not the universal stop decision K1 promises. The key is already bound
(`STOP_ANYWHERE`, handled before any window) and documented; stage 1 fans the stop out to
every rig's link — no new key. A chip per *other* rig
whose stimulus this app holds (*▶ pupu −20 dBFS*) follows in stage 2: sound coming out of a
system you are not looking at must not be silent in the UI.

## 2. Pane sources and the P1 ruling (N2)

`LayoutPane` (`ac2-proto/src/model/layout.rs`) already carries `content:
Option<PaneContent>` (`None`: the measurement whose layout this is; programme-meter.md §6)
and `programme_view`. It gains the rig; there is no wrapper type:

```rust
pub struct LayoutPane { /* kind, views, chrome, content as today */ pub rig: RigRef }
pub enum RigRef {
    /// App prefs only: the pane follows the active tab (the single-rig meaning).
    Active,
    /// Session files only: the rig this session belongs to, whatever tab is active at load.
    ThisRig,
    /// A pinned rig, by its RigId (§1; never the CURVE key, which a local rig lacks and a
    /// rig moving to network mode gains); the name is for the operator when it is absent.
    Rig { id: RigId, name: String },
}
```

`rig` is required on the wire and in the session manifest (no serde default: the bumps
make older files unreadable anyway, and `check()` is the one truth); `rig/v7.rs` fills
`ThisRig` for a rig file 7. `Active` is the default in the layout prefs. In a
**session file** a pane's rig is `ThisRig` or `Rig`, never `Active`: a session is one
daemon's, and "the active tab" at load time could be another rig's ids. Enforced where each
side can: `PaneLayout::check()` (the daemon's refusal point for `meas.layout`, and for the
rig file's meter layouts) refuses `Active` by name (*a measurement's layout names its own
rig or another, never the active tab*) and `Rig { .. }` with `content: None` (another rig's
pane must name what it shows); the app maps `ThisRig` to the session's rig at load and writes `ThisRig` for
that rig on save. A `Rig { .. }` pane's content is another daemon's ids, which this daemon
cannot check: it stores them opaque and the app resolves them. The picker and a drop set
`Rig` when the source is not the active rig.

Panes live in the measurement's layout (`Measurement.layout`, sent by `meas.layout`, saved
in the session: decision P1) and in the rig file's meters (`RigMeter.layout`), so adding
`rig` is a **`PROTO_VERSION` (71 → 72), session format (35 → 36) and rig file (7 → 8,
`rig/v7.rs` the upgrade step) bump**, in stage 1.

On the app side the pane's `View` gains `rig: RigRef` mirroring `LayoutPane.rig`. A pair's
inputs (`Metered::Pair { left, right }`) are one daemon's channel numbers: both panes a pair
opens (Goniometer and Meters, one undo step) take the rig of the Inputs list the pair was
picked from, and the picker's per-rig headings list `Meter` rows too.

**P1 across rigs.** P1 says choosing a measurement row brings its own panes and stores the
panes edited while it is chosen, also when none of them shows it any more; a screen with no
pane of its rig left is not stored. With rigs, a measurement's layout **stores only `ThisRig`
panes**: a pane pinned to another rig is never written into a measurement's layout (it
would come back as a duplicate of the pinned pane already on screen); it lives in the app's
layout prefs. Bringing rig A's measurement replaces the panes whose source is `Active` or
`ThisRig` of A and leaves pinned panes where they are. The operator who put ketunkolo's
loudness beside pupu's meter keeps it when stepping through pupu's measurements.
(Superseded 2026-11-19, pane-curves.md D18: a row that brings a screen brings that
measurement's panes alone; a pinned pane stays only while the screen does not change.) A
Programme pane opened from a pair row (a child row; no measurement chosen) is likewise the
app's: child rows never store panes (list click model), so it is saved in the layout prefs
only.

Layout prefs (`ui.toml`, `PaneEntryFile`) keep a pane's content by name and inputs as
today, and gain `rig: Option<{ id, name }>` (absent: `Active`); a `Rig` pane's content
resolves by name once the pinned rig is connected, as a measurement gone and back does
today (`park_gone_meas`). Loading a session whose panes reference a rig this
app has not connected shows those panes as *ketunkolo not connected* with the content's
name, so the layout survives and says what is missing.

## 3. Remote inputs (N3, stage 3)

The design is `remote-inputs.md` (built 2026-11-11, PROTO 88); this section is the earlier list
it replaces, kept as the summary. Where they differ, `remote-inputs.md` holds: a remote
reference is allowed, and the rigs share a clock reference instead of a resampler (an
asynchronous resampler for unlocked rigs is a later stage, its §3.5).

A rig's session includes a mic or line input of another rig by subscribing to it: daemon A
asks daemon B for channel `c` and B streams its capture of `c` to A. The reference is the
session's `LoopbackRoute` on A's own device and is never remote (the loopback is a loopback
because it returns on the same converter), so a remote input is a measurement or line input
only; nothing has to be refused about where a measurement runs.

What stage 3 needs, none of it designed yet beyond this list:

- **Capture timestamps from the backend**, not the fan-out's wall stamp: the fan-out stamps
  a block when its thread receives it (scheduling and buffer-period jitter, milliseconds),
  which gives a drift slope over a minute but no offset. Backends can state the capture
  time of a block's first sample: JACK cycle times, Core Audio `mHostTime`, ASIO
  `systemTime`. Each must be measured against the loopback on the rigs in use before any
  cross-rig offset is shown; and each interface's input latency (ADC + driver, device
  specific) remains a constant the clocks do not remove — it is stated per rig as the
  backend reports it, or the cross-rig delay is shown as *offset unknown*, never as a number
  it is not.
- **Resampling.** Two interfaces run on two crystals (48 000.0 vs 48 000.3 Hz is 6 ppm:
  0.3 ms drift every 50 s, 108° at 1 kHz). A measurement that combines samples from both
  must resample the remote stream onto A's capture clock continuously, the ratio tracked
  from the timestamps — an asynchronous sample-rate converter in A's block pipeline, which
  does not exist today (`multi-device.md` §6 only warns about drift and refuses the
  reference). The drift model of §5 there supplies the ratio; the converter is new.
- **A buffer policy**: A delays its local blocks so that local and remote meet at one sample
  index; the delay is the network jitter bound plus one block and is added to every live view
  of that session. Stated on the Audio & I/O page (*remote inputs add 12 ms*).
- **Daemon as client.** A opens a CURVE connection to B: A needs a client key and B must
  have paired it. Today pairing is app ↔ daemon; a daemon ↔ daemon pairing (the app that
  holds both asks B to admit A's key) is a new flow.
- **Loss.** A PUB stream drops at its high-water mark; a dropped block is a marked gap in
  the remote input (as a device xrun is), never interpolated. The stream is `f32` blocks,
  sample-indexed in B's capture clock, each with B's backend capture timestamp; 48 kHz mono
  is 1.5 Mbit/s a channel, stated on the Connection page.
- **Session**: `SessionConfig.input_channels` grows `RemoteInput { rig, channel }`. The remote
  input's `InputSetup` (kind, mic, curve) and calibration are **B's**, read from B at open
  and re-read when B says they changed, never copied into A's store — the mic is on B's input
  and B is where it was calibrated. A's Audio & I/O page shows it under a *ketunkolo*
  heading with B's row text; editing it says *set on ketunkolo*.

- **Rigs that only meter.** A session may have no reference or stimulus, and two inputs
  may be a mic pair (`two_input_refusal`, `state/new_meas.rs`): a remote input must not
  assume the receiving rig has a loopback or plays anything.
- **JACK spare inputs** (`OpenSession.spare_ports`) are that host's JACK graph; another rig
  can neither see nor patch them, and a remote input is never a route into them.

Why not netjack: it was tried (2026-10-11) and failed in use — unloading netmanager wedged
pupu's jackd and the bridged reference was unusable for a transfer function. This stream is
ac2's own, over the connection it already secures, and touches no jackd.

Precondition for designing stage 3 further: a timestamp and latency study on pupu and
ketunkolo (backend timestamp against loopback, over an hour, both hosts), written up in
`multi-device.md` §7 (input-vs-input, designed never built) which this stage would build. The study's plan is `timing-study.md`.

## 4. Clocks across hosts (N4)

Each daemon reports in its state, per device clock, what it can measure and what the OS
says, and infers nothing:

- the sample clock's rate against the system clock as a deviation in ppm (`+6 ppm`), from
  the block stamps over the last minute — the rig monitor already speaks ppm, and
  `48 000.3 Hz` beside it would be the same number twice — with the clock it is against
  stated: the backend stamps on its own clock, which may be the bare crystal, so the figure
  is said against the system clock only where that clock was read beside it and the OS
  says the system clock is synchronised, and otherwise against the computer's own clock;
- the system clock's own status **as the OS states it**: on Linux the `adjtimex` status
  word (`STA_UNSYNC` clear or set) and its `maxerror` estimate; on macOS and Windows *not
  stated*. `maxerror` grows between updates (about 500 µs per second until the discipline
  daemon resets it), so it is shown as what it is — the OS's current bound — and is never
  turned into a "PTP" or "NTP" label. What a PTP-disciplined host actually reports is read
  on pupu and ketunkolo before the Connection page promises any figure.

The Connection page shows per rig *clock: +6 ppm against the system clock · system clock
synced, OS bound ±0.4 ms*
and, once a remote stream exists (stage 3), per pair of rigs the measured relation of their
capture streams. A cross-rig measurement's delay readout states its basis in words; when a
host's clock is unsynced, or no backend timestamp has been validated for it, the delay is
*offset unknown* and the transfer function's phase is marked the way an independent-epoch
trace is today (decision 8b): the magnitude stands, the absolute time does not.

## 5. Discovery and pairing (N5)

Browse lists every rig on the network; each is connected and paired on its own, as today.
The app remembers rigs by `RigId` in `ui.toml` (`UiPrefs.rigs`: id, name, last address, and
the pinned CURVE key fingerprint in network mode) and reconnects them at start; the simulated rig
is never remembered, and an old `reach = "embedded"` entry is dropped on load
(ui-spawns-ac2d D11). A rig not found stays a greyed tab
until it answers or is closed. Names come from the rig and are display only
(`ac2-discovery` already trusts nothing).

## 6. What stays single

- A session is one daemon's. Remote inputs make it reach across; it never lives in two.
- Settings (how the operator reads) are the app's; rig settings (rig monitor, OSC targets,
  max level, programme-meter ballistic) are each rig's, edited on its tab.
- Undo is the app's history of pane edits (`state/undo.rs`) and stays one history across
  every rig's panes; what a daemon does is not undone, as today.
- Cross-rig math traces are offered like any other math: both operands are traces or live
  curves the app already has; the daemon doing the math is the measurement's.

## 7. What is and isn't claimed (N6)

- Two rigs' measurements in one layout are as good as each rig's: nothing is lost by
  showing them together.
- A cross-rig measurement is as good as the two clocks' agreement *and* the validated
  backend timestamps *and* the stated input latencies, and says so; the app never shows a
  cross-rig delay without its basis, and shows *offset unknown* until all three exist.
- Audio between daemons rides the LAN; a lost block is a marked gap, never interpolated.
- No daemon plays a stimulus for another's measurement; the reference is never remote.

## Stages

1. **Many rigs, tabs, mixed panes**, in four parts that each land green:
   - **1a — wire and files** (no UI behaviour change): `RigIdSource` and its files,
     `Welcome { rig_id, name }`, `--name` in every mode, `LayoutPane.rig` and `check()`'s
     refusals, PROTO 72 / session format 36 / rig file 8, `DaemonConfig.name`, `ac2 daemon`
     printing name and id, `FakeOptions` and the fake's `Welcome`, protocol fixtures,
     `WIRE_LOCK` and `docs/protocol.md`.
   - **1b — `App { rigs, active }` with exactly one rig**: every rig field of §1 moved into
     `RigState`, `Conn` per rig, `Msg::Conn(RigId, …)`, `(RigId, Request)`, per-rig
     `sync_link`, prefs keyed by `(RigId, device)`, the rig's name where
     `ConnState::Connected` is shown (top bar, Connection page). Snapshot- and behaviour-neutral: every
     existing test passes unchanged.
   - **1c — many rigs**: Connect… adds a rig, the drop-down, remembered rigs
     (`UiPrefs.rigs`) and reconnect at start, greyed tabs and panes (*unreachable · retrying*, *not connected*), arm line
     and banner naming the rig, Shift+Escape fanned out, quit stopping every rig in
     parallel, windows bound to their rig.
     As built (1c): the active rig stays `AppState.rig`; the others are `others.background`,
     each with a `slot` (its place, fixed for the run; links and requests are matched by
     slot, since a hello can change a rig's id). A background rig's event is handled by
     *visiting* it (swapped into `rig` for the one update), so every reply is applied as on
     the active rig. `View.rig` (`PaneRig::Active | Rig(id)`) landed here rather than in
     1d: a switch pins every pane with content to the rig it was showing, a pane's keys,
     legend and zoom go to its rig, `pane_meas` and the queries never read a foreign pane's
     id against the active mirror, foreign titles read `pupu · …`, and `meas.layout` keeps
     only the rig's own panes (shown again beside the others). Decisions where the note
     was silent: Connect… shows the new rig at once; a foreign pane's menu (or any window
     opened while visiting) is refused with *switch to pupu to open that window*; only one
     simulated rig per app (*Simulated rig is already a rig here*; the embedded daemon this
     once named is gone, ui-spawns-ac2d); the simulated rig is never remembered; a rig reached twice (same id) is closed with *already
     connected*; the drop-down sits innermost on the right of the top bar and opens from
     the palette (*Rigs…*, *Connect a rig…*), no key chord; closing a rig stops and
     releases its stimulus on a thread of its own, quitting closes every link against one
     shared `QUIT_GRACE` deadline. Left for 1d: picker and drag across rigs, `rig` entries
     in the prefs pane layout, `ThisRig` mapping at session load and save, pair panes
     across rigs.
   - **1d — cross-rig panes**: `View.rig`, picker and drag across rigs, pane titles naming
     another rig, P1 storing only `ThisRig` panes, prefs `rig` entries and their resolution
     on reconnect, `ThisRig` mapped at session load and written at save, pair panes.
     As built (1d): no wire, session or rig-file change (no bump). The chip list reads
     every connected rig's rows (`MenuRig`, refreshed between messages while a list is
     open, each rig read by visiting it): a heading per rig (not a stop for ↑/↓), the rig
     shown first, then the pane kinds and *New measurement…*; with one rig it is the list
     of before. Another rig's rows name it (`PaneMenuRow::RigMeas(rig, meas)`,
     `RigMeter(rig, metered)`), so a pick pins the pane to that rig whichever rig handles
     the message; a pick of the shown rig's row, a kind, or a drop of a list row makes the
     pane the shown rig's again. The list now opens on another rig's pane too (it lists
     every rig). Drag stays the shown rig's route (the list is its tree). Layout prefs:
     `[layout.panes.rig] { id, name }` for a pinned pane, absent for one following the rig
     shown; its measurement name waits in `rig_pending` by rig id until that rig is held
     (any slot, any address), then resolves on that rig as `park_gone_meas` does.
     A stored layout (`meas.layout`, from a session) is read for the rig whose
     measurement it is: `ThisRig` and `Rig` of that rig's own id are its panes, `Rig` of
     another stays pinned there (its name kept for the title); the app still writes only
     `ThisRig` panes, so nothing is ever written as `Rig { .. }` (P1 above). Pair panes
     across rigs come from the list's per-rig meter rows. Decisions where the note was
     silent: a newly connected rig gets no pane by itself; choosing a measurement row with
     another rig's pane focused shows it in a pane of the rig shown (the focused-last of
     its kind, else its first), else in a pane split off the focused one, so pinned panes
     are never taken over; a new measurement's or meters' split pane is the shown rig's
     even when split off another rig's pane; closing a rig parks its panes' measurements
     by name (a daemon reached again may have restarted with other ids); a pin to the rig
     shown is its own pane (`settle_pins`), which also covers a remembered rig shown before
     its hello.

   Tests: namespacing is proven in the daemon-free reducer tests (`state/tests.rs`) feeding
   two rigs' mirrors with colliding `MeasId`s, topics and input numbers; the app's e2e tests
   start two fake daemons (`FakeDaemon::start` is per instance) for connect, reconnect and
   the stop; a session saved with `ThisRig` panes loads right on either tab, and a `Rig` pin
   resolves by id after the pinned daemon reconnects on another address.

   *The fake daemon named here was a hand-written test aid since removed: these tests run against the real `ac2d` on the simulated rig.*
2. **Clock reporting and stimulus chips** — daemon state gains the clock lines of §4
   (`PROTO_VERSION` bump), Connection page shows them, `ac2 status` prints them; other-rig
   stimulus chips in the top bar.
   As built (2, PROTO 84): `State.clocks` (`Clocks { system, capture }`, event kind
   `clocks`). `system` is `Synced { maxerror_us }` / `Unsynced { maxerror_us }` from a
   read-only `adjtimex` (modes 0) on Linux — `STA_UNSYNC` alone decides, the bound is the
   kernel's figure unchanged — and `NotStated` on macOS and Windows or when the call fails;
   the control thread reads it every 5 s (the first read goes into the initial state, so a
   fresh daemon is still at rev 0). `capture` is the capture device's
   `SampleClock`: the fan-out keeps a point per 50 ms of audio of the backend's block stamp
   (`capture_ns`, else `callback_ns`: the arrival stamp of the fan-out is quantised by the
   hand-off, the backend's carries only the callback's jitter) against the sample index,
   and fits the last 60 s with the line selftest already used (moved to
   `ac2_core::clock_rate`, segments pooled across breaks); it reads every 5 s of audio and
   says `Measuring` until the segments span 54 s. Committed when anything changes, so a
   Linux rig commits about every 5 s (the bound moves). On a PTP-disciplined host the
   bound reads looser than the discipline daemon's own offset (pupu ±3.0 ms, ketunkolo
   ±0.5 ms against offsets of about 1 µs) and is shown as it is. Text in
   `ac2_scene::clock`: Settings › Connection gets a *Clocks* section with a line per
   connected rig (`pupu · clock: +6 ppm against the system clock · system clock synced, OS bound ±3.0 ms`, the rig
   named only when there are several); `ac2 status` prints `sample clock …` and `system
   clock …` lines and `clocks` in its JSON. The stimulus chips replace stage 1's single
   *kettu's stimulus on* item: one per rig not shown that is armed or playing, beside the
   stop. Decisions where the note was silent: only the capture device is measured (every
   measurement is timed on it; the output's relation to it is the loopback drift); ppm
   shown whole (a minute's fit is good to a fraction of a ppm, the crystal tolerance is
   tens); a replay's clock is `Synthetic` (*none (a replayed recording)*) since its stamps
   are its sample index; the bound reads in µs under 0.1 ms, ms to 1 decimal under 1 s, s
   above; an armed rig's chip reads *kettu armed −24 dBFS*, a playing one
   *▶ kettu −24 dBFS*, and another client's stimulus on a background rig gets a chip too,
   with *· held by alice* (sound from a rig not shown is never silent, whoever holds it);
   chips have no click and no key.
   The basis (PROTO 85): the block stamps are on the backend's own clock, and on ketunkolo
   (JACK2 1.9.22, clocksource tsc, chrony) `jack_get_time()` runs at `CLOCK_MONOTONIC_RAW`'s
   rate — two 30 s runs read jack − RAW +0.26 / −0.16 ppm, jack − MONOTONIC −7.91 / −8.31,
   MONOTONIC − RAW +8.16 — so the PROTO 84 figure was the device against the undisciplined
   crystal: ketunkolo's Babyface Pro, clocked over ADAT from the same reference as the time
   service, read +8 (the crystal's −8.2 showing through), pupu's free-running FF400 +5
   where the kernel's frequency correction of −0.64 puts it at ≈ +5.6. Now a stream that
   can read its stamp clock beside the disciplined one carries an `ac2_audio::StampClock`:
   JACK reads `jack_get_time` through the stream's own client (whatever clock the library
   was built on: JACK2's `CLOCK_MONOTONIC_RAW`, PipeWire's `CLOCK_MONOTONIC`) between two
   `CLOCK_MONOTONIC` reads (rejected when they lie over 20 µs apart, a preemption); the
   fake reads its simulated crystal beside simulated true time. The fan-out
   (`ac2d::capture_clock`) pairs at every hand-off into a second 60 s window, a pair per
   250 ms of disciplined time, fitted with the same line (the disciplined clock's rate
   against the stamp clock), and divides it out of the device's rate
   (`ClockRate::against`); `Measured` carries `against: system_clock` then, and stays
   `Measuring` until both windows span 54 s. Core Audio (host time) and ASIO (the
   performance counter) stamp on undisciplined clocks and neither OS has a disciplined
   monotonic clock to pair them with (the disciplined time scale there is the wall clock,
   which steps; pairing against it with step rejection was left out as untestable here),
   so they carry none and say `against: host_crystal`. Text: *+6 ppm against the system
   clock* only for `system_clock` while the system clock is `Synced`; `host_crystal`, or a
   system clock unsynced or not stated (it then follows only the crystal), reads *+8 ppm
   against this computer's own clock*. Nothing about what disciplines the system clock is
   assumed. The fake backend has `audio_clock_ppm` (the device against true time) and
   `host_crystal_ppm` (the stamp clock against true time) for the daemon tests, which
   reproduce both rigs.
3. **Remote inputs** — after the timestamp and latency study; redesigned then on the list
   in §3.

Settled 2026-10-23 (operator): no tab-switch key; a top-bar drop-down (hidden in the stage
view) carries the rig. Revised 2026-10-27 (operator): slots are each rig's and act on the
active rig; the drop-down is the only rig switch.
