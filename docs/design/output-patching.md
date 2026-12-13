# Output enable: the operator says which outputs may sound, the generator never patches

Issue 29: after a stream reopen, JACK outputs 3–6 stayed unpatched, yet firing `gen pink --out 5`
linked `ac2:out_5` to `system:playback_5` by itself, though the operator had routed it only to a
spare input: a digital-only check reached the DA. Owner decision: whether an output sounds is one
explicit, visible setting per output, never implied by a generator's routes.

## The model

1. **Every stream output has an enable flag**, the same on every backend (JACK, Core Audio,
   ASIO, fake, replay). It is the stream's `StreamConfig::enabled_outputs` (zero-based,
   ascending, each below `output_channels`).
2. **A disabled output is always silent.** The output path writes zeros to it whatever slot is
   routed there: one `AtomicBool` per output in the generator's shared state, set before the
   stream starts and on each toggle, read once per output per chunk in the callback (no lock,
   no allocation, no syscall). The loopback reference taken from a disabled output is silence
   too.
3. **On JACK, enabling links, disabling unlinks only ac2's link.** Enabling links
   `ac2:out_k` to the k-th physical playback port unless it is linked there already (then the
   link stays someone else's). Disabling removes that link only if ac2 made it. Links made
   outside ac2 are never removed and are shown; there is no request that drops one, and a
   disabled output with such a link is still silent, because ac2 writes zeros to it. Other
   backends have no graph: each output is a device channel, and the flag alone decides.
4. **The generator never links or unlinks.** Arming, firing, a route change, a fade's end: none
   touches the graph.
5. **The loopback output is an output like any other**: it must be enabled to carry the
   reference. Naming it enables it: a client's `stream.open` adds the loopback output to the
   enabled set before the config is checked (`stream::normalise`), so a fresh open never
   leaves the transfer and the timing check without their reference. It can still be
   disabled by hand afterwards, and that holds: a resume, a session's reopen, a recovery and
   every other reopen inside ac2d open the stored set as it is, so a loopback output
   disabled by hand stays disabled across a restart.
6. **Refusals.** `gen.arm`, `gen.settings`, `meas.update` of an armed stimulus, `sweep.run` and
   `dynamics.run` naming a disabled output are refused with
   `ErrorDetail::OutputDisabled { output }`. Disabling an output that a generator is armed,
   firing or still fading on is **refused, naming the generator**
   (`ErrorDetail::OutputOwned { output, owner }`), never faded by the toggle itself. That fits
   V4b cleanest: outputs are already owned while armed and through the fade (`fading`,
   `routes_settled`); the toggle reuses the same ownership check, so it only ever acts on an
   output nothing sounds on, and the step of the flag is inaudible. Stopping the generator
   (Esc, `gen.stop`) is the fade.
7. **Open and reopen.** A new `stream.open` enables only the outputs it names (CLI
   `stream open --enable 1-4`) and the loopback output (5). The app's stream dialog compares the new stream's backend and
   output device with the open stream's (with none open, with the rig's stored stream): the
   same ones keep the enabled outputs the new stream still has, as the daemon has them when
   Enter is pressed, and an output newly marked S stays disabled, which the dialog says; on
   another backend or device, or with nothing to compare with, the outputs marked S are
   enabled, the loopback's among them: the operator named them in the dialog. Every reopen inside
   ac2d (driver reset, recovery, link offset, a session's remote inputs) reopens
   `rt.open.config` and so keeps the set. A changed set is stored as the rig's resume stream
   like any stream change, so a restart or power cut reopens with it. What was linked or
   unlinked by hand on the device (item 9) is kept in `rig.json` beside it, so the resume
   after a daemon restart within one boot applies it as a reopen would; after a reboot or a
   power cut it is dropped (item 9).
8. **Upgrade.** `rig.json` 19 → 20: every stored stream (`monitor_stream`, `resume_stream`)
   comes over with every output enabled, the loopback's among them, since before every output
   could sound; the output devices' link records (`output_links`, item 9) start empty. The
   original is kept as `rig.json.v19`. Sessions do not hold the stream: the
   session format is unchanged.
9. **Links changed outside ac2.** A link of ac2's that someone removes is not made again: the
   output shows *enabled, not linked* until it is disabled and enabled. A reopen's new ports
   start unlinked, so the daemon keeps a **record per output device** (the backend and the
   output device as the backend opened it, whether the client named it by id or as the
   default; the last eight devices used): the outputs *held* (enabled, ac2's link removed by
   hand) and the links made outside ac2 from each output. The records are kept in
   `rig.json` (`output_links`: per device `boot`, `backend`, `device`, `held`, `foreign`),
   written when one changes (also right after the audio stops) and read at start, so a
   daemon restart with the host graph still up (every deploy) leaves a held output unlinked
   and makes the foreign links again. They survive daemon restarts within one boot, not
   reboots or power cuts: after a boot the graph is new, nothing in it was removed by hand
   and the host kept no link made outside ac2, so a record whose `boot` is not the host's
   boot now is dropped at the start, held outputs and foreign links alike. The boot is the
   kernel's boot id on Linux, the kernel's boot time on macOS, and the time now less the
   time since boot to 10 s on Windows; a host that cannot tell its boot keeps no record past
   the daemon. Every open with a graph applies
   the record of its device (a client's `stream.open`, a resume, a session's reopen, a
   recovery, a reopen after a replay): the foreign links are made again on the new ports
   first (as the spare inputs' sources are), so they stay someone else's; the held outputs
   are left unlinked; then ac2 links the other enabled outputs. A foreign link that cannot
   be made at the open (the other client not back yet: its port does not exist) is tried
   again at each keepalive, and the record keeps that port, port by port, through readings
   without it until a reading shows the output linked to that port, a reading taken after
   ac2 made it again shows it gone (removed by hand since), or the operator disables the
   output; another port of the same output shown or gone changes nothing for it. A port the
   record no longer lists is no longer tried. A stream on another device
   uses that device's record; going back finds the first one as it was. A stream without a
   graph (a replay, a capture-only one) neither reads nor changes any record.

   The record is never rebuilt at a close nor used up at an open; it changes only by
   evidence and by the operator:
   - **Held grows** when a link reading shows an enabled output whose link of ac2's stood at
     the stream's previous reading and is gone, its playback port still there (an output
     ac2 never linked, or whose playback port vanished, is not held: the playback port is
     looked up at each reading, after the output's links, so one gone mid-stream reads as
     no port whatever else the output is linked to, and a reading of an output without
     its playback port leaves its record as it was).
   - **Held shrinks** only when the operator disables the output (enabled again, it is
     linked), or opens a stream on the device with that output disabled.
   - **Foreign links** of the outputs a reading covers are replaced by what it shows (and
     the ports still to make again, above), each output's ports sorted, so the host's order
     of links is no change.
   - **Confirmation.** A reading changes the record only once audio has flowed after it: the
     newest block taken at least 200 ms after the reading (a block's stamp is when the
     fan-out took it, up to a hand-off and a device period after its capture). Both stamps
     are on the daemon's monotonic clock, never the wall clock, which may step (its
     reference coming and going) and so make a reading look older than the last audio. A
     host dying with the audio shows our ports linked to nothing, or gone, after its last
     audio; such a reading changes nothing. Readings are checked at each keepalive and when
     the stream closes or stops.
   - **Polling limit.** Links are read at the keepalive's pace. At a close ac2 decides (a
     client's close or open, a reopen of its own) they are read once more and the close
     waits up to 450 ms for audio to pass that reading, so a change made just before it is
     seen. When the audio stops (the host or driver ended it), the stream's ports are not
     read again: a change made less than one keepalive (plus the 200 ms) before it is not
     seen, and the next stream makes the link again (or does not re-make a foreign link),
     as the record had it.

   An output enabled on the new stream that was not enabled on the old is linked as usual.
