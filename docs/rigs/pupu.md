# Rig: pupu

Dedicated audio test rig, shared with the archived `ac` project (its profile:
`~/src/ac/docs/rigs/pupu.md`, the authority for wiring and baseline restore). This page holds
what ac2 learned on it.

- **Access:** private (`$AC_HOME/rig-hosts/pupu.access.env`). Never build on the rig; ship
  binaries. Take the rig lock first: `~/src/ac/bin/rig.sh --lock "<who, what>"`.
- **Audio:** RME Fireface 400, JACK 96 kHz / 256 frames / 3 periods, `-S`.
- **Services (systemd user units of mui, lingering):** `jack-ac.service` (jackd; counts as
  started once `jack_wait` sees the server), `ac2d.service` (`Wants=` and `After=jack-ac`, not
  `BindsTo=`: ac2d keeps its stream through a JACK restart and reopens it),
  `snd-fireface-ctl.service` (FF400 mixer control). Restart on failure; logs in the user journal
  (`journalctl --user -u ac2d -u jack-ac`). The old system `jack-ac.service` is disabled.
  `systemctl --user restart jack-ac` leaves ac2d running and the stream reopens by itself
  (about 1 s without audio). A restarted ac2d brings back its measurements but not the audio
  stream: reopen it (step 5 below).
  JACK port order can move (ADAT block before/after analog): check silently before emitting —
  captures 9–14 read exact digital zero when analog is first.
- **Wiring (2026-10-28):** out 2 (AN2) → Genelec 1083 (two-way: woofer and tweeter; on out 1 until
  2026-10-28, older notes say out 1); outs 5/6 →
  cables → ins 7/8 (reference loopbacks; out 5 → in 7 is the stream's); in 1 = measurement mic,
  beyerdynamic MM1 (449350, s/n 34804), **mounted at 90° (pointing up)** → use
  `~/src/ac/beyer/449350_34804_90Grad.txt`; in 2 = Behringer measurement mic "Vilppu behringer #3"
  (acoustic calibrator). Both mic preamps 20 dB with phantom: the SPL calibrations hold only
  there. Full table: *Wiring and FF400 reset recovery*.
  Position (2026-10-13): MM1 at 56 cm from the Genelec on its tweeter axis, 90° grazing.
- **Analog Discovery 2** (used 2026-10-12, removed after; plug it back for an electrical calibration): scope 1+/1- across in 1's hot/cold through 10 µF 100 V electrolytics (+ to the XLR; phantom is on, so the ±2.5 V range needs the AC coupling). Reads the mic's loaded voltage for electrical calibrations: 1 kHz at −50 dBFS on out 1 → ≈0.39 mV. Host setup (udev, Digilent runtime, `~/ad2/` scripts) in `~/src/sys/pupu.md`.
- **Emission ceilings:** −40 dBFS standing, **−50 dBFS on anything that drives the speaker**.
- **Baseline check:** 1 kHz at −60 dBFS on out 5 only → in 7 ≈ −59.8 dBTP (ppm) since 2026-11-15
  (−65.8 before: the rear line inputs were at Lo Gain, see *FF400 line levels*), out 6 → in 8
  the same, other inputs at their floor (2026-10-28; before that out 2 → in 2 −57.7 dBFS); mic room noise ≈ −72 dBFS, with occasional 60–200 Hz
  rumble bursts up to ≈ −53 dBFS.
- **Network:** ufw active (operator approved): `47820/tcp`, `47821/tcp` and `5353/udp` allowed
  from 192.168.9.0/24 only, one rule per port — the RT kernel lacks the iptables `multiport`
  module, so a ufw port *range* is listed but silently not enforced. Also `47820/tcp`,
  `47821/tcp` from 100.100.44.45 (rantu over the VPN; a further firewall between the VPN and
  this LAN must allow those ports too). mDNS does not cross the VPN: connect by address. ac2d
  warns at start that ufw is enabled; remote clients connect regardless. Clients authorized:
  `ketunkolo` (192.168.9.25), `rantu` (100.100.44.45), `ac2pi` (mui's CLI on the netbooted
  Pi 4, 192.168.9.249) and `ac2pi-kiosk` (that Pi's kiosk UI, which shows pupu's SPL meter;
  image and setup in the sys repo, `ac2pi/`).
- **Operator policy:** pupu is the ac2 agent's machine to deploy to and restart, and the ac2 app
  on ketunkolo may be (re)started freely. Emission ceilings above still apply; anything louder
  needs the operator's approval for that run. Other changes on ketunkolo (system config, non-ac2
  software) need asking.

## Deploying a build

Hosts: daemon on pupu (192.168.9.27), app on ketunkolo (192.168.9.25, X display `:0`). Both keep
binaries in `~/ac2-test/bin`, the previous set in `~/ac2-test/bin.prev`. Wrap every `ssh` in
`timeout` with `</dev/null`; start long-running processes with `setsid nohup … </dev/null &`.

1. Build locally: `cargo build --release -p ac2d -p ac2-cli -p ac2-ui` (never on the rig).
2. Ship: on each host `cd ~/ac2-test && rm -rf bin.prev bin.new && cp -a bin bin.prev && mkdir
   bin.new`, then `scp target/release/{ac2d,ac2,ac2-ui} mui@<host>:ac2-test/bin.new/`; to pupu
   also `scp tools/release/{deploy-check.sh,deploy_check.py} mui@192.168.9.27:ac2-test/bin.new/`.
3. Capture, then swap. Capture the state on pupu just before the stop, with the daemon still
   running (the old `ac2` talks to the old daemon):
   `cd ~/ac2-test && bin.new/deploy-check.sh capture deploy-before.json --ac2 bin/ac2` (an
   older capture there is not replaced without `--force`). It prints the counts and exits 0;
   a `NOT READ` line names what it could not read (an `ac2` from before the script prints no
   PROTO: pass `--skip proto` to both calls then; a daemon before PROTO 112 has no resume
   stream at start: at the deploy that brings 112, pass `--skip resume-stream-at-start` to
   both calls). The on-disk checks need pupu's own files,
   so both calls run on pupu; if `bin/ac2 status` there does not reach the daemon locally,
   give both `--remote 192.168.9.27` (its key pinned on pupu with `ac2 auth pair`).
   Before each stop, note which `ac2:out_*` are connected to physical ports
   (`jack_lsp -c`): a stream opened afterwards connects only its loopback output and the
   outputs named with `stream open --stimulus <outputs>`, so reopen with exactly those.
   Then swap: on ketunkolo `pkill -x ac2-ui`; on pupu `systemctl --user stop ac2d` (SIGTERM: clean
   shutdown flushes the autosave and SPL logs), then `cp -f bin.new/* bin/` on both (`cp`, not a
   directory swap, keeps `ac2-jack-dut` in pupu's `bin/` for `tools/crosscheck`).
4. Start the daemon on pupu: `systemctl --user start ac2d` (flags in
   `~/.config/systemd/user/ac2d.service`: `--listen tcp://0.0.0.0 --name pupu`; a `--max-level` left there stops the start with
   "unexpected argument": take it out).
   Check `journalctl --user -u ac2d -n 30`: "autosave restored … no audio I/O opened" is
   normal.
   The **max level** is the rig's one level limit, kept in `~/.config/ac2/rig.json` with who
   set it: pupu runs at −20 dBFS, ketunkolo at −10. Any client lowers it — Settings › Audio I/O, or
   `bin/ac2 --remote 192.168.9.27 gen max-level -60dbfs` — and a raise takes the level twice
   (`gen max-level -20dbfs --confirm -20dbfs`) with nothing armed or playing. Agents do not raise
   it. A restart starts at the stored level. The daemon log's `ac2d::audit` lines
   say who changed it. A start that reads no level (no `rig.json`, one set aside as damaged, or one
   holding no level), and one on a level from the previous copy or from the format version before,
   comes up at −50 dBFS (or lower, where that level was) and stores that: the operator
   raises it by hand.
5. Reopen audio. With resume stream at start on (`bin/ac2 --remote 192.168.9.27 rig
   resume-stream-at-start on`, kept in `rig.json`; `ac2 status` AUDIO *at start* says what a
   restart reopens) the daemon reopens the stream that was open at the stop by itself, outputs
   and loopback included, the generator disarmed: check `ac2 status` and skip the open below.
   It reopens nothing after a `stream close`, and a stream that does not open as stored (the
   journal says why) opens nothing with outputs: it is tried for two minutes after the start
   (`ac2 status` *at start*: "resuming: waiting for …"); on "not resumed", open it by hand
   (from ketunkolo). A JACK server restarted at another rate or buffer size is "does not open
   as stored" too, until a client opens the stream at the new one:
   `bin/ac2 --remote 192.168.9.27 stream open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`.
   Use the inputs and outputs the operator had (lately `--in 1-10`; the old autosave's
   `session.json` records them). Restored measurements resume.
   Compare on pupu (after the salvage below when the session format changed):
   `cd ~/ac2-test && bin/deploy-check.sh compare deploy-before.json --ac2 bin/ac2`. One line per
   check; exit 0 only when all are `ok`. It covers PROTO and the format versions on disk
   (`rig.json`, `calibrations.json`, autosave `session.json`, rig logs `logs.json`), the stored max
   level, each input's kind, mic and active curve and the calibrations, the rig meters
   (ids, names, limits), monitor at start, resume stream at start (and the stream it
   reopens), network, the stream, measurement and trace counts and
   which run, each rig meter's log and band log (same file, same header, more rows, a new run
   number; a new log file or a header change is always a `DIFF`), damaged or other-version
   files the daemon reports, and any new set-aside name in `~/.config/ac2` and `~/.local/share/ac2`
   (`*.v<N>`, `*.session-v<N>`, `*.damaged*`, `*.unnamed-<t>`, `*.ended-<t>`, `*.unrestored`, `*.set-aside-<t>`, and
   every entry added to a `*.damaged-files`, `*.unnamed-files` or `*.old-version-files`
   directory). The compare first prints when the capture was taken and by which build; `WARN:
   the daemon has not restarted since the capture` means the stop/start did not happen.
   A rig meter's run reaches the disk a moment after the stream opens: a `DIFF` on its run
   that says "rerun the compare in a few seconds" goes away on a rerun once the stream is open. A change the deploy makes on purpose is stated, not
   ignored: `--expect-proto N`, `--expect-session-format N`, `--expect-rig-format N`,
   `--expect-cal-format N`, `--expect-rig-logs-format N`, `--expect-max-level DBFS` (the
   stored max level after the start; one in force but not stored is `NOT CHECKED`), `--allow-new
   'rig.json.v17*'` for a set-aside the deploy is known to make. An `--expect-*-format N` also
   takes the daemon's report of that file set aside as another format version, this build
   reading N (`ok: … (expected by --expect-rig-format N)`), but only when the file was moved:
   one left in place reads `DIFF: … could not be set aside`; any other new report is a
   `DIFF`, its `reason` first. An autosave `off_this_run`, `failed`, or `off` where it was
   on, after the deploy is a `DIFF` too (its folder held or unwritable: the session is not
   kept), as are rig logs held this run (`rig logs, … → held this run`). The deploy that brings PROTO 113 captures from a daemon whose reports
   carry no cause: pass `--skip damaged-files` to both the capture and the compare of that
   deploy only, and read `ac2 status` after it instead. Every `DIFF` and `NOT CHECKED`
   line goes in the deploy log with what was done about it; a `DIFF` on the max level is the
   case below (the operator raises it back with `gen max-level <dBFS> --confirm <dBFS>`), one on a rig meter's log run
   means the stream was not reopened before the compare. From another host only the daemon's
   view can be compared (`--remote 192.168.9.27 --no-files`).
6. App on ketunkolo:
   `cd ~/ac2-test && DISPLAY=:0 setsid nohup bin/ac2-ui --remote 192.168.9.27 > ui-net.log 2>&1 </dev/null &`.
   Screenshot: `DISPLAY=:0 xfce4-screenshooter -f -s <file>`.

The Pi kiosk is the third host: cross build with `~/src/sys/ac2pi/build-ac2.sh` (steps in the
sys repo), then restart the kiosk after the nfsroot update — an old kiosk is refused at the
protocol check. If the cross build fails on types the checkout no longer has, it reused stale
crates: `find crates -name '*.rs' -exec touch {} +` and rebuild.