10. **Wire** (PROTO 126). Command `stream.output_enable { output, enabled }` (reply: the
    stream). `OpenStream::links: Option<Vec<OutputLinks>>`, `None` without a graph; per output
    `OutputLink::{Ours { port, others }, Others { ports }, NotLinked, NoPort}`.
11. **CLI and app.** `ac2 stream status` lists each output (`out 3 · enabled · linked to
    system:playback_3 · loopback`, text from `ac2_scene::audio::output_lines`);
    `ac2 stream enable 3` / `ac2 stream disable 3-6`.

## Where

- `crates/ac2-audio/src/patch.rs`: `PatchBook`, the pure planner (enabled set + what the graph
  holds → links to make and remove, never a foreign one), unit-tested; used by `JackPatch` and
  the fake backend's simulated graph (`FakeBackend::patch_graph`, `link_by_hand`,
  `unlink_by_hand`).
- `crates/ac2-audio/src/output/render.rs`: the per-output mute.
- `crates/ac2d/src/stream/outputs.rs`: validation, toggle, link sync and refresh;
  `control/stream_ctl.rs` `stream_output_enable`; `control/generator.rs` `check_owned`,
  `check_free_output`.
- `crates/ac2d/src/rig/upgrade.rs`: `v19_to_20`.

Detection (`stream.detect_loopback`) plays its burst only on an enabled output: naming a
disabled one is refused with `ErrorDetail::OutputDisabled { output }`. On JACK it hears only
through links that exist.