**The deploy that brings the rig logs' own manifest (one time).** Before it, the rig meters'
log folder `~/.local/share/ac2/rig-logs` is named by a `session.json` in the session format;
from it on, by `logs.json` (`ac2-rig-logs` 1), and the new daemon has no reader of the old
one. At its first start it sets the whole folder aside once as `rig-logs.session-v<N>` (N the
session format, 54 at the time of writing), reports it as other format (`ac2 status`: `rig meters'
logs rig-logs set aside: written by format 0, this build reads 1; a rig logs folder in session
format 54, from before the rig logs had a format of their own; the rig meters' logs and Leq
windows start anew · kept as rig-logs.session-v54`; the app: **OTHER FORMAT · rig meters'
logs**), and every
rig meter starts a new log and its Leq windows again; the old CSVs stay in the set-aside
folder. Export each rig meter's Leq history before the stop if it is wanted (`spl leq export
--meas <name> -o <file>`). Capture and compare with this build's `deploy-check.sh` (copied to
`bin.new` in step 2, which step 3 runs): its capture finds no `logs.json` and so records no
rig logs format and no rig meter log. Compare with
`--expect-rig-logs-format 1 --allow-new 'rig-logs.session-v*'`; expected then: `ok: rig logs
format (rig-logs/logs.json) 1 (expected; was no file)`, the set-aside report `ok … (expected
by --expect-rig-logs-format 1)` and `ok: new set-aside data:rig-logs.session-v<N> (expected by
--allow-new)`, and one `DIFF` per rig meter with a log, `rig meter K (<name>) log file, none →
spl/<new>.csv`: the new log, which is the point of this deploy; note it in the deploy log. That
line is a `DIFF` only once the new log has a file at compare time (the stream reopened and the
meter logging); before that the meter reads `NOT CHECKED` (no file named for it before or
after): rerun the compare a few seconds later. Any other `DIFF` is not expected. The two flags
are for this one deploy only: a later deploy that passes them hides a real change. Should the folder not be moved (`rig logs, … → held this run`),
the meters run without a log: move `rig-logs` away by hand with the daemon stopped and
start it again. A session format change in a later build leaves `rig-logs` alone.

**When the session format changes**, a daemon from upgrade-versioning piece 6 on upgrades an
autosave of the format the hosts last ran (the floor, `ac2_traces::session::FLOOR`, 54 when
it was built) by itself at start: no salvage, the original manifest kept as
`~/.local/share/ac2/autosave/session.json.v<N>` (and `session.prev.json.v<N>` beside it);
compare with `--allow-new 'autosave/session.json.v<N>' --allow-new
'autosave/session.prev.json.v<N>'` (N the old format; the check matches each glob against the
path under the data folder and against the file name) and without `--expect-session-format`:
that flag also calls an autosave set aside as another format "expected", and here that would
be one whose original could not be kept, which is not expected. The session format line then
reads the old format (nothing changed yet, so nothing written) or a `DIFF <N> → <new>` (the
first change written), both expected; an `autosave.v<N>-…` set-aside is not. A recovery
copy of unsaved changes (`autosave.replaced`, there when a New or Open replaced unsaved
changes before the stop) is never upgraded: one of the old format is set aside as
`autosave.replaced.v<N>` (`-<unix time>` appended when that name is taken), and *Recover
previous* is not offered for it. Its set-aside is then expected: add `--allow-new
'autosave.replaced.v<N>*'` when the capture showed a recovery copy, and bring it back, if
wanted, with `session salvage` as below.
Only an autosave older than the floor (a host skipped a deploy) is set aside as
`~/.local/share/ac2/autosave.v<N>-<unix time>` (N the old format), the start empty; then,
after step 5 (audio reopened with the
operator's inputs, so the running measurements can start), bring it back from ketunkolo;
the CLI reads the folder, so copy it over first (pupu's daemon listens on the network only):
`cd ~/ac2-test && scp -rq mui@192.168.9.27:.local/share/ac2/autosave.v<N>-<time> /tmp/ && bin/ac2 --remote 192.168.9.27 session salvage /tmp/autosave.v<N>-<time>`.
(ketunkolo may lack pupu's SSH host key; then copy by way of the build host, `scp -3`.)
It makes each measurement again with its settings, colour, layout, delay and tracking, how
its live curves read and its EQ sets (a pane layout of an older shape is not mapped: that
measurement opens with the default layout, and the summary says so),
puts each stored trace back under its measurement, rebuilds math traces, starts what was
running, and prints a table of what was restored or skipped and every setting not read as
saved; keep that summary in the deploy log below. It does not bring back the SPL meters'
per-second Leq history (their windows start again; before the deploy, `spl leq export
--meas <name> -o <file>` keeps it), a mic curve applied to a trace after capture, walks,
plans, other rigs' inputs or run numbering: the summary's "not brought back" lines count
them. A second run makes nothing twice that a run before made: a measurement here with the
same settings, offset, delay and EQ set names, and under it a trace of the same name imported
from the same file; anything else (a measurement made again by hand under the same name) is
made beside it, and its traces are counted on the summary's "also" line. Then compare (step 5) with `--expect-session-format <new>
--allow-new 'autosave.v*'`: measurements and traces are compared by name, so the salvaged ones
match what was captured.
The rig settings (`~/.config/ac2/rig.json`: max level, output labels, rig meters,
cue targets, paired rigs) and the calibration store (`~/.config/ac2/calibrations.json`)
survive unless their own format changes. A `rig.json` one format version back (21 for a 22
daemon) is upgraded by the daemon at start and read as a current file: the original is kept
as `rig.json.v<N>` (`-<unix time>` appended when that name is taken; a copy with the same
bytes already there is reused), the journal says so in one INFO line (`rig settings …
upgraded from format version 21 to 22; the original is kept as …`), and everything in it is
in force, the max level at −50 dBFS or lower as below; `convert.py --rig` is not needed for it. Damage in it
costs what it costs in a current file (the item, reported as a damaged file). The file is
never moved away: a cut or failed write leaves the old file, read again at the next start. The upgrade 21 → 22
holds the max level to −50 dBFS at most (a lower one is kept), set by nobody, as the file of
before does not hold what the host's `--max-level` allowed. An
upgrade that would leave another max level is refused and reported as a damaged file: the
original is kept as above and `rig.json` holds only the max level, no higher than the file
held (or −50 dBFS if lower); set the rest again from the kept copy. A refused file whose
level cannot be read (missing, or written twice with one value not a level) holds no level:
the start is quiet. If the original cannot be copied (disk full, directory not writable),
`rig.json` is left as it is and the upgrade is in force in memory only, reported as a
damaged file that is not stored: every settings change is refused until space is freed and
ac2d restarted, except a lowering of the max level, which takes force for that run only
(journal: "for this run only, not stored"); a raise stays refused, even back to the file's
level, and the next start does not know of the lowering and takes its level as this start
did. A damaged current-version `rig.json`
(torn, or a part lost) that cannot be copied to `rig.json.damaged-<time>` is the same
not-stored case: what was recovered is in force, a lowering takes force for the run only, and
every other change is refused until space is freed and ac2d restarted. An unreadable
`rig.json` (never written over) takes a lowering the same way, and so does a writable one
whose write fails (disk filled or remounted read-only since the start); there a raise whose
write fails stays refused. Any other format change: the old file is set aside
as `rig.json.v<N>` / `calibrations.json.v<N>` (`-<unix time>` appended when that name is
taken; N the old format; never deleted) and nothing is read from it. When a converter for
that change exists (PROTO 106: *Deploying PROTO 106* below), stop the daemon, convert the set-aside file, put it back under
its own name and start again; without one, set the max level, labels, meters and cues again
from the old file and redo the electrical calibration with the operator.
A deploy that set `rig.json` aside (a format change without conversion, a damaged file) starts
the max level at −50 dBFS: the compare names it (`DIFF: max level, <before> → -50.0
dBFS`) with the set-aside file; the operator raises it back to the level before with
`ac2 gen max-level <dBFS> --confirm <dBFS>`.

**The deploy that brings the one max level (PROTO 151, `rig.json` 22), one time.**

1. First, before any new binary starts anywhere: look for `--max-level` in every host's start
   command, and note where it is. With it the new daemon exits at once, naming the option, and
   plays nothing. Do not take it out yet: an old daemon that restarts without it runs at its
   default bound of −10 dBFS, above pupu's −20.
   - pupu: `grep -r max-level ~/.config/systemd/user/ac2d.service*` (the unit and its drop-ins).
   - ketunkolo has no unit: `tr '\0' ' ' < /proc/$(pgrep -x ac2d)/cmdline`, and the command
     that starts it.
   - The CM4 and the Pi 4: `AC2D_ARGS` in `/etc/ac2pi/ac2d.conf`.
2. Capture with the deploy check script of the build that runs. Then per host: stop the old
   daemon, take the option out (pupu: `systemctl --user daemon-reload`; the CM4: between
   `ac2pi-rw` and `ac2pi-ro`), swap the binaries and start as above.
   Every host comes up at −50 dBFS, or at its own level where that was lower.
3. **Only with the operator's explicit yes to this step**, and with nothing armed or playing,
   the levels are set once: `ac2 gen max-level -20dbfs --confirm -20dbfs` on pupu, and
   `ac2 gen max-level -10dbfs --confirm -10dbfs` on ketunkolo, the CM4 and the Pi 4. Without
   that yes the hosts stay at −50 dBFS.
4. Compare with the new script: `--expect-max-level` as each host was left (`-20`, `-10` or
   `-50`), `--expect-proto 151`, `--expect-rig-format 22` and `--allow-new 'rig.json.v21*'`.

When an enum in the app's `ui.toml` loses a value, the app drops the whole section holding it
(no compatibility shims): edit the value on ketunkolo and the Pi with the app stopped.

### Deploying PROTO 106 (one time)

PROTO 106 changes the shape of `rig.json`, the calibration store, the authorized-clients file
and the plan files (table in `docs/design/protocol-next.md`, *Versions and deploy*). The
106 daemon has no reader of the old shapes: `tools/proto-next/convert.py` rewrites them once,
with the old daemon stopped, before the first 106 start. No 105 client talks to a 106 daemon
or the other way round, so every host and client moves in the same window. The converter
keeps each original beside it as `<name>.pre106` (`.pre106.1`, … on a second run) and leaves a
file already in the new shape alone.

Files per host (defaults; a unit or launcher that passes `--settings`, `--cal-store`,
`--plans` or `--authorized` names others: convert those):

- `~/.config/ac2/rig.json` → `--rig`
- `~/.config/ac2/calibrations.json` → `--cal`
- `~/.local/share/ac2/plans` → `--plans` (skip when it does not exist)
- `~/.config/ac2/authorized_clients` → `--auth` (exists only where the network was ever on)

What does not carry over: the autosave (session format 49) is set aside at the first start
as `autosave.v49-<time>`, and comes back only by `session salvage` (above); the SPL meters'
Leq/SPL logs start again (the old CSV files stay on disk, the 106 daemon does not read them);
raw captures recorded under 105 are not replayed (keep the WAV).

**Every host, before the stop**

1. Nothing armed, firing or recording (sweep, dynamics, walk, recording); generator off.
2. Export what must be kept: `ac2 session save <name>` (or `session export`) for a session,
   `ac2 spl leq export --meas <name> -o <file>` for every SPL meter's history. A meter's
   history is written on its own host with that host's CLI, then copied off.
3. Note the binaries' revision to roll back to (`bin.prev-<rev>` below).
4. The runtime directory: 106 serves the local pair on ipc sockets in `$AC2_RUNTIME_DIR`,
   else `$XDG_RUNTIME_DIR/ac2`, else `<temp>/ac2-<user>`. It must be the daemon user's own,
   mode 700, and short (a socket path over 107 bytes is refused). No host sets
   `AC2_RUNTIME_DIR`: every daemon takes the user manager's `XDG_RUNTIME_DIR`
   (`/run/user/<uid>`), and a CLI on the same host finds it only with the same value (hence
   the `XDG_RUNTIME_DIR=` in every `sudo -u ac2` command on the meters).
5. Note pupu's max level line (`ac2 --remote 192.168.9.27 gen max-level` with no level, or
   Settings › Audio I/O in the app: −20.0 dBFS): it must read the same after.

**pupu (rig daemon with network clients)**

1. Stop every client first (ketunkolo's app, both Pis' kiosks, any CLI, ac2-remote): from
   the stop until all are updated, a client is refused at the protocol check.
2. `systemctl --user stop ac2d && systemctl --user disable ac2d` (disabled: a reboot or a
   restart on failure in the window would start an old daemon on new files, or the reverse).
3. Ship the 106 binaries to `~/ac2-test/bin.new-<rev>`; keep `bin` as `bin.prev-<rev>`.
4. Copy `tools/proto-next/convert.py` to pupu and run it as mui (the daemon's user; a file
   owned by another user is refused):
   `python3 convert.py --rig ~/.config/ac2/rig.json --cal ~/.config/ac2/calibrations.json --plans ~/.local/share/ac2/plans --auth ~/.config/ac2/authorized_clients`.
   Keep its output in the deploy log. Check `ls -l ~/.config/ac2/*.pre106*`.
5. `cp -f bin.new-<rev>/* bin/`, then `systemctl --user enable --now ac2d`.
6. Verify (*Every host, after the start*), then reopen audio (step 5 of *Deploying a build*) and
   salvage the autosave (above).

**ketunkolo (app host with its own ac2d)**

Its own ac2d is a plain process of mui started by hand (no unit, no path flags, default
directories), so nothing restarts it in the window.

1. Stop the app (`pkill -x ac2-ui`) and the daemon (`pkill -TERM -x ac2d`; SIGTERM lets it
   write its autosave). Check none is left (`pgrep -x ac2d`).
2. Ship the binaries as on pupu.
3. Convert as on pupu, as mui, on ketunkolo's own files (it holds its own `rig.json`,
   calibration store and authorized clients, and the client keys in `~/.config/ac2/keys`,
   which do not change).
4. `cp -f bin.new-<rev>/* bin/`, start the daemon (`cd ~/ac2-test && setsid bin/ac2d >>
   ac2d-local.log 2>&1 &`), open its audio as the last deploy-log row for ketunkolo gives it
   (`bin/ac2 stream open --backend jack --in … --outputs … --loopback-out … --loopback-in …
   --remote-in "pupu:1"`: the words of 105's `session open`, under `stream open`), salvage its
   autosave as on pupu, and start the app (`start-ui.sh`). Its `~/.config/ac2/ui.toml` (rig
   list, layout) is read as it is. Verify against both daemons (its own, and
   `--remote 192.168.9.27`).

**Standalone meters (the CM4 at 192.168.9.33, the netbooted Pi 4)**

Unattended, with nightly power cuts: a start in the window must find either the old binary on
old files or the new binary on new files, never a mix. So the files are converted and synced
before the new binary is in place, and the units stay disabled between the two.

Both run the same image: the daemon is the user unit `ac2d.service` of user `ac2` (lingering;
`/usr/local/bin/ac2d --listen tcp://0.0.0.0`, no path flags, so the default files under
`/home/ac2`), the kiosk is the system unit `ac2-kiosk.service`. Log in as mui; the `ac2`
user's units are reached with
`sudo -u ac2 XDG_RUNTIME_DIR=/run/user/$(id -u ac2) systemctl --user …` (written `uctl …`
below). On the CM4 the root is read-only and `/home/ac2`'s config and data are bind mounts
from `/data`, writable all the time: the conversion needs no rw root, only the binaries do.
The Pi 4's root is NFS, always writable; `ac2pi-rw` and `ac2pi-ro` do nothing there.

The meter itself lives in `rig.json` (a rig SPL meter, opened with its audio by the daemon at
every start), so it comes back from the converted file with no session work; the autosave
holds only what was added by hand. The kiosk's `ui.toml` (its pane pinned by measurement name)
is read as it is.

At every start the daemon unit runs `ac2-selfpair` (`ExecStartPost`), which appends the kiosk's
line from `ac2 --json auth pair … | jq -r .authorized_clients_line` to `authorized_clients`
when the kiosk's key is not in it. The 106 CLI prints that line with a role (`viewer`), which
the 106 daemon reads; a line from a 105 CLI has none, and one such line sets the whole file
aside. So `ac2d`, `ac2` and `ac2-ui` are installed together, never the daemon alone. A key
listed twice also sets the file aside, so the script must look for the key alone (the line's
second field): one that looks for everything after the name finds `<key> viewer` missing
beside the converted `<key> operator` and appends the key a second time. The script that
matches by key is installed with the binaries, before the first 106 start.

1. Export the meter's Leq history on the meter with its own CLI (*every host*, step 2), as
   `ac2` (`sudo -u ac2 XDG_RUNTIME_DIR=… ac2 spl leq export …`), and copy it off. Save by name
   anything in its session that must be kept (`ac2 session save <name>`).
2. `sudo ac2pi-rw` first: unit enablement lives on the root (`/etc/systemd/system`, the `ac2`
   user's `~/.config/systemd/user`), so nothing can be disabled while it is read-only. From
   here to step 6 the root is writable: `sync` after every step.
3. `sudo systemctl disable --now ac2-kiosk`, then `uctl disable --now ac2d`; `sync`.
4. `python3 -V` (the converter needs only the standard library). Copy `convert.py` to the
   meter and run it as the daemon's user:
   `sudo -u ac2 python3 convert.py --rig /home/ac2/.config/ac2/rig.json --cal /home/ac2/.config/ac2/calibrations.json --auth /home/ac2/.config/ac2/authorized_clients`
   (`--plans /home/ac2/.local/share/ac2/plans` when that directory exists). Check
   `sudo ls -l /home/ac2/.config/ac2/`: every converted file owned by `ac2`, mode as before,
   its `.pre106` beside it; the kiosk's key once in `authorized_clients`. `sync`.
5. Only then the binaries: keep the old ones (`/usr/local/bin/ac2d` → `ac2d.prev-<rev>`,
   likewise `ac2` and `ac2-ui`), install all three 106 ones, the `ac2-selfpair` that matches
   by key (above; from the sys repo) and the revision file (`/usr/local/share/ac2-revision`),
   `sync`.
6. `uctl enable --now ac2d`; `uctl status ac2d` shows it active with `ac2-selfpair` exited 0
   and no restart after it. Verify (below): the SPL meter running and calibrated,
   `authorized_clients` not set aside and no name in it twice
   (`sudo awk '!/^#/{print $1}' /home/ac2/.config/ac2/authorized_clients | sort | uniq -d`
   prints nothing). `sudo systemctl enable --now ac2-kiosk`: the kiosk
   shows the meter. `sync`, then `sudo ac2pi-ro`: the CM4 ends read-only.
7. From pupu: `ac2 --remote <meter> status` shows the meter running and no damaged file.
   After the next power cut, check again from pupu: the meter came back by itself, metering,
   with its calibration.

A meter never stays with its units disabled: a power cut would bring it up metering nothing,
with nobody there. At the first surprise in steps 3 to 6 (a converter error, a file set aside,
a unit that does not stay active), go back at once: put each `<name>.pre106` back under its
own name, the `prev-<rev>` binaries and the old `ac2-selfpair` back in place, `sync`, enable
`ac2d` and `ac2-kiosk`, check the meter is metering on 105, `sudo ac2pi-ro`. Then find the
cause off the meter, on copies of its files.

The Pi 4 boots from `/srv/ac2pi/rootfs` on the build host: its binaries can be staged there,
but its files are converted first all the same. A meter that is off during the window gets the
whole sequence at first contact, before its unit is enabled on the new binaries; until then it
keeps the old binaries and the old files.

**Every host, after the start**

1. Verify on the daemon's host (or `--remote` from pupu / ketunkolo):
   - `ac2 status`: no `damaged` row (`ac2 --json status`: `damaged_files` empty). A damaged
     row names the file and where it was set aside.
   - `ac2 auth list`: every key there, each with the role it should have (the converter made
     every app key an `operator`; make a viewer one with `ac2 auth role <name> viewer`); the
     paired and admitted rigs as before.
   - `ac2 rig status`: the rig SPL meters back, with their cues; `ac2 cal list`: the
     calibrations back, sensitivities as before (compare with the deploy log).
   - every client connects: ketunkolo's app, both kiosks, the CLIs on rantu and the Pi 4,
     ac2-remote after its update.

**A 106 daemon started on unconverted files**

It starts without them and says so in `status` (`damaged` rows): an old `rig.json` or
calibration store is set aside as `rig.json.v11-<unix time>` / `calibrations.json.v4-<unix
time>`, an authorized-clients file without roles as `authorized_clients.damaged-<unix time>`.
Stop and disable the unit, run the converter on the set-aside file, move it back under its own
name (owner and mode kept), `sync`, enable and start. The first start has already written a
fresh `rig.json`: the converted file replaces it.

**Rollback to 105**

1. Stop and disable the unit (and the clients, which must go back too).
2. Put each `<name>.pre106` back under its own name (the newest `.pre106.N` is the latest
   run's original). A 106 start rewrites `rig.json`, so the 105 one exists only in the
   backup. `session save`s made under 106 do not open in 105.
3. `cp -f bin.prev-<rev>/* bin/` (a meter: `sudo ac2pi-rw`, the three `*.prev-<rev>` files
   back in `/usr/local/bin`, `sync`, and `sudo ac2pi-ro` after the start), enable and start;
   verify as above.

### Deploying PROTO 107 (one time)

*A record of the deploy done on 2026-11-30 (deploy log), not a procedure to repeat: the
converter's `--logs` it describes no longer exists. A log of an older version is now set aside
by the daemon, and that meter starts a new log.*

PROTO 107 carries three features: tracked clocks (a free-running remote interface such as the
CM4's USB mic resampled on the taking rig, `docs/design/tracked-clocks.md`), Art-Net from port
6454 answering ArtPoll with sACN beside it, and clock trust from the RTC (the logs' rows and a
power cut's gap on a clock the RTC vouches for). A 106 and a 107 build refuse each other at the
protocol check (clients and the rig-to-rig links alike), so every host and client moves in one
window, as in the 106 round.

On disk, against 106:

| file | 106 → 107 | converter option |
|---|---|---|
| `rig.json` | 12 → 13: `sacn_target` (`null`, no sACN output) | `--rig` |
| raw-capture sidecars (`*.ac2rec.json`) | 4 → 5: `remote_timing`, one entry per remote channel, placed `exact` from frame 0 (nothing was resampled before tracking) | `--recordings` |
| SPL log / band log | v3 → v4 / v2 → v3: the clock values `rtc` and `synced_rtc`; first line only, every row kept | `--logs` |

Unchanged: the session format (50), the calibration store (5), plan files (1), the
authorized-clients grammar. The autosave and `rig-logs` are set aside only when their session
format differs, so they carry over; a log is set aside only when its own version differs, which
the converter's `--logs` run prevents. A sidecar's `software.protocol` is a note, not a check.
The proof is the diff of each constant and format against 106 (and the converter's samples,
loaded whole by `crates/ac2d/tests/it/converted.rs`), not a 107 start on a copy of a host's
files: that is unproven until the first host starts.

Nothing new to configure at the deploy: no daemon flag was added. sACN stays off until a target
is set (`ac2 sacn target …`, or **sACN target** on the Rig monitor page). Art-Net, where a
target is set, now sends from port 6454 and answers ArtPoll there; pupu's firewall (above)
allows no `6454/udp`, so a console on the LAN does not find pupu by ArtPoll until that rule is
added (output is not affected). The RTC is read from `/sys/class/rtc`; its vouch for the clock
is kept in the runtime directory (`rtc-vouch.json`), made by the daemon. The default link
offset grew by the tracking margin, +0.5 ms at 96 kHz (+0.8 ms at 48 kHz: the kernel's 28 samples and
0.2 ms of servo error, `remote/mod.rs` `tracking_margin`), on every stream with a remote input,
tracked or not: where the offset is the default, `Wait for remote inputs (link offset)` reads
that much more than under 106; a set offset above the new default is unchanged.

**Every host, before the stop:** as for 106 (above), and `df -h ~/.local/share/ac2` (meters:
`/home/ac2/.local/share/ac2`): every converted log is on disk twice until its backup is deleted
(three times where the filesystem has no hard links), and the converter refuses a log without
room for its copy plus 64 MiB.

**The converter run** (pupu, ketunkolo and the meters, each in place of the 106 run in its steps
above; the units stopped and disabled first, as there: `systemctl --user disable --now ac2d`,
on the Pis `uctl disable --now ac2d`). Copy `tools/proto-next/convert.py` to the host and run it
once, as the daemon's user, with that user's environment:

- pupu and ketunkolo, as mui:
  `python3 convert.py --rig ~/.config/ac2/rig.json --recordings ~/.local/share/ac2/recordings --logs ~/.local/share/ac2`
- the meters:
  `sudo -u ac2 XDG_RUNTIME_DIR=/run/user/$(id -u ac2) python3 convert.py --rig /home/ac2/.config/ac2/rig.json --recordings /home/ac2/.local/share/ac2/recordings --logs /home/ac2/.local/share/ac2`,
  then `sync`.

The recordings are in `~/.local/share/ac2/recordings`, flat, unless the unit passes
`--recordings` (`systemctl --user cat ac2d`); the directory exists once the host has recorded:
where it does not, leave `--recordings` out (a directory that cannot be listed stops the whole
run before anything is converted). The 106 round's other files are already current: `--cal`,
`--plans`, `--auth` are not needed.

What the run does and says:

- It refuses to start while a daemon holds `ac2d.lock` in the runtime directory its environment
  names, and holds that lock itself while it runs. On the Pis, `sudo -u ac2` without
  `XDG_RUNTIME_DIR=/run/user/$(id -u ac2)` looks elsewhere and cannot see the daemon: hence the
  variable.
- `rig.json`: a 106 file gains `sacn_target` alone; the original kept as `rig.json.pre106.N`
  (the 106 round's backup holds `.pre106`; none is written over).
- Sidecars: only `*.ac2rec.json` is read and rewritten, never a WAV; each original kept as
  `<name>.ac2rec.json.pre107`. A sidecar already at 5 is reported current; a 105 capture
  (sidecar 3) is refused, stays as it is and remains unreadable (keep the WAV).
- Logs: every `*.csv` under `--logs` whose first line names an SPL or band log (the autosave,
  saved sessions and the rig meters' logs); the first line rewritten, the rows streamed into the
  new file; the original kept as `<name>.v3-<time>` (band: `.v2-`), a hard link to it. A log
  without room is refused, the rest converted, and the run exits non-zero; so does a `--logs`
  directory with no log in it, converted or not (`<dir>: nothing to convert`: a wrong path).
- A second run changes nothing; it exits 0 where nothing was refused (see the next point).
- A non-zero exit is not a failed run by itself: a host that still holds files of older
  versions (sidecars at 2 or 3, logs inside set-aside `autosave.vN` directories, which `--logs`
  on the data directory walks too) has each of them refused by name and the rest converted.
  Read the lines, not the exit code.
- A rehearsal on copies needs a runtime directory of its own: set `AC2_RUNTIME_DIR` to an
  empty directory the user owns (it wins over `XDG_RUNTIME_DIR`, which counts only when
  `AC2_RUNTIME_DIR` is unset). With the daemon's, the lock check refuses while the daemon
  runs. A host with no data directory (the
  netboot Pi 4) takes `--rig` only.

Keep its output in the deploy log. Dry run of a sidecar first, on one real sidecar, on the host
itself (recordings never leave it):
`d=$(mktemp -d) && cp ~/.local/share/ac2/recordings/<name>.ac2rec.json "$d" && python3
convert.py --recordings "$d" && grep -A8 '"remote_timing"' "$d/<name>.ac2rec.json"; rm -rf
"$d"` (`mktemp -d` is mode 700; the WAV is not copied).

Then the binaries and the start as for 106: enable and start the units after the run and check
each is active (`systemctl --user is-active ac2d`, `uctl status ac2d`): a daemon started while
the converter held the lock exits as another running, which the unit counts as a clean exit and
does not restart. The order of hosts is as for 106: *Every host, before the stop*, then pupu,
ketunkolo and the meters, then *Every host, after the start*.

**A 107 daemon on unconverted files.** A 12 `rig.json` is set aside as `rig.json.v12-<time>`
(as in the 106 round: convert it and put it back). An unconverted log is set aside and that
meter starts a new log. An unconverted sidecar (4, or 3) is neither listed nor touched: the
recording list skips a sidecar it cannot read (`raw::list`); the start's recovery of unfinished
recordings walks that list, so it neither finishes nor repairs one (test
`a_sidecar_of_another_version_is_left_as_it_is`); a replay is refused with the version; a new
recording never takes its name. `rec delete <name>`, typed by hand, still deletes it, WAV
included: the converter is the way back, not a delete.

**Verify after the start**, on every host, as for 106 (*Every host, after the start*), and:

- Logs: a meter's log continues from its old last row (`ac2 spl log` or the history strip)
  where the log manifest names it: the autosave's for a session meter, `session.json` in the
  rig-logs directory for a rig meter (its id with a log file that reads back, the meter still
  in `rig.json` under that id). Otherwise that meter begins a new log with its Leq windows
  empty. A band log continues the same way, a session meter's and a rig meter's: the manifest
  names its file from the first band row on, even when that row comes after the last write
  (the write thread writes the manifest again, the manifest alone, as soon as a log file
  appears that it does not name; at a shutdown, after the last rows). A daemon writes the rig
  manifest at every start too.
- **First start on a host without a rig manifest** (a provisioned `rig.json`, every host before
  this build): nothing is adopted without a manifest, so at the first start with this build
  **every rig log found in `rig-logs/spl/` is set aside, the one that was being written
  included**. Each rig meter begins a new log: its history and its Leq windows start empty once
  more, and continue from the second start on. Tell the operator before that start.
- The daemon deletes no log file. It does drop rows: once a day a log is rewritten without its
  rows older than the 48 h the meter keeps (rows, not files; the file stays, under its name).
  Two directories are replaced whole, both copies: a `--no-restore` start replaces an older
  `autosave.unrestored`, and a New or Open that replaces unsaved changes replaces an older
  `autosave.replaced` (the logs the replaced session was writing are in
  `autosave.unnamed-files/` as `.ended`, so a log is never in the copy alone). At a start, a file in `spl/` (rig-logs or autosave)
  that no meter carries on (not named by the manifest read, named only by a manifest that could
  not be read, refused, or not appendable) is moved to `<dir>.unnamed-files/` as
  `spl_<name>.unnamed-<time>`, and the journal names the files. A log that ends while the daemon
  runs (`spl.log_new`, its meter removed) goes there at that moment as `spl_<name>.ended-<time>`,
  with its mark and band file, as it stands on disk: after `spl.log_new` that misses up to the
  last 30 s of rows (appended every 30 s), which `ac2 spl leq export --previous` still has until
  the next new log or restart. A rig log this build refuses is also listed in
  `rig.damaged_files`. Those directories only grow: clear them by hand once their logs are
  exported or no longer wanted.
- Then delete the `.v3-` / `.v2-` backups by hand (the autosave keeps set-aside names forever).
- DMX, where an Art-Net target is set (`ac2 rig status`): the frames counting, and the *Art-Net
  socket* line without `artnet_cannot_open` (another program holding 6454 makes ac2 send from
  another port, which nodes that check the source port drop).
- The CM4: `ac2 status` reads `synced, RTC agrees` while cabled, and after a power cut `RTC
  (clock not synced)` until NTP is back; the windows carry across a power cut when the next boot
  starts on the RTC's time before NTP steps the clock (NTP stepping it before ac2d starts makes
  that cut's gap unknown). A line *RTC time invalid* after a power cut means its battery is flat.
- Tracked clocks (attended): the servo's configuration has only been simulated (the stamp noise
  model, the engage tiers, the step and re-acquire rules); the rig is its first real run. No
  sound is needed: the servo runs on capture stamps alone. With the operator present, on the rig
  that takes the CM4's USB mic: `ac2 status -v` shows the CM4's row under RIGS as `TRACKED +7.2
  ppm` or near it (pupu against the CM4 measured +7.2 ppm on 2026-11-25) within about 30 s of
  the stream, its `clock servo:` line `0 re-acquired`, and on the input `0 late frames in the
  last hour` and `0 slips`; look again after an hour: still TRACKED, still `0 re-acquired`, no
  late frame.

**Rollback to 106.** Stop and disable the units as above, then:

1. `rig.json`: a 106 daemon sets a 13 file aside as `rig.json.v13-<time>` and starts without
   the rig settings; put the newest `rig.json.pre106.N` back as `rig.json` instead. Rolling
   forward again, stop the daemon and put the 13 file back as `rig.json` before the 107 start.
2. Sidecars: in the recordings directory put each original back, the newest backup of each
   where a converter run found an earlier one (`.pre107.1`, `.pre107.2`, …):
   `for f in *.ac2rec.json.pre107; do b=$f; n=1; while [ -e "$f.$n" ]; do b=$f.$n;
   n=$((n+1)); done; mv -- "$b" "${f%.pre107}"; done`. A recording made under 107 (sidecar 5)
   is not listed or replayed by 106 (it reads version 4 only); its files stay and read again
   after a later 107 deploy.
3. Logs: a 106 daemon refuses a v4 / v3 log by its first line, as a 107 daemon refuses an
   unconverted one; to keep a meter's 106 history, put its `.v3-` / `.v2-` backup back under its
   own name while the backups are still there (rows logged under 107 are then only in the file
   it replaces).
4. The old binaries back as in *Rollback to 105*.

**Reading thread costs:** `ac2d-control` at one wake per audio period (≈375/s at 96 kHz/256) is
JACK's process thread (libjack threads take the name of the thread that opened the client), not
the control loop. Most of the daemon's RSS is JACK's `/dev/shm/jack-*` mapping; compare
`Anonymous` in `/proc/<pid>/smaps_rollup`.

### Deploying PROTO 108 (one time)

PROTO 108 splits the generator's one settings command into `gen.arm`, `gen.fire` and
`gen.settings`, stamps every generator state with its own revision and its lease, and makes
`sweep.run` / `dynamics.run` name the measurement revision they were set up from. A 107 and a
108 build refuse each other at the protocol check, so every host and client (the Android viewer
too) moves in one window, as in the 107 round.

On disk, against 107:

| file | 107 → 108 | converter option |
|---|---|---|
| `rig.json` | 13 → 14: each rig meter's `config` gains `stimulus` (`null`, none kept) | `--rig` |
| raw-capture sidecars (`*.ac2rec.json`) | 5 → 6: the generator state (at the start and in each timeline change) gains `rev: 0`, `lease: null` | `--recordings` |
| session folders and the autosave (`session.json`) | 50 → 51: a measurement gains `stimulus` (none) | none: the 108 daemon sets the 50 autosave aside as `autosave.v50-<time>`; `ac2 session salvage` brings it back whole, with no stimulus on any measurement (salvage as above) |

Unchanged: the calibration store (5), plan files (1), the SPL and band logs, the
authorized-clients grammar. Sidecars written by a 108 daemon list each measurement's `stimulus`; one without it reads as none.

**The converter run**, each host, the units stopped and disabled first as in the 107 round, as
the daemon's user with its environment (copy `tools/proto-next/convert.py` to the host):

- pupu and ketunkolo, as mui: `python3 convert.py --rig ~/.config/ac2/rig.json --recordings ~/.local/share/ac2/recordings`
- the meters: `sudo -u ac2 XDG_RUNTIME_DIR=/run/user/$(id -u ac2) python3 convert.py --rig /home/ac2/.config/ac2/rig.json --recordings /home/ac2/.local/share/ac2/recordings`, then `sync`

A host that has never recorded has no recordings directory: leave `--recordings` out. The
original `rig.json` is kept as `rig.json.pre108`; a 13 `rig.json` left unconverted is set aside
by the 108 daemon as `rig.json.v13-<time>` (convert it and put it back, as in the 107 round).
Each sidecar's original is kept as `<name>.ac2rec.json.pre108`; a sidecar at 4 (a
106 capture never converted) takes both steps; a sidecar at 6 is reported current; a second run
changes nothing and exits 0. An unconverted sidecar is skipped by the 108 daemon as the 107 one
skipped a 4 (above). Sidecars older than 4 (pupu holds several hundred, from captures before 106)
are refused and left as they are, and the run then exits 1: read its lines, not the exit code.
A rehearsal on copies beside a running daemon needs its own `XDG_RUNTIME_DIR`, or the lock
check refuses it. The netboot Pi 4 has no data directory: `--rig` only. Then the binaries, start and checks as for 107.

### Deploying PROTO 109 (one time)

PROTO 109 keeps a pane's display switches in its layout, as its views are kept: the min/max band
(M), the reference harmonics (E) and a sweep's peaks (P) come back after a restart, a session load and on another app
showing the same measurement (the band itself starts empty). The spectrum pane's split view
(spectrum over its spectrograph) is gone: one view at a time, the curve and its spectrograph
side by side being two panes. A 109 build refuses every older one at the protocol check, so every
host and client (the Android viewer too) moves in one window.

Nothing here assumes a host ran 107 or 108: a host on 106 or 107 takes every step it missed in
the same converter run, in order (106 → 107 → 108 → 109), and the converter tells each file's
version from the file itself. On disk, against 108 (the 107 and 108 sections list the earlier
steps, which the same run makes):

| file | 108 → 109 | converter option |
|---|---|---|
| `rig.json` | 14 → 15: each pane of a rig meter's layout gains `sweep_reference` (`true`), `sweep_peaks` (`false`) and `min_max` (`false`); a `spectrum_spectrograph` view becomes `spectrum` | `--rig` |
| session folders and the autosave (`session.json`) | 51 → 52: a measurement's pane layout as in `rig.json` 15 | none: the 109 daemon sets an older autosave aside as `autosave.v<N>-<time>`; `ac2 session salvage` brings a 50 or 51 one back whole, a split spectrum pane as the curve view (a note says so) |
| `ui.toml` (the apps) | no version: a pane gains `min_max = true` and `sweep_peaks = true` when on | none: a pane naming a view this build has not (`spectrum_spectrograph`) takes its kind's default view, logged, and the rest of the layout loads |

Unchanged in this step: the calibration store (5), plan files (1), the raw-capture sidecars (6),
the SPL and band logs, the authorized-clients grammar.

**The converter run**, each host, the units stopped and disabled first as in the 107 round, as
the daemon's user with its environment (copy `tools/proto-next/convert.py` to the host), with
the options of the oldest round the host missed:

- a 106 host: as in the 107 round, `--rig` and `--recordings`; its SPL and band logs are of
  an older version, which the converter no longer converts (`--logs` is gone): the daemon sets
  them aside and the meters start new logs
- a 107 or 108 host: `--rig` and `--recordings` (pupu and ketunkolo, as mui:
  `python3 convert.py --rig ~/.config/ac2/rig.json --recordings ~/.local/share/ac2/recordings`;
  the meters: `sudo -u ac2 XDG_RUNTIME_DIR=/run/user/$(id -u ac2) python3 convert.py --rig /home/ac2/.config/ac2/rig.json --recordings /home/ac2/.local/share/ac2/recordings`, then `sync`)

The original `rig.json` is kept as `rig.json.pre109` (a sidecar's as `<name>.ac2rec.json.pre108`,
the round its shape last changed in); a `rig.json` left unconverted is set aside by the 109
daemon as `rig.json.v<N>-<time>` (convert it and put it back, as in the 107 round). A second
run changes nothing and exits 0. Then the binaries, start and checks as for 107.

### Deploying PROTO 110 (one time)

PROTO 110 keeps three more things with a transfer measurement and one with its panes, so they
come back after a restart, a session load and on another app showing the same measurement:
the live curve's polarity (**U**), the coherence under which its panes leave columns out
(the coherence mask) and the curve its phase is referred to (**E**), set by `meas.polarity`,
`meas.coherence_mask` and `meas.phase_reference`; and the frequency axis (zoom and pan) on
every frequency pane of the measurement's layout. Before, the three lived in the app while it
ran and the zoom in `ui.toml`. A 110 build refuses every older one at the protocol check, so
every host and client (the Android viewer too) moves in one window.

Nothing here assumes a host ran 108 or 109: the hosts run 107, and one converter run takes a
107 host through every step it missed, in order (107 → 108 → 109 → 110), telling each file's
version from the file itself. On disk, against 109 (the 108 and 109 sections list the earlier
steps, which the same run makes):

| file | 109 → 110 | converter option |
|---|---|---|
| `rig.json` | 15 → 16: each pane of a rig meter's layout gains `display.freq_hz` (`null`, the home range); a 107 host's 13 takes 13 → 14 → 15 → 16 in the same run | `--rig` |
| raw-capture sidecars (`*.ac2rec.json`) | unchanged in this step (6); a 107 host's 5 takes 5 → 6 (the 108 step) in the same run | `--recordings` |
| session folders and the autosave (`session.json`) | 52 → 53: a measurement gains `polarity`, `coherence_mask` and `phase_reference`; its pane layout as in `rig.json` 16 | none: the 110 daemon sets an older autosave aside, a 107 host's format-50 one as `autosave.v50` (`autosave.v50-<time>` when that name is taken); `ac2 session salvage` brings a 50, 51 or 52 folder back whole (below) |
| the rig meters' log directory (`rig-logs`) | its manifest is a session manifest, 50 → 53 | none: set aside as `rig-logs.v50` (`-<time>` when taken) by the same code as every earlier round (`crates/ac2d/src/autosave.rs` `restore` / `set_aside`, unchanged in this round); the rig meters start new logs, their Leq windows start again |
| `ui.toml` (the apps) | no version: the `[layout]` `freq_hz` is no longer read or written | none: an old `freq_hz` is an unknown key, dropped (logged), the rest of the layout loads (`prefs::tests::a_frequency_axis_left_in_the_file_is_dropped`) |

Unchanged in this step: the calibration store (5), plan files (1), the SPL and band log
formats, the authorized-clients grammar.

**Salvage of a 50, 51 or 52 folder** comes over whole, nothing noted on any measurement: its
live curves as measured (polarity normal, no mask, no reference) and its panes on the home
frequency range. Tested in `ac2-cli`: `salvage_rig::formats_50_to_53_come_back_whole` (a
whole folder of each format, made from this build's save less what that format lacked,
salvaged into a real daemon), and per measurement `salvage::read::tests::a_measurement_of_format_50_comes_over_with_no_stimulus`,
`a_layout_of_format_51_comes_over_split_view_as_the_curve` and
`a_measurement_of_format_52_comes_over_whole`. The set-aside itself:
`autosave::another_version_is_set_aside` (`ac2d`).

**The converter run**, each host, the units stopped and disabled first as in the 107 round, as
the daemon's user with its environment (copy `tools/proto-next/convert.py` to the host). One
run takes a 107 host to 110:

- pupu and ketunkolo, as mui: `python3 convert.py --rig ~/.config/ac2/rig.json --recordings ~/.local/share/ac2/recordings`
- the meters: `sudo -u ac2 XDG_RUNTIME_DIR=/run/user/$(id -u ac2) python3 convert.py --rig /home/ac2/.config/ac2/rig.json --recordings /home/ac2/.local/share/ac2/recordings`, then `sync`

A host that has never recorded has no recordings directory: leave `--recordings` out; the
netboot Pi 4 has no data directory: `--rig` only. The original `rig.json` is kept as
`rig.json.pre110` (a `rig.json.pre109` from a rehearsal is left alone), a sidecar's as
`<name>.ac2rec.json.pre108`; sidecars older than 4 are refused and left, and the run then exits
1: read its lines, not the exit code. A `rig.json` left unconverted is set aside by the 110
daemon as `rig.json.v13-<time>` (convert it and put it back, as in the 107 round). A second
run changes nothing and exits 0.

**Before the stop**: `ac2 spl leq export` every SPL meter (session meters and the rig meter):
their Leq windows start again after the deploy.

**What the operator sees change** on a host like pupu (34 measurements, 8 running, two SPL
meters with band limits):

- At start the daemon holds the rig meters from `rig.json` only (FOH SPL, metering once the
  monitor opens); the 34 measurements are in `autosave.v50` until `ac2 session salvage` of it,
  after the stream is reopened with its inputs. Then all 34 come back with nothing noted on
  them (ids after the rig meters may be renumbered), the 8 that ran start again where their
  inputs are captured, the rest stay stopped.
- The two SPL meters keep their windows, peaks and band limits; their per-second Leq history
  stays in the old folder (the salvage report's one skipped item each), so their windows and
  band columns start again from the restart, as does the rig meter's (its logs in
  `rig-logs.v50`).
- Every transfer's live curve draws as measured, with no coherence mask and phase on its own
  reference: an **U**, mask or **E** set in an app before the deploy lived only in that app.
  Set again, they stay, and every app (ketunkolo's, a kiosk) showing the measurement draws
  them.
- Every frequency pane starts on the home range (20 Hz – 20 kHz at 48 kHz): the app's old
  zoom in `ui.toml` is dropped. A zoom is then kept with the measurement's panes: its row
  brings it back, and another app showing the same panes follows it once the wheel or keys
  rest.
- Keys, plates, legends (`inv` on an inverted live curve) and Settings rows read as before.

Then the binaries, start and checks as for 107.

### Deploying PROTO 111 (one time)

PROTO 111 keeps a measurement's live curves shown or hidden (**A**, **Shift+A**, the tree
dot) with the measurement in the daemon, set by `meas.visible`: a hidden curve stays hidden
after a restart and a session load, and every app showing the measurement hides it. Before,
each app kept its own hidden set in `ui.toml`. Hiding still means what it did: the live
curve leaves every pane (an SPL meter its wall), the row dims, the measurement keeps
measuring. Only an operator's app can hide or show; a viewer sees what the operator chose.
A 111 build refuses a 110 one at the protocol check, so every host and client (the Android
viewer too) moves in one window.

This is a pure 110 → 111 step: every host runs 110 (deploy log, 2026-12-01). On disk:

| file | 110 → 111 | converter option |
|---|---|---|
| `rig.json` | 16 → 17: each rig meter gains `visible` (`true`, shown) | `--rig` |
| session folders and the autosave (`session.json`) | 53 → 54: a measurement gains `visible` | none: the 111 daemon sets a 53 autosave aside as `autosave.v53` (`-<time>` when taken); `ac2 session salvage` brings a 50 to 53 folder back whole (below) |
| the rig meters' log directory (`rig-logs`) | its manifest is a session manifest, 53 → 54 | none: set aside as `rig-logs.v53` by the same code as every earlier round; the rig meters start new logs, their Leq windows start again |
| `ui.toml` (the apps) | no version: the `[layout]` `hidden` list is no longer read or written | none: an old `hidden` is an unknown key, dropped (logged), the rest of the layout loads (`prefs::tests::hidden_curves_left_in_the_file_are_dropped`) |

Unchanged in this step: raw-capture sidecars (6), the calibration store (5), plan files (1),
the SPL and band log formats, the authorized-clients grammar.

**Salvage of a 53 folder** comes over whole, nothing noted unless a phase reference could
not be carried, every curve shown, and keeps
each transfer's polarity, coherence mask and phase reference (the reference moved to the
new id of its measurement or trace; one whose curve did not come over is noted and
dropped); a 50, 51 or 52 folder comes over as in the 110 round. Tested in `ac2-cli`:
`salvage_rig::formats_50_to_53_come_back_whole` and
`salvage::read::tests::a_measurement_of_format_53_keeps_how_its_curves_read`.

**The converter run**, each host, the units stopped and disabled first as in the 110 round,
as the daemon's user with its environment (copy `tools/proto-next/convert.py` to the host):

- pupu and ketunkolo, as mui: `python3 convert.py --rig ~/.config/ac2/rig.json`
- the meters: `sudo -u ac2 XDG_RUNTIME_DIR=/run/user/$(id -u ac2) python3 convert.py --rig /home/ac2/.config/ac2/rig.json`, then `sync`

The original is kept as `rig.json.pre111` (a `.pre110` from the last round is left alone).
A `rig.json` left unconverted is set aside by the 111 daemon as `rig.json.v16`
(`-<unix time>` appended when that name is taken; convert it and put it back). A later
build upgrades a 16 file itself (*Deploying a build*), so the `--rig` run is needed only on
hosts deployed with the 111 build itself. A second run changes nothing and exits 0.

**Before the stop**: `ac2 spl leq export` every SPL meter, as in the 110 round.

**What the operator sees change**:

- Hidden curves from `ui.toml` are NOT carried: after the deploy every live curve is shown,
  on every app, including any hidden before. Hide them again with **A**; from then on the
  daemon keeps it.
- Hiding on one app hides on every app showing that rig (ketunkolo's, a kiosk), and a
  hidden curve stays hidden after a restart or a session load.
- After salvage of `autosave.v53` every measurement is back as in the 110 round, now with
  its polarity, mask and phase reference; nothing is hidden.
- A viewer's app can no longer hide a curve for itself: the app refuses a viewer's **A**
  itself, with one message (viewers may not edit), and sends nothing; the daemon would
  refuse it too.
- Keys, plates and legends read as before.

Then the binaries, start and checks as for 107.

### Deploy log

Last few only; `git log` and `STATUS.md` have the rest. All three hosts unless noted.

| ac2 | date | proto / session fmt | notable |
|---|---|---|---|
| 37e47f59 | 2027-01-02 | 162 / 68 | curves compared into a pane are still there after the app restarts (the app took a link without a snapshot yet for deleted measurements). All four hosts; deploy check on pupu 21 ok, 0 DIFF. On ketunkolo six app restarts in a row kept *Spectrum 10* under *Spectrum 11* |
| aec924f3 | 2027-01-02 | 162 / 68 | a sweep's highest points come from the resolved range only, a THD value outside it says so; an empty transfer pane says why; a transfer level axis framed over a silent reference frames again; no stale edge between parts of one pause; dynamics without gain reduction is never "not recovered". All four hosts; deploy check on pupu 21 ok, 0 DIFF. Seen on ketunkolo's screen: *TF 1* stopped and *Sweep 4* (max H2 −17.4 dB at 207 Hz, was −9.6 dB at 24.4 Hz) |
| e0d572b7 | 2027-01-02 | 161 / 68 | the RTA has its 20 Hz band (16 Hz in octaves); the spectrum and RTA-line cursor stands on the point it reads; stays visible: clocks lost during a sweep, dynamics or level-steps run (on the trace, kept in the session), Leq history that could not be read (retried), which sweep levels are missing, a rig monitor setting that was not saved. All four hosts; deploy check on pupu 21 ok, 0 DIFF. The FOH SPL log went from 235 602 to 194 310 rows since the last deploy: its 48 h retention; only seconds around the restarts are missing. `ac2d` on pupu at 134 % of one core, 137 % before. pupu without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-2834ed0d`, with `autosave-before-e0d572b7` and `config-before-e0d572b7` beside it |
| 2834ed0d | 2026-12-31 | 160 / 67 | transfer data that is old is marked where it was not (stopped while part was old, an EQ measured from it, live levels filtered by it, a result held after two rigs' clocks parted), rows of undrawn measurements say `STALE`, and the app now receives listed maths no pane draws; dynamics THD at rest; a mic curve can be put on a sweep's crosstalk input later, and one put on a sweep again no longer shifts it; the cursor reads a second curve at the frequency the plate names; CLI tables with real minus signs. All four hosts; deploy check on pupu 20 ok, 2 DIFF (the format-66 session copies set aside by the upgrade), 0 blocks lost, `ac2d` at 132 % of one core over 20 s, not measured before the upgrade. pupu without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-1af527ff`, with `autosave-before-2834ed0d` and `config-before-2834ed0d` beside it |
| 1af527ff | 2026-12-30 | 159 / 66 | a delay typed before ac2 found any gives way to the arrival a walk's tracking finds (it was added to it: 2.5 ms became 5.0); electrical and line calibrations are refused when the tone is less than 20 dB over the noise, the electrical one also when it hears another frequency than the one stated. All four hosts; deploy check on pupu 21 ok, 0 DIFF. pupu without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-60caac67` |
| 60caac67 | 2026-12-28 | 159 / 66 | Leq and band history strips draw a point at the middle of its seconds (events stood up to a step late); a low THD, settled and at the attack from 12 carrier periods, is stated instead of `< floor+6 dB`; an RTA band shows no level until its filter has filled; the impulse response's cursor stops at the axis floor; `running` is no longer said of stopped audio in the delete dialogs, the Rig monitor and the CLI; the align dialog asks for the band until it has one. New tests against known signals: compressor times, mic curve, calibration change, align, math, holds, walks, room, remote rig, band Leq, LRA, overs. All four hosts; deploy check on pupu 21 ok, 0 DIFF. |
| e31ce5ee | 2026-12-28 | 159 / 66 | the spectrograph shows a sound when it was made (2D, 3D, cursor); a transfer curve whose signal stopped stays, dimmed and marked `STALE` per frequency range, and is captured with that mark; VU reads a sine right (was 3 dB low); dynamics no longer states input noise as THD nor refuses a run for it; SPL, Leq, band Leq and their logs start over when the mic curve changes (SPL log v7 names the curve); acoustic calibration is refused with noise less than 20 dB under the tone; every hidden setting has a control (pane menu, forms, Settings), the colour is stored in the measurement; tree rows say `stopped`, `audio stopped`, `STALE`; the stated device latency beside a raw delay. All four hosts; deploy check on pupu 17 ok, 8 DIFF, all expected: session format, and the SPL logs of older formats ended once and kept under `*.unnamed-files/`, new ones started. |
| dfd950da | 2026-12-26 | 158 / 65 | inputs marked `default` in Settings › Audio I/O (key I) are what a new measurement takes; the Bands view's history strip shows one band window over time against its limit; a band meter restarted on a log younger than its window no longer drops real seconds early; a dynamics measurement takes edits while its run plays, for the next run; a job that cannot start is refused before anything plays. All four hosts; deploy check on pupu 21 ok, 0 DIFF. pupu's ac2d runs with `MALLOC_MMAP_THRESHOLD_=1048576` (drop-in `memory.conf`): 397 MB of its own memory at 17 min instead of 449, no difference in CPU. pupu without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-aea31143` |
| aea31143 | 2026-12-25 | 157 / 65 | the protocol audit's fixes: a command given while the link is down is never carried out after its caller gave up, and the message says whether it was sent; each client's requests wait in a queue of their own, served in turn; a connection that does not finish its handshake within 5 s is dropped and ac2d raises its open-file limit to 10 240; a session archive's odd entries are refused unread; a trace import takes at most 512 MiB. All four hosts; deploy check on pupu 21 ok, 0 DIFF. pupu without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-3fff1402` |
| 3fff1402 | 2026-12-25 | 157 / 65 | the last measurement maths left the app: a sweep's distortion, impulse-response and alignment readings, the coherence behind the headroom advice, the worst band of Band Leq, the limits on live harmonics and the room simulation's levels come from the daemon; the alignment dialog's band appears a moment after A and B are picked. All four hosts; deploy check on pupu 21 ok, 0 DIFF (its autosave still reads 64 on disk: nothing was edited since the upgrade, and each start reads it as 65). pupu without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-df0ff39e` |
| df0ff39e | 2026-12-25 | 156 / 65 | the daemon finds and tracks the peaks, unwraps the phase and judges the dynamics, the app only shows them; crosstalk reads an early leak at its level and is corrected for both mics; Band Leq's predicted window, a warn margin per band and a typed transfer estimate; `ac2 status` shows ac2d's own memory and the capture discontinuities; an autosave writes out changed traces only; the goniometer's points are sent only while shown; shared tables and copy-on-write traces take less memory; a run whose lease ran out says so. All four hosts; deploy check on pupu 19 ok, 3 DIFF, all the 64 → 65 session upgrade (originals kept as `.v64`, 542 traces). pupu stays without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-9077ccac` |
| 9077ccac | 2026-12-25 | 153 / 64 | the stimulus bar is locked the same way for every armed or playing run (sweep, dynamics, level steps); the stimulus rows and output marks of Settings are the defaults for new measurements; a level-steps run ends when its app is gone, as the other runs do; the three runs share one start and stop in the daemon. All four hosts; deploy check on pupu 21 ok, 0 DIFF. pupu stays without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-f0bffa9c` |
| f0bffa9c | 2026-12-25 | 153 / 64 | late echoes in the live impulse response read their level, −43 to +85 ms at every rate (about 12 pictures a second); peak hold, min / max and group delay are calculated in the daemon; stopping the last transfer leaves an armed or playing run alone, and the "Enter plays" hint names the run's own signal. All four hosts; deploy check on pupu 21 ok, 0 DIFF. pupu's autosave is still format 63 on disk: it is rewritten at the first save. pupu stays without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-0e60b6e0` |
| 0e60b6e0 | 2026-12-25 | 152 / 64 | the daemon answers while the autosave is read; transfer peaks and plates match the drawn curve, dynamics THD corrected, sweep crosstalk smoothed like the other curves, inter-channel verdicts say "can't tell" where the evidence is missing. All four hosts; deploy check on pupu 19 ok, 3 DIFF, all of the session format step: the daemon upgrades the 63 autosave to 64 as it reads it, keeps the originals as `session.json.v63` and `session.prev.json.v63`, and writes 64 at its next save (still 63 on disk right after the deploy). 48 measurements and 542 traces before and after. pupu stays without outputs and ketunkolo's audio closed, as before. Old set on pupu and ketunkolo: `bin.prev-82067e2d` |
| 82067e2d | 2026-12-25 | 151 / 63 | a remote mic is named by the SPL log and the recording, and remote inputs and outputs keep their fixes; the Programme scale is headed by its number's unit, the Leq limit names its weighting, transfer smoothing is checked against the math; a measurement's screen is stored as it was left, its own pane closed included (rig format 22). All four hosts; deploy check on pupu 21 ok, 0 DIFF. pupu stays without outputs and ketunkolo's audio closed, as before the deploy. About 25 late hand-offs a minute on pupu, as with 994a53df (1383 in 50 min), nothing lost. The stored screen is not yet checked in the app on ketunkolo: its screen was locked. Old set on pupu and ketunkolo: `bin.prev-994a53df` |
| 994a53df | 2026-12-23 | 151 / 63 | daemons, CLI and apps on all four hosts: one max level per rig in place of the bound and the ceiling (`rig.json` 22); pupu's `--max-level -20` taken out of its unit. Full Linux run green on dbd4efb4, the same code. 22:48–22:52 UTC. pupu 21 ok, 0 DIFF. ketunkolo's audio reopened, pupu's inputs streaming, 0 slips. Every host starts at −50 dBFS; raising them waits for the operator. Nothing armed before or after |
| 603c3522 | 2026-12-23 | 149 / 63 | daemons, CLI and apps on all four hosts: one stimulus button per output on Audio I/O (it is also the reference source), and the remote clock code cut down with the same output. Full Linux run green on this commit. 21:15–21:18 UTC. pupu 22 ok, 0 DIFF. ketunkolo's audio reopened, pupu's inputs streaming, 0 slips. Pis active, 0 restarts. Nothing armed before or after |
| f2981fbd | 2026-12-23 | 149 / 63 | daemons, CLI and apps on all four hosts: remote rigs and timing say what is known: a stated pair is never stopped or warned about for timing, a quiet control connection stops no healthy audio, a run whose clocks did not hold says so, a drifting delay is said with tracking off too. Full Linux run green on this commit. 19:30–19:33 UTC. pupu 22 ok, 0 DIFF. ketunkolo reads pupu's four inputs, 0 slips. Pis checked again after 3 min: 0 restarts. Nothing armed before or after |
| 67d4c5d4 | 2026-12-23 | 148 / 63 | daemons, CLI and apps on all four hosts: a run's end stops only the generator it used; SPL log v6 (an uncalibrated row's peak is written as on screen, 3.01 dB lower than in v5; v5 logs are read with their own meaning, and one carried on is rewritten as v6). Full Linux run green on this commit. 17:03–17:08 UTC. pupu 21 ok, 1 DIFF, the expected log header v5 → v6; every old row compared equal with a copy taken before (pupu 178083, CM4 179016, all calibrated). Going back to an older build sets the v6 log aside; copies from before: pupu `~/ac2-test/rig-logs.pre-v6`. Nothing armed before or after |
| 4840c920 | 2026-12-23 | 148 / 63 | daemons, CLI and apps on all four hosts: display truth part 4. Uncalibrated peaks read 0 dBFS at a full-scale sine everywhere on screen; a transfer curve stored before its averages were full is marked unsettled; legends name peak hold, min/max and a coherence mask; a mic curve is applied before the smoothing. Dynamics: a muted or silent input reads "no signal" or "can't tell", also with mains hum left on it, and no longer fails the run for the others; a ringing path is no gain reduction. Known: a mute 5–20 ms before a burst's end with hum or noise left can still read about 80 dB; hum at the pilot's level skews the gain (also before). Full Linux run green on this commit. 16:39–16:43 UTC. pupu 22 ok, 0 DIFF; ketunkolo reopened as before; nothing armed before or after. On the CM4 all but the three newest sets of `*.prev-*` were deleted first (owner's yes): 2.0 GB free |
| d9273b87 | 2026-12-23 | 146 / 62 | daemons, CLI and apps on all four hosts: display truth part 3. A calibration is stored only after a second of settled level; a borrowed calibration reads dBFS and its limits are not judged; another sensitivity or input starts a new log, and an ended log is written whole to its own file; stored RTAs name their weighting; the loopback is not timed while ac2 plays a sweep, and says so. Deployed on the green full Linux run of 673161c6, which differs from this commit in tests and recorded test data only. pupu 09:37 UTC, the Pis and ketunkolo in the ten minutes after. pupu got its 6 outputs and loopback out 5 → in 7 back with `stream edit`; ketunkolo was reopened as before, and its in 1 (mic "mic", which borrowed ECM8000-U #2) now reads uncalibrated. Nothing armed before or after; bounds as before. Deploy check on pupu: 22 ok, 0 DIFF; meter logs carried on. No restart on either Pi minutes later. CM4 root: 92 MB free, no room for another previous set. sha256 starts: x86 `ac2` f470c8db4136, `ac2d` de3b816159f9, `ac2-ui` d0b572330e18; aarch64 `ac2` 062b06e66d17, `ac2d` 63b934613e2b, `ac2-ui` 20f77915451d. Previous sets: `bin.prev-883e7afa` on the PCs, `*.prev-883e7afa` on the Pis. |
| 883e7afa | 2026-12-23 | 144 / 61 | daemons, CLI and apps on all four hosts: display truth part 2 (dynamics drift is read before the next burst, a distortion near its floor is a limit in level steps and the spectrum as in a sweep, no ratio reads under −144.4 dB, nothing is A-weighted unless A was chosen and an untyped Leq window takes its meter's weighting, the dynamics verdict stands beside the numbers). No wire or file format change. Deployed on the green full Linux run of this commit. Starts, UTC: pupu 04:48:27, the CM4 04:48:14, the Pi 4 04:48:10, ketunkolo right after. pupu got its 6 outputs and loopback out 5 → in 7 back with `stream edit`; ketunkolo was reopened as before. Nothing armed before or after; bounds as before. Deploy check on pupu: 22 ok, 0 DIFF. No restart on either Pi two minutes later. sha256 starts: x86 `ac2` 0861c1f70196, `ac2d` 66348880a839, `ac2-ui` 48c5638b9772; arm `ac2` a8f4f2978282, `ac2d` 215104b535f2, `ac2-ui` ca6b68d4a0ac. Old sets: `bin.prev-235432c0`, on the Pis `*.prev-235432c0`. CM4 root 208 MB free. |
| 235432c0 | 2026-12-23 | 144 / 61 | daemons, CLI and apps on all four hosts: display truth part 1 and the faults the master rack run found (one place decides what the bar names and plays, a distortion below its floor reads a limit that is one, a selected trace stays selected, run numbers count on, "settled" waits for the low end, run hints name the right key, the audio I/O page starts from the open stream). Session 60 → 61 upgrades itself; the original stays as `autosave/session.json.v60`. rig.json and calibrations unchanged. Deployed on the green full Linux run of this commit. Starts, UTC: pupu 02:27:11, the CM4 02:27:03, the Pi 4 02:26:56, ketunkolo's app 02:27:38. pupu got its 6 outputs and loopback out 5 → in 7 back with `stream edit`; ketunkolo was reopened as before. Nothing armed before or after; bounds as before. Deploy check on pupu: 23 ok, 0 DIFF. sha256 starts: x86 `ac2` 15d50cbb638a, `ac2d` 6aa285ede548, `ac2-ui` b60fb74139a5; arm `ac2` 36b3eeabb90f, `ac2d` 251ac58ae9f4, `ac2-ui` a2794f0a43fd. Old sets: `bin.prev-577578c0`, on the Pis `*.prev-577578c0`. |
| 577578c0 | 2026-12-22 | 143 / 60 | daemons, CLI and apps on all four hosts: the rest of the friction batch (dialogs, Connection page, a refused dialog comes back as typed, runs refused or failed say why, an export never replaces a file, a silent capture no longer spoils its session, output follows the reference in new measurements), the output gate and live edits (an edit of outputs and level while playing never raises the old output), and the bar states what the daemon plays for every generator held; nothing is armed or fired before the daemon's state is here. No wire or file format change. Deployed on the green full Linux run of this commit. Stops, UTC: all four 13:45:49-50 (pupu up 13:46:11, ketunkolo 13:45:53, the Pi 4 done 13:45:56, the CM4 13:46:03). pupu got its 6 outputs and loopback out 5 → in 7 back with `stream edit`; ketunkolo was reopened as before (in 1–8, 6 outputs, stimulus and output sources out 5 and 6, pupu in 1, 5, 6 and 3). Nothing armed before or after; bounds as before. Deploy check on pupu: 22 ok, 0 DIFF. Two minutes after the start no watchdog kill on either Pi. sha256 starts: x86 `ac2` c593aa61de4c, `ac2d` 77d0d9c7ec68, `ac2-ui` 7a3d57691911; arm `ac2` cf9ed0d9d87b, `ac2d` 624d4b25d8c4, `ac2-ui` 9c8981613e6f. Old sets: `bin.prev-8788e796`, on the Pis `*.prev-8788e796`. CM4 root 441 MB free. |
| 8788e796 | 2026-12-22 | 143 / 60 | daemons, CLI and apps on all four hosts: batch 8 (the tree starts folded and keeps what is unfolded, outputs named `out N` in every refusal, dynamics refusals stay on the pane, dialog rows that come and go last) and the CM4 hang (a paired rig's list is built when it is read, not after every message). No wire or file format change. Deployed on the green full Linux run of 3c89e0423 (same code). Stops, UTC: pupu 07:12:50 (up 07:13:12), ketunkolo 07:12:50 (up 07:12:51), the CM4 and the Pi 4 07:12:50 (done 07:13:02 and 07:12:57). pupu got its 6 outputs and loopback out 5 → in 7 back with `stream edit`; ketunkolo was reopened with in 1–8, 6 outputs, stimulus and output sources out 5 and out 6, pupu in 1, 5, 6 and 3, no loopback, spare inputs or JACK links by hand. Nothing armed before or after; bounds as before. Deploy check on pupu: 22 ok, 0 DIFF. CM4 acceptance, paired with pupu: the start at the deploy, two kiosk restarts and a reboot, then 5 min, no watchdog kill, app CPU 66 % of a core (107 % with 8f90502a). ketunkolo's app 14 % (78 %), the Pi 4's 53 %. Old sets: `bin.prev-9d4f32f4`, on the Pis `*.prev-9d4f32f4` (on the CM4 the app's is `ac2-ui.prev-8f90502a`). CM4 root about 555 MB free: old sets there need clearing in a few deploys. |
| 9d4f32f4 | 2026-12-22 | 143 / 60 | daemons, CLI and apps on pupu, the CM4 and the Pi 4, ketunkolo's ac2d, CLI and app: batches 4 and 7 (the bound as a row in Settings, a settled state, summary and verdict plates on the sweep and dynamics panes; palette over held rigs, other rigs' branches folded at first, compared rows, K smooths the whole pane). No wire or file format change. Deployed on the green Linux run of this commit. Stops, UTC: pupu 04:32:53 (up 04:33:13), ketunkolo app and ac2d 04:33:21 (up 04:33:25), the CM4 and the Pi 4 04:33:43 (up by 04:33:54). pupu came up capture-only (at start: monitor) and got its 6 outputs and loopback out 5 → in 7 back with `stream edit`; ketunkolo came up closed and was reopened as found (in 1–8, 6 outputs, stimulus 5 and 6, 2 spare inputs, loopback out 5 → in 11, pupu in 1, 5, 6 and 3, output sources out 5 and out 6 with `stream edit --add-out-source`), its JACK links out 5 → in 11 and out 6 → in 12 made again by hand. No lease, generator or recording before or after; max levels and bounds as before (pupu −20.0 dBFS, the others −10.0). No new core on either Pi; CM4 root 625 MB free. sha256 starts: x86 `ac2` 6f6e172fb2b8, `ac2d` be27b93d64ae, `ac2-ui` fc52075fb787; arm `ac2` a961d5be41d9, `ac2d` 4f71e7c8a3a9, `ac2-ui` df679efd8d10. Old sets: `bin.prev-8f90502a` on pupu and ketunkolo, `*.prev-8f90502a` on the Pis. Deploy check on pupu: 22 ok, 0 DIFF. **CM4 app rolled back to 8f90502a the same day** (daemon and CLI stay): paired with pupu (about 1087 traces) the new app stalled in `tree_rows` a few seconds after start, its 5 s watchdog killed it, and five restarts rebooted the CM4 every 2 min from 06:38 to 07:21 EET (20 reboots). No newer app on the CM4 until that is fixed. After any deploy to a Pi look again after 3 min: uptime, and `Watchdog timeout` in the journal. |
| 8f90502a | 2026-12-20 | 143 / 60 | daemons, CLI and apps on pupu, the CM4 and the Pi 4, ketunkolo's ac2d, CLI and app (its app was on 28329d5d alone): remote outputs (140–143): an output taken as an input, on its own rig and across rigs, named "out N" (`rig:outN` across) in every input name, list and pick; O on an output row opens it as a source; `--ref out6` / `--meas pupu:out6` in the CLI; a session load over an open stream adds the output sources its measurements read, only where the stream can capture them, and its reply names each one added or not captured (142); `reference_not_played` (141). The UX batch from 09498ca7f (new session from one empty pane, New measurement chooser once per new session, FIFO 32, level axis framing, spare inputs read `Input N`, one pre-filled output in sweep/steps/dynamics dialogs, G room parameters only on a mic sweep). Session 60 and rig settings 21 unchanged (version constants diffed 2b38d483..8f90502a: only PROTO). Deployed while CI of this push was still running (Linux; its previous push 0edff63b green). Stops, UTC: pupu 12:38:48 (up 12:39:09), ketunkolo app and ac2d 12:39:32 (up 12:39:39), the CM4 12:40:32 (up 12:40:39), the Pi 4 12:40:57 (up 12:41:00). pupu came up capture-only (at start: monitor) and got its 6 outputs and loopback out 5 → in 7 back with `stream edit --outputs 6 --loopback-out 5 --loopback-in 7`; ketunkolo came up closed and was reopened as found (`--in 1-8 --outputs 6 --stimulus 5,6 --spare-inputs 2 --loopback-out 5 --loopback-in 11 --remote-in pupu:1 --remote-in pupu:5 --remote-in pupu:6 --remote-in pupu:3`; `--remote-in` now takes one input per flag, `pupu:1/5/6` is refused), its JACK links out 5 → in 11 and out 6 → in 12 made again by hand, working session rack-rerun-ui-2026-12-20 restored by the daemon; app started again. The CM4 came up with its stream (in 1, monitor at start), the Pi 4 closed as found; both kiosks back. No lease, generator or recording before or after; max levels and bounds as before (pupu −20.0 dBFS, the others −10.0). No new core on either Pi; CM4 root 740 MB free, nothing deleted. sha256 starts: x86 `ac2` a5267a078810, `ac2d` 6e7748e595af, `ac2-ui` 33e8a83bcc39; arm `ac2` 41ae97e8b9e6, `ac2d` 8241e719299b, `ac2-ui` 6bab0e908361. Old sets: `bin.prev-2b38d483` on pupu and ketunkolo (ketunkolo's holds the 28329d5d app, also kept as `bin/ac2-ui.prev-28329d5d`), `*.prev-2b38d483` on the Pis. Deploy check on pupu (`--expect-proto 143 --expect-rig-format 21`): 22 ok, 0 DIFF. |
| 36934b8b | 2026-12-14 | 138 / 60 | daemons, CLI and apps on pupu, the CM4 and the Pi 4, ketunkolo's ac2d, CLI and app: the rack batch (level-steps measurements, 138, session 60, raw sidecar 12; a sweep reads named undriven inputs as crosstalk; a lease's end leaves a fired generator playing detached; stream edit refused while a generator is armed). Deployed on the green Linux run of this commit. Stops, UTC: ketunkolo app and ac2d 13:35:23 (ac2d up 13:35:24), pupu 13:35:41 (up 13:36:02), the CM4 13:36:18 (up 13:36:24), the Pi 4 13:36:33 (up 13:36:38); streams reopened as found by 13:36:49, without `--stimulus`; ketunkolo's app started again 13:36:49. Autosaves upgraded by the daemons at start, originals kept: ketunkolo 56 → 60 (`session.json.v56`, `session.prev.json.v56`), its working session master-rack-2026-12-13 back with 21 measurements and 34 traces; pupu and the CM4 held format 55 (not written since a 55 daemon), upgraded 55 → 60 with the `.v55` copies already there reused. On the CM4 (root 137 MB free) the `*.prev-cea3d62e` set was deleted to make room. Old kiosk app on the CM4 exited 1 at its stop (winit event loop error), no core on either Pi. No lease, generator or recording after; max levels and bounds as before (pupu −20.0 dBFS, the others −10.0); only `ac2:out_5` connected on pupu; ketunkolo's remote input from pupu now in slot 0 (was 2). sha256 starts: x86 `ac2` d37c19e75542, `ac2d` 76b28508e97b, `ac2-ui` 3672abd573ae; arm `ac2` 20c8358b3feb, `ac2d` 95462df42be9, `ac2-ui` dcbd1203785c. Old sets: `bin.prev-e78f692a` on pupu and ketunkolo, `*.prev-e78f692a` on the Pis. Deploy check on pupu (`--expect-proto 138 --expect-rig-format 21 --allow-new 'autosave/session.json.v56' --allow-new 'autosave/session.prev.json.v56'`): 22 ok, 0 DIFF, 0 NOT CHECKED. |
| 2b38d483 | 2026-12-20 | 139 / 60 | daemons, CLI and apps on pupu, the CM4 and the Pi 4, ketunkolo's ac2d, CLI and app: level steps, sweep and dynamics end "not measured" (`no_stimulus`, 139) when no measured input carries the stimulus; `stream edit` changes any setting `stream open` sets; `tf run` waits out a silent reference. Deployed on the green all-OS full run of this commit. Stops, UTC: pupu ~03:29:10 (up 03:29:18), ketunkolo app and ac2d ~03:29:50 (up 03:29:59), then the CM4 and the Pi 4. pupu came up capture-only (at start: monitor) and got its 6 outputs and loopback out 5 → in 7 back with `stream edit --outputs 6 --loopback-out 5 --loopback-in 7`; ketunkolo came up closed and was reopened as found (`--in 1-8 --outputs 6 --stimulus 5,6 --spare-inputs 2 --loopback-out 5 --loopback-in 11 --remote-in pupu:1/5/6`), its JACK links out 5 → in 11 and out 6 → in 12 made again by hand, working session rack-rerun-ui-2026-12-14-partial restored; app started again. No lease, generator or recording after; max levels and bounds as before (pupu −20.0 dBFS, the others −10.0). No new core on either Pi. The CM4 root was full (20 MB free): the eight oldest `*.prev-*` sets (da8676b4 … 4fb6493c) deleted, 855 MB free after. sha256 starts: x86 `ac2` 426b7d9318d7, `ac2d` a4c9e72efda1, `ac2-ui` bf379d2f83c5; arm `ac2` d9c965db60fc, `ac2d` 86e7f79e3077, `ac2-ui` 39c269f28775. Old sets: `bin.prev-36934b8b` on pupu and ketunkolo, `*.prev-36934b8b` on the Pis. Deploy check on pupu (`--expect-proto 139 --expect-rig-format 21`): all ok, 0 DIFF. |
| e78f692a | 2026-12-13 | 130 / 56 | daemons, CLI and apps on pupu, the CM4 and the Pi 4, ketunkolo's ac2d and CLI (its app was not running and was left so): the app states a paired rig's shared clock from its connection settings (app and scene only; the daemons are the code of cea3d62e). Deployed on the operator's word once the Linux jobs of this commit's all-OS full run were green, before its macOS and Windows test jobs had ended. Daemon stops, UTC: pupu 18:09:10 (up 18:09:28), the CM4 18:09:35, the Pi 4 18:09:48, ketunkolo 18:09:55 (up 18:09:57); streams reopened as found by 18:10:03, without `--stimulus`. No new core at the kiosk stops. No lease, generator or recording before and after; max levels and bounds as before (pupu −20.0 dBFS, ketunkolo and both Pis −10.0); only `ac2:out_5` connected on pupu; pupu's 48 measurements and 542 traces back. sha256 starts: x86 `ac2` 76459dba5ecb, `ac2d` 61611fb39c4c, `ac2-ui` 4ff12650b10e; arm `ac2` c45ce281b619, `ac2d` 0bd9ff223eb4, `ac2-ui` c3c0b4f6fbc7. Old sets: `bin.prev-cea3d62e` on pupu and ketunkolo, `*.prev-cea3d62e` on the Pis. Deploy check on pupu (`--expect-rig-format 21`): 22 ok, 0 DIFF. |
| cea3d62e | 2026-12-13 | 130 / 56 | daemons, CLI and apps on pupu, the CM4 and the Pi 4, ketunkolo's ac2d and CLI (its app was not running and was left so): the second backlog batch in one visit, on the green all-OS full run of this commit (the run on b8bf29a0 before it was red: once on the macOS runner's virtual audio device, once on a new remote-run test that did not allow for audio lost to host load; fixed in the test). A late remote frame widens the link offset for the rest of the stream; gaps of a remote input are shown (128); a peer may be stated to share this rig's clock (129, rig settings 21, nothing stated on any host); `ac2 gen bound <DBFS> --confirm <DBFS>` changes the bound of the system max level until the daemon restarts (130, raw sidecar 11); sweep and dynamics runs measure a remote input placed by the clock and fail on its lost audio; a silent reference is named when a capture or a delay find is refused. Daemon stops, UTC: pupu 16:47:43 (up 16:48:01), the CM4 16:48:08, the Pi 4 16:48:20, ketunkolo 16:48:42 (up 16:48:43); streams reopened as found by 16:48:50, without `--stimulus` (before the stops only pupu's loopback output was connected to a physical port). Rig settings 20 → 21 with `rig.json.v20` kept, peers intact and no shared clock stated; pupu came back with its 48 measurements and 542 traces. The kiosk unit on both Pis was stopped with the app of 17f264c1 running: no new core, so the app quits on the termination signal. The CM4's clock was on its reference at 16:48:52. No lease, generator or recording before and after; max levels and bounds as before (pupu −20.0 dBFS, ketunkolo and both Pis −10.0); only `ac2:out_5` connected on pupu. On pupu the link offset widened itself to 23.8 ms within the first minute (frames from the CM4 up to 5.3 ms late). sha256 starts: x86 `ac2` 83e142bb1253, `ac2d` 9820d4703302, `ac2-ui` bba89ff01c71; arm `ac2` 397b77b9aa35, `ac2d` 70a49690110f, `ac2-ui` ccb47c122da8. Old sets: `bin.prev-17f264c1` on pupu and ketunkolo, `*.prev-17f264c1` on the Pis. Deploy check on pupu (`--expect-rig-format 21 --allow-new 'rig.json.v20*'`): 21 ok, 1 DIFF (PROTO 127 → 130). |
| 17f264c1 | 2026-12-13 | 127 / 56 | daemons, CLI and apps on pupu, the CM4 and the Pi 4, ketunkolo's ac2d and CLI (its app was not running and was left so): the backlog batch in one visit, on the green all-OS full run of this commit. Generator levels admitted by true peak; `gen <signal> --for` / `--until-stopped`; remote inputs by name in the CLI; `trace capture --settle`; remote inputs read their own rig's kind and calibration; a refused data connection is told why (125); the tracker's re-acquire bounds stay widened once the slow window is full and a rig's own line is widened by its measured stamp spread; a stream to open names its stimulus outputs, connected with the loopback output at open only (126, rig settings 20); trace capture refuses a transfer result that is no longer renewed (127); a loopback that returns nothing is warned once per stream and shown on the status clock line; the app quits on a termination signal. Daemon stops, UTC: pupu 11:26:26 (up 11:26:47), the CM4 11:26:54, the Pi 4 11:27:07, ketunkolo 11:27:32 (up 11:27:33); streams reopened as found by 11:27:40, without `--stimulus` (before the stops only pupu's loopback output was connected to a physical port, none on ketunkolo). Rig settings 19 → 20 with `rig.json.v19` kept; pupu came back with its 48 measurements and 542 traces. The kiosk unit on the Pis was stopped with the app still running: no new core (the app then running was the old build, so the new signal handling is first shown at the next visit). The CM4's clock was back on its reference by 11:27:42. No lease, generator or recording before and after; max levels as before (pupu −20.0 dBFS, bound −20; ketunkolo and both Pis −10.0); only `ac2:out_5` connected on pupu. sha256 starts: x86 `ac2` 6e119db6232c, `ac2d` a727a678eb15, `ac2-ui` ff44f7990325; arm `ac2` d5ab4ed4e2b5, `ac2d` cbda4e92a73a, `ac2-ui` 3d3e6d226995. Old sets: `bin.prev-24d12249` on pupu and ketunkolo, `*.prev-24d12249` on the Pis. Deploy check on pupu (`--expect-rig-format 20 --allow-new 'rig.json.v19*'`): 21 ok, 1 DIFF (PROTO 123 → 127). |
| 24d12249 | 2026-12-12 | 123 / 56 | daemons, CLI and apps on pupu, ketunkolo's ac2d and CLI (its app was not running and was left so), the CM4 and the Pi 4: generator state as leases and generators (wire 121), arm a measurement's generator and fire by key, runs need their measurement armed, a run without the loopback output refused at arm (122), a measurement's stimulus as the spec its generator plays (123, session 56, rig settings 19, raw sidecar 10); one line per episode of late frames; the hourly standing line without counts of nothing. Three landed steps in one visit: the hosts had stayed on `29cc1ab9` since 12-09. Daemon stops, UTC: pupu 18:41:00 (up 18:41:20), the CM4 18:41:47, the Pi 4 18:42:01, ketunkolo 18:42:10 (up 18:42:12); streams reopened as found by 18:42:18 (pupu as before; ketunkolo in 1–8, out 2, pupu's in 1, no loopback, as it had been opened on 12-11). Sessions read upgraded 55 → 56 and rig settings 18 → 19 with the originals kept (`session.json.v55`, `session.prev.json.v55`, `rig.json.v18`) on pupu and ketunkolo; pupu came back with its 48 measurements and 542 traces; 460 recordings of older sidecars not listed, files untouched. The daemon logs since 12-09 were read before the stops. The app on the Pis was ended before the kiosk unit: no new core. The CM4's clock lost its reference at the install (shown as `system time not corrected (unsynchronised)`). Generator not armed and no recording running before and after; max levels as before (pupu −20.0 dBFS, bound −20; ketunkolo and both Pis −10.0); only `ac2:out_5` connected on pupu. sha256 starts: x86 `ac2` 14cd2f5d48c9, `ac2d` d4a4dde197ce, `ac2-ui` 587869955406; arm `ac2` 84054b32d3b6, `ac2d` 6611479252f2, `ac2-ui` c1d3959f9cf2. Old sets: `bin.prev-29cc1ab9` on pupu and ketunkolo, `*.prev-29cc1ab9` on the Pis. Deploy check on pupu (`--expect-rig-format 19 --allow-new 'rig.json.v18*'`): 21 ok, 3 DIFF (PROTO 120 → 123 and the two set-aside session files). |
| 29cc1ab9 | 2026-12-09 | 120 / 55 | daemons, CLI and apps on pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4: the bin lock of a sine belongs to the measurement and the daemon resolves and reports the played frequency (wire 120, session 55, raw sidecar 8). Daemon stops, UTC: pupu 07:48:04 (up 07:48:21), the CM4 07:48:41, the Pi 4 07:48:52, ketunkolo 07:49:00 (up 07:49:02); streams reopened as before by 07:49:09. The stored sessions were read upgraded from 54 to 55 with the originals kept (`autosave/session.json.v54`, `session.prev.json.v54` on pupu; the same on ketunkolo); pupu came back with its 38 measurements and 436 traces. The recordings made since 2026-12-07 (sidecar 7) are no longer listed, their files untouched: one line, 422 not listed. The daemon logs of all four hosts since the 119 deploy were read before the stops. On the Pis the app was ended before the kiosk unit was stopped: no new core on the CM4 (two from earlier visits sit in `/var/lib/systemd/coredump`, 167 MB, left alone). Generator not armed and nothing recording before and after; max levels as before (pupu −20.0 dBFS, bound −20; ketunkolo and both Pis −10.0); only `ac2:out_5` connected on pupu; the CM4's clock kept its reference. sha256 starts: x86 `ac2` 9e52ccc6730c, `ac2d` fc4e55a1358f, `ac2-ui` 5b06b2009194; arm `ac2` 774bcbafae53, `ac2d` d95172376a9b, `ac2-ui` d8910fb8549e. Old sets: `bin.prev-75c6cb09` on pupu and ketunkolo, `*.prev-75c6cb09` on the Pis. Deploy check on pupu: 20 ok, 3 DIFF (PROTO 119 → 120 and the two set-aside session files). |
| 75c6cb09 | 2026-12-09 | 119 / 54 | daemons, CLI and apps on pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4: the lease gate, the stale-start guard and the level guard now live in the output path (a slot sounds only with a fire taken for its source and its gate open; the handle refuses a level above the system max and starts refusing everything until the max is set), deployed alone. Daemon stops, UTC: pupu 04:47:55 (up 04:48:11), the CM4 04:48:18, the Pi 4 04:48:28, ketunkolo 04:48:35 (up 04:48:37); streams reopened as before by 04:48:44. Checked on pupu without emitting: stream as before, only `ac2:out_5` connected, no xruns, no blocks lost, no new warning. Not checked by this visit, since nothing is emitted: a lease trip, the fade at a stop and a level edit while firing; the first tone fired on pupu is that check. Generator not armed and nothing recording before and after; max levels as before (pupu −20.0 dBFS, bound −20; ketunkolo and both Pis −10.0). The release build carries no fault-injection feature. sha256 starts: x86 `ac2` 72ff854dbe7c, `ac2d` e08089918493, `ac2-ui` 8f5628ec482c; arm `ac2` 4e97ad4a95f0, `ac2d` 8097dc327152, `ac2-ui` ce1e8497ee33. Old sets: `bin.prev-03173508` on pupu and ketunkolo, `*.prev-03173508` on the Pis. Deploy check on pupu: 22 ok, 0 DIFF; 38 measurements, 436 traces. |
| 03173508 | 2026-12-09 | 119 / 54 | daemons, CLI and apps on pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4: the output path as a mixer with one slot per output (only the first used, so what plays is unchanged), deployed alone so a change on the rigs is this step's. Daemon stops, UTC: pupu 02:40:23 (up 02:40:40), the CM4 02:40:48, the Pi 4 02:41:09, ketunkolo 02:41:17 (up 02:41:18); streams reopened as before by 02:41:25. Checked on pupu without emitting: stream as before (in 1–8 and the CM4's in 1, out 6, loopback out 5 → in 7), only `ac2:out_5` connected (to `system:playback_5`), no xruns, no blocks lost, no new warning. Generator not armed and nothing recording before and after; max levels as before (pupu −20.0 dBFS, bound −20; ketunkolo and both Pis −10.0). The CM4's clock kept its reference this time. sha256 starts: x86 `ac2` 93c5f3ac0d20, `ac2d` fb9010fd38f9, `ac2-ui` fe7e2ca05a64; arm `ac2` ab2d8014b7ca, `ac2d` 126ee3294b30, `ac2-ui` 21c9d28d962f. Old sets: `bin.prev-2d6f937a` on pupu and ketunkolo, `*.prev-2d6f937a` on the Pis. Deploy check on pupu: 22 ok, 0 DIFF; 38 measurements, 436 traces. |
| 2d6f937a | 2026-12-09 | 119 / 54 | daemons, CLI and apps on pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4: a rig tells the moves of its own capture stamps, so the other side's 600 s window starts again after one instead of reading a rate that is not there (wire 119); the standing minutes and the time base's moves told once an hour; dropped replies and unlisted recordings told as counts; the app fetches stored traces four at a time and tries an unanswered fetch again. Daemon stops, UTC: pupu 00:44:27 (up 00:44:43), the CM4 00:44:50, the Pi 4 00:45:00, ketunkolo 00:45:18 (up 00:45:19); streams reopened as before by 00:45:26. Generator not armed and nothing recording before and after; max levels as before (pupu −20.0 dBFS, bound −20; ketunkolo and both Pis −10.0). pupu's start with the apps reconnecting: no reply dropped (2419 on the day before), one line for the 384 unlisted recordings, 133 daemon lines in the first minutes. On the CM4 the system clock lost its reference at the install again (00:44:49, `system time not corrected (unsynchronised)` shown). sha256 starts: x86 `ac2` 41e3c4b38d95, `ac2d` 0ce6c1b0dfb0, `ac2-ui` ec24a638dfad; arm `ac2d` 16fcd819e335, `ac2-ui` 5fcb7334237f. Old sets: `bin.prev-4289ec3a` on pupu and ketunkolo, `*.prev-4289ec3a` on the Pis. Deploy check on pupu: 21 ok, 1 DIFF (PROTO 118 → 119); 38 measurements, 436 traces. |
| 4289ec3a | 2026-12-08 | 118 / 54 | daemons, CLI and apps on pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4: THD+N of a sine by fit, THD counted over 20 Hz–20 kHz, the harmonics plate's text (wire 118); the app keeps a pane led by another rig with the measurement's layout. Daemon stops, UTC: pupu 22:24:53 (up 22:25:08), the CM4 22:25:25, the Pi 4 22:25:35, ketunkolo 22:25:49 (up 22:25:53); streams reopened as before by 22:25:59. The night's clock logs of `4a210b08` were read before the stops. Generator not armed and nothing recording before and after; max levels as before (pupu −20.0 dBFS, bound −20; ketunkolo and both Pis −10.0); `ac2 gen sine --lock` still accepted. On the CM4 the system clock lost its reference for about a minute at the install (22:25:20 → 22:26:17, `system time not corrected (unsynchronised)` shown meanwhile), as at the visit before. sha256 starts: x86 `ac2` b1167b3215e1, `ac2d` f9305884e050, `ac2-ui` d1db91502cd5; arm `ac2d` 577f3d82d937, `ac2-ui` 211182f18f1e. Old sets: `bin.prev-4a210b08` on pupu and ketunkolo, `*.prev-4a210b08` on the Pis. Deploy check on pupu: 21 ok, 1 DIFF (PROTO 117 → 118); 38 measurements, 436 traces. |
| 4a210b08 | 2026-12-07 | 117 / 54 | daemons, CLI and apps on pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4 (the Pis' `ac2-revision` reads `4a210b08`): the daemons follow the apps of the row below (`--no-mdns` stopping the browse too; the `STALE daemon build` notice gone), and the app no longer quotes a silent daemon's clocks in the rig list. Done once pupu's daemon had been restarted anyway for the operator's Studer run (bound −8 from 21:30:57 to 21:37:22 UTC, back at −20). Daemon restarts, UTC: pupu 21:42:12 → 21:42:21, the CM4 21:42:41, the Pi 4 21:43:01, ketunkolo 21:43:19 → 21:43:23; streams reopened as before by 21:43:29. Generator not armed and nothing recording before the stops and after; max levels as before (pupu −20.0 dBFS, bound −20; ketunkolo and both Pis −10.0). sha256 starts: x86 `ac2` 18e5c2cfaadb, `ac2d` 69136bb3e1bc, `ac2-ui` 08b164f342cc; arm `ac2d` 3a9fc5b930a6, `ac2-ui` b03a7e26c3f1. Old sets: `bin.prev-49f39a4a` on pupu and ketunkolo (apps of that build beside the 2d7671f7 daemon), on the Pis `ac2d.prev-2d7671f7` and `ac2.prev-49f39a4a` / `ac2-ui.prev-49f39a4a`. Deploy check on pupu: 22 ok, 0 DIFF; 34 measurements, 249 traces. |
| 49f39a4a | 2026-12-07 | 117 / 54 | apps and CLI only, daemons left running on `2d7671f7` so the night's clock evidence is one run (the daemon's only change, `--no-mdns` stopping the browse too, is not used on the hosts; until the daemons follow, `ac2 status` reads `STALE daemon build`): the clocks view as one line per rig (`measure across: yes / wait / no / can't tell`, details folded), *overload* on the bar only while blocks are lost (late hand-offs stay in the hover), the `lost` row marked for xruns or blocks lost, the app starting this computer's ac2d at every launch whatever rig it shows first. On pupu, ketunkolo, the CM4 and the Pi 4 (kiosks restarted, their ac2d untouched and not started twice; the Pis' `ac2-revision` still reads `2d7671f7`, the daemon's). sha256 starts: x86 `ac2` eb11842e9d29, `ac2-ui` c89db5c5aded; arm `ac2` 4e6aca4627c5, `ac2-ui` 2f9daad2776f. Old sets: `bin.prev-2d7671f7` on pupu and ketunkolo, `ac2.prev-2d7671f7` / `ac2-ui.prev-2d7671f7` on the Pis. Streams, levels and running measurements untouched; nothing emitted. All-OS full run on `49f39a4a`: Linux and Windows green; macOS green in tests on the second attempt (the first failed four tracked tests on the fake device's time origin, fixed after) and in the BlackHole step on the first (the second read the delay as −481, the step's known sign flake). |
| 2d7671f7 | 2026-12-07 | 117 / 54 | one deploy for PROTO 116 and 117, on the operator's go: the wake shadow removed; each relation's own stamp spread widening the servo's and the standing judge's bounds, the 600 s cross-rate window, the local capture stamp watch (`STAMPS_MOVED`); the standing rule and stamp figures on the wire and shown; one judgement of the system time (kernel flag clear and stated error within 1.5 s) with its reason shown; SPL log v5, band log v4, raw sidecar v7; the capture ring's dropped blocks counted (`blocks lost` shows the sum, `ac2 status` splits "(N at capture)"); the SPL runs' suspend check reading the stream's capture; the app's readers for all of it. On pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4 (the Pis' `ac2-revision` reads `2d7671f7`), after the all-OS full runs on `cd2c9f11`, `eb9d3bc8` and `2d7671f7` were green; nothing emitted, generator not armed and nothing recording before the stop and after. sha256 starts: x86 `ac2` 9a2832c8851e, `ac2d` b19770e0092f, `ac2-ui` f6a758ffbcf9; arm `ac2` f04d9f15a825, `ac2d` a1f4c9f50e34, `ac2-ui` dc564307a465. Old sets: pupu `bin.prev-90dc1cee`, ketunkolo `bin.prev-64cbbc75`, the Pis `*.prev-90dc1cee`. Max levels as before: pupu −20.0 dBFS (bound −20), ketunkolo and both Pis −10.0 (bound −10); resume stream at start off. Only pupu holds recordings: `convert.py --recordings` before the first start converted 21 sidecars 6 → 7 (originals `.pre116`) and left 363 of versions 1–3 (from before PROTO 106) as they were. The new daemon lists none of the 384: the 363 by their version, the 21 converted for a missing `polarity` (11) or `sweep_reference` (10) field, which their version 6 originals lack too (settings fields added after they were recorded); every file is kept and each is named once in the journal at start. Streams reopened from ketunkolo as they were (pupu in 1–8, out 6, loopback 5 → 7, the CM4's in 1 as remote input; ketunkolo in 1–8, out 2, loopback 1 → 3, pupu's in 1 as remote input). Deploy check on pupu (`--expect-proto 117 --allow-new '*.old-version-files' --allow-new 'spl_*.v4-*' --allow-new 'spl_*.v3-*' --allow-new '*.unnamed-files'`): 24 ok, 7 DIFF, all the SPL log format change: the two set-aside reports (the rig meter's log and the autosave's SPL 6 log, written by format 4), FOH SPL's new log and band log files, and the old log's band log and clock marks set aside in `rig-logs.unnamed-files` / `autosave.unnamed-files`; 34 measurements, the same 8 running, 227 traces. The CM4 set its rig meter's v4 log aside the same way and logs anew. At the CM4's restart its chrony read no reference for under a minute (`system time not corrected (unsynchronised)`, then corrected again by itself). |
| 90dc1cee | 2026-12-05 | 115 / 54 | the stream's programme meters on meter workers, off the fan-out (no change on screen or wire); the daemon's session upgrade from the deployed floor (floor 54 = this format, so nothing was upgraded) with salvage restoring EQ sets and saying what it cannot bring back; the wake shadow (measurement only: `wake shadow` rows in the daemon's log, nothing else changes); app: traces-only `T`, 3D lake mirror, pacer beat while a spectrograph scrolls, spike count to 16×, a background rig no longer moves the shown screen. On pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4 (the Pis' `ac2-revision` reads `90dc1cee`), after the all-OS full runs on `26663fbe`, `301ad022` and `ae72c3aa` and the Linux run on `90dc1cee` were green; nothing emitted, generator not armed and nothing recording before the stop and after; max levels as before (pupu −20.0 dBFS, the others −10.0). sha256 starts: x86 `ac2` a53af518366a, `ac2d` dd7c6533008e, `ac2-ui` 5beaadde531d; arm `ac2` f1b65a4b2eea, `ac2d` 2f5a7995f939, `ac2-ui` 85bf39954a58. No format changed, no file set aside, no Leq export (the meters' logs went on: pupu's FOH SPL log run 1 → 3, the CM4's log growing). Deploy check on pupu (`--expect` flags none): 22 ok, 0 DIFF, 0 NOT CHECKED. First figures: pupu `DSP 12 % job queue`, fan-out mean 10 % (19 % before) and 13 late hand-offs in the first two minutes (about 1.5 a second before), 0 xruns, 0 blocks lost; ketunkolo `DSP 12 % job queue`, fan-out 1 %; the CM4 `DSP 2 % fan-out`. Wake shadow: both streams opened at 1796508906, line 1 frozen on pupu and ketunkolo at 22:16:06 UTC, first `seconds:` rows at 22:17:00 UTC on both. `ui.toml` on ketunkolo still names `spike_spacing` (warned and ignored; chosen again with Shift+K). ketunkolo's ac2d had been down since that host's reboot at about 17:05 UTC (it is started by hand) and was started again at about 20:07 UTC. Old sets: `bin.prev-7a2150f1` (pupu, ketunkolo), `*.prev-7a2150f1` (the Pis). |
| 7a2150f1 | 2026-12-04 | 115 / 54 | the rig logs' own manifest (one time, by *The deploy that brings the rig logs' own manifest*), a remote input's meter row as its own rig's meters (PROTO 114), and the load shown (PROTO 115: DSP as the busiest real-time share with its owner, lost blocks and late hand-offs counted; `ac2 status` AUDIO *load* / *lost*). On pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4 (the Pis' `ac2-revision` reads `7a2150f1`), after the all-OS full run on that commit and the Linux run on main were green; nothing emitted, generator off and nothing recording before the stop (state dump: not armed, not firing, no recording) and after. sha256 starts: x86 `ac2` 25200f06b1e3, `ac2d` fd4f5f6eb847, `ac2-ui` 5bfc34293880; arm `ac2` c256e7990703, `ac2d` 7f913da4fd70, `ac2-ui` ba872b9c254f. Leq exported before the stop to ketunkolo `~/ac2-test/leq-export/foh-spl-2026-12-04-pre-115.csv` and `spl2-2026-12-04-pre-115.csv` (172801 s each); the CM4's not exported (its old CSVs stay in the set-aside folder). pupu and the CM4 each set `rig-logs` aside once as `rig-logs.session-v54` (reported as other format, as that section says) and their rig meters began new logs and Leq windows; ketunkolo and the Pi 4 have no rig meter. No other format changed, no damaged file. Deploy check on pupu (`--expect-proto 115 --expect-rig-logs-format 1 --allow-new 'rig-logs.session-v*'`): 20 ok, 1 DIFF (`rig meter 1 (FOH SPL) log file, none → spl/1-….csv`, the new log, expected), 0 NOT CHECKED; 34 measurements, 8 running, 227 traces after the stream was reopened from ketunkolo with the CM4's input 1 as remote input; ketunkolo reopened with pupu's input 1, 2 of 2 restored. Max level the same before and after: pupu −20.0 dBFS (bound −20), ketunkolo and both Pis −10.0 (bound −10). Resume stream at start still off. CM4: units disabled across the install, `ac2-selfpair` exited 0, metering at 96 kHz, root read-only again. First load figures (a few minutes after the start): pupu `DSP 18–21 % fan-out`, fan-out peak 93–120 % of its 2.7 ms period, job 10 %, job queue 12 %, 0 xruns, 0 blocks lost, late hand-offs rising about 1.5 a second (the fan-out thread runs in the normal scheduling class there, as on every host); ketunkolo `DSP 12 % job queue`, 1 late hand-off; the CM4 `DSP 5 % fan-out`, 8 late hand-offs. Previous sets kept as `bin.prev-da8676b4` (x86) and `/usr/local/bin/*.prev-da8676b4` (Pis). |
| da8676b4 | 2026-12-03 | 113 / 54 | set-aside notice (files of another format or damaged named in the app and `ac2 status`; a max level lowered but not stored says "for this run only") and the time-base measurement (per stream: `time base moved / settled / still unsettled` journal lines, a `D` and a `stamp less D` column in each step trace, one `time base, last hour:` row an hour; measurement only, no clock behaviour changed). On pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4 (the Pis' `ac2-revision` reads `da8676b4`), after the all-OS full run on that commit was green; nothing emitted, generator off throughout. sha256 starts: x86 `ac2` d4f1a7e017f5, `ac2d` 8d89b6a3f653, `ac2-ui` 417b9395fbd3; arm `ac2` 5ea99d3c201c, `ac2d` 1e4cd227a1f2, `ac2-ui` d23b339ac367. No format on disk changed: nothing set aside, no new name in any config or data folder, no damaged file reported. Max level the same before and after: pupu −20.0 dBFS (bound −20), ketunkolo and both Pis −10.0 (bound −10). Resume stream at start still off everywhere. Deploy check on pupu (capture and compare with `--skip damaged-files`, as the old daemon's entries carry no cause): 21 ok, 1 DIFF (PROTO 112 → 113, expected), 0 NOT CHECKED; 34 measurements, 8 running, 227 traces after the stream was reopened from ketunkolo; rig meter logs carried on (pupu gap 10 s, CM4 5 s). ac2d CPU over 20 s, before → after: CM4 25 → 21 % of a core, pupu 106 → 96 %, ketunkolo 11 → 9 %. First lines of the new measurement: on the CM4 the block stamps run with the free-running clock. Previous sets kept as `bin.prev-c21d4df5` (x86) and `/usr/local/bin/*.prev-c21d4df5` (Pis). |
| c21d4df5 | 2026-12-03 | 112 / 54 | resume stream at start (off on every host after the deploy; `rig.json` 18) and the deploy check script, first used here. On pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4 (the Pis' `ac2-revision` reads `c21d4df5`), after the all-OS full run on that commit and the Linux run on main were green; nothing emitted, generator off throughout. sha256 starts: x86 `ac2` 29005e593d94, `ac2d` 77f51fcf1c6a, `ac2-ui` f40dbdd6afc2; arm `ac2` 9ee1fe49a96c, `ac2d` 397ae6a1546f, `ac2-ui` 78eda73cda4b. Every daemon upgraded its own `rig.json` 17 → 18 at start (INFO line in each journal, original kept as `rig.json.v17`; no converter run), no session or calibration format change, nothing set aside, no damaged file reported. Max level the same before and after: pupu −20.0 dBFS (bound −20), ketunkolo and both Pis −10.0 (bound −10). Deploy check on pupu (capture with the old `ac2` just before the stop, compare after the stream was reopened; `--skip proto --skip resume-stream-at-start` because the 111 build has neither, `--expect-rig-format 18 --allow-new 'rig.json.v17*'`): 19 ok, 0 DIFF, 0 NOT CHECKED, 2 SKIPPED; 34 measurements, 8 running, 227 traces, the FOH SPL log and band log carried on in the same files (run 3 → 5). Streams reopened by hand as before (pupu with the CM4's input 1 as remote input, ketunkolo with pupu's input 1); the CM4 came up metering by its monitor at start, root read-only again. Before the stop, pupu's and ketunkolo's tracker rows of the 27 h on ff925ccc were kept for the tracked-clock work: ten moves of pupu's block stamps against its sample count, 58–125 µs, seen with opposite sign by ketunkolo. |
| ff925ccc | 2026-12-02 | 111 / 54 | the tracked-clock step rule (three of four stamps beyond the gate on one side of the line from before the run) with its stamp trace in the journal (`grep 'step at'`), the daemon's own `rig.json` upgrade, a damaged `rig.json` or `calibrations.json` kept by copy and replaced in place, and a lowering of the max level that cannot be stored taking force for the run; no wire or format change. On pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4 (the Pis' `ac2-revision` reads `ff925ccc`), after the all-OS full runs on the two branches and the Linux run on main were green; nothing emitted, no stimulus playing before or after. sha256 starts: x86 `ac2` 2c5716fa86c9, `ac2d` 5c4a11dec2d5, `ac2-ui` 5b840095f061; arm `ac2` c9ea49652c4d, `ac2d` f50fdde42f72, `ac2-ui` e6e27beebf15. No converter and no salvage: every daemon restored its own autosave, nothing set aside, no damaged file (pupu 34 measurements, the same 8 running, 227 traces after its stream was reopened with the operator's inputs; ketunkolo 2 of 2). Each rig SPL log continued in the same file with the gap known (pupu 8 s and 9 s, the CM4 5 s, same boot). Max levels read the same after: pupu −20.0 dBFS, the others −10.0 dBFS. Old binaries kept as `bin.prev-bbfae38e` / `*.prev-bbfae38e`. Copied at 1 MB/s while the old build ran; the CM4 kept its time source (`system clock synced ±0.5 ms` right after its start), root read-only again. pupu ← CM4 TRACKED +6.4 ppm 45 s after the servo started. The old build on pupu logged one "stamps jumped" in the second its stop began (11:16:27 UTC). JACK on the hosts, as started: pupu `jackd -R -P 80 -S -n default -t 2000 -d alsa -d hw:0 -r 96000 -p 256 -n 3`, ketunkolo `jackd --realtime --realtime-priority 95 -d alsa -d hw:Pro71990237 -r 96000 -p 128 -n 2 -i 10 -o 10 -I 84 -O 84`, the CM4 `jackd -R -P 80 -d alsa -C hw:ECM8000U -r 96000 -p 512 -n 3`, the Pi 4 none running (its ac2d: "Jack unavailable", as before); none names a clock source, so each runs JACK's default. |
| bbfae38e | 2026-12-02 | 111 / 54 | one-time 110 → 111 deploy (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4; the Pis' `ac2-revision` reads `bbfae38e`), by *Deploying PROTO 111 (one time)*, after the all-OS full run on that commit was green; the operator said proceed, nothing emitted, generator off throughout. sha256 starts: x86 `ac2` 0ac74c1bbd5e, `ac2d` 3875fbcdffde, `ac2-ui` f44f640c553c; arm `ac2` 89ecaf5e4135, `ac2d` 4cf0fdccb5bc, `ac2-ui` 1b023f0b2617. `convert.py --rig` converted `rig.json` on all four (originals `rig.json.pre111`); every daemon set `autosave` and `rig-logs` aside as `.v53`, none set a `rig.json` aside. Salvage of `autosave.v53` after the streams were reopened with the operator's inputs: pupu 260 restored, 1 skipped (SPL 2's per-second history, as documented) — 34 measurements, the same 8 running, 227 traces; ketunkolo 2 of 2. Leq exported before the stop to ketunkolo `~/ac2-test/leq-export/*-2026-12-02-pre-111.csv` (pupu FOH SPL 72468 s, SPL 2 72304 s, the CM4's meter 72415 s); the rig meters' logs start again as run 0. Max levels read the same after: pupu −20.0 dBFS, the others −10.0 dBFS. Old binaries kept as `bin.prev-16489627` / `*.prev-16489627`. The copy at 1 MB/s into the CM4 still cost it its time source for 68 s (07:15:04–07:16:12 UTC): its meter's new log starts on clock `rtc` and `ac2 status` there read "system clock unsynced ±16.0 s" until the source was back, then "synced ±1.0 ms"; its journal has the stamp clock map line for it. Before this, a night on 16489627 (16.7 h): 12 "stamps jumped" on pupu ← CM4, every one with both system maps at +0 and pupu's own capture stamps as the main part — 7 of them at second :17 of a quarter hour, a 2 s disturbance that is back in 1 s; 5 a ±70–84 µs displacement that decays over a minute. |
| 16489627 | 2026-12-01 | 110 / 53 | the tracked-clock step diagnostics (journal only; no wire or format change) on pupu, ketunkolo and its own ac2d, the CM4 and the Pi 4, after the Linux run on main was green; the operator away, nothing emitted, generator off throughout. sha256 starts: x86 `ac2` b4f50f3ad82f, `ac2d` 89f652c1fbb5, `ac2-ui` bf76459d7ba6; arm `ac2` acad378b9479, `ac2d` 0ab2dfb832d2, `ac2-ui` b6fa70d3e900. No converter and no salvage: every daemon restored its own autosave and nothing was set aside (pupu 34 measurements, the same 8 running, 227 traces after its stream was reopened with the operator's inputs; ketunkolo 2 of 2). Each rig SPL log continued in the same file with the gap known (pupu 9 s, the CM4 5 s, same boot). Max levels read the same after: pupu −20.0 dBFS, the others −10.0 dBFS. Old binaries kept as `bin.prev-5bdc4e53` / `*.prev-5bdc4e53`. The binaries were copied at 1 MB/s (`scp -l 8000`) while the old build still ran: no "stamps jumped" on pupu and the CM4 kept its time source, against a trip and 49 s without a source at the unlimited copy in the morning. On the CM4 the root would not go read-only until a CLI `spl leq watch` left running from the morning's check was ended: it still ran from the replaced binary; ended, root read-only. pupu ← CM4 TRACKED +7.4 ppm five minutes after the stream opened. |
| 5bdc4e53 | 2026-12-01 | 110 / 53 | one-time 107 → 110 deploy of build 5bdc4e53 (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 at 192.168.9.33 and the netboot Pi 4; the Pis' `ac2-revision` reads `5bdc4e53`), by *Deploying PROTO 110 (one time)*, after the all-OS run on main was green, the operator away (his word: the sessions manage deploys together; nothing emitted, generator off throughout). sha256 starts: x86 `ac2` 764866bc7566, `ac2d` 9d86700c24c1, `ac2-ui` 34ba4c511815; arm `ac2` d90fd05c2991, `ac2d` 05bd0959a2e6, `ac2-ui` 78a1ae1193c1. Before the stop nothing was armed, firing or recording on any host; OSC, Art-Net and sACN targets off on all. Leq exported before the stop to ketunkolo `~/ac2-test/leq-export/`: `foh-spl-2026-12-01-pre-110.csv` and `spl2-2026-12-01-pre-110.csv` (172801 s each), `cm4-foh-spl-2026-12-01-pre-110.csv` (60242 s, written on the CM4 with its own CLI). Converter rehearsed on copies in a 0700 temp dir on pupu and the CM4, then run once per host: `rig.json` converted on all four (originals kept as `rig.json.pre110`); on pupu 21 recording sidecars converted and 363 of version 1 to 3 refused (exit 1, as the section says; their WAVs stay). Old binaries kept as `bin.prev-66d8d037` / `*.prev-66d8d037`. The new daemon set format-50 state aside: `autosave.v50` on pupu, ketunkolo and the CM4, `rig-logs.v50` on pupu. Salvage after the streams were reopened with the operator's inputs: pupu whole (34 measurements, the same 8 running, 227 traces; SPL 2's per-second history not restored, its log stays in `autosave.v50/spl/`), ketunkolo 2 of 2. Max levels read the same after: pupu −20.0 dBFS, the others −10.0 dBFS; calibrations present; no damaged file on any host. CM4: at the first start all three rig SPL logs and their marks went to `rig-logs.unnamed-files/` (nothing deleted; the two older ones compared byte for byte with the hard links made on 2026-11-30 in `rig-logs-kept/`, which were then removed); a second start continued the new log (journal: run 1, gap known 0 s, same boot); root read-only again. Acceptance by one reboot of the CM4 (operator's word): back read-only with daemon and kiosk up, ac2d 2 s after the RTC set the clock, PTP selected 42 s later; the same log file continued as run 2 with the gap known (21 s on the two wall clocks), its rows' clock class going rtc → derived → synced_rtc, the Leq windows kept. On pupu the CM4's input came back TRACKED (+7.0 ppm) five minutes after the stream opened, and after the reboot re-anchored with one slip (−292 samples), as a source restart should. Two things seen, both for the tracked-clock diagnostics: copying the binaries to the CM4 cost its chrony the PTP selection for 49 s (the daemon's first 16 log rows carry class `rtc`), and the old build on pupu tripped "stamps jumped" while its own binaries were being copied in. |
| 66d8d037 | 2026-11-30 | 107 / 50 | one-time PROTO 107 deploy of build 66d8d037 (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 at 192.168.9.33 and the netboot Pi 4; the Pis' `ac2-revision` reads `66d8d037`), by *Deploying PROTO 107 (one time)*, after CI on main was green, the operator away (his word: deploy and watch without him; nothing emitted, generator off throughout). Before the stop nothing was armed, firing or recording on any host; Art-Net and sACN targets off on pupu and the CM4 (pupu's ufw has no `6454/udp` rule: not needed while the target is off). Leq exported before the stop to ketunkolo `~/ac2-test/leq-export/`: `foh-spl-2026-11-30-pre-107.csv` and `spl2-2026-11-30-pre-107.csv` (172800 s each), `cm4-foh-spl-2026-11-30-pre-107.csv` (172801 s, written on the CM4 with its own CLI). Converter rehearsed on copies in a 0700 temp dir on pupu and the CM4 (own `XDG_RUNTIME_DIR`, so the lock check passes with the daemon running), temp dirs removed. Clients stopped first (app, both kiosks), units disabled across each host's window. Converter, one run per host: `rig.json` 12 → 13 everywhere (original kept as `rig.json.pre106.1`); pupu 21 sidecars 4 → 5 (`.pre107` beside each), 363 sidecars of version 2 and 3 refused and left as they are (captures from before 106), 3 logs converted (`autosave/spl/6-…csv`, the rig meter's SPL log and band log; `.v3-` / `.v2-` backups beside them), the old-version logs inside set-aside autosaves refused; CM4 2 SPL logs converted; ketunkolo and the Pi 4 have no logs or recordings. The run exits 1 wherever it refused an old file: read its lines, not the exit code. No `damaged` row on any host. pupu: autosave restored (34 measurements, 227 traces), monitor at start capture-only, then reopened from ketunkolo `stream open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`; the 8 running measurements running again; the rig meter's log carried on in the same file (run 13); 8 keys and both calibrations as before. ketunkolo's own ac2d reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3 --remote-in "pupu:1"`, its 2 measurements running; app started with `DISPLAY=:0 ./start-ui.sh` (over ssh the script needs the display named). CM4: root rw → units disabled → converter → binaries → ac2d (`ac2-selfpair` exited 0) and kiosk enabled → ro; FOH SPL metering at 96 kHz; `status -v` reads `synced, RTC agrees · Leq windows carry across a power cut`; its meter began a new log file at this start and its Leq history starts again (as at earlier restarts there; the converted logs stay beside it). Pi 4: ac2d active, audio closed, as before; both `ac2-kiosk` active. Max level lines the same before and after: pupu −20.0 dBFS, CM4 and Pi 4 −10.0 dBFS (their bounds). Tracked clocks, first run on hardware: pupu taking the CM4's USB mic read `CLOCKS NOT LOCKED +7.3 ppm`, 93225 late frames in the last hour and 28 slips on 106; on 107 `TRACKED` 52 s after the stream opened (+8.5 ppm, +7.6 ppm a minute later), `clock servo: 0 re-acquired`, 0 late frames, 0 slips, arrival margin 3–7 ms. pupu ↔ ketunkolo `clocks agree` both ways. A passive logger on ketunkolo (`~/ac2-test/tracked-monitor.sh`, status text every 5 min for 48 h into `tracked-monitor.log`) follows it. The old binaries kept as `bin.prev-1d950f72` (pupu, ketunkolo) and `/usr/local/bin/*.prev-1d950f72` (Pis); new ones shipped in `bin.new-66d8d037` |
| d5206d65 | 2026-11-30 | 106 / 50 | ketunkolo's app only (`bin/ac2-ui`, restarted once with `start-ui.sh`, 11:15 UTC), a build of 26481942 plus the commit "rows without a value stay on the plates, dim" before it was on main (there it has another id, on top of PROTO 107): a sine the spectrum cannot read keeps every row of the harmonics plate, dim; a peak list stays while peaks are shown. Daemons, CLI, pupu, CM4 and Pi 4 stay on 1d950f72. `bin/ac2-ui.prev` is the 26481942 build |
| 26481942 | 2026-11-29 | 106 / 50 | ketunkolo's app only (`bin/ac2-ui`, restarted once with `start-ui.sh`): the harmonics plate and the peak lists keep their rows. Daemons, CLI, pupu, CM4 and Pi 4 stay on 1d950f72. The old app binary kept as `bin/ac2-ui.prev` |
| 1d950f72 | 2026-11-26 | 106 / 50 | full deploy of build 1d950f72 (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 at 192.168.9.33 card root rw → install → ac2d + kiosk restart → ro, and the netboot Pi 4; the Pis' `ac2-revision` reads `1d950f72`). No wire or format change, nothing set aside, autosaves restored. In it: a rig with no max level stored starts at min(bound, −50 dBFS) on a real backend (a simulated rig starts at its bound and stores no level); `session export` waits for a large session; trace import reads export v7 only; a transfer dialog guesses no reference; the 3D view's lake mirror and spike spacing (K / Shift+K). Max level lines before and after the same: pupu −20.0 dBFS (the bound), ketunkolo, CM4 and Pi 4 −10.0 dBFS (their bounds). pupu: monitor at start opened capture-only, reopened from ketunkolo `stream open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`; 25 measurements, 8 running. ketunkolo's own ac2d reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3 --remote-in "pupu:1"`, its 2 measurements running; app restarted with `start-ui.sh`. CM4: FOH SPL Leq exported first with its own CLI (23180 s, ketunkolo `~/ac2-test/leq-export/cm4-foh-spl-2026-11-26-pre-1d950f72.csv`), FOH SPL there again at 96 kHz, root read-only after. Pi 4: ac2d active, audio closed, as before. Both `ac2-kiosk` active; hellos at pupu from ketunkolo (CLI, app, `rig-ketunkolo`) and both kiosks; pupu → CM4 and pupu → ketunkolo links up. The old binaries kept as `bin.prev-30538a9f` (pupu, ketunkolo) and `/usr/local/bin/*.prev-30538a9f` (Pis) |
| 30538a9f | 2026-11-26 | 106 / 50 | one-time PROTO 106 deploy of build 30538a9f (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the netboot Pi 4 and the CM4 at 192.168.9.33; the Pis' `ac2-revision` reads `30538a9f`, both Pis also got the `ac2-selfpair` that matches the kiosk key by field, sys e8abbf5). Deployed after CI on main was green, by *Deploying PROTO 106 (one time)*. Before the stop nothing was armed, firing or recording on any host (pupu's last recording `h21125d-h2` ended, stopped; no sweep, dynamics or walk); generator off throughout. Converter rehearsed first on each Pi on copies of its files in a 0700 temp dir as `ac2` (clean, temp dir removed). Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/foh-spl-2026-11-26-pre-106.csv` (33117 s), `spl2-2026-11-26-pre-106.csv` (106064 s), and the CM4's `cm4-foh-spl-2026-11-26-pre-106.csv` (84476 s, written on the CM4 with its own CLI and copied over). Session export: ketunkolo's to `~/ac2-test/session-export/ketunkolo-2026-11-26-pre-106.ac2session`; pupu's refused (its 105 daemon held a timed-out `file.download_begin` "under way"), so pupu's autosave was copied as `~/.local/share/ac2/autosave-copy-pre-106` after the stop. Clients (app, both kiosks) stopped before pupu's daemon; units disabled across the window. Converter output, every host: `rig.json` 11 → 12, calibration store 4 → 5 (pupu, ketunkolo, CM4; the Pi 4 has none), `authorized_clients` given roles (every app key `operator`, the rig lines kept `rig=<id>`, mode 0600), "converted (original kept as `<name>.pre106`)", exit 0; no plan directory on any host. pupu: 8 keys (ac2pi, ac2pi-0ab1c6, ac2pi-kiosk, ketunkolo, pupu-crosscheck, rantu, s22 operator; rig-ketunkolo rig); ketunkolo: pupu operator, rig-pupu rig; CM4: ketunkolo, kiosk operator, rig-pupu rig; Pi 4: kiosk, rantu operator; no key or name twice. Set aside by the 106 daemons: `autosave.v49` on all three with an autosave (pupu, ketunkolo, CM4) and the CM4's `rig-logs.v49`; no `damaged` row on any host. The old `bin` kept as `bin.prev-4fb6493c` on pupu and ketunkolo (new binaries shipped in `bin.new-30538a9f`), on the Pis `/usr/local/bin/{ac2d,ac2,ac2-ui,ac2-selfpair}.prev-4fb6493c` and `ac2-revision.prev-4fb6493c`. pupu: monitor at start opened capture-only, then reopened from ketunkolo `stream open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`; `session salvage` of `autosave.v49`: 175 restored (24 measurements, 151 traces), 1 skipped (SPL 2's Leq history, exported above); note: Reference -> usb-behku's delay −503.833 ms applied, its arrival not kept (nudges count from 0). 25 measurements (FOH SPL from `rig.json`; ids after 22 renumbered 23–25) and 151 traces as before; FOH SPL, Spectrum 1, Spectrum 2, SPL 2, Reference -> Vilppu behringer, Reference -> usb-behku and both Spectrum 10 running as before, the rest stopped. Calibrations as before (in 1 MM1 34804 +120.5 dB electrical, in 2 Vilppu behringer #3 +119.4 dB). System max level −20.0 dBFS with bound −20.0 dBFS before and after. ketunkolo's own ac2d reopened `stream open --backend jack --in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3 --remote-in "pupu:1"`, salvage 2 restored (Spectrum 1 and 2, running), calibrations ECM8000-U #1/#2 as before; app restarted with `start-ui.sh`, in the operator's stage view (both Spectrum 10 panes, live). Pi 4: ac2d active, no session, as before; `ac2-selfpair` exited 0, no restart. CM4: FOH SPL metering again at 96 kHz from `rig.json` (monitor at start), ECM8000-U #2 calibration verified, `ac2-selfpair` exited 0 with no restart and no append, root read-only after; its autosave held only the rig meter, so no salvage. Both `ac2-kiosk` active; hellos at pupu from ketunkolo (CLI, app, `rig-ketunkolo`) and both kiosks, at the CM4 from ketunkolo's app, its kiosk and `rig-pupu`. Links pupu ↔ ketunkolo and pupu ↔ CM4 up; remote input from the CM4 streaming. The Android viewer (s22) is still on 105 and is refused until updated |
| 4fb6493c | 2026-11-25 | 105 / 49 | full deploy of build 4fb6493c (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 at 192.168.9.33 card root rw → install → ac2d + kiosk restart → ro, and the netboot Pi 4; the Pis' `ac2-revision` reads `4fb6493c`). App, scene and CLI text only (the level axis follows a level move; `ac2 status` laid out in sections AUDIO / RIGS / MEASUREMENTS / INPUTS / AUTOSAVE; hover texts and status lines shortened; the cross-rig clock-stop text short). Deployed after CI on main was green. Wire, session format, `rig.json` and calibration store unchanged: nothing set aside on any host, no salvage. Before the stop nothing was armed, firing or recording on pupu, ketunkolo or either Pi (no sweep, dynamics, walk or recording). Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/foh-spl-2026-11-25-pre-4fb6493c.csv` (12448 s), `spl2-2026-11-25-pre-4fb6493c.csv` (72935 s), and the CM4's `cm4-foh-spl-2026-11-25-pre-4fb6493c.csv` (51381 s, written on the CM4 with its own CLI and copied over). The old `bin` kept as `bin.prev-09a671e9` on pupu and ketunkolo (new binaries shipped in `bin.new-4fb6493c`). pupu: autosave restored, monitor at start opened capture-only, then reopened from ketunkolo with the command of the 202486c6 row; 25 measurements and 151 traces as before (the operator added two since the 09a671e9 deploy); FOH SPL, Spectrum 1, Spectrum 2, SPL 2, Reference -> Vilppu behringer, Reference -> usb-behku and both Spectrum 10 (ids 24, 28) running as before (Reference -> usb-behku averaging stopped as before: the CM4 is not on pupu's clock), the rest stopped as before. System max level −20.0 dBFS with bound −20.0 dBFS before and after. Generator off throughout. Journal since restart had no errors. ketunkolo's own ac2d reopened as in the 202486c6 row, Spectrum 1 and 2 running; app restarted with `start-ui.sh`, in the operator's stage view (both Spectrum 10 panes, live). CM4: FOH SPL metering again (96 kHz), root read-only after. Pi 4: ac2d active, no session, as before. Both `ac2-kiosk` active; hellos at pupu from ketunkolo (CLI, app, `rig-ketunkolo`) and both kiosks, at the CM4 from ketunkolo's app and `rig-pupu`. Links pupu ↔ ketunkolo and pupu ↔ CM4 up; remote input from the CM4 streaming |
| 09a671e9 | 2026-11-25 | 105 / 49 | full deploy of build 09a671e9 (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 at 192.168.9.33 card root rw → install → ac2d + kiosk restart → ro, and the netboot Pi 4; the Pis' `ac2-revision` reads `09a671e9`). App and scene changes only (the top bar no longer carries the cross-rig clock-stop sentence; sweep and dynamics dialogs take the stimulus outputs from the I/O settings; frequency axis home range to Nyquist above 48 kHz). Deployed after CI on main was green. Wire, session format, `rig.json` and calibration store unchanged: nothing set aside on any host, no salvage. Before the stop nothing was armed, firing or recording on pupu, ketunkolo or either Pi. Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/foh-spl-2026-11-25-pre-09a671e9.csv` (668 s), `spl2-2026-11-25-pre-09a671e9.csv` (58051 s), and the CM4's `cm4-foh-spl-2026-11-25-pre-09a671e9.csv` (36169 s, written on the CM4 with its own CLI and copied over). The old `bin` kept as `bin.prev-202486c6` on pupu and ketunkolo (new binaries shipped in `bin.new-09a671e9`). pupu: autosave restored, monitor at start opened capture-only, then reopened from ketunkolo with the command of the 202486c6 row; 23 measurements and 151 traces as before; FOH SPL, Spectrum 1, Spectrum 2, SPL 2, Reference -> Vilppu behringer, Reference -> usb-behku and Spectrum 10 running as before (Reference -> usb-behku averaging stopped as before: the CM4 is not on pupu's clock), the rest stopped as before. System max level −20.0 dBFS with bound −20.0 dBFS before and after. Generator off throughout. Journal since restart had no errors. ketunkolo's own ac2d reopened as in the 202486c6 row, Spectrum 1 and 2 running; app restarted with `start-ui.sh`, windowed: the top bar ends `pupu: STIM OFF · L types a level`, no clock-stop sentence in it. CM4: FOH SPL metering again (96 kHz), root read-only after. Pi 4: ac2d active, no session, as before. Both `ac2-kiosk` active; hellos at pupu from ketunkolo (CLI, app, `rig-ketunkolo`) and both kiosks, at the CM4 from ketunkolo's app and `rig-pupu`. Links pupu ↔ ketunkolo and pupu ↔ CM4 up; remote input from the CM4 streaming |
| 202486c6 | 2026-11-25 | 105 / 49 | full deploy of build 202486c6 (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 — now cabled at 192.168.9.33, mic at 96 kHz — card root rw → install → ac2d + kiosk restart → ro, and the netboot Pi 4; the Pis' `ac2-revision` reads `202486c6`). Deployed after CI on main was green and after a bench test on pupu had finished. Session format, `rig.json` and calibration store unchanged: nothing set aside on any host, no salvage. Before the stop nothing was armed, firing or recording on pupu or ketunkolo. Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/foh-spl-2026-11-25-pre-202486c6.csv` (only 145 s: the bench test had restarted pupu's ac2d just before, which started FOH SPL's log again), `spl2-2026-11-25-pre-202486c6.csv` (54160 s), and the CM4's `cm4-foh-spl-2026-11-25-pre-202486c6.csv` (32420 s, written on the CM4 with its own CLI and copied over: ketunkolo's PROTO 105 CLI could no longer reach it). The old `bin` kept as `bin.prev-0dfbf087` on pupu and ketunkolo (new binaries shipped in `bin.new-202486c6`). pupu: autosave restored, monitor at start opened capture-only, then reopened from ketunkolo `session open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`; 23 measurements and 82 traces as before; FOH SPL, Spectrum 1, Spectrum 2, SPL 2, Reference -> Vilppu behringer, Reference -> usb-behku and Spectrum 10 running as before, the rest stopped as before. System max level −20.0 dBFS with bound −20.0 dBFS before and after (raised from −50 by ketunkolo at 17:15 local, before this deploy). Generator off throughout. Capture of a stopped measurement checked: Spectrum 1 stopped, `trace capture` into `deploy-check-202486c6` succeeded, trace deleted, Spectrum 1 started again. Journal since restart had no errors. ketunkolo's own ac2d reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3 --remote-in "pupu:1"`, Spectrum 1 and 2 running; app restarted with `start-ui.sh`. The app's `ui.toml` now holds the CM4 at `host = "192.168.9.33"` (it held .35), and the app said hello to the CM4 once it was on the new build. The app came up in the operator's stage view (`fullscreen`, `panes_only`), so the top bar's new stimulus item was not seen. CM4: FOH SPL metering again (96 kHz, monitor at start), root read-only after. Pi 4: ac2d active, no session, as before. Both `ac2-kiosk` active; hellos at pupu from ketunkolo (CLI, app, `rig-ketunkolo`) and both kiosks. Links pupu ↔ ketunkolo and pupu ↔ CM4 up; remote input from the CM4 streaming with 0 late frames |
| 0dfbf087 | 2026-11-25 | 104 / 49 | full deploy of build 0dfbf087 (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 .35 card root rw → install → ac2d + kiosk restart → ro, and the netboot Pi 4; the Pis' `ac2-revision` reads `0dfbf087`). PROTO, session format, `rig.json` and calibration store unchanged: nothing set aside on any host, no salvage. Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/foh-spl-2026-11-25-pre-0dfbf087.csv` (21838 s), `spl2-2026-11-25-pre-0dfbf087.csv` (21726 s), and the CM4's `cm4-foh-spl-2026-11-25-pre-0dfbf087.csv` (21828 s). The old `bin` kept as `bin.prev-5c95a4a3` on pupu and ketunkolo (new binaries shipped in `bin.new-0dfbf087`). pupu: autosave restored (18 measurements, 81 traces), monitor at start opened capture-only, then reopened from ketunkolo `session open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`; FOH SPL, Spectrum 1, Spectrum 2 and SPL 2 running as before, TF 1/2 and Studer 7–19 stopped as before. ketunkolo's own ac2d restored its autosave (Spectrum 1 and 2), reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3 --remote-in "pupu:1"`, both running; its link to pupu up 1.1 s after start, `rig.json` keeps pupu at `tcp://192.168.9.27:47820`. App restarted with `start-ui.sh`, hellos at pupu and at its own ac2d. CM4: autosave restored, FOH SPL metering again (monitor at start), SPL log carried on, root read-only after. Pi 4: ac2d active, no session, as before. Both `ac2-kiosk` active. Authorized keys and peers on every host as before. `from levels`: first `clocks agree` 62 s after the sessions opened on both sides; pupu ↔ ketunkolo `clocks agree` at 15 min (+0.36 / −0.37 ppm over 60 s), pupu → CM4 `CLOCKS NOT LOCKED` (48 vs 96 kHz); 0 late frames on ketunkolo's remote input from pupu; no refused or oversize frames |
| 5c95a4a3 | 2026-11-25 | 104 / 49 | full deploy of build 5c95a4a3 (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 .35 card root rw → install → ac2d + kiosk restart → ro, and the netboot Pi 4; the Pis' `ac2-revision` reads `5c95a4a3`). Paired daemons exchange `source/levels`; `ac2 status` prints `from levels …` lines (clock standing from the levels' marks). Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/foh-spl-2026-11-25-pre-5c95a4a3.csv` (93600 s), `spl2-2026-11-25-pre-5c95a4a3.csv` (104719 s), and the CM4's `cm4-foh-spl-2026-11-25-pre-5c95a4a3.csv` (93534 s). The old `bin` kept as `bin.prev-dadc1730` on pupu and ketunkolo (new binaries shipped in `bin.new-5c95a4a3`). Session format change: pupu `autosave.v48` set aside; monitor at start opened capture-only, then reopened from ketunkolo `session open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`, then `session salvage` once (copied to ketunkolo `/tmp/pupu-autosave.v48-5c95a4a3` by way of the build host, `scp -3`): 99 restored, 1 skipped (SPL 2's Leq history) — 18 measurements and 81 traces; TF 1 and TF 2 noted "resolution was not kept (`forty_eighth`): now 1/48 oct". FOH SPL, Spectrum 1, Spectrum 2 and SPL 2 running as before, TF 1/2 and Studer 7–19 stopped as before. ketunkolo's own ac2d set aside `autosave.v48`, reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3 --remote-in "pupu:1"`, `session salvage` of its `autosave.v48`: 2 restored (Spectrum 1 and 2, running). App restarted with `start-ui.sh`. CM4: `autosave.v48` set aside (empty), FOH SPL metering again (monitor at start), root read-only after. Pi 4: ac2d active, no session, as before. Both `ac2-kiosk` active; hellos at pupu from ketunkolo (CLI, app, `rig-ketunkolo`) and both kiosks. pupu → CM4 and pupu → ketunkolo links up. ketunkolo → pupu was unreachable for 8 min: at its start, before the link was up, ketunkolo's ac2d followed pupu's mDNS advert to its IPv6 ULA address (`rig.json` saved it), where pupu (`--listen tcp://0.0.0.0`) does not listen; a later advert moved it back to 192.168.9.27 and the link came up by itself. `from levels` after 15 min: pupu ↔ ketunkolo `clocks agree` both ways (−0.13 / +0.03 ppm over 60 s), pupu → CM4 `CLOCKS NOT LOCKED` (48 vs 96 kHz) |
| dadc1730 | 2026-11-23 | 102 / 48 | full deploy of build dadc1730 (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 .35 card root rw → install → ac2d + kiosk restart → ro, and the netboot Pi 4; the Pis' `ac2-revision` reads `dadc1730`). Trust marks in the plots: still-averaging and mic-curve range shades; Alt+K / Alt+Shift+K step a transfer's resolution; joined bins show their width below the resolution edge. Session format unchanged: no `autosave.v48`, pupu restored its 18 measurements and 81 traces as they were. Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/foh-spl-2026-11-23-pre-dadc1730.csv` (11961 s), `spl2-2026-11-23-pre-dadc1730.csv` (11082 s), and the CM4's own `cm4-foh-spl-2026-11-23-pre-dadc1730.csv` (11921 s). On pupu and ketunkolo the old `bin.prev` (e7a4b1a7) was kept as `bin.prev-e7a4b1a7`; `bin.prev` is now 371e925b. pupu: monitor at start opened capture-only, then reopened from ketunkolo with `session open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"` (config identical to before); FOH SPL, Spectrum 1, Spectrum 2 and SPL 2 running as before, TF 1/2 and Studer 7–19 stopped as before. ketunkolo's own ac2d (`bin/ac2d >> ac2d-local.log`) had a session the operator opened after 371e925b; reopened as it was, `session open --backend jack --in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3 --remote-in "pupu:1"`, Spectrum 1 and 2 running. App restarted with `start-ui.sh`. CM4: FOH SPL metering again (monitor at start), root read-only after. Pi 4: ac2d active, no session, as before. Both `ac2-kiosk` active. Links pupu → CM4 and pupu ↔ ketunkolo up; hellos at pupu from ketunkolo (CLI, app, `rig-ketunkolo`) and both kiosks. The FOH SPL meter's band LZeq 60 min limit warnings on pupu continue as before the deploy |
| 371e925b | 2026-11-23 | 100 / 48 | full deploy of build 371e925b (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo and its own ac2d, the CM4 .35 card root rw → install → ac2d + kiosk restart → ro, and the netboot Pi 4; the Pis' `ac2-revision` reads `371e925b`); CI run 45251616270 failed only `loc-check.sh` (`ctrl/command.rs` 1017 lines), build, tests and clippy green. Transfer on a 7.8 Hz – 256 kHz grid with an optional 4 s LF window; authorized keys say app or rig; pair and unpair a rig from Settings › Connection. Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/foh-spl-2026-11-23-pre-371e925b.csv` (1889 s), `spl2-2026-11-23-pre-371e925b.csv` (172800 s). pupu: `autosave.v47` set aside; monitor at start opened capture-only (8 in + remote in 32769, 0 out), FOH SPL rig meter metering; the session was reopened afterwards by the operator `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`, then `session salvage autosave.v47` once (copied to ketunkolo by way of the build host, `scp -3`): 99 restored, 1 skipped (SPL 2's Leq history) — 18 measurements (TF 1, TF 2, Spectrum 1/2, SPL 2, the Studer ones) and 81 traces; TF 1 and TF 2 take `lf_window` standard (new field). ketunkolo's own ac2d restarted, audio closed (not reopened). CM4: FOH SPL metering again (monitor at start), `rig.json` read clean. Pi 4: no session, as before. Pairing state unchanged: pupu peers `ac2 on ac2pi-0ab1c6`, authorized ac2pi, ac2pi-0ab1c6, ac2pi-kiosk, ketunkolo, pupu-crosscheck, rantu, s22 (all app); CM4 authorized ketunkolo, kiosk (app), rig-pupu (rig), no peers; ketunkolo authorized pupu (app); Pi 4 kiosk, rantu (app). pupu → CM4 link up; the app's Paired rigs reads `ac2 on ac2pi-0ab1c6 · does not list this rig` (the CM4 has no peer entry for pupu). Hellos at pupu from ketunkolo (CLI, app) and both kiosks, at the CM4 from its kiosk, ketunkolo and `rig-pupu` |
| 14f43adc | 2026-11-23 | 98 / 47 | app only (`ac2-ui` on ketunkolo, pupu's `bin/`, the CM4 .35 card root rw → install → kiosk restart → ro, and the netboot Pi 4; every `ac2d` and the CLI stay on e7a4b1a7, wire-identical, none restarted): G and new data frame the plot as Shift+Home does; traces only (T) clears the sweep pane's IR harmonic marks and near-reference note; a folded measurement stays folded across a daemon restart; the palette finds Settings by `sett`. ketunkolo's app back on pupu (`ac2-ui 0.1.0`), pupu's session and measurements as they were; both kiosks active |
| e00af5c8 | 2026-11-20 | 98 / 47 | app only (`ac2-ui` on ketunkolo, pupu's `bin/`, the CM4 .35 card root rw → install → kiosk restart → ro, and the netboot Pi 4; every `ac2d` and the CLI stay on e7a4b1a7, wire-identical): an app started with `--remote <address>` whose `ui.toml` remembers the same rig with an mDNS name (`pupu.local`) or another key linked it twice; the shown link was refused as a duplicate and sat at "connecting to 192.168.9.27…" with live meters. Now the remembered rig matches by host and port, and a duplicate shown link hands over to the held one with a warning |
| e7a4b1a7 | 2026-11-20 | 98 / 47 | full deploy, about 30 min after fe9f08dd: a dynamics measurement louder than the max level is kept and refused only when run; `trace.import` uploads in chunks (`file.upload_*`); an oversize request is answered `too_large`. Leq exported before the stop: ketunkolo `~/ac2-test/leq-export/*-pre-e7a4b1a7.csv`. pupu: fe9f08dd's partial autosave moved aside as `autosave.partial-fe9f08dd`, the daemon started empty, reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`, then `session salvage autosave.v46` once: 65 restored, 1 skipped (SPL 2's Leq history). The four dynamics measurements (14–17) and their traces 47–49 are back; `trace export` of the 22 MB 8 kHz traces works. The old pane layouts lack `dynamics`, so they are default layouts. ketunkolo's own ac2d reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`. CM4 and Pi 4 restarted on e7a4b1a7. Hellos at pupu from ketunkolo (CLI, app) and both kiosks |
| fe9f08dd | 2026-11-20 | 97 / 47 | the Dynamics pane (Steps / Envelopes / Release / Table, A/B, form, runs from the app), `dynamics.envelope`, chunked `trace.export`, `dynamics.table`, dynamics edges read in phase (100 Hz). Full deploy on all four hosts. Leq exported before: `~/ac2-test/leq-export/*-pre-fe9f08dd.csv`; pupu autosave copied to `~/ac2-test/autosave-pre-fe9f08dd`. Session 46 → 47: `autosave.v46` set aside on pupu and the CM4. The `rig.json` rig meters' layouts lacked `dynamics`, so the file was read as damaged with the rest kept (meters, max level −50); the same happened on the CM4, whose FOH SPL meter is metering again. Salvage on this build lost the four dynamics measurements (refused above the −50 dBFS max level at create) and the two 8 kHz traces (a 22 MB `trace.import` over the 4 MiB ctrl limit, dropped silently), so e7a4b1a7 followed |
| 1fd15ed2 | 2026-11-20 | 94 / 45 | daemon only (`ac2d` on pupu, ketunkolo's own, the CM4 .35 card root rw → install → ac2d restart → ro, and the netboot Pi 4; apps, CLI and kiosks stay on 03e89abb, wire-identical, kiosks not restarted; the Pis' `ac2-revision` reads `app and CLI 03e89abb, daemon 1fd15ed2`): an admitted rig is read back as a rig after a restart, and a standing link refusal is logged once instead of once a second. The CM4's restarted daemon accepted `rig-pupu` with no re-admitting; pupu's link to it reads `Up` (one `NotAdmitted` warning before the CM4 was swapped, then `answered again`). pupu: autosave restored (5 measurements, 1 trace), reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`, `meas list` as before (FOH SPL, Spectrum 1, Spectrum 2, SPL 2 running; TF 1, TF 2 not). ketunkolo's own ac2d reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`. CM4: FOH SPL metering again (monitor at start). **Remote input in 32769 still has no audio**: the CM4 runs 48 kHz and pupu 96 kHz, which a remote input refuses (`ac2 on ac2pi-0ab1c6 runs 48 kHz, this rig 96 kHz`); the rates must match. Hellos at pupu from ketunkolo (app) and both kiosks, at the CM4 from its kiosk, ketunkolo and `rig-pupu` |
| 03e89abb | 2026-11-20 | 94 / 45 | full deploy (`ac2d`, `ac2`, `ac2-ui` on pupu, ketunkolo, the CM4 .35 card root rw → install → restarts → ro, and the netboot Pi 4); includes 93: the network turned on and off from Settings › Connection and `ac2 server network`; a rig that turned its network off says so; rig headings read name over rate and clock tag; a row brings its measurement's own screen; a screen per rig; the top bar rebuilt. The new `network.json` (v2) exists on no host and none was written: pupu and both Pis run `--listen` (`server info`: `fixed by ac2d --listen`, file neither read nor written); ketunkolo's own ac2d has no `--listen`, so no file means off (`off; kept across restarts`), as it was. Session 45, rig.json 11, calibrations 4 unchanged: nothing set aside on any host. pupu: autosave restored by the daemon (5 measurements, 1 trace), monitor at start opened capture-only, then reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3" --remote-in "ac2 on ac2pi-0ab1c6:1"`; `meas list` as before (FOH SPL, Spectrum 1, Spectrum 2, SPL 2 running; TF 1, TF 2 not). ketunkolo's own ac2d reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3` (no measurements, as before). CM4 standalone: FOH SPL metering again on its own (monitor at start), same rig log file carried on, ECM8000-U #2 at +131.0 dB as before, 2 calibrations kept. Pi 4: no session, as before. No xruns, no `ui.toml` section dropped on any host. Hellos at pupu from ketunkolo (CLI, app) and both kiosks, at the CM4's daemon from its kiosk. **pupu → CM4 link not up**: the CM4's ac2d answers `"rig-pupu" is not admitted as a rig` once a second, although its `authorized_clients` lists `rig-pupu … rig=26b1c286d80b073e`; `parse_authorized_lenient` (`crates/ac2d/src/keys.rs`, the same in b0afefae) loads every line as an app and drops the `rig=` kind, so a rig admitted live works only until the daemon restarts. pupu's remote input in 32769 has no audio until the rig is admitted again or the loader is fixed |
| 0e564720 | 2026-11-19 | 92 / 45 | app and CLI only (`ac2-ui` and `ac2` on ketunkolo, pupu's `bin/`, the CM4 .35 card root rw → install → kiosk restart → ro, and the netboot Pi 4; every `ac2d` stays on b0afefae, wire-identical, no daemon restarted, no session reopened): the measurement list shows the rig shown and the rigs paired with it, with rate and clock tag; any row brings its measurement's own screen; a screen per rig; the top bar reads rig, where its daemon runs, how it runs, session; a rig that refuses the app's key says so. Daemon PIDs and start times unchanged on all four hosts (pupu 764488, ketunkolo's own 2747748, CM4 135903, Pi 4 1421647); the Pis' `/usr/local/share/ac2-revision` reads `app and CLI 0e564720, daemon b0afefae`. The new CLI is accepted by the b0afefae daemons; `meas list` as before (FOH SPL, Spectrum 1, Spectrum 2, SPL 2 running; the CM4's FOH SPL running). No `ui.toml` section dropped on any host. Hellos at pupu from ketunkolo (CLI, app) and both kiosks, at the CM4's daemon from its kiosk |
| e71c7371 | 2026-11-19 | 92 / 45 | app only (`ac2-ui` on ketunkolo, pupu's `bin/`, the CM4 .35 card root rw → install → kiosk restart → ro, and the netboot Pi 4; every `ac2d` and the CLI stay on b0afefae, wire-identical, no daemon restarted, no session reopened): a double click on a measurement row only selects; a measurement row chosen without own panes shows its kind's first panes. Daemon PIDs and start times unchanged on all four hosts (pupu 764488, ketunkolo's own 2747748, CM4 135903, Pi 4 1421647); the Pis' `/usr/local/share/ac2-revision` reads `app e71c7371, daemon and CLI b0afefae`. `meas list` as before (FOH SPL, Spectrum 1, Spectrum 2, SPL 2 running; the CM4's FOH SPL running). Hellos at pupu from ketunkolo (app) and both kiosks, at the CM4's daemon from its kiosk |
| b0afefae | 2026-11-19 | 92 / 45 | includes 91 (8c78f443): a remote input is recorded with its gaps marked (sidecar 3; the 307 old recordings on pupu, sidecar 1 and 2, were already not listed by 85507b49), a session load gives back its remote inputs, a paired rig is followed to its new address by its mDNS advert; 92: P = Peaks on transfer and spectrum panes, math channel → math trace, Edit measurement… from the tree, the walk's control bar, one level format on the graphs. Before the swap `spl leq export` on ketunkolo: `~/ac2-test/leq-export/foh-spl-2026-11-19-pre-b0afefae.csv` (39220 s), `spl2-2026-11-19-pre-b0afefae.csv` (39201 s). pupu: autosave set aside as `autosave.v44`, reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, salvaged: 6 restored, 1 skipped (SPL 2's Leq history); TF 1 and TF 2 take `peak` off (new field). Rig file and calibrations read clean. CM4 standalone (REMOTE=127.0.0.1): rig meter FOH SPL metering again, 2 calibrations kept; its rig-meter logs set aside as `rig-logs.v44` (windows start again). Hellos from ketunkolo (CLI, app) and both kiosks |
| 0843c508 | 2026-11-18 | 90 / 44 | app and CLI only (pupu `bin/ac2` and `bin/ac2-ui`, ketunkolo, both kiosks — CM4 card root rw → install → restart → ro, netboot Pi 4); pupu ac2d stays 85507b49, not restarted: the Calibration page's status column wraps at the page edge instead of running off it at 1280 px; `ac2 levels` reads a frame metered under the rig's ballistic. Hellos from ketunkolo and both kiosks |
| 85507b49 | 2026-11-18 | 90 / 44 | harmonics of a generator sine on the spectrum (plate + H marks, THD, THD+N), the stimulus signal asked at the first arm and set in Settings › Audio I/O (pink / white / sine, 1 kHz on an FFT bin by default), `ac2 gen sine --lock`; includes protocol 89 (a delay find across a generator stop says so). Before the swap `spl leq export` on ketunkolo: `~/ac2-test/leq-export/foh-spl-2026-11-18-pre-85507b49.csv`, `spl2-2026-11-18-pre-85507b49.csv` (172801 s each). pupu: autosave set aside as `autosave.v43`, reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, salvaged: 6 restored, 1 skipped (SPL 2 log) — TF 1, TF 2 (stopped), Spectrum 1, Spectrum 2, SPL 2 (running), trace TF 1 S1; every pane layout is the default one (the saved ones lack the harmonics plate place). `rig.json`: the FOH SPL rig meter's saved layout lacked the same place, so the daemon reported the file damaged, read the rest (max level, labels, the meter itself) and kept the old file as `rig.json.damaged-1795009895`; the rewritten file reads clean. ketunkolo app and both kiosks (CM4 card root rw → install → restart → ro; netboot Pi 4) said hello to pupu |
| 332ec968 | 2026-11-12 | 88 / 43 | app only, same hosts and steps as 381d3f81 (includes 4b231266): the 3D cursor holds its spike (audio time, not age) and hover marks the spike a click picks; spikes grow past the range top (cap 2 spans above); Settings › Display "Invert vertical drag" (on); a stopped measurement holds its following level range; spikes scatter inside their cells (no orchard stripes). ketunkolo app connected to pupu; both kiosks `ac2-kiosk` active |
| 166a5abc | 2026-11-12 | 88 / 43 | app only, same hosts and steps as 381d3f81: tracked peaks also at the curve's edge, beside a gap and in multi-res unresolved ranges (the bass was never marked), none at 0 Hz; a 3D click picks the spike the pixel shows (the tallest covering it). ketunkolo app connected to pupu; both kiosks `ac2-kiosk` active |
| 381d3f81 | 2026-11-12 | 88 / 43 | app only on ketunkolo and both kiosks (CM4 card root rw → install → restart → ro; netboot Pi 4 installed); pupu ac2d stays de67d265, pupu `bin/ac2-ui` not updated: one movable legend plate on every view (no legend rows above the plot), peaks by P only (legend-click peak points gone; P bound in 3D), cursor values on the readout plate in both spectrographs, a click in 3D picks a spike as the cursor. ketunkolo app connected to pupu; both kiosks `ac2-kiosk` active |
| de67d265 | 2026-11-11 | 88 / 43 | pupu ac2d only, same steps as e25e4a39 (autosave restored, same session reopened): the fan-out hands a frame's blocks to the jobs before the meters, and the hop wake aims at JACK's callback time. `selftest frames` Spectrum 2 age p50 / p95 / max 4.5 / 7.0 / 10.0 → 2.0 / 4.3 / 14.8 ms, hop 16.0 ms; ac2d CPU 59 → 58 % of a core. The 375/s `ac2d-control` thread in `top -H` is JACK's process thread (named after the thread that opened the session). Pickup diagnostic: `RUST_LOG=warn,ac2=info,ac2d::hop_wake=debug` logs it once a minute. Hellos from ketunkolo and both kiosks |
| e25e4a39 | 2026-11-11 | 88 / 43 | pupu ac2d only (CLI, app and kiosks stay 197059ed, same protocol and session format; autosave restored: FOH SPL, Spectrum 1, Spectrum 2, SPL 2 running, TFs stopped as before; reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`): the fan-out wakes for each spectrum frame (hop end + ¼ period) instead of every device period. ac2d CPU 73.5 → 59 % of a core (3 × 20 s, same three viewers); `selftest frames` Spectrum 2 hop 16.0 ms, age p50 / p95 / max 2.2 / 4.9 / 24.5 → 4.5 / 7.0 / 10.0 ms. Hellos from ketunkolo and both kiosks |
| 197059ed | 2026-11-11 | 88 / 43 | multi-rig stage 3 (inputs from other rigs, the clock relation between rigs, transfer functions across rigs) and the per-hop live spectrum (ac2-a8). All four hosts: pupu (ac2d, CLI, app binaries; rig file 10 → 11 kept as `rig.json.v10`, max level, meters and monitor session carried over, `peers` new and empty), ketunkolo (CLI, app, its local `ac2d` started from `bin/` with setsid — it was found not running; rig file 10 → 11 kept as `rig.json.v10`; nothing to restore, reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`), the CM4 (192.168.9.35, card root rw → install → restarts → ro, read-only after) and the netboot Pi 4. Session format change: pupu `autosave.v42` set aside; reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, then `session salvage` once: 6 restored, 1 skipped (SPL 2's Leq history); ids 1–6 as before (FOH SPL rig meter loaded), trace TF 1 S1. Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-197059ed-20261111-0122.csv` (28 464 s) and `spl-2-before-197059ed-20261111-0122.csv` (28 321 s). pupu ac2d CPU (`top -d 10`/`-d 20`, same three viewers plus the restored measurements) about 57 → 74 % of a core; `ac2d-fanout` the largest thread at 23 %. Old kiosks refused at PROTO 86 until updated; hellos from the app and both kiosks. No WARN beyond the ufw note, the format set-aside and those refusals |
| 586a5f86 | 2026-11-10 | 86 / 42 | app only, same hosts and steps as b05fe498 (daemons stay d5562480): sample-to-pixel latency cut (no glide lag, display-clock spectrograph scroll, link drain on arrival; ketunkolo 3D seen capture → present 53 → 15 ms p50, 64 → 30 ms p95, docs/design/latency-study.md §7), `ac2-ui --latency-log`, `ac2 selftest frames`, legend rows in the flat and 3D spectrographs, follow keeps 0.2 span headroom on top, double-tap gone. Kiosk ac2-ui CPU: CM4 67 → 66 %, netboot Pi 4 46 → 63 % of a core. Hellos from ketunkolo and both kiosks |
| b05fe498 | 2026-11-10 | 86 / 42 | app only (ac2-ui on ketunkolo, pupu's `bin/`, the CM4 .35 card root rw → install → kiosk restart → ro, and the netboot Pi 4; daemons stay on d5562480, same protocol): the spectrum level axis follows its content (Settings › Display *Level axis follows*, double-tap fits), peak points from a legend or spectrograph caption click, the 3D rows glide between frames and curve colours are made once per theme (ketunkolo's app went from about 19 % to 9 % of a core on the maximised 3D view). Hellos from ketunkolo and both kiosks |
| d5562480 | 2026-11-10 | 86 / 42 | 3D spectrograph (4th G view of a Spectrum pane, axes on hover; x86 only — the Pi kiosks' V3D reads it as unavailable and G skips it). All four hosts: pupu (ac2d, CLI, app binaries), ketunkolo (CLI, app, its local `ac2d` restarted from `bin/` with setsid; rig file 9 → 10 kept as `rig.json.v9`; nothing to restore, reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`), the CM4 (192.168.9.35, card root rw → install → restarts → ro) and the netboot Pi 4. Session format change: pupu `autosave.v41` set aside; reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, then `session salvage`: 6 restored, 1 skipped (SPL 2's Leq history); ids 1–6 as before (FOH SPL rig meter loaded), trace TF 1 S1. Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-d5562480-20261110-1724.csv` and `spl-2-before-d5562480-20261110-1724.csv` (172 800 s each). Old kiosks refused at PROTO 85 until updated; hellos from the app and both kiosks. Also carries the peak-hold fix after a daemon restart (d53c76d3). b1683950 after it only splits files (no behaviour change) |
| d35f35e9 | 2026-11-09 | 85 / 41 | pupu daemon only (ac2d + CLI; app hosts stay on 9c06f264, same protocol): refused requests warned once per client (c979ad0f), `selftest stamps`/`selftest net` timing tools. FOH SPL per-second Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-d35f35e9-20261109-1022.csv` (172 800 s). Autosave restored as is (5 measurements + SPL 2 rig meter), monitor-at-start capture-only, then reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, ids 1–6 as before, in 1+2 pair kept. ketunkolo app and both kiosks said hello at once. No WARN beyond the usual ufw note |
| 9c06f264 | 2026-11-06 | 85 / 41 | sample clock read against the disciplined clock, its basis on the wire; settings footer layout fix. All four hosts: pupu (ac2d, CLI, app binaries), ketunkolo (CLI, app, its local `ac2d` restarted from `bin/` with setsid, empty autosave, reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`; `ui.toml` `[daemon] start_local = false` kept), the netboot Pi 4 and the CM4 (192.168.9.35, card root rw → install → restarts → ro). No format change (session 41, rig file 9, calstore 4, raw 2): pupu autosave restored as is (5 measurements, 1 trace, FOH SPL rig meter loaded), monitor-at-start opened capture-only, then reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, ids 1–6 as before. Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-9c06f264-20261106-0511.csv` and `spl-2-before-9c06f264-20261106-0511.csv` (172 800 s each). Clocks, two reads ≥ 150 s after the opens (05:15 and 05:17 UTC): pupu (FF400 free-running) `sample clock +6 ppm` then `+4 ppm against the system clock (last minute)`, `system clock synced, OS bound ±0.5 ms` / `±0.6 ms`; ketunkolo (Babyface on an atomic reference over ADAT) `sample clock 0 ppm against the system clock (last minute)` both times, `system clock synced, OS bound ±0.5 ms` / `±1.0 ms` — both match the ground truth (≈ +5.6 and ≈ 0 ppm). Old kiosks were refused at PROTO 84 until updated (≈ 820 per-request `data request … dropped` WARN lines in 3 min); hellos from the app and both kiosks, no error lines after |
| 761568dd | 2026-11-06 | 84 / 41 | multi-rig stage 2: clock lines (`ac2 status` *sample clock* / *system clock*, Settings › Connection › Clocks) and other-rig stimulus chips. All four hosts: pupu (ac2d, CLI, app binaries), ketunkolo (CLI, app, its local `ac2d` restarted from `bin/` with setsid, empty autosave, reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`; `ui.toml` `[daemon] start_local = false` kept), the netboot Pi 4 and the CM4 (192.168.9.35, card root rw → install → restarts → ro). No format change (session 41, rig file 9, calstore 4): pupu autosave restored as is (5 measurements, 1 trace — the operator deleted the others on 11-05; FOH SPL rig meter loaded), monitor-at-start opened capture-only, then reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, ids 1–6 as before. Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-761568dd-20261106-0312.csv` and `spl-2-before-761568dd-20261106-0312.csv` (172 800 s each). Clocks after >60 s: pupu `sample clock +5 ppm against the system clock (last minute)`, `system clock synced, OS bound ±25 µs`; ketunkolo local +8 ppm, ±0.5 ms. Old kiosks were refused at PROTO 83 until updated; hellos from the app and both kiosks, no error lines |
| d2edeaaf | 2026-11-04 | 83 / 41 | app only, ketunkolo (daemons and kiosks stay on f1f02a90; 497b0359 earlier the same day): a measurement made in the app opens on a screen of its own, stored as its own panes (on a blank screen it takes the empty focused pane) (one pane of its kind; a transfer's stack, an alignment's view) instead of a pane split beside the focused one, which had made the whole screen the new measurement's own panes. Measurements made before keep the layouts they took (`ac2 meas layout clear <meas>`); previous app in `~/ac2-test/bin.prev` |
| f1f02a90 | 2026-11-03 | 83 / 41 | data wire as ROUTER/DEALER with per-peer byte credit, keyframes and delta chains (PROTO 81–83); the app no longer embeds a daemon, it finds or starts `ac2d`; ac2d takes a per-user instance lock (exit 3). pupu (ac2d, CLI, app binaries), ketunkolo (CLI, app, its local `ac2d` restarted from `bin/` as before, empty since 89ab40af's v40 set-aside; reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`) and the netboot Pi 4. ketunkolo `ui.toml` got `[daemon] start_local = false` before the app's first start (backup `ui.toml.pre-f1f02a90`); the app dropped its "this computer" embedded rig and spawned no ac2d. pupu's unit unchanged (ExecStart flags parse). No format change: autosave restored as is (5 measurements, 3 traces, FOH SPL rig meter loaded, calibration store 2 cals / 2 mics); the daemon's monitor-at-start opened capture-only, then reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, ids 1–6 as before. Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-f1f02a90-20261103-1502.csv` (46 411 s) and `spl-2-before-f1f02a90-20261103-1502.csv` (46 397 s). The old netboot kiosk retried at ~10 Hz ("refused a client at protocol version Some(80)") until updated. CM4 off the network, still on 89ab40af: refused at PROTO 80 until updated |
| 98db509e | 2026-11-03 | 80 / 41 | app only (ketunkolo, CM4 and netboot kiosks; daemons stay on 89ab40af): the measurement list is a tree rooted at each connected rig (one rig too); a rig's arrow folds its branch (`N measurements · M traces · folded`), kept per rig in `ui.toml` `folded_rigs` |
| 89ab40af | 2026-11-03 | 80 / 41 | pane references on the wire: a pane holds `Nothing`, curves (a measurement's group, a live curve, a trace; each naming its rig), a meter, inputs, a pair or a walk; C ticks measurements into the focused pane (per-measurement compare lists gone, `meas.compare` gone); rig file 9. All hosts (pupu ac2d/CLI/app, ketunkolo ac2d/CLI/app, CM4 and netboot kiosks). FOH SPL Leq exported before to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-89ab40af-20261103-0209.csv` (106 238 s). pupu `rig.json` v8 kept as `rig.json.v8`, written as 9 (FOH SPL meter, Art-Net cues and target kept). Session reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`; `autosave.v40` salvaged after setting SPL 2's top-left pane to FOH SPL (the operator's two-meter view): 8 restored, 1 skipped (SPL 2's Leq log), no compare lists to move; ids TF 1 2, Spectrum 1 3, TF 2 4, Spectrum 2 5, SPL 2 6. ketunkolo's ac2d: its one-measurement autosave set aside as `autosave.v40` (not salvaged), session reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`. During the restart the operator saw the Art-Net light flash white (LCpeak cue's fault colour) about once a second; steady `ok` afterwards, cause not found |
| b263ff6b | 2026-11-03 | 79 / 40 | app only (ketunkolo, CM4 and netboot kiosks; pupu ac2d and ketunkolo's ac2d stay on ec71a7cc): one way into a pane — no pane chip, a row dropped on a pane changes it (middle replaces and turns its kind, edge splits), every connected rig listed under its heading, Inputs rows drag (a pair opens the goniometer), a measurement row brings only its own panes, an unpicked pane reads *nothing picked*, a new measurement never covers a pane that shows something; palette *Choose pane measurement…*, Shift+drop compare, P on Inputs rows gone. ketunkolo rebooted first (NVIDIA 615.78 userspace vs 615.71 module: no Vulkan adapter); after it, its ac2d restarted and session reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`. The SPL 2 layout's pane 1 shows FOH SPL again |
| ec71a7cc | 2026-11-01 | 79 / 40 | a pane pick the app does not list yet (a rig meter arriving after the layout) waits instead of being replaced by the selected measurement and stored back — SPL 2's stored layout already had SPL 2 in both SPL panes (FOH SPL lost before 10-28), so FOH SPL has to be picked back once; a loaded session's renumbered measurements keep their pane picks and compare lists; rigs on the app's host named `<host> · ac2d` / `<host> · in this app`. Earlier the same day the CM4 kiosk (192.168.9.35, off the network at 6de81951's deploy) was still on d682bad0 and refused at PROTO 77 (blank screen): updated to 6de81951 from the netboot root's binaries. No format change: pupu's autosave restored as is (ids 1–6), reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`. Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-ec71a7cc-20261101-2038.csv` (128 289 s) and `spl-2-before-ec71a7cc-20261101-2038.csv` (172 800 s). ketunkolo: CLI and local ac2d updated, local session reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`; the app does not start (`vulkan found no adapters`): the NVIDIA userspace was upgraded to 615.78 at 04:31 while the 615.71 kernel module stays loaded until a reboot. Both kiosks (CM4, netboot Pi 4 back online) on ec71a7cc, hellos at pupu |
| 6de81951 | 2026-10-31 | 79 / 40 | pupu (daemon + CLI), ketunkolo (app, CLI, local ac2d) and the netboot Pi 4's NFS root; ac2d now builds the git crate ac2-roomsim (simulation overlays). No format change: pupu's autosave restored as is (5 measurements, 3 traces; FOH SPL rig meter loaded, calibration store 2 cals / 2 mics), reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, ids 1–6 as before. Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-6de81951-20261031-0859.csv` (116 546 s) and `spl-2-before-6de81951-20261031-0859.csv` (116 528 s). ketunkolo had rebooted (app and local ac2d not running): local ac2d restarted, autosave restored (Spectrum 1), reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3` (128 frames); app started, said hello to pupu. Both kiosks off the network (CM4 .35, netboot .249 no ARP answer): netboot rootfs updated offline (boots 6de81951), the CM4 card still on d682bad0 — update it when it is back |
| d682bad0 | 2026-10-30 | 77 / 40 | spatial walk stage 3 (sweep walks, room parameters over a walk), several mics per walk, one sweep play recording several mics (a trace per mic), range across positions on transfer averages. Calibration store and rig.json read as is (in 1 electrical cal and in 2 calibrator cal intact, FOH SPL rig meter loaded); `rig-logs` kept this time, so FOH SPL's per-second Leq carries on. Leq exported before the stop anyway to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-d682bad0-20261030-0037.csv` (13 707 s) and `spl-2-before-d682bad0-20261030-0037.csv` (13 686 s). Session format change: `autosave.v38` set aside on both daemons. pupu reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`, then `session salvage`: 8 restored, 1 skipped (SPL 2's Leq history); ids 2–6 as before, three traces. ketunkolo local reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3` (128 frames), salvage 1 restored (Spectrum 1). ketunkolo app (it had been closed since 10-29 22:23 UTC) and both kiosks (CM4 192.168.9.35, netboot Pi 4) said hello to pupu at PROTO 77 |
| 2567afd8 | 2026-10-29 | 75 / 38 | spatial walks (room plans, guided spatial average, walk pane, Shift+W; walks keep their capture context). Calibration store and rig.json read as is (in 1 electrical cal and in 2 calibrator cal intact, FOH SPL rig meter loaded); `rig-logs` (format 36) set aside, so FOH SPL's per-second Leq starts again. Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-2567afd8-20261029-2048.csv` (93 535 s) and `spl-2-before-2567afd8-20261029-2048.csv` (93 532 s). Session format change: `autosave.v36` set aside on both daemons. pupu reopened `--in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"` (in 1+2 mic pair as before), then `session salvage`: 8 restored, 1 skipped (SPL 2's Leq history); TF 1, Spectrum 1, TF 2, Spectrum 2 ids 2–5 as before, SPL 2 now id 6 (was 46), three traces. ketunkolo local reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`, salvage 1 restored (Spectrum 1). ketunkolo app and both kiosks (CM4 192.168.9.35, netboot Pi 4) said hello to pupu at PROTO 75 |
| 2cc15360 | 2026-10-28 | 72 / 36 | app only, ketunkolo and both kiosks: a measurement row whose own layout has several panes brings them all out of W (one pane alone); before, only the focused pane showed until a split cleared W (SPL 2 report). Daemons stay on fd502695 |
| 4011839b | 2026-10-28 | 72 / 36 | app only, ketunkolo and both kiosks: SPL panes on screen share one Leq column scale (union of their ranges; Settings › Display › Leq scale turns it off) — FOH SPL (LAFmax limit 115) beside SPL 2 (105) had read 50…120 vs 50…110. Daemons stay on fd502695 |
| c2f3ac78 | 2026-10-27 | 72 / 36 | app only, ketunkolo and both kiosks: multi-rig stage 1d — a pane's list offers every connected rig's measurements and meters under rig headings, a pick pins the pane to that rig (`kettu · …`), ui.toml keeps the pin by rig id and finds the rig again at any address. Daemons stay on fd502695 |
| 85d90436 | 2026-10-27 | 72 / 36 | app only, ketunkolo and both kiosks: input meters follow each rig through a switch (adding a second rig froze the meters of both: `Meters` went to the rig shown before). pupu rebooted once into a test kernel by another session; user units fixed after it (`ff400-boot.service`, ac2d ordering, see above). Daemons stay on fd502695 |
| d2210d95 | 2026-10-27 | 72 / 36 | app only, ketunkolo and both kiosks (CM4 192.168.9.35, netboot Pi 4): multi-rig stage 1c — the app holds many rigs: a rig drop-down in the top bar (switch, *Connect a rig…*, close; also *Rigs…* in Ctrl+K), rigs remembered in ui.toml and reconnected at start, panes of another rig titled with its name, Shift+Esc stops every rig's stimulus. Both kiosks said hello to pupu. Daemons stay on fd502695 |
| fd502695 | 2026-10-27 | 72 / 36 | daemons (pupu, ketunkolo local, both kiosks' ac2d; kiosk apps reinstalled from the same build, code as 20a21804): NO REFERENCE and NO SIGNAL judge the level over 125 ms spans, not per block — quiet pink noise near the floor in short blocks (pupu: 2.7 ms) could leave NO REFERENCE stuck. No format change: autosaves restored (pupu 5 measurements, 3 traces), both sessions reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3`. ketunkolo app stays 20a21804 |
| 20a21804 | 2026-10-27 | 72 / 36 | app only, ketunkolo and both kiosks: multi-rig stage 1b (the app keeps each daemon's state apart, one link per rig; one rig still), and the Audio I/O page keeps rows ticked while its device list answer is in flight (the Windows-flaky drag test). ui.toml's per-device session and stimulus-output memories are now keyed by rig and dropped once. Daemons stay on ea83abb7 |
| ea83abb7 | 2026-10-27 | 72 / 36 | multi-rig stage 1a: every daemon has a rig id (`~/.config/ac2/rig-id`; pupu 26b1c286d80b073e, ketunkolo local 36024a42feeabc9c) and a name in the hello, `ac2 daemon status` prints both, every layout pane names its rig; Ember glow (Settings › Display, goniometer). Rig file read from 7, written as 8: the FOH SPL rig meter kept running. FOH Leq 2026-10-27 00:36 – 05:11 UTC (16 480 s) exported to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-ea83abb7-20261027-0511.csv`. Session format change: `autosave.v35` set aside on both daemons; both reopened `--in 1-8 --outputs 2 --loopback-out 1 --loopback-in 3` (the operator's current setup; in 1+2 a mic pair), then `session salvage`: pupu 8 restored, 0 skipped (ids 2–6 as before, three traces), ketunkolo local 1 restored (Spectrum 1, now id 1). CM4 (192.168.9.35) and netboot Pi 4 kiosks and the ketunkolo app said hello at PROTO 72 |
| dece467e | 2026-10-27 | 71 / 35 | app only, ketunkolo and both kiosks (CM4 192.168.9.35, netboot Pi 4): ad4ab71a, a squeezed Programme meter block writes its row words once. Daemons (pupu, ketunkolo local) stay on 434f20fa |
| 434f20fa | 2026-10-27 | 71 / 35 | programme-meter stage 5 (a pair opens a Goniometer pane and a Meters pane, G steps them, ember decay on the meter form, Inputs list one unit per header), mic pairs and sessions without a reference, JACK spare inputs, the app paces its own frames, another daemon lists its own devices. rig.json read from version 5 (kept as `rig.json.v5`), written as 7. FOH Leq 2026-10-26 17:17 – 10-27 00:36 UTC (26 291 s) exported to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-434f20fa-20261027-0036.csv`. Session format change: `autosave.v34` set aside, session reopened 8 in / 6 out, loopback 2, then `session salvage`: 8 restored, 0 skipped (ids 2–6 as before, three traces). ketunkolo app and its local ac2d updated; its `autosave.v34` salvaged after opening in 1–2 capture-only as a mic pair (in 1+2 had been a digital pair; SPL 1 and SPL 2 need a mic): 2 restored, their Leq history not. CM4 (192.168.9.35) and netboot Pi 4 kiosks said hello at PROTO 71 |
| 2a96ac7f | 2026-10-26 | 69 / 34 | programme-meter stage 4 and f4eb1b25: Inputs/Programme readouts hold still (fixed slots), spectrum top-5 peak list as a movable plate, plate background setting (see-through / solid), loudness bars per line/digital source on a target-relative scale and a movable, resizable loudness plate (T hides it), rig `levels.loudness_target` −23 LUFS. rig.json read from version 3 (kept as `rig.json.v3`), written as 5; FOH SPL meter loaded. FOH Leq 2026-10-24 17:17 – 10-26 17:17 UTC (172 800 s) exported to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-2a96ac7f-20261026-1717.csv`. Session format change: `autosave.v32` set aside, session reopened 8 in / 6 out, loopback 2, then `session salvage`: 8 restored (TF 1, Spectrum 1, TF 2, Spectrum 2 now 2–5 with their own panes, math 6, three traces), 3 skipped (trace CSVs no manifest entry names). CM4 (192.168.9.35) and netboot Pi 4 kiosks said hello at PROTO 69 |
| cfa1a5b3 | 2026-10-25 | 67 / 32 | ketunkolo app and both kiosks only (no wire change; pupu ac2d stays 78c22812): a pair is made by *pair* on each of two inputs, Esc always closes the Audio I/O page; *Alignment* and *Programme meter* rows in the New measurement chooser; the Programme meter settings form (what to meter, the rig's meter settings), reopened by *Edit measurement…* on a Programme pane. All three clients said hello to pupu |
| 78c22812 | 2026-10-24 | 67 / 32 | programme-meter stage 3: BS.1770-5 / R128 loudness per line/digital source (Programme pane column, `ac2 levels` loudness table, `--json` −∞ as `"-inf"`). Autosave restored as is (no format change); session reopened 8 in / 6 out, loopback 2. pupu's inputs are all mic, so it has no loudness sources. FOH Leq 10:07–14:05 UTC exported to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-78c22812-20261024-1705.csv`. CM4 (192.168.9.35) and netboot Pi 4 kiosks reconnected at PROTO 67. The operator removed measurements 2–6 (`meas rm N --delete-traces`, one id per call) and re-salvaged the layouts: TF 1, Spectrum 1, TF 2, Spectrum 2 are now 7–10 with their own panes, math 11 |
| e7cfbc83 | 2026-10-24 | 66 / 32 | pupu ac2d + CLI only: old pane layouts read their measurement pick (rig settings v2, salvage of format 31). The set-aside `rig.json.damaged-1792835725` copied back as `rig.json` and read whole (FOH SPL meter layout back; 1c900b63's file kept as `rig.json.written-by-1c900b63`); FOH Leq 09:55–10:07 exported to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-e7cfbc83-20261024-1007.csv`. The four measurements salvaged by 1c900b63 still lack their layouts (re-salvage needs them removed first; left to the operator) |
| 1c900b63 | 2026-10-24 | 66 / 32 | programme-meter stage 2 (PPM Type I/II/VU/true peak, overs, correlation, ember goniometer, Programme pane, `ac2 levels`); rig settings v3. Session format change: `autosave.v31` set aside, session reopened 8 in / 6 out, loopback 2, then `session salvage`: 8 restored, 0 skipped, but the layouts of TF 1, Spectrum 1, TF 2, Spectrum 2 dropped (`unknown field meas`), and rig.json set aside for the same reason (fixed by e7cfbc83). FOH Leq 03:07–09:55 exported to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-1c900b63-20261024-0955.csv`. CM4 kiosk ac2pi-0ab1c6 (192.168.9.35, Wi-Fi leaf) and the netboot Pi (192.168.9.249, updated on the Pi) on 1c900b63; CM4 UI sockets keepalive 3 |
| dda5f233 | 2026-10-24 | 64 / 31 | clients only (CM4 + netboot kiosks, netboot rootfs, ketunkolo app; by the Pi session ~09:00 UTC): libzmq TCP keepalive compiled in, the app reconnects after 10 s without keepalives; pupu ac2d stayed on 7823115d |
| 7823115d | 2026-10-24 | 64 / 31 | programme-meter stage 1 (input kinds, pairs, `cal.line`); calibration store v4 read the v3 file, in 1 electrical cal intact; autosave readable (no salvage); FOH SPL per-second Leq exported before the stop to ketunkolo `~/ac2-test/leq-exports/foh-spl-before-7823115d-20261024-0307.csv`; session reopened 8 in / 6 out, loopback 2; CM4 kiosk ac2pi-0ab1c6 (192.168.9.33, card, `ac2pi-rw`/`-ro`) and the offline netboot rootfs updated; netboot Pi was powered off |
| 649bc58c | 2026-10-21 | 62 / 31 | app only (ketunkolo, Pi): a dropped plate slides clear of the others and the grip stops at a neighbour; palette queries of several words match title and keywords word by word ("phase wrap") |
| 0712d3df | 2026-10-21 | 62 / 31 | curves as traces: targets and loudness curves filed under the measurement they were added on, EQ sets as rows (`EQ · N sections`), drop a row on a row opens the math dialog prefilled; pane captions name only drawn traces. pupu daemon restarted: FOH SPL Leq exported to ketunkolo `~/ac2-test/leq-export/foh-spl-2026-10-21-pre-0712d3df.csv` (12284 s); session format unchanged, autosave restored itself; the two loudness 85 → 100 phon curves moved from Imported under TF 1 |
| 3cd04891 | 2026-10-21 | 61 / 31 | built-in target curves (Z opens a chooser: load a file, flat, house tilt with an optional LF shelf, loudness shift X → Y phon from ISO 226:2003, "not an EQ target"; `ac2 trace target`); dialog footers name only the keys the dialog has. pupu daemon restarted: FOH SPL Leq exported to ketunkolo `~/ac2-test/leq-export/foh-spl-2026-10-21-pre-3cd04891.csv` (13766 s), autosave.v30 salvaged: 7 restored, 0 skipped |
| b3c24091 | 2026-10-21 | 60 / 30 | the cursor mark's comb line asks the curve for evidence (numbers only with a third peak / notch one Δf on within 10 %, else "uneven, no third peak"; "smoothing 1/6 oct hides combs under … Hz here" when the smoothing is too coarse); plates move and take a text size (drag the legend, cursor-values and mark plates, the corner grip scales text 0.75–3×, double-click puts one back; kept per pane in the layout, on the wire). pupu daemon restarted: FOH SPL Leq exported to ketunkolo `~/ac2-test/leq-export/foh-spl-2026-10-21-pre-b3c24091.csv` (84896 s), autosave.v29 salvaged: 7 restored, 0 skipped; rig-logs kept (rig.json format unchanged) |
| bb62ce83 | 2026-10-21 | 59 / 29 | app only (ketunkolo, Pi; pupu daemon stays on c7ba3b04): the cursor mark's comb line shows only when the mark and the cursor are both peaks or both notches |
| 3310ea85 | 2026-10-20 | 59 / 29 | app only (ketunkolo, Pi; pupu daemon stays on c7ba3b04): cursor jumps to the next / previous peak or notch (Alt+P / Alt+N, Shift back), cursor mark with Δ and comb path readout (Alt+D, Alt+Shift+D clears), Settings › Display "Peak / notch jumps" (stands out by 3 dB); headroom advice on transfer panes (lower / raise the stimulus, never changes a level; a calibrated input is never told to raise its gain), four Display rows |
| c7ba3b04 | 2026-10-20 | 59 / 29 | alignment aid (Alt+M, `ac2 align`: delay and polarity of two transfer traces over an overlap band, 0.00 ms reads "no delay"), EQ what-if (Alt+E editor, EQ sets on a measurement, predicted "after EQ" curves, `ac2 meas eq`, APO / REW filter text import and export), EQ edits sent one at a time, `ui --smoke` asks for devices. `rig-logs` (format 28) set aside, so the rig meter's per-second Leq starts again (exported before to ketunkolo `~/ac2-test/leq-export/foh-spl-2026-10-20-pre-c7ba3b04.csv`, 172 801 s). Session reopened `--in 1-8 --outputs 6 --loopback-out 2 --loopback-in 2`; `session salvage autosave.v28`: 7 restored, 1 skipped (`traces/3-c4d2aafaaef19dbe.csv`, a file no manifest entry names), ids unchanged; Spectrum 1/2 kept span 120 s / 10 s and inferno |
| 1d08be20 | 2026-10-20 | 58 / 28 | app only (ketunkolo, Pi; pupu daemon stays on e57cbf74): audit rounds D–E. Level fields parse units the CLI way (dBFS fields refuse `-20db`; decimal comma, U+2212 minus and spaced units accepted); internal restructure only otherwise (app state, daemon control, parameter structs), no wire or session format change |
| e392d380 | 2026-10-20 | 58 / 28 | app only (ketunkolo, Pi; pupu daemon stays on e57cbf74): a session kept from before (autosave restored, no audio yet) opens no Sessions dialog, Ctrl+M then opens the audio setup; settings sidebar drops the Alt+digit column (hover names the key) |
| 2ca59e0f | 2026-10-20 | 58 / 28 | app only (ketunkolo, Pi; pupu daemon stays on e57cbf74): audit rounds A–C + PNG export. Keys: Settings pages Alt+←/→ (Ctrl+Tab gone), Alt+7 Rig, Esc stops only, End back to live, Shift+T cursor, Shift+E notifications, Delete / new log confirm with their own key (Enter inert), `maximise_pane` id; "Audio I/O" names the device setup; signed dBFS, levels and limits "dB SPL", "resolution", FFT length, room band labels "1000"; palette *Export pane as PNG…*; dev builds line tables only |
| 292d27f4 | 2026-10-20 | 58 / 28 | app only (ketunkolo, Pi; pupu daemon stays on e57cbf74): no session → Sessions dialog at start and for anything that needs one, Audio & I/O only after New (heading "New session — audio", Open session pinned at the page foot), P "Peaks" (tracking draws no hold), hidden Ctrl+K keywords ("unwrap" → phase), first transfer "Reference → <mic>", a new measurement shows unfolded with its live row |
| 36b83512 | 2026-10-17 | 58 / 28 | app only (ketunkolo, Pi; pupu daemon stays on e57cbf74): a fresh session opens the New measurement chooser (the transfer offer is gone), Q on the last pane names N and Ctrl+M, hints name the bound keys, Audio & I/O page reordered (device → inputs → outputs → reference → rate/buffer → Open session), Ctrl+K titles terse and uniform (175 of 197 changed, ids unchanged) |
| e57cbf74 | 2026-10-17 | 58 / 28 | rig.json format 2 (rig meters as a narrow rig-owned type, sections read independently, damaged sections taken from `.prev`): pupu's file read from version 1, kept as `rig.json.v1`, written as 2, rig meter loaded, no damage; autosave restored as is; V, trace-row clicks, Tab and delete-next only select (no pane moves); session reopened `--in 1-8 --outputs 6 --loopback-out 2 --loopback-in 2`; REW (device "PCM: pipewire") left running |
| 7f896c18 | 2026-10-17 | 58 / 28 | per-measurement display settings on the daemon (B, P, spectrograph span and colours, offset), compare picks its target first and lists live on the target measurement, pane picks and level ranges saved in the layout, list child rows only select, spectrum peak tracking (P: off / hold / hold + top 5), transfer min/max tracking with comb readout (P; Shift+P steps wrapped / unwrapped / group delay), cursor readouts name tone / density / band. First start set `rig.json` aside as damaged (its rig SPL meter lacked the new `compared` / `offset` fields): the set-aside copy with `"compared": []`, `"offset": 0.0` added was installed and the daemon restarted, rig meter back; `rig-logs` (format 27) set aside, so the rig meter's per-second Leq starts again (exported before to ketunkolo `~/ac2-test/leq-export/foh-spl-2026-10-17-pre-7f896c18.csv`). Session reopened `--in 1-8 --outputs 6 --loopback-out 2 --loopback-in 2`; `session salvage autosave.v27`: 7 restored, 0 skipped, ids unchanged (notes: spectra got default display settings); ketunkolo's old `spectrograph_span_s = 10` / `"inferno"` set on both spectra with `meas set --span 10 --colours inferno` |
| 8b82a6a2 | 2026-10-17 | 57 / 27 | app only (ketunkolo, Pi; pupu daemon stays on bf60fbc2): stacked frequency panes share one plot x range (cursor and ticks line up under a spectrograph), spectrum panes fit their level axis on first show, a chip pick in a row's own panes comes back with that row |
| 46435b07 | 2026-10-17 | 57 / 27 | app only (ketunkolo, Pi; pupu daemon stays on bf60fbc2): every pane draws only its own measurement's group (spectrum, SPL, sweep too; C compares, Imported only after Move to measurement…), Ctrl+M New measurement chooser, spectrograph colour maps (Settings › Display), spectrum fill style (B: line / fill / bars), spectrum cursor kept at the clicked Hz |
| b4415bfe | 2026-10-17 | 55 / 27 | Leq history strip browsable over the whole log (wheel/drag/I/O/←/→, Home live), `spl.history_get` range, Ctrl+K "Export Leq log (CSV, on this computer)…"; monitor at start opened capture-only, session reopened `--in 1-8 --outputs 6`; FOH SPL Leq history exported before to ketunkolo `~/ac2-test/foh-spl-leq-pre-b4415bfe.csv`; Pi `ui.toml` kept `chrome = "no_grid"`. FF400 auto-recovery (sys repo `pupu/`: udev stop on removal, `ff400-recover` restores the mixer and starts JACK, card found by id prefix) passed a quick and a ~22 s unplug: audio back 22 s / 37 s after the cut |
| f483381e | 2026-10-16 | 54 / 27 | Art-Net cue changes fade over a rig-wide time (default 1 s, gamma 2.2, `ac2 artnet fade`, Rig monitor "Fade (s)" row); autosave restored as is, monitor at start opened capture-only then session reopened `--in 1-8 --outputs 6`; rig kept Art-Net target 192.168.9.82 universe 0.0.2, OSC target off; FOH SPL Leq history exported before to ketunkolo `~/ac2-test/foh-spl-leq-pre-f483381e.csv` (not needed) |
| e3269ade | 2026-10-16 | 53 / 27 | app only (ketunkolo, Pi; pupu daemon stays on af019f24): cue lines and Rig monitor texts edited at a caret, "+ dB SPL" toggle (was "Level"), cue fold kept across Apply |
| af019f24 | 2026-10-16 | 53 / 27 | Art-Net DMX cues (one universe, channel=value per cue state, HTP, on change + 1 s keepalive; `ac2 artnet`, `ac2 cue`, Rig monitor page rows); `autosave.v26` salvaged: 5 measurements + 3 traces, FOH SPL Leq history skipped (exported to ketunkolo `~/ac2-test/foh-spl-leq-pre-af019f24.csv`); session reopened `--in 1-8 --outputs 6`; `rig.json` kept the OSC target 192.168.9.25:7700 |
| dec18de7 | 2026-10-16 | 52 / 26 | app only (ketunkolo, Pi; pupu daemon stays on ad18076e): Settings pages keep scroll and typed text while the mirror updates (Leq page reaches its Rig section, Send test types), Rig monitor sidebar entry aligned |
| ad18076e | 2026-10-16 | 52 / 26 | rig monitor + OSC cues (rig-scoped SPL meters in `rig.json`, `osc.target`/`osc.test`, ok/near/over/fault cues resent each 1 s), rev-guarded `meas.update`, reply warnings; `autosave.v25` salvaged: 5 measurements + 3 traces restored, FOH SPL Leq history skipped (exported before to ketunkolo `~/ac2-test/foh-spl-leq-pre-ad18076e.csv`); session reopened `--in 1-8 --outputs 6`; `rig.json` read as is (no OSC target, monitor at start off) |
| c03e40dc | 2026-10-14 | 51 / 25 | app only (ketunkolo, Pi; pupu daemon stays on 70655493): the sweep's reference harmonics dotted in the distortion pane, E hides them |
| 70655493 | 2026-10-13 | 51 / 25 | sweep harmonics against the ideal emitted sweep, reference harmonics on the wire (PROTO 51); autosave restored as is (5 measurements, 3 traces), session reopened `--in 1-8 --outputs 6`; crosscheck rig run follows |
| f530d1f9 | 2026-10-13 | 50 / 25 | app only (ketunkolo, Pi; pupu daemon stays on 438048f2): T also takes the band view's and Leq columns' 10 dB lines (no grid) and scale numbers (traces only) |
| 47d7298a | 2026-10-13 | 50 / 25 | app only (ketunkolo, Pi; pupu daemon stays on 438048f2): T on an SPL pane hides the limit text (OK/NEAR/OVER, stay ≤, limit), the Shift+L status-text row is gone; no `ui.toml` had `[leq] status_text`; stray own layouts of FOH SPL, Spectrum 1 and Spectrum 2 cleared with `meas layout clear` |
| 438048f2 | 2026-10-13 | 50 / 25 | pupu only (daemon and CLI; app hosts stay on 7e863a50): session loads check SPL logs and trace data; autosave restored as is (5 measurements, 3 traces, nothing set aside), session reopened `--in 1-8 --outputs 6` |
| 7e863a50 | 2026-10-13 | 50 / 25 | drag rows onto panes (edge-drop splits, Shift-drop compare), Ctrl+Z / Ctrl+Shift+Z undo of pane edits, Leq status text "colours only" (Shift+L, off by default), file.recover / file.salvage as file jobs; autosave restored as is, session reopened `--in 1-8 --outputs 6` |
| 26508046 | 2026-10-13 | 50 / 25 | edits go only to the chosen row's own layout (a chip pick no longer writes the picked measurement's), rate in bits, the audit fixes (gen.acquire disarm, request dedup, file I/O workers, per-pane level axes, hide/compare by id); autosave restored as is |
| 6630842e | 2026-10-13 | 50 / 25 | top-bar marquee + fixed number slots, Ctrl+S, T hides marks, viewer keeps its panes; FOH SPL's stray own layout (a copy of TF 1's, written by the desk under the fixed bug) cleared with `meas layout clear`; Pi `ui.toml` rewritten pinned to FOH SPL (`ui.toml.bak-1791600215` had `ir_mode` and `transfer_view = "response"`, which drop the section) |
| 6d5a4275 | 2026-10-13 | 50 / 25 | top-bar health meter (host CPU, DSP load, xruns, MB/s, fps); autosave restored as is, session reopened `--in 1-8 --outputs 6` |
| 5f18a3ef | 2026-10-12 | 49 / 25 | autosave restored as is (no format change since 2c07efef); input 1 recalibrated electrically with the mic loading (MM1 330 Ω → FF400 XLR 2 kΩ, −1.3 dB): 0 dBFS = 120.5 dB SPL (was 119.1), volts from the AD2 at 1 kHz −40 dBFS |
| 0fef18ea | 2026-10-11 | 43 / 25 | app only (ketunkolo, Pi): a pane whose measurement disappears waits for its name to return |
| 2c07efef | 2026-10-11 | 43 / 25 | salvage of `autosave.v24` restored all twelve measurements; the Pi kiosk fell back to TF 1 during salvage and saved that layout (fixed by 0fef18ea; old file `ui.toml.bak-tf1`) |
| c7bd24b1 | 2026-10-11 | 42 / 24 | first format change restored with `session salvage`; only the per-second Leq history skipped |

## FF400 line out, absolute level (2026-11-20)

Measured with the operator's DMM on JACK playback 5, tip to ring, with that jack's cable off.
That is the rear jack labelled "out 5", as the operator confirmed. The output level was at +4 (RME's +13 dBu at 0 dBFS). The signal was
`ac2 gen sine --freq 1khz --out 5 --level -20dbfs`. The generator's level is RMS with
0 dBFS = a full-scale sine, the same convention as RME's spec.

| played | expected (RME spec) | DMM | result |
|---|---|---|---|
| −20.0 dBFS | 346.0 mV (−7.00 dBu) | 344.1 mV AC | −7.05 dBu: **0 dBFS = +12.95 dBu** on the output, −0.05 dB from spec, inside the DMM's accuracy |

The inputs at +4 were not metered directly. Out 5 → in 5 loops back at −0.2 dB, which puts
0 dBFS in at about +13.1 dBu.

The operator approved this one point. It needed the bound raised to `--max-level -20` for the
run; afterwards the bound went back to −50 and the session was reopened as before.

## Network test (2026-10-03)

ketunkolo → pupu over the LAN, CURVE: remote CLI, the app on ketunkolo with live JACK data, CLI
and app on one daemon in sync, unpaired and pinned-but-unauthorized clients refused, a killed
daemon shown as DAEMON NOT RESPONDING + STALE with traces kept and resynced after restart,
`ac2 discover` listing pupu, a remote generator (1 kHz −60 dBFS on out 2 → in 2 −57.7 dBFS; the
daemon connects only the chosen outputs, `out_N → system:playback_N`). rantu over the VPN works
too. A remote −50 dBFS pink measurement repeated the local one within 0.7 dB 100 Hz–16 kHz,
delay identical (3.32 ms).

## Genelec 1083 on axis: the 2–6 kHz dip (2026-10-03)

Mic ≈ 1 m, first at 102 cm height, then 94 cm re-centred on axis. Arrival 3.32–3.62 ms (moves
with small mic/speaker shifts). Floor bounce ≈ +3.5 ms at −23 dB; late reflection +17.9 ms
(−18 dB); broadband T20 ≈ 0.1 s.

- ac2's transfer function agreed with an independent numpy H1 within 0.5 dB 100 Hz–16 kHz, and
  with an independent Python JACK sweep + numpy deconvolution (no ac2 code) within 0.5 dB in
  every third octave 63 Hz–16 kHz.
- Response re 1 kHz: within ±3 dB 100 Hz–1.6 kHz; **broad dip −5…−9.5 dB from 2 to 6.3 kHz**
  (MM1 90° correction changes it by < 1 dB). Moving the mic 8 cm in height changed it by
  ≤ 1.3 dB per third octave while path-difference notches moved, so it is not a mic-geometry comb.
- **The dip is in the direct sound:** gated 3 ms after arrival (before the floor bounce) it keeps
  its shape — at 1/12 octave two notches, −9…−11 dB at 1.8–2.1 kHz and −8…−10 dB at 3–4 kHz,
  a peak at 2.5 kHz between, back to ≈ 0 dB by 7 kHz. Likely woofer–tweeter interference
  around the crossover (mic off the vertical axis where the stacked drivers sum in phase).
  Unchecked: heights through the marked reference axis, 15–30° horizontally, rear-panel
  switches.
- **Distortion:** at −50 dBFS no harmonic stands clear of the room-noise floor except H3 of
  510–680 Hz (≈ −55 dBr, 8–11 dB over its floor). At −30 dBFS (operator-approved, one run) the
  response is unchanged within ±0.6 dB 40 Hz–16 kHz (no compression); THD 0.3 % 30–150 Hz,
  0.4 % 150–400 Hz, **0.7 % 400–700 Hz (H3 peak −38 dB, 1.3 %)**, ≤ 0.1 % above 1.2 kHz;
  H2 ≤ −49 dB. H3 rose 15 dB for 20 dB more drive (a pure cubic would rise 40), so the −50 dBFS
  value was mostly level-independent noise and the −30 value is the woofer's odd-order
  nonlinearity. The intermittent fault in the `ac` profile was not seen.

## Electrical SPL calibration of input 1 (2026-10-04)

Keysight 34461A in ACV (100 mV range, slow filter) across XLR pins 2–3 of input 1 through a
breakout, MM1 34804 connected with phantom on, gain as for use (leads on one leg and ground read
half the signal plus common-mode noise). 1 kHz at −30 dBFS (operator-approved) on out 1 + out 2:
DMM 4.320 mV, ac2 −36.0 dBFS → 0 dBFS = 271.3 mV; with the data-sheet 15.0 mV/Pa →
**0 dBFS = 119.1 dB SPL** on input 1 (±1 dB, labelled "electrical in-line, data sheet"). The tone
was ≈ 83.2 dB SPL at the mic. Holds only at this preamp gain.

## Acoustic calibration and mic comparison (2026-10-28)

Operator's 1 kHz calibrator (94 / 104 / 114 dB steps) with a ½" fit for the Behringer; the MM1
is thinner and needs a careful seal. Both preamps 20 dB, phantom on.

- **in 2, Vilppu behringer #3** (`cal spl --channel 2`): 94 → −25.3 dBFS (0 dBFS = 119.3 dB SPL),
  104 → −15.4 (119.4), 114 → −5.4 (119.4); stored the 114 dB one, **0 dBFS = 119.4 dB SPL**.
  Linear within 0.1 dB over 20 dB; in 2 clips at ≈ 119 dB SPL at this gain.
- **in 1, MM1 34804, read only** (its electrical cal kept, 0 dBFS = 120.5): a loose fit read
  94.2 / 109.3 / 117.4 for 94 / 104 / 114 (the seal changed per insertion: a smaller cavity reads
  high); seated well, all three within ≈ 0.2 dB. The loaded-electrical calibration holds.
- **Side by side** at 50 cm from the Genelec, 107 cm high, 8 cm apart, MM1 at 90° (up), no mic
  curve in either SPL reading; pink at −50 dBFS on out 2, Leq 8 s, then the mics swapped:

  | weighting | Behringer − MM1 | swapped | mean (position cancelled) |
  |---|---|---|---|
  | A | +1.6 | +3.2 | +2.4 |
  | C | +1.2 | +2.2 | +1.7 |
  | Z (background removed) | +1.6 | +3.1 | +2.4 |

  The calibrator puts the two within 0.2 dB, so the ≈ 2 dB in the field is the mics'
  responses (the MM1 grazing at 90° loses top end, the Behringer has no curve), not
  sensitivity; a band comparison would show where. A 1 kHz sine read +4.3 dB: a single
  tone 8 cm apart sits on different room interference, so it says nothing about the mics.
  Background (A): MM1 42 dB, Behringer 44 dB.
- **Band comparison and a derived curve:** both positions recorded (`ac2 rec`, 10 s pink + 8 s
  background each, kept private on pupu as `bandcmp-*-a/b`), 1/3-octave levels with the
  background removed, the MM1's 90° curve applied, Behringer − MM1 averaged over the two
  positions (half their difference = the position's share):

  | bands | mean | ± position |
  |---|---|---|
  | 50–315 Hz | +1.0 … +1.3 | ≤ 0.65 (≤ 0.2 below 250 Hz) |
  | 400 Hz–5 kHz | −1.0 … +0.9 | 0.4 … 6.3: room interference, the averaging leaves ≈ ±1 dB |
  | 6.3 / 8 / 10 / 12.5 kHz | +3.5 / +6.0 / +8.2 / +3.9 | 3.9 / 2.7 / 0.15 / 0.6 |
  | 16 / 20 kHz | −0.7 / −6.2 | 0.45 / 4.0 |

  The Behringer's own response: about +1.3 dB below 300 Hz and a +8 dB peak at 10 kHz
  relative to 1 kHz. Imported as its curve **"vs MM1 90°"** (mic pointing up like the MM1; valid for that orientation only; 1/6 octave, smoothed over 1/3
  octave, 0 dB at 1 kHz; 50 Hz–20 kHz; derived in this room, not a lab curve), active on in 2.
  With it the pink broadband difference fell from +1.6 / +1.2 / +1.6 (A / C / Z) to
  +0.5 / +0.4 / +0.3 dB. A rigid two-mic holder would tighten 0.4–6 kHz.

## SPL log over 32 h (2026-10-04/05, `spl leq export`)

FOH SPL (in 1, electrical cal), 115 995 rows, exported over the network in 0.5 s (10 MB CSV),
checked by script against the CSV:
- One gap, 13.1 s, at a daemon redeploy; then 26 h continuous with no capture discontinuity.
- Every row a whole measured second, all finite, LAeq and LCeq never above LZeq, one sensitivity
  throughout, no stuck values.
- Row times step 1 s ± one JACK period (wall time read per period); the steps never accumulate.
- **The interface's sample clock runs +5.56 ppm against the system clock** (NTP), stable to
  ±0.3 ppm: 0.48 s per day. Harmless within one device; it is the size of drift
  `docs/design/multi-device.md` must tell apart from device-to-device drift.
- After 26 h: ac2d RSS 167 MB (105 MB JACK shared memory, 54 MB its own); data directory 9.1 MB.

## Wiring and FF400 reset recovery (2026-10-05)

Rewired 2026-10-08 (balanced, more Xone gain). Measured with a −50 dBFS 1 kHz sine on one
output at a time from an independent JACK client (the suite's `jackio`), all eight captures read;
crosstalk elsewhere below −118 dBFS except the Xone's own L/R (−68 dB):

| out | goes to | reads | gain |
|---|---|---|---|
| 1 | nothing since 2026-10-28 (was the Genelec) | — | |
| 2 | Genelec 1083 since 2026-10-28 (was in 2, loopback reference: −47.6 dBFS, +2.4 dB) | — | |
| 3, 4 | nothing | — | |
| 5 | in 7 (loopback reference since 2026-10-28; −60 dBFS sine → −59.8 dBTP ppm, −65.8 before 2026-11-15) | | |
| 6 | in 8 (second loopback; the same) | | |

The FF400's jacks: ins 1–4 on the front, 5–8 on the back. In silence ins 5/6 hold the Xone's
noise (−90 dBFS rms) and hum at −111 dBFS (50, 150 Hz). Findings below dated before 2026-10-08
used the old wiring (out 3 → Xone, unbalanced, −14.8 dB → in 5; outs 4–6 → ins 6–8 at −6 dB).

Rewired 2026-10-28: outs 5/6 loop straight to ins 7/8 (JACK's numbering was found with a
−60 dBFS tone per output). An early note said "out 7/8 → in 5/6" by the jack labels. That is
wrong for the outputs: on 2026-11-20 the operator's DMM found JACK playback 5 on the rear jack
labelled "out 5". The input labels are not checked yet.; ins 5/6
read their floor, no Xone signal. In 1 is the MM1, in 2 the Behringer "Vilppu behringer #3" (both
phantom, mic gain 20, written by `ff400-recover` after a reset); ins 3–6 are empty. Stream:
`stream open --backend jack --in 1-8 --outputs 6 --loopback-out 5 --loopback-in 7 --mic "1=MM1 34804" --mic "2=Vilppu behringer #3"`.

**FF400 line levels (measured 2026-11-15).** The driver's `line-input-level` labels are swapped:
item 0 "Low" is the real +4 dBu (0 dBFS = +13 dBu), item 1 "-10dBV" is +4.2 dBu, item 2 "+4dBu" is
Lo Gain (+19 dBu); the output items are labelled right. `ff400-recover` (sys repo) writes item 0
since then. Until that day the rear inputs ran at Lo Gain, so every rear-loop reading before it is
6 dB low. Rear loops (out 5 → in 7, out 6 → in 8) at the real +4/+4: −0.2 dB, flat −0.13…0 dB
20 Hz–20 kHz, THD 0.0002–0.002 % from −40 to −1 dBFS, rear-input floor −113 dBFS rms
(20 Hz–20 kHz) at every setting, so ≈ −100 dBu at +4 and ≈ −108 dBu at −10 dBV; the line out's idle
noise is ≈ −100.5 dBu. Captures and scripts: pupu `~/ac2-test/ff400-loop-20261115/`.

**An FF400 reset or unplug recovers by itself** (verified 2026-10-17: a quick and a ~22 s
unplug, audio back 22 s / 37 s after the cut). ac2's part (`docs/design/audio-recovery.md`):
within a second of the last block the app shows AUDIO STOPPED, ac2d closes its JACK client and
keeps reopening the same stream (backoff 1 s … 30 s, at once when the device probe sees it
back), so the stream, its measurements and the SPL log (with the outage as a gap) come back
without `stream open`; the generator comes back disarmed. The host's part lives in the sys
repo (`~/src/sys/pupu/`, installed on pupu):
1. The card's removal (`80-ac2-ff400.rules`) stops `jack-ac`. jackd never exits on SIGTERM
   with the device gone ("Cannot stop driver"): `TimeoutStopSec=3` kills it, which frees the
   old card (a jackd left holding it blocks `snd_card_free`, `hung task … fw_device_shutdown`).
2. The card's return (its udev "change" event, when `ID_BUS` is known) starts
   `ff400-recover`: it waits for `jack-ac` to be stopped and for the card (`ff400-card`, by id
   prefix: a fast replug can name it `Fireface400_1`), restarts `snd-fireface-ctl`, writes the
   mixer baseline with toggle writes (the device is back at driver defaults — phantom off,
   gains 0 — while ALSA readback still shows the old values; `~/src/ac/docs/rigs/pupu.md`
   "Restore with toggle writes"), then starts `jack-ac` (`ff400-jackd`, card by prefix).
3. Check after one: `amixer -c Fireface400 cget numid=81` → 20,0 and `numid=90` → on,off; mic
   room noise ≈ −67 dBFS RMS. Journal: `journalctl --user -u jack-ac -u ff400-recover`.
By hand, if the automation is off: `systemctl --user stop jack-ac`, `systemctl --user start
ff400-recover` (it does steps 2–3).
**A host boot** resets the FF400 the same way, and jack-ac opens it before anything writes the
baseline (2026-10-27: the mic was dead for 4 min after a reboot while the session looked
restored). `ff400-boot.service` (enabled, sys `pupu/systemd-user/`) runs after jack-ac is up:
it stops jack-ac and runs `ff400-recover`, so expect one JACK gap of a few seconds at boot.
ac2d is ordered after jack-ac only: `After=snd-fireface-ctl` made a cycle with that unit's
`After=default.target`, and systemd dropped ac2d at boot.

## Phase 1 hardware run (2026-10-05)

JACK at the gate's **48 kHz / 128 frames** (3 periods), session 8 in / 6 out, pink noise
−63 dBFS RMS on outs 2–6 (electrical loops; out 1 unconnected), four transfer measurements
against the in 2 loopback plus the SPL meter and a 65536-point spectrum, 65 min:

- **0 xruns**, **0 capture discontinuities**.
- CPU (one core of the i5-2415M): ac2d 28–36 %, jackd 6–9 %.
- ac2d anonymous memory 666 MB, growing ≈ 55 B/s (the per-second SPL log, bounded by its 48 h
  retention). The 666 MB against 54 MB with SPL + spectrum only is the four transfer ladders'
  state (backlog).
- Lines read their expected gain within 0.2 dB, flat 31 Hz–20 kHz, coherence ≥ 0.9987, delay 0;
  phase −7.7° at 31 Hz (input coupling corners). Xone path −17.4 dB at 1 kHz (expected −17.2),
  coherence 0.98 at 50 Hz (mains hum in the mixer path).
- The FF400 kept its settings over both JACK rate changes.

## REW cross-check, electrical (2026-10-07, REW 5.40 beta 135)

Current standings per quantity: `tools/crosscheck/comparison.md`; how to run:
`tools/crosscheck/README.md`.

REW runs on pupu itself (`~/REW`, headless on Xvfb `:5`, its API on localhost:4735, the GUI
driven with xdotool). REW talks only ALSA and jackd owns the FF400, so REW reaches the
interface through **PipeWire as a JACK client**: `pipewire`, `pipewire-alsa`, `wireplumber`
and `pipewire-jack-client` (module-jack-tunnel; *not* `pipewire-jack`, which replaces libjack).
`~/.config/pipewire/pipewire.conf.d/90-jack-tunnel.conf` fixes the graph at 96 kHz and makes a
duplex tunnel client `pw_rew` with `jack.connect = false`;
`~/.config/wireplumber/wireplumber.conf.d/90-rig-no-devices.conf` disables every device monitor,
so PipeWire never opens the FF400 or the onboard card. The tunnel is wired by hand after each
PipeWire start (a restart leaves it unconnected): `pw_rew:playback_FL → system:playback_2`,
`playback_FR → system:playback_3`, `system:capture_5 → pw_rew:capture_FL`,
`system:capture_2 → pw_rew:capture_FR` (as on the pre-2026-10-08 wiring;
`tools/crosscheck/rigs/pupu.toml` has the current ports). In REW: device "PCM: pipewire",
stereo only, input L, reference input R, Measure with "loopback as cal and timing reference",
reference output L. Dead ends: the alsa-plugins `jack` PCM (REW's Java sound refuses every
format on it) and `snd-aloop` (not built for the RT kernel). REW's API starts measurements only
with a Pro licence; device, generator and reading results work without. The PipeWire bridge
stays up across an ac2d restart.

Path: Xone → in 5, reference out 2 → in 2; ground truth in 5 ÷ in 2 by direct cross-spectrum
(numpy, 1/48 octave) of the same recording. ac2's sweep agreed with REW's offline import within
0.02 dB mean, with the truth within ±0.17 dB below 100 Hz and ±0.03 dB above 1 kHz, ±0.65°.

**Level convention.** At 1 kHz ac2 read −17.33 dB, REW live −44.87 "dBFS" for a −30 dBFS
sweep. ac2 reports measurement ÷ reference (the dual-channel convention: 0 dB means the
measurement point carries what the reference point carries), so the loopback's own +2.4 dB
gain is in the number: −14.9 − 2.4 = −17.3 dB. REW's "loopback as cal" uses the loopback only for
timing and shape and keeps the measurement channel's level re the digital stimulus:
−44.87 + 30 = −14.87 dB. Both are right for what they state; ac2's sweep reports the difference
as `reference_level` ("reference +2.3 dB" in `ac2 ir` / `sweep run`).

**Delay and group delay.** The path delay is 3.7 µs (REW and direct cross-spectrum); ac2 keeps
the sub-sample part in its phase, which agrees with REW's
(`docs/design/subsample-arrival-group-delay.md`). Phase against steady sines: ac2 within 0.03°
from 31.5 Hz, REW 0.66° off at 16 Hz. Group delay as a central difference of neighbouring
1/48-oct columns was off by up to 31 % at 20 Hz (a 0.03° phase ripple differentiated over
0.6 Hz); a slope fitted over ±1/12 oct is within 7 % from 16 Hz.

**Hand-script level convention.** Early steady-sine scripts (`~/rew-dl/jsine.py`, `jphase.py`)
scaled "−30 dBFS" as a peak of √2·10^(−30/20), i.e. −27 dBFS in the full-scale-sine convention
ac2 and REW use. `tools/crosscheck` uses the full-scale-sine convention throughout and asserts
it.

### Low-frequency harmonics on electrical paths: what was found

The suite drives electrical paths up to −10 dBFS (`electrical_max_dbfs`, backstop −6 in code;
the speaker stays at −50). Baselines in `tools/crosscheck/baselines/pupu/`. Each finding below
was an apparent LF H2 excess on the Xone path; the conclusions hold for any path:

- **Onset and DC-blocking reference.** The loopback (out 2 → in 2) has the interface's
  DC-blocking high-pass, 29 dB below the emitted sweep at 1 Hz, so the reference meets the
  deconvolution's regularisation (−60 dB re peak) near 2 Hz with a steep edge. That edge rings
  as a 0–6 Hz swell around the arrival, which the short harmonic windows' side lobes carry into
  the 40–60 Hz bands (+22 dB at 22 Hz on a 20 Hz sweep; a linear prediction of the path read the
  same, so not the Xone). Fixes: the emitted sweep starts two octaves below the asked start
  (`docs/design/sweep-distortion.md`), and the harmonic and noise windows read the response
  through a fourth-order **minimum-phase** Butterworth high-pass at 0.75 × the lowest analysed
  fundamental. A zero-phase high-pass rang before the arrival into H2's window
  (−L·ln 2 ≈ −0.49 s); minimum phase rings only after it (linear prediction −136 dBr); eighth
  order lifts the noise windows.
- **Truth net of the reference.** ac2 divides by the measured reference, so harmonics the
  reference carries (RME DA out 2 → AD in 2, H2/H3 ≈ −98/−104 dBr at LF) come off the
  measurement's. ac2's sweeps are judged against D_m − T(k·f)·D_r with the sine stage fitting both
  inputs' harmonic phasors jointly with the fundamental (one at a time leaks ~45 dB); REW, which
  deconvolves each input by its own stimulus, against the meas input alone.
- **Mains bands.** pupu shows a line at every 50 Hz multiple to 2 kHz; a harmonic whose ±17 Hz
  band holds one cannot be judged. The Xone tones (15, 26.25, 35, 40.5, 56.2, 60.5, 93.9, 1040,
  10000 Hz) each keep at least two of H2..H5 clear (`tests/test_rig_tones.py`).
- **The Xone's own H2 rise after a fade-in.** A sweep starting at 20 Hz crosses 20–26 Hz within
  0.2 s of full level; the Xone's H2 there reads 3–4 dB high for the first ≈ 100 ms (steady
  22 Hz after a glide: −94.3 dBr at 50 ms, −98…−99.5 from 200 ms; the loopback stays flat). Real,
  in the capture. The suite reports a sweep that reaches 22 Hz less than `lf_onset_settle_s`
  (0.3 s) after full level as INFO.
- **Hum bursts on in 5/6.** 35–95 Hz bursts of −84…−92 dBFS, 0.5–0.75 s every ≈ 2.2 s, over a
  quiet −118, identical on ins 5 and 6 (correlation 0.9995, L − R −120.7 dBFS); the loopback and
  ins 7–8 clean at −128. A burst while the sweep passes f lands in f's harmonic windows; its
  level in dBFS does not follow the drive, so it is added, not generated. ac2 now reads each
  harmonic's floor in the IR gaps beside its window (the noise of the same moment) and takes it
  where it is 3 dB over the post-roll's: such cells are bounds, on ac2 and REW alike. Passive
  captures: the bursts need the FF400 ↔ Xone cable loop (gone with out 5 unplugged, back on any
  FF400 output, not the Xone channel strip, not CPU load). The FF400 (AC transformer supply) and
  pupu (Mac mini, Class II) have no PE; the only ground ties are the FireWire and audio cable
  shields. Most likely switched loads next door coupling into that shield loop; source not
  located.

### Room tone near 240 Hz (2026-10-11, passive capture on in 1)

A narrow tone drifting between 238.5 and 240.75 Hz sits about 16 dB above the neighbouring room
floor on the MM1. It stays with the 1086s off and the 1083 is passively cooled, so it is the
building's plant. It comes and goes within minutes, so a noise gate fed only by the suite's
silent recording can judge that column as signal; the suite's noise gate also reads each take's
own quiet parts before and after its sweep and keeps the larger noise per column.

### Digital DUT findings (2026-10-09, −10 dBFS)

- **Floor +3 dB** in the suite's model: ac2 divides by a noisy reference too (H = M/R adds
  −H·Nr/S; with |H| ≈ 1 and equal noise on both inputs the floor rises 3 dB).
  `dsp.deconvolve_noise` takes both inputs.
- **Fade-out edge:** an order is reported only where its whole band lies below the sweep's
  fade-out (on a 40 kHz sweep H5's top column 7772 Hz straddled it and read high).
- **LF harmonics fine** keeps the shared noise windows where standard has them: later lags put
  a DUT's aliased products at lower frequencies (fa = fs·x/(k+x), x = e^(−τ/L)) and hid H5.
  Fine reads 12 and 15 Hz +0.3…+0.7 dB above the steady sine behind the DUT's 20 Hz high-pass:
  band averaging over a steep slope at its lowest columns; a longer sweep reduces it.

### Genelec at −30 dBFS (2026-10-09/10, operator-approved)

The suite lifts its −50 speaker ceiling only with `--allow-speaker-level` (−30 at most) and
ac2d's bound only for the speaker stage; `gen ceiling` read bound −50 after every run.

- Magnitude (1/48 oct) against numpy on REW's recording: ac2 sweep within 0.05 dB, REW (its mic
  curve taken back out) likewise; ac2 − REW phase −0.4…+0.2°.
- Live TF (8 blocks, delay inserted): mean within 0.07 dB; its per-column spread (±0.4 dB) is
  the estimate's variance, σ = √((1 − γ²)/(2γ²n)) ≥ 0.2 dB at γ² = 0.99, not a bias.
- Harmonics where both are above floor agree within 0.3 dB (H3 at 500 Hz / 1 kHz, H2 at
  5 kHz); H3 = 1504.5 Hz sits on the 1500 Hz mains line, so that cell is INCONCLUSIVE.
- A level row comparing REW's single 0.37 Hz bin to ac2's 14 Hz-wide 1/48-oct column read the
  room's fine structure (−0.136 dB); REW's bins power-averaged into ac2's columns give +0.005 dB
  median over 500 Hz–2 kHz.
- Ambient with an averaged RTA (`--average fifo:N` over the Leq window): LZ / LA / LC within
  0.005 dB of numpy, LAeq ac2 vs REW −0.009 dB; worst third octave +1.69 dB at 79 Hz (filter
  skirts against ideal band edges in a falling LF ambient).

### Genelec cold start, harmonics over the first hour (2026-10-17)

The operator powered the Genelec on from cold at about 03:55Z; the mic had moved (about 54 cm)
and a second Genelec now stands beside the 1083, so the room response differs from the
2026-10-14 baselines (1 kHz fundamental at the mic 6 dB lower). The loss is a reflection: in IRs
from REW's recordings (meas ÷ loopback), the 1 kHz third octave gated 1.5 ms after the direct
sound differs by only −0.44 dB between the two runs, but by −4.4 dB with a 3 ms gate and
−3.8 dB ungated. The ETC has an arrival at +2.69 ms (≈ 92 cm extra path, −21 dB; +2.80 ms at
−23 dB before), whose comb notches fall at 186, 558, 929 and 1301 Hz. Steady-sine harmonics at
−30 dBFS, dBr re the fundamental at the mic (runs `20261017T041201Z`, `T042549Z`, `T044015Z`):

| on for | H2 @ 501.5 Hz | H3 @ 501.5 Hz | H2 @ 201.3 Hz | H3 @ 1001.5 Hz |
|---|---|---|---|---|
| ~20 min | −71.4 | −42.0 | −68.1 | −51.1 |
| ~35 min | −70.4 | −42.1 | −68.7 | −50.9 |
| ~50 min | −70.6 | −42.1 | −71.7 | −50.9 |
| days (2026-10-14) | −67.6 | −43.2 | −72.3 | −56.2 |

No drift within the first hour (all within ±1 dB, H2 @ 200 Hz ±2 dB). The operator reports
the audible distortion has come only after days on, so the 2026-10-17 numbers are a day-0
reference for a long-term trend, not a test of the drift itself.

The ac2 sweep's H2 @ 500 Hz read −66.4 dBr (`dist` variant) between the sines that read
−70.4 and −70.6: a 4 dB excess that the sines rule out as warming. The 2026-10-14 run had
+2.2 dB on the same cell; REW's import is floor-bound there (< −64.6 dBr), so it cannot
confirm or refute it. Open.

Xone −10 dBFS: three LF FAILs in `T042549Z` (REW H2 at 35 / 40.5 Hz, ac2 3 Hz-sweep H3 at
40.5 Hz, all at −92…−100 dBr against a sine near its own floor) did not repeat in
`T044349Z` (FAIL 0, WARN 0): one-take noise of the hum-burst kind described above.
