# ac2 user guide

ac2 is a live dual-channel FFT analyzer for tuning sound systems: transfer functions with
coherence, a delay finder, sweep measurements with harmonic distortion, spectrum and RTA, a
calibrated SPL meter with rolling Leq windows, stored traces, sessions and autosave. This
guide explains the concepts and the everyday workflow. Installing: [install.md](install.md).
Scripting: [protocol.md](protocol.md), the normative description of what the daemon speaks.

| I want to… | Go to |
|---|---|
| connect the audio interface and open a stream | [Audio I/O](#audio--io) |
| wire the loopback so transfer functions work | [Reference wiring and loopback](#reference-wiring-and-loopback) |
| play pink noise safely, and stop it | [Stimulus](#stimulus) |
| see magnitude, phase and coherence of a speaker | [Transfer measurement](#transfer-measurement) |
| time-align a speaker | [Delay finder](#delay-finder) |
| align two systems in their overlap (sub and main, a delay tower) | [Alignment](#alignment-delay-and-polarity-of-two-systems) |
| keep a curve to compare against | [Traces and slots](#traces-and-slots) |
| measure response and harmonic distortion with a sweep | [Sweep measurement](#sweep-measurement-response-and-harmonic-distortion) |
| read dB SPL and Leq | [Calibration and SPL](#calibration-and-spl), [SPL meter](#spl-meter), [Leq windows and limits](#leq-windows-and-limits) |
| save the work, or get it back after a crash | [Sessions](#sessions), [Autosave](#autosave) |
| record the inputs and measure them again later | [Recording and replay](#recording-and-replay) |
| look up a key | [Keyboard map](#keyboard-map) |
| script it | [Command line](#command-line), [protocol.md](protocol.md) |

## How the pieces fit

```
audio interface ── ac2d (daemon) ──┬── ac2-ui  (the app: plots, keys)
                                   ├── ac2     (CLI: setup, scripting, --json)
                                   └── your own client (ZeroMQ + msgpack, docs/protocol.md)
```

The **daemon** owns the audio interface and does all measuring. The app and the CLI are
clients; several can be connected at once (a laptop at FOH, another at a delay tower) and
see the same measurements. Locally the daemon is reachable only by your user: its sockets
lie in a folder only you may enter (your runtime directory on Linux and macOS,
`%LOCALAPPDATA%\ac2\run` on Windows). Across the network it requires pairing ([install.md](install.md#remote-use-foh--stage)).

**The app starts the daemon.** Whenever it starts, `ac2-ui` starts this computer's `ac2d`,
whatever rig it shows first: always the `ac2d` installed beside the app, never another one on
`PATH`. Started with no arguments it also connects to it. One `ac2d` runs per user; a second
one (started by the app, `ac2 daemon start` or the user service) finds the first and exits
quietly, and the app connects to the one running. Whether that daemon listens only on this
computer or on the network too is the daemon's own setting (this computer only unless
changed); the app passes nothing. The app stops the `ac2d` it started when it quits; one
started otherwise keeps running (both are [Settings › Connection](#connection) rows).
`ac2-ui --remote <host>` and `--ctrl` / `--data` connect to that daemon, and this computer's
`ac2d` is started beside it without being added to the rigs. When they name this computer
itself (a loopback address such as `127.0.0.1`, the unspecified `0.0.0.0` / `::`, an `ipc://`
endpoint) nothing is started: that daemon is its service's to run, with its own arguments.
Host names and this computer's own network address are not looked up: the `ac2d` started
then finds the running one and exits before opening any audio. An installation with no `ac2d`
beside the app starts none and says so only in its log. `--backend NAME` starts
`ac2d --backend NAME` (and refuses a running `ac2d` on another backend), `--backend fake` the
simulated rig (which starts no other `ac2d`: it is for trying things out). `--connect` opens
the connect dialog first; this computer's `ac2d` is still started, as at every start of the
app. When the daemon cannot start, the
connect dialog opens saying why and where its log is; one that stops while the app runs
says so with its exit code and log, and the app keeps trying to reconnect rather than start
another.

A **stream** is the open audio I/O: one device, a sample rate, a buffer size and the
inputs to capture. **Measurements** run on it: transfer functions (`tf`), spectrum, RTA,
SPL meters and sweeps. In the app, every setting lives in **Settings** (**Ctrl+P**, the ⚙ in
the top bar); **Shift+O** opens its Audio I/O page; **Ctrl+M** (*New measurement…*, also
the last row of every pane's list) lists every kind — transfer, spectrum, RTA, SPL meter,
sweep, dynamics, math trace, alignment, spatial average — with what each measures, and opens the chosen
kind's settings (created, started and selected on **Enter**, on a screen of its own); a row it
cannot make now says why. *Spatial average* opens the math dialog filled in for
[the average](#the-average-spatial-average) of every transfer measurement. Its last row, *Programme meter*, makes no measurement: **Enter** opens its form
(the pair or inputs to meter, and the rig's programme-meter settings), whose **Enter** opens a
[Programme pane](#programme-pane) beside the focused one. The list opens on its top row
that can be made now, whatever pane is focused. The palette (**Ctrl+K**) also has
*New transfer…*, *New spectrum…*, *New RTA…*, *New SPL meter…* directly, and
*Close audio I/O*; **Delete** (or **Backspace**) deletes the
selected measurement after asking. Until there is a session or a measurement, the transfer
pane says which comes next. The CLI does the same with the same defaults:

```sh
ac2 stream open --backend jack --in 1-4                     # Linux: the JACK server
ac2 stream open --backend coreaudio --device "<name>" --in 1-4 --rate 48khz   # macOS
ac2 stream open --backend asio --device "<driver>" --in 1-4              # Windows
ac2 stream open --backend coreaudio --device "<mic>" --out-device "<speakers>" --in 1   # two devices
ac2 meas new tf --ref 1 --meas 2 --name main-l
ac2 meas new tf --ref 1 --meas 3 --name sub
ac2 meas new rta --input 2 --name rta
ac2 meas start main-l
```

### Many rigs in one window

One app can hold several rigs at once (a FOH rig and a delay-tower rig, each its own
daemon). The top bar starts with the rig shown, by name, with the dot of its link:
**pupu ▾**. Click it, or pick *Rigs…* in the palette (**Ctrl+K**), for the drop-down:

- every rig held, the one shown first in its place; a rig whose daemon stopped answering is
  greyed and reads *unreachable · retrying* (the app keeps reconnecting on its own). A
  paired rig reached over the network that comes back at another address (a reboot on a
  new DHCP lease) is followed there: while its link is down the app browses for its mDNS
  advert, and an advert with the key pinned for it that no longer lists the address held
  moves the rig to the first IPv4 address it does list, and the new address is remembered.
  Only the key names the rig: an advert cannot change which key the app accepts, so a
  false one only points the link at an address that never answers as that rig, and a
  connected rig is never moved. With discovery off (`--no-discovery`), or across networks
  mDNS does not cross, nothing is followed. One whose daemon refuses this app's key reads
  *has not authorized this app*: Settings ›
  Connection names this app's key fingerprint and the `ac2 auth add` command to
  run on that host (it applies at once). A connected rig whose system time is not corrected
  reads *pupu · system time not corrected*, its hover the reason (*pupu's system time
  unsynchronised*, *pupu's system time stated ±1.6 s > 1.5 s*); one whose OS states
  nothing says *pupu's system time not stated by its OS* in its hover alone. A rig whose
  daemon is not answering is not read. This is the only place that lists every rig the
  app holds: choosing one changes the rig shown, and with it the whole measurement list;
- *Connect a rig…* (also in the palette) opens the connect dialog: *This computer* (its
  `ac2d`, started when none is running), *Simulated rig (no audio)*, a rig it finds or one
  you paired, or an address typed in (`host` or `host:port`). The rig joins the ones held
  and is shown; the others stay connected and keep measuring. The rig on this computer reads
  its host name (**ketunkolo**), the simulated rig *Simulated rig* (one per app, never
  remembered), a rig on another host the name its daemon gives (`pupu`);
- *Close pupu* lets go of the rig shown (never the last one): its stimulus is stopped and
  its hold released first.

↑/↓ and **Enter** pick a row, **Esc** closes the drop-down. It is not there in full screen
or the stage view, and it is greyed while a window is open: a window belongs to the rig it
was opened on.

Each rig has its own screen: switching puts that rig's panes on screen, laid out, focused
and showing what they showed when you last had it up, and the screen you leave comes back
the same when you switch back. Undo (**Ctrl+Z**) takes back steps of the screen that is up;
the switch itself is not a step. A rig you show for the first time starts on its selected
(else first) measurement, as a click on that row brings it; with no measurement, on one
empty pane. The screens are kept while the app runs: after a restart, the rig shown has
the screen it had and the others start as for the first time. A pane showing a measurement
of a rig **paired** with the one shown (a row dragged in, below) belongs to the screen it is
on and comes and goes with it, its title starting with that rig's name
(`pupu · Transfer 1`); while that rig's system time is not corrected the title strip ends
*· system time not corrected* (the stage view's caption does not). Its windows (settings,
edits) open only on its own rig: switch to it first. Should the pairing be removed while such a pane is on a screen (or a screen from
before a restart holds a pane of a rig the one shown is not paired with), the pane keeps
what it holds and draws nothing: it reads *pupu is not paired with ketunkolo — the rig
drop-down shows pupu*, and its keys do nothing; pair the two again and it draws. A pane of a
rig that is down reads *pupu unreachable · retrying* (or *pupu has not authorized this app ·
Settings › Connection says what to add*); one of a closed rig reads *pupu not
connected* and stays until you close or reuse it.

**The list shows what the rig shown is connected to.** The measurement list is rooted at
the rig shown (one rig too), then at each rig that rig's daemon is **paired** with, each
rig's rows under its heading; the heading's arrow folds that rig's rows away
([The measurement tree](#the-measurement-tree)). A rig the app holds that the rig shown is
not paired with is not in the list: it is in the drop-down, and has nothing to do with the
rig shown. Two rigs are paired when one takes an input of the other
([Inputs from another rig](#inputs-from-another-rig)); either one shown lists the other.

A heading says the rig's name, and under it, smaller and greyer, its stream's sample rate
and its clock tag, `48 kHz FREE` (*no stream* or *no audio I/O* when it has none, as the
top bar says). Two rigs at different rates read so on their two headings; a remote input
needs both at one rate, and the heading's tooltip says *cm4 runs 48 kHz, this rig 96 kHz*.
After the rate and tag a paired rig's second line says what else the rig shown reports of
the pairing, in the words of [the Connection page](#paired-rigs): *paired · streaming*, *connecting*,
*unreachable*, *no replies, audio arrives* (its `ac2d` does not answer but its audio still
comes), *cm4 has not admitted this rig*, a clock warning in capitals; plain
*paired* (nothing taken from it right now) is not repeated there, a rig listed is paired.
The tooltip says *Paired rig* (or what is wanting, *Paired rig: unreachable*) and the clock
tag's evidence; a click on the heading folds or unfolds the rig's rows. A paired rig this
app is not connected to is its heading alone, *paired · this app is not connected to it*:
the app connects to no rig by itself, so *Connect a rig…* adds it and its measurements
appear.

**Another rig's measurement in a pane.** Drag a row of a paired rig onto a pane and the
pane shows it, by that rig's own
numbering (two rigs both have a measurement 3; the pane shows the one dragged), its title
naming the rig; the rig shown stays as it is. Clicking a row of another rig (or reaching it
with Enter or Tab) switches to that rig first, as the drop-down does, then acts as a click
there: that measurement's screen comes up alone, its own panes or, with none, the panes a
new measurement of its kind starts on, and nothing of the rig shown before stays beside it
(to compare rigs, drag a row onto a pane); with a window open the switch is refused, and Tab
skips the other rigs' rows. Tab steps only through the rigs listed. A click
on a rig's heading switches to it. A row of another rig dropped on a row of this one (a math
trace) is refused: *not combined: the two rows are of different rigs; math uses one rig's (pupu)*.

A row whose measurement is on screen already changes no pane, another rig's neither. A
row that brings a screen brings that measurement's panes alone: a pane showing only another
rig goes with the panes it stood beside, and is put back by dragging the row again. A
measurement's saved layout keeps only its own rig's panes (a pane of its own that also
draws another rig's curve is kept whole), so a session saved on one rig opens the same on
any rig.

The rigs held are remembered and connected again at the next start (this computer's rig,
when one is held, is the one shown), and so is each pane
set on another rig: it is kept by the rig's id, not its address, so the rig reached on
another address (a new IP, network mode turned on) takes its panes back. Until it is
connected the pane reads *pupu not connected*. A closed rig connected again shows its panes'
measurements again, found by name. Settings › Connection names the rig shown.

### Inputs from another rig

A stream can take an input another rig captures (pupu's mic, on the FOH rig's stream)
when both rigs run `ac2d` in network mode and the app holds both. On Settings › Audio I/O,
*Add an input from another rig…* (**Enter** on that row, or *Input from another rig…* in the
palette) lists every rig the app holds with the inputs its stream captures, in that rig's
own row text (`pupu · in 2 · mic MM1 34804`). **↑/↓** and **Enter** take one; **Esc**
closes the list, which opens below the inputs. Taking one:

1. asks the other rig to admit this rig (it shows on its Connection page under *Rigs
   admitted to this rig*, named `rig-` and this rig's name);
2. pairs this rig with the other one;
3. reopens this rig's stream with the input added, everything else as it was.

A rig that cannot give its inputs says why instead: *serves only this computer* (its
`ac2d` is local), *has no stream*, *is replaying a recording*, or *already authorizes an
app named …*.

The input is listed under *Inputs from other rigs*, under its rig's name, with that rig's
row text, a live meter and the link in words: *streaming, by capture time*, *no
audio from pupu (unreachable since 21:04:10)*, *pupu has not admitted this rig*,
*connecting to pupu…*. Its name is the mic's and the rig's (`MM1 34804 · pupu in 2`), in
the channel pickers too. Spectrum, RTA and SPL run on it like on a local input; its role,
kind, mic and calibration are set on its own rig, and changing them here is refused with
*set on pupu*. **Delete** twice on its row removes it (the rigs stay paired).

**A shared clock, stated.** When you know two rigs' interfaces run on one sample clock
(one word clock feeds both), say so on the rig that takes the inputs: `ac2 auth
peer-shared-clock ketunkolo on` (`off` takes it back), or *shares a clock with
this rig: yes* under it in Settings › Connection › *Paired rigs*. The pair then reads *shared clock
(stated)*: nothing waits on its timing or stops for it, and its
inputs are placed by sample count. Only another sample rate, no audio or no link still show. When its audio is placed anew (its stream was opened
again), the delay may lie elsewhere: *remote audio placed anew · delay may have moved*, with
tracking on the finder finds it by itself. It is your word, kept with the pairing; if the clock is
not in fact shared, the measurement drifts and nothing warns you: the rig's details on that page say the
difference the daemon measures (*measured: it runs +5.57 ppm against this rig over 60 s*), once it
has 40 s of timing and both system clocks are corrected.

A transfer function with one channel on another rig (a remote reference or a remote
measurement) averages only while the two rigs' clocks *agree* (or share a clock as stated). While they are measured it
waits (*Measuring clocks…: averaging waits*); when they are *not locked* or the daemon
*can't tell* (also when no audio comes over a link that is down: nothing it said before counts; a control
connection gone quiet stops nothing while the audio arrives, for a minute, or as long as it
lasts where a shared clock is stated),
averaging stops and the result from before the failure stands, marked *STALE* with its age,
magnitude as it was, phase faint under *clocks not locked* / *clocks: can't tell* (nothing is shown if
no result was kept from before it), with why and what to do: *TF 3 stopped: clocks +5.6
ppm apart · lock both to one reference* (the two rigs' interfaces run on different clocks;
locking both to one reference, word clock or the like, is the fix). One rig's interface
drifting against its own host reads *TF 3 stopped: ketunkolo's interface runs +5.6 ppm off ·
lock it to its host's reference*. When
the clocks agree again the averages restart; with delay tracking on, the finder tracks the
delay again from the held one and says it for a minute (*clocks not locked for 3 min
10 s · delay tracked: 13.41 ms (was 12.38 ms)*), or asks for a pick if two arrivals
fit (*delay ambiguous: X picks*); with tracking off it says *delay may have moved: X*
(X is the finder's key as bound; `ac2 status` names `ac2 delay find`).
A result held from before stays faint while the clocks are measured again after a re-anchor
(*Measuring clocks…: averaging waits · result from before*). Its delay includes
the offset between the two rigs' clocks, which is not measured. It averages only on remote
audio placed by capture time: an input placed on arrival (a system time not yet corrected,
no clock map yet) moves to capture time by itself once it can, and the clocks are measured
again from there. A slip in the remote audio
moves the delay by exactly the slip (said a minute); a gap restarts the averages but keeps
the delay. *ketunkolo's audio had 5 gaps in the last minute (48.0 ms missing) ·
averages restarted* says how many there were, so a result read after them is known to rest
on less audio. *delay drifting 0.09 ms/min* means the delay moved more than 0.05 ms a minute
over two minutes: a path or the clocks are moving. With delay tracking off the finder looks for
it too and only says it, the delay you set stays (not for a pair stated to share a clock). *link offset too small* means the
remote audio keeps arriving after the link offset (lost packets do not count): raise it on Settings › Connection
(*Wait for remote inputs*, below) or with `ac2 stream link-offset 30ms` (`default` for
the least that works, at most 500 ms; the remote inputs anchor again and every average on
them restarts). Two channels on two different remote rigs are refused. `ac2 status` prints
each cross-rig transfer function under *MEASUREMENTS*: whether it averages, from which rig,
then these lines and its delay (`-v` adds the advice and the delay's basis in full).

In the app the relation is said next to every cross-rig result, always in words (a problem
is never only a colour):

- **The rig's heading in the measurement list:** its second line carries the rig's clock
  tag after its rate (`96 kHz AGREE`), and the heading's tooltip says what the tag rests on.
  `AGREE`: its sample clock reads within 2 ppm of the other rigs' named in the tooltip,
  either measured between the rigs (*clocks agree with ketunkolo within 2 ppm (+0.3 ppm
  over 60 s)*) or *by system clocks* (*rates agree with pupu within 2 ppm by system clocks*):
  each rig's rate against its own system clock, where two free clocks can meet that by
  chance, so it is weaker evidence than a measurement between the rigs; with more than
  one such group the tags carry a letter (`AGREE A`, `AGREE B`). `FREE`: shown to differ
  from every other rig listed. `TRACKED +7.3 ppm`: the rig shown's daemon resamples this
  rig's audio onto its own clock (see *Tracked clocks* below), the servo's rate after it;
  the tooltip says onto whose clock. `TIMING`: a daemon is still measuring the clocks and a
  verdict is on its way. `UNKNOWN`: *can't tell*, and what is missing. No tag says
  the rigs are locked: agreement within 2 ppm does not prove one clock. After the tag the
  line says the pairing (*paired · streaming*) and leaves the clocks to the tag, except for
  a warning, said first and in capitals: *96 kHz FREE · CLOCKS NOT LOCKED +5.6 ppm · paired ·
  streaming*, *CLOCKS: CAN'T TELL (no audio) · paired ·
  streaming*, *LINK OFFSET TOO SMALL · paired · streaming*. A rig this app reads whose
  system time is not corrected says so in capitals after its rate and tag, on every line
  but the narrowest: *48 kHz UNKNOWN · SYSTEM TIME NOT CORRECTED · paired*, and its tooltip
  gives the reason (*pupu's system time unsynchronised*, *pupu's system time stated ±1.6 s
  > 1.5 s*); one whose OS states nothing says
  so in the tooltip alone (*pupu's system time not stated by its OS*).
  A paired rig needs no remote input for its tag: paired daemons time-stamp the levels
  they always send each other, and the rig shown's daemon judges the clocks from those
  (`ac2 status`, *RIGS*). About a minute after both streams are open the tag reads
  `AGREE`, or `UNKNOWN` when it can't tell; a not-locked verdict from levels needs ten
  minutes beyond 2 ppm, and until then the tag reads `TIMING` and its tooltip says
  *measuring clocks…* with the figure, how
  many minutes have been beyond 2 ppm with the two ways the count ends (a verdict at ten,
  agreement after two minutes running below 1.8 ppm) and how long the marks have come, or why it
  can't tell (*no timing in ketunkolo's levels*, *figure not steady*, *ketunkolo's
  clock wanders*, *ketunkolo's timing keeps breaking off*, *no replies from ketunkolo*). A tooltip resting on the levels ends
  *from the rigs' level frames*: no audio is streamed for that verdict. Where a remote input from the rig is in use, its stream's verdict is
  the tag, as it is what a cross-rig measurement rests on; if the levels would tag the rig
  otherwise, the tooltip adds their line. A paired rig this app does not read takes its
  rate from its levels too (*48 kHz TIMING · paired · not connected*, *no stream* when its
  stream is closed); while the link between the daemons is down the line says whose link
  and how (*link from pupu: unreachable · not connected*) and the tooltip the sentence. What
  a rig's daemon reports of its levels shows only while this app is connected to that rig;
  the marks' age shows once the app knows that daemon's clock. A
  daemon that lists no levels relation leaves such a rig untagged, its line saying the
  relation in words (*paired · streaming · clocks agree*, *paired · streaming · measuring
  clocks…*). With no audio from it the line reads *no audio*; when the rates differ the two
  headings' rates say it, and the tooltip *ketunkolo runs 48 kHz, this rig 96 kHz* (a
  remote input needs both rigs at one rate). Settings › Connection says
  the clocks from levels under the rig in *Paired rigs*, in the same words.
- **The pane:** its title names the remote side (*Transfer · TF 3 · meas from ketunkolo*,
  *· ref from ketunkolo*), its caption starts *clocks agree · ketunkolo*
  while it averages and the clocks agree, *TRACKED +7.3 ppm · cm4* while it averages on a
  tracked rig. Stopped, its banner strip says *Clocks not locked: averaging stopped*
  (with **T** too: banners are not plot chrome; only the stage view at traces only, the
  naked view, leaves out every banner), the banner's detail why and what to do
  (*Main L stopped: clocks +5.6 ppm apart · lock both to one reference · result from before,
  phase faint*, or *· no result from before*), and the held curve's phase is faint; the
  relock, slip, gaps, drift and *link offset too small* lines show there as well. The legend's
  delay and the IR's time zero say *includes the clock offset between pupu and ketunkolo
  (not measured)* instead of a distance. Remote audio placed on arrival (a pair stated to
  share one clock, without corrected system clocks) says *off by the network transit from
  ketunkolo (not measured)*: its delay is longer by the time the network took where the
  measurement is remote, shorter by it where the reference is. The link offset is in
  neither, since this rig's own audio is held back as long, and `ac2 status` says so beside
  it (*not the link offset*).
- **A sweep, dynamics or level-steps run** on another rig's input starts only while its
  clocks allow it. If they stop holding before its result is stored, the result is kept (of a run
  that ended early, what it finished) and the app and the CLI say so: *Run 3: the clocks with ketunkolo did not hold through it · its
  phase and delay may be off*. The stored trace keeps it, in a session or an export too: its
  list row, and the legend, caption or title of every view that shows it or a math or EQ curve
  made of it, says *clocks with ketunkolo did not hold*. Traces stored before this was kept do
  not say it.
- **Measurement list:** the row's cue (*clocks*, *measuring clocks…*, *delay may have
  moved*, *audio had 5 gaps*, *delay drifting 0.30 ms/min*, *link offset too small*), so it shows with the pane
  closed. The top bar does not say it.
- An ambiguous relock is answered as any ambiguous delay: **X** finds and opens the
  candidates to pick from.

**Tracked clocks.** A remote rig whose interface runs free (a USB measurement mic with no
clock input) need not stop the transfer function. Once the clocks read apart, the taking
rig's daemon starts a clock servo on the capture stamps both rigs already send, and about
25 s later resamples that rig's audio onto its own clock: the rig's heading reads *TRACKED
+7.3 ppm* (the servo's rate, that rig against this one), not a warning, and the transfer
function averages. Nothing is set and nothing extra is played; a pair whose clocks agree is
never resampled. Until the servo has the rate the heading reads *measuring clocks…*, never
*CLOCKS NOT LOCKED* first; a rate step re-acquires the same way (*measuring clocks…* for
about 25 s). TRACKED does not claim the clocks are locked: the delay still includes the
unmeasured offset between the rigs, the phase above a few kHz may wander over minutes (the
Connection page gives the figure: *phase over minutes about 30 µs rms (108° at 10 kHz)*),
and a rate under about 0.5 ppm or beyond ±1000 ppm is not tracked (the held relation
shows, the Connection page adds *clock servo: cm4 +0.1 ppm against this rig, not
tracked*). Without stamps the servo holds its rate for a minute (*TRACKED +7.3 ppm: no
capture stamps for 12 s, holding the rate*), then the transfer function stops with *CLOCKS:
CAN'T TELL (cm4's capture stamps stopped)*; a servo that cannot place the samples within a
minute reads *cm4's clock not acquired in 60 s*. When a system clock steps further than
the audio held, the rig's inputs re-anchor on their own: on arrival while the system
clocks disagree (*CLOCKS: CAN'T TELL (the system clocks disagree by 1.25 s)*), then, once
they agree again, *the system clocks agree again: inputs wait to re-anchor* for about 90 s
before they go back to capture time; a clock that keeps stepping waits longer each time, to
an hour. A clock still slewing in when they go back makes the marked slip as tracking takes
over larger: by what the slew moves while the servo acquires, about half a minute (some
3 ms at 100 ppm, 15 ms at 500 ppm). The slew's end then reads as a change of rate, the
inputs taken by count for about a minute and a half before tracking resumes. All inputs of
one rig always go together: they are never split between capture time and arrival.

Settings › Connection › *Paired rigs* (*Paired rigs* in the palette, or a click on where the
daemon runs in the top bar) has a line under each rig: its clocks (left out while they are
stated to be shared, which the row above says), then whether a measurement across it and this
rig runs now:

| line ends | when |
|---|---|
| *measure across: yes* | a transfer function across the two rigs averages now on at least one input taken from the rig: the rig is *TRACKED* (*TRACKED +7.5 ppm, its clock followed*; a servo not simply tracking is said beside, *TRACKED +7.5 ppm, its clock followed · no capture stamps for 12 s*), or its clocks agree and an input is placed by capture time. It is about the two rigs: a measurement taking both channels from the same remote rig is not across them, and says its own state on its pane |
| *measure across: wait · …* | the daemon gets there by itself, and what it waits for: *its clock being measured*, what the clock servo does (*clock servo: acquiring its clock*, *clock servo: not tracked yet*, *clock servo: stamps set aside*, …), clocks that agree with inputs still placed on arrival (*no clock map yet*, *the system clocks agree again: inputs wait to re-anchor*) |
| *measure across: no · …* | not while this holds: *not followed* (the clocks not locked), *it runs 48 kHz, this rig 96 kHz*, *no audio from it*, clocks that agree with inputs placed on arrival for good (*its audio carries no capture times*, *a system time not corrected*) |
| *measure across: can't tell · …* | the daemon cannot tell the clocks, and what it lacks: *no replies from ketunkolo*, *its capture stamps jumped; set aside*, … |

The answer is about the rig, not about one measurement: a measurement stopped, or with its
audio late, says so on its own pane. A rig the session takes no audio from is never
measured across (*no · no audio from it*); its line still says what its always-on
levels make of the clocks, with how long a verdict can take where the daemon bounds it:
*measuring clocks… at most 7 min · measure across: no · no audio from it* (the minutes still to count toward a verdict, or what is left of the
ten-minute window filling; no figure where the report gives none). The same words head the
tree's clock tag hover. Under each line, *details: hidden (Enter)*: **Enter** or **→** on it shows the facts
behind the answer, **←** hides them; they are closed whenever the page opens anew. The details
hold each fact once: each input from the rig (*in 2: streaming, by capture time · 0 late in
the last hour · 0 slips*), the evidence behind the clocks' verdict, the clock servo of a
tracked rig (*clock servo: 0 re-acquired*) and
what it reads of the stamps (*clock servo: its stamps scatter ±42 µs · a stamp beyond
±105 µs counts toward a step · placed audio up to 12 µs off the stamps' line*: a stamp that
far off the tracked phase counts toward a step of that rig's stamps; while the servo follows a rate change over minutes, the
placed audio may be off the stamps' line by the last figure, a bound, not a measured error,
by which a delay measured across the rigs is uncertain beside the scatter; a bound not held
yet shows no part), the last change, the link and its bit rate, the arrival margin, and
the levels' own reading (*levels: it runs +7.6 ppm against this rig over 600 s*, its count,
marks and rule). Where the levels judge alone that a followed rig is not locked, the details
give their figure only: the clock servo following it is what a measurement rests on.
`ac2 status -v` prints the same details under the rig in *RIGS*. The page's last line, *Wait for remote
inputs (link offset): default (10 ms)*, sets the link offset: **Enter** on it, type a time
(`30ms`, or `30`: a bare number is ms) or `default`, **Enter** reopens the stream with it,
as `ac2 stream link-offset` does. A time below the least that works is raised to it, and
the line says both (*1 ms set · 17 ms in force, the least that works*). While the stream runs, remote audio that arrives late widens the offset in force by itself (never past 500 ms, and it does not shrink until the stream reopens); the daemon logs each widening. On the rig that gives its inputs, the
rigs admitted to it are listed under *Paired rigs* too; **Delete** twice there unpairs both
halves, `ac2 auth remove` takes back the admission alone.

`ac2 status` also names every paired rig under *RIGS*, with or without remote inputs or
audio, in the page's line (*ketunkolo   clocks agree   measure across: no · no audio from
it*); levels whose verdict disagrees with the audio's (*levels: clocks
agree* beside *CLOCKS NOT LOCKED*) are flagged under the rig there too, never while either
side is still measuring or can't tell, nor for a followed free-running rig (*TRACKED*
beside levels *not locked*);
`ac2 status -v` adds the details (*it runs +0.12 ppm against this rig over 60 s · marks for 5
min 12 s · rule ±12.4 ppm over 40 s, ±8.3 ppm over 60 s, ±2.0 ppm over 10 min · marks
scatter ±100 µs · 96 kHz, 3 inputs · link up*); the app's hover on a clock tag resting on
the levels (*TIMING*, *FREE*, *UNKNOWN*) carries the same count, marks and rule. The rule is the bound each window's figure is
judged by, widened by the marks' scatter (the timing in the levels) while the ten-minute
window counts; a ten-minute
window that read beyond 2 ppm holds the rigs not locked until it reads within for a whole
window (*10 min window read beyond ±2.0 ppm: not locked held for 3 min 20 s, until it
reads within for a whole window*). For a rig the session does take inputs from, the
audio's relation is said, and the levels' only when it differs. *measuring clocks…* means there is no verdict yet:
the first whole minute of timing is not in, or the figure is beyond 2 ppm and is being
watched before it is called (*ketunkolo runs +2.71 ppm against this rig over 60 s ·
beyond 2 ppm for 4 min running · a verdict at 10, agree after 2 min below 1.8*); the figure is always the other rig's
clock against the rig shown. A time sync slewing either computer's clock looks like a rate for a minute
or two, so *clocks agree* comes after one minute within 2 ppm, and again after two minutes
running below 1.8 ppm once a minute went beyond, while *CLOCKS NOT LOCKED: ketunkolo runs
+3.1 ppm against this rig over 60 s* waits for ten measured minutes running beyond it, all one way; a gap in the timing of a
few seconds drops only the minute it fell in, one of over a minute starts the count again.
After the link or the timing drops out, *clocks agree* waits for a whole minute after it.
*marks for* counts from the start of the streams or the last gap of over a minute in the
timing. Ten minutes that do not agree among
themselves read *CLOCKS: CAN'T TELL (figure not steady: +0.4 … +3.1 ppm)*; when the
figure between the rigs stayed within and only a rig's own interface wandered against its
system clock, *(ketunkolo's clock wanders +0.4 … +4.0
ppm)*. A figure that keeps going beyond 2 ppm and back, three times in half an hour, reads
*figure not steady* in place of *clocks agree* until half an hour passes without. Gaps in
the timing that keep any minute from closing for five minutes read *ketunkolo's timing
keeps breaking off*. Other reasons:
*no timing in ketunkolo's levels*, *ketunkolo has no audio stream*, *no replies from
ketunkolo*, *ketunkolo's levels arrive 250 ms late* (the network, or its system clock behind).

### Log files

The app and a daemon started by hand log streams opened, devices lost, capture
discontinuities, *audio arrives in bursts* and errors to their terminal and to a file —
attach it to a bug report:

| | Linux | macOS | Windows |
|---|---|---|---|
| directory | `~/.local/state/ac2` (`$XDG_STATE_HOME/ac2`) | `~/Library/Logs/ac2` (Console.app lists it) | `%LOCALAPPDATA%\ac2\logs` |

`ac2-ui.log` is the app's, `ac2d.log` the daemon's (the app's own start of it too),
`ac2d-sim.log` the simulated rig's. Each
start moves the previous file to `ac2-ui.log.1` / `ac2d.log.1`, so a bad run survives one
restart; a file that reaches 16 MiB during a run is moved there too and a fresh one started,
so a weeks-long run keeps at most 32 MiB of log. A panic is logged with its thread and a
backtrace before the program exits (release builds stop on any panic; under systemd the unit
restarts it: [Watchdogs](#watchdogs-under-systemd)). A daemon under systemd (`systemctl --user`) logs to the journal
(`journalctl --user -u ac2d`). `RUST_LOG` chooses what is logged (default `warn,ac2=info`;
`RUST_LOG=debug` for everything); `AC2_LOG_DIR` moves the files. The app's notifications are
not in the file; *Notifications…* (Shift+E) lists them ([Notifications](#notifications)).

**Audit log.** `ac2d-audit.log`, in the same directory, records who changed who may connect
(clients authorized, demoted or revoked, rigs admitted), who raised or lowered the system
maximum level, turned the network on or off, and who acted on the generator or started a
sweep, a dynamics run or a loopback-detection burst, by client name. It is the daemon's own file, written under systemd as well, appended across
restarts and moved to `ac2d-audit.log.1` at 4 MiB: whatever a client makes the daemon write
to `ac2d.log`, it cannot push these lines out. `RUST_LOG` does not change what it records.

**Latency log.** `ac2-ui --latency-log FILE` (off by default) writes a CSV row per pane per
presented frame: for the newest data frame each spectrum pane shows, when it was captured
(the daemon's `capture_wall_ns`), read by the link, applied, drawn and submitted to the GPU,
and how far the drawn curve or 3D rows trail it; also each pass's panes, build times and the
resolved present mode. `python3 -I tools/latency/summarize.py FILE` prints per-stage
p50/p95/max. Columns: [latency study §2](design/latency-study.md#2-instrumentation-plan).

### Audio backends

The backend is always named. Each platform has one real backend:

| Platform | Backend | Notes |
|---|---|---|
| Linux | `jack` | a JACK2 server, or PipeWire through pipewire-jack; there is no ALSA backend. Rate and buffer are the server's. |
| macOS | `coreaudio` | Core Audio, the HAL directly: one callback per device serves its inputs and outputs on one exact sample index, and the stream states the device's latency. Two devices (a USB mic beside the built-in output) run one callback each, on two clocks; an aggregate device made in Audio MIDI Setup is one device. With no `--rate`, the device's current rate (a rate is set only when asked for, since other apps share it); with no `--buffer`, a short buffer of about 20 ms (1024 frames at 48 kHz, within what the device allows). Only the input streams a session's channels are on are read. |
| Windows | `asio` | ASIO drivers, one device per installed driver, inputs and outputs on one clock. With no `--rate` / `--buffer`, the driver's current rate and preferred buffer. A device without its own ASIO driver goes through [FlexASIO](https://github.com/dechamps/FlexASIO); with no ASIO driver installed, the backend is listed as unavailable with that pointer. |
| any | `fake` | a simulated rig for trying things out (*Simulated rig* in the app's connect dialog, `ac2-ui --backend fake`); never chosen for you |

**macOS: microphone access.** macOS lets a program read any audio input only once the
user allows it, so ac2 asks before it opens an input (the first time Settings shows the
input meters, usually). While the prompt goes unanswered, or once access is refused, ac2
says so in words and nothing is opened: allow ac2 in **System Settings › Privacy & Security
› Microphone**. macOS asks on behalf of the program that started ac2: the app for the `ac2d` it
starts, Terminal for `ac2d` or `ac2 selftest` run there. A daemon started by
launchd or over ssh gets no prompt; allow its app by hand first ([install.md](install.md)).

Should a host still deliver audio in lumps, the daemon log says so once a minute (*audio
arrives in bursts on …*) with the device and buffer to change.

In the app's connect dialog, *Simulated rig (no audio)* starts ready to measure (audio I/O
open, a transfer measurement "demo" running) and stops with the app; *This computer* reaches
this computer's `ac2d` as it is (one the app starts has no stream). A session saved by name
on the simulated rig lives in a folder of its own that goes when it stops: it never lands
among your sessions (export it to keep it).
Whenever the app connects to a daemon with no audio I/O open, the **Sessions** dialog
(**Alt+S**) opens once; a daemon with audio open (a rig, the Pi kiosk) opens nothing. Its
*New session* starts from one empty pane (the old session's panes go with its measurements) and
opens Settings on the Audio I/O page, headed *New session — Audio I/O*, with the
input device focused (a real interface preselected); Enter opens the audio I/O, and the empty
session then offers the New measurement chooser. *Open…* or a recent session opens that one with
the audio I/O the daemon has. Esc leaves an empty app whose transfer pane says *No session open
— Alt+S, then New session*. With no audio I/O, **Ctrl+M** and the *New transfer…*,
*New spectrum…*, *New RTA…*, *New SPL meter…* and sweep entries open the Sessions dialog too.
**Shift+O** still opens the Audio I/O page directly (under its own name), to change the
audio of the session at hand.

A new transfer is named after what it compares: *Reference → M30 FOH* (the measurement
input's name), numbered *Reference → M30 FOH 2* … when that name is taken; *TF n* only when
the input has no name.

Every dialog with a reference (transfer, sweep, dynamics) takes it from the Audio I/O page:
the input marked *reference*. With none marked the Reference field reads *choose the
reference* and Enter says so; no dialog picks one by channel order.

### Settings

**Ctrl+P** (palette *Settings…*, or the ⚙) opens every setting in one view below the top
bar, so what drives the speakers stays in sight. Pages are in a sidebar:
**Ctrl+PgUp / Ctrl+PgDn** (or **Alt+←** / **Alt+→**) step, **Alt+1 … Alt+7**
jump (hovering a page names its key), a click picks; Ctrl+P reopens the page last shown,
and closes the view again. Esc
closes the view (a dialog or confirmation over a page first); **Shift+Esc** still stops the
stimulus. Each page says whose its settings are: **this app** (`ui.toml` on this computer)
or **the rig — all clients** (kept by the daemon; every connected app sees a change at
once).

| Page | What | Opened also by |
|---|---|---|
| Audio I/O | backend, input and output device, rate, buffer; inputs and outputs by name, roles, mics, the default inputs, the stimulus outputs, the reference; what a **new measurement** starts with (**Default signal**, **Default sine frequency**, a noise's **band** and **period**, **Default level**); this app's **Stop transfers with the stimulus** (on/off); the **max level**; Enter opens the audio I/O | **Shift+O** (on the input device), palette *Input setup…* (on the first input) |
| Calibration | mics, curves, sensitivity calibrations ([below](#the-calibrations-view)); the uncertainty stated with this app's next electrical calibration | palette *Calibrations…* |
| SPL / Leq | the SPL meter's Leq windows, limits and band meter ([below](#leq-windows-and-limits)) | **Shift+L** |
| Recording | how long the record toggle records and at what file size it stops (this app); where the daemon records (the rig) | |
| Display | theme, key hints, warning toasts, how long the SPL number holds, the goniometer's ember decay and glow, Leq windows / history strip / bars / scale, what the spectrum and sweep panes show, spectrum glide, 3D quality, 3D spike count, invert vertical drag (3D), distortion unit, coherence placement, resolution marker, plate background (see-through / solid), level axes; how the room simulations this app starts run | |
| Connection | the daemon, whether the app starts and stops this computer's `ac2d`, this client's id and key, reconnect, another daemon; the daemon's mode, mDNS name, authorized clients (each an *operator*, a *viewer* or a *rig*; **←/→** twice changes an app's role) and refused keys; *Paired rigs* and *Pair with rig…* (**Enter**), unpairing (**Delete** twice), a stated shared clock (a row under each rig) | |
| Rig monitor | where the rig's OSC cues and DMX universe (Art-Net, sACN) go, whether it meters at start (the rig); how its programme meters read: *Programme meters read*, *Loudness target* (−23 LUFS by default, −36 … −5 in 1 LU steps; past either end the row says the range), *Correlation window*, *An over is above*, *Correlation gate* — **←/→** steps a value and sends each step ([Programme pane](#programme-pane)) | |

#### Max level

The rig has one limit: the generator never plays above its **max level** (dBFS RMS), whoever
starts it. The last row of the Audio I/O page shows it with who set it last: `−20.0 dBFS · set
by this app · type a level to change it`, or `… set by CLI on pupu …`, `… set by laptop …` (a
paired computer, by its name in the authorized-clients list: its app and its CLI share the name,
so this app's own change on a rig over the network reads that way too). A new rig, or one whose
settings file was lost, starts quiet and says so: `−50.0 dBFS · as the rig started, set by
nobody · type a level to change it`; raise it here to what the system takes. The simulated rig
starts at −10 dBFS instead, as it drives no loudspeakers, and never stores its level (a real
rig on the same settings still starts quiet). Type a level (taken to the 0.1 dB shown) and
**Enter**:

- a **lower** level applies at once for every client; a stimulus armed or playing above it
  is stopped (`max level lowered to −40.0 dBFS; the stimulus above it was stopped`), and so
  is a loopback detection's burst (`…; the loopback detection above it was stopped`);
- a **higher** level, up to 0 dBFS, is typed twice: the row asks for it again, and **Enter**
  sends it (**Esc** keeps the level in force). It is refused while anything is armed or
  playing on any client. The toast says how to use it: `max level raised to −30.0 dBFS ·
  L sets the stimulus level`.

`max level not changed: …` is a change the rig refused, with why; `max level change not
confirmed: …` one whose answer was lost: read the row for the level in force.

Right above it, the **Stimulus level** row (this app's, for the rig shown) shows the level
set or `not set`; type a level and **Enter**, with the same checks as **L** (whose prompt
names the max: `Stimulus level (dBFS, max −40.0)`). Above that, **Stop transfers with the
stimulus** (**←/→**, on by default) is the rule of [Stopping the stimulus stops its
transfers](#stopping-the-stimulus-stops-its-transfers).

The daemon keeps the level, and who set it, in its rig settings file across restarts: only a
typed raise goes above it. A start that reads no stored level starts at −50 dBFS: the first
start, a settings file of another format version (set aside), and a damaged file
with no readable previous copy. A damaged file whose previous copy reads takes that copy's
level, but never above −50 dBFS: the damaged file may have held a lowering. The first start
after an update from an ac2 with a separate bound does the same: the rig starts at −50 dBFS,
or at its own level when that is lower, until someone raises it. Either way the start writes the file again with the level in force (an unreadable file that cannot be moved aside is never written:
the daemon says so at start). With such a file the level stays at the quiet start: a raise
must be stored first, so it is refused with `rig settings … are unreadable …; they are never
overwritten — fix or move the file away and restart ac2d`; do that, and raise it again.
A lowering the file cannot keep still takes force, for this run only: the toast and `ac2 gen
max-level` say `max level −30.0 dBFS for this run only: could not be stored (<why>); a restart
takes −20.0 dBFS` (or `… the level the next start reads` when no level was read from the
file), and the max-level row and `ac2 status` (under AUDIO) read `−30.0 dBFS · for this run
only: not stored` until a write of the rig settings holds it.

CLI: `ac2 gen max-level` shows it, `ac2 gen max-level -40dbfs` lowers it,
`ac2 gen max-level -30dbfs --confirm -30dbfs` raises it. `ac2d` has no option for it: a start
command that still carries `--max-level` ends with `unexpected argument '--max-level'`; take
the option out.

#### Connection

The page has three groups: *This app*, *Daemon of pupu* (the rig shown) and
*[Paired rigs](#paired-rigs)*. Every setting is a row that says its value.

*This app* says its version and its key (what a rig's operator authorizes), and *Connect a
rig…* adds another rig ([Many rigs in one window](#many-rigs-in-one-window)). Two rows say
how the app treats this computer's `ac2d` (**←/→** or **Enter** toggles; kept in `ui.toml`):

- *Start ac2d when none is running* (on): the app starts the `ac2d` installed beside it as
  it starts, whatever rig it shows first, and a rig on this computer added later uses that
  one. Off, the app only connects, for a host whose daemon runs as a service.
- *Stop ac2d when the app quits* (on): the `ac2d` this app started stops in order (stimulus
  faded, autosave written) when the app quits or closes that rig; one started otherwise
  keeps running. Off, the app starts `ac2d` to outlive it. A change applies from the next
  start of `ac2d`. In the AppImage it is always on: the AppImage's files go away when the app
  quits.

*Daemon of pupu* starts with the link in one line (where the daemon is, how the link stands
and as whom it knows this app, its software), *Reconnect now*, and the rig's clock (below).
Then how the rig's `ac2d` serves: locally (this computer, this user, no keys) and,
beside that, its **network**, which apps and rigs on other computers reach with an
authorized key. On a rig whose `ac2d` runs on this computer the network is switched here,
live (the session, audio and local apps run on):

- *Network* (**Enter** or **←/→**): `Network: off · Enter turns it on` or `Network: on ·
  Enter turns it off: cuts apps and rigs connected to it`; hovering the row says the rest.
  Off, the rig still pairs with, authorizes and reads other rigs; only connections to it are
  off. Turning it on asks first (a second **Enter**), naming the interface and port, and that
  apps and rigs whose keys this rig authorized can then connect. Turning it off goes at once
  and cuts every app and rig connected to this rig over the network; this rig's own links to
  other rigs stay.
- *Interface* (**←/→**, or the ‹ › buttons): *all interfaces*, then each interface with its
  addresses as `ac2d` lists them, then *an address…* (**Enter** types one). While the network
  is off the row shows where turning it on goes: the interface the rig kept from when it was
  last on, or *all interfaces, the default* if it never was. A pick here goes with the next
  turn-on instead. While it is on, **Enter** moves it to the pick.
- *Port* (**Enter** types it): the ctrl port; data takes the next one. Off, the kept port, or
  *47820, the default*.
- *Status*, live: *listening on 192.168.1.20:47820*, *waiting: the port is in use ·
  retrying*, *failed: … · retrying*, *off*. `ac2d` retries a network that cannot bind on its
  own; nothing needs an operator. *Not saved: …* means the setting could not be written and
  `ac2d` starts without it next time.

Whether the page offers the switch is `ac2d`'s answer. A network fixed by `ac2d --listen`
(how the rig hosts' services run it) reads *set by --listen (systemd)* and is changed in the
service's command line. A daemon inside its program reads *Network: none*. One started
without a config directory reads *cannot be turned on: no config directory for a server
key*: it has nowhere to keep the key the network needs. A rig reached over the network shows
whether its network is on and its status, never a switch: change it on the rig's own
computer. A refusal from `ac2d` is shown on the page in its words.

When a rig you are connected to over the network turns its network off, the app says *pupu
turned its network off* (a toast, the rigs drop-down, its panes, the top bar) instead of a
lost link, and connects again once it is back on. A paired rig that turned its network off
reads *pupu turned its network off; not heard since* on its heading in the measurement tree
and under *Paired rigs*, and its remote inputs say so in the warning colour, not as a fault.

Whoever reaches the local connection can turn the network on and authorize a key; on every
OS that is only your user, through the socket folder above. On Windows key files and the
socket folder get no ACL of their own; the per-user folders' default ACL protects them.

With a server key the page lists the clients the rig accepts (name, role, key fingerprint:
`laptop · operator · fingerprint …`, `phone · viewer · may only look · fingerprint …`) and,
while there are any, the keys it refused lately (fingerprint, address, how often, when). A rig
admitted to take this rig's inputs is under *Paired rigs* instead. `ac2 auth list` and `ac2
server info` list them all, admitted rigs with their fingerprints too (`laptop  operator  …`,
`rig-pupu  rig <id>  …`).

Every app's key is authorized with a role. An **operator** drives the rig. A **viewer** sees
everything an operator sees (the measurements, the meters, the SPL logs, the traces, which it
may also export, and the working state, exported as a copy that does not become the working
state's file) and may stop the generator, as anyone who hears it may; every change is
refused. A viewer's app says *view only* after the rig's place in the top bar and refuses an
edit before sending it, saying why (*not sent: this rig authorized this app as a viewer…*).
The role is fixed when the app connects: changing it, or revoking the key, drops the
client's connections at once (it reconnects with the new role), and an operator made a
viewer loses the generator then and there (the output fades out, a sweep stops). An app on
the rig's own computer is always an operator. A new key is best authorized as a viewer, and
made an operator when it is to drive the rig.

One key holds at most eight live data connections (an app takes two, one for events and one
for frames, and each CLI command beside it two more). A ninth gets no live data until one of
the eight ends or has said nothing for 5 s: the app's status bar and the refused command say
so (*the daemon refused this client's data connection: 8 connections with this key are
already live there …*), and the daemon log once per key. Give each device its own key rather
than sharing one.

*Clock* gives the shown rig's clock in one line: *ok · system time corrected*, or the one
reason it is not (*system time not corrected (unsynchronised)*, *system time not stated by
this OS*, *capture stamps moving too often to be watched*). Under it, *details: hidden
(Enter)*: **Enter** or **→** shows what its daemon measures and what its OS says, nothing
more, **←** hides it; closed whenever the page opens anew:
*sample clock +6 ppm against the system clock over the last 60 s*, *system time OS bound
±3.0 ms*, the
capture stamps and what a power cut does (below).

- **+6 ppm against the system clock** — the rig's audio device clock against its computer's
  synchronised system clock, over the last minute of audio (positive: the device runs
  fast). The audio driver times the audio on its own clock, often the computer's bare
  crystal; on Linux ac2 reads that clock beside the system clock and takes its error out.
  Where it cannot (macOS, Windows), or while the system time is not corrected, the figure reads
  *against this computer's own clock*: it then includes that clock's own error of a few
  ppm. For the first minute after the audio opens it reads *measuring…*; with no audio open,
  *no audio open*; a replayed recording has no device clock (*none (a replayed
  recording)*).
- **system time corrected / not corrected** — as the operating system states it (Linux; macOS
  and Windows state nothing: *not stated by this OS*). Not corrected says why in brackets,
  in the words every other place uses: *not corrected (unsynchronised), OS bound ±16.0 s*
  (the kernel's flag), *not corrected (stated ±1.6 s > 1.5 s)* (its stated error past the
  bound); elsewhere the reason reads *pupu's system time unsynchronised*. *OS bound ±3.0 ms* is the kernel's own
  bound on the clock's error, which grows between corrections: a loose upper bound, not the
  clock's actual offset, and no claim about how the time is corrected. A time whose bound
  has grown past 1.5 s reads *not corrected* even while the kernel's flag still says
  otherwise: the corrections have stopped arriving. A time not corrected is also said on
  the rig's heading in the list, its row in the rigs drop-down, its panes' title strips
  beside another rig's, and a note on the top bar; a result that rests on it (a transfer
  function across rigs, stopped with *can't tell the clocks*) says it on its pane's banner.

While a stream whose backend stamps its capture is open, a line in the rig's details says how its capture stamps sit against its frame count (`ac2 status -v` prints
it under *clock*): *capture stamps: scatter ±38 µs · moves told beyond ±250 µs · 1
move since the stream opened, the last at sample 3456000: −1.33 ms and stayed (the capture
path's delay fell)*. An audio server can drop whole periods of capture with no gap in the
count, and a change of the capture path's delay moves the stamps the same way; a move past
the bound, held for a few seconds, is told and the stream's time line restarts at it. A
later stamp is *frames lost, or the capture path's delay rose*; an earlier one only *the
capture path's delay fell* (frames cannot be un-lost); *about* marks a move told before
the line was full, *ran away from the frame count, +35 ppm against the line before* stamps
that left the line without settling. The scatter reads *scatter not measured yet, taken
as ±100 µs* until an hour of stamps is held (the bound then reads *moves told beyond ±250 µs
for now, from the scatter taken*), and *scatter ±1800 µs, past the ceiling: taken as
±500 µs* when they scatter beyond what latency scatter reaches (a move inside it
cannot be told). *settling, moves not told yet* covers the stream's first seconds and those
after a break the backend flags; stamps that move too often read *moving too often to be
watched: 4 moves not flagged as breaks, flagged again after an hour without one or when the
stream reopens*. Figures are to the microsecond.

Last in the details a line says what the meters' wall times rest on, and so whether their
Leq windows carry across a power cut (there without the system time's state, which the
rig's line says: *board clock agrees · Leq windows carry across a power cut*). A daemon restart within one boot always carries them
(the boot clock counts the seconds between); after a power cut the next boot's clock is the RTC's
until the network syncs it, so the windows carry only when the time before the cut and the
new boot's rest on the same clock:

- *board clock agrees · Leq windows carry across a power cut* (time corrected) —
  corrected over the network, and the battery-backed board clock (the RTC) vouches for it
  (below). The rows rest on
  both, so a power cut is a known gap whether the next boot starts on the RTC's time or is
  synchronised before the meter starts;
- *no RTC* (or *RTC time invalid*, *RTC off by 180 s*, *RTC not read*) *· Leq
  windows start over after a cut unless corrected first* (time corrected) — the next boot starts on a
  clock nothing tied to this one, so the windows carry only when the network syncs it
  before the meter starts;
- *Leq windows carry across a power cut* (system time not stated by this OS) — macOS and
  Windows, which keep their clock by network time and an RTC without saying so;
- *time from the RTC · Leq windows carry across a power cut unless corrected first* (time
  not corrected) —
  a meter without network: the time is not corrected, but the kernel set it from the RTC
  at boot, that clock's time reads (its chip says it kept the time) and the RTC vouches for
  it. A power cut is then a known gap: the long windows keep what was logged before it,
  aged by the cut; windows shorter than the cut start empty. *Unless corrected first*: when
  the network syncs the next boot's clock before the meter starts, the time service may
  have stepped the clock and rewritten the RTC from it, so the RTC that kept the time
  across the cut is gone and the windows start over;
- *no RTC*, *RTC time invalid*, *RTC and system time disagree by 3600 s* or *RTC not
  read*, each with the time not corrected — the RTC does not vouch for it:
  *RTC time invalid* (its chip lost power in the power cut: a new
  battery; or it stopped reading during the boot, below), *RTC and system time disagree by
  3600 s* (also right after the clock was set by hand or over the network: the RTC is read
  again at once, and a clock set together with it is trusted again). Each
  ends *Leq windows start over after a power cut*: after a power cut the windows hold only what
  was measured since, and a band meter's day and night limits read *can't tell*. The RTC
  is read every minute, so a fixed clock is trusted again within one.

The RTC vouches for the clock when the two are compared and agree within 2 s: at the
daemon's start, and again after the clock was stepped. A daemon restarted during a boot (a
crash, an update) goes on from the vouch the earlier one made, kept in its runtime
directory until the next boot, unless the clock was stepped while it was down. From then on the clock's own
continuity is what counts (the daemon holds it against the boot clock every second, so a
step shows at once in the rows, and in this line within 5 s). Without network the two run
on crystals of their own and drift apart, typically 30–50 ppm (2 s in half a day); that is
not the clock going wrong, so the RTC still vouches while it is within 2 s plus 100 ppm of
the time since it vouched. Further off, it stopped or jumped: the trust ends. An RTC
that stops reading during a boot is *RTC time invalid* while it does (the clock not trusted
meanwhile) and agrees again when it reads within that bound. The drift is also most of how far
a gap measured on the RTC can be off: with the next boot's own 2 s and the RTC's whole
seconds, at most about 4.5 s plus 100 ppm of the uptime before the cut, about 8 s after a
day at 40 ppm, 13 s at the bound.

Of several RTCs only the one the kernel set the clock from at boot counts (else the
lowest-numbered): a board's second RTC, set from the system clock, agrees by construction.
What the line cannot see: the RTC's own drift over the cut (tens of ppm, a minute or so a
month on a meter that is never synchronised); an RTC set to a wrong time together with the
system clock while the daemon was down, which then agree with each other and are trusted;
an RTC that stopped in the minute between its last read and the power cut (the gap comes
out short by up to about 70 s), or over the power cut without its chip flagging the lost
time; and a clock synchronised and stepped while nothing was logged, the RTC rewritten from
it, before a next boot without network: the gap then rests on an RTC set anew in between
and is off by its error before that. A clock that comes up behind the last row's time is never taken as a gap: the
windows start over.

`ac2 status` prints the rig's line under *AUDIO* (*ok · system time corrected*); `-v` adds
the details as `sample clock`, `system time OS bound` and capture stamps lines, and a `time`
line under the rig's name (what a power cut does), which the short form prints too whenever
the time is not from a corrected clock. With no audio open there is no *AUDIO* clock line:
the `time` line says the rig's line instead, always, so the system time's state is said
once either way. The app's hover on the rig's line says what
the meters' wall times rest on.

- **Enter** (or **A**) on a refused key, then a name and its role (`tablet viewer`, `laptop operator`),
  authorizes it; the client connects on its next retry.
- *Authorize a client by its key…* takes a name, the key `ac2 auth show` prints and the role.
- **←/→** twice on an app's line makes an operator a viewer or a viewer an operator. You
  cannot make your own key a viewer.
- **Delete** twice revokes a client: its requests are refused at once. You cannot revoke
  your own.

##### Paired rigs

Two rigs are paired when each lists the other among its paired rigs and has admitted the
other's key: each half is kept by its own rig's `ac2d`, and a direction needs both (this rig
takes pupu's inputs when this rig lists pupu and pupu has admitted this rig). *Paired rigs*
lists every rig paired or half paired with the rig shown, each with how the two directions
stand as the daemons show them, in a few words:

- *pupu · paired both ways*;
- one direction in place: *pupu · this rig takes its inputs · not the other way* (or *it
  takes this rig's inputs · …*), or *… · other way: can't tell* when the other direction
  cannot be told;
- neither: *pupu · not paired · 1 of 4 halves in place*; with a direction that cannot be
  told, *1 of 4 halves in place · can't tell*;
- *ketunkolo · can't tell its side* when nothing is seen missing and what is wanting is the
  other rig's: the app does not hold it, is not connected to it now, it has not answered,
  or its network is off;
- *ketunkolo · listed and admitted by this rig · can't tell its side* (or *listed by this
  rig*, *admitted by this rig*) when this rig's own entries are there but the key they pin
  cannot be checked against the one that rig serves under now: an entry under a stale key
  is refused, so it is not counted in place until that rig is seen (hovering says *paired
  (key unchecked)*; a count says *1 unchecked*);
- plain *can't tell* (no *its side*) when this rig's own state is wanting: its network is
  off (it lists no admitted rigs then), it has not answered, or the app is not connected
  to it.

A half that cannot be told is never counted missing. A name too long for the page is cut
short with *…*; the state after it always shows whole.

Only what a daemon shows is said; hovering names whose state is wanting and why.

Hovering a row says each direction on its own line, the rig's listing then the admission:
*pupu → here: paired, not admitted* is pupu's side (pupu lists this rig, this rig has not
admitted pupu), *here → pupu: paired, admitted* this rig's (it lists pupu and pupu admitted
it: this rig may take pupu's inputs). A half it can't tell adds *can't tell: pupu
unreachable* (or *not connected*, *did not answer*, *this rig's network is off*); the last
line is the key that acts there, *Enter pairs the missing halves* or *Delete twice
unpairs*. **Enter** is offered only when a half is seen missing and the app is connected to both
rigs. Once paired, the other rig is listed in the
measurement tree beside the rig shown.

- *Pair with rig…* (**Enter**) lists the rigs the app holds besides the one shown, by name,
  except those already paired both ways; **↑/↓** and **Enter** pick one, **Esc** closes the
  list. Picking one pairs both ways in one act, without a stream and without adding an
  input: each rig admits the other and lists the other. Only the halves not in place are sent, and each toast says what its rig
  did (*pupu lists ketunkolo as paired*, *ketunkolo admitted pupu: it may take ketunkolo's
  inputs*). A stream running on either rig carries on: its remote inputs keep streaming,
since only a change to a rig they come from starts them over. Both rigs must be in network
mode on an address the other reaches; a rig that
  cannot be paired says why in the list instead, and nothing is sent (*serves only its own
  computer*, *already authorizes an app named …*, *already pairs another rig named …*, *the
app is not connected to …*). A rig lists its paired rigs by name, so two rigs that go by
the same name cannot both be paired with one rig: unpair the one there first. With no
  other rig held it says *connect to it first*.
- **Enter** on a half-paired row pairs the missing halves the same way; on a row that
  cannot be told it says what cannot be told, and why.
- **Delete** twice on a row unpairs: this rig drops the other from its paired rigs and
  revokes its admission, and the other rig does the same when the app is connected to it.
  The admission is revoked by the rig's identity, so an app authorized under the same name
  keeps its key. When the app does not hold that rig, or is not connected to it now, only
  this rig's side is done, and the first **Delete** says so: the app cannot tell whether
  that rig's stream takes this rig's inputs, and if it does they stop. Afterwards the page
  says what remains: connect to that rig, show it and unpair this rig there to finish. When
  either rig's admissions cannot be seen (its network off, or it did not answer), that
  admission is not revoked: the first **Delete** promises no more than is sent, and the
  page says an admission, if any, stays. While a stream the app sees takes inputs from the other rig, unpairing is
  refused, naming them: remove those inputs first (Settings › Audio I/O). With the app not
  connected to the rig shown, unpairing is refused.
- *shares a clock with this rig: yes* or *no*, under each rig this rig lists (**←/→** or
  **Enter** changes it), is the operator's statement that the two rigs run on one word clock,
  as `ac2 auth peer-shared-clock` makes it: sent to the rig shown only, the toast says
  *pupu: shared clock (stated) — its timing stops nothing* (or *pupu: clock measured
  again*).

Under that a line says how the two rigs' clocks stand, unless they are stated to share one,
and whether a measurement across them runs now; its details fold like the clock's
([Inputs from another rig](#inputs-from-another-rig) says what they mean). Last, while the stream takes
remote inputs, *Wait for remote inputs* is its link offset (**Enter** types it).

### Audio I/O

Nothing on this page is a channel number to type. Rows run in the order you decide them:
device (backend, input and output device, sample rate and buffer), *Add an input from
another rig…*, what there is to say of the device (its clocks, its driver's panel), inputs, outputs, the reference (loopback), what a new measurement starts with, this app's stop row, then the system max
level; **↑/↓** walk them and wrap; **Enter** (or the
*Open audio I/O* button, kept in view at the foot of the page — *Open new session* after
Sessions › New) opens, or reopens, the audio I/O as shown; **Esc** closes without opening.

- **Backend** (**←/→**): every backend the daemon offers; one it cannot use now says why and
  what to do (*PipeWire is running but its JACK library isn't in use: install pipewire-jack …
  or start the daemon with `pw-jack ac2d`*). `fake`, the simulated rig, only appears on a
  daemon started on it (*Simulated rig* in the connect dialog, `ac2-ui --backend fake`).
- **Input device** (**←/→**): the capture device, with *N in / M out · rate · buffer*. Output-only
  devices are not offered.
- **Output device** (**←/→**): where the stimulus plays. It starts as *same device as the input*
  when that device has outputs (one device, one clock), else the system's default output —
  a USB mic has no outputs. With two devices the clocks may differ, and Settings says so: the loopback
  reference keeps the transfer function right, and the loopback monitor measures their
  drift while ac2 plays noise or programme. The choice is remembered with the input device's roles.
- **Channels**: one row per input and output, named by the backend where it can (JACK port
  names, the channel names a Core Audio or ASIO device gives; without them *Input 3*); inputs have a **live meter** (RMS bar, peak
  tick, *CLIP* held 1 s). The meters run before the stream opens (the daemon opens the
  device capture-only, no output stream), so you can find a mic by tapping it.
- **Spare inputs** (**←/→**, JACK only): extra inputs tied to no physical input, numbered
  after the device's own (a Fireface 400's 18 capture ports make the first spare input 19).
  Each adds an input row, in the stream, named *spare 1* until the stream opens and then
  by its port (`ac2:in_19`). Nothing is connected to them: you connect any JACK source to
  them yourself (see *Metering other JACK sources*). Once open they are ordinary inputs:
  kind, pair, name and every meter. Other backends have no such row.
- **Kinds**: every input in the stream is one of three kinds, and the row says which.
  **M** *mic*, a measurement mic (any number; **N** names one — the name is the mic's
  identity for calibrations; a named mic's row says its curve and calibration, and **←/→**
  choose the curve: off, 0°, 90° …); **L** *line*, an analogue line input (a console
  output, a processor, the loopback); **A** *digital*, an AES/EBU, S/PDIF, Dante or other
  digital input, whose full scale is a number, not a voltage. An input never declared is a
  line input; one once marked a mic stays a mic. A line input reads *dBFS* under its name
  until a line calibration (see *Calibrating a line input*) makes it read dBu; a digital
  input always reads dBFS of its full scale.
- **Roles**: **R** *reference* (the loopback return, one input; a line or digital input, so
  **R** on a mic row drops the mic name); **I** *default input* (the inputs a new
  measurement starts on, see below); **S** *stimulus* (the outputs a new
  measurement plays on; this app's choice, remembered per rig and device; on JACK connected to the playback ports when Enter opens the stream, at no other
  moment). An output marked **S** is a *source* too, the loopback's output included: the stream
  also captures what it plays, as the input *out N* (see *An output opened as a source*
  below), which the Inputs list shows (`out 2 · digital`) and every measurement dialog offers
  as a reference or input; a new measurement never starts on it by itself. Marked while audio
  is open, new measurements play there at once, but it becomes a source when Enter reopens the stream; one whose **S** is
  taken away stops being a source then; until then a line beside the **Enter** button says so,
  naming the running measurements that read one about to end
  (`on Enter: out 1 stops being a source (TF 1 reads it)`). A source opened from the CLI or
  added by a session load on an output without **S** is kept when the app reopens the stream,
  as long as its output stays in it. On a device whose inputs and outputs run on separate callbacks **S**
  is the stimulus only, and a line under the outputs says that. **Space** puts a row in or out of the
  stream.
- **Pairs**: *pair* (or **Shift+P**) on one input picks it, *pair* on a second input makes
  the pair: the lower input is left, the higher right, and both go in the stream. *pair*
  on the picked row again drops the pick; *pair* on either row of a pair
  unpairs it. **N** on a paired row names the pair (`Main`, `AES 1`). A pair is two inputs
  of one kind (two mics, two line or two digital inputs) and the kind keys apply to both
  rows of a pair. The Inputs list shows a pair as one row with two meters.
- The mouse works too: boxes, the *reference* / *default* / *mic* / *line* / *digital* / *pair* chips,
  double click on a name. The foot of the page lists the keys:
  `M mic · L line · A digital · Shift+P pair · N name · I default input · S stimulus output, a source too`.
- **Output names**: **N** on an output names it for the whole rig (`Main L`; empty clears
  it); the stimulus bar names the stimulus outputs by it (`Main L, Main R`).
- **Reference (loopback)**: names the reference pair in words (`Loop return (input 1) is the
  reference: it records what Main L (output 1) plays.`), with a line on what it is for.
  Moving **S** on open audio leaves the pair as it is: the cable has not moved. If you plug the
  cable into another stimulus output, **D** finds it, or **R** off and on again pairs the input
  with the first stimulus output. Closing the audio forgets the pair's output: the next opening
  takes the first stimulus output, so check this line then.
- **Detect loopback…** (**D**): asks for a level (no default; the level you set in the stimulus bar is
  offered), then on **Enter** plays a 0.5 s band-limited noise burst on the stimulus output —
  under the stimulus lease and the max level, faded — and marks the input it returns on as the
  Reference (or says none answered and which came closest). While the burst plays every
  app on the rig shows the stimulus playing, and the stop key cuts it.
- **Stimulus** (this app's, per rig): what a **new measurement** on this rig starts with.
  The rows can be changed whatever is armed or plays, and change nothing that exists: not a
  measurement, the bar of one, the generator with no measurement, or anything armed or playing.
  - **Default signal** (**←/→**): *pink noise*, *periodic pink*, *white noise* or *sine*.
  - **Default sine frequency**: 1 kHz until you type another (`997`, `1k`, `1.5 kHz`) and
    press **Enter**.
  - **Default noise band**, shown while the default signal is a noise: full until you type
    corners (`100-10k`, `100-`, `-10k`) and press **Enter**; `full` puts it back.
  - **Default noise period**, shown while it is *periodic pink*: 65536 samples until you type
    another power of two, 1024 … 16777216.
  - **Default level**: −50 dBFS (or the max level, if lower) until you type another. One above
    the max level is refused; if the max level is lowered later, the default is used at the max.
  - The outputs marked **S** are the default outputs. They are also what the stream opens for
    the stimulus: a mark made on open audio counts for new measurements at once, but on JACK
    the output is connected at the next opening.
- **Default inputs** (this app's, per rig and input device): the inputs marked **I** are what a
  new measurement starts on. Mark any number; none is marked until you do. A mark counts for
  new measurements at once, without reopening the audio I/O, and changes nothing that exists, is
  armed or plays. **I** also ticks the row, so that the next **Enter** opens the stream with it.
  - A dialog that measures one input (transfer, spectrum, RTA, SPL) opens on the lowest
    marked one; a sweep, a dynamics run and level steps on all of them, in channel order, up to
    the most the run records (16; dynamics and level steps 8).
  - The marks stand over the inputs you last used. The dialog's reference stays as it would be
    without them and is never measured: a mark on it is passed over, and so is one on an input
    the open stream does not capture. A spectrum, an RTA and an SPL meter have no reference, so
    they do start on a marked loopback input.
  - A sweep keeps the crosstalk inputs you last used only while one input is measured, and not
    one that is marked.
  - With no mark that counts, a dialog opens on the inputs last used on the device, else on the
    first mic. An output opened as a source and another rig's input have no mark. Existing
    measurements, walks and the Programme meter do not follow the marks.
- **Driver control panel…** (**P**, ASIO devices): opens the driver's own settings
  window (sample rate, buffer size, clock source, routing). On a Core Audio device the same
  key is **Audio MIDI Setup…**: it brings up macOS's Audio MIDI Setup, where the device's
  rate, format and clock source are set (for every app using it). A change there resets the
  driver; the open audio I/O reopens at the driver's new rate and buffer by itself, its
  measurements restart at them, and the top bar says what changed in the warning colour
  (`… · 44.1 kHz · 512 frames · driver changed from 48 kHz`, the hover has the
  details) until the stream is next opened. The clock sources the driver offers are listed
  under the device, the one in use marked; choose among them in the driver's panel (Audio
  MIDI Setup on macOS).
- The top bar reads left to right: the rig shown (the rigs drop-down); where its daemon
  runs and how it is doing; the stream; and, fixed at the right, the key hints and the
  Settings gear:
  `pupu ▾ | remote: ac2pi-0ab1c6 · 96 kHz · 256 frames · CPU 43 % · DSP
  0 % · 0 xruns · 85 fps | untitled · unsaved changes`.
  - **Where the daemon runs:** `local` for the daemon on this computer, `remote: <host>`
    for one reached over the network, and just `remote` when the host is called what the
    rig is (rig *pupu* on host `pupu`: `remote · …`). A host reads by its name
    without the mDNS `.local` (`pupu`, never `pupu.local`, which would read as local), or
    as the address you typed until the rig's advert has been seen (in *Connect a rig…*, or
    by the browse for a rig whose link is down);
    the hover has the daemon's version and full address, which Settings › Connection
    also shows. A click opens Settings › Connection.
  - **The stimulus** is not in the top bar: it has the stimulus bar along the window's
    bottom edge ([Stimulus](#stimulus) has its states).
  - **Link trouble takes this part over:** `connecting to pupu…`, `remote: pupu · not
    responding`, `remote: pupu · syncing`,
    `remote: pupu · restoring the session`, `remote: pupu · has not authorized this app`,
    or the error and *retrying*.
  - **The audio I/O:** rate and period, *no audio I/O* with the key that opens it, or
    *audio stopped · reopening (attempt 3, next in 8 s)*; the device's name is in the
    hover.
  - While any rig held and answering reads its system time not corrected, a segment
    *system time not corrected* in the warning colour stands after the stream (after the
    link trouble while the rig shown is down), ahead of the session; its hover names each
    such rig and the reason (*pupu's system time unsynchronised*). It goes
    once every rig is corrected. A time not stated by the OS is no alarm and gets no note.
  - After the session come an autosave, a recording or a replay under way, and what the
    stimulus keys do next.
- How the rig holds up, in that line:
  `CPU 23 % · app CPU 41 % · DSP 14 % · 0 xruns · 14 Mbit/s · 30 fps`. **CPU** is the
  whole daemon host's use (every process, every core); with the daemon on another computer
  **app CPU** is this computer's, and with the daemon on this computer there is the single
  `CPU 23 %`; **DSP** is the busiest of the threads that must keep pace with the audio,
  since one saturated thread loses audio however idle the other cores are: ac2d's own audio
  callback (its share of each buffer period, not the whole JACK graph's load), the fan-out
  that hands every block on (busy time over wall time), the busiest measurement or
  recording job, or the fullest job queue (how much of the audio a job may hold back it
  holds: 2 s for a measurement, 10 s for a recording; a replay waits for its own jobs
  instead, so their queues are left out). From 70 % it turns the warning colour and names whose share it
  is (`DSP 82 % fan-out`, `… callback`, `… job`, `… job queue`); name and colour stay until
  the share falls under 65 %, so the line does not jump as it hovers around 70 %. **xruns**
  count since the stream opened. **overload**, last on the line, appears in the warning
  colour for 5 s after blocks were lost — audio a job did not take in time (its queue was
  full: it sees a gap and starts its averages again), or audio the capture ring dropped
  because the fan-out did not take it in time (every view sees the gap) — and only then.
  A late hand-off (one finished after the next was due: a slow pass, or a wake a whole
  cadence late) does not light it: the block still reached every job, so it is a sign of a
  busy hand-off, not a loss, and is only counted in the hover. A share past 999 % reads `>999`.
  The data rate is what this window receives from the daemon; **fps** is shown while live data arrives — at most 60 on a GPU and
  30 on a software renderer, since the app paces its own frames rather than wait for the
  display, which keeps it responsive with the screen off or unplugged. CPU past 85 %, DSP past
  70 %, a frame rate under a third of the data's and an xrun in the last 5 s show in the
  warning colour; the hover gives a line per host (`pupu (192.168.9.27): CPU 23 % · DSP 14 %
  callback`), each share under it in percent, mean over the last second and peak
  (`% mean/peak: callback 14/28 · fan-out 3/9 · job 6/40 · job queue 2`: a pass's peak is
  its time against its period or, for a job, against the audio it took in), what overload
  cost since audio opened (`0 xruns · 0 blocks lost · 0 late hand-offs`), and the app's
  host or *this window* with its own CPU, data rate, frame rate and longest gap. `ac2
  status` prints the same under AUDIO, as `load` and `lost`; its `lost` row also says how
  many of the blocks lost were dropped at capture (`17 blocks lost (5 at capture)`) and is marked
  `!` after an xrun or a block lost, not for late hand-offs alone. Under it come the breaks of the
  capture that neither count has (the device's frame count jumped, or its configuration changed),
  with the last one's time: `2 capture discontinuities since audio opened, the last at 4:01`; an
  xrun or a block dropped at capture is not counted there again. The `ac2d` row is what the daemon
  itself holds of the memory (`holds 142.0 MB of its own memory`, without what it shares with
  JACK; Linux only). Each number keeps a fixed width, so the words after it stay put as its digits
  change. A figure not known yet is left out, never shown as zero.
- When the line is wider than the room between the rig drop-down and the bar's right end,
  the whole line scrolls slowly leftwards through it and comes round again after a gap;
  resting the pointer on it holds it still, so any part can be read, hovered and clicked.
  A line that fits does not move. The rig drop-down and the stop never scroll; in a very
  narrow window the key hints give their room to the line.
- **Enter** opens; what is missing is said in words (*Pick the stimulus output: the output
  that feeds your speakers and the loopback*). A reference and a stimulus output are not
  needed to open: one USB mic alone meters SPL, spectrum and RTA (an input-only device
  opens capture-only). The reference is the loopback of the stimulus output, so a
  reference asks for its stimulus output. A transfer or a sweep needs two inputs (a sweep
  also an output), and its *New measurement* row and key say so on audio I/O without them;
  a transfer's reference is picked in its form from the captured inputs, so an external
  generator's or console's feed declared as an input serves too. Roles, kinds, pairs and mic names are remembered per rig and device
  (`ui.toml`); while a stream is open on the device, the page shows that stream's inputs and
  spare inputs, not the remembered ones.
  In a new session with no measurements yet, the stream opening brings up the **New
  measurement** chooser (as **Ctrl+M** does) once; a later open or reopen of the audio asks
  nothing: **Enter** on a kind opens its settings — the
  *Programme meter* row too, a form of what to meter (see [Programme pane](#programme-pane))
  — and **Esc** leaves the empty panes, which say how to come back to it.

The measurement dialogs pick inputs the same way: by name, with meters, **←/→**.

From the CLI, `ac2 stream edit` changes any setting of the open stream that `stream open`
sets, without typing the whole `stream open` again: `--device`, `--out-device`, `--in`,
`--outputs`, `--rate`, `--buffer`, `--loopback-out`/`--loopback-in` (or `--no-loopback`),
`--mic IN=NAME` (that input's mic; the other inputs keep theirs), `--link-offset`, and
`--spare-inputs N`, `--stimulus CH`, `--out-source CH`, `--remote-in RIG:IN` (each replacing
the whole set). The spare inputs, remote inputs, stimulus outputs and output sources can also
be added to or removed from: `--add-spare`/`--remove-spare` (a count, numbered after the ones
open; removing takes the last ones), `--add-remote-in`/`--remove-remote-in`,
`--add-stimulus`/`--remove-stimulus`, `--add-out-source`/`--remove-out-source`; a set is
given whole or edited, not both in one command. The backend is not edited: another backend is
another stream (`stream open`). Every option given goes into one reopen of the stream as it
is, so its other settings, the place of every input it keeps and what fed its spare ports
stay; outputs named with `--stimulus` or `--add-stimulus` are connected by that reopen, as at
`stream open`. A device named with `--device` replaces the capture device only, and
`--out-device` the playback device only.

An output opened as a source (**S** on its row in Audio I/O; from the CLI `--out-source 5,6`
on `stream open` or `stream edit`, for an output another app plays on) is captured as an
input carrying exactly the samples the stream writes to that output, at the same sample index
as the inputs: a transfer referenced to it measures everything after the
output, converters included. It never paces the stream (at least one input of the device is
still needed), is never the loopback input and has no input setup or calibration. Backends
whose input and output run on separate counters (two Core Audio devices) refuse it.
Loading a session over an open stream adds the outputs its measurements read as sources
(`out 6` the stream does not capture yet), never removing anything; an output the stream does
not open, its loopback output, or any output on a device whose inputs and outputs run on
separate callbacks stays *not captured*. The load says each one: `added out 2 as a source`,
`out 3 not captured: not an output of the stream`. A load while the audio is stopped, or one
whose reopen fails, says nothing of the outputs it adds: the stopped stream takes them into
the inputs it is being reopened with, and they are captured once the audio is back.

The delay of such a transfer holds the interface's own output and input latency as well as the
path. Where the audio backend states that latency, the delay is read out a second time with it
taken off: `delay 12.34 ms · 6.34 ms without stated device latency` in the list and the CLI, a
line under the delay on the transfer plot, and beside time zero of the live impulse response.
The latency is the backend's word, not a measurement. The first figure is what was measured and
what is inserted. It stands alone where nothing is stated, where the reference is an input (both
inputs hold the same latency), and between two rigs unless both state their latency and the
remote audio is placed on system time; then what is taken off is the latency of the rig that
plays.

An output source is named by its output everywhere an input is named: `out 6` on its own rig,
`ketunkolo out 6` on a rig that takes it as a remote input (*Add an input from another rig…*
lists the outputs the other rig opened as sources, `ketunkolo · out 6`). Every flag that takes
an input of the stream takes one by the same words: `--ref out6` (or `"out 6"`) on this rig,
`--ref pupu:out6` (or `"pupu out 6"`) for pupu's output taken as a remote input:

```sh
ac2 stream open --in 1-2 --outputs 6 --out-source 5,6
ac2 meas new tf --name "Rack L" --ref out5 --meas 1
ac2 meas new tf --name "Rack R" --ref ketunkolo:out6 --meas 6
```

In a list, an item that begins with `outN` or `out N` is always this rig's output:
`out2 pupu:3` is out 2 and pupu's input 3. A rig whose name begins so is named in double
quotes, as an item of its own in a comma list: `--meas '1,"out2 rack":3'` or
`'"out2 rack" in 3'`.

```sh
ac2 stream edit --outputs 6 --add-stimulus 5,6
ac2 stream edit --add-spare 2 --add-remote-in pupu:5 --add-remote-in pupu:6
ac2 stream edit --in 1-4 --loopback-out 3 --loopback-in 4
ac2 stream edit --remove-remote-in pupu:1 --remove-spare 1
```

The reply lists what changed, then the stream as `ac2 stream status` shows it:
`audio I/O reopened (epoch 14): the open stream with` / `outputs 6` /
`+ stimulus out 5, 6`, and ends `every average restarts` (with remote inputs: `; remote
inputs: clocks are measured again (about 40 s)`). An edit that leaves the stream as it is says
`the open stream has these settings already: nothing reopened` (a `--mic` given is still
set). The result is checked as `stream open` checks it, by the same code, with nothing sent
when refused: an output beyond the stream's (`output 7: the stream has 6 outputs
(--outputs)`), a loopback input not captured, outputs on a device without any. It is refused
too with no audio I/O open or a replay open, for something added that is there already or
removed that is not, for more spare inputs than the device opens and for a rig not paired. A
reopen stops every generator, so `stream edit` is refused, with nothing sent, while a
generator is armed or playing; the refusal names them (`main, sub are armed or playing: stop
them first (ac2 gen stop); stream edit reopens audio I/O, which stops every generator`). Stop
them with `ac2 gen stop` and edit again.

### Metering other JACK sources

To meter something else in the JACK graph (a player, a console's network feed, a bus of
another application) alongside the interface's inputs:

1. On the Audio I/O page set **Spare inputs** to how many you need (`ac2 stream open
   --backend jack --in 1-2 --spare-inputs 2` from the CLI) and open. `ac2 stream status`
   lists each spare with its port: `spare  in 19 · ac2:in_19`.
2. Connect the source to that port with your own JACK tools — qjackctl's graph,
   `jack_connect mpv:out_0 ac2:in_19`, a patchbay, WirePlumber rules. Disconnect nothing:
   a JACK output can feed any number of inputs, so the source keeps playing where it did.
3. Declare the input's kind (**L** line, **A** digital) and pair two spares for a stereo
   source; every meter (PPM, true peak, loudness, goniometer, spectrum, SPL) then works on it.

ac2 never connects a spare input itself, with one exception: when the daemon reopens the
audio I/O on its own (a spare added, a device change), it reads what fed the spare ports
and connects it again to the new ones. After the JACK server or the daemon restarts that
reading is gone; keep such routes in a patchbay (qjackctl's, or a WirePlumber rule) if they
must come back by themselves.

### Input meters

While a stream is open, the top of the left-hand list shows **Inputs**, one meter per
captured input. Each bar reads what the [Programme pane](#programme-pane)'s bar of that
input reads in the rig's ballistic, the number beside it is that reading with its unit, and
the tick is its flying peak; the bar is green, yellow within 6 dB of full scale, red while
*CLIP* is up. The header says what the bars read: *true peak · max since R*, *Type I · max
since R*; under a loudness ballistic the inputs read their true peak (loudness is a
source's, metered in the Programme pane), so the header says *true peak*. The meters run
whether or not anything measures, sweeps included. Each row is named, not numbered:
the mic's name, else the backend's channel name, else *Input N*; then its role or kind
(*reference*, *mic*, *line*, *digital*); then the input number when the name lacks it —
*MM1 34804 · 90° · mic (in 1)*, *loopback · reference (in 2)*, *Main L · line (in 3)*,
*AES 1 · digital (in 5)*. A named mic's row says which curve is in use, or why none (*curve
off*, *curve not chosen*, *no curve stored*, *90° not stored*). A line or digital input's
label names its line calibration when it has one: *Vox · line (in 5) · dBu · full scale
+13.0 dBu · 3 h ago*. A pair is one row — both names, or the pair's name — with a bar line
per side marked **L** and **R**: *Main L + Main R · line · pair (in 3, 4)*, *Stereo bus ·
digital · pair (in 5, 6)*. A **REF** / **MEAS** mark shows what the running sweep, else the
selected measurement, uses.

The list starts folded to its title line, which counts the inputs it hides (*Inputs (10)*).
The arrow before **Inputs**, or the palette's *Fold/unfold inputs*, unfolds it and folds it
again. The fold is this app's, kept in `ui.toml` across restarts.

Under the bars, a line per side (marked **L** / **R** on a pair) with its max since the
reset, then, under Type I, Type II or VU, a line per side with this frame's true peak:

```
Inputs  true peak · max since R
Main · digital · pair (in 3, 4)
L ▮▮▮▮▮▮▮──────────  −50.6 dBTP
R ▮▮▮▮▮▮▮▮─────────  −48.6 dBTP
L max     −45.7 dBTP     1 over
R max     −42.2 dBTP
  correlation +0.31
```

Each number is on the input's own scale: dBFS (dBTP for true peak), dBu after a line
calibration, dB SPL on a calibrated mic; a true peak stays in dBTP. *CLIP* shows at the end
of the reading and *2 overs* at the end of the max line when there are any; they turn red
then. A row that cannot read the rig's ballistic says why on a last line (*true peak shown ·
VU needs a line calibration*). Every field keeps its place and width whatever it reads (a
fixed-width font, numbers right-aligned, the overs and CLIP places kept when blank), and a
row shows *—* in each place until the daemon's first levels frame, so only the bars move. A
pair's row ends with its correlation, *correlation +0.87*, red when negative, *right quiet*
when a side is under the gate, *—* before the first value (see
[Programme pane](#programme-pane)). A remote input's row (another rig's input) shows that
rig's own meters as it sends them: its reading, true peak, max and overs, counted since a
reset on that rig and against its threshold, so **R** here leaves them; the last line says
whose they are and what the value reads, *ketunkolo: true peak · ketunkolo's max / overs*
(true peak where that rig's choice is VU and the input has no line calibration, or a loudness
window), in that rig's units (*dBu* on its calibrated line input, as it shows there). When
no levels came from that rig for a second every field is blank, overs and CLIP too, with no
unit, and the line says why: *no level from ketunkolo: link down* (or *no stream open there*,
*input not captured there*, *no levels for 1 s*). The row shows the other rig's meters, so it
is live even while that input's audio is not arriving here: a gap in the audio shows on the
measurement or recording that uses it, not on this row. Two mics make a pair as two line inputs do; what their
correlation means depends on how they are set up (a coincident XY pair reads high, a spaced
AB pair low), and ac2 draws no conclusion from it.

A click picks a row (outlined); then **R** clears its max, overs and loudness (a pair: both
sides, and the pair's loudness), **Shift+R** those of every input. Only those two keys go to
the row: every other key keeps what it does in the focused pane (**G** still steps its view,
**S** starts and stops its measurement), and the pane's hint line lists the row's two keys
first. Drag a row onto a pane to
meter it big there, in a [Programme pane](#programme-pane) (a pair opens on its goniometer;
**G** steps to its meters). Tab, a click on a pane or on a list row leaves the pick.

### Programme pane

A pane that meters inputs rather than a measurement: a pair, or up to eight inputs side by
side. It has two views, which **G** / **Shift+G** step on a pair's pane: **Meters** (the
bars and the loudness plate) and **Goniometer** (the pair's picture and its correlation).
A pair opens as two panes, its goniometer on the left and its meters on the right, as on a
hardware meter; **W** gives either the window. A pane without a pair has its meters only:
**G** there says *Programme: the goniometer needs a pair*. The **Ctrl+M** chooser's *Programme meter* row opens the **New programme meter** form,
laid out and keyed like the measurement forms (**↑/↓** field, **←/→** choose, **Enter**,
**Esc** closes and changes nothing):

- **What to meter** — *Meter*: one of the stream's pairs, or *inputs side by side*; the
  inputs are the dialog's last rows, *Input 1* … *Input 8* (without pairs *Input 1* is here), each an input by name with its meter (a pair shows both sides'
  meters). An input is named once; **←** past the first input leaves a row *none*, and an
  empty row after the last waits for the next input. Mics are offered too: they show
  levels, no loudness. Switching from a pair to inputs starts with its two sides. The rows
  name inputs, not bars: under a loudness ballistic the pane's bars follow from them by
  source (below).
- **How it reads · Whose: the rig — all clients** — *Programme meters read*, *Loudness
  target*, *Correlation window*, *An over is above* and *Correlation gate*, as on Settings ›
  Rig monitor. They are the rig's, so every app on it reads the same bar: a value changed
  here goes out on **Enter** as one `levels.set` of only what was changed, and **Esc** sends
  nothing.
- **Display · Whose: this app** — *Ember decay*, the goniometer's fade, and *Ember glow*, how
  bright its points land: the same settings as Settings › Display, kept by **Enter** and left
  alone by **Esc**.

**Enter** opens the meters beside the focused one (never in place of it), and for a pair
its goniometer pane on their left; the meters take the focus, and one **Ctrl+Z** takes
both away. With room for one pane only, the meters open alone and a toast says *no room for
the goniometer pane: G turns this pane to it*. A stream with no inputs lists the row with
*no inputs in the stream to meter*. Palette *Edit measurement…* on a focused Programme pane says *a Programme
pane meters the Inputs row dropped on it: drag an input or a pair here*.

The quicker route: drag a row of the Inputs list onto a pane. In the middle it turns that
pane into meters of the row (a pair: its goniometer; an input: its meters); on an edge it
splits the pane and the new half meters it. The layout keeps each pane, its view and
what it meters; a stream without those inputs shows it empty with *inputs 3+4 not in this
stream*. A Programme pane with nothing to meter reads *nothing picked — drag an input or a
pair of the Inputs list here*. A layout the app kept before the views opens a pair's pane
as its meters: **G** brings the goniometer.

The title starts with what the bars read, then the target under a loudness ballistic, the
pair and the correlator's window: *true peak · Main · 1 s*, *Short loudness · target −23 LUFS
· Main · 1 s*; the goniometer's reads *goniometer · Main · 1 s*. Under a peak ballistic
each input is a bar over the 60 dB under its full scale, with ticks in the unit its number
reads (inputs of different units or sensitivities each have their own scale), green, yellow
from 6 dB under full scale, red when it clips, with a flying peak that holds 1 s and then falls 20 dB/s.
Under each bar: the reading on the input's own scale (dBTP for true peak, dBFS for the other
ballistics; dBu after a [line calibration](#calibrating-a-line-input); dB SPL on a calibrated
mic, of the peak pressure as the SPL meter's peaks: a sine reads 3 dB over its RMS level), the true peak in dBTP (not repeated when the bar already reads it), the max since the
last reset in the reading's unit, overs and CLIP. Each readout has its place under the bar —
the numbers right-aligned, *max* and the overs on the left, *CLIP* on the right — so none
shifts as the value changes.

- **Ballistics** (the rig's, Settings › Rig monitor › *Programme meters read*, or `ac2
  levels set --ballistic`): **true peak** (the default — sample peak through 4×
  oversampling, ITU-R BS.1770 Annex 2: what a converter or a link will see), **Type I**
  (IEC 60268-10 quasi-peak, 5 ms integration, 20 dB return in 1.7 s: the Nordic and DIN
  meters), **Type II** (10 ms, 24 dB in 2.8 s: the BBC and EBU meters), **VU** (IEC
  60268-17, 300 ms; 0 VU = +4 dBu, so only a calibrated line input reads it — any other bar
  reads true peak and says *true peak shown · VU needs a line calibration*), **Mom
  loudness** and **Short loudness** (below). The ballistics follow the standards' burst
  responses, checked against their published tables, but ac2 is not a type-approved meter:
  for a broadcast delivery that must be measured on one, use it.
- **Loudness bars** (*Mom loudness*: BS.1770 momentary loudness, 400 ms; *Short loudness*:
  short-term, 3 s; both in LUFS, by EBU Tech 3341). The pane then has two blocks, each with
  its scale on its left: the **true-peak block** first, a bar per input the pane names (its
  scale headed *dBTP*, unheaded when a calibrated bar is among them), then the **LUFS block**, a bar per source (headed *LUFS*). A
  loudness bar meters a **source**, not an input: a line or digital pair reads one bar, both
  channels summed; an unpaired line or digital input reads its own, named with *mono*
  (BS.1770 weighs one channel 1, so a mono signal on one input reads 3 LU below the same
  signal on both inputs of a pair). A pair pane reads *Main L*, *Main R* | *Main*; an Inputs
  pane of *1, 5, 2* with *1+2* a pair reads *Input 1*, *Input 5*, *Input 2* | *Main*, *Input 5
  mono*. The LUFS bar spans **target −18 … target +9 LU** (the EBU +9 scale),
  labelled in LUFS every 3 LU on a tall bar, else every 9 LU; the target's own tick reads
  *target −23*, and a dashed line across the bar marks it. Below the target the bar is the
  level green, above it a lighter green (no yellow or red: a programme on target reads above
  it half the time). Two short ticks at the bar's edges mark the **max since the reset**
  (none before the first window, none off the scale); there is no flying peak. Under the
  bar: the reading (*−23.1 LUFS*, — until a window lies wholly after the start) and *max
  −20.1 LUFS*; each input's overs and CLIP are under its own true-peak bar. A reading under
  the scale's foot leaves the bar empty, so a small triangle at its foot and a row *below
  −41* (the foot in LUFS) say so; the row's place is kept on every LUFS bar. An input
  without a source — a mic (a LUFS figure on a mic would follow its preamp gain), a pair
  side whose partner the stream does not capture, any input at a rate other than 44.1 …
  192 kHz in multiples of 100 Hz — has its true-peak bar only and says why on its last
  row: *true peak shown · no loudness on a mic input*, *true peak shown · loudness: Main R
  (input 4) not captured*, *true peak shown · loudness needs a rate of 44.1 to 192 kHz, a
  multiple of 100 Hz*. A pane of mics only (a mic pair too) reads true peak, titled so: no
  LUFS block and no plate.
- **Loudness target** (the rig's, Settings › Rig monitor › *Loudness target*, or `ac2 levels
  set --loudness-target`): −23 LUFS by default (EBU R128), −36 … −5 LUFS in 1 LU steps
  (streaming services often use −14 or −16). It is the rig's because it colours the bars:
  two apps on one rig light the same programme alike. ac2 has no relative (LU) readout; the
  numbers stay absolute.
- **Overs**: a frame whose true peak passes the rig's threshold (*An over is above*, 0 dBTP
  by default; −1 dBTP is the R128 practice) counts one, and the next only after the level fell
  1 dB below it — a sustained over is one, not hundreds. **R** clears the max, overs and
  loudness.
- **Correlation** (a pair): −1 … +1 over the rig's window (0.3 s or 1 s, *Correlation
  window*), in a strip under the bars and under the goniometer. Negative turns red: a sub or a mono fill fed the sum will
  cancel. When a side is under the rig's gate (−60 dBFS RMS by default, *Correlation gate*)
  the chip says *left quiet*, *right quiet* or *both quiet* instead of a number: a dead channel must not
  read 0 and pass for wide stereo.
- **Goniometer** (a pair's Goniometer view): a square as large as the pane allows, centred,
  with the correlation under it; left up-left, right up-right, mono on the vertical, out of
  phase on the horizontal. Each point lands bright and cools from white through yellow,
  orange and red to grey: **Settings › Display › Ember decay**, or the same row on the
  programme meter form, sets how long (0.1 … 2 s, 0.4 s by default; ←/→ step 0.1 s), and
  every point keeps its whole fade. **Ember glow**, beside it, sets how hot a point lands:
  ×0.5 … ×4 of its level's brightness (×1 by default; ←/→ step ×0.5, ×0.75, ×1, ×1.5, ×2,
  ×3, ×4). A hotter glow lands brighter, stays white longer and fades to grey later, which
  lifts sparse or quiet material; a cooler one lands already orange and keeps a dense
  programme from washing the square out. The picture is auto-gained by the daemon; its frame says nothing
  about level — read the bars for that.
- **The loudness plate** (ITU-R BS.1770 / EBU R128, by EBU Tech 3341 and 3342): a pane whose
  inputs make exactly one source — a pair, one line input, one side of a pair, or such a
  source beside mics — has a plate of that source's loudness, whatever the ballistic. Top
  down: the source's name; **Int … LUFS**, the integrated loudness since the last reset,
  large (*waiting for programme* under it until enough programme passed its gate); *Mom* and
  *Short* in LUFS; *max Mom* and *max Short* since the reset; *LRA … LU*, the loudness range
  (*waiting*, then *settling* for its first minute) and *TP max … dBTP*, the highest true
  peak; then *since 20:14 · R resets*. Nothing on it moves as values change (tabular
  digits in fixed cells). It shows on the Meters view only. The pane docks it so it covers
  nothing and fills its room: beside the bars at the right edge, its text as large as fits
  (up to 3×, so it reads across a room), else above them at the theme's size, else with
  the since line, the maxima, the range and peak and then the live values dropped in that
  order, else not at all. It is a [plate](#moving-the-plates-and-their-text-size): drag it
  or its corner grip and it floats where it stands at the size it was drawn (the bars take
  its room back), then the grip scales its text 0.75× … 3×; double-click docks it again; a
  move or a size is one **Ctrl+Z** step, and a floating plate's place and size are kept
  with the pane. A pane of several sources (two
  pairs, a pair and a line input), or of none, has no plate: its bars read each source.
  **R** resets the integrated loudness, LRA, the maxima and TP max with the max and overs;
  a pair restarts when either side's row is reset. ac2 is not an EBU Mode meter: no
  relative scale (LU re the target), no Int bar and no pause. `ac2 levels` prints the same
  figures.

**T** steps the pane as every pane (`Programme: no grid or target label`, then `Programme: no
grid, target label, scale or loudness plate`, `Programme: grid, target label, scale and
loudness plate`): the second step takes the bars' grid lines and the target's label, the
third also the scales' numbers and the loudness plate wherever it sits, and a docked
plate's room goes to the bars. The bars, their text, the target line, the max ticks and
the chip stay at every step, and the scales keep their width. On the Goniometer view the
second step takes the grid and the third the **L** / **R** labels; the picture and the chip
stay. **W** makes
the pane the stage view, **R** / **Shift+R** reset as on the Inputs list. The daemon meters
every input whether a pane shows it or not; the pane draws only while it is on screen.

## Reference wiring and loopback

A transfer function divides what the microphone hears by what you sent. "What you sent" is
the **reference** input: the stimulus, taken electrically from the output that feeds the
system and looped back into an input of the same interface. Both inputs share one clock, so
the comparison is exact whatever the output side does.

```
out 1 ──┬──► processor / amp / speaker ··· mic ──► in 2   (measurement)
        └──► loopback cable ─────────────────────► in 1   (reference)
```

Without signal on the reference the transfer pane shows **NO REFERENCE**, with a detail:

| Situation | Detail shown |
|---|---|
| this app's stimulus off | `stimulus off: Space arms, Enter starts it` |
| armed by this app and silent | `stimulus armed: Enter starts it` |
| on the sweep view (where Space arms a sweep) | `stimulus off: arm it from a transfer pane` |
| a generator playing on the loopback output (this app's or another client's), or an arm or stop on its way | `reference silent: check the loopback cable` |
| this app's generator playing, but not on the output the reference records | `the stimulus plays on out 6, not out 5` |
| the reference an own output or another rig's channel, with nothing on it while the stimulus plays | `reference silent: no signal on out 5` |

When the programme pauses, the curve stays: what was measured is still worth reading. Once
the pause is longer than the averages span (about 4 s with the default depth; the gaps
between words or beats never count) the curve is dimmed and its legend row says how old it
is, *STALE 12 s*. When sound returns, each part of the curve stays dimmed until its average
holds nothing from before the pause. The highs are new within a fraction of a second, the
lows after two or three seconds more: the row says where, *STALE 14 s below 350 Hz*, a dashed
line marks the edge (parts within a second of one age are one part), and the cursor's row says
the age at a stale frequency. The impulse response is old or new as a whole. A curve that is late or without audio says only that; a
stopped one also says what was stale when it stopped, *stale 12 s at capture*. A spectrum or
RTA level filtered through a stale transfer curve, live or stored, names that part in its
legend row the same way, and so does the curve of an EQ whose response section was measured
stale. Stopping ac2's own generator is no pause: it restarts the averages.

A **new** transfer, sweep, level-steps or dynamics measurement whose reference is an own
output (*out 5*, opened as a source) starts with exactly that output in its generator
settings, so the bar plays what the reference records. With an input as the reference again,
the dialog's outputs are the ones from before. Outputs you pick after the reference stay as
picked; a measurement that exists keeps its own.

With a loopback that also returns the generator's own output (the **R** and **S** roles,
`stream open --loopback-out 1 --loopback-in 1` from the CLI), the daemon continuously
checks output → input timing and warns about dropped or repeated output samples.
It does so on ac2's own noise and dynamics programme. A sweep fills too little of the band at a
time to time the loopback, so while ac2 plays one on that output nothing is measured: `ac2
timing` reads *not measured while a sweep plays*, the offset and the drift from before it named
as such, and the clock line of `ac2 status` says the same. The first noise or programme after
the sweep is compared with the offset from before, so a jump or a lost loopback under the sweep
is told then. A slip of only a few samples under a long sweep can go unreported, or show as a
small clock drift (about 2 ppm) for some seconds of noise. A rig that has only played sweeps
has no timing or drift figure.

A measurement works with any signal, not only ac2's generator: programme material fed to the
reference input measures the same way (coherence then shows which frequencies the music
covered).

## Stimulus

The generator plays pink, periodic pink, white noise or a sine. Everything about it sits in
the **stimulus bar**, one row along the window's bottom edge, and it is hard to start by
accident:

- **arm** (`Space`) and **fire** (`Enter`) are separate steps; the keys that start it also
  stop it: while it plays (or a fire is on its way) **Space** or **Enter** stops it, and
  while it is armed **Space** disarms it (with a sweep or dynamics run armed, Space on a
  live view arms the bar's own stimulus in its place). While a stop is on its way, Enter does
  nothing and Space sends the stop again for as long as the daemon says it plays, so a key
  pressed twice or held after a stop never arms or fires again. During a
  sweep or dynamics run Space and Enter do nothing either, so a second Enter never discards
  the run; **Esc** stops it and discards it, but for the levels finished of a sweep of several
  and the steps finished of a level-steps run, which are kept. **Esc** stops (with a window open, Esc first closes it),
  **Shift+Esc** stops from anywhere, from any client, and with several rigs held it stops
  every rig's stimulus, not only the one shown. Connected, Esc and Shift+Esc always send
  the stop, even when the bar shows nothing armed (before the rig's state arrives, or
  while it lags); a stop of nothing says nothing;
- the **level** starts at −50 dBFS (or the rig's max level, if that is lower) and nothing
  asks for it before the first arm: the bar always shows what Space would play, at what
  level and where;
- each measurement has a generator of its own, and several play at once on outputs of
  their own (an output has one generator, never a sum: one playing on an output refuses
  another there, naming whose it is). **Arming** reserves the outputs and outlives the client
  that armed it; a **fired** generator plays only while the client that fired it is alive
  (a refreshed lease): if that client disappears the daemon fades it back to armed within
  1.5 s. The one exception is a generator fired detached (`ac2 gen fire M --detach`);
- the rig's [max level](#max-level) caps it;
- closing a rig or quitting the app stops and releases what each rig holds, all at once;
  loading a session or restarting the daemon comes up disarmed.

### A measurement keeps its stimulus

A transfer, spectrum, RTA or SPL measurement keeps the stimulus it is measured with (signal,
band, level and outputs) as one of its settings, stored in the session like the rest. A
sweep, dynamics or level-steps measurement plays its own and keeps none: with its pane
focused the bar names it and shows what its run plays: before, during and after a run, whoever
armed it.

- The bar shows the generator of the focused pane's measurement (of the row chosen in the
  list, when the pane draws that one compared), else of the selected one, and names it before the signal, in a cell of fixed width (a longer name ends in `…`,
  its hover the whole name), so the fields after it never move. An edit in the bar is stored with that
  measurement, with no message (the bar shows it); if the daemon refuses it, a warning says why and the bar shows what the
  measurement still holds. **Space** arms exactly what the bar shows.
- A measurement that keeps **no stimulus yet** shows the defaults of Settings › Audio I/O (the
  bar says `<name> · defaults`). Its first edit in the bar, or Space, stores them with it; the
  defaults stay as they are.
- With no measurement focused or selected, the bar shows the generator's own settings, which
  the app remembers per rig, apart from the defaults and from every measurement's.
- A stored stimulus is never changed for you: a level above the
  [max level](#max-level), or a sine or band past half the stream's rate, makes
  Space refuse it with a warning, and you change it in the bar.
- **Armed or playing**, the bar still follows focus: each measurement has its own
  generator, and several play at once on outputs of their own. A change in the bar is
  stored with the measurement shown, and the daemon applies it to its generator at once,
  whoever armed it. Space and Enter act on the generator shown alone, whichever client
  armed it; the others play on. A sweep or dynamics run set up and ended gives back the bar
  it found. With several rigs held, each rig's bar keeps its own.

`ac2 meas new … --stim pink --stim-level -30dbfs --stim-out 1,2` and `ac2 meas set … --stim
…` store one (level and outputs are required: there is no default level; a sine,
`--stim sine --stim-freq 1khz`, is stored with its bin lock on unless `--stim-as-typed`);
`ac2 meas set … --no-stim` clears it.

### Generators by measurement from the command line

`ac2 gen` plays a measurement's generator by its name, beside whatever else plays:

- `ac2 gen arm M` arms it (its stored stimulus, or a sweep or dynamics measurement's run),
  says the signal, level and outputs, and returns: the generator stays armed with its
  outputs reserved until stopped. If the outputs still fade out of a generator that just
  left them, it says it waits for the fade.
- `ac2 gen fire M` fires it (arming it first) and holds the foreground: Enter holds it
  (armed, silent) and fires it again; Esc, q or Ctrl-C stop it. With `--for 10s` or
  `--until-stopped` no keys are read: it ends on the time, a signal (Ctrl-C, SIGTERM),
  `ac2 gen stop` from anywhere or a lost lease. Only its own generator stops; every other
  plays on. A fired generator needs its client alive: if the `ac2` process is killed or its
  connection is lost, the daemon fades the generator back to armed.
- `ac2 gen fire M --detach` returns at once and leaves the generator playing with no client
  attached: with `--for` the daemon stops it at that time, without it plays **until
  stopped** (`ac2 gen stop M`, the app's chip, a stream closing or reopening, a session
  load). It still plays under the max level, its outputs and the output limit; a restart of
  the daemon never resumes it.
- `ac2 gen run M` arms it and fires it from the keyboard: Enter fires and holds in turn;
  Esc, q or Ctrl-C stop that generator only and leave the others as they are.
- `ac2 gen stop` stops every generator (and a loopback detection's burst);
  `ac2 gen stop A B` stops only those measurements' generators and says which; a
  measurement with nothing armed is said as such.
- `ac2 gen list` shows each armed or firing generator: whose (the measurement, or the
  ad-hoc generator of `ac2 gen pink | sine | …`), what it plays (a sine as played, with its
  bin-lock word; `sweep run`, `dynamics run`), level, outputs and armed or firing (detached,
  with the time left); `--json` gives the generator state's `generators` and `leases` as they
  are.

A sweep or dynamics measurement's generator plays only its run: `gen fire` and `gen run`
refuse it and name `ac2 sweep run M` or `ac2 dynamics run M`. The tone and the edges of a
transfer measurement follow the generator that owns the loopback's output.

### The stimulus bar

Left to right, for the rig shown (its name first when the app holds several rigs):

| Item | Shows | Mouse | Keys |
|---|---|---|---|
| **badge** | the state, below | a click does what Space would now: arm, disarm or stop; it never fires | Space |
| **signal** | *Pink*, *Periodic pink*, *White* or *Sine*; *Sweep* for a sweep measurement, *Sweep · no sweep measurement* on a sweep view without one | a click opens the list, its cursor on the current signal; under a resting pointer no other row lights, and once the pointer moves over a row the cursor goes to it (the outputs list too) | **0** opens it; **↑/↓** and **Enter** pick |
| second field | a sine's frequency (`997 Hz`); a noise's band (`full band`, `100 Hz–10 kHz`); periodic pink's period (`65536 samples · 1.37 s`); a sweep's range · duration × repeats | a click types it; the wheel steps a sine's frequency by third octaves and doubles or halves a period | typed as in every frequency field (`997`, `1k`); a band as `100-10k`, `100-`, `-10k` or `full` |
| **− level +** | `−50.0 dBFS`, then `max −10.0 dBFS`; + is greyed at the max | − and + step 1 dB; a click on the level types it (its hover and the key hint's say *L or click: type a level*); the wheel steps it | **L** types it; **↓/↑** step 1 dB from anywhere |
| **outputs** | `out 1, 2`, or the outputs' names | a click opens the list: a tick per output, the last one stays ticked; on JACK each row says *stimulus output*, *loopback* or, weak, *not connected at open* (ticking one is allowed; it plays into nothing until the stream is opened with it) | — |
| running time | `0:42` while it sounds; during a run its step and time left | — | — |

After the fields, a chip per other generator of the rig shown that is armed or playing:
its measurement's name, state and level (**▶ Main R −30.0 dBFS** playing, red; *Sub armed
−40.0 dBFS* armed, amber; an ad-hoc generator, started from the bar with no measurement or
by `ac2 gen arm`, reads `ad-hoc generator`). A click on a chip shows its measurement (its
pane if one is on screen, else its row in the list); its **■** stops that generator alone.
An ad-hoc generator's chip has no measurement to show: only its ■ acts. On a narrow bar the
chips collapse into one `+N`, whose hover names them; it takes no click. In the outputs
list an output another generator plays on is greyed, its hover naming the owner, and a
click on it does nothing. In the measurement list the row of a measurement whose generator
is armed is amber, playing red; a measurement only listening is plain.

At the right end, dim, what the keys do now (`Space arms`, `Space disarms`,
`Space or Enter stops`, `Esc stops (and discards it)`, of a level-steps run
`Esc stops (keeps the finished steps)`, of a sweep of several levels
`Esc stops (keeps the finished levels)`), a chip per background rig whose
stimulus is armed or playing (**▶ kettu −24 dBFS** playing, *kettu armed −24 dBFS* armed),
while armed **▶ Fire: Enter** (amber, as
armed is; a click plays what is armed: the mouse's fire is here, far from the badge, so a
double click on the badge never arms and plays, and a gap keeps it apart from Stop) and
**■ Stop stimulus: Shift+Esc** (red; a click stops) while anything is armed or playing.

A level is in dBFS where 0 dBFS is a full-scale sine, so a sine at −20 dBFS peaks 20 dB below
full scale; noise has the RMS of that sine.

| State | Badge | Edge along the bar's top |
|---|---|---|
| off | `STIM OFF` | none |
| arming | `ARMING…` | none |
| armed | **ARMED**, amber, filled | amber |
| fire requested | `FIRE…` | red |
| playing | **▶ FIRING**, red, filled | red |
| stopping | `STOPPING…` (also while the daemon still says it plays, until its next state arrives) | none |
| no audio I/O open | `NO STREAM` | none |
| no rig answers | `NOT CONNECTED` | none |

What the daemon reports decides what the bar says. From Enter to the daemon's first report
the bar says `FIRE…`; once the daemon reports the generator playing it says **▶ FIRING**,
whether or not the answer to the Enter came. An Enter whose answer never came (a slow or
broken link) and which no report shows done reads *not confirmed: stimulus fired: …* or *not
confirmed: run started: …*; a run's stays in the pane's title. The
words go as soon as the daemon reports the generator playing or lists the run. A stop waits
for no answer: it goes out at once, also right behind an Enter.

A generator another client armed is shown like any other: Space disarms or stops it and
Enter fires it (the app takes a lease of its own first if it holds none). **Esc** stops
every generator of the rig shown, **Shift+Esc** every generator of every rig held; the
badge's stop, Space and Enter stop only the one shown. A run starts beside the generators
playing and its end stops only its own; a second Space or Enter never discards a run that plays.

A typed field takes the keys until **Enter** applies it or **Esc** leaves it unchanged:
there Space is a character, Enter never fires and Esc stops nothing. A value the generator
cannot play (a level above the max level or below −90 dBFS, a frequency or a band corner
at or above half the sample rate, a band whose low corner is not below its high one) is
refused in words under the field. A sine or band set with no audio I/O open, or remembered
from another sample rate, that the stream's rate cannot carry falls back to 1 kHz or the
full band when the stream opens, and a warning says so once; armed or playing, nothing
changes under it: the warning says so and the fallback waits until it stops. Changed while armed or
playing, a field takes effect at once, and the daemon fades across a change of signal,
band or outputs. The level steps (−/+, **↓/↑**, the wheel; the wheel raises at most 1 dB per tenth of a
second however fast or long it is turned, and lowers as far as it is turned) only change the generator's
own level: not with no rig connected, a run playing
or the sweep view showing its measurement's level; each says why. A sweep of several
levels, or a level-steps run, shows its list of levels in the level field as its dialog
writes it (`−30.0, −20.0, −10.0 dBFS`), read-only: its dialog edits them. A max level lowered
while armed or playing brings the level down at once; idle, the lowered level is what the
rig remembers.

While the bar shows a run of any kind (a sweep, dynamics or level steps), armed or playing,
nothing in it can be changed: it shows what Enter plays, and every field's hover and every key
that would change one says *locked while a run is armed or plays: Esc stops it, then edit the
measurement*. Noise or a sine playing beside another client's run can be changed as ever.
When the set-up ends (a stop, an arm refused, the link lost or found again, the daemon
restarted) the generator has its own level and outputs back; a run already playing that
the daemon still lists as this app's is followed on after the link comes back. A
measurement edited (here or by another client) or deleted between Space and Enter disarms
its set-up (*Sweep 1 changed: arm it again*), so Enter plays what the bar shows (an edit
by another client landing in the instant between the last update and Enter is not caught
yet).

While this app's own signal is armed or playing, the daemon's settings are the bar's: a change is sent at once and builds
on the one before (quick steps are never lost); a change refused (or one the daemon took
behind a refused one) leaves the bar, and the next step, on what the daemon then plays, as
soon as no other change is on its way; a change made while the fire is on its way is sent
once it lands. When the daemon disarms by itself (the max level brought below
the armed level, or the stimulus taken over) the app is idle too and says why (*the
stimulus was disarmed: the max level −60.0 dBFS is below its level*), so neither Enter nor
a level step arms anything without Space; a sweep armed replaces a
dynamics set-up and the other way round.
A rig with nothing remembered starts at pink, full band, −50 dBFS (or its max level). With a window open the bar takes no click. The narrower the
window, the less the bar says: the key hint goes first, then the outputs' names give way
to their numbers, then a noise's band; the badge, the signal, a sine's frequency and the
level always stay. The stage view draws nothing of the generator: no bar (a field or menu of
the bar open when it comes closes), and **L**, **0**, the outputs-menu command and the
level arrows do nothing there (no menu, prompt or toast, and the level stays: it is not
shown there); nor does Enter, and Space never arms there (the generator they act on is not
shown there), but Space stops that generator while it is armed or plays, as anywhere, and
Esc and Shift+Esc stop as anywhere.

With no measurement shown, the signal chosen, with its level (and the sine's frequency and bin lock, or the noise's
period and band), is remembered per rig in `ui.toml` (`[stimulus."<rig id>"]`, the rig's own
generator's signal as the wire spells it), the outputs per device: at once while nothing
is armed, and while armed or playing once the daemon shows the change taken, so a refused
level is never remembered. The defaults
of **Settings › Audio I/O** are kept beside them (`[stimulus_defaults."<rig id>"]`,
`[default_outputs]`, `[default_inputs]`).

**Bin lock.** Beside a sine's frequency the bar shows its **bin lock**; click it (or run
*Lock sine to FFT bins* from the palette or a spectrum pane's right-click menu) to turn it
on or off. It is kept with the measurement the sine is played for, and is on for a new
one. Locked, the daemon plays the sine on the nearest bin of the **shortest FFT among the
rig's running spectrum measurements** (for a multi-resolution spectrum its longest
window), whatever pane is focused. Every FFT length is a power of two, so a bin of the
shortest FFT is a bin of every longer one at the same sample rate: the sine is on a bin of
all the running spectra at once. On a bin the sine has a whole number of periods in the
window: a rectangular window, which can read a sine nowhere else, reads it, and with any
window none of the fundamental leaks into the harmonics
([Harmonics of a sine](#harmonics-of-a-sine)). While it plays, the daemon moves it again
when a spectrum starts, stops or changes its resolution: in place, without a fade or a
level step, by less than a bin. The bar then reads the frequency played and the lock's
state:

| bar | what it means |
|---|---|
| `1000.49 Hz · on bin` | on a bin of every running spectrum; the hover says what was typed and which FFT (`typed 1000 Hz; nearest bin of the 65536 pt FFT at 96 kHz`) |
| `1000.49 Hz · on bin? can't tell — no loopback` | on the bin, but no loopback shows whether the inputs run on the output's clock (`drift not judged yet`: not for long enough) |
| `1000 Hz · bin lock does not apply: input on another clock` | every running spectrum reads an input on another clock (or another rig's): a bin of the output is none of theirs; the hover names each spectrum read between bins |
| `1000 Hz · bin lock does not apply: fitted frequency kept off the bin (another clock or a moving acoustic path)` | the spectrum's fit kept finding the sine beside the bin it was put on: its input runs on another clock, or the path to the mic changes length (a draught, a moving mic); played as typed until the sine is fired again |
| `1000 Hz · no spectrum running, played as typed` | nothing to lock to |
| `1000 Hz · played as typed · spectra keep their own sine` | every running spectrum is measured with its own sine, its lock off: none is locked to |
| `1000 Hz · as typed` | the lock off: the sine plays as typed and never moves |

Before it fires the bar shows the frequency typed and `bin lock on` or `as typed`.

### What Space and Enter start

| Focused view | Space | Enter |
|---|---|---|
| transfer, spectrum / RTA (spectrograph included), IR, SPL | arms what the stimulus bar shows: its signal at its level on its outputs | plays it |
| sweep (the **Sweep / distortion** pane focused) | arms a **run of the selected sweep measurement** with its settings (outputs, level, length, range, repeats, silence after, reference); with no sweep measurement yet, opens the dialog that makes one | plays it |

Armed, Space disarms on every view, but for a sweep or dynamics run armed and Space pressed
on a live view: that arms the bar's own stimulus in the run's place. The next Space arms
what the focused view plays. The
stimulus bar says what the keys will do (`Space arms`, `Space disarms` beside **▶ Fire:
Enter**), the
hover of that hint what they would start: `Space arms: sweep Genelec 1 m · 3 s −50 dBFS`.

### Stopping the last transfer measurement stops the stimulus

The noise is there to excite transfer functions. When **S** (or the palette) stops, or a
delete removes, the last running transfer measurement, the app also stops the stimulus it
holds, armed or playing, as Esc does: `Main L stopped · stimulus stopped (no transfer
measurement left running)`. SPL meters, spectra and RTAs do not keep it playing; a sweep,
dynamics or level-steps run and another client's stimulus are never stopped this way; `ac2 meas stop` stops only the
measurement (a script gets no side effect it did not ask for).

### Stopping the stimulus stops its transfers

The other way round, on by default: when this app stops the noise or sine it started
while it plays (Esc, Shift+Esc, Space or Enter, the palette's *stim stop*), the running transfer
measurements whose reference is the stimulus loopback input stop with it, since from then
on their reference carries nothing: `stimulus stopped · TF 1, TF 2 stopped`. A transfer on
another reference (mic to mic, another rig's input) keeps running. Disarming what never
played stops no measurement, nor does a sweep or dynamics run (ended or aborted), another
client's stimulus or its stop, or a lease that ran out. Stopping one of two transfers with **S** still stops only that one.
Turn it off in Settings › Audio I/O, row *Stop transfers with the stimulus*.

## Transfer measurement

The transfer pane shows **magnitude**, **phase** and **coherence** of measurement /
reference on a log-frequency grid (48 points per octave unless its
[resolution](#resolution-and-the-resolution-marker) says otherwise), computed with a
multi-time-window FFT ladder: long windows at low frequencies, responsive at high ones.
Each is its own view of the pane (**G** steps them).

- **Coherence (γ²)** is how much of the measured energy the reference explains. It is
  computed per FFT bin and averaged over each column, weighted by the reference's power in
  each bin, so it does not drop at a coarser resolution or where phase turns quickly. It is drawn as trace transparency, its own curve,
  or a mask blanking the traces where γ² is below a threshold (palette *Coherence mask*:
  off, 0.3, 0.5, 0.7, 0.9; it has no key, **B** is the spectrum pane's style). The legend says
  what is cut (`γ² < 0.50 hidden`): once, or on each curve's row where they differ. The mask is
  the measurement's, kept by the rig with it: every app showing the measurement blanks the
  same, and it comes back after a restart or with the session.
- **Averaging** accumulates the cross- and auto-spectra; **R** resets it. To keep a result,
  capture it (**Ctrl+1 … 9**) or stop the measurement (**S**).
- **Smoothing** (1/3 … 1/48 octave) is applied after coherence, so it never makes bad data
  look coherent.
- **Transfer stack** (palette *Transfer stack*): the focused transfer pane becomes three
  stacked panes of its measurement — magnitude on half the height, phase and coherence a
  quarter each (a focused pane of another kind becomes the stack of the selected transfer
  measurement). They are ordinary panes afterwards. The frequency axis is shared, so the
  three read down one column; the top pane carries the legend and NO DELAY ESTIMATE banner,
  fault banners (clipping, STALE, audio stopped) show in each.
- A **new transfer measurement** made in the app opens on a screen of its own, laid out as
  the transfer stack. Measurements from another client, the CLI or a restored session
  leave the panes alone.

### Panes: split, close, change what one shows

The app starts with one pane showing the kind of the daemon's first measurement (a transfer
pane on an empty daemon).

| Key | Does |
|---|---|
| **N** | splits the focused pane along its longer side; the new half shows the same measurement and views and takes the focus |
| **Shift+N** | turns the split holding the focused pane: side by side ↔ stacked; sizes and order stay |
| **Alt+→** / **Alt+←** | grows / shrinks the focused pane by a tenth of its split, down to the smallest readable size (the one **N** refuses to split below); dragging the gap between panes does the same |
| **Q** | closes the focused pane; its neighbour takes the space and focus. The last pane stays (**N** splits it, **Ctrl+M** makes a new measurement) |
| **Tab** / **Shift+Tab** | steps through the measurement list as a click on that row does ([below](#choosing-what-a-pane-shows)) |
| **G** / **Shift+G** | steps the focused pane's views forward / back (chains below) |
| **Alt+1 … Alt+9** | focus the panes in reading order: top to bottom, then left to right |

Each pane has its own kind, measurement and views; view keys act on the focused pane only.
Two transfer panes can show two measurements side by side, or one measurement as magnitude
and impulse response (**N**, then **G** the new half). The layout is remembered.

| Pane | G steps (Shift+G the other way) |
|---|---|
| Transfer | magnitude → phase → coherence → impulse response linear → log → ETC → magnitude |
| Sweep / distortion | response & distortion → impulse response linear → log → ETC → room parameters (only on a sweep measured through a mic) → response & distortion |
| Spectrum / RTA | spectrum → spectrograph → 3D spectrograph → spectrum, one view at a time (the 3D view is skipped where the GPU cannot draw it); for the curve and its spectrograph at once, two panes on the measurement |
| SPL | meter → Leq windows → meter + Leq → bands (with a band meter) → meter |
| Programme | meters ↔ goniometer (a pair; *Programme: the goniometer needs a pair* otherwise) |

The transfer pane's **impulse response** views show the IR of that pane's measurement as
linear amplitude, dB re its peak, or energy-time curve (**Shift+G** from magnitude reaches
the ETC in one step). Coherence is always a view of its own; Settings › Display can also
draw it over the magnitude. On a transfer stack the setting is the stack's magnitude
pane's, where the overlay is drawn, whichever of the stack's panes has the focus. A
stopped measurement keeps its last IR, tagged `stopped`, as its other views keep the last
curve: the daemon sends a transfer's final curve and IR as it
stops, so an IR view opened after the stop (or an app connected later) shows them too. The
stored traces the magnitude view draws are drawn over it with their own IRs
([A stored IR](#the-impulse-response-view)).
The keys that act on the measurement work in these views as in the others: **S**, **R**,
**X** / **Shift+X** (find the delay), **D**, **Y**, **,** / **.** and their Ctrl / Alt forms.
The keys that read or dress the frequency plot do nothing here (smoothing **K**, peaks
**P**, the cursor jumps, the target **Z**, the phase reference **E**, polarity **U**, the
offset **J**, min/max **M**).

A command about a kind (an SPL view key, the sweep's views) goes to the pane of that kind
focused last; with none on screen no pane changes and a toast says so (*no SPL pane: drag FOH SPL onto
one*). A new measurement made in the app opens on a screen of its own: one pane of its
kind showing it (a transfer: the transfer stack; an alignment: the alignment view), with
the focus, stored as its own panes so its row brings it back. The panes on screen before
stay the own panes of the measurement whose row was chosen, and its row brings them back;
none of them becomes the new measurement's. Only on panes that show nothing and are no
measurement's (an app just started, an empty grid) there is nothing to keep apart: the new
measurement takes the focused empty pane, and that screen becomes its own. A finished sweep
opens no pane: the toast says to **Tab** to it.

### Choosing what a pane shows

Each pane's title names its measurement in plain text (`2  TF 1`, cut short with … when the
pane is narrow). A transfer pane showing its running measurement's live curve adds what the
newest frame says about the average, in the words `ac2 tf run` waits on: `average 62 % full`,
`average full (low frequencies still settling)`, then `settled` (nothing while the frames are
stale or of an older configuration). Every pane draws that measurement's **group** as the measurement tree lists it, and nothing else of its own
accord: its live curve (unless hidden), the math traces filed under it, and its shown
stored traces of the kinds the pane draws. A math trace dropped on a pane draws its
owner's group. A stopped measurement keeps its last curve, tagged `stopped` in the legend
and list; **S** starts it again. A pane never borrows another measurement's data: while its
own has nothing to draw (hidden, stopped before its first frame, or not measured yet) it
says so (`Spectrum 2: no frames yet`, `TF 1 stopped — S starts it`, `FOH SPL hidden — A
shows it`), and a spectrum pane with no measurement to show says how to make one (`no
spectrum or RTA measurement — Ctrl+M makes one`, on both spectrographs).

| Pane | Draws |
|---|---|
| **Transfer** | the group's live transfer curve, math traces, captures, targets and sweep runs (a sweep measurement dropped on it: its shown runs, no live curve) |
| **Spectrum / RTA** | the group's live spectrum or RTA, math traces and stored spectra / band sets; two spectrum measurements are two panes, each with its own curves |
| **Sweep / distortion** | one run of its sweep measurement: the selected run when it is one of that sweep's, else the run of it picked last, else its newest; never another sweep's run |
| **SPL** | its one meter (no compare); to see two meters, add a pane and drag the other SPL measurement onto it |

**Imported** traces draw on no pane until moved under a measurement (select, **Move to
measurement…**, **Shift+F2**); while shown traces of the kind a pane draws wait under
Imported, that pane says so. A stored trace selected in the list changes no pane: drag its
row onto a pane to see it there.

**Compare (C)** chooses what the focused pane draws. On a transfer, spectrum / RTA or sweep
pane **C** opens *Draw in Transfer* (the pane's title): the measurements of the pane's kind, the pane's
lead first, each with what its group brings and a tick on those the pane draws
(`✓ Main L · live + 3 traces · lead`, `  Main R · live + 1 trace`). **Enter** ticks or unticks a
row and the list stays open; **Esc** closes. A ticked measurement's group (its live curve, math
traces and shown traces, and what is filed under it later) is drawn behind the lead, tagged
`cmp` in the legend and on its tree row, in this pane only. A pane with nothing picked takes the
first measurement ticked as its lead; unticking the lead makes the next ticked one lead, and
unticking the last leaves the pane empty. A sweep ticked over a sweep pane draws its shown run
over the pane's run (its fundamental and harmonics in the run's own colour). A level-steps
pane draws one run: **C** says so there, and a sweep's list has no level steps. Palette *Clear
compare* takes everything but the lead out of the focused pane. On an SPL, Programme or Walk
pane **C** says *one source per pane: drag a row onto it*: a meter is a number, read side by
side. Compare is display only: the average, math operands and the phase reference use the
lead's group.

What a pane draws is the pane's: kept in `ui.toml` with the pane, and stored with a
measurement's own panes when the pane is one of them ([Layouts follow the
measurement](#layouts-follow-the-measurement)), so every app that chooses that row draws the
same. A deleted measurement or trace leaves every pane that drew it; a pane it led reads
*Main R deleted — drag a row here* and takes it back if a measurement of that name comes
back. The lead is drawn on top, then the ticked curves in order, each a layer further back: a
fill or bar under every line, and a fill or bar drawn fainter the further back it is (never
below about half), so the lead stays readable.

To put another measurement in a pane, drag its row of the list onto the pane
([below](#dragging-a-row-onto-a-pane)): that is the one way to change what a pane shows. A
pane nothing was dropped on reads *nothing picked — drag a row of the list here*; it never
follows the selection. A new measurement made from the palette or the chooser takes the
focused empty pane only while no pane shows anything; otherwise it opens on a screen of its own.

A row of the measurement list clicked (or reached with **Tab** / **Shift+Tab**):

- a **measurement row** selects the measurement and puts it on screen. One with its own
  panes brings them ([Layouts follow the measurement](#layouts-follow-the-measurement)); one
  without, which no pane shows yet, gets the panes a new measurement of its kind starts on —
  click `FOH SPL` and its meter is there. One a pane shows already changes no pane, also
  when it is only compared into another measurement's pane (**C**): that pane stays;
- a **child row** — a live curve, stored trace or math trace — selects it, for the keys
  below, and puts the measurement it is listed under on screen exactly as that
  measurement's own row does; with its panes up already, or its curve compared into a pane
  on screen, nothing changes. A curve none of
  those panes draws (a spectrum math trace under a transfer) gets a pane of its kind below
  them, stored in that measurement's layout — never in whatever panes were open. A hidden
  curve stays hidden. A row under *Imported* is no measurement's: it only selects.

Which measurement the keys act on:

- A row chosen in the list takes the bar, **Space**, **S**, **R** and **X** with it: the
  focus goes to a pane that shows its measurement; where a pane only draws it compared
  behind another's, these act on the row's measurement, not on the pane's own, when it is
  one the pane's keys can act on (a transfer on a transfer pane, a sweep on a sweep's).
- A click inside a pane focuses it; the selection stays on the row chosen in the list. After
  a restart of the app or the daemon, or a lost link, the row you had chosen is still chosen
  and the focus is on a pane showing it; if its measurement is gone, or you had chosen none,
  the focused pane's measurement is selected.
- A pane's keys act on what the focused pane shows, whatever row is selected in the
  list: **S** and **R** on its measurement (they say what to drag there when it shows
  none), **X** and the delay keys on a transfer pane's measurement, capture
  **Ctrl+1…9**, smoothing **K** and the offset on its curve, the cursor jumps along its
  curve, min/max **M** on its curves, the average on the stored traces it shows,
  **Space** on the sweep view on the focused sweep pane's sweep. While a run is set up, the
  bar, **Space** and **Enter** stay with that run wherever you focus; **S** is still the
  focused pane's: it starts or stops that pane's measurement, not the run. No key reaches past its pane: on a pane that shows nothing a key
  can act on, the key says so and changes nothing.
- A pane can draw several curves. The selected one gets the keys when the focused pane
  draws it: a stored trace (a click on its legend row or list row, or **V**) for **K**,
  the offset, **U**, **,** / **.**, **E** and **P**; a live curve compared into the pane
  or a math trace of its group for capture and the offset. A trace or measurement
  selected in the list that the focused pane does not draw leaves the keys with the
  pane's own measurement; the pane's title names the stored trace the keys act on.
- Keys of the selection (**A**, **C**, **Delete**, colour, mic curve, rename) act on the
  row selected in the list, whatever pane has the focus.

#### What A and Delete act on: the item selected last

One measurement and at most one stored trace are selected; the one selected last gets the
keys that act on "the selected curve". A click on a measurement row, live curve or math
trace (or **Tab** onto one) gives them to the measurement; a click on a trace (or **V**,
**Alt+V**) to the trace; **End** hands them back to
the measurement. The tree shows which: the measurement row is filled while it has the keys,
only outlined while a later-selected trace has them.

- **A** on a measurement hides its live curve in every pane, on every app showing that rig
  (the measurement keeps running; the daemon keeps it hidden with the measurement, in a
  saved session and, for a rig meter, in the rig settings). Its list row says `hidden`
  (dimmed), its pane title starts `TF 2 hidden`, the IR view says `TF 2 hidden — A shows
  it`. The curve hides once the daemon has it; a viewer cannot hide one.
  A click on a legend row selects that curve, so click then **A** hides it.
- **Shift+A** hides a measurement and everything under it (live curve, traces, math
  traces), and shows them all when all are hidden (with a trace selected: its group).
- **Delete** / **Backspace** on a measurement that owns no stored traces asks: *Delete
  measurement TF 2? Its live curve and settings go; it owns no stored traces.* **Delete**
  or **Backspace** deletes (**Enter** does nothing there), **Esc** or **N** keeps. One that owns traces or math
  traces asks what happens to them
  ([below](#deleting-a-measurement-that-owns-traces)). A measurement a math trace computes from cannot be deleted; the
  window names the math trace to edit or delete first.
- On a stored trace both act on the trace ([below](#rename-export-delete)).

#### One pane only, full screen (W)

**W** steps: split layout → the focused pane alone → that pane **full screen** → split.
Full screen is the **stage view**: no top bar, lists, pane titles or key hints; a plot keeps
a one-line caption naming the pane and measurement (the SPL meter and Leq windows name
themselves). Arming, playing, stopping the stimulus or a running sweep change nothing on it, and
nothing of the generator is drawn there (**L**, **0** and the outputs menu open nothing, the
level arrows change nothing, Enter fires or stops nothing, Space arms nothing); Space stops
a generator that is armed or plays, and Esc and Shift+Esc stop, as always. A measurement row with more than one pane of its own
brings them all back (one pane alone again with **W**; in the stage view it stays the stage
view, panes only), and so does a row under it.

**F** (or **F11**) steps the window: windowed → window full screen (top bar and lists as
before) → **panes only** (the stage view with every pane) → windowed. With one pane up (W),
the first **F** already gives the stage view and the next one returns to windowed. In panes only, **W** toggles all panes / the
focused one and stays full screen. The hidden lists still answer their keys (**Tab**,
**V**), a click focuses a pane.

With a pane maximised, a row dropped on it puts the measurement in that pane, turning it into
the kind that shows it (a sweep stays on a transfer pane, which draws sweeps too); the layout
stays maximised.

#### The layout comes back

`ui.toml` (written on layout change and exit) keeps the panes (split, kind, focus,
maximised / full screen / panes only), each pane's measurement by name, its views and **T**
step, the level axis ranges set on it by hand (`[layout.panes.levels]`), its display settings
(`[layout.panes.display]`, [below](#display-settings-are-each-panes)), and the window's size
and position (the frequency axis is kept with the measurement's panes in the session, [Zoom,
pan and the level axis](#zoom-pan-and-the-level-axis)). The next start restores them without arming anything; a
window left at the smallest size (720 × 480, where a window manager may place it) opens at
1280 × 800 instead. A measurement
that is gone leaves its pane on its usual choice; one the daemon loses while the app runs
(restart, reopened or salvaged session) comes back to its pane and selection as soon as one
of that name exists again. A layout from an older version is dropped (one pane); a window
larger than the screen is shrunk to fit. On Wayland the system places the window.

#### Display settings are each pane's

How a pane draws is its own, as its views are: the phase view (**Shift+P**), where coherence
goes (Settings › Display › Coherence, palette), the sweep's distortion unit (the **dB | %**
toggle in its title), the impulse-response axes, the Leq windows' style and history strip,
and whether the legend is shown. Two transfer panes can show wrapped phase beside group
delay, two SPL panes columns beside tiles. A key, the palette or a title toggle changes the
pane it acts on (the focused one); a Settings › Display row changes the pane of its kind the
keys mean (focused, or the last one focused). A pane split off (**N**) starts with the
settings of the pane it came from. They are saved with the pane in `ui.toml` and with a
measurement's own panes, so its row brings them back on any app. The frequency axis is one
for all panes, kept with the measurement's panes ([Zoom, pan and the level axis](#zoom-pan-and-the-level-axis)). The theme,
the focus, a maximised or full-screen pane and folded rigs and groups stay the app's.

#### Layouts follow the measurement

A measurement can carry its own panes. Choose its row (click, **Tab**), then edit the
panes — split, close, change a pane's kind or view, **T**, drag a split, lay out the
transfer stack, drop a row on a pane, zoom or pan
a pane's level axis — and the layout is stored on that measurement. Choosing its row again
brings its panes back as they were left, all of them even when one pane was alone on screen
(**W**). A measurement without a layout is put on screen by its row: one that a pane already shows
keeps the panes as they are, unless they are another measurement's layout; otherwise it gets
the panes a new measurement of its kind starts on (an SPL meter, a spectrum or a sweep one
pane, a transfer the magnitude / phase / coherence stack) as the whole screen, nothing of
what was open beside them, and they are stored as its layout. **Ctrl+Z** brings the panes
before back, one step per screen. A row under a measurement — its live curve, a math trace,
a stored trace — brings the same screen, and a curve none of its panes draws gets a pane in
that layout ([Choosing what a pane shows](#choosing-what-a-pane-shows)). A measurement picked into one of its panes is a guest there:
the edit is stored on the measurement whose row was chosen, never on the guest, and never on
any other measurement, even one whose panes happen to look the same. That holds when no pane
shows that measurement any more (its own pane closed, another row dropped on it): its row
then brings the panes that were left, without its curve, until its row is dragged onto a
pane again. Panes that are all another rig's are not stored. The list says it: `· 3 own panes`.

The layout lives in the session with the measurement: saved and opened with it, and shown
by every app that selects it (another laptop, the kiosk), edits included. What travels is
the split, each pane's kind and view, what each pane draws (its lead and what **C** ticked, a
meter, inputs or a walk, each with the rig it is on; one deleted since leaves the pane) and the
level ranges set on it by hand; the focus, **W**, **F** and the window stay per app. A level range
not set by hand is not kept: a spectrum pane frames its first curve when its panes come
back, as on first show; one set by hand stays until the pane shows another measurement.

`ac2 meas list` has a `layout` column: per pane, what it draws when that is more than the
measurement's own group (`pane 2 draws 3, trace 9`, `nothing picked`, `shows meter 1 of
pupu`); `ac2 meas layout clear <meas>` removes a measurement's own panes. Deleting a measurement deletes its layout; editing it keeps it.

#### Dragging a row onto a pane

This is how a pane is changed. Any row of the measurement list (a measurement, its live
curve, a math trace, a stored trace, a row of another connected rig) and any row of the
Inputs list (an input, a pair) can be dragged onto a pane: hold the button and move a few
pixels. A label beside the pointer says where it lands (`FOH SPL → pane 2`, or
`FOH SPL → pane 2, becomes SPL` when the pane turns into another kind) and the target is
shaded faintly with a dashed edge. Dropped in the middle of a pane, that pane's content is
replaced by the row (a live curve or math trace: that measurement; a stored trace: its
measurement, in the kind of pane that draws the trace; an input: its Programme meters; a
pair: its Programme pane on the goniometer), turning into the kind that draws it; focus
moves there and no other pane changes. The selection in the list stays. A drop is
a guest pick: it never brings the measurement's own panes, and the edit is stored on the
measurement whose row was chosen, as in *Layouts follow the measurement*.

Dropped within about the outer fifth of a pane (`FOH SPL → new pane below`), the pane splits
on that side as **N** would and the new half shows the row. A pane too small for **N** to
split takes a plain drop instead, and the label names the pane. To draw another curve over
a pane's own, use **C** (Compare, above). Two SPL meters side by side: drop the other meter
on a pane's edge. A row of another rig (one paired with the rig shown: only those are
listed) is shown by that rig's numbering and the pane is set
on that rig ([Many rigs](#many-rigs-in-one-window)). **Esc** cancels the drag; a drop
outside the panes does nothing.

A row dropped onto **another row** of the list combines the two in a math trace: see
[Dropping a row on another](#dropping-a-row-on-another).

#### Undo and redo (Ctrl+Z, Ctrl+Shift+Z)

**Ctrl+Z** takes back the last change to the panes and **Ctrl+Shift+Z** does it again; the
toast names it (`Undid: FOH SPL → pane 2`, `Redid: split pane 1`, `Nothing to undo`).
Covered: drops and edge drops, **N** / **Shift+N**, **Q**, measurement rows
(click, **Tab** / **Shift+Tab**), **G** / **Shift+G**, **T**, a dragged split (one step per drag),
**Alt+←/→**, **W**, **F** and the transfer stack. Daemon actions (start, stop, delete,
capture, rename, delay, smoothing, styles and offsets) are not undone; what **C** ticks is a pane change. The
history keeps 50 steps per app instance, is not saved, and a new change drops whatever was
undone after it.

When the step undone or redone had been stored as the chosen measurement's own panes, the
restored panes are stored on it again; no other measurement's layout is written. A pane
whose measurement has since been deleted comes back empty, of its kind.

### Zoom, pan and the level axis

The frequency axis is shared by the panes: **I** / **O** zoom, **Ctrl+←** / **Ctrl+→** pan, **Home**
resets to its **home range**; the wheel zooms about the pointer, a drag pans. The home
range is 20 Hz – 20 kHz, and with a stream above 48 kHz it runs up to half the sample
rate: 48 kHz at 96 kHz, 96 kHz at 192 kHz (a 44.1 or 48 kHz stream ends in its converter's
filter just above 20 kHz). A view still on the home range moves to the new one when a
stream opens at another rate; a range you zoomed or panned to stays, cut at the new
rate's half when it reaches above it. The axis zooms out to 1 Hz – 256 kHz: what a
measurement has below 20 Hz (a sub's bottom octave) is there once you zoom out or pan to
it. The frequency range is one for all panes (stacked panes read one frequency at one x)
and is kept with the chosen measurement's own panes in the session, as their views are:
the measurement's row brings back the range its panes were left on, a restart of the app or
the daemon and a session load bring it back, and another app showing the same panes follows
your zoom. A zoom or pan (the wheel, a drag, **I** / **O** or **Ctrl+←** / **Ctrl+→** held)
is stored once it rests; another app's zoom meanwhile waits, and two apps zooming at once end
on the range stored last. Panes left on the home range follow the home range when the rate
changes. A range kept from a faster stream is shown cut at the rig's half sample rate and
kept whole, so the faster rig shows it whole again.

Each pane's **level axis** (transfer magnitude, spectrum / RTA level, sweep distortion) is
its own: two transfer panes side by side zoom and pan apart, and the keys and the wheel move
only the pane they act on. A pane split off (**N**) starts on the range of the pane it came
from. A range set by hand (zoom, pan, **Shift+Home**, **Ctrl+Home**) is remembered with
its pane: in `ui.toml` once the panes are a layout of the operator's (the app's own first
pane, still taking the first measurement's kind, keeps its axis only while the app runs),
and with the chosen measurement's own panes in the session, so its row brings the range
back on any app; Settings → Display → *level axes* resets every pane's. A range the app
framed by itself is not remembered. The app frames a picture by itself, as **Shift+Home**
does (frequency left alone), whenever it is new: a pane fits its level axis to the first
data it shows (a new measurement, another one chosen, a spectrum that starts, a new sweep
result), and **G** / **Shift+G** fit the view they step to (transfer magnitude, every
spectrum view, the sweep response, the IR views). A picture with no data yet is framed when
its first data arrives. A transfer or sweep level axis the app framed frames again once the
level leaves it: the curve's peak more than 6 dB above the top, or the whole curve below the
bottom. A running transfer's does too once its peak has lain for 3 s in the lowest third of the
axis with more than 20 dB empty above it, as after noise over a silent reference; a stopped
curve, or one held over a pause, moves nothing. A range set by hand stays. A level range set by hand in a view stays when **G** comes back to
it, and until the pane shows another measurement (or the next sweep result). The phase,
coherence, alignment, room, SPL, programme and dynamics views keep their fixed scales. The
impulse-response views' axes are shared by kind: one for the transfer panes' IR views, one
for the sweep panes'; they are framed on every entry under **G**.

- **Ctrl+I** / **Ctrl+O** zoom it about its middle; **Ctrl+wheel** about the level under
  the pointer (about the middle while the pointer is beside the level axis: a margin, the
  banners).
- **Ctrl+↑** / **Ctrl+↓** pan it by about a tenth of the range; **Shift+wheel** pans
  smoothly. Plain **↑/↓** stay the stimulus level.
- A view that draws no level axis (the transfer pane's phase, coherence and alignment
  views) takes none of these: its pane's range stays as it was.
- **Shift+Home** fits it to what the pane shows (offsets included; a few empty bins far
  below do not stretch it) and resets frequency to its home range — the way to look at very
  low signals. **Ctrl+Home** restores the defaults (transfer ±30 dB, spectrum 0 … −100 dBFS
  or 20 … 120 dB SPL, the frequency home range).
- The spectrum pane keeps one range per scale (**dBFS** uncalibrated, **dB SPL**
  calibrated), so a calibration never leaves the curves off a dBFS-sized axis.

#### The level axis follows the content

A spectrum pane's range the app framed (*automatic*) moves with what the pane shows, so a
show that gets louder, a band that starts or a quiet room after it stays on the axis without
a hand on the keys. Settings › Display › *Level axis follows* turns it off (on by default);
off, an automatic range stays where it was framed.

- **Up quickly**: once the loudest part of the curves (20 Hz – 20 kHz, offsets included,
  live and compared curves alike) comes within a tenth of the range of the top at any
  moment in the last 3 s, the axis steps up so it has a fifth of the range to spare. Every
  fit (the first frame, **Shift+Home**, a widened range) leaves that same
  fifth above the loudest part. **Down slowly**: only after 4 minutes in which it
  never came near the top, and at most once a minute, so a pause between songs moves
  nothing. A range that cannot hold the content (a spectrum spread over more than 80 % of
  it for 4 minutes) widens downward; it never narrows by itself.
- Every move lands on the axis's own grid and glides there in under a second; the level
  labels' gutter shades grey while it does, so a moved axis is never mistaken for a level
  change. A move changes nothing in `ui.toml` or the layout.
- **Hands off**: nothing moves while a pointer is down on the pane or for 30 s after a key
  or a touch on it; what was due happens after. Starting or stopping the generator
  (**Space**, **Enter**, **Esc**) is no hand on the plot.
- **A generator starts or stops**: the first frame after it frames the axis at once, as
  **Shift+Home** does, following or not, so a sine fired over a floor-framed pane is on the
  plot, and the floor fills it again when it stops (not on a pane under hands off, which
  follows after).
- **Stopped holds**: while a pane's measurement is stopped (**S**) its range stays put, in
  every view (the stopped time is no silence); started again it follows on from there.
- **A range set by hand never follows** (zoom, pan, **Ctrl+Home**). **Shift+Home** fits
  the axis and makes it automatic again.
- **Several panes** of one unit (dBFS or dB SPL) on screen share one following range under
  Settings › Display › *Shared scale*, framed over all of them when one joins (a stopped one rejoins
  when started) and on **Shift+Home** on any of them. Hands on one of
  them holds the move for all.
- A kiosk (no keyboard) keeps its panels readable this way: leave its spectrum ranges
  automatic (the default) and they follow on their own.

#### Grid, labels and cursor (T)

**T** steps the focused pane's plot: grid, labels and cursor → no grid or resolution marks →
traces only → full. Traces only is the picture alone, for screenshots: no grid, axis labels,
cursor, peak marks, legend, caption, plates or notes in the plot. Values that are the
measurement (the SPL number, the Leq and band values, the programme bars, the dynamics
grid's cells, the alignment's headline) stay. The legend keeps its own show / hide state and
comes back as it was with the next step. In a window the plot keeps its place at every step,
and where a pane has nothing to draw the reason it says stands for its picture at every
step. In the stage view (full screen with the panes alone, or one pane alone) traces only
is the naked view: the measured data and nothing else, filling the screen. No banner (not
even a fault or *STALE*), line naming the pane, title, legend, plate, cursor, hover mark,
grid, axis, tick, unit, colour bar, 3D floor grid, marker, hint or note; no toast, key tip,
alarm note or load figure over it, and no hover plate. A pane whose data is a number keeps
the number alone (the SPL value, the Leq and band values, the programme readings, the
dynamics cells, the room table's values), without its name or unit. A pane with nothing to
draw is empty. Only the right-click menu still opens there. Nothing is shown there,
faults and refusals included: they are in the notices log (and pop no toast later). Keys
whose effect the naked view does not draw (cursor, mark, peak steps, legend) do nothing
there; zoom, pan, view steps, colours, **T** and full screen still work. The marks are
the grey resolution marker and a multi-resolution spectrum's window changes (`171 ms`,
`85 ms` …): they go with the grid, and come back with it. A toast names the step
(`Transfer: no grid or resolution marks`). Axis ranges and cursor keys keep working in every
step but the naked view. The step
belongs to the pane (kept when **Tab** changes its measurement, copied by a split) and
covers the spectrograph, the Leq history strip and the sweep's IR too. On the SPL pane the
step past full also takes the limit text: OK / NEAR / OVER, "stay ≤ …" and "limit …"
leave the Leq columns, tiles, meter + Leq and band bars, and the colours, limit lines and
the band view's allowed-level marks say it; on course, cooling down and not calibrated
stay. The 10 dB lines across the Leq columns and band bars go with the grid, and traces
only takes their scale's numbers too (`SPL: no grid or limit text`, then
`SPL: values only`, `SPL: grid, scale and limit text`). The bars, their
values, the band labels, the limit lines and the allowed-level marks stay at every step;
traces only takes the band view's caption, its rows' names, the marks' key and the limits'
note, and in a window nothing moves: the scale keeps its room. On the Programme pane no grid also takes the
target's label, and traces only the scales' numbers and the loudness plate
(`Programme: no grid or target label`, then `Programme: no grid, target label, scale or
loudness plate`, `Programme: grid, target label, scale and loudness plate`); the bars, their
text, the target line and the max ticks stay; at traces only a docked plate's room goes to
the bars. On its Goniometer view no grid takes the grid and traces only the **L** / **R**
labels; the correlation chip stays at every step. The theme is in
Settings › Display and the palette (*Theme*).

#### Cursor jumps and the mark (←/→, Shift+←/→, Alt+D)

On a transfer magnitude, a spectrum or a sweep response pane the comparison cursor
(**Shift+T**) can jump, along the focused pane's curve only (no other pane stands in):
**→** to the next peak up in frequency, **←** to the one below, **Shift+→** /
**Shift+←** the same for notches. A jump turns the cursor on when it is off. It reads
one curve, the one peak tracking follows: the selected curve when the pane draws it,
else the pane's own; on a sweep pane the fundamental of the run it shows. It reads that curve as drawn (smoothed, with its offset, without
blanked or invalid columns) and only the part the pane shows: a peak off screen is not
jumped to, and a column at the edge of the view or of a gap is never one. A peak or notch
counts when it stands out of the curve around it by the prominence in Settings › Display ›
*Peak / notch jumps* (3 dB unless changed; ←/→ steps 1, 2, 3, 6, 10, 20 dB). When there is
none that way the cursor stays and a toast says so
(`no higher peak in view stands out by 3 dB`).

**Alt+D** drops a mark where the cursor is (a dashed line); **Alt+D** again moves it there.
While the mark is set, the cursor reads against it on the same curve, on the mark's own
plate under the cursor values (named when other curves are shown):

    mark 500 Hz
    Δ +1.00 kHz · +3.2 dB · +20°
    comb Δf 1.00 kHz · 1.00 ms · 0.34 m @ 20 °C

`Δ` is the cursor minus the mark: frequency, level, and on a transfer pane phase in the
phase view's mode (wrapped degrees folded into ±180°, unwrapped degrees, or group delay in
ms). The `comb` line reads the two frequencies as neighbouring notches (or peaks) of a comb:
a copy arriving `τ` later cancels every `1/τ` Hz, so `Δf` names the delay and the extra path
the copy travelled, as peak tracking does for evenly spaced dips. It shows only when
the mark and the cursor are both on notches or both on peaks, as the jumps find them: a
peak to a notch is half the spacing, and any other point has none. Any two ripples of a
room curve have a spacing, so the numbers need evidence, asked in this order:

- **Smoothing.** A smoothed curve cannot show a comb finer than about twice its bandwidth
  at the pair's upper frequency (`f · (2^(1/2n) − 2^(−1/2n))` for 1/n octave): the line
  then reads `comb: smoothing 1/6 oct hides combs under 335 Hz here`. Turn the smoothing
  down to look closer. Unsmoothed curves have no such limit.
- **A third tooth.** A third notch (or peak) one `Δf` above the upper end or below the
  lower, within 10 % of `Δf` (the tolerance peak tracking uses), as the jumps find it
  in the shown range. Without one the line reads `comb: uneven, no third notch` (or
  `peak`): two uneven ripples say nothing about one delay.

Put the mark on one notch and jump the cursor to the next; skipping a notch halves the
delay read. **Alt+Shift+D** clears the mark, and so does turning the cursor off; **Esc**
stays the stimulus's stop.

#### Export a pane as PNG

Palette (Ctrl+K) **Export pane as PNG…** (no key) writes the focused pane's plot as an image
on the computer the app runs on, for a tuning report. It asks where, suggesting
`~/ac2-exports/<measurement>-<view>-<YYYYMMDD-HHMMSS>.png` (a name typed without an
extension gets `.png`; the folder is made; a file that exists is refused, not replaced). The picture is the plot as shown: the same
view, zoom, theme and **T** step, with its legend, axes, labels and cursor readouts as shown, drawn
by the same renderer as the screen at twice the pane's on-screen pixels (sharper in print;
a very large pane is held to the GPU's texture limit). The pane's title strip (number and
name) and its key-hint line are window chrome and are not in it. A toast
names the file and its size (`Transfer pane exported to … (2400×1300 px)`). The command
line has no export: it has no renderer.

#### The transfer legend

The magnitude pane's legend lists every curve (name, colour, tags) on a plate that reads
over any number of curves. It is at most 70 % of the pane tall and 60 % wide (longer rows are cut with
`…`); more rows **scroll with the wheel** and its last line counts the rest (`3 above · 9
below`), so every curve stays reachable by name. **Click** a row to select its curve (then
**A** hides it; a hidden curve leaves the legend, bring it back from the list). Palette:
*Legend top-left* / *top-right* / *bottom-left* / *bottom-right* (back to that corner at its
text size), *Show/hide legend*. A curve drawn with its held maximum or its min/max band (**P**) says
`peak hold` or `min/max` on its row. Whether it is hidden is the pane's (a transfer stack's top
pane speaks for its column), as where it sits is, below.

#### Peaks on a transfer function

**P** steps the measurement through peak hold and peak tracking (peaks, dips and a comb's
spacing), as it does on a spectrum pane: see [Peaks (P)](#peaks-p).

#### Plates are the same in every pane

Every plot carries the same few things in the same places, so a pane reads the same
whatever it measures:

- **Caption**, on the plot's top line at the right, dim: the measurement's inputs by
  name, the reference first as a transfer's name has it (`Loop return → Room mic`, or
  `Room mic` alone), then only what changes how the plot reads (the window, a span, an
  offset, stopped or STALE). A narrow pane drops the details first and the inputs last.
  The stage view (**W**) adds nothing to it.
- **Legend**, top-left: the curves by name and colour.
- **Cursor values**, top-right: the cursor's frequency (or time), then each curve's values
  on its row, in the curve's colour.
- **Mark** (**Alt+D**), on its own plate under the cursor values.
- **Peaks** (**P**): a box with its rank on each peak, a triangle on each dip; the list,
  when **P** asks for it, in the bottom-right corner, the same number of rows whatever the
  signal (an empty place reads `4  —`). The 3D spectrograph lists its peaks too.

A plate whose place is taken stands at the nearest clear place beside it.

#### Moving the plates and their text size

The legend, the cursor values, the mark, the list of peaks, the harmonics and the
Programme pane's loudness readout are plates, and every plate takes the same mouse in
every pane:

- **Drag** a plate anywhere inside its plot. It stays where it was dropped as the pane
  grows or shrinks (kept as a share of the room around it, so one dropped against an edge
  stays against it) and never leaves the plot.
- **Drag its corner grip** (the three dots, bottom-right) to set its text size, from 0.75×
  to 3× the theme's, to read a value across a room. The plate grows with its text.
- **Double-click** it to put it back where the pane places it, at the theme's size.

The legend's palette commands (*Legend top-left* / *top-right* / *bottom-left* /
*bottom-right*, *Show/hide legend*) work on every pane with a legend, the
impulse-response view and Dynamics included.

The loudness readout, where the pane places it, is docked: beside the bars at the largest
text size the pane has room for (up to 3×), else above them. Docked, its size is the
pane's: dragging it or its grip floats it where it stands, at the size it was drawn, and
the bars take its room back (one **Ctrl+Z** step); the grip then sets its size. A
double-click docks it again.

Hovering a plate makes it opaque and shows the move or resize pointer and a tooltip with
these gestures. Off hover a plate is see-through, so the curves show under it; Settings ›
Display › **Plate background** › *solid* fills every plate with the plot's background at
full opacity (black on the dark theme) inside its hairline border, to read at a distance
or over a busy plot (saved in `ui.toml`). A dragged peak list keeps its place while its
marks stay on the curve (until **T** to traces only, which hides them with the list). The
harmonics plate ([Harmonics of a sine](#harmonics-of-a-sine)) hangs on the right clear of
the others. Each pane keeps its own plates, with the measurement's panes (so in the
session, like the level ranges) or in `ui.toml` with the window's panes. A move or a size
is one **Ctrl+Z** step.

#### Impulse-response pictures

The transfer pane's IR views and the sweep pane's IR views share keys and mouse on a
**time axis** (ms re t = 0):

| Action | Time axis | Value axis |
|---|---|---|
| zoom | **I** / **O** and the wheel (about the pointer; the keys about the cursor while it is in view) | **Ctrl+I** / **Ctrl+O**, **Ctrl+wheel** |
| pan | **Ctrl+←** / **Ctrl+→**, a drag | **Ctrl+↑** / **Ctrl+↓**, **Shift+wheel** |
| show all | **Home**: the whole IR | **Shift+Home**: the whole IR, the value axis framing the curve (linear: ±110 % of its peak; log / ETC: from the noise to the peak); **G** into an IR view, or its first IR, does the same |
| defaults | **Ctrl+Home**: the whole IR, ±110 % of the peak, −60 … +3 dB | |

- The value axis is amplitude in FS (linear) or dB re the peak (log, ETC).
- Time zooms no closer than four samples and pans at most one IR length outside the IR.
- A click (or **Shift+T**, palette *Comparison cursor*) puts a time cursor; palette *Cursor
  left* / *Cursor right* step it (a sample when zoomed in, else 1/100 of the span); it reads `1.25 ms · +0.500 FS` or
  `1.25 ms · −12.3 dB` on the cursor values' plate, top right as on every pane
  ([Plates are the same in every pane](#plates-are-the-same-in-every-pane)). The caption
  names the inputs and where t = 0 is. **T** hides the cursor and its plate with
  the axis labels.
- Each pane's IR view keeps its own zoom (time, amplitude, dB) and cursor: two IR panes
  zoom apart. The axes are saved with the pane, the cursor is not; a wheel or drag on them
  is stored once it rests, and another app's layout meanwhile waits. A kept time range that
  misses the IR (set on another measurement or rate) shows the whole IR until you move the
  axis again. The stored transfer traces the pane draws have their IRs drawn
  over the live one in the transfer IR view ([The impulse-response view](#the-impulse-response-view)).

The sweep's response & distortion view uses the frequency keys of the other panes, its
level axis in dB or %; its cursor reads the fundamental, each harmonic and THD.

#### What the spectrum's level means

A narrowband spectrum's levels are **per FFT bin**, and the axis says how wide a bin is:
`dBFS per 1.46 Hz bin (tone)` (48 kHz / 32 768 points).

- A sine reads its RMS level whatever the FFT length (*tone* level).
- Broadband sound spreads its power over many bins, so each bin reads far below the band or
  total level, 3 dB lower per doubling of FFT length. That is why a calibrated spectrum of a
  loud room can sit at 40 dB SPL.

> **Use an RTA for band levels in dB SPL** (its axis says `(band)`).

An RTA's bands read white or pink noise about 0.2 dB high: each band filter is third-order,
and its slopes let through a little of the noise beside the band. A tone at a band's centre
reads its own level, to about 0.1 dB.

A spectrum's **Level** (New and *Edit measurement…* forms, `ac2 meas new spectrum --level
tone|density`, `ac2 meas set --level`) chooses:

- **tone** (`dBFS`, `dB SPL`): the per-bin level above. Default for one FFT.
- **density** (`dBFS/Hz`, `dB SPL/Hz`): bin power divided by its noise bandwidth. Noise and
  music read the same at any FFT length and on fixed or multi-resolution spectra (white
  flat, pink −3 dB/octave); a sine reads below its level by 10·log10 of the noise bandwidth
  (Hann at 48 kHz: 65 536 points 1.1 Hz → 0.4 dB; 4096 points 17.6 Hz → 12.4 dB). Default
  for multi-resolution. Axis `dBFS/Hz (density)`, row `· density`.

Captures keep their level (export kind `spectrum dBFS/Hz` / `spectrum dB SPL/Hz`). Averaging
or math across tone and density is refused: converting needs each column's noise bandwidth,
which an imported curve lacks. Switching between one FFT and multi-resolution takes the new
default level unless a level is given with it. The named width is the bin spacing; with
Hann, broadband sound reads 1.8 dB above that spacing alone (noise bandwidth 1.5 bins).
Curves on different FFT lengths share `per bin, mixed widths`; a narrow pane shortens the
unit.

#### The spectrum legend

It names every curve the pane draws (live spectra and RTAs, then shown captures) with its
colour and tags (`stopped`, `STALE 3.2 s`, `offset +3.0 dB`, `peak hold`,
`min/max`) on the same plate as the transfer legend, under the unit at the plot's top left:
drag it, size its text, double-click it back ([Moving the plates and their text size](#moving-the-plates-and-their-text-size)); rows
that do not fit scroll with the wheel over it, a line saying how many are out of view. Both
spectrographs carry the same plate. A click (or tap) on a row selects that curve, so its keys
act on it (**A** hides it). Where RTAs of different frequency weightings are shown together,
each RTA's row names its own (`A-weighted`, `Z (unweighted)`); otherwise the caption does.
A stored RTA keeps the weighting it was captured with, and its row in the measurement list
says it (`RTA capture · A-weighted`); one captured before ac2 kept it reads `weighting not
recorded`. A stored curve whose dB SPL came from another mic's calibration says so in the
caption (`calibrated with another mic (MM1)`). The palette's *Legend top-left* … *Show/hide legend* work here
as on a transfer pane; whether the legend is shown is each pane's.

#### How a live spectrum is drawn

A live narrowband spectrum is sent as display columns: one per bin while bins are wider
than 1/96 octave (up to about 100 Hz at 65 536 points, 48 kHz), above that one per 1/96
octave holding the highest bin. Tones keep their level and the cursor reads frequency to
within 1/96 octave, while the stream stays small enough for WiFi. A **capture** keeps every
bin: zoom into one for finer detail.

While the generator's sine is read ([Harmonics of a sine](#harmonics-of-a-sine)), its
column and the column of each harmonic read above the floor are drawn at the level the
plate reads for it: the window's main lobe summed, so a sine between bins stands at its own
level, not up to 1.4 dB lower on its highest bin. Smoothing averages the floor around
them and never the tones themselves (a sine so low for its FFT length that its main lobe
would reach below 0 Hz is smoothed with the floor, and the axis then does not say
`generator's tones unsmoothed`), so the line's peak, the **H** mark on it, the plate,
the cursor and the peak list read one level at the tone, smoothed or not. A capture keeps
the frequencies and levels read, so its curve is drawn the same way, at any smoothing it is
given later; its exported columns are the bins as measured. The generator's level is never drawn more than 1 dB under what was measured: where
the column of the generator's sine or of a harmonic measures higher than that above the
plate's level (another, louder tone shares it, or the generator's level has just changed), the
curve, the cursor and the peak list read the measured level, unsmoothed, without the
generator's name, and the harmonic has no **H** mark there. A trace captured before ac2 kept
them (session format 60 and older) shows its tone smoothed with the floor, and says so.

The cursor reads a point of the curve, never the slope of the line between two. It reads
the column it stands in; where columns are about as narrow as a pixel, the highest point
under the cursor's line, which is the one the pixel draws. Between two far-apart
low-frequency points it reads the nearer one and changes over halfway. The cursor's line
then stands on the point it reads, not under the pointer, and the frequency beside it is
that point's, as on a transfer and a sweep; at the edge of a zoomed axis it takes the
nearest point inside. Zoomed in between two points, with none in view, the values are the
nearer point's, at the frequency named, and there is no cursor line. A bar reads its level
from edge to edge, so over bars the line stays where it was put. The mark's Δ is the
difference of two such readings, and the spectrograph's cursor reads the level its pixel
shows.

Where nothing was measured no digits are shown: a level at or under −200 dBFS (below what a
24-bit path and the longest FFT leave) reads `< −200.0 dBFS`, in the cursor, the peak list and
the spectrograph; a transfer magnitude or an impulse response's dB value there `< −200.0 dB`
(the ETC's limit is −200 dB re full scale, written re its peak). In dB SPL the level is
written as it is: its limit depends on the input's sensitivity.

A long FFT updates every eighth of its window (about 6/s at 65 536 points; more overlap adds
work but no information); a short FFT steps by 1024 samples at 48 kHz (about 47/s; the step
scales with the rate), or by half its window when that is shorter. A new spectrum shows the
display frame it arrives; one that updates slower than 30 a second **glides** in over that one
display frame; the cursor, the **H** marks and the peak list read the drawn points,
peak hold and captures use the newest spectrum itself, and stale,
stopped or reconfigured measurements are drawn as they are. The spectrographs (flat and 3D)
scroll on the display's clock, the same distance every display frame, with the newest
spectrum in as it arrives; when the frames stop they stand still. Settings › Display ›
Spectrum "jumps to each new frame" turns both off (RTAs too): each frame is drawn where it
lands.

**B** steps the curves through three styles: **line**, **fill** (the same line over a faint
area in the trace colour down to the bottom of the plot) and **bars**. Bars show band power,
so only RTA traces become bars; a narrowband spectrum in bars is drawn as the line, since a
one-bin tone as a bar would be thinner than a pixel. The fill follows the line exactly: a
tone stays a spike, a gap in the line is a gap in the fill, stale traces dim, and the peak
hold stays a line on top. **P** steps the peaks (below): the peak hold is the highest level
of each bin since it was turned on, in every result the rig measured, drawn as a thin line
over the curve; new settings or another calibration on the input start it over.

The style, the peak mode and the spectrograph's history and colours belong to the
measurement, not the app or the pane: **B**, **P**, **Shift+B** and the colour maps change
the spectrum pane's measurement and say so (`Spectrum 1: fill`). The daemon keeps them, so
every connected app draws it alike and a session restores them; a curve ticked into another
measurement's pane, and each stored trace, draws with its own measurement's style.
The pane's own view (**G**) and plot chrome (**T**) stay the pane's: they are about the space
on this screen, and two panes on one measurement may well want a spectrograph in one and the
plain spectrum in the other.

#### Peaks on a spectrum

**P** steps the measurement through peak hold and peak tracking, as it does on a transfer
pane: see [Peaks (P)](#peaks-p).

#### Harmonics of a sine

While the generator fires a sine, every live spectrum reads it, and its pane (the flat
spectrograph too) shows the **harmonics plate** in the plot's bottom-left corner,
left of the fundamental so it covers none of the harmonics it names, above the window
labels of a multi-resolution spectrum: a plate like the others, to drag, size and
double-click back. Start the sine from the app by choosing *Sine* in the stimulus bar (**0**)
([The stimulus bar](#the-stimulus-bar)), or from the command line: `ac2 gen sine
--freq 1khz --out 1 --level -20dbfs`. The plate goes when the sine stops,
and **T** to traces only hides it with its marks.

```
sine 999.02 Hz · on bin
H1  −12.3 dBFS
H2  −96.4 dB
H3  −101.2 dB
H4  < −118.0 dB
H5  < −119.0 dB
H6  < −120.0 dB
H7  < −121.0 dB
H8  < −122.0 dB
H9  < −123.0 dB
H10  < −124.0 dB
THD  −95.1 dB · 0.00176 %  (20 Hz–20 kHz)
THD+N  −88.0 dB · 0.00398 %  (20 Hz–20 kHz)
```

- **sine** — the generator's frequency to a hundredth of a hertz, and whether it is a bin
  centre of this spectrum's FFT (*on bin*) or not (*between bins*).
- **H1** — the fundamental's level, as the cursor reads a tone there: dBFS, or dB SPL on a
  calibrated input.
- **H2, H3, …** — each harmonic that stands at least 6 dB above the floor around it, in
  dB re the fundamental, named and coloured as on the sweep's distortion view. Each is
  marked on the curve with a diamond and its name in the same colour (H1 too). Harmonics
  are read up to the 10th, as far as they lie below half the sample rate.
- **`H4  < −118.0 dB`** — a limit, not a reading: this harmonic does not stand out of
  the floor, so it is below its floor and by how much cannot be known. It has no mark.
  Every harmonic keeps its own row, read or not, so the plate keeps its size and each
  value its place while harmonics come and go at the floor.
- **THD** — the power of the harmonics that were read in the band, re the fundamental,
  in dB and percent. It is a figure where all the harmonics in the band together stand 6 dB
  above their floors, as in level steps; otherwise a limit, `THD  < −112.3 dB  (20 Hz–20
  kHz)`, even when one harmonic alone shows: every harmonic at its level or its floor,
  whichever is higher. No row reads under −144.4 dB, what a 24-bit sample resolves. With no
  harmonic in the band at all it says so
  (`THD  — · no harmonic in band`). Harmonics above the band keep their rows but count in
  neither figure.
- **THD+N** — everything in the band but the sine and DC, re the sine. It is not read
  from the spectrum's bins but by fitting the sine to the input's own samples (its
  frequency, how fast that changes, its level and phase) and measuring what is left, so it
  reads the same on a bin or between bins, with any window, and from a source on another
  clock. A mic curve weighs what is left as it weighs the spectrum. The band is 20 Hz to
  20 kHz, or to half the sample rate when that is lower (`20 Hz–16 kHz` at 32 kHz), the
  same on both rows. Where most of what is left lies right beside the sine (within four
  bins: the sine's own wander or modulation, not distortion or broadband noise) the row
  adds `· mostly beside the sine`. Hovering over the plate tells where the fit found the
  sine (`sine fitted at 1000.0123 Hz`), its offset from the generator's frequency in ppm
  when the fit can tell (when it exceeds three times the fit's own uncertainty), and how
  much of what is left lies beside it.

THD+N is a figure only while the sine holds still from one fit to the next (a fit every
half FFT length); otherwise the row says why, without a value, and its average starts
over:

- `THD+N  — · sine at 1000.40 Hz · frequency moving`, `· level moving`, `· sweeping` (the
  frequency changes faster than any clock drifts: a sweep or a retune);
- `THD+N  — · sine at 1000.40 Hz · not the generator's 1000 Hz` (a steady sine further
  from it than two crystals can be apart, 300 ppm);
- `THD+N  — · settling` (the sine just started or changed: the round trip and one FFT
  length have not passed yet, or no two fits agree yet);
- `THD+N  — · no 1000 Hz sine on this input`;
- `THD+N  — · fundamental too low for this FFT length` (fewer than 8 periods in it);
- `THD+N  — · sine outside 20 Hz–20 kHz`, or `· sine too near half the sample rate` (within
  two bins of it, where the sine's own image beyond fs/2 is too close to tell apart).

*Frequency moving* also stands for a block the fit cannot settle on one sine in, such as a
stronger tone (hum) a few bins beside it; the fit then tries again after a pause of under
2 s. Few periods in the FFT (a low sine, a short FFT) let the harmonics pull each fit a
little, differently every time; the gates allow for that, so a steady low sine with
ordinary distortion still reads. The same allowance means a heavily distorted low sine
that slowly glides (a few hundred ppm per second at 25 Hz) still reads too; its THD+N
then counts the glide as noise, so the figure stays honest but is not the device's alone.

The harmonics and THD are still read from the averaged spectrum: after a change of the
sine they read `settling` (`THD  — · settling`) until the average holds only the new
sine (a FIFO's frames, or three time constants). THD+N and the harmonics settle apart,
and in steady state the two figures agree within their spread, not to the digit.

When the spectrum cannot read the sine, the first line says why (`sine 1000 Hz · not read:
a rectangular window needs the sine on a bin`, `… the sine is too low for this FFT length`,
`… the sine is above this spectrum's range`, `… no sine on this input`) and every other row
keeps its place in grey without a value (`H2  —`, `THD  —`): a sine read in one moment and
not in the next does not fold the plate away. A ratio never reads below
−144.4 dB, what a 24-bit sample resolves: a digital loopback of exact silence around the sine
shows `< −144.4 dB`.

**On bin or between bins.** A sine on a bin centre fits a whole number of periods in the
FFT: the window leaks nothing of it and the reading is exact with any window.
The bin lock, on unless the sine is played `--as-typed` (in the app: the bar's lock item),
puts it on a bin of every running spectrum at once
([Bin lock](#the-stimulus-bar)); the plate's first line shows what was played. Between bins the window spreads part of the sine around
it, under the harmonics' floors; THD+N does not depend on it.

**Which window.** On a bin: any; rectangular has the lowest noise floor and is read only
there. Between bins (a sine from another source, a fixed frequency): Blackman-Harris,
whose leakage lies below any converter's floor; Hann's skirt can hide harmonics near the
sine. THD+N reads the same with every window.

**What the floor is.** The harmonics are those of everything between the generator and the
input: the interface's own converters included. Without an analogue notch on the
fundamental in front of the input, a device cleaner than the interface reads as the
interface; measure the interface alone (output looped to input) first to know that floor.

#### Level over the band

While no sine is read, the same plate reads the spectrum's level over the audio band:

```
20 Hz – 20 kHz  −107.8 dBFS
```

It is the power of every bin in the band, unweighted, each counted by the share of its
width inside it, and the window's spread taken out, so a white noise reads its RMS in the
band and a sine its own level, with any window. The band ends at half the sample rate when
that is lower (`20 Hz – 16 kHz` at 32 kHz), and with an FFT so short that its bins are
wider than 20 Hz it starts above DC's leakage.

It is read from the averaged power before smoothing, so tone and density read the same;
dBFS, or dB SPL on a calibrated input, with the mic curve applied. Until the average has
filled (FIFO *n*: *n* frames; exponential: five time constants; off: one frame) since the
measurement started, the average was reset or the input restarted, the row says
`settling`. The plate turns to the harmonics when a sine fires, and back when it stops.
A captured spectrum trace keeps the figure with its window and averaging
(`ac2 trace show`, the CSV export). From the command line: `ac2 meas noise <meas>`.

#### Fixed or multi-resolution

A spectrum's **FFT length** is one FFT (`64 pt` … `65536 pt`, default 65 536) or
**multi-resolution** (`multi-res 1/48 oct`; 1/12 … 1/96 oct). One FFT has one window for all
frequencies: 65 536 points resolve 0.73 Hz at 48 kHz but take 1.4 s to see a change; 2048
follow within 43 ms but cannot separate anything closer than 23 Hz. Multi-resolution runs
six FFTs, each half as long as the one before, and shows each frequency from the suited
window: at the low end as fine as 65 536 points at 96 kHz (1.46 Hz bins), at the top a
window of about 21 ms ([multires-spectrum.md](design/multires-spectrum.md)).

At 96 kHz (at 48 kHz the windows are the same length, half the points):

| Frequency | Windows | Updates every |
|---|---|---|
| below 203 Hz | 683 ms | 85 ms |
| 203 – 406 Hz | 683 + 341 ms | 85 / 43 ms |
| 406 – 812 Hz | 341 + 171 ms | 43 / 21 ms |
| 812 Hz – 1.6 kHz | 171 + 85 ms | 21 ms |
| 1.6 – 3.25 kHz | 85 + 43 ms | 21 ms |
| 3.25 – 6.5 kHz | 43 + 21 ms | 21 / 11 ms |
| above 6.5 kHz | 21 ms | 11 ms |

Between two windows' frequencies a column blends both, so a level never steps.

- **Level**: density by default (`dBFS/Hz (density, multi-res)`): on white noise it agrees
  with a 65 536-point spectrum within 0.15 dB rms over every column. **Tone**
  (`dBFS (tone, multi-res)`) reads a sine at its RMS level, but broadband sound then reads
  in a bandwidth that grows with frequency (about 1/64 octave from 203 Hz to 6.5 kHz):
  pink noise reads flat, white rises 3 dB/octave, and pink reads about **15 dB higher** at
  3 kHz than on a 65 536-point FFT at 48 kHz though nothing changed but the analyzer.
- **Window edges**: a faint dashed line marks each window's frequency, labelled with its
  length, on the spectrum and the spectrograph; the cursor names the windows behind its
  column (`1.00 kHz · 171 + 85 ms windows`). The low columns change only when their long
  window has a new frame. Columns below what the longest window resolves at the chosen grid
  (below about 101 Hz at 1/48) are shaded as by the
  [resolution marker](#resolution-and-the-resolution-marker), whose toggle hides both.
- **Averaging** counts frames of every window alike: `FIFO 16 frames` averages the top over
  16 × 11 ms, the bottom over 16 × 85 ms. At most 128 frames.
- **Captures** keep the multi-resolution columns.
- Cost: about 4× one 65 536-point FFT — about 2 % of one core at 96 kHz on a current
  desktop, an estimated 5–7 % on a 2011 laptop (Core i5-2415M).

#### Averaging (spectrum and RTA)

Spectra and RTAs start **unaveraged**: each result is one frame, so fluctuating sound jumps
by several dB. Averaging is always on **power**, never dB (0 dB and −20 dB average to −3 dB,
what an integrating meter reads).

| Averaging | Reads | CLI (`--average`) |
|---|---|---|
| `off` | each frame as it comes | `off` |
| `exp τ 2 s` | exponential: older sound fades with time constant τ; until τ has passed, the plain power mean so far | `exp:2s` |
| `FIFO 32 frames` | the mean of the last 32 frames, each counted equally in time | `fifo:32` |
| `FIFO 64 frames` | the mean of the last 64 frames, each counted equally in time | `fifo:64` |

A spectrum's frame is one hop of its FFT (0.18 s at 65 536 points, 48 kHz; for short ones
the whole number of device periods nearest a display frame, 768 samples = 16 ms at 48 kHz
with 256-sample periods; half the window or less for the shortest), so a FIFO's span depends on FFT length; an RTA's frame is one result interval,
about 1/60 s. A time constant means the same for both, so the dialogs list those first. A
spectrum FIFO holds at most 511 frames at 65 536 points; an RTA's at most 65 536.

- **New spectrum** / **New RTA** have an *Averaging* field (**←/→**); *Edit measurement…*
  changes it, the input, name and smoothing or bands, and keeps the rest. A CLI setting the
  list does not offer shows as it is, in its place among the others.
- An RTA's dialogs also set its lowest and highest band (*From*, *To*: 20 Hz and 20 kHz by
  default; the bands those two frequencies lie in are the first and the last, so thirds run
  from the 20 Hz band to the 20 kHz one) and its *Weighting* (**Z (flat)** by default, A or C); `ac2 meas new rta`:
  `--from`, `--to`, `--weight`.
- **New transfer** / *Edit measurement…* have an *Averaging* field too: the mean of the last
  2 … 128 blocks, `FIFO 8 blocks` by default. More blocks are steadier and slower to follow.
- A spectrum's dialogs also pick *FFT length* (64 … 65 536 points, or multi-resolution
  1/12 … 1/96 oct) and *Window* (Hann, Blackman-Harris, flat-top, rectangular); the hint
  says what it gives at the stream's rate (`0.73 Hz bins · 1365 ms window · 5.7 updates/s`;
  `0.68 s window at LF … 21 ms at HF`). A new resolution or window restarts a running
  spectrum. A spectrum named in a math trace keeps its resolution (operands share one bin
  grid); its window changes freely.
- The list says it: `RTA  Room · running · avg FIFO 2400 frames`; so does `ac2 meas list`.
  A transfer always averages; its row says how where that is not the default 8 blocks:
  `avg FIFO 16 blocks`.
- **R** restarts the average; so does changing it.

```sh
ac2 meas new rta --input 2 --name room --average exp:2s
ac2 meas new spectrum --input 2 --name fft --average fifo:16
ac2 meas set room --average fifo:2400     # about 40 s of RTA results, a plain power mean
ac2 meas set main-l --blocks 16           # a transfer measurement's averaging
ac2 meas set fft --fft 8192samples --window flattop
ac2 meas new spectrum --input 2 --name live --resolution multi      # multi-res 1/48 oct
ac2 meas set live --resolution multi:1/96
ac2 meas set live --fft 65536samples                                # back to one FFT
```

### Spectrograph

**G** in the spectrum pane steps spectrum → **spectrograph** → 3D spectrograph, one view a
pane ([spectrograph.md](design/spectrograph.md)). The spectrograph takes the whole pane:
frequency runs across on the spectrum's axis, time down with the newest at the top, level as
colour (viridis by default). The colour bar spans the pane's level axis, so the level-axis
keys change the colours.

- **Shift+C** on a pane showing the spectrograph (flat or 3D) steps the colour map of
  the pane's measurement (palette *Previous colour* steps back), and the palette
  (`spectrograph colours`, `magma`, …) picks one: viridis, magma, inferno, cividis, grey or ice. Magma, inferno and grey stay
  dark for most of their range, easier on the eyes in a dark room; ice (deep blue to pale
  blue) is made for the 3D view; all six are perceptual (brighter is always louder) and
  colour-blind safe. The measurement keeps it (`ac2 meas set
  <meas> --colours magma`), and the colour bar follows it.
- **Shift+B** steps the measurement's history 10, 30 (default), 60, 120 s (`ac2 meas set
  <meas> --span 60`); every length keeps a row per 33 ms. It starts afresh at each length
  and when the spectrograph comes into view.
- A click puts the cursor; its values are on the cursor values' plate (drag it, size it,
  as every plate): `1.00 kHz` over `4.2 s ago  −32.0 dBFS (tone)`, the level read as the
  spectrum's cursor reads it (a digital level signed: `+1.2 dBFS` is above full scale). The
  cursor stays on the sound it was put on: live, it moves down with it, its age counting up,
  until it leaves the history.
- A sound stands at the time it was made: each row is at the middle of the audio it was made
  from, frequency by frequency with multi-resolution. So the strip under the top edge is
  empty: the spectra centred there still need audio to come. It is about half the FFT's
  window high (0.7 s at 65 536 points and 48 kHz, 0.2 s at 16 384) and longer with FIFO
  averaging. Exponential averaging starts a sound on time but trails it off later. A long
  window still blurs a sound over its length: for exact times take a shorter FFT or
  multi-resolution.
- The legend plate names the measurement, as in the spectrum. While the
  measurement's peaks track (**P**), each is a box at its frequency on the top (newest)
  edge with its rank under it, listed on the peak list's plate.
  While the generator fires a sine, the harmonics plate reads it as in the spectrum
  ([Harmonics of a sine](#harmonics-of-a-sine)), without marks.
- Time without frames (STALE, stopped) is a gap, never the last spectrum stretched. Where a
  pixel covers several frames or frequencies it shows the highest level, so short events
  and narrow tones are never lost.
- A stopped measurement keeps its spectrograph (`stopped`); changing FFT length, band
  fraction or calibration starts it over. The app builds it from the frames it already
  receives; nothing is kept while it is hidden.

**The spectrum and its spectrograph at once**: two panes on the measurement. With the
spectrum pane focused, **N** splits it (the new half shows the same measurement), then
**G** on one half: it shows the spectrograph, the other keeps the curve. Stacked
(**Shift+N**), the two share the frequency axis's pixels.

**Two spectrographs side by side**: with the spectrum pane focused click `Spectrum 1`'s
row; **N**; drag `Spectrum 2`'s row onto the new half;
**G** on each half. Each half keeps its measurement and view.

### 3D spectrograph

One more **G** after the spectrograph shows the same history as a **3D spectrograph**
([spectrograph-3d.md](design/spectrograph-3d.md)): frequency across the floor on the
spectrum's span, time receding into the distance with the newest row at the front, a spike
per frequency and moment, as tall as its level. **G** once more is the spectrum again;
**Shift+G** walks back.

| Key | In the 3D view |
|---|---|
| **← / →** (or **Ctrl+← / →**) | orbit the camera left / right (15° a step, ±80°) |
| **PageUp / PageDown** | tilt up / down (5° a step, 2° … 75°) |
| **I / O** | dolly in / out |
| **Home** | reset the camera (frequency left to right, just above the floor) |
| **S**, **R**, **P**, **Shift+B**, **J** | start/stop, reset average, peaks, history span, offset, as in 2D |
| **Ctrl+I / O**, **Ctrl+↑ / ↓**, **Shift+Home** | the level range: it sets the heights |

- **Heights**: a spike is as tall as its level over the level range: none at or under the
  bottom, the ceiling line at the top. A level above the top keeps growing at the same dB
  per height, its colour the map's top, so a hot peak stands out above the ceiling (stop
  and orbit to look at it); at two spans above the top it stops growing.

- **Axes on demand**: the frequency, time and height labels, the floor grid and the
  ceiling line cover the skyline, so at rest the view is the spikes on their floor, the
  legend plate and the caption. The axes show while the pointer is over the view or for a few seconds after a
  touch, a click, a camera move or a level-range change, fading in and out. **T** still
  sets which of them show; *traces only* keeps them hidden even then. An exported PNG
  always has them.
- **Mouse**: drag orbits and tilts (a drag down looks from higher; **Settings › Display ›
  Invert vertical drag** off: a drag up does, touch the same), the wheel or a pinch dollies; Ctrl+wheel and
  Shift+wheel still zoom and pan the level range. The camera is kept with the pane and the
  measurement's layout. The palette's cursor steps do nothing here: the cursor is put
  with the mouse.
- **Stereo, the lake mirror**: compare a second live spectrum into the pane's measurement
  (**C**, e.g. the right channel into the left's pane) and the 3D view draws it mirrored
  below the floor, as if a perfectly still lake lay between the two: the pane's own
  measurement stands on the floor as always, the compared one hangs down from it, the same
  frequency and age meeting at the same point of the surface. Both halves share the level
  range, the frequency span and the colour map; each draws its own display offset. The
  camera aims at the floor line so both halves are framed. The legend lists the upper
  channel first, then the mirrored one tagged `mirrored`; the caption names both. Of
  several compared spectra the first in compare order is mirrored, if its history span is
  the pane's; a stored trace is never mirrored. The cursor, the pointer's mark and the
  peaks (**P**) read the upper channel only. Clear the compare and the view is the single
  skyline again.
- **Cursor**: the spike under the pointer is marked with a light line and a ring at its
  tip; a click (or tap) puts the cursor on that spike: drawn thick in the cursor's colour
  on a dark edge, with a box at its tip, its frequency, age and level read on the cursor
  values' plate as in 2D (the cell's level: the highest of the bins and frames it covers).
  The spike marked is the one the pixel shows: of spikes covering the pointer the
  highest; off them, the nearest within a few pixels. Live, the cursor's spike moves back
  with its row, its age counting up; stop the measurement (**S**) to pick in a still
  picture. The cursor is the 2D views' too: **G** back reads the same frequency and time.
  **Shift+T** takes it off; *traces only* hides it and the mark.
- **Legend**: the same plate as in 2D, moved and sized the same way; a click on its row
  selects the measurement. With the lake mirror it has a row for each channel.
- **Peaks**: while the measurement's peaks track (**P**, set one **G** back: the key is
  the 2D views'), its five peaks stand as boxes on the front (newest) row, each labelled
  with its row of the peak list (rank, frequency, level: `1  1.00 kHz  −32.0 dBFS`) on a
  plate; a peak higher than its cell's spike sits on the
  spike's top, its label keeping the peak's level. They show at rest, without the axes;
  *traces only* hides them.
- **Colour** is the loudest spike along the line of sight, so a tall peak behind a low row
  still shows its colour. Read levels from the heights against the level ticks, or with
  the cursor. The *ice* colour map (palette
  *Colour map ice*) is made for this view; every map works in both.
- **The level range follows** the content here as in 2D (*The level axis follows the
  content* above): the spikes' heights glide with a move. An orbit, tilt or dolly counts as
  a hand on the pane.
- **Narrowing the level range** (Ctrl+I) turns the slab of noise into terrain. For music,
  e.g. −60 … 0: hot masters reach −5 … 0 dBFS per bin; with a lower top they rise above the
  ceiling line, all in the colour map's top colour.
- **The frequency span** follows the spectrum's: change it in another pane, or one **G**
  back, zoom, then **G** again.
- **Settings › Display › 3D quality**: *Auto* (by the GPU; the row says which it picked),
  *Full*, *Lite* (fewer, coarser spikes at half resolution, for an integrated GPU such as
  Intel's) or *Bare* (Lite without the glow). A forced tier is named in the caption; an
  exported PNG is always Full.
- **Settings › Display › 3D spike count** (**K** fewer, **Shift+K** more in the 3D view, as
  smoothing coarser / finer on the spectrum): *16×* the normal count, *8×*, *4×*, *2×*,
  *Normal*, *½*, *¼*. Columns and rows scale together, so the floor keeps its look: more
  spikes are finer in frequency and time at more GPU time; fewer are wider apart. Both
  halves of a mirrored view follow it, and so does an exported PNG. A step that draws no
  more spikes than the one below it where it is drawn says so in its toast and on the
  Settings row (naming the half when the two halves of a mirrored view differ): *Lite* and
  *Bare* quality draw 4× at most; a row is never shorter than one history slot (1/30 s), so
  on a 10 s history 16× is finer in frequency only; and past 4× the columns stop at the
  spectrograph's own rows (96 an octave), so on a span zoomed to a few octaves 8× and 16×
  draw as 4× in frequency; the rows stay finer in time.
- **Smoothing** in the 3D view: palette *Smoothing 1/6 oct* … *Smoothing off* (and
  *Smoothing coarser / finer*, unbound there) set the measurement's smoothing as on the
  spectrum; the rows that arrive after it are smoothed, the older ones stay as they came.
  **G** never changes it.
- **A Raspberry Pi (V3D GPU) has no 3D view**: it cannot fill the spikes in time even on
  *Bare*. **G** / **Shift+G** skip it, a layout that names it shows the 2D spectrograph with
  *3D needs a faster GPU* in its caption, and 3D quality reads *unavailable on this GPU*.
- `keys.toml` rebinds are per section: the 3D view's keys are in `[spectrograph_3d]`, and a
  key rebound in `[spectrum]` is not carried into it.

### Resolution and the resolution marker

**Resolution** is how many points per octave a transfer or sweep curve has: **1/12, 1/24,
1/48 (default) or 1/96 oct**. It is the grid the curve is computed on, not smoothing. A
transfer has one finer step, **bins**: the analysis's own FFT bins. Its curve is the 1/96
grid until you zoom in: once the bins of an FFT window land at least a pixel apart, the
curve is drawn through those bins instead, one point per bin, where they are finer than the
grid (at 48 kHz above about 1.6 kHz, 410–810 Hz and 135–200 Hz; at 1/96 below those every
column already holds a bin). On a 1900-pixel-wide plot the full 20 Hz–20 kHz view shows the
135–200 Hz bins; 10–20 kHz shows the 12 Hz bins of the top window. The cursor then reads the
nearest bin and says so (`15.0 kHz · 12 Hz bin`), a grid column reads `1/96 oct`, and the
peak and notch jumps run over the bins as drawn; the curve's legend adds `bins` while any
are drawn. Where two windows hand over the grid is drawn, and the cursor adds `grid` there
while a neighbouring window draws its bins, with the resolution marker on or off. Smoothing
keeps that curve on the grid; the unwrapped phase and group delay exist on the grid only, so
with either chosen every transfer pane draws and reads the grid, its magnitude and coherence
too; a peak hold or peak tracking (**P**) keeps a whole pane on it. Whenever a setting keeps
a curve on the grid its legend says which, one reason, the curve's own smoothing first:
`bins (grid: smoothed)`, `bins (grid: unwrapped phase)`, `bins (grid: group delay)`,
`bins (grid: peak hold)`, `bins (grid: peaks)`. Zoomed out with none of these, it says
nothing. A capture is a 1/96 trace. A transfer math trace (a difference, ratio, sum or average) digs down the same way
when all its operands are live transfers at bins with the same rate and LF window: each bin
is the operands' own bins combined, and a stopped math shows bins only for the stages that
were on screen when it stopped. With a stored trace, an operand at 1/96 or another LF
window, one left out or stopped, it stays on the 1/96 grid; an alignment always does.

- **Setting it**: *Resolution* in the New / Edit dialogs (a transfer's also offers `bins`),
  `ac2 meas new tf|sweep … --resolution 1/96`, `ac2 meas set <meas> --resolution 1/24`
  (`--resolution bins` for a transfer only; `ac2 ir capture --resolution`). The list shows
  a non-default one (`resolution 1/96 oct`, `resolution bins`). A transfer restarts its
  averaging on change; a sweep uses it from its next run.

Every estimate has a **resolution cell**, 1/T for a window of T seconds. Where it is wider
than a grid column, neighbouring columns share one estimate. The **resolution marker**
shows where: a faint grey shade with dashed edges, and the cursor says it
(`52.0 Hz · 1 Hz bins` on a live transfer curve, `coarser than 1/48 oct (interpolated)`
on a sweep).

- **Transfer**: the curve runs from 7.8 Hz to the top of the band the stream's rate
  measures (0.45 of the rate: 21.6 kHz at 48 kHz, 86 kHz at 192 kHz). The FFT ladder's
  longest window is about 1 s. At 96 kHz: 1/48 is marked below about 68 Hz; 1/96 below about
  135 Hz, about 200–410 Hz and 1.6–3.3 kHz (at 48 kHz the last is 810 Hz–1.6 kHz); 1/24
  below about 34 Hz; 1/12 below about 17 Hz. There the columns are narrower than the FFT
  bins serving them: below the lowest edge many columns hold no bin at all, and above a
  crossover the longer window's finer bins fill some columns between the wider ones. A live
  curve draws every column that has an estimate as a **point** and joins the points with a
  straight line across the columns without one, so the line between two points is no
  detail, only the way to the next estimate. The marker says how wide the bins of the
  serving window are, as the daemon states them (`below 68 Hz: 1 Hz bins`, `200 Hz–410 Hz:
  2.9 Hz bins` at 1/96 and 48 kHz; with the 4 s LF window `below 17 Hz: 0.24 Hz bins`). A
  column empty for another reason (no reference energy, protection) still breaks the line,
  and wrapped phase still breaks where it wraps. The cursor reads the nearest point, and
  peak and notch jumps, the mark's comb reading and the tracked peaks read the points as
  neighbours, so a room mode down there can be jumped to. A math trace of live transfers
  marks where its operands do, at the widest bins among them.
- **Alt+K** / **Alt+Shift+K** step the focused transfer pane's measurement one
  resolution coarser / finer (1/12 … 1/96 octave, then `bins`), as **K** steps smoothing. Unlike
  smoothing it restarts the measurement on the new grid: the averages fill again. Coarser
  moves the marked range down (1/24: marked below about 34 Hz; 1/12: below about 17 Hz).
- **LF window** (New / Edit dialog, `ac2 meas new tf … --long-lf`): **4 s** adds a longer
  window for the bottom octaves, for subwoofers: 1/48 is then marked only below about 17 Hz
  (1/24 below 8.5 Hz). Those columns need four times as long to settle, so keep **1 s** for
  aligning by phase and use 4 s to see detail below 68 Hz.
- **Fast LF settle** (New / Edit dialog, `--fast-lf 1s`): with *Depth* on **fast LF**, the
  longest time the low stages average over, 1 s by default. Shorter follows a change sooner
  and is less steady; with equal confidence it does nothing.
- **Outside the mic curve**: where a transfer, spectrum or RTA curve runs below the lowest
  or above the highest point of the mic's curve file it is not corrected for the mic. The
  same shade marks it, and the cursor says `outside the mic curve`.
- **Still averaging**: after a start, a reset or a delay change the low end of a transfer
  curve fills last (its windows are the longest; with the 4 s LF window it takes four
  times as long). The same shade marks the part still filling until it has its full
  depth, and the cursor says `still averaging`. An RTA's low bands have no level at all
  until their filters have filled after a start or a gap in the audio, under the same shade:
  0.5 s in third octaves, 3.7 s in 1/24; its averages and holds begin after that. Where several of these apply the cursor
  lists them all.
- **Sweep**: the window is the gate (or the response up to the noise); its edge is about
  69/W Hz at 1/48 (138/W at 1/96) for W seconds: an ungated room response marks at most the
  lowest columns, a 10 ms gate everything below about 7 kHz. The curve is **interpolated**
  there. Harmonic order k read in a window of W has cells 1/(k·W) wide on the
  fundamental's axis, so the distortion pane's edge sits higher;
  [LF harmonics: fine](#low-frequency-harmonics-lf-harmonics-fine) moves it down (to less
  than half). Distortion is drawn 1/24-octave band-averaged; the marker there refers to the
  harmonic estimates.
- Stored transfer captures and math traces carry no marker; sweep runs do.
- Settings › Display › Resolution marker turns it off (on by default).

### Smoothing

**K** coarser (off → 1/48 → 1/24 → 1/12 → 1/6 → 1/3 octave), **Shift+K** finer, palette
*Smoothing 1/6 oct* … sets a step. Transfer, spectrum and sweep panes; the keys set every
live curve the pane draws, its own and the compared ones. The title and each transfer or
sweep legend row say the smoothing; a spectrum legend row says it when the pane's curves
differ.

- **Transfer functions** smooth the magnitude (power) **and the phase**, so phase, unwrapped
  phase and group delay read the smoothed curve. Phase is unwrapped within each run of valid
  columns before averaging, so a wrap never drags it toward 0°. That needs the delay set: a
  residual delay of more than about 34 periods (3.4 ms at 10 kHz) turns the phase more than
  half a turn between columns, beyond unwrapping — set the delay (**X**, **D**) first.
  *Smoothing mode* in the transfer and math dialogs (`--smooth-magnitude-only`) set to
  **magnitude only** leaves the phase as measured (`mag only`).
- **Shift+P** steps the focused pane's phase view: **wrapped → unwrapped → group delay →
  wrapped**; another transfer pane keeps its own.
- **Group delay** is the slope of a coherence-weighted line fit to the
  unwrapped phase over a span around each column, not a two-neighbour difference: on a
  48/octave grid neighbours are 3 % apart, so hundredths of a degree of phase error would
  swing LF group delay by tens of percent. The span is 1/12 octave or the phase smoothing
  when wider; the title says it (`Group delay ms · 1/12 oct`).
- **Spectra** are smoothed as power over a fractional-octave window on the bins; a smoothed
  spectrum no longer reads a sine's level, so the axis says `(tone, 1/6 oct smoothed)`.
  The generator's sine and its harmonics read on the plate are the exception: they stay at
  their own level, the rest smoothed
  ([How a live spectrum is drawn](#how-a-live-spectrum-is-drawn)). The axis then says
  `(generator's tones unsmoothed, rest 1/6 oct smoothed)`, the legend row `1/6 oct,
  generator's tones unsmoothed`, and the cursor or a peak on one of those tones
  `(generator's tone, unsmoothed)`; a pane too narrow for that says `(rest 1/6 oct
  smoothed)` and `(tone, unsmoothed)`. A tone that is not the generator's (hum, a note) is
  part of the rest and is smoothed. Where one curve of a pane
  has its tones kept out and another at the same smoothing has none, the axis says
  `(rest 1/6 oct smoothed)` and each legend row its own.
  Spectra start unsmoothed (`ac2 meas new spectrum --smooth 6`).
- **RTA** bands already are fractional-octave: **K** says so and changes nothing.
- **Sweeps**: on a sweep pane **K** smooths the run it shows (or the selected run): its
  response as a transfer function, and each order, the reference's orders and crosstalk as
  magnitudes (they are levels re the fundamental), so the orders read at the response's
  smoothing; THD is the sum of the smoothed orders, so it never reads below one of them.
- On a **live measurement** the keys act on the focused pane's measurement and on every
  measurement compared into that pane (**C**) and shown there, so its live curves read at one
  smoothing (the key tip says `K smooth all shown`); a curve hidden (**A**) keeps its own. At
  the last step a compared curve at another smoothing still comes to the pane's; nothing
  restarts. A smoothed curve's legend row always names its smoothing (`Spectrum 1 · 1/6
  oct`), as a narrow pane or one of mixed units may not show it on the axis. When the
  curves of one pane are at different smoothings (a compared measurement set elsewhere, a
  stored trace) the unsmoothed rows say so too: `Limiter R · cmp · unsmoothed`. The math
  curves of a compared measurement the pane draws are smoothed with the rest.
- On a **stored trace**: select it (**V** / **Shift+V**, or click it), then **K** on a
  pane that draws it, which names it in its title (`Sweep 2: smoothing off`). On a pane
  that does not draw it **K** stays with that pane's measurement. Back to live: **V** past the last trace, click
  the trace again, palette *Select live*, or select a measurement.
- CLI: `ac2 trace smooth <trace> 1/12` (`1/3` … `1/48`, `12`, `none`); a transfer or sweep
  trace keeps its mode unless `--phase` or `--magnitude-only`.

Smoothing never changes stored data: captures keep the unsmoothed curve (starting with the
measurement's smoothing); averages and math traces combine unsmoothed curves.

#### Banners

Banners say what is wrong rather than show a misleading curve: **NO REFERENCE**, **NO
SIGNAL**, **CHECK ROUTING**, **CLIP**, **STALE** (with the age: `STALE · 3.2 s`), **NO DELAY
ESTIMATE**, **CLOCK DRIFT** (in ppm: the output against the loopback input; not on a pane
that measures only inputs of a rig stated to share the clock; while a sweep plays its detail
says *measured before the sweep*), **OUTPUT TIMING JUMP**, **AUDIO STOPPED** (with the
reason), **DAEMON NOT RESPONDING**, and for math traces **AVERAGE · 3 OF 4 POSITIONS** / **NO AVERAGE** / **NO RESULT**.

#### Headroom advice

A transfer pane may add one last info banner (coloured as NO DELAY ESTIMATE) about the
stimulus level. It is advice only: nothing in ac2 changes a level by itself.

- **LOWER STIMULUS · ref peak −1.5 dBFS**: the reference input's peak came within 3 dB of
  0 dBFS. The next crest of the noise may clip the reference, which spoils every value.
- **RAISE STIMULUS · about +18 dB**: the pane's coherence (median γ² of the columns the
  stimulus reaches) is under 0.70 *and* the measurement input reads under −70 dBFS RMS.
  The step aims the measurement input 3 dB past that threshold. Low coherence with a
  healthy input level is more likely reflections or noise in the room, which more
  stimulus does not cure, so then nothing is said.
- While this rig's generator plays, the step never goes past the **max level**:
  **RAISE STIMULUS · +4 dB to max level** (then raise the measurement input's gain), or
  **STIMULUS AT MAX LEVEL · −50.0 dBFS** (raise the measurement input's gain) when there
  is no room left.
- A measurement input with an SPL calibration applied is never told to raise its gain:
  the calibration holds only at the gain it was made at. The capped step says **meas
  input calibrated** instead, and at the max level the line reads **STIMULUS AT MAX
  LEVEL · noise-limited · meas input calibrated**: the coherence is as good as this
  stimulus and room allow.

The line does not show while a fault (CLIP, NO REFERENCE, CHECK ROUTING, NO SIGNAL) or
STALE is up: the fault comes first. While the daemon holds the average on a weak reference
(just after the stimulus dropped far), the line stays as it was. It does not flicker.
RAISE waits until the condition has lasted 2 s (coherence is still averaging after a level change). A line stays while
its reading is within 3 dB (γ² 0.05) of the threshold, and for 5 s after that. The raise
step changes only when it moves by 3 dB or more. **T** (plot chrome) leaves it, like every
banner, except in the stage view at traces only (the naked view), which draws no banner.

Settings → Display: *Headroom advice* on / off; *Advise lowering at* (reference peak
within 1 … 12 dB of full scale, default 3); *Advise raising at* (coherence under γ² 0.40 …
0.95, default 0.70); *… and* (measurement input under −80 … −30 dBFS RMS, default −70).
They are this app's settings (`ui.toml`, `[advice]`).

### Peaks (P)

**P** (palette *Peaks*) does the same on a transfer pane and a spectrum pane: it steps the
pane's measurement through **off → hold → tracking → off**, the toast naming the step
(`Sub: peaks: hold`). From the command line: `ac2 meas set <meas> --peak off|hold|track`
(`--peak` on `ac2 meas new tf|spectrum|rta` too). The mode is the measurement's, so every
client shows it, and so is the hold: the rig keeps it, and every app watching the
measurement draws the same line. The tracked marks are each app's own.
The transfer pane's IR view steps the same mode; it has no hold line, and tracking there marks
arrivals ([The impulse-response view](#the-impulse-response-view)).

**Hold** draws, as a faint line over the live curve, the highest value each column has
reached: a spectrum's level, a transfer function's magnitude. The rig takes in every result
it measures, so a burst too short for a slow link or a busy screen to show is in the hold.
Invalid columns add nothing to it, nor do a transfer function's coherence-blanked ones.
**R** starts it over for every app watching the measurement, as does turning hold on again;
a change of the measurement's frequency grid drops it. Turned on while the measurement is
stopped, it shows from the next start.

**Tracking** marks the five highest peaks and the five deepest dips of one curve and lists
them on the **peak list**, a plate you can drag and size ([Moving the plates and their text
size](#moving-the-plates-and-their-text-size)): `max` and `min`, each row rank, frequency
and value, strongest first, always five rows each (a place with no peak reads `—`, so the
list keeps its size and the rows their places as peaks come and go; such a row is grey, and
the list stays, all grey, while the curve has no peak at all) (`1  1.00 kHz  −32.0 dBFS (band)` on a spectrum, the value's
quantity in parentheses as the cursor readout gives it; `1  1.99 kHz  +4.9 dB` on a
transfer function). Tracking draws no hold line: the marks and the list say where the peaks
are, and a hold line under them would only crowd them. One curve is tracked, not every
curve shown: ten marks per curve on several curves crowd the plot and the list would no
longer read at a glance.

Every pane marks them the same way: a peak is a box on the curve with its rank, a dip a
▼ with its rank under it; the list sits in the bottom-right corner (beside whatever is
dropped there).

- **Spectrum.** The pane's own live curve (the first live curve when the pane's measurement
  has none).
- **Transfer function.** The selected curve when the pane shows it (a click on its legend
  row selects it), else the pane's own. It reads the magnitude as drawn: smoothed, with its
  offset, without coherence-blanked or invalid columns.
- **Sweep.** The fundamental of the run the pane shows, read as a transfer function's
  magnitude, the list at the distortion plot's bottom right. A stored run has nothing to
  hold, so **P** there turns tracking on and off (`peaks: tracking`, `peaks off`), a
  switch of the pane kept with its layout as **E** is; on the response view only.

A peak is a maximum that stands at least 6 dB above the dips on both sides of it (each
dip the lowest point before the curve rises higher than the peak; an averaged noise floor
ripples by a few dB, so a mark always sits on something that stands out); peaks closer than
1/6 octave count as one, the stronger. A dip is the same upside down: a minimum at least
6 dB under the crests on both sides, the deeper of two within 1/6 octave. A narrowband
spectrum's peak or dip reads the vertex of the parabola through its bin and the two beside
it (within a fraction of a bin of a tone between bins); an RTA's reads its band's centre.
The value is the curve's own at that column, what the cursor reads, and the mark stands on
that column's drawn point; the frequency listed may lie a little beside it. Gaps, invalid columns
and a multi-resolution spectrum's unresolved columns hold no mark. Marks do not hop: a
marked peak or dip keeps its place unless a rival beats it by more than 3 dB, and keeps its
row unless the one below beats it by more than 1 dB.

On a transfer function, when four or more neighbouring dips are evenly spaced on a linear
axis (within 10 %), as the notches of a comb are (a copy of the sound arriving `τ` later
cancels every `1/τ` Hz), the list ends with the spacing, the delay it implies and the extra
path it stands for at the session's air temperature: `comb Δf 1.00 kHz · 1.00 ms · 0.34 m
@ 20 °C`. An uneven set shows nothing. The cursor mark reads the same comb from a chosen
pair of notches and asks for less: one third notch one spacing beyond the pair ([Cursor
jumps and the mark](#cursor-jumps-and-the-mark--shift-altd)). A spectrum's list has no
comb line: the gaps between a tone's harmonics are evenly spaced too, and would read as a
comb that is not there.

The spectrograph views of a measurement show its tracked peaks only, no dips: the flat
spectrograph marks them at the top (newest) edge with a box and rank, the 3D spectrograph
stands them on the newest spike at their frequency, and both list them on the same plate. A stopped curve shows
the marks of its newest frame; before any data there are none. **T** to traces only hides
every mark and the list, on both panes.

### Min/max (M)

**M** (palette *Min/max*) on a transfer pane's magnitude view or a spectrum pane's curve
view shades, behind each live curve and in its colour, the band between the lowest and the
highest value each column has had since **M** turned it on (on a stopped measurement: from
its next start): how far the curve wanders both ways, where the hold (**P**) keeps only the top. Whether it is shown is the
pane's: another pane of the same curve shows it only with its own **M**. The band itself is
the rig's, from every result it measures, and one for every app showing it: starting it over
in one, with **R** or by turning **M** on, starts it over in all. A transfer
function's band is of its magnitude only (a wrapped phase has no lowest or highest value).
Invalid and coherence-blanked columns add nothing. **R**, a change of the measurement's
settings (what it measures, not its delay or how it is drawn), another calibration on its
input and a new frequency grid start it over; **M** again drops it. Over a curve drawn filled (**B**) the band is shaded
stronger than the fill and edged by a thin line at its lowest and highest values. The switch
is saved with the pane's layout, as its views are: it is on again after a restart, a session
load and on another app showing the measurement's panes. What the band held is not saved: the
rig keeps it while an app shows it, and it starts empty when the first one does.

### Math traces

A **math trace** is a live result made from other curves by name: **A ÷ B**, **A × B**,
**A + B**, **A − B**, or the **average** of several ([math-traces.md](design/math-traces.md)).
Operands are live measurements or stored traces (captures, sweeps, imports) of one kind; it
is drawn where its kind is drawn. The daemon computes it, so it follows live operands and
every client (and `ac2 meas list`) sees it.

**Shift+M** (palette *New math…*): **A** (←/→ through every live measurement and
stored trace, `(live)` or `(stored, Main L S2)`: a capture names the curve whose slot it holds), the **operator**, **B** (curves of A's kind). The
name follows the expression (`Main L ÷ Sub`) until you type one. **Enter** creates and
starts it. *Edit measurement…* on a selected math trace reopens the dialog.

#### Dropping a row on another

Drag a row of the measurement list onto another row (a live curve, a stored trace, an EQ
set, a target or loudness shift, from any measurement) and the math dialog opens with them
filled in: **A** the row dropped on, **B** the row dragged, the operator the reading B asks
for, the name following the expression. While dragging, the row under the pointer is
shaded with a dashed edge and the label says what the drop makes (`math trace: Main L S1
× loudness 85 → 100 phon`). Nothing is made until **Enter**: the operator, operands and
name can still be changed, and **Esc** drops it.

| B (the dragged row) | operator | reads |
|---|---|---|
| an EQ set | **×** | the curve after the set (`Main L S1 after EQ 1`, as **P** names it) |
| a loudness shift | **×** | the curve as heard at the other level |
| a target (flat, tilt, a loaded file) | **÷** | how far the curve is from the target |
| another transfer function (live or stored, any measurement) | **÷** | A relative to B |
| a spectrum or RTA on one of its kind | **−** | the dB difference |
| a stored transfer function on a spectrum or RTA | **×** | A heard through B |

A measured curve dropped on an EQ set, a loudness shift or a target works the same way
round: the curve is A. The channel is listed under A's measurement; one with an EQ set as
B under the set's measurement, as **P**'s predictions are. Two rows that do not combine are refused with a
toast saying why, in the dialog's words, and nothing opens: `Sub is a spectrum: it does
not combine with Main L S1, a transfer function`; `EQ 1 is an EQ set: it filters transfer
functions, and Sub is a spectrum`; `a spectrum is filtered by a stored transfer function:
capture Main L first`; a math trace as an operand: `… is a math trace: capture it to
combine it with another curve`.

Transfer functions combine as complex values (magnitude and phase):

- **A ÷ B** — A relative to B (a previous measurement, or a target curve, magnitude only);
  its phase keeps A's arrival relative to B.
- **A × B** — the cascade: a response through a filter.
- **A + B** — the summation prediction (e.g. main + sub before both play). Relative arrival
  matters, so both must share a time base: live measurements and captures of the same audio
  stream. The phase is referred to A's delay (or the one you pick).
- **A − B** — the complex difference.

Spectra and RTA bands are levels: **A − B** is the dB difference (axis `dB (level
difference)`, cursor `+3.2 dB (level difference)`; beside levels its legend row ends
`level difference, dB`), **A + B** the power sum,
the average the power mean. An average of captured differences is a level difference too, in
dB, never dBFS. **A × B** with B a stored transfer function (an imported IR, a
capture) is A heard **through** B: each column gains B's magnitude (an RTA band the power
mean of B over the band); **A ÷ B** takes it back out. A spectrum combines with a spectrum
of the same FFT length, an RTA with one of the same bands; the daemon says why it refuses
anything else. RTAs also combine only in one frequency weighting, which the result's caption
names: with two, or with one whose weighting was not recorded and one whose was, there is no
result and the banner says so.

**What a speaker does to a measurement:** import its impulse response
([Impulse responses as WAV files](#impulse-responses-as-wav-files)), then **Shift+M**: A the
live transfer (or spectrum / RTA), **×**, B the import. The transfer result's `delay` is the
sum of both, tagged `phase: own alignments` (the file has its own time base).

| Legend | Means |
|---|---|
| `Main L ÷ Sub` | the expression |
| `Main L + Sub · no coherence` | a sum has no coherence of its own |
| `phase: own alignments` | an operand shares no time base with the other (an import, a capture from an earlier stream): their relative arrival is unknown |
| `magnitude only` | against a target |
| `Main L ÷ Sub · arrival Δ +3.7 µs · +1.3 mm @ 20 °C` | ÷, − and + of two transfer functions on one time base: how far apart the operands arrive (to 0.1 µs) |

**A ÷ B** and **A × B** take the lower coherence of the two per frequency, so the mask blanks
where either is unreliable.

#### The average (spatial average)

A speaker sounds different from seat to seat, so tune to the average of several mic
positions ([spatial-average.md](design/spatial-average.md)). Make one transfer measurement
per mic (same reference), then **Shift+M**, operator *average of several*: every curve of
A's kind is listed and included (**←/→** leaves one out), with a method and smoothing (a row every operator has, *off*
where the result is not smoothed: an alignment, RTA bands). The
legend counts: `Average of 4 · 4 positions · power avg`.

In one step: **Ctrl+M**, *Spatial average* opens the same dialog on *average of several*,
method power, every transfer measurement of the session included (a stopped one is left out
until it starts; **←/→** leaves one out) and the name `Spatial average` (`Spatial average 2`,
… when taken); **Enter** makes it on a screen of its own. With fewer than two transfer
measurements the row is dimmed: *needs two transfer measurements*.

- **power** (default): the level over the positions without cancellation; EQ against this.
- **complex**: what one point summing the arrivals would hear (cancels where arrivals
  differ).
- **coherence-weighted**: the complex mean, cleaner positions counting more.

One mic moved from seat to seat: capture each position (**Ctrl+1 … 9**) and average the
captures the same way, or with *Average power* (palette, or the pane menu's *Average*).

**Range across positions.** From three positions on, a transfer average also shades how far
its positions spread, per column, behind its magnitude (faint grey, dashed edges, like the
resolution marker): below six positions from the lowest to the highest level, from six on the
10th to the 90th percentile, so one stray seat does not set the edges. The legend says which:
`range of 4 positions`, `10–90 % of 8 positions`; with two, `range: too few positions`. Where
the band is narrow the seats agree and an EQ helps all of them; where it is wide they scatter
and an EQ helps some. A column where any position's coherence is below the coherence mask
(**B**) is left out, as a single curve would be blanked there; with the mask off every
column where all positions have a level is in the band. The band is live: a capture of the average (**Ctrl+1 … 9**) keeps
the curve only. **T** takes it away with the grid; Settings › Display › Range across
positions turns it off (on by default).

#### Spatial walk

**Shift+W** opens the *Spatial walk* window: **New walk…** first, then every walk of the
session (`Mains · 3 of 8 captured · Hall`); **Enter** on a walk opens its pane, on New walk…
the setup window. Its rows: **name**, **plan** (a plan of the library, or *New plan…*),
**zones** (every zone, or one alone), **preset** (*Tuning* or *ISO 3382-1*), **positions** (the preset's count:
8 for tuning, 6 / 8 / 10 by the zones' seats for ISO 3382-1), **pattern** (another
arrangement of as many points), **mic** (the transfer measurement that captures; a **mic
2** row follows while another transfer measures an input of its own: **→** adds it, and so on
up to eight, *none* drops it; after the transfers the row offers the session's sweep
measurements, *Sweep 1 · sweep, 2 mics in one play*, which make a **sweep walk**) and, last, for ISO
3382-1 **RT** (the reverberation time its source distance needs). **↑/↓**
moves between rows, **←/→** changes a choice, a value is typed (no letter keys), **Enter**
starts the walk, **Esc** closes. The plan beside the rows shows the suggested points; drag
one to move it (snapped to 0.1 m), click to add one, right-click to delete. A rule the
suggestion had to relax is named under the plan (*relaxed: spacing 1.6 m: 12 positions do
not fit at 2.0 m*), and a point you moved where it breaks one is marked and named (*P3:
0.5 m from P1 (spacing 2.0 m)*), not refused. The walk opens in a pane of its own beside the others.

*New plan…* opens the **plan editor**: the outline as a table of vertices (type `x y` in
metres per row, **Insert** adds a row, **Delete** removes one) and the plan view (a click adds
a vertex, drag moves one); on the *editing* row **←/→** steps to each zone and to the
markers, **Insert** there adds a zone (its name, ear height and vertices edited the same
way). Markers are typed `x y heading` (degrees, counter-clockwise from +x), **←/→** on a
marker row changes its kind (speaker, FOH, point); the first marker added is the FOH that
positions are read from. Under the table the plan's verdict in words (*refused: edge 3
crosses edge 6*); **Enter** saves a valid plan to the library and goes back to the setup with
it chosen, **Esc** goes back without it.

The **walk pane** shows the plan with every point (pending, captured filled, skipped dimmed),
the mic's point ringed, the next one faint, and above it, large enough to read across the
room, where the mic goes: *Move mic to P3 · 2.1 m left, 4.0 m back from FOH*. Under it whether
the measurement is ready (*settling* with a bar that fills as the averages do and glides like
the Leq bars, *arrival: pick one*, *ready* with the bar full) and the average (*NO AVERAGE · 1
OF 8 POSITIONS*, then *Mains · average · 8 positions · 2 unsettled*). When the captures were
not all taken under the same conditions — a walk resumed from a saved session another day, or
another mic, mic curve or EQ marked in the console between captures — a warning line under the
average says so, e.g. *P1–P4 yesterday, P5–P8 today · EQ changed*. It only warns: capture and
the average go on as before.

With **several mics** the walk places them all at each step: the step line names each by its
mic (*Move Vilppu to P3, MM1 to P4*), a line per mic under it gives its readout in the mic's
colour, and on the plan each mic's point is ringed in that colour, the next step's faintly.
The steps are grouped so the cables move least: after the first step (mic 1 at P1, mic 2 at
P2 …) each step takes the points nearest to where the mics stood, paired so the summed carry
is least; when fewer points are left than mics, the nearest mics go and the others sit out.
The readiness line is the slowest mic's, named (*settling · MM1*), with its bar.

The walk is driven by the **control bar** along the bottom of its pane, a button per action,
sized for a finger on a touch screen; *Capture here and go on*, the one pressed at every
position, is the largest. The bar stays when **T** strips the pane to its picture, and never
covers the plan: on a narrow pane the labels shorten (*Capture*, *Redo* …, each saying its
action in full under the pointer), narrower still the capture takes a row of its own and the
others wrap under it. A button that cannot run now is dimmed and says why under the pointer
(*no point is captured yet: nothing to redo*); pressing it does nothing.

| Button | |
|---|---|
| **Previous step / Next step** | the previous / next step, round from the last to the first (moving the mics restarts the averages) |
| **Capture here and go on** | capture where the mics stand (one trace per mic) and go on to the next step; on a sweep walk, arm its sweep, then (armed) play it. Dimmed at a step already captured and when every point is captured or skipped; on a sweep walk also while the stimulus plays |
| **Skip point** | skip the point a mic stands at; with several mics, pick one or the whole step (the others stay). Dimmed when no mic stands at a pending point |
| **Redo point and reset** | redo a point (at the step the mics are at, else the last one captured): its capture leaves the average, the walk's measurements restart there; with several captures there, pick one or the whole step. Dimmed until a point is captured |
| **Mics trade places** | the mics trade places at this step (with three or more, each moves one on); later steps follow each mic from where it now stands. Dimmed with fewer than two mics standing |

The actions have no keys of their own: the letters a plot pane uses (**X**, **K**, **M** …)
do nothing on a walk pane. Each is also a command in the palette (**Ctrl+K**) and can be given
a key in `keys.toml` (`walk_capture`, `walk_next`, `walk_prev`, `walk_skip`, `walk_redo`,
`walk_swap`). **Space / Enter** are the stimulus, as everywhere.

Captures are named *P3 · <mic>* and list their position (*at P3*); a superseded capture is
dimmed in the list, an unsettled one says so.

A **sweep walk** records with one sweep measurement whose measurement inputs are the mics:
one play at a step records every mic standing there. **Capture** arms the walk's sweep (as
**Space** does on a sweep pane) and **Capture** again plays it (as **Enter**), at the measurement's
level under the stimulus lease and the max level; **Esc** stops it. The step line reads
the run instead of a readiness (*sweep plays at P1, P2*, *sweep playing · 1 of 2*,
*analysing the sweep*); when the run is done each standing point is captured by its mic's
trace and the walk goes on. A run that fails or is stopped leaves the points pending (*sweep
failed: … · P1, P2 stay pending*); while it plays the walk does not move. Moving the mics
restarts nothing: each run starts from nothing. The average is the power average of the sweep
traces, with the range across positions. The sweep pane's *Room* view shows the walk's room
parameters while no run of the measurement is selected: per band the mean of the positions'
EDT, T20, C80 and D50 with a *min–max* row under each, *1.40 (3)* where only 3 positions give
a value in the band (the others' decay does not), and the caption *mean of 4 positions · 1
source*. ISO 3382-1 asks for at least two source positions; the legend says the walk measured
from one.

**Room simulation.** With a walk pane focused (or a trace captured on a walk selected), the
palette (**Ctrl+K**) offers *Simulate room* (every speaker marker of the walk's plan heard at
the walk's points), *Fit simulation to walk* (a sweep walk: the absorption per octave band is
fitted so the simulated T20 matches the measured; with several speakers it asks which one the
walk measured), *Coverage map* (the direct and early energy of every speaker over the plan's
zones, on a 1 m grid unless set otherwise) and *Cancel simulation*. The daemon simulates on a worker; the walk pane
reads how far it is (*Simulation: simulating · ray tracing 40 %*), then what it assumed. Results
are always labelled *simulated*, valid only above the Schroeder frequency the legends name, and
never become traces or math operands.

- On a sweep trace's **IR** view, the reflections the simulation predicts at the point the
  trace was captured are faint dashed lines, the strongest named by the surfaces they bounced
  off (*back wall*, *wall 3 → ceiling*), with the simulated direct sound put on the measured
  one (*simulated · aligned on direct sound · absorption assumed*). Absorption that is assumed
  or fitted per band makes *which wall* trustworthy and *how loud* an estimate.
- The **coverage map** is drawn under the walk pane's plan as a faint heat layer, dB re the
  loudest cell down to −40 dB; speakers add as power (no interference) and are omnidirectional.
- The sweep pane's **Room** view shows the simulated room table under the measured one.

**T** hides the overlay and the map with the other plot hints; Settings › Display › Simulation
overlays turns them off (on by default). Settings › Display › **Simulation** sets how the next
one runs, for this app: rays per octave band (20000), reflection order (3), time budget (10 s
per pass) and seed (0) of a simulation or fit; the grid spacing (1 m), octave band (all summed),
energy window after the direct sound (50 ms) and reflection order (2) of a coverage map.
`ac2 sim run|fit|map|status|cancel` does the same from
the CLI.

#### Spatial walk (CLI)

The daemon can lead the walk itself ([spatial-walk.md](design/spatial-walk.md)): a room
**plan** (outline, ceiling, audience zones at ear height) in its plan library, positions
suggested on it, and a **walk** that captures its transfer measurements (one per mic) at the
positions, a step at a time, and averages the captures as it goes.

```
ac2 plan new Hall --width 20 --depth 30 --ceiling 9      # one zone 1 m in from the walls
ac2 plan export Hall hall.json / ac2 plan import hall.json
ac2 walk new Mains --plan Hall --meas Seat --points 8    # --preset iso3382 --rt 1.4
ac2 walk new Mains --plan Hall --meas L --meas R         # two mics, each on its own input
ac2 walk status                                          # where the mics go, what is captured
ac2 walk capture                                         # P1 · <mic>, then on to the next step
ac2 walk next | prev | skip [P3] | redo P3
ac2 walk swap P3 P4                                      # the mics at P3 and P4 trade places
ac2 walk new Room --plan Hall --meas "Sweep 1" --points 6 # a sweep walk: its inputs are the mics
ac2 sweep run "Sweep 1"                                  # a sweep walk's capture at its step
```

A **sweep walk** (one sweep measurement as `--meas`) captures by running its sweep: `ac2
sweep run` records the mics standing at the step, each trace at its point, and the walk goes
on when the run is done; `walk capture` refuses it, a failed run leaves the points pending,
and no move resets anything. `walk status` prints the room parameters over the positions
(mean and min–max per band).

Moving the mic (a new walk, **next**/**prev**, the advance after a capture or skip, a redo)
restarts the measurement's averages and turns delay tracking on, so nothing of the carry is
averaged. A delay you typed before ac2 had found one applies until tracking finds the real one,
which then replaces it; typed after that, it is an offset from the real one and stays. Capture when the curve has settled: a capture taken before (averages not yet full,
the delay moved, an arrival to pick, a fault) is kept and marked *unsettled*. From the second
capture the walk keeps a power average of its captures, *<walk> · average*, under the
measurement; a redo or a skip keeps the old capture (superseded) and takes it out of the
average. While the walk exists, its measurement, its captures and its average cannot be
deleted; deleting the walk keeps them. A walk takes up to eight measurements, each on its own
input; **skip** without a point skips every point a mic stands at. The walk and its plan are
saved with the session. Plans live in the daemon's data directory
(`plans/`, `ac2d --plans DIR`).

#### Missing operands

An operand that is stopped, settling, CLIP, NO REFERENCE, CHECK ROUTING, NO SIGNAL or
incompatible is left out and named (**AVERAGE · 3 OF 4 POSITIONS**; legend `3 of 4
positions`). One curve is never passed off as the result: fewer than two positions is
**NO AVERAGE**, a missing operand of a ratio or sum **NO RESULT · 1 OF 2 OPERANDS**. An
operand cannot be deleted, or moved to another grid, while a math trace names it. **R**
resets a math trace's live operands; **Ctrl+1 … 9** captures it, naming the expression and
operands.

```
ac2 math new "Main L / Sub"                       # ÷; also * + - (spaced), or ÷ × −
ac2 math new --name Prediction --op add --a "trace:Sub alone" --b "Main L"
ac2 math new --name Audience --op avg --of "Seat 1,Seat 2,Seat 3" \
    [--method power|complex|coherence] [--phase-ref "Seat 2" | --ref-delay 12ms] [--smooth 6]
ac2 math set Audience --method complex            # what is not given stays
ac2 math set Audience --under "FOH"               # listed under another measurement
```

A math trace is filed under `--under MEAS` (or `--imported`); without it under its first
operand when that is a measurement, else where that trace is filed (the app: the
measurement selected when Shift+M was pressed). Operands are names or ids; `trace:NAME` /
`meas:NAME` when a measurement and trace share a name.

#### Alignment: delay and polarity of two systems

Two systems that overlap in a band — sub and main, main and front fill, main and a delay
tower — add fully there only when they arrive in phase
([alignment.md](design/alignment.md)). **Alt+M** (palette *New alignment…*) is the math
dialog with the operator **↔ aligned**: **A** and **B** are any two transfer traces, live
`(live)` or stored (captures, sweeps, imports, two under one measurement too), on one time
base; **Overlap from / to** (Hz) is the band to fit; **Max delay** (default 50 ms) the
longest delay looked at. The band is never assumed: it is prefilled with where both curves
are alike (within 6 dB of each other and 20 dB of their own peak, *where both curves are
alike: check it*), or left empty to type. **Enter** creates it and opens it on a screen of
its own, on the **alignment view**. The **Ctrl+M** chooser's *Alignment* row
opens the same dialog, or says why it cannot (fewer than two transfer curves).

The daemon fits the delay over the band, weighting each frequency by `|A|·|B|` and the lower
coherence (where one system is far below the other nothing can cancel), and tries both
polarities. The view (**G** on a transfer pane reaches it only when its group has an
alignment) shows the phase difference before (faint) and after, the summation before and
after (0 dB: they add fully), the band shaded, and the readout:

```
Main: delay 4.21 ms · 1.44 m @ 20 °C · polarity normal
residual ±12° over 60–120 Hz · summation −7.9 dB → −0.3 dB (worst −21.0 dB → −1.2 dB)
other polarity: Main +9.80 ms inverted, ±41°
also fits: Main +15.30 ms, ±14° — the band is too narrow to tell: pick by distance
```

A delay that reads 0.00 ms names neither system: **no delay · polarity normal**. The last line appears when a delay one period away fits almost as well: a narrow band cannot
tell them apart, the distance between the boxes can. A live operand keeps the result live.
The curve of the alignment itself is the aligned sum (legend `Sub ↔ Main aligned · Main
+4.21 ms`), drawn and captured like any sum. Without three usable columns in the band it
reads **NO FIT** with the reason. ac2 applies no delay itself: dial it into the DSP and
measure again.

The frequency cursor is the other panes' (a click, **Shift+T**): a line through both plots
and, on the cursor values' plate, the frequency and each pair of curves there:

```
99.2 Hz
as measured  −130°  −7.5 dB
aligned  +14°  −0.1 dB
```

The summation axis is fixed (−30 … +3 dB): the level keys and **Ctrl+wheel** /
**Shift+wheel** change nothing here.

```
ac2 align new "Sub" "trace:Main alone" --band 60..120 [--max-delay 50ms] [--temp 20c] [--json]
ac2 align show "Sub ↔ Main alone" [--temp 18c] [--json]
```

### EQ what-if

What would this EQ do to this curve? An EQ set is a list of filter sections on a transfer
measurement; ac2 draws its filter curve (dashed, `EQ 1`) and a prediction of the curve
after it (`Main L after EQ 1`), a math trace `curve × EQ`. Nothing is sent to a console:
the set is a model of what you dial in.

**Alt+E** on a transfer pane (palette **EQ…**) opens the editor over the plot, making `EQ 1`
with a prediction of the live curve when the measurement has none.

Each set is a row of the measurement list under its measurement, its grey line saying what
it holds: `EQ · 3 sections`, `EQ · 1 section · bypassed`, `EQ · 2 sections · in console (rev
4)`. A **double click** on the row (or **Alt+E** with it selected) opens the editor on that
set; **Delete** asks first (`Delete EQ 1?`, naming the predictions that go with it) and
deletes the set. In the math dialog a set is a **B** operand (`EQ 1 (EQ set of Main L)`):
**A × EQ 1** is the same math trace **P** makes. Drop the set's row on a curve's row to open
that ([Dropping a row on another](#dropping-a-row-on-another)), on any curve of its own
measurement or another's.

| key | does |
|---|---|
| ↑ ↓ | header, sections, curves |
| Tab / Shift+Tab | the row's fields (shape, frequency, gain, Q or octaves …) |
| ← → | step the field (Shift coarser, Alt finer); digits type a value |
| Insert / Delete | add a peaking section after this one / remove it |
| `[` `]` | move the section |
| B / Shift+B | bypass the section / the set |
| P (on a curve row) | predict that curve (the live one or a stored capture), or stop |
| M, then M | mark the set as in the console |
| Shift+Insert | another set |
| Esc / Alt+E | close |

Shapes: peaking, low and high shelf (first order, or second order by S, Q or octaves; the
frequency the midpoint or `--corner`), high- and low-pass (Butterworth, Linkwitz-Riley,
Bessel of order 1–8, or second order of a Q), notch, band-pass, all-pass, gain, polarity,
delay, a raw biquad, and a stored transfer trace as a measured response. A set is digital
at a rate (default the stream's) or analog. A peaking Q is read as half-gain (APO / REW),
−3 dB from the peak (analog consoles) or band-pass Q, per set or per section.

**Double counting.** Once the console has the EQ, the live curve already contains it: a
prediction of the whole set would apply it twice. **M** marks the set as it is now "in the
console". Every legend says what its prediction assumes is in:

- `assumes none of it in` — the whole set is applied (nothing marked, or a capture taken
  before the mark);
- `EQ 1 in · no change` — the curve already contains the set as it is; the prediction is
  the curve;
- `change since rev 4` — only what changed since the mark is applied.

A capture records the marks in force when it was taken, so its prediction stays right
after later marks. Bypassing a marked set predicts the EQ taken out again.

```
ac2 meas eq new "Main L" [--name "EQ 1"] [--rate 48k | --analog] [--q-measured half-gain]
ac2 meas eq add "Main L" peaking 1.25k -4 --q 2
ac2 meas eq add "Main L" high-pass 40 --lr 4
ac2 meas eq set "Main L" 1 --gain -3 | --off | --on
ac2 meas eq rm "Main L" 2
ac2 meas eq bypass "Main L" [--off]
ac2 meas eq on "Main L" live | "Main L 1"       # predict a curve; --off stops
ac2 meas eq mark "Main L" [--clear]
ac2 meas eq show "Main L"
ac2 meas eq copy "Main L" --to "Main R"
ac2 meas eq export "Main L" eq.txt [--format apo [--skip-unsupported]]
ac2 meas eq import "Main L" eq.txt [--set "EQ 1"]
ac2 meas eq delete "Main L"
```

`--set NAME` picks a set when a measurement has several. `--format apo` reads and writes
Equalizer APO / REW "Generic" filter text (`Filter 1: ON PK Fc 1250 Hz Gain -4.0 dB Q
2.00`); what that format cannot say (a Bessel, an octave bandwidth, a response section) is
refused with the section named, or listed as comments with `--skip-unsupported`. The ac2
format keeps the whole set.

## Delay finder

Phase is readable only after the propagation delay from speaker to mic is compensated. The
delay finder estimates it from the impulse response, with a **confidence** and the
**candidates** it considered.

- **X** finds and inserts the **first arrival** (the direct sound, what alignment needs);
  **Shift+X** the **strongest** peak.
- An ambiguous result (two similar arrivals, a strong reflection) lists the candidates:
  **1–3** (or ↑/↓ and Enter) pick one. With no usable estimate nothing is inserted.
- **Arrivals merged into one peak** (a single candidate): two arrivals closer than the band
  can separate, or a crossover inside the band (a multi-way box in the full band). **1**
  inserts the peak's delay; for the first arrival, run the finder in a band without the
  crossover (palette *Finder band mid* / *Finder band sub* or a custom band, CLI `--band`).
- The band is **auto** unless you pick one: full (2–16 kHz), then mid (300 Hz – 3 kHz), then
  sub (20–120 Hz), the first the finder does not refuse. Palette *Finder band auto* / *full* /
  *mid* / *sub*, *Finder band custom…*, *Finder observation…*; CLI `--band
  full|mid|sub|auto|<lo>-<hi>` and `--observation`.

#### Setting the delay by hand

A measurement has one delay, the daemon's.

| Key | Does |
|---|---|
| **D** | types it in ms (`12.5` or `12.5ms`); −10000 … 10000 ms, negative = the measurement leads. Samples (`600samples`) or a distance (`4.3m`, at the set temperature's speed of sound) go through the CLI ([below](#from-the-cli)) |
| **,** / **.** | step it by 0.1 ms |
| **Ctrl+,** / **Ctrl+.** | step it by one sample |
| **Alt+,** / **Alt+.** | step it by a tenth of a sample |
| **Y** | tracks it continuously |

**The arrival stays; the live curve moves.** Only the live curve moves, at once; stored
traces stay (**,** / **.** on a selected stored trace move that trace). The list says
`delay 12.60 ms (+0.10 ms from arrival)`, the legend tags `+0.10 ms from arrival`, the toast
`Main L: delay +0.1 ms → 12.60 ms (+0.10 ms from arrival)`. The reference line and distance
keep the measured arrival. A capture taken then is drawn where the live curve was. Averages
are turned to the new delay rather than restarted, so you can walk the phase into place by
eye.

- **D** does the same move in one go (`Main L: delay 12.00 ms (−0.50 ms from arrival)`).
- The finder's **1** sets a new arrival: nothing moves and the offset is gone.
- Tracking (**Y**) follows the arrival and keeps your offset on top.
- A stopped or hidden measurement has no live curve: the keys say so and change nothing.

**Fractions of a sample.** 0.1 ms is fractional at most rates (9.6 samples at 96 kHz); the
daemon holds the delay to a millionth of a sample, so stepping out and back lands exactly
where you started, and the list shows delays to the microsecond. Tracking moves to a
fractional arrival once two windows agree within 0.1 sample, and leaves the delay alone
while the arrival stays within 0.05 sample.

**A larger change keeps what it can:** each analysis stage keeps its averages while the
change is small next to its window (about 2.4 ms at full rate, 9 ms and 28 ms for the lower
ranges at 48 kHz); only stages beyond that restart and show *settling*.

#### From the CLI

```sh
ac2 delay find main-l --insert
ac2 delay find sub --band 40hz-120hz        # limit the band
ac2 delay nudge main-l -0.25samples         # move it by a step
ac2 delay set main-l 600.25samples          # move it to a value as D does (the arrival stays)
```

#### One settled capture from the CLI (`tf run`)

```sh
ac2 meas new tf --name "TF L" --ref 11 --meas pupu:5 --resolution 1/48 --long-lf \
    --stim pink --stim-level -20dbfs --stim-out 5
ac2 tf run "TF L" --name "L pink -20" [--slot 1] [--timeout 2min] [--band auto]
```

```text
ARMED   TF L: pink noise at −20.0 dBFS on 5
FIRING
delay   7.515 ms inserted (ACCEPTED, PSR 71.0 dB · band SNR 40.0 dB · …)
settled after 26 s: average full
stored  trace 12 "L pink -20" under TF L
stopped: output faded out, disarmed, lease released
```

One command does what Space, Enter, X and Ctrl+1 do in the app: it fires the measurement's
stimulus under a lease of its own (an output another generator holds is refused with its
name; an arm waiting for another generator's fade says so), starts the measurement if it is
stopped, runs the delay finder (`--band`, default `auto`; asked again while it says *not enough
audio yet*, for up to `--timeout`) and inserts the first arrival,
waits until the average is full as `trace capture --settle` does, counted from the insert,
and captures the trace (`--name`, `--slot`). Then it fades the stimulus out, disarms,
releases the lease and stops the measurement again if it started it: always, also on an
error, Ctrl-C or SIGTERM. It exits non-zero and captures nothing when:

- the measurement has no stimulus (`TF L has no stimulus: ac2 meas set "TF L" --stim pink
  --stim-level … --stim-out …`); nothing is armed;
- the finder does not accept an arrival: its finding is printed as `delay find` prints it;
- the average is not full within `--timeout` (default 2 min) of the insert: the message says
  how full it got, as `--settle` does, and for an input of another rig what its clocks wait
  for (`pupu: measure across: wait · …`);
- the reference goes silent (`reference silent after 3.0 s: …`);
- `ac2 gen stop` or the app stops the stimulus, or the lease is lost.

`--json` prints one line per stage: `armed`, `firing`, `delay` (the `finding` and the
`inserted` delay), `settled` (`filled`, `after_s`), `stored` (the `trace`), `stopped`. A level
series is then two commands per level:

```sh
ac2 meas set "TF L" --stim pink --stim-level -30dbfs --stim-out 5
ac2 tf run "TF L" --name "L pink -30"
```

#### The impulse-response view

The inserted delay is the time origin of the transfer pane's IR view. It carries the
measurement's banners (NO REFERENCE, NO SIGNAL, AUDIO STOPPED, DAEMON NOT RESPONDING); a
kept IR is tagged and dimmed like its transfer curve. A stopped measurement's last IR
stays drawn at full brightness, tagged `stopped` after the origin line, with none of the
stream's banners: what the magnitude view does with its last curve. Without an IR it says
why: `Main L stopped — S starts it` (stopped before its first IR), `no reference: nothing
is playing — Space arms, Enter starts the stimulus` (or `armed — …`, or `nothing is driving
the loopback`), `no signal: …`; a pane whose pick is no transfer measurement says `no
transfer measurement — Ctrl+M makes one`.

**What the live IR spans.** It shows from 43 ms before the inserted delay to 85 ms after it,
at every sample rate, and draws an echo anywhere in that span at its level: to 0.2 dB out to
50 ms, to about 0.5 dB at the end. An arrival outside the span is not shown. It has an
analysis window of its own, a third of a second (0.34 s at 48 and 96 kHz), and averages as
long as the transfer curve's top band but at least four blocks, 0.6 s: the first picture
comes a third of a second after a start or a restart, about 12 follow a second, and a
sudden change is settled after about half a second. An IR captured by an earlier version keeps its shorter
span and reads late echoes low: at 48 kHz 0.8 dB at 10 ms and 3.3 dB at 20 ms, at 96 kHz
3.2 dB and 14 dB. Measure again rather than compare late echoes with such a capture.

**A stored IR.** A transfer capture keeps the IR shown at that moment (every sample, t = 0
at the trace's inserted delay), unless there was none (no reference). The IR views draw the
IR of every stored trace the magnitude view draws (its lead's group, and those ticked in with
**C**) over the live IR, each in the trace's colour, with a legend of the same rows in the
same order as the magnitude view's. A trace without an IR (an average, a math capture, a
text import, an EQ curve) keeps its row, dimmed and tagged `no IR`. All curves share one
time axis, t = 0 at the leading curve's inserted delay, whatever their sample rates: a curve
captured at another inserted delay is drawn that much earlier or later, so a capture at
12.50 ms and the live IR at 13.00 ms peak 0.5 ms apart, and its row says by how much
(`Δt −0.50 ms`). In the log and ETC displays every curve is in dB re the leading curve's
peak, so their levels compare; a curve louder than the leading one raises the top of the
range to fit it (and the linear display's automatic amplitude fits every curve). The cursor and the time origin follow the **selected** trace
when it has an IR, labelled as its legend row:
`t = 0 at inserted delay 12.50 ms · 4.29 m @ 20 °C · pre-EQ`; else the live IR (or the first
trace's, with no live IR). The IR travels with the trace in sessions, autosave and ac2 CSV
exports.

**Peaks and the mark.** **P** steps the transfer measurement's peak mode here as on its
magnitude view ([Peaks (P)](#peaks-p)); while it tracks, the five loudest arrivals in the
shown time (the direct sound and its reflections: maxima of |h|, or of the ETC in the ETC
display) are marked and listed on the same plate, ranked by level in dB re the peak.
**←/→** step the cursor between arrivals and **Alt+D** sets the mark, as in
[Cursor jumps and the mark](#cursor-jumps-and-the-mark--shift-altd); the mark plate reads
the time, path and level from mark to cursor (`Δ +2.0 ms · +0.69 m @ 20 °C · −12.0 dB`).
An IR has no notches, so Shift+←/→ do nothing here.

## The measurement tree

Beside the panes, one tree lists every measurement with what it owns
([measurement-tree.md](design/measurement-tree.md)), rooted at the rig it lives on:

```
▾ pupu
  96 kHz FREE
  ▾ TF  Main L          running
      ├ Main L (live)
      ├ pre-EQ          capture
      ├ post-EQ         capture
      └ pre ÷ post      math (live)
  ▾ SWEEP  Genelec 1 m  2 runs
      ├ Run 1           sweep run · 3 s −50.0 dBFS
      └ Run 2           sweep run · 3 s −50.0 dBFS
  ▾ SPL  FOH SPL        running
  ▾ Imported            1 trace
      └ 1083 94cm       imported
▸ ketunkolo
  48 kHz FREE · 4 measurements · 5 traces · folded
```

| Item | Filed under |
|---|---|
| **capture** (Ctrl+1 … 9) | the measurement it came from |
| **math trace** (Shift+M) | the measurement selected when it was made; its captures under the same measurement |
| **sweep run** | its sweep measurement |
| **average** | with its inputs, when they share one |
| **imports**, session traces of no measurement | **Imported**, listed last when it holds something |

A running transfer measurement's row adds the same average state as its pane title:
`running · average 40 % full`, then `running · settled`.

A row says what the pane drawing its curve says: `STALE 3.2 s`, `audio stopped` or `stopped`
stand in place of `running` and `live`, and the curve's name loses its `(live)`. A math trace
with operands missing reads `math · no result · 1 of 2 operands`, an average with enough left
`math (live) · average · 3 of 4 positions`. That holds for a measurement no pane draws too.

- The rig shown is the first root of the tree, even when it is the only one, then each rig
  its daemon is paired with ([Many rigs](#many-rigs-in-one-window)): its heading, the rig's
  name over its stream's rate and clock tag (`96 kHz FREE`; a paired rig's line adds what
  else the pairing reports) and under it everything that lives on that rig (its Rig
  monitor meters, its Session measurements, its Imported group). A rig the app holds that
  the rig shown is not paired with has no root: the top bar's drop-down lists it. The arrow before the
  heading **folds** the rig's branch: only the heading stays, saying what it hides
  (`96 kHz FREE · 6 measurements · 12 traces · folded`, counted as the Sessions dialog counts a
  session). Every branch starts folded, the rig shown's too; unfolded, it stays so when you
  switch rigs and across restarts. The fold is this app's, kept per rig in `ui.toml`. The
  measurements inside a branch keep their own folds. A click on
  the heading itself switches to that rig, as before.
- The arrow before a measurement, or before Imported, unfolds it and **folds** it again
  (palette *Fold/unfold measurement*, which under a folded rig unfolds down to the selected
  measurement). Each starts folded; a measurement you make, or whose
  run is stored, opens unfolded with its rig, and so does the row of a curve you select
  outside the list (the palette, **V**, **End**, a legend row, a stimulus chip): the list
  scrolls to it. What is unfolded is this app's too, kept in
  `ui.toml` per rig by the measurement's name (a restarted daemon numbers them afresh):
  measurements that share a name come back unfolded together.
- A row's dot is its curve's colour (a ring when hidden): a click on it shows or hides the
  curve (a live curve: this app's display; a stored trace: the daemon's). A click on the row
  selects it: a measurement row also puts it on screen (its own panes, or, with none and
  no pane showing it, the panes a new measurement of its kind starts on: click `FOH SPL`
  and its meter is there), a child row (live curve, stored trace, math trace) selects and
  puts the measurement it is under on screen the same way
  ([Choosing what a pane shows](#choosing-what-a-pane-shows)); a click on the selected trace
  deselects it. A double click on a trace renames it.
- **Edit measurement…** opens the form a measurement was made in, on its settings (a math
  trace: the math dialog; an SPL meter: Settings › SPL/Leq on that meter). Two ways in
  from its row: the **pencil button** at the right end of the selected row and of the row
  under the pointer, and **F2** with the row selected (its header, its live curve or a
  math trace's row). A double click on a measurement's row is two clicks: it selects the
  row and opens nothing. The pencil's row says which measurement, whatever pane has the
  keys. **F2** edits the row selected last, as Delete deletes it: a
  stored trace selected after the measurement is renamed instead. The palette's *Edit
  measurement…* and *Rename trace…* each do the one thing.
- **Tab** / **Shift+Tab** select the next / previous listed row, wrapping (hidden rows too;
  the Imported header and folded rows skipped, a folded rig's rows too), as a click on it
  does. A selected live-curve
  row is marked and **A** hides that curve.
- **Move to measurement…** (**Shift+F2**) files the selected stored trace or math trace
  under another measurement or Imported (**↑/↓**, **Enter**, **Esc**). Only where it is
  listed changes (a locked trace moves too). *Listed under* in the trace's own dialog
  (**F2**) does the same.
- **Colour families**: each measurement's live curve has the family's colour, its captures,
  runs and math results lighter and darker shades of the same hue, alternating between the
  far ends of the range so consecutive curves are easy to tell apart. Imports take colours
  of their own in list order (unused hues first, then shades, grey last); a moved trace takes
  its new measurement's colours. Deleting a measurement leaves the others' colours alone.
- **Shift+C** steps the selected measurement to the next colour no other measurement has
  (grey last; on a pane showing a spectrograph, flat or 3D, it steps that pane's colour map instead); palette *Previous colour* steps back. The daemon keeps it (sessions,
  autosave), so every app shows it. *Colour* in the measurement's edit
  dialog picks among the same colours. `ac2 meas set <meas> --colour 1…8|grey|auto`. A math
  trace takes its measurement's colours.

### Deleting a measurement that owns traces

It asks every time: *Keep them (move to Imported)*, *Delete them too*, or *Cancel*
(**←/→**, **Enter**, **Esc**). An answer that would leave a math trace without an operand
cannot be taken (Keep with a math trace under it computing from the measurement; Delete
when a math trace elsewhere uses one of its traces). **Enter** keeps them by default, or
cancels when Keep cannot be taken. A measurement owning nothing
gets the plain confirmation. CLI: `ac2 meas rm` needs `--keep-traces` or `--delete-traces`.

## Traces and slots

A **trace** is a stored snapshot of a live result with the metadata to interpret it later:
delay, polarity, offset, smoothing, calibration state, mic and time. Its curve is stored
unsmoothed.

### Capturing and selecting

- **Ctrl+1 … Ctrl+9** capture every live curve the focused pane draws into slot 1–9, in
  whichever view it shows: its own measurement, a math trace of its group and those
  compared into it, running or stopped (a transfer's capture keeps its IR). A curve hidden
  with **A** is not drawn, so not captured. Slots are per curve: each curve's capture
  (a measurement's, a math trace's, an EQ prediction's) goes into its own slot of that
  number, named `{name} S{N}`; once it is stored it replaces that curve's earlier capture
  there (a locked one only gives up the slot), and a refused capture leaves it. One toast
  says what was stored and what was not, the daemon's reason in its words:
  `slot 1: TF 1, TF 2 captured · TF 3: no result to capture yet`. Pressed again before
  the daemon answered, it says `slot 1: still capturing`. **1 … 9** show and hide the
  focused pane's traces in that slot (all of them hide when any is shown); with none of
  the pane's there, `slot 1: nothing of this pane` (other panes' traces are left as they
  are; the imported group's are shown and hidden from the tree).
- A stopped measurement captures the result it had as it stopped (its curve and, for a
  transfer, its IR: what its views still show), until it starts again, is reset, gets a new
  delay or a change that restarts its averages; then its curve goes from the views too, and
  it shows as stopped with nothing measured. The capture is dated at the stop and keeps the
  calibration, mic and EQ marks of the stop. With nothing measured since then the toast
  says `slot 1: nothing captured · TF 1: no result to capture (it has not measured with
  its current settings)`.
- A transfer curve captured before its averages were full, just after a new delay say, is
  marked *unsettled* in the tree.
- A transfer curve captured while part of it was stale (see *Reference wiring and loopback*) keeps the
  mark: *stale 12 s at capture*, with *below 350 Hz* when it was only the lows, in the tree,
  the legend and at the cursor, with that part dimmed. Averages and math made from it keep
  it too, as do saved sessions and ac2 CSV exports. A walk does not capture a stale curve:
  *no current result to capture*.
- The tree lists every trace under its owner: name, kind (*capture*, *sweep run*,
  *imported*, *average*, *A ÷ B*, *target* …), slot, *hidden*, colour dot. Within a
  measurement slotted traces come first by slot, then the rest oldest first. A click selects
  (again: deselects).
- **V** / **Shift+V** select the next / previous **shown** trace in tree order, with the live
  measurement between last and first; **Alt+V** / **Alt+Shift+V** include hidden ones.
  Unlike a click on a row, **V** only selects: no pane changes, and a trace no pane draws
  stays selected all the same.
- **End** (palette *Select live*) goes back to the live measurement. **Esc** only stops the
  stimulus: the stop reflex never changes the selection.
- **A** shows or hides the selected trace.
- Palette *Move trace to slot…* puts it in the slot 1–9 of the curve it was captured from (an import's: the imported group's) (`none` frees its slot).

### Trace keys

On the selected trace when the focused pane draws it (else on the pane's live measurement):

| Key | Does |
|---|---|
| **U** | inverts it |
| **,** / **.** | move its delay by 0.1 ms (`Sweep 2: delay +0.1 ms → +0.30 ms from arrival`) |
| **E** | makes it the phase reference |
| **K** / **Shift+K** | smooth it |
| palette *Set trace mic curve…* | corrects it ([below](#mic-curve-on-a-stored-trace)) |

On the live measurement, the inversion (**U**) and the phase reference (**E**) are the
measurement's, kept by the rig with it like its offset: every app showing it draws the same,
and they come back after a restart and with the session.

A stored trace keeps only its offset from the arrival it was measured at, so no absolute
delay is shown. A target curve takes an offset only; a locked trace refuses. A pane whose
plot draws the selected trace names it in its title and marks it (a bar and thicker swatch
on its legend row, a line twice as wide). A title names only what its pane draws: a trace
selected under another measurement or under Imported, hidden, or without an impulse
response on an IR view is not named there.

### Spreading curves apart (display offset)

| Key | Moves the selected curve |
|---|---|
| **Alt+↑** / **Alt+↓** | up / down by 1 dB |
| **Alt+Shift+↑** / **Alt+Shift+↓** | up / down by 3 dB |
| **Alt+Home** | back to 0 dB |
| **J** | to a typed value (transfer, spectrum and sweep panes) |

The selected curve is the selected stored trace (any kind) when the focused pane draws
it, else a live curve compared into the focused pane once picked there (legend or list),
else the focused pane's measurement. A pane with no curves (SPL, Programme) has nothing to
offset. On a sweep pane the offset moves the fundamental of the run it shows (cursor, peaks
and mark read it shifted); the orders stay where they are, being re the fundamental. A
trace's offset is part of its record (`ac2 trace list`, sessions, exports); a
live measurement's is kept with the measurement on the daemon (`ac2 meas set <meas> --offset
6`, sessions), levels as measured: the curve keeps it in every pane that draws it. The plot says it beside the curve
(`Main L S2 · Δt 0.00 ms · +3.0 dB`, `Main L S2 · offset +3.0 dB`), so a spread is never read
as a level difference. A locked trace keeps its offset.

### Rename, export, delete

- **F2** (palette *Rename trace…*, or a double click) opens the selected trace's
  dialog: its name and the measurement it is listed under (with a measurement row selected
  last, F2 is *Edit measurement…*);
  `ac2 trace rename <trace> <name>`.
- Palette *Export trace…* writes it as `ac2 trace
  export --csv` does: a file path, or a folder (named after the trace, `Main L S1.csv`, or
  `Main L S1 (2).csv` where that is taken; the toast names the file written). A file that
  exists is never replaced: type another name. A path ending in `.wav` writes its impulse response. The prompt starts in the last export's
  folder (first: home); the file is written on this computer, also with a remote daemon.
- **Delete** / **Backspace** asks, naming the trace; **Delete** or **Backspace** deletes
  (**Enter** does nothing there: it is the stimulus's key), **N** or **Esc** keeps. The selection moves to the next shown trace (else the one
  before, else live). A locked trace is not deleted. With a measurement selected after the
  trace, the keys are about the measurement.

### Comparing traces

- A run selected in the list or with **V** is the one the **Sweep / distortion** pane of
  its sweep measurement shows; **V** / **Shift+V** on that pane step through that sweep's
  runs and select them. A finished sweep is selected, unless you went on to another
  measurement while it played. Another sweep ticked in with **C**
  draws its shown run over the pane's run, tagged `cmp`.
- Overlays are drawn relative to the selected trace's measured delay, so relative arrival
  between traces stays visible.
- A click (or **Shift+T**, palette *Comparison cursor*) puts the comparison cursor, synchronised
  across panes; palette *Cursor left* / *Cursor right* step it.
- **C** on a pane ticks other measurements into it: their groups draw behind its lead
  (an Imported trace draws nowhere: move it under a measurement first).
- *Average power* (palette, or *Average* in the pane's right-click menu) averages the shown
  stored traces of the focused transfer pane's group (complex and coherence-weighted beside
  it). For ÷ × + −, **Shift+M** with the trace selected
  starts with it as A.
- **Z** adds a target curve: from a file or one of the built-in curves (below); the palette
  imports CSV and other analyzers' text exports.
- `ac2 trace display <trace> on|off`, `ac2 trace slot <trace> 3` (`none` frees it); `ac2
  trace list` shows both.

### Target curves

**Z** (palette *Target curve…*) asks which target to add:

| row | what it is | CLI |
|---|---|---|
| Load a file… | a curve from another analyzer or typed by hand (`freq dB` per line) | `ac2 trace import house.txt --target --meas "Main L"` |
| Flat | 0 dB at every frequency | `ac2 trace target flat --meas "Main L"` |
| House tilt… | a slope in dB/oct through 0 dB at a pivot, optionally with an LF shelf | `ac2 trace target tilt --slope -1dB/oct --pivot 1kHz [--shelf 6dB --shelf-corner 100Hz]` |
| Loudness shift… | how the balance seems to change between two listening levels | `ac2 trace target loudness --from 85phon --to 100phon` |

Each row also has its own palette entry (*Flat target*, *House tilt target…*, *Loudness
shift…*, *Load target file…*). The daemon computes the curve and stores it as a target
trace, magnitude only; it is saved with the session like any other trace. Its name says
its parameters: `flat`, `tilt −1.0 dB/oct @ 1 kHz`,
`tilt −1.0 dB/oct @ 1 kHz, LF +6.0 dB @ 100 Hz`, `loudness 85 → 100 phon`.

**A target belongs to a measurement.** It is listed under the measurement it was made for,
and drawn on the panes that show that measurement: the selected row's measurement (a
transfer function or sweep), else the one the transfer pane shows; with neither, Imported.
The toast says where: `target flat added under Main L`. From the CLI, `--meas` names the
measurement (by name or id; without it the target goes under Imported, and *Move to
measurement…* files it later). The row's grey line says what it is: `target · generated`,
and for a loudness shift `target · generated · perceived shift, not an EQ target`.

To read a curve against a target, or through a loudness shift, drop the target's row on
the curve's row: the math dialog opens with `curve ÷ target` (for a loudness shift,
`curve × loudness 85 → 100 phon`). See [Math traces](#math-traces).

- **House tilt** (default −1.0 dB/oct about 1 kHz, no shelf): slope −6 … 6 dB/oct, pivot
  20 Hz … 20 kHz. The **LF shelf** (±20 dB, corner 20 Hz … 1 kHz) is a second-order low
  shelf with Q = 1/√2 (the RBJ cookbook shape at S = 1), which has half its gain in dB at
  the corner and rises monotonically, with no overshoot, to its full gain below. It is the
  same shape as an EQ low shelf, so one filter can match it. Sampled at 1/48 octave from
  20 Hz to 20 kHz.
- **Loudness shift** (default 85 → 100 phon, each 20 … 100 phon): the difference between
  two ISO 226:2023 equal-loudness contours, each set to 0 dB at 1 kHz. It shows how a
  response balanced by ear at the first level is heard at the second: positive values are
  frequencies that sound louder there, relative to 1 kHz. From 85 to 100 phon that is about
  +7.9 dB at 20 Hz, +4.6 dB at 100 Hz, −0.6 dB around 3–5 kHz and +2.3 dB at 12.5 kHz. The
  contours are defined from 20 Hz to 12.5 kHz only, so the curve stops there (1/48 octave,
  interpolated in log frequency between the standard's one-third-octave points). The
  standard specifies them from 20 phon up to 90 phon, and from 5 kHz up only to 80 phon;
  beyond that the same formula is extrapolated (100 phon below 1 kHz rests on one
  institute's data, above 1 kHz on none). Such a shift is still made, and its legend, the
  trace list and `ac2 trace show` say where: `extrapolated above 90 phon (ISO 226:2023)`,
  or `extrapolated from 5 kHz above 80 phon (ISO 226:2023)`. Treat it as indicative.

**A loudness shift is not an EQ target.** It describes perception, not the system: the ear
flattens out at high levels, so the same response sounds bass-heavier the louder it plays.
Equalising a system to the shift would build one listening level's perception into its
response at every level, and the shift changes again whenever the level does. Use it to
compare: to judge how much of a "too much bass" complaint at show level is the level
itself, or how a tuning done quietly will sound loud. The chooser, the dialog title and
the trace's legend say so (`perceived shift, not an EQ target`). A bare equal-loudness
contour is deliberately not offered as a target at all.

The contour model is ISO 226:2023 Formula (1), Lf = (10/αf)·lg[(4·10⁻¹⁰)^(0.3 − αf)·
(10^(0.03·LN) − 10^0.072) + 10^(αf·(Tf + LU)/10)] − LU, with the per-frequency αf, LU and Tf
of its Table 1 (Tf is ISO 389-7's free-field threshold). The formula and the revision are
described openly by Suzuki, Takeshima and Kurakata, *Acoust. Sci. & Tech.* 45(1), 2024
(CC BY-ND 4.0). At 1 kHz the contour equals its phon value exactly.

### Export and import

`ac2 trace export <trace> --csv out.csv` (`-` for stdout) writes the ac2 CSV; like every
export of the command line it replaces a file that exists only with `--force`. The CSV is a
`#` header with every metadata field, then one row per column. The columns are always **as measured**:
offset, polarity, nudge, smoothing and an after-capture mic curve are listed in the header
but not applied, so an export re-imports exactly. `ac2 trace import out.csv` restores its
name, kind and **delay** (`# delay_ms:`); a captured level difference (**A − B** of two
spectra) says so in its `# kind:` line and reads in dB again, never in dBFS; an RTA's
`# weighting:` line says the weighting in its bands (`A`, `C`, `Z` or `not recorded`); other display settings start fresh. A **sweep**
export also holds the analysis facts and its impulse response and imports as a sweep again.
A transfer or sweep export with an impulse response holds two tables of different column
counts: the frequency rows, then a line beginning `# impulse response:`, then the header
`t_s,linear,etc_db` and the impulse response's rows. A reader splits the file at that line.
A sweep file without a `# sweep_info:` line imports as its transfer function with the delay;
the distortion is dropped and the import says so (`note:`).

### Impulse responses as WAV files

**Import:** a WAV / RF64 file (PCM 16, 24, 32 bit or float, any rate) is read as an impulse
response — a manufacturer's, another analyzer's, or one ac2 exported:

```
ac2 trace import genelec-8030.wav                      # mono
ac2 trace import ir-stereo.wav --channel 2             # channel 2 of a multi-channel file
ac2 trace import room.wav --gate 10ms --gate-pre 1ms   # only 1 ms before … 10 ms after the peak
ac2 trace import a.wav --keep-delay                    # phase re the file's first sample
```

In the app, palette *Import trace…* (CSV, analyzer text, IR WAV); a WAV (recognised by
its header) opens the **Import impulse response** dialog. The app reads the file and sends
it, so it works with a remote daemon.

| field | options | CLI |
|---|---|---|
| Channel (multi-channel files only; the hint names the file's channels, rate and length) | 1 … n, default 1 | `--channel` |
| Time zero | **IR peak (bulk delay removed)** · file start (keep delay) | `--keep-delay` |
| Gate | **off** (the whole file) or a length after the peak, `10 ms` | `--gate` |
| Before the peak | **1 ms**, used with a gate | `--gate-pre` |
| Resolution | 1/12 · 1/24 · **1/48** · 1/96 oct | `--resolution` |

- The result is a **transfer** trace (no coherence), with the IR itself in the IR views.
- **Delay:** by default t = 0 is the IR's peak, found between samples, so the phase is the
  speaker's own (as after the delay finder). `--keep-delay` keeps the file's first sample,
  for IRs exported against one timing reference.
- **Window:** the whole file, unwindowed (exports are usually windowed already); `--gate`
  cuts around the peak with soft edges to keep a room out. Below what the window resolves,
  the resolution marker shades the response.
- A file longer than 65536 samples (1.37 s at 48 kHz) is cut around its peak (said so).
- `ac2 trace show` lists the file facts: `IR · channel 2 of 2 · 48 kHz · 16384 samples ·
  peak at 2.710 ms · whole file · phase re peak`.

**Export:** `ac2 trace export <trace> --wav out.wav` (or the app's export prompt with a
`.wav` path) writes the IR of a sweep, transfer capture or imported IR as mono 32-bit float
at its sample rate; an imported file exports back sample for sample. Traces without an IR
(an RTA, a text import) have nothing to export.

### Mic curve on a stored trace

A trace captured without a mic curve (no curve yet, no mic name, curve off) can be corrected
afterwards. A **sweep** gets its input's curve this way automatically when stored
(`mic M30 (curve M30 applied after capture, …)`), removable like any other.

- **CLI:** `ac2 trace mic <trace> "MM1 34804" --label 90°` (label optional when the mic has
  one curve); `ac2 trace mic <trace> none` removes it.
- **App:** select the trace, palette *Set trace mic curve…* (prefilled with its
  mic), add the label (*MM1 34804 90°*).
- **A crosstalk input of a sweep** has its own mic: name it with `--input 6` (its number, or
  its name in `ac2 trace show`), in the app before the curve: *6=MM1 34804 90°*, *6=none*.
  Without it the curve is the measurement input's.

Like smoothing it is a display setting:

- the stored curve stays as measured; the correction (0 dB at the calibrator frequency, else
  1 kHz) is applied to the magnitude when shown, before any smoothing, as live — never to phase or IR — and `ac2 trace
  show` reads `mic MM1 34804 (curve 90° applied after capture, 0 dB at 1000 Hz, file …)`;
- the curve's points are kept with the trace, so later changes to the mic library do not
  change it;
- a sweep's distortion is corrected too: Hk at f is the ratio of what the mic picked up at
  k·f to f, so it moves by c(k·f) − c(f), and THD is re-summed;
- the export keeps the measured columns and says so (`# mic: … (curve: 90°, applied after
  capture as a display edit, not in the columns; …)` plus a `# mic_curve:` line); a live
  capture's reads `(curve: 90°, in the columns; …)`;
- a trace captured **with** the curve in its columns refuses a second one;
- averages and math traces combine the corrected curves.

## Sweep measurement: response and harmonic distortion

A sweep measures a speaker's response and its **harmonic distortion** (H2 … H5 and THD vs
frequency) in a few seconds. The generator plays a synchronised exponential sine sweep on
the speaker's output and the loopback output; ac2 divides mic by reference and separates the
harmonics, which arrive before the linear impulse response
([sweep-distortion.md](design/sweep-distortion.md)).

The sweep starts about two octaves below the asked start at a rising level, reaching full
level at the asked start, so a switch-on transient does not read as distortion; results are
reported from the asked start.

> Mind the loudspeaker's excursion with a very low start: the extension plays lower still,
> though below full level.

### Making and running a sweep (app)

A sweep is a **measurement**. **Shift+S** (palette *New sweep…*) opens its
dialog. The first one opens on the values below; after that a dialog opens on what the last
measurement of its kind was made with on this rig (`ui.toml`), as do the transfer, spectrum,
RTA, SPL, dynamics and level-steps dialogs. **A level is never remembered**, in the app or in
the file: a sweep opens on the **Default level** of Settings › Audio I/O, a dynamics or level-steps
dialog with its level rows empty. Inputs and outputs are remembered with the input and output
device they were picked on; on another device the dialog has that device's own (*Output 2* at
*none*). The **default inputs** (the **I** rows of Settings › Audio I/O), where you marked any,
stand over the measured inputs last used. Every value is in its row, the name is a new one, and nothing plays: **Enter** makes
the measurement, as always. What the daemon refuses opens the dialog again as typed,
with the reason, new or edited, and is not remembered. In a low window the rows of a dialog scroll (the wheel, or
**↑**/**↓** onto a row) while its title, buttons and any refusal stay where they show. An input or output the audio I/O does not have now stays on its
row as *In 3 (not captured)* or *Out 6 (not open)*, and **Enter** is refused until you pick
another or reopen the audio I/O with it.

| Field | Choices |
|---|---|
| reference | the stream's loopback input; without a loopback mapping it reads "choose the reference" and nothing is made until one is picked |
| measurement | by name: the first **default input** (the **I** rows of Settings › Audio I/O), else the one last used, else the first mic |
| output | by name: the first **default output** (the **S** rows of Settings › Audio I/O). *Output 2* starts at *none* unless your last sweep on this output device had one: a second output would play the same sweep unseen, so further outputs are yours to add. While the reference is the loopback's input, its output must be among them: **Enter** without it is refused, naming the output to add |
| output 2, 3 … | further outputs the same play drives. *Measurement 2* and *Output 2* are always there, after the dialog's other rows; the rows a pick adds (measurement 3 …, crosstalk 2 …, output 3 …) come below them, so a pick shifts none of the rows always there: after the last an empty row (*none*) adds the next; **←/→** to *none* drops one. **Space** lists every output on every output row, one that another row plays on marked with it (*out 6 · on Output 2*): picked, it moves here, that row taking this one's output, and a toast says what moved (**←/→** steps over those). On JACK **←/→** on an output row steps only over the outputs connected at open (stimulus outputs and the loopback's); **Space** lists every output |
| measurement 2, 3 … | further mics the same play records, each into its own trace, the other **default inputs** already in them: once a mic is picked an empty row (*none*) follows to add the next; **←/→** to *none* drops one. No input twice, none the reference; at most 16 |
| crosstalk, crosstalk 2 … | *none* by default. An input you state no output drives (the other channel of a stereo path, a neighbouring channel of the rack): the same play records it and the run reads it as **crosstalk** re the measurement input, a curve on the measurement's trace, not a trace of its own and no distortion figures for it. A pick adds the next empty row; **←/→** to *none* drops one. No input twice, none the reference, none a measurement input; it needs exactly one measurement input (each of these is refused at **Enter** in words). Nothing is detected from level: what you name is read |
| **level** | typed; opens on the **Default level** of Settings › Audio I/O, never the last sweep's. Several, comma-separated (`-40, -30, -20`, at most 16): one run plays each in the order typed, a trace per level |
| from, to | typed, 20 Hz and 20 kHz by default |
| duration | 1 s quick look, 3 s default; 6 s, 10 s and 12 s lower the noise floor |
| repeats | each doubling lowers the floor by 3 dB |
| silence after | 1, 2, 4, 8 s: must hold the room's decay ([room parameters](#room-parameters-iso-3382-1)) |
| gate | off by default, or a length after the arrival in ms (`5` or `5ms`): keeps later reflections out of the response, and limits its low end ([resolution marker](#resolution-and-the-resolution-marker)) |
| LF harmonics | standard (default) or fine: [low-frequency harmonics](#low-frequency-harmonics-lf-harmonics-fine) |
| resolution | 1/12, 1/24, 1/48 (default), 1/96 oct: [resolution](#resolution-and-the-resolution-marker) |
| name | |

**←/→** step a choice and stop at the ends; a text field's text is selected on focus
(**Ctrl+A** selects again), so typing replaces it.

**Space** on an input or output field (or a click on it) opens its **list**: everything the
field can name, one line each, inputs with their live meters. *All* come first, in
the one order every list of inputs has: the device's inputs, the outputs opened as sources,
then other rigs' inputs, as on the Audio I/O page. With eight or more to choose from, the
(up to five) the session's measurements *used last* follow. The cursor starts on the first line; the field's value is the one the field
shows. **↑/↓** move, **Enter** or **Space** picks, **Esc** closes the list and
leaves the dialog open. A list or chooser opened under a resting pointer lights no line
there; once the pointer moves over a line, the cursor goes to it. Every dialog that picks an input has it: transfer, spectrum, RTA,
SPL, sweep, dynamics, the Programme meter's input rows. An input reads as the Inputs list
names it: a side of a named pair by the pair and its side (*11 · Ref L*), a spare input with
no mic named by its channel (*11 · Input 11*), as in the audio I/O dialog and the Inputs list. An output reads as the stimulus bar names it:
its label, else *out 6*.

1. **Enter** makes the measurement and **plays nothing**. It opens on a screen of its own,
   one sweep pane with the focus; the panes before stay with the measurement they belong
   to.
2. **Space** on the sweep pane arms a run with its settings, with the safety of any
   stimulus (the level, the rig's maximum, the lease).
3. **Enter** plays it; **Esc** stops and discards it (of a run of several levels, the
   finished levels are kept). A run refused, failed or stopped by
   anything but this app says why in the pane's title until the next arm or run, any client's, or until its settings change.
4. After the run its generator is off, any other plays on; **Space**, **Enter** run it
   again.

Runs are stored **under the measurement** as *Run 1*, *Run 2* … (F2 renames). A run of
several mics stores one trace per mic, named for its mic: *Run 1 · MM1 left*, *Run 1 · MM1
right* (the mic name, else the device's channel name, else *Input 3*); each carries its own
input's mic curve, so the traces are ready for a spatial average (*Average power*). One mic's refused
analysis fails its level and the error names its input. A run of several levels stores a
trace per level, named for its level (*Run 1 · −40.0 dBFS*; with several mics *Run 1 ·
−40.0 dBFS · MM1 left*); the progress strip reads *level 2 of 4 · −30.0 dBFS · sweep 1 of
1*. The sweep pane draws the newest level in full and the run's other levels under it as
compared runs; **V** / **Shift+V** step through them. A run stopped (**Esc**) or failed
part-way keeps the levels it finished and says it is incomplete (*Run 1 of Rack L
incomplete, 2 of 4 levels stored: …*). The pane's title keeps saying which levels are
missing (*Run 1: −30.0 dBFS, −20.0 dBFS not stored*) until the next run, or until the run's
traces are deleted or ac2d restarts. *Edit
measurement…* changes the settings for the next run. A run is a stored trace, drawn in the
transfer pane like any capture.

### The Sweep / distortion pane

It shows one run of the sweep measurement dropped on it — the selected run when it is one of
that sweep's, else its newest — the fundamental's response above, distortion below; the shown runs of
sweeps ticked in (**C**) are drawn over it in their own colours and listed `Run 2 · cmp` in the
legend. An order less than 6 dB above its own
floor is within the noise: it is drawn dashed 6 dB above that floor, the bound it reads as
(`< −74.0 dB`); the shading is the noise under every order's floor.

The legend and the cursor values are on the plates the transfer and spectrum panes use:
drag one to move it, drag its grip to size its text, double-click to put it back;
*Show/hide legend* and the *Legend top-left* … entries of the palette, and the
*plate background* setting, apply here too. The legend lists the run (its fundamental's
colour), its orders and THD, the compared runs, then what the dotted (*reference*), dashed
(*< floor+6 dB*) and shaded (*noise*) parts of the picture are; a click on a row selects the
row's run. The cursor (**Shift+T**, or a click) reads `fund`, every order, THD and the
reference's orders at its frequency, each in its curve's colour. Every level in dB is
signed, as a level difference is everywhere: the fundamental is the response re the
reference, the orders are re the fundamental (`−40.1 dB`, `+1.5 dB`). **T** at *traces
only* hides the cursor, its values and the mark.

A run with **crosstalk inputs** draws each in the lower plot in a colour of its own after the
orders' (legend `crosstalk pupu in 6`): the undriven input's level re the measurement input's
fundamental, through the same window, against frequency. Where it is within 6 dB of its own
noise it is drawn dashed at that floor, as an order is; the cursor reads `xtalk pupu in 6
−86.2 dB`, or `< −101.3 dB` there. The **dB | %** toggle applies to it too.

The run's **summary**, the lines `ac2 sweep run` prints when done (arrival and reference, THD,
each order's and the reference's highest point, crosstalk inputs), stands on a plate of its
own (*run summary*) at the plot's bottom left: drag it like the other
plates; **T** at *traces only* hides it. A highest point is never taken from the range marked
*coarser than 1/48 oct*; a curve above its noise only there reads *above the noise only where
not resolved*. A THD value taken there ends in *not resolved*.

With no run to show the pane names its sweep and what plays one
(`Genelec 1 m: no run yet — Space arms the sweep, Enter fires it`); with no sweep
measurement yet, the key that sets one up. A distortion value is
shown only where it is at least 6 dB above the noise in its window; elsewhere it reads
`< −72.0 dB` (`< 0.0251 %`). Nothing reads under −144.4 dB, what a 24-bit sample resolves: a
digital loopback has no noise of its own, and its harmonics read `< −144.4 dB`
(`< 0.000007 %`), in the summary `max reference H3 < −144.4 dB everywhere`. Lower the floor with repeats or a longer sweep, not with more
level than the speaker should take.

Behind the measurement's orders, **dotted and faint** in each order's colour, are the
reference input's own (*reference H2* … in the legend's *reference* mark, the cursor readout
and `ac2 ir`): the loopback's distortion against the ideal sweep, drawn where it is valid.
It is the converters' and the path's share. Where an order reads within 6 dB of the
reference's own, a note along the bottom of the plot says so (*H2 within 6 dB of reference
H2 at 12 points, 100 Hz – 1.00 kHz*): there the system's harmonic cannot be told from the
interface's. **E** hides the reference's lines in the focused pane (and shows them again);
the note stays. **T** to traces only hides it with the cursor's values.

| Key | Does |
|---|---|
| the **dB \| %** toggle in the title (or Settings › Display › Distortion in) | distortion in dB re fundamental or percent (log axis), readouts included |
| **G** / **Shift+G** | response & distortion → **impulse response** (harmonics' impulses marked; **T** to traces only hides the marks) linear → log → ETC → **room parameters** table alone, as large as it fits (read across a room; **W** maximises; offered only when the sweep's measurement input is a mic: an electrical path has no room) → back |
| **Shift+I** | straight to the impulse response and back |
| **E** | the reference input's own harmonics shown / hidden in this pane |
| **P** | the fundamental's peaks and dips marked and listed, or not ([Peaks (P)](#peaks-p)) |
| **K** / **Shift+K** | the shown run's response and orders smoothed coarser / finer ([Smoothing](#smoothing)) |
| **V** / **Shift+V** | step through the pane's sweep's runs, selecting each |
| **→** / **←**, **Shift+→** / **Shift+←** | on the response view, the cursor to the next peak / notch of the fundamental up / down in frequency ([Cursor jumps and the mark](#cursor-jumps-and-the-mark--shift-altd)) |
| **Alt+D** / **Alt+Shift+D** | drop the cursor's mark / clear it: the cursor then reads its difference from the mark on the fundamental, on a plate in a bottom corner of the fundamental's plot |

### Low-frequency harmonics (LF harmonics: fine)

At the lowest columns (harmonics below about 1 kHz) every order normally shares one window,
short enough for H5. That gives the lowest floor, but at 25 Hz one resolution cell is about
40 % of the fundamental: a harmonic changing steeply there (behind a roll-off) reads its mean
over the cell, a few tenths of a dB high, and columns below about 20 Hz are not reported.

**LF harmonics: fine** puts each order in its own longest window. For sub and LF distortion
work:

- finer LF harmonics, reported below 20 Hz when the sweep starts there (a 5.5 s sweep from
  10 Hz reads H2 from 10 Hz);
- a **higher floor** at those columns (H2's window is several times longer, its noise with
  it);
- above those columns, identical to standard;
- on a digital path that aliases (a DSP clipper without oversampling) the floor there can
  read folded products and hide a harmonic standard shows;
- a **longer silence after the sweep** (up to four of the longest window), so it is a
  setting of the measurement.

> A longer sweep lengthens every window and lowers the floor: 6 s or 12 s with fine gives
> both resolution and a usable floor at the bottom.

Runs read *… · LF harmonics fine* in the trace list.

### Progress strip

While a sweep runs (from any client or the CLI), a strip over the bottom of the panes
(never resizing them; not in full screen) shows the name and level, *sweep 1 of 2*, a bar
and the time left, then *analysing…*. Its **Stop (Shift+Esc)** button, like **Shift+Esc**
or **Esc** (no window open), fades out, disarms and discards the run (of several levels, the finished ones are kept).

### Sweeps from the CLI

```sh
ac2 meas new sweep --ref 2 --meas 1 --out 1,2 --level -50dbfs --name "Genelec 1 m" \
    [--from 20hz --to 20khz --duration 3s --repeats 1 --gate 5ms --tail 2s \
     --lf-harmonics standard|fine]
ac2 sweep run "Genelec 1 m" [--now]
ac2 ir capture --ref 2 --mic 1 --out 1,2 --level -50dbfs    # same flags; --name names the run
ac2 ir capture --ref 2 --mic 1,3,4 --out 1,2 --level -50dbfs # one play, a trace per mic
ac2 ir capture --ref 2 --mic 1 --crosstalk 6,pupu:6 --out 1,2 --level -50dbfs
```

- `--meas` of `meas new sweep` and `--mic` of `ir capture` take one input or a list
  (`1,3,4`, `3-6`): one play records each into its own trace, and the summary prints per
  trace.
- `--crosstalk INS` (both commands) names inputs no output drives: the play records them
  and each is read as crosstalk re the one measurement input, a curve on its trace
  (another rig's input in the stream: `RIG:N`). It needs exactly one measurement input, and
  a crosstalk input is neither the reference nor a measurement input. The summary prints
  `  crosstalk pupu in 6   at 1.00 kHz  −86.2 dB · highest −71.4 dB at 18.2 kHz` and, where
  it is within its noise, `  crosstalk pupu in 6   less than 6 dB above the noise
  floor at 212 of 480 points (20.0 Hz – 310 Hz)`; `--json` adds `"crosstalk": [{ "input", "name", "at": [{ "hz",
  "db" | "below_floor", "bound_db" }], "max": { "hz", "db" }, "below_floor": { "points", "of", "lo_hz",
  "hi_hz" } }]`. `ac2 trace export` writes a `xtalkN_db`, `xtalkN_floor_db` column pair per
  crosstalk input, named on a `# sweep_crosstalk:` line.
- `--level` takes one level or a list (`-40dbfs,-30dbfs,-20dbfs`, at most 16): one run plays
  each in the order typed and stores a trace per level (`Run 1 · −40.0 dBFS`), printing
  `PLAYING level 2/3 −30.0 dBFS` as each level starts. Every level is checked against the
  maximum before anything plays. A run stopped or failed part-way keeps the levels it
  finished (`INCOMPLETE: …`) and exits with an error.

- `ac2 ir capture` runs the sweep measurement with exactly those settings, making one
  (`Sweep 1`, …) when there is none; the same command again is its next run.
- Like `gen`, both arm and wait: **Enter** plays, **Esc**/**q**/**Ctrl-C** stops. The daemon
  disarms once the sweep has played.
- `--now` plays right after the armed line, for a script: no keys are read and end of input
  does not stop it; Ctrl-C, SIGTERM or `ac2 gen stop` from another client end it sooner (the
  level playing is discarded). The command returns once the result is printed, exit status 0,
  or non-zero with the reason on a stopped or failed run. Without `--now` nothing plays
  until Enter, also when stdin is not a terminal.
- It prints THD at 100 Hz, 1 kHz and 10 kHz and each order's highest point where the
  window resolves it (`--json`: JSON lines), and the octave room table for a mic input; for a
  line or digital input one line names `ac2 ir metrics <id>` instead.
- `ac2 trace export <sweep> --csv out.csv` writes every curve (response, each order and its
  floor, THD), the analysis facts and the IR; its source line names the measured input as
  at the run (`pupu in 5`); a line input's export keeps the room parameters' JSON line
  without the readable table. `ac2 trace import` restores the sweep.
- With a mic curve in use on its input the sweep shows it corrected
  ([after capture](#mic-curve-on-a-stored-trace)); export columns stay as measured. A crosstalk
  curve is corrected for both mics: the measurement input's curve and the one in use on the
  crosstalk input at the run. `ac2 trace show`, the pane's caption and the export's
  `# crosstalk_mic:` lines name it, or say there is none. It can be put on, changed or taken
  off [afterwards](#mic-curve-on-a-stored-trace) too.

### Arrival

A sweep's arrival is its IR peak re the reference, interpolated band-limited to about a
thousandth of a sample on a clean path, shown to the µs (`arrival 0.004 ms`). Phase, the
IR's t = 0 and the export's `delay_ms` and `sweep_info` `arrival` refer to it, so a
sub-sample delay does not show as phase lag rising with frequency
([subsample-arrival-group-delay.md](design/subsample-arrival-group-delay.md)).
`ac2 trace delay-diff A B` prints the difference of two traces' delays to 0.1 µs with the
path length (`+3.7 µs · +1.3 mm @ 20 °C`; `--temp` sets the air temperature).

### Room parameters (ISO 3382-1)

Every sweep computes EDT, T20, T30, C50, C80 and D50 per octave (and one-third octave) and
broadband ([room-metrics.md](design/room-metrics.md)). The sweep pane's IR view shows the
octave table under the plot when tall enough; the room view (**G** from the IR) shows it
alone in large type. `ac2 ir metrics <sweep> [--third] [--json]` prints it; `ac2 ir capture`
prints the octave table; the CSV export carries it.

| Shown | Means |
|---|---|
| `noise` | the decay meets the noise too soon: T30 needs 45 dB of decay range, T20 35 dB, EDT and C/D 20 dB |
| `short` | the decay is too short for that band's filter |
| `—` | no decay, e.g. an anechoic measurement |
| T30 with `*` | a curved decay (more than 10 % above T20) |

The silence after the sweep must hold the decay: **Silence after** or `--tail 4s`; a 2 s
hall wants 4 s.

## Dynamics measurement: attack, release and programme dependence

A dynamics measurement times a compressor, limiter or VCA
([dynamics.md](design/dynamics.md)): a carrier at a pilot level below the threshold, with
bursts at each burst level and length, each followed by a rest that lasts until the
processor has recovered (at least 2 s, at most `--rest-max`). Every measured input is read
against the reference, so the source's own level never enters. It is made and run from the
app ([below](#the-dynamics-pane)) or the CLI.

```sh
ac2 meas new dynamics --name "Studer VCA" --ref 7 --meas 5,6 --out 3,4,5 \
    --carrier 1khz --pilot -33dbfs --bursts -8dbfs,-5dbfs,0dbfs \
    [--durations 3ms,10ms,30ms,100ms,300ms,1s,3s,10s --rest-max 30s --onset zero|peak]
ac2 dynamics run "Studer VCA" [--name …] [--rests-from "Run 1"] [--wide] [--now]
ac2 trace show "Run 1"            # the run's table as the pane's Table reads it
ac2 trace export "Run 1" --csv vca.csv
```

- The carrier plays as the nearest frequency whose period is a whole number of samples
  (1 kHz at 44.1 kHz plays as 1002.27 Hz); burst lengths are whole periods. Both are stored.
- A burst lasts at least 3 carrier periods (3 ms at 1 kHz, 0.375 ms at 8 kHz, 30 ms at
  100 Hz): a shorter one has no steady part to find its edges or time anything in. A shorter
  `--durations` entry is refused, naming the shortest at that carrier, at `meas new` and
  again at every run (the carrier snaps to the stream's rate). Without `--durations`, the
  defaults are those of 1, 3, 10, 30, 100, 300 ms, 1, 3, 10 s at least 3 periods long.
- A burst louder than the max level (`ac2 gen max-level`) is kept in the measurement, as a
  sweep's level is; the run refuses it until the max level is raised.
- The run arms at the highest burst level and shows the longest it can take (every rest at
  `--rest-max`); **Enter** plays, **Esc**/**q**/**Ctrl-C** stops and discards it. The daemon
  disarms once the last rest is in. `--now` plays at once with no key read, as for a sweep
  ([above](#sweeps-from-the-cli)); the command returns as soon as the table is printed.
- It starts with a linearity check: the pilot and 6 dB below it must have the same gain,
  else the run fails (`pilot is not below threshold`): lower `--pilot`.
- The printed step table has a block per measured input: its head line (the input, its
  envelope delay at the carrier and its gain at the pilot), a verdict line, then a row per
  step. The verdict reads `no gain reduction at any level`, or `gain reduction from −5.0 dBFS
  up: 6.3 dB at 0.0 dBFS (settled)` (the levels listed when they are not the top ones; the
  largest at the burst's end when no burst settled), and names the levels it `can't tell`: no
  burst there settled, no release could be timed and the gain was not still 1 dB or more down
  at the end of the rest (a slow processor on its way back). It reads `can't tell: the gain is up to 24.3 dB
  above its baseline after a burst` where the rests after the longer half of a level's bursts end (their median) 1 dB or more above the pilot's gain: a
  room or a filter that still rings with the burst builds up as slowly, and that looks like
  gain reduction. Measure the processor without that path.
- A muted or dead input reads `no signal` for `GR end` and `gain drift`, and `can't tell` for
  the times that need them. An input silent from the start reads `no signal at the pilot`; the
  other inputs of the run are kept. Mains hum or noise left by a mute is no signal. With a
  carrier within about 2 % of a hum frequency (50, 60, 100, 120, 150 Hz …) hum cannot be told from the
  carrier, and a muted input reads numbers: choose another carrier.
- By default a row has the nine columns that fit a terminal: `dBFS` (burst level), `burst`,
  `rest` (as played; `*` reached `--rest-max` without recovering from
  the burst's gain reduction), `GR end` and `GR set` (gain reduction at the burst's end and the level's settled value), `attack τ`, `release τ`,
  `recov 0.5`, `THD set`. `--wide` prints every column: `step`, those, `attack 2dB`,
  `settle 0.5`, `overshoot`, `recov 2dB`, `THD atk`, `thump end`, `gain drift`. A time reads
  `≤ 1 period`, `can't tell` or `no GR` where there is nothing to time; a level not
  6 dB above its floor (what a moving gain leaks into it, and the input's noise) reads
  `< floor+6 dB`, as in the pane. `GR` counts gain taken away
  (`7.5 dB` is a gain of −7.5 dB); `gain drift` is the gain at the end of the step's rest
  against the pilot's at the start, so `−0.15 dB` there is a path that has become quieter. It
  reads wherever it was measured; where no time says how fast the processor recovers, the app's
  readout says `baseline can't tell` beside it. With `--json` the stored event carries the whole table and each
  input's `verdict`.
- The envelope delay at the carrier is not the arrival a sweep or the delay finder gives: a
  filter in the path delays 1 kHz's envelope differently from the impulse's peak.
- `--rests-from` replays a stored run's rests instead of adapting them, so a before / after
  pair plays an identical programme and its rows compare one to one.
- The CSV export holds the whole step table (every harmonic window and thump) and each
  step's gain and harmonic envelopes; `ac2 trace import` restores the trace.

### The Dynamics pane

**New measurement… › Dynamics** opens the dynamics form on a screen of its own with one
Dynamics pane: reference, measured inputs (one row each, as the sweep's), output, carrier,
onset, pilot, burst levels and lengths, longest rest, name. Pilot and bursts have no default:
they depend on the processor's threshold. A burst holds at least 3 periods of the carrier
(3 ms at 1 kHz). A loudest burst above the max level is kept, with a
note: its run is refused until the max level is raised. **Edit** on its row opens the same
form; a change made while a run plays is for the next run. **Space** on the pane arms its measurement (the carrier at the
loudest burst; a measurement with runs first asks whether to adapt the rests or replay a
run's), **Enter** plays, **Esc** stops and discards it. The pane title shows the step and
phase while it plays; a run refused or failed raises a banner with the reason, and the pane
title keeps it until the measurement is armed or run again, by any client, or its settings
change (a sweep's and a level-steps measurement's pane too). A run ended by a
stop did not fail: it is said once, as *dynamics run stopped: …* with which stop it was, and
the title keeps *run stopped: …* as long, unless this app stopped it.
The stored run joins the pane.

Every measured input of every run on the pane is a curve (its measurement's runs, then each
entry dragged on). Each curve's **verdict**, as `ac2 dynamics run` prints it, stands on a
plate (*verdict*) at the plot's bottom left, a line per curve in its colour (`VCA L · Run 1:
…`); **T** at *traces only* hides it. The Steps grid and the Table end above it, so it covers
no value until it is dragged over one; a pane with no room for both shows the values alone. Curves **A** and **B** compare step by step; the picked step (a burst
level and length) is shared by every view.

| Key | Does |
|---|---|
| **G** / **Shift+G** | Steps → Envelopes → Release → Table |
| **Z** / **Shift+Z** | picked step's level down / up |
| **X** / **Shift+X** | picked step shorter / longer |
| **K** / **Shift+K** | the metric a Steps cell shows (the Table's columns in order) |
| **B** / **Shift+B** | next curve A / next curve B (B passes through none) |
| **D** | Envelopes: gain reduction or THD (H2–H5) |
| **E** | Release: every level of A, or the picked level of every curve |

- **Steps**: a level × length grid of A's metric, A − B beside it where B is on. A
  difference within the metric's tolerance (0.3 dB, 25 % of a time, 3 dB of a THD) is drawn
  plain; beyond it the cell is shaded. A cell whose step started from a moved baseline is
  hatched. Click a cell to pick it; double-click also shows its envelopes.
- **Envelopes**: the picked step's onset above its release, every curve, one y scale. Time is
  linear to one carrier period, log after. Fetched for the picked step only.
- **Release**: release τ and recovery against burst length, log axes; a bound (`≤ 1
  period`, `not recovered`) is a hollow ring.
- **Table**: A's and B's rows and their difference.
- Different programmes never compare (`programmes differ`); rests that differ say so. A time
  or level that is not a number reads as the CLI's words and never enters a difference
  (`can't compare`).

## Level steps: gain, THD and THD+N against level

A level-steps measurement steps a sine through a list of levels at one or more frequencies
and reads, at every step, each measured input's gain re the reference, its THD and its
THD+N, with the same analysis as the harmonics plate. It finds where a line stage, an
interface or an amplifier starts to distort, and its noise floor at low levels. It is made
and run from the CLI or the app.

```sh
ac2 meas new steps --name "Line amp" --ref 7 --meas 5,6 --out 3 \
    --freq 100hz,1khz,10khz --levels -40dbfs,-30dbfs,-20dbfs,-10dbfs [--dwell 2s]
ac2 steps run "Line amp" [--name …] [--wide] [--now] [--json]
ac2 trace show "Run 1"            # the run's table as the pane's table reads it
ac2 trace export "Run 1" --csv amp.csv
```

- Every level is checked against the max level (`ac2 gen max-level`) and the output limit
  before anything plays: one level above refuses the whole list. A list above the max level
  is kept in the measurement; the run refuses it until the max level is raised.
- The levels play in the order given at each frequency in turn. A level change is the
  output's 20 ms ramp, a new frequency a fade out and in; each step is read for `--dwell`
  from the moment the change has reached the inputs, so no step's reading holds the one
  before. Each frequency plays on the nearest bin of the analysis (1 kHz at 48 kHz with a
  2 s dwell plays as 999.0 Hz; with 0.5 s as 996.1 Hz); the frequencies played are stored.
- **Enter** plays, **Esc**/**q**/**Ctrl-C** stops: the steps finished are kept as a trace
  marked incomplete, and their table is printed. `--now` plays at once with no key read.
- The table has a block per measured input: its name and the span of its gains (`gain
  −28.1 dB at every level (within 0.1 dB)`, else `gain −28.1 … −31.4 dB`; no verdict), then a
  row per step: `dBFS` (played), `out dBFS` (the input's fundamental), `gain`, `THD`, `THD+N`,
  with a `freq` column first when several frequencies were played, and `CLIPPED` after a row
  where a sample reached full scale. `--wide` adds the reference's level. THD is a
  figure where all its harmonics together stand 6 dB above their noise, as a sweep's is;
  otherwise it reads its upper limit (`< −92.0 dB`), even when one harmonic alone shows.
  THD+N has the noise in it and reads a figure down to what a sample resolves
  (`< −144.4 dB`). One the analysis cannot read says `can't tell`. With `--json` the stored
  event carries the whole table.
- Another rig's input (`pupu in 5`) is read on that rig's clock, so the sine is not held on
  a bin of its analysis; the table says so on its head line.

In the app, **Ctrl+M → Level steps** opens its dialog: reference, measured inputs, outputs,
frequencies (`1000` by default, up to 8), levels (dBFS, required, in play order), dwell
(1, 2, 4 or 8 s) and name. Enter makes it without playing; it opens on a screen of its own
with one Sweep / distortion pane, drawn against level:

- Gain re the reference above; THD (solid) and THD+N (dashed) re the fundamental below, in
  dB or % as the title's **dB | %** toggle says. One colour per input (and frequency), the
  steps as points joined; a figure within the noise is a hollow point at
  the bound it is under. An input
  with no sine read is said in words, never as a level.
- **←/→** or a click puts the cursor on a level; the readout reads `−12.0 dBFS · gain … ·
  THD … · THD+N …` for every curve. **G/Shift+G** shows the run as the CLI's table and
  back. **V/Shift+V** steps through the measurement's runs.
- **Space** arms the run (a sine at the first frequency, at the highest level, on its
  outputs), **Enter** plays it, **Esc** stops: the steps finished are kept as a run marked
  incomplete. The pane's title counts the steps as they play and says why a run was refused
  or failed. One run plays at a time
  (sweep, dynamics or level steps).

## Sessions

The measurements and traces on the daemon are the **working state**. It belongs to a saved
session (a name in the daemon's session directory, a folder on the daemon's machine, or a
file on your computer) or is **untitled**. The top bar shows its name and, in the warning
colour, *unsaved changes*. **Ctrl+S** saves it where it came from (untitled: *Save as*).
Click the name, **Alt+S** or palette *Sessions…* opens the Sessions dialog
([sessions.md](design/sessions.md)):

| Row | Does |
|---|---|
| **New session** | no measurements or traces, then the **Audio I/O** settings for the new session's interface and channels |
| **Open…** | a session file (`.ac2session`) or folder on this computer (home, USB sticks and other removable media) in a browser with finger-sized rows |
| **Save** | back to where it came from; untitled, or a file this app did not open or export: asks for a name first |
| **Save as…** | a new session on the daemon; it then belongs to that one |
| **Export…** | an `.ac2session` file on this computer; a session opened from a file saves back to it |
| **Recover previous: …** | brings back what the last New or Open replaced while it had unsaved changes |
| *Recent* | the daemon's saved sessions and files opened on this computer, newest first |

Backspace goes up a folder; Esc goes back or closes.

- **New** and **Open** ask **Save / Discard / Cancel** with unsaved changes (**Save as…** in
  place of Save when the work is untitled). Discarded changes stay recoverable until the
  next New or Open replaces something.
- Quitting with unsaved changes on the simulated rig asks **Save** (**Save as…**) / **Quit
  without saving** / **Cancel**: the app stops the simulated rig, which keeps no autosave, so
  changes left unsaved are lost. Any other rig's changes stay in its daemon's autosave.
- **Save as** onto an existing session asks first (**Cancel** is the default).
- An opened session comes up disarmed and keeps the open audio I/O.
- A session of the format the rigs last ran is opened by upgrading it (its original
  `session.json` is kept beside it as `session.json.v<N>`). One of any other format version
  is refused, naming the version, and the dialog offers
  **Import its traces** (they arrive as imported traces; nothing is converted). For its
  measurements too, use `ac2 session salvage`.

| CLI | Does |
|---|---|
| `ac2 session status` | the working state: name, *unsaved changes*, when saved, what could be recovered; the autosave and any log not saved |
| `ac2 session new [--discard]` | new, empty measurements and traces |
| `ac2 session save` | saves to the session it belongs to; one loaded from or exported to a file on a client's machine needs `save-as <file>` (the daemon knows that file by name only) |
| `ac2 session save-as <session> [--force]` | saves as another session; `--force` replaces an existing one |
| `ac2 session load <session> [--discard]` | opens one, disarmed (`load`, because `stream open` opens the audio I/O) |
| `ac2 session recover` | brings back what the last `new` or `load` replaced |
| `ac2 session salvage <session>` | brings a session of another format version into the current working state (below) |
| `ac2 session export <file> [--session <name>]` | writes an `.ac2session` file here: the working state or a saved session; into a folder under the next free name, over an existing file only with `--force` |
| `ac2 session import <file> [--name <n>] [--force]` | stores a file or folder from here as a saved session on the daemon, without opening it |
| `ac2 session list` | the daemon's saved sessions |
| `ac2 session rename <session> <new name>` | renames a saved session; never replaces one |
| `ac2 session delete <session>` | deletes a saved session from the daemon (not the open one) |

`<session>` is a name, a folder on the daemon's machine, or an `.ac2session` file here (sent
in checked chunks). `new` and `load` with unsaved changes are refused (exit code 4) unless
`--discard`. A network client never names folders on the daemon's machine. An `import
--force` cut short by a power cut, after the old session was moved aside and before the new
one was in place, leaves the old one: the daemon puts it back as it starts.

The session file commands (save, load, new, recover, salvage, list, import, delete, rename
and export) wait for the daemon's disk however long it takes (a 100 MB session packs for
about a minute on a Pi): the CLI says once on stderr that the daemon is still at it, and the
app's Sessions dialog shows how long it has waited. The wait lasts while the daemon is alive;
one that falls silent for 10 s, restarts, or was never heard from (its data port
unreachable), ends it with an error. Ctrl-C stops the CLI waiting, not the rig working: the
daemon finishes what it began (an export packs to the end), and until then every other
session file command, an export asked again included, is refused with what the rig is
doing, for whom and how long it has been at it.

**Salvaging an older session.** After an update that changes the session format, the daemon
upgrades an autosave of the format the rigs last ran by itself (its original manifest kept as
`session.json.v<N>` inside it). Only an autosave older than that is set aside as `autosave.vN`
and the start is empty. `ac2 session salvage <folder
or .ac2session file>`, where that path is readable, rebuilds it on top of what is there:

- each measurement with its name, kind, settings, colour, own pane layout, and a transfer's
  delay and tracking (a dynamics measurement louder than the max level too: only its run is
  refused), how its live curves read (offset, polarity, coherence mask, phase reference,
  hidden) and its EQ sets (with their bypass and console mark; a mark of a set edited since
  is named in the summary); a pane layout of an older shape is not mapped: that measurement opens
  with the default layout, and the summary says so; a compare list of an older version is
  dropped and named in the summary (pick its curves into a pane again); pane references to
  what was not restored are dropped;
- each stored trace with its name, colour, slot, offset, polarity, nudge, smoothing and
  lock, under its measurement (uploaded in chunks: a trace of any size); math traces on the restored items;
- measurements that were running are started when the open audio I/O captures their
  inputs (open the audio I/O first);
- panes and the selection that showed a measurement come back to it once it is recreated.

The old file is read setting by setting: a setting dropped or added since is named in the
summary, which lists every item as restored or skipped. Not brought back, and named in the
summary: an SPL meter's per-second Leq history (the log stays in the old folder), an
after-capture mic curve, a delay's offset from the found arrival (the delay itself is
applied); and, one line per kind with a count, spatial walks, their plans, other rigs'
inputs, and run numbering (a measurement's next sweep or dynamics run counts from 1 again).
Trace provenance (where each trace was captured from) is not kept: the traces read as
imported, and the summary counts them. Run twice, a measurement a run before made is not made
again: one already there with the same settings, offset, delay and EQ set names (the summary
says so, and names what of the old one it did not apply, such as its colour), and under it a
trace of the same name imported from the same file. A measurement made again by hand under
the same name differs in one of these, so the old one is made beside it; a trace imported
beside another of its name is counted on the summary's "also" line. With a session name, or a path only on the
daemon's machine, the traces are imported, and each SPL log the daemon can read (written by
a build with the same log version) comes back as a stopped SPL meter named
"`<name>` (salvaged)" on the logged input, holding the whole log with its band log: limits
are not in the log, so set them again to judge. A log of an older version is listed as
refused and stays in the old folder as plain CSV.

A session holds the measurements and traces (slots, display edits, sweep distortion and
IRs) and each SPL meter's per-second log (a running meter is not an unsaved change, nor
the first screen the app lays out and keeps on a measurement that had no panes of its own:
panes the operator changes are). Not
**calibrations**: they describe the machine's hardware and stay in its calibration store.
An `.ac2session` is a compressed archive of a session folder with a checksum; the daemon
refuses one that is damaged, larger than 1 GiB, or unpacks to more than 4 GiB, and one the
daemon's disk cannot take while keeping 1 GiB free.

A session on the daemon is renamed or deleted from its row in the Sessions dialog: **F2**
renames (type the new name, **Enter**; a name in use is refused, never replaced), **Delete**
(or **Backspace**) asks *Delete session …?* with **Cancel** the default. The open session
is not deleted (save it under another name or start a new one first); renamed, it stays
the open one under the new name.

### Autosave

The daemon (`ac2d`, whether the app, `ac2 daemon start` or the user service started it) **autosaves** the same
content 1.5 s after the last edit of a burst (at most 10 s after the first) and once more
when it stops. On the next start it loads it as `session load` does — disarmed, no audio
stream (restored measurements wait for one), same session name and *unsaved changes* — and
logs what was restored. A simulated rig does not. While a large session loads, the top bar
and `ac2 status` say *restoring the session*, and the rig takes no commands.

The top bar shows the state (`ac2 status` and `ac2 session status` print it too):
*autosaved 5 min ago*, *saving…*, or *autosave failed: <reason>* in the warning colour
(it retries; hover for the whole reason).

Files, in the ac2 data directory (`~/.local/share/ac2` on Linux, `~/Library/Application
Support/ac2` on macOS, `%APPDATA%\ac2\data` on Windows):

| | |
|---|---|
| `autosave/` | the current autosave (a session directory); inside it `session.prev.json` is the one before, used should the newest be damaged |
| `autosave.v<N>/` | an autosave of another session format, set aside at start, not deleted |
| `autosave.damaged-<time>/` | an unreadable autosave, set aside |
| `autosave.set-aside-<time>/` | the measurements (traces, logs, plans, walks) of a readable autosave this build refuses — a check added since they were saved — set aside on their own while the rest is restored |
| `autosave.unrestored/` | what `ac2d --no-restore` did not load (`autosave.unrestored-<time>/` when an older one is there: it is kept) |
| `autosave.replaced/` | what the last New or Open replaced with unsaved changes (**Recover previous**) |
| `rig-logs/` | the rig meters' logs (`spl/`), named by `logs.json` (`logs.prev.json` the one before); the meters themselves are in `rig.json` |
| `rig-logs.v<N>/`, `rig-logs.damaged-<time>/` | a rig logs folder of another format (`-<time>` appended when the name is taken), or unreadable, set aside at start; the rig meters start new logs. Inside a folder that reads, a damaged `logs.json` is kept as `logs.json.damaged-<time>` and the one before it read |
| `rig-logs.session-v<N>/` | a rig logs folder in the session format (`session.json` in it and no `logs.json`, `<N>` its session format; `-<time>` appended when the name is taken), set aside once at start; the rig meters start new logs and Leq windows. Plain CSV in `spl/`; delete it by hand when not needed |
| `autosave.unnamed-files/`, `rig-logs.unnamed-files/` | SPL and band logs no meter carries on, moved out at a start (`spl_<file>.unnamed-<time>`: left unnamed by a cut, refused, or not appendable) or when their log ended (`spl_<file>.ended-<time>`: *New SPL log…* ([A new log](#a-new-log)), the meter deleted, a session loaded over it). Never deleted: it grows only when you end logs or a file is damaged; clear it by hand. Plain CSV: drop the `spl_` prefix and the `.unnamed-<time>` / `.ended-<time>` suffix and it opens in a spreadsheet; put it under that name in `spl/` of a copy of a session folder and `ac2 session salvage <folder>` brings it back as a stopped meter (salvage reads `spl/*.csv` only) |

Any of these loads by path: `ac2 session load ~/.local/share/ac2/autosave.unrestored`.

When an SPL meter's log cannot be written (a full disk, a read-only or missing directory)
every pane shows **LOG NOT SAVED · disk full** in the warning colour, and `ac2 status`
prints `! log       NOT SAVED: SPL log of Main not saved for 12 min: disk full` under
*AUTOSAVE* (`ac2 session status`: `log          NOT SAVED: …`). The meter and its Leq history on screen are complete; the file misses the
seconds since then until a write succeeds again (tried every 30 s and with each autosave),
when the banner goes by itself. Free space and wait, or save the session elsewhere.

The app's own preferences (`ui.toml`) that cannot be written stay unsaved and are tried
again every 30 s; the first failure is a notification.

To spare SD cards and batteries, a write adds only changed traces; an SPL meter's
per-second log is appended every 30 s and synced every 5 min and at stop (after a power cut
it is back to its last few minutes; after a daemon crash, 30 s).

After a power cut a state file may be torn. The daemon never refuses to start over one: it
sets the file aside as `<name>.damaged-<time>` (never deleted), reads the copy before the
last write where it keeps one (`rig.json.prev`, `calibrations.json.prev`) or starts without
it, and goes on metering; `rig.json` and `calibrations.json` are copied to that name
instead and replaced by what was read, so the file is never missing. A `rig.json` or `calibrations.json` of another format version
(an older or newer build's) is set aside as `<name>.v<N>` (never deleted) and nothing is
read from it: the daemon starts as with no file. In `rig.json` a part that cannot be read (one rig meter, the
outputs, the max level…) costs only that part: the rest is read, and the copy set
aside keeps what was lost. An SPL log cut mid-row keeps every whole row and carries on
after it (nothing is reported). An SPL or band log written by a build with another log
version is not damage and is never converted: it is moved whole to
`<autosave>.old-version-files/` as `<file>.v<N>-<time>` (plain CSV, readable in any
spreadsheet), and the meter starts a new log; its band log and mark, not read with it, go to
`<autosave>.unnamed-files/`. A damaged trace or SPL log costs only itself (moved to
`<autosave>.damaged-files/`). So does a measurement (trace, SPL log, plan, walk) the autosave
holds but this build refuses, say a setting a newer check no longer allows: it is kept as a
session of its own in `<autosave>.set-aside-<time>/`, the reason names it (id and name), the
rest of the session is restored, and the traces it owned stay, filed under no measurement
(as **Delete, keep traces** leaves them). Whatever depended on it (a math trace computed from
it, a walk with it) is set aside with it. The app shows **FILE DAMAGED · what** until the daemon
restarts, and `ac2 status` prints a `! damaged` line under *AUTOSAVE* for each file with what
was done. A file of another format version (the autosave, the rig logs, `rig.json`,
`calibrations.json`, an SPL or band log, the network setting, a plan file) is whole, so it
reads differently: **OTHER FORMAT · what** in the app (**FILES SET ASIDE · d damaged, o other
format** when both kinds were found) and a `! other format` line, e.g. `rig settings
rig.json set aside: written by format 16, this build reads 18; no max level read: this start
began at −50.0 dBFS; … · kept as rig.json.v16`. When no max level was read, the banner says
so second, where a narrow window keeps it: **OTHER FORMAT · started at −50.0 dBFS · rig
settings**. The top bar shows **n files set aside** while any are listed (**n files not
read**, and **FILES NOT READ** in a banner of both kinds, when any could not be moved);
hover it for a short line per file (`rig settings rig.json: other format, kept as
rig.json.v16`, `…: damaged, kept as …`, `…: damaged, still in place`, `…: not read, still in place`; past four, `+N more ·
ac2 status`); `ac2 status` gives every line in full. A file that could not be renamed aside
reads **not read:** and ends **· could not be set aside**: it is never written over until it
is moved away and ac2d restarted. An autosave or rig-logs folder that could not be read and
could not be set aside (damaged, too) is held the same way, as is an autosave that `ac2d
--no-restore` could not move. Meanwhile with `rig.json` the max level cannot be raised, with
`calibrations.json` the calibration store is read-only, with the autosave folder the session
is not autosaved (**autosave off** in the top bar, `OFF FOR THIS RUN` in `ac2 status`), and
with the rig logs folder the rig meters meter without a log on disk (**LOG NOT SAVED · no
log this run**, and `NOT SAVED: Stage: no log this run` in `ac2 status`). A `rig.json` of the previous version is upgraded in place and
not listed, unless the upgrade fails: then it is listed as damaged.

| Flag | Does |
|---|---|
| `ac2d --no-restore` | starts empty |
| `--autosave <dir>` | puts the autosave elsewhere (one daemon per directory) |
| `--no-autosave` | keeps everything in memory only |
| `--ephemeral` | keeps nothing (a simulated rig): no autosave, calibrations, rig settings, plans, rig logs or recordings, a new rig id each start; logs to `ac2d-sim.log` |
| `--rig-logs <dir>` | where rig SPL meters keep their logs ([rig measurements](#rig-measurements); not affected by the three above) |

### Watchdogs under systemd

Under systemd `ac2d` and `ac2-ui` tell the unit when they are ready and keep a watchdog
fed, so a frozen program is restarted instead of showing a stuck value: `ac2d` pings from
its control loop (what answers clients and sends keepalives), `ac2-ui` after each frame it
draws (it draws at least once a second while a watchdog is set). A unit for them:

```ini
[Service]
Type=notify
WatchdogSec=10          # ac2d; 5 for ac2-ui
TimeoutStartSec=60      # ac2-ui: its first frame waits for the GPU
Restart=always
```

`NotifyAccess=main` (the default) is right when the program is the unit's main process,
also through a wrapper script that `exec`s it. Without `NOTIFY_SOCKET` (a desktop, macOS,
Windows) none of this does anything. Design: `docs/design/watchdogs.md`.

## Recording and replay

A **recording** keeps exactly what the converter delivered on the stream's inputs, with
what the operator was doing, so measurements can be re-run later (another machine, build or
settings) and a rig problem examined after the show. It is not a programme recorder: no
compression, no outputs ([raw-capture.md](design/raw-capture.md)).

### Recording

- **App:** palette *Record* (type `rec`) records every input and every output opened as
  a source, so the stimulus outputs too; it stops by itself after the time on Settings › Recording (1 h default, up to 8 h), or at the file size there if you set one
  (**Size limit**: `2GB`; `none` by default), whichever comes first. The top bar shows `REC 1:23 ·
  23.0 MB` (audio time in the file), then `recorded show · 1:23 · 23.0 MB (time limit)` or
  the failure.
- **CLI:** `ac2 rec start --max 10min [--in 1,2] [--max-size 2GB] [--name show]` (`--max`
  required), `ac2 rec stop`, `ac2 rec status`, `ac2 rec list`, `ac2 rec delete <name|path>`
  (not the one being recorded or replayed).

One recording at a time. It ends and is kept on stop, at its time or size limit, on a write
error (disk full: everything before is kept), when the stream closes or reopens, and when
the daemon stops. Closing or reopening the audio I/O, a replay, or a session load, new or
recover that ends one says so to whoever asked (*recording show ended: the audio stream
closed or reopened under it (its file is kept)*). Gaps (an xrun, a slow disk) are never filled: the sidecar says where
samples do not follow each other.

A remote input (another rig's) is recorded as the measurements read it, at this rig's
sample index. Where its stream did not arrive (the other rig closed, the network dropped, a
block came too late), the file holds zeros on that channel, and the sidecar marks every
such span: the top bar adds `· 3 remote gaps`, and `ac2 rec list` counts them. A replay
offers the remote input as an input after the local ones (`rig-b In 2`) and reads those
spans as lost time, as live, never as silence.

Files go to `recordings/` in the ac2 data directory on the daemon's machine (`ac2d
--recordings <dir>` elsewhere); a name is never reused:

| File | Holds |
|---|---|
| `<name>.wav` | 32-bit float, the inputs in order, bit for bit as captured; RF64 past 4 GiB |
| `<name>.ac2rec.json` | the sidecar: device, inputs with their mics and roles, calibrations, every measurement and generator change during the recording, and the gaps |

### Replay

**Replay** opens a stream on a recording instead of a device: the running measurements
analyse it with the recorded device's calibrations and mic curves, no outputs.

- **App:** palette *Replay recording…* (a name or a path).
- **CLI:** `ac2 stream replay <name|path> [--fast]` (a name from `ac2 rec list`, or a
  `.wav` / `.ac2rec.json` path). Real time by default; `--fast` goes as fast as the
  measurements allow, never dropping audio.

Replay reproduces samples, blocks and gaps exactly: block-averaged results (transfer,
spectrum, SPL) match the live run to rounding; anything paced by wall time (RTA averaging,
the per-second SPL log) matches closely only in real time.

**A recorder's WAV:** `ac2 rec import ZOOM0001.WAV [--name flat4] [--dir DIR]` turns a 16-,
24- or 32-bit PCM or float WAV into a recording `stream replay` plays; it runs locally, no
daemon needed. Used for the [band transfer](#4-a-recorder-at-the-place).

## Calibration and SPL

Every input is declared **mic**, **line** or **digital** (**M** / **L** / **A** on the input
in Settings › Audio I/O; `ac2 stream inputs --kind 3=line`): a backend cannot tell an AES
feed from an analogue one, so nothing is inferred. A mic reads dB SPL through its
calibration; a line input reads dBFS, and dBu once it has a line calibration; a digital
feed reads dBFS and is never calibrated (0 dBFS is its full scale). Two inputs of one kind
(two mics, two line or two digital inputs) can be a **stereo pair** (`ac2 stream inputs --pair 3,4=Main`, repeatable; the pairs
given replace the current ones, `--no-pairs` clears them); a mic pair gets bars and a correlation but no loudness. A mic
input carries a **mic name** (**N**, `ac2 stream open … --mic 3=M30`, `ac2 stream inputs
--mic 3=M30`); `ac2 stream inputs` alone lists the setup, one line per input in the app's
words (`in 1 · mic MM1 · 90° · verified …`, `in 3+4 · line · pair Main · dBFS`). The
daemon's machine stores, in its calibration store:

- **Sensitivity** (dB SPL of 0 dBFS): per device, input and mic.
- **Line calibration** (dBu of 0 dBFS): per device and line input. Feed the input a steady
  tone, measure its RMS voltage at the input and give the volts; the daemon measures the
  tone's level itself, as the electrical calibration does: `ac2 cal line --channel 3 --volts
  1.228v` prints `in 3: 0 dBFS = +13.0 dBu (1.228 V at −9.0 dBFS)` (a +4 dBu tone measured
  at −9 dBFS: full scale +13 dBu). The input's rows then say *dBu · full scale +13.0 dBu*
  with the calibration's age.
- **Mic curves** (the **mic library**): per mic, any number, each with a short **label**.

#### Sensitivity

It calibrates the whole chain, preamp gain included: **change the gain and calibrate
again**. SPL is computed from the raw input level with it.

| Method | How |
|---|---|
| **acoustic** (the reference method) | a 94 dB (or 114 dB) calibrator on the mic. CLI: `ac2 cal spl --channel 3 --ref 94db` (`--freq` when the calibrator is not 1 kHz). App: **C** on the input in the Calibrations view. |
| **electrical** ([below](#calibrating-without-a-calibrator-electrical)) | no calibrator, but a true-RMS voltmeter at the input and the mic's data-sheet sensitivity, with a stated uncertainty (±1 dB). **E** in the Calibrations view, or `ac2 cal electrical`. |

The app's acoustic dialog shows the input's level live and takes the mic name (prefilled),
the calibrator's level (←/→ 94 / 114 dB) and tone (1 kHz / 250 Hz). Enter reads and stores;
while the level is settling it says so and Enter tries again. The reading is of everything the
mic hears, so the calibrator's tone must stand 20 dB over the rest (noise, hum, an offset; not
the calibrator's own harmonics): noise 20 dB under it leaves every later level 0.04 dB low,
10 dB under 0.4 dB. With less it is refused with the figure (*the noise is only 12 dB under the
calibrator's tone on input 2 (20 dB needed)*): seat the calibrator on the mic, quiet the room
or remove the hum. A calibrator set to another frequency than the one chosen is named (*the
tone on input 2 is 250 Hz, not the 1000 Hz chosen*); 3 % off still counts as the one chosen.
The CLI says the same. A calibration made with
another mic or on another input is not used. An acoustic calibration replaces an
electrical one, never the other way round unless you say so.

#### Mic curves

A measurement mic often comes with one file per incidence angle (0° pointing at the source,
90° grazing); the wrong one is a few dB of error at high frequencies.

- `ac2 cal curve import 449350_34804_90Grad.txt --channel 3` imports a file as a curve of
  input 3's mic (`--mic NAME` names the mic directly).
- The label comes from the file (an angle in its header or name: *90-degree-curve*,
  `_90Grad`, `0deg` → *90°*, *0°*; else the file name) or `--label`;
  `ac2 cal curve rename --mic "MM1 34804" 0° "on axis"` renames it.
- A sensitivity the file states (*15.0 mV/Pa = −36.5 dBV*) is shown as the data sheet value
  and used only as the default of an electrical calibration.
- Curves follow the mic name to any input and device.

#### Which curve is in use

Chosen per input, explicitly:

- **CLI:** `ac2 cal use 3 90°` (or `off`); `ac2 stream inputs --mic 3=M30 --curve 3=90°`
  sets several inputs at once; `ac2 stream inputs` alone lists them.
- **App:** **←/→** on the input's row in Settings › Audio I/O or the Calibrations view,
  palette *Set input mic curve…* (*3=90°*) or *Next mic curve* (the selected
  measurement's input).

ac2 never guesses: a mic with exactly one curve uses it on every input naming the mic; with
several and none chosen, none applies and the input says *choose: 0°, 90°*.

**The rule:** an input's curve in use applies to every measurement reading the input —
transfer, spectrum, RTA, SPL meter, Leq and band Leq, and sweeps. It corrects levels (the
magnitude; a sweep's harmonics at their own frequencies, and THD); phase, coherence and IRs
stay as measured. A sweep's analysis works on the raw recordings, so its trace gets the curve
after capture, normalised as the live measurements are
([Mic curve on a stored trace](#mic-curve-on-a-stored-trace)): a sweep and a live transfer of
the same input read the same. A change applies to running measurements at once. Transfer,
spectrum and RTA averages go on, for the curve is taken off after averaging. An SPL meter's
Leq, Lmax, Lmin, Leq windows and band Leq start over and it gets a new log
([A new log](#a-new-log)): a level over two curves is right for neither. Choosing the curve
in use again, renaming it, or a change on another input starts nothing over.
Every corrected readout names its curve — the sidebar input label, the transfer / spectrum /
RTA / SPL captions (*mic curve: MM1 34804 90°*), `ac2 cal list`, `ac2 status` — or says why
there is none (*mic curve off*, *no mic curve stored for MM1 34804*, *mic curve 90° not
stored for MM1 34804*). Captured traces keep which curve their columns carry (label, file,
content hash; the export header says it).

### The Calibrations view

The **Calibration** page of Settings (palette *Calibrations…*; opens on the selected
measurement's input) lists what each input uses, every mic with its curves (file, points,
range, data sheet sensitivity, inputs using it), every sensitivity calibration (device,
input, mic, calibrator level and frequency, reading, age) and every line calibration
(device, input, the voltage read and the full-scale voltage it gives, age).

| Key | Does |
|---|---|
| **↑/↓** | move |
| **←/→** | choose an input's curve |
| **N** | names the mic on an input |
| **I** | imports a curve file for the focused mic (type the path) |
| **R** | renames a curve |
| **C** | calibrates an input with a calibrator ([above](#sensitivity)) |
| **E** | calibrates an input electrically: on a mic ([below](#calibrating-without-a-calibrator-electrical)), on a line input in volts ([Calibrating a line input](#calibrating-a-line-input)); a digital input has no volt to calibrate, and E says so |
| **Delete** (twice) | deletes a curve, a sensitivity calibration or a line calibration |

CLI: `ac2 cal list` (sensitivity calibrations, then `line calibrations` as `in 3 · +13.0 dBu
at full scale · 3 h ago · <device>`, the mic library, the inputs), `ac2 cal curve rm --mic
NAME LABEL`, `ac2 cal rm --channel 3` (a sensitivity calibration), `ac2 cal rm --channel 3
--line` (a line calibration).

A calibration store of another format version is set aside (renamed `calibrations.json.v1`,
`.v2`, …, never deleted) and the daemon starts with an empty store: calibrate and import the
curves again (the old file shows the mic and file names).

### What the calibration labels say

Every calibrated readout names what its dB SPL rests on (the SPL footer, Leq caption,
spectrum / RTA captions, the Calibrations view, `ac2 cal list`, `ac2 status`):

| label | meaning |
|---|---|
| `cal 94 dB · 3 h ago` | acoustic: a 94 dB calibrator on this mic on this input, 3 h ago |
| `verified · 94.0 dB SPL at 1.00 kHz · 3 h ago` | the same, written out (Calibrations view, Settings › Audio I/O) |
| `electrical cal (in-line, data sheet 15.0 mV/Pa) ±1 dB · 2 h ago` | electrical, a voltmeter across the connected, powered mic's pins 2–3; `data sheet` when the sensitivity came from the mic's curve file, nothing when it was typed (the full record in the Calibrations view and `ac2 cal list` says `typed`); ±1 dB the stated uncertainty |
| `electrical cal (injected, 10.0 mV/Pa) ±0.5 dB` | electrical, a generator in place of the mic, phantom off |
| `electrical cal (in-line, data sheet 15.0 mV/Pa, loaded 330 Ω → 2.0 kΩ −1.3 dB) ±1 dB` | electrical with the loading counted: the mic's 330 Ω output impedance into the preamp's 2 kΩ input takes 1.3 dB off its open-circuit sensitivity ([Loading](#loading-the-preamps-input-impedance)); the full record (`ac2 cal list`) says `… · loaded 330 Ω → 2.0 kΩ −1.3 dB · ±1 dB` |
| `uncalibrated` (values in dBFS) | no calibration of this mic on this input of this device |
| `· mic curve` after any of these | a mic curve is in the readout too (its label is in the caption) |

A calibration holds for one mic on one input. One made with another mic on this input, or
with this mic on another input or device, is not used, since the preamp gain or the mic
differs: the input reads dBFS and its dB SPL limits are not judged. When a reading is in
dBFS though the mic was calibrated, look at the Calibrations view: it lists each stored
calibration with its device, input and mic, and each input with the mic named on it. Name
the right mic on the input, or calibrate this mic there (**C**).

Leq limits are judged only on a calibrated input, whichever method.

### Calibrating without a calibrator (electrical)

With a true-RMS multimeter (or an Analog Discovery 2) instead of a calibrator, ac2 reads the
input's level while you measure the voltage at the same input; the mic's data-sheet
sensitivity (mV/Pa) turns that into dB SPL:

    V_FS = V / 10^(L / 20)                 volts at 0 dBFS (V measured, L read in dBFS)
    dB SPL = dBFS + 20·lg(V_FS / (S · 20 µPa))     S = mic sensitivity in V/Pa

Example: 15.0 mV at −40.0 dBFS → 0 dBFS = 1.500 V; at 15.0 mV/Pa that is 100 Pa, so 0 dBFS =
134.0 dB SPL, and 1 Pa (94 dB) reads 94.0.

- It counts as a calibration everywhere and is labelled as such
  (*electrical cal (in-line, data sheet 15.0 mV/Pa) ±1 dB · 2 h ago*).
- The ±1 dB is mostly the data sheet's (capsule tolerance typically ±0.5…1 dB; with an
  individual calibration sheet state `--uncertainty 0.5db`, or in the app Settings ›
  Calibration › **Electrical uncertainty**, **Enter**, ±0.05 … ±6 dB: it goes with this app's
  next ones, a stored calibration keeps its own); the meter adds a little.
- A later acoustic calibration replaces it; it replaces an acoustic one only when you say
  so (`--replace-acoustic`, or Enter twice in the app).
- Give the mic's output impedance and the preamp's input impedance too
  ([Loading](#loading-the-preamps-input-impedance)): without them SPL reads low by the
  loading, often 1 dB or more.

#### Loading: the preamp's input impedance

A data sheet states the sensitivity **open circuit**: the voltage per pascal with nothing
connected. In use the mic drives the preamp, and its output impedance and the preamp's input
impedance divide that voltage:

    S_eff = S · Z_in / (Z_in + Z_out)        loading = 20·lg(Z_in / (Z_in + Z_out)) dB

ac2 uses `S_eff` in place of `S`. This holds for both connections: in-line, the meter reads
the loaded voltage, but it is paired with the open-circuit sensitivity, so SPL reads low by
exactly the loading unless you state it.

Example: a beyerdynamic MM1 (15 mV/Pa, 330 Ω) on an RME Fireface 400 mic input (2 kΩ):
`S_eff` = 15 · 2000 / 2330 = 12.88 mV/Pa, a loading of −1.33 dB. Without it, the MM1 read
1.3 dB below a sound level meter.

- **Mic output impedance:** the mic's data sheet, "nominal impedance" or "output
  impedance" (MM1: 330 Ω).
- **Preamp input impedance:** the interface's manual, "mic input impedance" (Fireface 400:
  2 kΩ). Use the mic input's figure, not the line or instrument input's.
- CLI: `--mic-impedance 330ohm --input-impedance 2kohm` (also `330Ω`, `2kΩ`), always both;
  app: the *Mic output impedance* and *Preamp input impedance* fields (`330 ohm`, `2 k`;
  blank = no correction), the correction shown live under them.
- The calibration's label names it (`…, loaded 330 Ω → 2.0 kΩ −1.3 dB`). The record keeps
  the data sheet's mV/Pa and both impedances; its dB SPL of 0 dBFS counts the loading.

#### In-line (the usual way: the mic stays connected and powered)

1. Put an XLR breakout (in-line adapter with test points) between mic cable and input.
   Phantom stays **on**.
2. Set the preamp gain you will measure with; do not change it afterwards.
3. Play a steady **1 kHz** sine through a speaker at the mic, loud enough that the meter
   reads well above its range floor (a handheld DMM: ≥ 5–10 mV) with the input below
   −3 dBFS (your own tone source, or ac2's generator). Mic and speaker must not move.
4. Meter on **AC volts** (true RMS; AC coupling also blocks the phantom voltage), lowest
   fitting range; check its accuracy at that range and 1 kHz. Measure **between pins 2 and
   3 only**.

   > **Warning:** phantom power puts +48 V on both pins 2 and 3 against pin 1. Never
   > measure to pin 1, never short pins together (that is what the breakout is for).
5. While the tone plays: palette *Calibrations…*, the mic's input, **E**; type the voltage
   (*15.03 mV*), check the sensitivity (prefilled from the mic's curve file when it states
   one; else empty, and the dialog asks you to type it: *15.0 mV/Pa* or *−36.5 dBV/Pa*) and
   the two impedances (*330 ohm*, *2 k*),
   **Enter**. CLI:
   `ac2 cal electrical --channel 2 --volts 15.03mv --mic-impedance 330ohm --input-impedance 2kohm`
   (`--sensitivity 15.0mv/pa` if the curve file has none).

   ac2 refuses while the level is not steady (retry after a few seconds), without signal,
   when the input clipped, above −3 dBFS or below −70 dBFS, and when the noise or hum is less
   than 20 dB under the tone (*the noise is only 12 dB under the tone on input 2 (20 dB
   needed)*): raise the tone or remove the noise. A tone at another frequency than the one
   stated (1 kHz unless you say otherwise) is named.

In-line, the mic loads the preamp as in use; the loading correction still applies, because
the data-sheet sensitivity it is paired with is open circuit.

#### Injected (a generator in place of the mic)

1. > **Switch phantom power OFF on that input first.** 48 V on the XLR can damage the
   > generator; ac2 cannot switch phantom power.
2. Wire the generator between pins 2 (hot) and 3 (cold, also to pin 1 for an unbalanced
   generator), gain as you will measure with.
3. Play 1 kHz near what the mic gives (tens of mV), measure the voltage at pins 2–3, and
   run `ac2 cal electrical --method injected --channel 2 --volts 15.0mv --mic-impedance 330ohm
   --input-impedance 2kohm` (app: ←/→ on *Measured* chooses injected). The full-scale
   voltage is the input's, whatever drives it; the mic will load the input in use, so state
   its loading here too.
4. Disconnect the generator, plug the mic back in and **switch phantom back on**.

#### Tips

Small voltages are hard to read on a handheld meter. **Divider tip:** set the generator to
about 1 V, measure that precisely, and feed the input through a precise divider (0.1 %
resistors, 10 kΩ : 100 Ω ≈ 1 : 101); the input voltage is the measured one times the ratio.
Measure the divider's output loaded by the input when you can.

A tone other than 1 kHz is accepted (`--freq 400hz`, for a meter specified only to 400 Hz):
the sensitivity is still the capsule's at 1 kHz, so this assumes the preamp is flat between
the two (ac2 notes it). The mic curve stays normalised at 1 kHz.

### Calibrating a line input

A line input (Settings › Audio I/O, **L**) reads dBFS until it is calibrated in volts; then
its meter in the Inputs list reads **dBu** (*dBu · full scale +13.0 dBu · 3 h ago*), and so
does every programme-level readout on it. Feed the input a steady tone from the console or
processor, set the gain you will use, and measure the voltage at the input with a true-RMS
meter. On the input's line of the Calibration page **E** opens the **Line calibration**
dialog: it shows the level the input reads now (dBFS, which must be steady and not
clipping), takes the voltage you measured (`1.228 V`, `-2 dBu` is not accepted: volts
only), and **Enter** has the daemon measure the tone's level, as the electrical
calibration does (a missing, clipping or not yet steady tone, or one less than 20 dB over the
noise, is refused, with the reason in the dialog), and store the full-scale voltage, `volts / 10^(dBFS / 20)`. Take the tone
off and keep the gain as it is: changing the input gain afterwards makes the calibration
wrong, calibrate again. A full scale from −40 to +50 dBu is stored; outside +4 … +30 dBu,
where line interfaces usually lie, a warning says so (*line full scale −38.0 dBu stored,
outside the usual +4 … +30 dBu*): check that you typed volts, not millivolts, and the
input's gain or pad. Beyond −40 … +50 dBu it is refused as a slip. The calibration belongs to the device and input, not to what is
plugged into it, and is listed under *Line calibrations*; **Delete** twice removes it, and
the input reads dBFS again.

### SPL meter

The **SPL meter** shows the sound level in the SPL pane or the terminal: time weighting
**Fast**, **Slow** or **Impulse** (IEC 61672-1: F and S exponential averages of the squared
signal with 125 ms and 1 s; I, from IEC 60651, 35 ms with peaks falling at 1.5 s), frequency
weighting **A**, **C** or **Z**, with Leq, LCpeak, Lmax and Lmin. A new meter is
**unweighted (Z), Fast** (`LZF`), its Leq windows too, until you choose a weighting; the one
chosen when it is made is the windows' as well. Every level names its weighting.

#### Three views, G steps them

**G** steps meter → Leq windows → meter + Leq (→ bands, with a band meter) → meter; the
palette has each by name (*Meter view*, *Leq view*, *Meter + Leq view*, *Band Leq view*).

| View | Shows |
|---|---|
| **meter** | the number and the meter's statistics ([below](#the-number)) |
| **Leq windows** | the windows as columns or tiles ([next section](#leq-windows-and-limits)) |
| **meter + Leq** (where a new meter starts) | the meter's number across the top third (with `LAF · dB SPL` and the live bar, no statistics) and the Leq windows below, under one caption: the meter's name and input, the run and the calibration |

**W** twice (or W, then **F**) makes it the stage view. On a short pane the number and its
name share one line; with less than about 120 px under the caption the number gives way to
the windows.

#### The number

The current time-weighted level, as large as the pane allows. Under it: the name and unit
(`LAF · dB SPL`, `dBFS` uncalibrated) and, beside the live bar, how long the number stands
(`held 0.5 s`); that slim bar (30 … 130 dB SPL or −100 … 0 dBFS);
the meter's statistics under *meter since 4:01 · R resets* — `LAeq`, `LCpeak`, `LAFmax`,
`LAFmin` in its weightings; the calibration. In dB SPL a peak is of the peak pressure, 3 dB
over a sine's RMS level; in dBFS a full-scale sine's peak reads 0, as on the input meters. The statistics run since the meter's start or
the last **R**; the Leq windows are separate and never reset by R. Full screen, the grey
calibration line shows only with STALE or STOPPED.

**Readable, not flickering.** The number updates twice a second with F and I, once with S,
as a hand-held meter does; the bar moves every frame. The reading is the time-weighted level
at that instant (never averaged in dB). `spl_hold_ms = 250` in `ui.toml` (or Settings ›
Display › SPL number holds) sets another period (100 … 10000 ms).

#### Changing the weightings

**Shift+F** steps time weighting Fast → Slow → Impulse, **Z** frequency weighting A → C → Z;
the palette has each by name. The change applies at once and is kept with the meter. With
the Leq windows showing, a message names the new reading (*FOH SPL: LCS*); the windows keep
their own weightings. **Nothing restarts:** the meter measures every combination all the
time, so the new one reads settled from the first frame and its Lmax, Lmin, Leq and Lpeak
cover the same interval. The Leq windows and per-second log carry on.

#### SPL from the terminal

```sh
ac2 spl set --weight c --time slow       # --meas or --input when there is more than one meter
ac2 spl watch --input 3 --weight a       # --json: one JSON line per update; --for 10s stops on its own
```

With `--input` the command runs its own meter while it runs; `--meas` shows an existing one.

#### Rig measurements

An SPL meter can belong to the rig instead of the session (its `scope` is `rig`). A rig meter
watches a noise limit whatever happens to the session: loading a session, starting a new one
or the daemon restarting leaves it running, with its limits, its log and its Leq history. It is
kept with the daemon's rig settings (`rig.json`), never in a session file, and its log in its
own directory (`ac2d --rig-logs`, default `rig-logs` in the ac2 data directory). Traces stay
the session's: a trace captured under a rig meter is saved with the session as an import.

With **monitor at start** on, the daemon remembers the device of the last stream opened while
rig meters exist, and opens it again by itself when it starts, capture only (no outputs, so
nothing can be played), so the rig meters meter with no app or terminal connected. Closing
the stream, or opening another device, while rig meters run is allowed; the reply warns
(the CLI prints it, the app shows it as a toast even with warning toasts off, the daemon
logs it) that the rig meters stop metering, or meter the new device's inputs. A change of the
rig meters or the device that the settings file cannot take holds for this run; the row in
Settings › Rig monitor says it could not be stored until the daemon, which keeps trying, has
stored it.

With **resume stream at start** on (Settings › Rig monitor, beside monitor at start; off by
default), a restarted daemon reopens the whole stream that was open when it stopped or lost
power: the same device, inputs, outputs, loopback and inputs from other rigs, so the
restored measurements run with nothing typed. It is kept as it opened: the device the
default was then, at the rate and buffer it ran, so a default that means another device
later is not opened in its place. The generator comes up disarmed and nothing plays until
someone arms it; the max level is the one kept, as at every start. Closing the stream (`ac2
stream close`, or Close in Audio I/O) leaves nothing to resume; turning the setting on opens
nothing and keeps the stream a client has open then; turning it off forgets the stream. The
stream the daemon opened by itself (monitor at start) is never the one kept.
A stream that does not open as stored (the device gone or with fewer channels) never opens
something else with outputs: with monitor at start on, its capture-only open stands in so the
rig meters meter; otherwise the audio stays closed and the stored stream is tried again (1 s
doubling to 30 s) for two minutes after the start, while no device preview is open, until it
opens or someone opens or closes a stream; after that, open the stream by hand (with monitor at
start on, its capture-only open takes over then and keeps waiting for the device, so the rig
meters meter whenever it comes). The stored stream is kept for the next start either way. A rig
settings file that cannot be written (a read-only or full disk) shows as a warning on every open
or close until it is written: the change is in force but a restart would still reopen what the
file holds, which the status rows say, until the daemon manages to write it; a daemon that
starts unable to write the file resumes nothing. The daemon's journal says what was reopened, or
why not; `ac2 status` (AUDIO, *at start*), `ac2 rig status` and the Settings row say what a
restart reopens and, after a start, how the attempts go ("resuming: waiting for hw:UMC1820, up
to 120 s after the start", "not resumed: … open the stream by hand"). An input from another rig
that is not up waits for that rig and does not hold the local inputs back.

From the terminal:

```
ac2 meas new spl --input 1 --name Stage --weight a
ac2 meas scope Stage rig          # the rig's from now on (`session` makes it the session's again)
ac2 rig monitor-at-start on       # a restarted daemon reopens the device for it
ac2 rig resume-stream-at-start on # or: it reopens the whole stream open at the stop
ac2 rig status                    # OSC target, counters, monitor at start, rig meters and cues
ac2 stream close
ac2: warning: rig SPL meter(s) Stage (1) stop metering until a stream opens again; their cues report fault
```

### Leq windows and limits

Every SPL meter also keeps **rolling Leq windows** (by default over 1, 5, 10, 30 and
60 min, in the weighting the meter was made with: LZeq unless one was chosen) and a **per-second log** (LAeq, LCeq, LZeq of every second, the last 48 hours). Both
run whether or not anyone watches, and carry on across stop/start, window changes, stream
reopen and daemon restart (the log is in the autosave and sessions). How it is computed:
[leq.md](design/leq.md).

#### Reading the columns

The windows show as **columns**, made to read from the stage: one full-height column per
window, shortest on the left, each with a bar filling with the window's Leq, the value in
large digits with its unit and weighting beside it (**dB SPL (A)**, **dB SPL (C)**, **dB SPL (Z)**, or
**dBFS (A)** uncalibrated — never left out, since the meter above may read another
weighting), the window's name at the bottom ("LAeq 30 min", shortened when narrow), and the
limit as a line. A column turns **amber** within the warn margin (3 dB default) and **red**
over the limit; each going over and recovering also shows as a message.

Each column (and tile) says, large: its **state** (OK, NEAR, OVER, or "over in 47 s" when a
filling window is on course to go over); the **headroom**, the highest steady level for the
next minute that keeps the window at or under its limit (**"stay ≤ 101.5 dB SPL (A)"**); or, over and
unable to recover within the minute, **"cooling down in 7 min 30 s"** (time back under if the
level stays at the limit). Smaller: the limit; the window's Leq low on the bar; while
filling, how much there is; **"offline for 1 min 20 s"** when part of the window has no audio
(meter stopped, daemon down, lost samples) — missing audio is not silence: it neither lowers
the Leq nor spends or earns budget. Narrow columns shorten or drop lines.

**One scale:** from 30 dB below the lowest limit to 6 dB above the highest; without limits
or uncalibrated, a 40 dB range following the loudest window in 10 dB steps. SPL panes on
screen side by side (another rig's too) share one scale, spanning each one's own, so one
level sits at one height in all of them: `FOH SPL` judged at 100 dB beside `SPL 2` at
110 dB both run 70…116 dB. A pane alone keeps its own; an uncalibrated (dBFS) pane never
shares with calibrated ones. Band bars keep their own scale. Settings › Display › **Shared
scale** › *each pane on its own* turns sharing off (on by default; `shared_scale = false` in
`ui.toml`); the same line groups spectrum panes whose level axis follows the content (see
*The level axis follows the content*).

#### A window still filling: the budget

A window still filling (a new log, a window longer than the meter has run) shows its Leq
**so far** ("so far · 12:30 / 30:00") but is judged on its **budget**: the sound energy the
limit allows over the whole window.

- It goes **red** only once that is spent: the window will end over its limit even if all
  is silent from now.
- Before that, a Leq so far above the limit is **amber, "ON COURSE — over in 12 min"**:
  turning down now still keeps it under.
- Its bar shows the budget spent; its headroom is the level that uses exactly what is left
  by the time it is full ("stay ≤ 98.2 dB SPL (A)"; the CLI says "until full: …").

Example: 70 dB against 60 dB limits on a fresh log is ten times the limit's power: the
1 min window is red after about 6 s, the 60 min one after about 6 min. The regulations
define limits on full windows only; red only when going over is certain is ac2's choice for
the time before.

#### Tiles, history and the stage view

- Settings › Display › **Leq windows** (palette *Leq style*): columns
  or **tiles** (a grid with every figure written out). Like the history strip it is the SPL
  pane's own: the palette changes the focused pane, Settings the SPL pane the keys mean.
- Settings › Display › **Leq history strip** (palette *Leq history*): each
  window over time against its limit (dashed), red where over; live, it shows twice the
  longest window (2 min … 2 h) up to the newest second, its last 4 hours rebuilt by the
  daemon for a restarted or second app. A new log clears it. In the bands view it shows one
  band ([Band Leq](#band-leq-band-limits-at-a-neighbours)). When the past could not be fetched
  the strip says *history could not be read from the log: …* and the app asks again by itself
  (after 5 s, then ever more seldom, at most a minute apart).
- **The strip as a graph**, over the whole log the daemon keeps (48 hours): the **wheel**
  zooms time about the pointer, a **drag** pans it, **I** / **O** zoom and **Ctrl+←** / **Ctrl+→** pan
  the focused pane's strip. Looking back, the caption at its top right says
  **`history · 14:02–15:10 · Home: live`** (local times; seconds under 10 minutes, "loading"
  while the span is fetched) and the axis reads the clock; **Home** returns to live. Older
  spans come from the daemon at the strip's resolution: a point per second when zoomed in,
  else each point the **highest** of its seconds, red if any of them was over. A point stands
  at the middle of its seconds.
- **A click on the strip** puts its **cursor** there, as on every graph: a line in the
  cursor's colour that stays at that time until it is moved or turned off. **Shift+T**
  turns it off and on (on: at the middle of the span shown), palette *Cursor left* / *Cursor
  right* step it, **I** / **O** zoom about it; with the strip shown and the SPL pane focused these keys
  are the strip's. Its values are on the **cursor values plate**: the second (or
  `16:42:00–16:43:00 · highest` span), then a row per window with its Leq, limit and state
  (`LAeq 15 min  101.0 dB SPL · limit 100.0 dB SPL · over`; dBFS, signed, on an uncalibrated
  meter). The plate hangs under the strip's caption; drag it anywhere on the pane, drag
  its grip to scale it, double-click to put it back, as every plate ([Moving the plates and their
  text size](#moving-the-plates-and-their-text-size)).
  **T** hides the cursor and its plate with the grid.
- The strip's axis reads in the meter's unit (`dB SPL`, `dBFS`), as the columns do.
- Settings › Display › **Leq bars**: each column (and band bar) glides to a new reading over
  0.3 s; the number, colours and limit lines change at once. "jump to each new reading"
  turns it off.
- Settings › Display › **Shared scale**: SPL panes on screen share one scale (see *One
  scale* above); "each pane on its own" turns it off.
- **T** (as on a graph): the colours alone, without OK / NEAR / OVER, "stay ≤" or "limit"
  text; per pane, kept with the layout (see *Grid, labels and cursor (T)*).
- **W**, then **W** or **F**: the **stage view**, nothing but the columns (in meter + Leq,
  the number above them). The grey caption shows there only with the history strip on, or
  with STALE.

#### The run caption

With the history strip on, the caption above the windows says
**`running 2:14:05 since 19:02 · LAeq total 97.8 · offline 12 s`**: time since the log's
first second (kept across app and daemon restarts), its local start time, the energy average
over everything measured in each weighting a window uses (with no window, the meter's own), and time not measured.
Narrow panes shorten it (`2:14:05 · LAeq total 97.8`); after 48 hours it says "last 48 h".
Without the history strip it is not shown; `ac2 spl leq watch` always prints it.

#### A new log

Palette *New SPL log…* with the SPL pane showing the meter starts a **new log**, for the
show after a loud soundcheck: windows, states, alarms, clock and total start over; windows
and limits stay. It has no key of its own: it discards show data, and **Shift+R** on the
meters beside it only resets readings. It asks first, naming the run that ends; **Enter**
starts it, **N** or **Esc** keeps the current log. With a key given to it in `keys.toml`
(`[spl] spl_new_log`), that key asks and the same key again starts it; **Enter** then does
nothing there. The ended log can be exported
(`ac2 spl leq export --previous`) until the next new log or daemon restart.

A new log also starts by itself, with the meter's Leq and Lmax, when the meter's input gets
another calibration (a first one, a recalibration that gives another sensitivity, another mic
named on it) or another mic curve (one chosen, switched off, or imported anew with other
values), or the meter is moved to another input: a level over two sensitivities or two curves
is right for neither. Calibrate and choose the curve before the show. Every ended log is kept whole as a file
(`autosave.unnamed-files/`, `rig-logs.unnamed-files/`). With autosave off a show meter's ended
log has no file: it stays as the previous log until another ends or the daemon stops, so export
it. A restart, or the same calibration and curve again, carries the log on. So does opening a
session, if its log was measured with the calibration and curve the input has now; with
others, or when the log is from before logs named their curve, its log ends when the meter
starts and is kept in that folder. The session file still holds it until you save
over it: the save then has the new log only.

#### Setting windows and limits (Shift+L)

**Shift+L** (palette *Leq settings…*) opens Settings › SPL / Leq: window lengths
and weightings (←/→), limits and warn margins typed in dB (empty: no limit), a **preset**
row and the headroom horizon, and under the windows the **LCpeak** and **LAFmax** limits,
each with its own warn margin (3 dB, 0 … 20 dB), and the **position correction**.

| Key | Does |
|---|---|
| ↑/↓ | move between rows |
| Tab | move between cells |
| **Insert** | adds a window |
| **Shift+Insert** | in the band windows: a range line adding one window per band |
| **Delete** | removes one |
| Enter | applies |

**Peak limits** (LCpeak, LAFmax) are over as soon as any second's C-weighted peak (A-weighted
Fast level) exceeds the limit, held 10 s after the last such second so a kick drum near the
limit does not flicker. They show as columns of their own, "highest of the last 10 s".

**States settle before they drop:** a window or peak goes amber or red at once, but comes
back only 0.3 dB under the line or after 10 s under it.

**Position correction:** the difference from your mic to where the limit applies (the
loudest audience spot, measured with pink noise at both places beforehand), e.g. *4* dB, and
for LCpeak when different (DIN 15905-5's K2; LAFmax takes the level correction). Every level then includes it and says so
(*corrected +4.0 dB*, `dB SPL (A) corr.`); limits are judged on it. The per-second log keeps what
the mic measured, with the correction beside each second.

#### Presets

A preset **replaces the windows** with exactly the rule's (windows and limits, and windows
it wants shown without a limit), and sets its peak limits; ←/→ on the preset row previews
each, "none" restores the windows as they were. Editing keeps the preset's windows; the log
carries on and the new windows are rebuilt from it. A preset leaves the position correction
alone. Limits are judged only on a calibrated input; an uncalibrated meter shows dBFS,
marked "not calibrated".

> Informational only, not legal advice: each rule also has a measuring position and duties
> of its own ([leq.md](design/leq.md) lists them).

| preset (`--preset`) | windows and limits |
|---|---|
| DIN 15905-5 (`din15905`) | LAeq 30 min ≤ 99 dB, LCpeak ≤ 135 dB |
| Swiss V-NISSG (`swiss93`, `swiss96`, `swiss100`) | LAeq 60 min ≤ 93 / 96 / 100 dB, LAFmax ≤ 125 dB |
| WHO safe listening, 2022 (`who`) | LAeq 15 min ≤ 100 dB |
| France R1336-1 (`france`) | LAeq 15 min ≤ 102 dB, LCeq 15 min ≤ 118 dB |
| France R1336-1, children up to 6 (`france-children`) | LAeq 15 min ≤ 94 dB, LCeq 15 min ≤ 104 dB |
| Flanders VLAREM II (`flanders-85`, `flanders-95`) | LAeq 15 min ≤ 85 / 95 dB |
| Flanders VLAREM II (`flanders-100`) | LAeq 60 min ≤ 100 dB, LAeq 15 min shown |
| Brussels (`brussels-85`) | LAeq 15 min ≤ 85 dB |
| Brussels (`brussels-95`) | LAeq 15 min ≤ 95 dB, LCeq 15 min ≤ 110 dB |
| Brussels (`brussels-100`) | LAeq 60 min ≤ 100 dB, LCeq 60 min ≤ 115 dB |
| NL covenant, voluntary (`nl-covenant`) | LAeq 15 min ≤ 103 dB |
| NL covenant, ages 16–17 / 14–15 / up to 13 (`nl-covenant-16-17`, `nl-covenant-14-15`, `nl-covenant-13`) | LAeq 15 min ≤ 100 / 96 / 91 dB |
| Finland STM 545/2015 (`finland-545`) | LAeq 4 h ≤ 100 dB, LAFmax ≤ 115 dB, LCpeak ≤ 140 dB |

Wallonia has no preset: its 2018 rule is not in force.

#### Leq from the terminal

Each command takes `--meas` or `--input` when there is more than one meter.

| Command | Does |
|---|---|
| `ac2 spl leq watch` | big numbers; `--json` for one line per second |
| `ac2 spl leq set --preset france --windows a:1min --limit a:1min=102db` | the preset's windows plus an LAeq 1 min of your own. Several `--preset` give the windows of all, a shared window at the lower limit; without `--preset`, `--windows a:1min,5min,c:30s` sets the windows; one typed without a weighting, there or in `--limit 30min=99db`, takes the meter's. A limit whose window goes is named. Also `--warn 3db`, `--horizon 1min`, `--peak-limit lcpeak=135db`, `--position 4db [--position-peak 2db]`. |
| `ac2 spl leq export -o show.csv` | the per-second log as CSV, for the record |
| `ac2 spl leq export --previous -o soundcheck.csv` | the ended log (until the next new log or daemon restart) |
| `ac2 spl leq new --yes --export soundcheck.csv` | a new log, the ended one written first; without `--yes` it only says what would end |

Each row of the CSV is one second: its **index** (`second`, rising through the log, never
reused) and **run** (a new run each time the meter starts again on an open stream), then the
wall time as the clock read it with what that clock rested on, in two columns:
`system_time` (`corrected`; `not corrected`; `counted back`: logged `not corrected` and
counted back on the boot clock once the time became corrected in the same run, so the run's
times never jump back by however far the board clock was off; `not stated`: macOS,
Windows) and `board_clock` (`agrees` when the battery-backed board clock vouched for the
time, else `none`), and on a run's first row
whether the time since the run before is `known` or `unknown`. The levels are measured
seconds: a wall clock stepped back or a power cut changes the times beside them, never their
order. Without a calibration the levels are dBFS and the peak (`lcpeak_1s`) reads as on
screen: 0 for a full-scale sine. (A log whose first line says `v5` has those peaks 3.01 dB
higher.) The header names the zone the meter's host was in; a host that gives its zone only
as a rule (a POSIX `TZ` value) is named by the offset in force when the log started. It also names the mic curve in the levels
(`# mic_curve:` a fingerprint of the correction and the curve's label, or `none`). No Leq window reaches back across
an `unknown`: after it the windows start over, and they stay so through later restarts.
Should the disk stop answering, the log holds the last 10 minutes of rows until the meter
can mark them on disk; older ones are dropped and the log shows a gap there.

The app writes the same CSV on the computer it runs on: palette (Ctrl+K) **Export Leq log…**
(CSV, on this computer) for the focused (or only) SPL meter, with an editable name such
as `~/ac2-exports/FOH-SPL-leq-2026-10-17-0012.csv` (local time; the folder is made, a file that exists is refused, not replaced). The
toast says `43200 seconds of FOH SPL written to …`. **Export previous Leq log…** does the
same for the ended log. Both read the log page by page (`spl.log_get`) without holding up
the app.

### Band Leq: band limits at a neighbour's

An SPL meter can also keep a **band meter**: the Leq of 1/3-octave bands over rolling **band
windows**, each against its own limit, for rules that limit the sound reaching a neighbour
per band. A band window is one band (20 Hz … 10 kHz) with its length, weighting (Z, A or C),
limit, day offset and warn margin; a meter has up to 64 ([band-leq.md](design/band-leq.md)).
Finland's STM 545/2015, for one, limits the hour's unweighted Leq per band 20 … 200 Hz in
rooms for sleeping (night 22–07: 20 Hz 74 dB … 200 Hz 32 dB; day 5 dB higher) and music at
night to LAeq,1h 25 dB — eleven windows, one per band.

Such limits hold **at the receiving place**, while the mic is usually at FOH. A **transfer**
measured once at setup (per band, how much quieter the place is than FOH) moves the limits
to the mic and predicts the place's LAeq. The place is named when measured ("flat 4
bedroom"; "receiving room" until then).

#### Turning it on

**Shift+L**, ↑ from the preset row to the **Band meter** rows:

- ←/→ picks off, **on** or a preset: **Finland STM 545/2015, low frequencies** (eleven LZeq
  60 min windows 20 … 200 Hz with the table's limits, predicted LAeq ≤ 25 dB at night) or
  **… living room** (the same windows without limits; predicted LAeq against 35 dB by day,
  30 dB at night). A preset replaces the windows and predicted window and keeps corrections
  and a measured transfer; any later change reads **on**.
- **Band windows**, one line each: **Band**, the window (**LZeq 60 min**), weighting (all
  ←/→), **Limit (dB)** (empty: none), **Day +dB** (empty: same day and night; a number: the
  typed limit is the night's, 22–07, the day's that much higher), **Warn within (dB)**. Only
  the windows' bands are drawn, judged and alarmed; every band is logged.
- **+** at the **Band windows** (or **Leq windows**) heading adds a window (turning the band
  meter on): the focused window's length, weighting and margin on the next band not yet a
  window of that kind (20 Hz LZeq 60 min on an empty meter). **−** removes a row; **Insert**
  / **Delete** do the same. A 20 Hz LZeq 1 min window at 80 dB: **+**, Tab, ← to 1 min, Tab
  Tab, type 80.
- **+ range…** (**Shift+Insert**): **from ‹20 Hz› to ‹200 Hz› ‹LZeq 60 min› ‹Z›**; **Add**
  (Enter) adds one window per band not yet a window of that kind (× or Delete closes it).
- **Predicted LAeq**: ←/→ **off** / **on**, then its length (**LAeq 60 min**), **Day limit
  (dB)** (07–22) and **Night limit (dB)** (22–07), each empty for none, and **Warn within
  (dB)**: the A-weighted level at the place, which needs a [band
  transfer](#measuring-the-band-transfer). Turned off it keeps what was typed until the
  page closes.
- The §13 **impulse** (+5 / +10 dB) and **narrowband** (+3 / +6 dB) corrections, put in
  force while the character is heard (ac2 does not detect it). Their rows are there while
  the band meter is off too, and set nothing then.

Enter applies. In the terminal:

| Command | What it does |
|---|---|
| `ac2 spl bands set --preset finland-545-lf` | a preset: windows, limits and the predicted window |
| `ac2 spl bands set --windows z:1min@20hz,z:60min@63hz` | the windows, each its length and weighting (Z unless `a:` or `c:`) and its band after `@`; a window kept (same band, length and weighting) keeps its limit; one twice is refused |
| `ac2 spl bands set --windows z:60min@20hz..200hz` | a range is shorthand for one window per band (here eleven) |
| `ac2 spl bands set --limit z:60min@63hz=42db` | a window's limit (`=none` removes it; repeatable; a range sets each band's window) |
| `ac2 spl bands set --day-offset z:60min@20hz..200hz=5db` | the limits are the night's, the day's 5 dB higher (`=none`: the same day and night) |
| `ac2 spl bands set --warn z:60min@63hz=3db` | a window's warn margin (repeatable; `z:60min@20hz..200hz=3db` sets each band's window) |
| `ac2 spl bands set --impulse 5 --tonal none` | the §13 corrections |
| `ac2 spl bands set --predicted 60min --predicted-day 35db --predicted-night 25db` | the predicted LAeq's length and limits (`none` removes a limit, `--predicted none` the prediction); `--predicted-warn 3db` its warn margin |
| `ac2 spl bands set --off` | turns it off |

**Without a transfer** the limits are judged at the mic as typed: right for a meter at the
place itself, or for FOH limits. With one, the place's limits are moved to the mic band by
band. The settings say which ("no band transfer: limits judged at the mic as typed", or the
transfer's summary).

#### What the artist sees

**G** in the SPL pane steps on from meter + Leq to the **bands** (with a band meter; palette
*Band Leq view*).

- The band levels, the prediction included, leave the meter's measuring-position correction
  out: while the meter has one the caption says `position correction not applied`, and its
  own Leq differs from the bands' by it.
- Windows of one length, weighting and day/night scheme share a row of bars, low band to
  high, captioned ("LZeq 60 min · night limits (22–07)"). Each bar is the band's Leq at the
  mic with its limit line: green, amber near, red over; with its headroom ("≤ 81.2") or, over,
  the time until back under.
- A meter whose host has no battery-backed clock and has not yet set its clock from the
  network (a standalone meter just after a power cut) does not know the time of day: windows
  with different day and night limits say **"can't tell day or night: clock not set"** and
  judge nothing until the clock is set; the levels are measured and logged as ever. Each
  band row logs the zone offset its day or night was judged in, so a daylight-saving change
  can be checked afterwards.
- The headline names the worst band window and what to do: **"63 Hz band LZeq 60 min 3.2 dB
  over its limit · cooling down in 6 min 52 s"**, or "… 1.5 dB under its limit · next 1 min:
  stay ≤ 81.2 dB".
- Under it: where the limits come from ("limits moved from flat 4 bedroom through the band
  transfer", or estimated), a correction in force, and **"predicted LAeq 60 min in flat 4
  bedroom 23.6 dB SPL · at most 26.1 dB SPL · limit 25.0 dB SPL · NEAR"** ("at most" counts bound bands
  at their bound).
- With **Leq history strip** on (Settings › Display, palette *Leq history*), **one band
  window over time** is drawn under the bars against its limit (dashed, stepping where day
  and night change), red where over. It shows the **worst band** and says so (`63 Hz band
  LZeq 60 min · worst band`); **click a bar** to keep to that band, click it again for the
  worst. Zoom, pan, cursor and **Home** are the Leq strip's (*The strip as a graph* above);
  while you look back it stays on one band. The daemon computes the past from the band log
  (48 hours) with the limits and the transfer **set now**: after a change of limits the whole
  strip is judged by the new ones. A pane under about 300 px of room has no strip.
- Uncalibrated, bands read dBFS and nothing is judged. Going over or back toasts like a
  window.

`ac2 spl bands watch` (`--json`: one line a second with a `windows` array, each with
`band_hz`, the `rows` as drawn, the worst window and every text) shows the same.

An A or C band window weights each band at its centre frequency: exact for Z, within a few
tenths of a dB for music; a tone at a band edge can read up to 3 dB off in an A window at
20 Hz ([band-leq.md](design/band-leq.md), *Weighting a band*).

> **Not legal advice, not type-approved**: the presets are informational; the band filters
> meet IEC 61260-1 class 1 but the mic, its calibration and the interface are yours; a
> prediction from FOH is not a measurement at the place. Only a measurement there shows
> compliance.

#### Measuring the band transfer

The **band transfer** is, per band, how much quieter the place is than FOH (its
**attenuation**). Measure it at setup, and again after moved speakers, changed system EQ, an
open window or another room. It needs:

- **the same steady test signal at the same level** at FOH and at the place: pink noise from
  the system, well over the place's background in every band. The two need **not** be
  simultaneous, nor the clocks agree: the signal is steady, so a span of each is enough;
- **the background**: the place with the system silent (without it every band is "no
  background", unchecked);
- **spans of SPL meters' band logs**, each from a calibrated meter with its band meter on,
  within the last 48 h (a start and end on that meter's clock), or a file of `<Hz> <dB>`
  lines.

Per band the result is **clean** (≥ 10 dB over the background), **background subtracted**
(3 … 10 dB over), a **bound** (< 3 dB over: the place is at least that much quieter) or **not
measured** (no limit at the mic). The SPL / Leq settings show it per band.

| Situation | Recipe |
|---|---|
| one mic, carried from FOH to the place (most common) | [1. One mic moved](#1-one-mic-moved) |
| a second mic on the same interface, cabled to the place | [2. Two mics on one interface](#2-two-mics-on-one-interface) |
| the place's mic on another rig (e.g. a Pi there) | [3. The place on another rig](#3-the-place-on-another-rig) |
| no cable to the place, a calibrated recorder | [4. A recorder at the place](#4-a-recorder-at-the-place) |
| no access to the place at all | [5. No access: an estimate](#5-no-access-an-estimate) |

##### 1. One mic moved

All three spans are on the **same meter at different times**, at the same test level:

1. Shift+L, ↑ to a band row, **T**: the band transfer step opens on this meter (its band
   meter on and applied first).
2. Play the test signal, mic at FOH. **Space** starts the FOH span, **Space** stops it (or
   **1–9**: the last 1–9 minutes). How many seconds were logged reads back, and its
   per-band averages (unweighted, dB SPL) fill the FOH column of the table.
3. Name the place on the **Limits are for** row (↑, type). Move the mic there, same level:
   **Space**, **Space** for the place's span.
4. Silence the system, mic still there: **Space**, **Space** for the background (or skip:
   every band unchecked).
5. **Enter** computes the transfer and stores it in the meter: the table's last columns are
   each band's attenuation and how it was measured. **Esc** goes back.

Keys in the step: **↑/↓** rows, **Space** start / stop, **1–9** last minutes, **←/→** the
meter of the place's or background span, or on the **Attenuation** row measured /
[estimated](#5-no-access-an-estimate), **Delete** clears a span, **Enter** stores, **Esc**
back; a click picks a row. Spans of one meter must not overlap (one mic cannot be in two places).
In the terminal:

```
ac2 spl bands transfer --foh "FOH SPL@21:00:00..21:02:00" \
    --place-levels "FOH SPL@21:05:00..21:07:00" --background "FOH SPL@21:09:00..21:10:00" \
    --place "flat 4 bedroom"
```

(a meter by name or id and a span of its band log: local times today,
`2026-10-08T21:00:00` local, `…Z` UTC, `-30s` before now, `now`).

##### 2. Two mics on one interface

A second calibrated SPL meter on the second input, mic at the place, band meter on. The FOH
and place spans can be the **same** span on the two meters (in the step, **←/→** on the
place's span picks the second meter):

```
ac2 spl bands transfer --foh "FOH SPL@21:00:00..21:02:00" \
    --place-levels "Flat 4@21:00:00..21:02:00" --background "Flat 4@21:04:00..21:05:00" \
    --place "flat 4 bedroom"
```

##### 3. The place on another rig

The place's meter runs on another daemon (a Pi there), calibrated, band meter on. Its spans
are written as `<Hz> <dB>` files and carried over:

```
# on the rig at the place
ac2 spl bands log --from 21:05:00 --until 21:07:00 --levels-out place.txt
ac2 spl bands log --from 21:09:00 --until 21:10:00 --levels-out background.txt
# at FOH
ac2 spl bands transfer --foh "FOH SPL@21:00:00..21:02:00" \
    --place-levels place.txt --background background.txt --place "flat 4 bedroom"
```

`ac2 spl bands log` alone prints the span's per-band average and how much was logged;
`--step N` adds every N-th second (at most 3600 rows).

##### 4. A recorder at the place

1. Loop pink noise from a source that stays put (the console, a player — not the measuring
   laptop) at the show's test level.
2. At the place, record the **calibrator tone**, then the **pink-noise period**, then the
   **background** with the system silent; note roughly when each starts.
3. At FOH, measure the FOH span with the same noise playing (recipe 1, step 2).
4. Import the WAV and replay it **in real time** (`--fast` compresses the clock, so spans
   cannot be named):

   ```
   ac2 rec import ZOOM0001.WAV --name flat4        # writes flat4.wav + flat4.ac2rec.json
   ac2 stream replay /path/to/flat4.ac2rec.json
   ```

   File second *t* is the replay's start + *t* on the meter's clock.
5. An SPL meter on the replayed input with its band meter on; while the tone plays,
   calibrate from it (Calibration page, or `ac2 cal spl --channel 1 --ref 94db`).
6. Mark the place's and background spans of that meter as the file plays (Space / Space in
   the step), or write them with `ac2 spl bands log --levels-out` and use them as recipe 3.

##### 5. No access: an estimate

If the place cannot be measured at all, type an **estimated** attenuation per band: in the
band transfer step (**T**), **→** on the **Attenuation** row (**estimated, typed**), then
**↑/↓** to a band (**←/→** a column over) and its dB, ≥ 0; **Delete** clears it, **Enter**
stores the estimate. A band left empty has no limit at FOH and is left out of the predicted
LAeq. In the terminal, from a file of `<Hz> <dB>` lines:

```
ac2 spl bands estimate --attenuation guess.txt --place "flat 4 bedroom"
```

It is stored as an estimated transfer, shown everywhere as "estimated … typed, not
measured". Measure it as soon as the place can be reached.

### OSC cues

The rig can tell other gear when an SPL limit's state changes: a red light the performers
see, a stage display, a lighting desk. Each limit of an SPL meter (a Leq window, a peak
limit, a band window, the predicted level) can carry a cue, and so can the meter as a whole;
a cue says what each state does, any of them left out: send an OSC message, hold Art-Net
levels ([Art-Net cues](#art-net-cues)), or both:

| state | when |
|---|---|
| `ok` | under the limit, or no limit set |
| `near` | within the warn margin below the limit |
| `over` | over the limit |
| `fault` | the rig cannot judge: no stream open, the device lost, the meter stopped, or the limit set on an uncalibrated input |

The messages go over UDP to the rig's OSC target, an IP address and port (no host names: a
name lookup could stall the meter). The daemon keeps the target in its rig settings, so it
survives restarts and no client has to stay connected; send a test message to check the
receiver before the show. A message may carry the measured level (dB SPL) as its last float
argument (`--append-level`; the **+ dB SPL** toggle of a cue row on the SPL / Leq page): every
OSC message of that cue gets it except fault's, which has no level to send; DMX levels never
do. On the SPL / Leq page and the Rig monitor page a typed line is edited in place: the
caret starts at its end, **←/→** and **Home/End** move it (or a click), **Backspace** and
**Delete** remove at it; **Tab** moves to the next cell, **↑/↓** to the next row.

The meter's own cue shows the worst of its limits, `over` first, then `fault`, `near`, `ok`:
an overload always lights, even while another limit cannot be judged. That is the cue for a
single red light.

A change is sent at once, and every cue's current message is sent again every second. A
deleted measurement or a removed cue sends its `ok` once, and so does a clean daemon stop,
so a light is never left red by a meter that no longer exists. Editing a cue does not
restart the window: its level and state carry on.

**Tip:** have the receiver treat more than 3 s without a message as a fault (a watchdog). The
repeats make silence meaningful: a crashed daemon, a pulled network cable or a powered-off
rig then shows as a fault instead of a frozen last state.

From the terminal (`ac2 cue --help` has the whole syntax):

```
ac2 osc target 192.168.1.50:9000          # `off`: send nothing
ac2 osc test /light/red i:1               # one message now, to check the receiver
ac2 cue Stage window:a:15min --near "/light/amber i:1" --over "/light/red i:1" \
    --ok "/light/off" --fault "/light/blink i:1" --append-level
ac2 cue Stage meter --over "/stage/display s:OVER"
ac2 cue Stage peak:lcpeak --over "/light/strobe 1"
ac2 cue Stage band:63hz:60min --near "/light/amber 2"
ac2 cue Stage window:a:15min                # show the cue
ac2 cue Stage window:a:15min --near off     # no message in that state
ac2 cue Stage meter --clear               # remove the cue
ac2 rig status
```

The subject is `meter`, `window:<N>` (the Nth Leq window) or `window:<window>`
(`window:a:15min`, `window:c:30s`, Z unless a weighting is given), `peak:lcpeak` or `peak:lafmax`, `band:<hz>:<window>` (the
same: `band:63hz:a:15min`) or `predicted`. A message is the address
and its arguments in one quoted argument: `i:1` an integer, `f:0.5` a float, `s:text` a
string; a bare number is an integer without a decimal point and a float with one, any other
bare word a string. States not given keep their message. Another client editing the meter at
the same moment makes the CLI read it again and retry once. In the app, the SPL / Leq page or the
Rig monitor target whose Apply another client's edit beat comes back with your edits and the
line "changed elsewhere: Apply again overwrites with your edits"; Apply (Enter) again sends
them on the newer settings.

A change of a measurement's settings (smoothing, resolution, weighting, an EQ set) waits
for the app's earlier changes of that measurement and is made on what they left; a colour,
offset or layout change goes at once, the last one sent winning. When another client (or
the rig itself) changes the settings in between, the settings change is not applied: a note says it changed elsewhere and the view shows it as it now is; any of your
changes to it still waiting are dropped too, and the note counts them ("Main L: 2 later edits
not sent — it changed elsewhere, shown as it is now"). Make them again on what you now see.

A request the daemon refuses, or that could not be sent, is said with *not*, then why: *TF 1
not started: …*, *not done: curve ECM8000 deleted: …*. One that was sent and got no answer
(the connection lost, the daemon restarted or too slow) may have been done, and reads *not
confirmed*: *not confirmed: TF 1 started: …*; look at the view for how it is now.

#### Art-Net cues

A cue state can also hold DMX levels in one Art-Net universe that ac2 owns: a lamp, an LED
bar or a relay on a DMX node lights straight from the meter, with no OSC receiver in between.
Each state lists channels and levels (`12=255 13=0 14=40`: channel 1–512 = level 0–255; a
`!` after the level, `12=255!`, makes the channel jump there past the fade). The
universe is the highest level any cue's current state gives a channel (HTP, as lighting
desks merge), and 0 for every channel no current state lists. A cue that goes away stops
holding its levels; a clean daemon stop sends one last frame of every cue's `ok` levels.

ac2 sends all 512 channels whenever the frame changes, twice more within 50 ms (a lost
datagram does not leave a node on the old levels), and the same frame again every 0.9 s
(nodes give up on a source silent for a few seconds). A change fades: every channel moves
from its level to the new one over the rig's fade time (1 s until you set another, 0–60 s;
0 jumps), evenly as the eye sees brightness rather than evenly in DMX steps, so a lamp does
not rush through its dark end. A state change during a fade starts a new fade from where
the lights are. A channel whose level ends in `!` jumps instead, for a strobe, a relay or a
warning lamp that has to switch rather than glide (where two states give a channel the same
highest level, one `!` is enough). Test frames, the cue frame coming back after a test and
the last frame of a clean stop jump. A test frame lays its levels over the cue frame (each
channel at the higher of the two), so the cue lights stay up while you find a fixture. Set the
target to a node's address, with the universe as a number 1–32767 or as net.sub.uni
(`0.0.1`). A broadcast address (`2.255.255.255`, or your LAN's) is allowed, but not
recommended by Art-Net 4, which asks for DMX to be sent to each node; universe 0 is allowed
too, with a warning, as Art-Net 4 deprecates it and some nodes will not take it. The levels of a channel no cue sets are 0, so keep ac2's
universe apart from the desk's and merge the two downstream:

- **QLC+**: add an Art-Net *input* on ac2's universe (Inputs/Outputs, the network interface,
  the universe number), and patch the cue channels to the fixtures there; QLC+ merges it
  with its own output.
- **A node with HTP merge** (most Art-Net nodes take two sources per port): send the desk and
  ac2 to the same port-address; the brighter of the two wins on each channel.

```
ac2 artnet target 192.168.1.40 0.0.1      # one node, universe 1; `off`: send nothing
ac2 artnet target 192.168.1.41:6454 17    # another node, port given
ac2 artnet fade 1.5                       # cue changes fade over 1.5 s; 0: they jump
ac2 artnet test 12=255 13=40              # light these channels for 5 s to find a fixture
ac2 cue Stage meter --over-dmx "12=255 13=0" --ok-dmx "12=0 13=255" --fault-dmx "14=255!"
ac2 cue Stage window:a:15min --near-dmx "12=80"
ac2 cue Stage meter --fault-dmx off       # no levels in that state
ac2 rig status                            # targets, fade, frames sent, the channels above 0
```

The target and the fade are kept in the rig settings like the OSC target; a new target gets
the levels as they are, a fade or a test frame going on. `ac2 artnet test` holds its
frame for 5 s, or until a cue changes state, then the cues' frame comes back.

In the app, Settings › Rig monitor has the same controls under the OSC ones: **Art-Net
target** (`ip[:port]`, IPv4; empty: off) and **Art-Net universe** (`N` or `net.sub.uni`),
applied together by Enter on either row; the three sACN rows ([sACN](#sacn)); **DMX fade
(s)** (seconds, 0–60; 0 or empty: jump), which Enter applies; **Send DMX test** (`1=255` to
start), which Enter sends to every DMX output set; and status lines with each target, the
frames sent, the last error and the channels above 0.

ac2 sends Art-Net from port 6454, the port Art-Net reserves, and answers a console's ArtPoll
there: a console or a node browser lists the rig by its name, as a controller with one
input port (the universe ac2 sends into the network). It answers each asker at most once a
second, and takes nothing else it hears, DMX included. ac2 does not poll for nodes itself: it
sends to the one target you give it.

Port 6454 is ac2's alone while an Art-Net target is set: two programs sharing a UDP port do
not both get what is sent to it, so ac2 does not run beside another Art-Net program on the
same host. When another program holds 6454, ac2 sends from another port instead: frames
still go out, but nodes that check the source port drop them, and a console polling for the
rig will not find it. Setting the target then says so in the reply (a toast in the app, a
warning from `ac2 artnet target`), the status line keeps saying it with the system's reason
(`ac2 rig status`: *Art-Net socket*), and ac2 tries 6454 again every 30 s: quit the other
program or turn its Art-Net off, and ac2 takes the port within 30 s (or set the same target
again to try at once). When no socket can be opened at all, setting the target says so, the
status line says nothing is sent, and ac2 tries again on the same timer. On Windows a port
the system reserves fails the same way as one another program holds, so the warning says
*taken or reserved*.

On macOS the port is ac2's on every address but one case: another program that asks to
share can still open 6454 on one of the Mac's own addresses. It then gets what is sent to
that address alone (an ArtPoll a console sends straight to it, DMX addressed to the Mac),
while ArtPoll sent to the network's broadcast address, which is how consoles poll, still
reaches ac2. Linux and Windows refuse that program the port.

#### sACN

The same universe can go out as sACN (ANSI E1.31, *streaming ACN*) beside Art-Net or instead
of it: the same frame, fades, `!` jumps, merges and test frames, a change three times and
the frame again every 0.9 s. A
receiver hearing several sACN sources on one universe takes the one with the highest
priority (0–200, 100 unless you set another), so a desk at 100 and ac2 at 120 hand the
lights to ac2's cues while ac2 sends. ac2 is one source by its rig: the same after a restart,
named with the rig's name.

- **Unicast**: the receiver's IPv4 address, for a node or a console's sACN input.
- **Multicast**: sent to the universe's group (239.255.0.1 for universe 1), which every
  receiver on the universe listens to. Name the interface by this host's own address on the
  lighting network, and give the host that address statically (not by DHCP): an address
  that changes leaves ac2 sending out of an interface that no longer has it. The group stays
  on that network (TTL 1). ac2 only sends to the group and never joins it, so switches see
  no IGMP from it.

ac2 sends no sACN universe discovery (a source browser does not list it) and no
synchronisation packets, and sends over IPv4 only.

Setting the target off, changing its receiver or universe, and a clean daemon stop end the
stream at once (three packets marked *terminated*), so receivers let go of ac2's levels
instead of holding them for seconds; a new receiver or universe gets the levels as they are,
a fade or a test frame going on. A new priority alone keeps the stream: receivers see the
same source, now at the new priority.

```
ac2 sacn target 192.168.1.40 1                          # one receiver, universe 1
ac2 sacn target multicast 1 --via 192.168.1.4           # universe 1's group, out of 192.168.1.4
ac2 sacn target multicast 7 --via 192.168.1.4 --priority 120
ac2 sacn target off                                     # end the stream
```

`ac2 artnet fade` and `ac2 artnet test` apply to both outputs. In the app: **sACN target**
(an address, or `multicast via` this host's address; empty: off), **sACN universe** (1–63999)
and **sACN priority** (0–200; empty: 100), applied together by Enter on any of the three.
On the SPL / Leq page each cue row has a DMX line under its OSC line, one field per state
(`12=255 13=0`, `14=255!` to jump); a field that does not read keeps Enter from applying and says which.

## Keyboard

Everything in the app is reachable from the keyboard.

- **H** (or **F1**) shows the keys that work now: the focused pane's first, then the global
  ones grouped (stimulus; measurements, traces and slots; zoom, axes and cursor; panes and
  window; dialogs and app). The full table is the [keyboard map](#keyboard-map).
- **Ctrl+K** opens the command palette: every command by name, with its key. With nothing
  typed it lists the focused pane's own commands first, in the order of its right-click
  menu, then the rest. Typing finds
  a command by its title, its `keys.toml` name or the words a terse title leaves out
  (`unwrap` finds *Phase view*, `grid` *Plot chrome*, `polarity` *Invert polarity*); those
  words are matched, never shown. It finds the measurement tree's rows by name too, a line
  each (`Measurement · Spec L`, `Measurement · Spec L (live)`, `Trace · pre-EQ`; another
  rig's say whose, `· pupu`), in folded groups, measurements and branches as well: **Enter**
  (or a click) on one does what a click on that row of the tree does, unfolds its rig and
  measurement and scrolls the list to it. A paired rig
  the app is not connected to, or whose link is down, is not searched, and the palette says
  so in the tree's word (`pupu: not connected, not searched`, `pupu: unreachable, not
  searched`) unless what is typed begins the words of a command and matches no row.
- **Right-click a pane** to focus it and list its commands, grouped by what they act on
  (measurement, delay, view, cursor, …), runs of presets (target curves, finder bands,
  legend corners, smoothing, colour maps) a submenu each, every row with the key that runs
  it in that pane: the menu teaches the keys. Under *View* it also has the commands that
  work everywhere but act on the clicked pane, each only where it can, with what it is set
  to now: *Grid & zoom* (plot chrome, reset zoom, fit level), *Compare* (compare, clear),
  *Selected trace* (its slot, its mic curve; only on a pane drawing the trace) and *Pane &
  window* (maximise, full screen, panes only, transfer stack, turn split, close). *Panes
  only* goes straight to the last step of **F**. The IR view and the 3D spectrograph list
  their own. A right-click on an Inputs row picks it and lists its resets. The last row,
  *All commands…*, opens the palette. A key closes the menu; **Esc** closes it and does
  nothing else (it does not stop the stimulus). The [stage view](#one-pane-only-full-screen-w)
  has no menu: it shows the pictures alone.
- Choices made once and left (key hints, Leq layout and history strip, spectrograph
  history, sweep dB / %, coherence placement) have no key: they are rows of Settings ›
  Display and palette commands.
- Keys are scoped: the focused pane's keys apply first, then the global ones.
- Settings pages have letter keys of their own, listed under each page (Audio I/O: **R**,
  **M**, **I**, **S**, **N**, **D**, **P** the driver's settings; Calibration: **N**, **I**, **R**,
  **C**, **E**).
- The defaults avoid `[ ] + - =` and other keys that need AltGr or a dead key on Nordic and
  other European layouts.

The stimulus cluster is fixed: **Space** arm (armed: disarm; playing: stop), **Enter** fire
(playing: stop), **Esc** stop, **↑/↓** level ±1 dB (Shift: ±3 dB). **Alt+↑/↓** move the display offset of the focused pane's curve instead,
**Ctrl+↑/↓** pan the level axis.

**An open window owns the keyboard.** With the help, the palette, a prompt, a dialog or
Settings open: **↑/↓** move or scroll (**PageUp / PageDown**, **Home / End** in long lists);
**←/→** change a choice; **Enter** confirms; **Esc** closes the topmost window only (the
electrical calibration dialog closes back to the Calibration page); **Backspace** erases
typed text and deletes nothing behind the window (where nothing is typed, as in Settings'
lists or a delete confirmation, it acts as Delete). None of these reaches the stimulus, and
the wheel scrolls the window rather than zooming the plot. The help and the delay candidates
leave the other keys working, except the stimulus's.

> **Shift+Esc** stops the stimulus from anywhere, windows included; it is fixed and cannot
> be rebound.

Change bindings in `keys.toml` in the ac2 config directory (`~/.config/ac2` on Linux,
`~/Library/Application Support/ac2` on macOS, `%APPDATA%\ac2\config` on Windows), using the
names in the last column of the keyboard map:

```toml
[global]
cycle_theme = "Alt+T"

[transfer]
insert_delay = ["X", "Alt+D"]
```

The sections follow the keyboard map: `[global]` (Everywhere), `[transfer]`, `[spectrum]`,
`[ir]` (the impulse response view), `[spl]`, `[distortion]` (Sweep / distortion),
`[programme]`, `[inputs]` (Inputs list row), `[walk]` (Spatial walk) and `[spectrograph_3d]`
(the 3D spectrograph).

A `keys.toml` that cannot be used (a conflict, an unknown key, a pane command on **H**, a
change to **Shift+Esc**) is reported at start and the defaults are used until it is fixed. A
binding of a command this version does not have (one kept from an earlier version) is
skipped and named at start; the rest of the file applies.

#### Key hints

The focused pane shows a slim line under its plot with its most used keys (each pane's line
is listed at the end of the [keyboard map](#keyboard-map)). It shows the keys bound now
(macOS: `⌘ ⌥ ⇧`); on a narrow pane the least used drop first, **H all keys** stays. Hovering
over the line lists the keys with what each does; hovering over a clickable control (the
**dB | %** toggle, **Stop**, a colour dot or row) names its key. Settings ›
Display › Key hints (palette *Key hints*) turns it off (`key_hints = false` in
`ui.toml`). The stage view never shows it.

### Notifications

What a key or reply did, and what went wrong, shows in the bottom-right corner above the key
hints. A box is as wide as its text (up to about 45 % of the window, then wrapped); newer
ones sit lower and push older ones up; a repeated message replaces the one already up.

| colour | what | stays |
|---|---|---|
| panel colour | information: what a key or a reply did | 3 s + 0.3 s per word, at most 15 s |
| warning colour (as the banners) | a key refused or something missing, with what to do instead | 1.5 × that, at most 25 s |
| fault colour (as the banners) | a command, the link or the stimulus failed; an Leq limit went over | 3 × that, 20–60 s |

The pointer resting on them holds them all; a click dismisses one. Esc does not (it belongs
to the open window or the stimulus).

**Warning toasts** (Settings › Display, or palette *Warning toasts*; on by default,
`warning_toasts = false` in `ui.toml`) off keeps warnings and Leq limit alarms out of the
corner while you go over a limit on purpose (testing a limiter); they still go to
*Notifications…* and the SPL displays still turn the limit colour. A command picked in the
palette that cannot act still says why in the corner.

**Notifications…** (**Shift+E**, or the palette, type `notif`) lists the app's last 50, newest first, with
kind, age and repeat count; Esc or Enter closes it. The log lasts as long as the app runs.

### Keyboard map

<!-- keymap:begin (generated by crates/ac2-ui/tests/it/keymap_doc.rs) -->
Keys as on Linux and Windows; on macOS `Ctrl` is `⌘` and `Alt` is `⌥`. Every binding can be changed in `keys.toml` using the names in the last column.

#### Everywhere

| Keys | Command | `keys.toml` |
|---|---|---|
| `H` or `F1` | Key bindings | `help` |
| `Shift+E` | Notifications… | `notifications` |
| `Ctrl+K` | Command palette | `palette` |
| `Ctrl+P` | Settings… | `settings` |
| `Ctrl+Q` | Quit | `quit` |
| `F` or `F11` | Full screen | `fullscreen` |
| `Space` | Arm or stop stimulus | `stimulus_arm` |
| `Enter` | Fire or stop stimulus | `stimulus_fire` |
| `Esc` | Stop stimulus | `stimulus_stop` |
| `Shift+Esc` | Stop stimulus anywhere | `stimulus_stop_anywhere` |
| `↑` | Stimulus level +1 dB | `level_up` |
| `↓` | Stimulus level −1 dB | `level_down` |
| `Shift+↑` | Stimulus level +3 dB | `level_up_coarse` |
| `Shift+↓` | Stimulus level −3 dB | `level_down_coarse` |
| `L` | Set stimulus level | `stimulus_level` |
| `0` | Stimulus signal menu | `stimulus_signal` |
| `Alt+1` | Focus pane 1 | `focus_pane_1` |
| `Alt+2` | Focus pane 2 | `focus_pane_2` |
| `Alt+3` | Focus pane 3 | `focus_pane_3` |
| `Alt+4` | Focus pane 4 | `focus_pane_4` |
| `Alt+5` | Focus pane 5 | `focus_pane_5` |
| `Alt+6` | Focus pane 6 | `focus_pane_6` |
| `Alt+7` | Focus pane 7 | `focus_pane_7` |
| `Alt+8` | Focus pane 8 | `focus_pane_8` |
| `Alt+9` | Focus pane 9 | `focus_pane_9` |
| `N` | Split pane | `split_pane` |
| `Q` | Close pane | `close_pane` |
| `Shift+N` | Turn split | `turn_split` |
| `Alt+→` | Grow pane | `grow_pane` |
| `Alt+←` | Shrink pane | `shrink_pane` |
| `W` | Maximise pane | `maximise_pane` |
| `Ctrl+Z` | Undo pane change | `undo` |
| `Ctrl+Shift+Z` | Redo pane change | `redo` |
| `Tab` | Next list row | `next_in_tree` |
| `Shift+Tab` | Previous list row | `prev_in_tree` |
| `T` | Plot chrome | `plot_chrome` |
| `I` | Zoom in | `zoom_in` |
| `O` | Zoom out | `zoom_out` |
| `Ctrl+←` | Pan left | `pan_left` |
| `Ctrl+→` | Pan right | `pan_right` |
| `Home` | Reset zoom | `reset_view` |
| `Ctrl+I` | Zoom level in | `level_zoom_in` |
| `Ctrl+O` | Zoom level out | `level_zoom_out` |
| `Ctrl+↑` | Pan level up | `level_pan_up` |
| `Ctrl+↓` | Pan level down | `level_pan_down` |
| `Shift+Home` | Fit level | `level_fit` |
| `Ctrl+Home` | Reset axes | `level_reset` |
| `Shift+T` | Comparison cursor | `toggle_cursor` |
| `C` | Compare… | `compare` |
| `Ctrl+1` | Capture pane to slot 1 | `slot_1` |
| `Ctrl+2` | Capture pane to slot 2 | `slot_2` |
| `Ctrl+3` | Capture pane to slot 3 | `slot_3` |
| `Ctrl+4` | Capture pane to slot 4 | `slot_4` |
| `Ctrl+5` | Capture pane to slot 5 | `slot_5` |
| `Ctrl+6` | Capture pane to slot 6 | `slot_6` |
| `Ctrl+7` | Capture pane to slot 7 | `slot_7` |
| `Ctrl+8` | Capture pane to slot 8 | `slot_8` |
| `Ctrl+9` | Capture pane to slot 9 | `slot_9` |
| `1` | Show/hide pane's slot 1 | `show_slot_1` |
| `2` | Show/hide pane's slot 2 | `show_slot_2` |
| `3` | Show/hide pane's slot 3 | `show_slot_3` |
| `4` | Show/hide pane's slot 4 | `show_slot_4` |
| `5` | Show/hide pane's slot 5 | `show_slot_5` |
| `6` | Show/hide pane's slot 6 | `show_slot_6` |
| `7` | Show/hide pane's slot 7 | `show_slot_7` |
| `8` | Show/hide pane's slot 8 | `show_slot_8` |
| `9` | Show/hide pane's slot 9 | `show_slot_9` |
| `V` | Next trace | `next_trace` |
| `Shift+V` | Previous trace | `prev_trace` |
| `Alt+V` | Next trace incl. hidden | `next_any_trace` |
| `Alt+Shift+V` | Previous trace incl. hidden | `prev_any_trace` |
| `A` | Show/hide curve | `toggle_selected` |
| `End` | Select live | `select_live` |
| `Delete` or `Backspace` | Delete selected… | `delete_selected` |
| `F2` | Edit selected… | `edit_selected` |
| `Alt+↑` | Offset +1 dB | `offset_up` |
| `Alt+↓` | Offset −1 dB | `offset_down` |
| `Alt+Shift+↑` | Offset +3 dB | `offset_up_coarse` |
| `Alt+Shift+↓` | Offset −3 dB | `offset_down_coarse` |
| `Alt+Home` | Clear offset | `offset_clear` |
| `Alt+S` | Sessions… | `sessions` |
| `Ctrl+S` | Save session | `session_save` |
| `Shift+O` | Open audio I/O… | `stream_open` |
| `Ctrl+M` | New measurement… | `meas_new` |
| `Shift+M` | New math… | `meas_new_math` |
| `Alt+M` | New alignment… | `meas_new_alignment` |
| `Shift+C` | Next colour | `meas_colour_next` |
| `Shift+A` | Show/hide measurement | `hide_group` |
| `Shift+F2` | Move trace… | `move_trace` |
| `Shift+S` | New sweep… | `sweep_new` |
| `Shift+L` | Leq settings… | `leq_windows` |
| `Shift+W` | Spatial walk… | `walks` |

#### Transfer function

| Keys | Command | `keys.toml` |
|---|---|---|
| `R` | Reset averaging | `reset_average` |
| `S` | Start/stop | `start_stop` |
| `X` | Find first arrival | `insert_delay` |
| `Alt+E` | EQ… | `eq_editor` |
| `Shift+X` | Find strongest peak | `insert_strongest` |
| `D` | Set delay… | `type_delay` |
| `Y` | Delay tracking | `track_delay` |
| `Ctrl+,` | Delay −1 sample | `delay_down` |
| `Ctrl+.` | Delay +1 sample | `delay_up` |
| `Alt+,` | Delay −0.1 sample | `delay_down_fine` |
| `Alt+.` | Delay +0.1 sample | `delay_up_fine` |
| `U` | Invert polarity | `invert` |
| `J` | Set offset… | `offset` |
| `,` | Delay −0.1 ms | `nudge_earlier` |
| `.` | Delay +0.1 ms | `nudge_later` |
| `E` | Set phase reference | `phase_reference` |
| `Z` | Target curve… | `target` |
| `Shift+P` | Phase view | `phase_view` |
| `K` | Smoothing coarser | `smooth_coarser` |
| `Shift+K` | Smoothing finer | `smooth_finer` |
| `Alt+K` | Resolution coarser | `resolution_coarser` |
| `Alt+Shift+K` | Resolution finer | `resolution_finer` |
| `→` | Next peak | `next_peak` |
| `←` | Previous peak | `prev_peak` |
| `Shift+→` | Next notch | `next_notch` |
| `Shift+←` | Previous notch | `prev_notch` |
| `Alt+D` | Cursor mark | `cursor_mark` |
| `Alt+Shift+D` | Clear cursor mark | `clear_mark` |
| `P` | Peaks | `peaks` |
| `M` | Min/max | `min_max` |
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |

#### Spectrum / RTA

| Keys | Command | `keys.toml` |
|---|---|---|
| `R` | Reset averaging | `reset_average` |
| `S` | Start/stop | `start_stop` |
| `J` | Set offset… | `offset` |
| `K` | Smoothing coarser | `smooth_coarser` |
| `Shift+K` | Smoothing finer | `smooth_finer` |
| `→` | Next peak | `next_peak` |
| `←` | Previous peak | `prev_peak` |
| `Shift+→` | Next notch | `next_notch` |
| `Shift+←` | Previous notch | `prev_notch` |
| `Alt+D` | Cursor mark | `cursor_mark` |
| `Alt+Shift+D` | Clear cursor mark | `clear_mark` |
| `B` | Spectrum style | `spectrum_style` |
| `P` | Peaks | `peaks` |
| `M` | Min/max | `min_max` |
| `Shift+B` | Spectrograph span | `spectrograph_span` |
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |

#### Transfer: impulse response view

| Keys | Command | `keys.toml` |
|---|---|---|
| `R` | Reset averaging | `reset_average` |
| `S` | Start/stop | `start_stop` |
| `X` | Find first arrival | `insert_delay` |
| `Shift+X` | Find strongest peak | `insert_strongest` |
| `D` | Set delay… | `type_delay` |
| `Y` | Delay tracking | `track_delay` |
| `Ctrl+,` | Delay −1 sample | `delay_down` |
| `Ctrl+.` | Delay +1 sample | `delay_up` |
| `Alt+,` | Delay −0.1 sample | `delay_down_fine` |
| `Alt+.` | Delay +0.1 sample | `delay_up_fine` |
| `,` | Delay −0.1 ms | `nudge_earlier` |
| `.` | Delay +0.1 ms | `nudge_later` |
| `→` | Next peak | `next_peak` |
| `←` | Previous peak | `prev_peak` |
| `Alt+D` | Cursor mark | `cursor_mark` |
| `Alt+Shift+D` | Clear cursor mark | `clear_mark` |
| `P` | Peaks | `peaks` |
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |

#### SPL

| Keys | Command | `keys.toml` |
|---|---|---|
| `R` | Reset averaging | `reset_average` |
| `S` | Start/stop | `start_stop` |
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |
| `Shift+F` | Time weighting | `spl_time_weighting` |
| `Z` | Frequency weighting | `spl_weighting` |

#### Sweep / distortion

| Keys | Command | `keys.toml` |
|---|---|---|
| `J` | Set offset… | `offset` |
| `K` | Smoothing coarser | `smooth_coarser` |
| `Shift+K` | Smoothing finer | `smooth_finer` |
| `→` | Next peak | `next_peak` |
| `←` | Previous peak | `prev_peak` |
| `Shift+→` | Next notch | `next_notch` |
| `Shift+←` | Previous notch | `prev_notch` |
| `Alt+D` | Cursor mark | `cursor_mark` |
| `Alt+Shift+D` | Clear cursor mark | `clear_mark` |
| `P` | Peaks | `peaks` |
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |
| `Shift+I` | Sweep IR view | `sweep_ir` |
| `E` | Reference harmonics | `reference_harmonics` |

#### Programme

| Keys | Command | `keys.toml` |
|---|---|---|
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |
| `R` | Reset input meters | `levels_reset` |
| `Shift+R` | Reset every input's meters | `levels_reset_all` |

#### Inputs list row

| Keys | Command | `keys.toml` |
|---|---|---|
| `R` | Reset input meters | `levels_reset` |
| `Shift+R` | Reset every input's meters | `levels_reset_all` |

#### Spectrum / RTA: 3D spectrograph

| Keys | Command | `keys.toml` |
|---|---|---|
| `←` | Pan left | `pan_left` |
| `→` | Pan right | `pan_right` |
| `R` | Reset averaging | `reset_average` |
| `S` | Start/stop | `start_stop` |
| `J` | Set offset… | `offset` |
| `P` | Peaks | `peaks` |
| `Shift+B` | Spectrograph span | `spectrograph_span` |
| `PageUp` | Tilt up | `tilt_up` |
| `PageDown` | Tilt down | `tilt_down` |
| `K` | Fewer spikes | `fewer_spikes` |
| `Shift+K` | More spikes | `more_spikes` |
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |

#### Dynamics

| Keys | Command | `keys.toml` |
|---|---|---|
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |
| `Z` | Step level down | `dynamics_level_down` |
| `Shift+Z` | Step level up | `dynamics_level_up` |
| `X` | Shorter burst | `dynamics_shorter` |
| `Shift+X` | Longer burst | `dynamics_longer` |
| `K` | Next metric | `dynamics_metric_next` |
| `Shift+K` | Previous metric | `dynamics_metric_prev` |
| `B` | Next curve A | `dynamics_cycle_a` |
| `Shift+B` | Next curve B | `dynamics_cycle_b` |
| `D` | Gain reduction or THD | `dynamics_thd` |
| `E` | Every level of A | `dynamics_all_levels` |

#### Sweep / distortion: level steps

| Keys | Command | `keys.toml` |
|---|---|---|
| `←` | Cursor left | `cursor_left` |
| `→` | Cursor right | `cursor_right` |
| `G` | Next view | `next_view` |
| `Shift+G` | Previous view | `prev_view` |

#### Command palette only (`Ctrl+K`)

| Command | `keys.toml` |
|---|---|
| Rigs… | `rigs` |
| Connect a rig… | `connect_rig` |
| Input from another rig… | `add_remote_input` |
| Paired rigs | `between_rigs` |
| Panes only, full screen | `panes_only` |
| Key hints | `key_hints` |
| Warning toasts | `warning_toasts` |
| Stimulus outputs menu | `stimulus_outputs` |
| Transfer stack | `transfer_stack` |
| Theme | `cycle_theme` |
| Clear compare | `clear_compare` |
| Move trace to slot… | `trace_slot` |
| Rename trace… | `trace_rename` |
| Export trace… | `trace_export` |
| Export pane as PNG… | `pane_export_png` |
| Import trace… | `import_trace` |
| New session… | `session_new` |
| Open session… | `session_load` |
| Save session as… | `session_save_as` |
| Export session… | `session_export` |
| Reconnect | `reconnect` |
| Close audio I/O | `stream_close` |
| Record | `record` |
| Replay recording… | `replay_recording` |
| New transfer… | `meas_new_transfer` |
| New spectrum… | `meas_new_spectrum` |
| New RTA… | `meas_new_rta` |
| New SPL meter… | `meas_new_spl` |
| Edit measurement… | `meas_edit` |
| Previous colour | `meas_colour_prev` |
| Fold/unfold measurement | `toggle_group` |
| Fold/unfold inputs | `fold_inputs` |
| Input setup… | `input_setup` |
| Calibrations… | `calibrations` |
| Set input mics… | `input_mics` |
| Next mic curve | `mic_curve` |
| Set input mic curve… | `mic_curve_input` |
| Delete calibration… | `cal_delete` |
| Set trace mic curve… | `trace_mic_curve` |
| Fast time weighting | `spl_fast` |
| Slow time weighting | `spl_slow` |
| Impulse time weighting | `spl_impulse` |
| A weighting | `spl_a` |
| C weighting | `spl_c` |
| Z weighting | `spl_z` |
| Finder band auto | `finder_auto` |
| Finder band full | `finder_full` |
| Finder band mid | `finder_mid` |
| Finder band sub | `finder_sub` |
| Finder band custom… | `finder_custom` |
| Finder observation… | `finder_observation` |
| Load target file… | `target_file` |
| Flat target | `target_flat` |
| House tilt target… | `target_tilt` |
| Loudness shift… | `target_loudness` |
| Coherence mask | `coherence_mask` |
| Coherence placement | `coherence_placement` |
| Legend top-left | `legend_top_left` |
| Legend top-right | `legend_top_right` |
| Legend bottom-left | `legend_bottom_left` |
| Legend bottom-right | `legend_bottom_right` |
| Show/hide legend | `legend_hide` |
| Average power | `average` |
| Average complex | `average_complex` |
| Average coherence-weighted | `average_coherence` |
| Smoothing off | `smooth_off` |
| Smoothing 1/48 oct | `smooth_48` |
| Smoothing 1/24 oct | `smooth_24` |
| Smoothing 1/12 oct | `smooth_12` |
| Smoothing 1/6 oct | `smooth_6` |
| Smoothing 1/3 oct | `smooth_3` |
| Lock sine to FFT bins | `sine_lock` |
| Next colour map | `spectrograph_colours` |
| Colour map viridis | `spectrograph_colours_viridis` |
| Colour map magma | `spectrograph_colours_magma` |
| Colour map inferno | `spectrograph_colours_inferno` |
| Colour map cividis | `spectrograph_colours_cividis` |
| Colour map grey | `spectrograph_colours_grey` |
| Colour map ice | `spectrograph_colours_ice` |
| Meter view | `spl_show_meter` |
| Leq view | `spl_show_leq` |
| Meter + Leq view | `spl_show_meter_leq` |
| Band Leq view | `spl_show_bands` |
| Leq style | `spl_leq_style` |
| Leq history | `spl_leq_history` |
| New SPL log… | `spl_new_log` |
| Export Leq log… | `spl_log_export` |
| Export previous Leq log… | `spl_log_export_previous` |
| Distortion unit | `distortion_unit` |
| Capture here and go on | `walk_capture` |
| Next step | `walk_next` |
| Previous step | `walk_prev` |
| Redo point and reset | `walk_redo` |
| Skip point | `walk_skip` |
| Mics trade places | `walk_swap` |
| Simulate room | `sim_run` |
| Fit simulation to walk | `sim_fit` |
| Coverage map | `sim_map` |
| Cancel simulation | `sim_cancel` |

#### Key hint lines (Settings › Display › Key hints)

The least used go first on a narrow pane; `G/Shift+G` steps the pane's views forward and back in every pane.

| Pane | Hint line |
|---|---|
| Transfer function | `G/Shift+G` view · `A` show/hide · `X` find delay · `P` peaks · `M` min/max · `K` smooth all shown · `Alt+K` resolution · `H` all keys |
| Spectrum / RTA | `S` start/stop · `P` peaks · `M` min/max · `G/Shift+G` view · `K` smooth all shown · `Shift+Home` fit level · `W` maximise · `H` all keys |
| Transfer: impulse response view | `G/Shift+G` view · `S` start/stop · `X` find delay · `,/.` delay · `R` reset · `I` zoom time · `P` peaks · `Shift+Home` fit level · `H` all keys |
| SPL | `G/Shift+G` view · `Shift+F` F/S/I · `Z` A/C/Z · `Shift+L` windows · `W` maximise · `H` all keys |
| Sweep / distortion | `Shift+S` new sweep · `G/Shift+G` view · `E` reference · `←/→` peak · `P` peaks · `Alt+D` mark · `W` maximise · `Q` close pane · `H` all keys |
| Programme | `R` reset · `Shift+R` reset all · `G/Shift+G` view · `T` grid · `W` maximise · `Q` close pane · `H` all keys |
| Inputs list row | `R` reset · `Shift+R` reset all · `Tab` measurements · `Shift+Tab` back · `H` all keys |
| Spatial walk | `Shift+W` walks · `Space` stimulus · `W` maximise · `Q` close pane · `H` all keys |
| Spectrum / RTA: 3D spectrograph | `←/→` orbit · `PageUp/PageDown` tilt · `I/O` zoom · `Home` reset camera · `G/Shift+G` view · `S` start/stop · `P` peaks · `K/Shift+K` spikes · `H` all keys |
| Dynamics | `G/Shift+G` view · `K` metric · `Z` level · `X` length · `Shift+B` curve B · `D` GR/THD · `W` maximise · `H` all keys |
| Sweep / distortion: level steps | `G/Shift+G` curves/table · `←/→` level · `V/Shift+V` run · `Space` arm · `W` maximise · `Q` close pane · `H` all keys |

<!-- keymap:end -->

## Command line

Every command takes `--json` for machine-readable output. Commands that talk to the daemon
take `--remote <host[:port]>` for a network daemon, `--timeout` (the reply deadline per
try, default `1.5s`; the session file commands — save, load, new, recover, salvage, list,
import, delete, rename, export — wait as long as the daemon is alive and working instead) and `--key-dir` (the client key pair and pinned daemon keys). Live views (`--watch`) redraw in the terminal. Units are written with
suffixes: `-20dbfs`, `48khz`, `12.5ms`, `600samples`, `4.3m`, `94db`. `ac2 <command> --help`
documents each command.

| command | what it does |
|---|---|
| `ac2 devices`, `ac2 status [-v]`, `ac2 daemon start / stop / status [-v]` | the daemon and its audio devices; `status` reads at a glance ([below](#ac2-status)) |
| `ac2 stream open / edit / close / status / inputs / replay` | the audio I/O (`open --out-device` plays on another device than the capture one; `--out-source` captures outputs as sources; `edit` adds or removes spare inputs, remote inputs, stimulus outputs and output sources in one reopen), each input's mic and active curve; replaying a recording as the audio input |
| `ac2 stream inputs [--kind IN=mic\|line\|digital] [--mic IN=NAME] [--curve IN=LABEL\|off] [--pair L,R[=NAME]] [--no-pairs]` | what each input carries, its mic and curve, the stereo pairs; alone, lists them |
| `ac2 stream panel [--backend B] [--device D]` | opens the device's driver settings on the daemon's host (an ASIO driver's control panel, Audio MIDI Setup for Core Audio) |
| `ac2 session new / save / save-as / load / recover / salvage / export / import / list / rename / delete / status` | the working state and saved sessions ([Sessions](#sessions)) |
| `ac2 meas new / list / set / start / stop / rm`, `ac2 meas layout clear` | transfer (`tf`), `spectrum`, `rta`, `spl` and `sweep` measurements (math traces are listed too); `rm` of one that owns traces needs `--keep-traces` (moved to Imported) or `--delete-traces`; `layout clear` removes a measurement's own panes. An input (`--ref`, `--meas`, `--in`) is this rig's number, 1-based, or a remote input of the open stream as `RIG:IN` (`ketunkolo:11`, also `ketunkolo in 11`), the paired rig's name and its input as given to `stream open --remote-in`; the text output names remote inputs the same way |
| `ac2 math new / set` | math traces: `"A / B"`, `--op div\|mul\|add\|sub --a A --b B`, `--op avg --of A,B,C` |
| `ac2 gen arm / fire / run / stop / list M` | a measurement's generator by name ([Generators by measurement from the command line](#generators-by-measurement-from-the-command-line)): `arm` returns with it armed; `fire` holds the foreground (keys, or `--for` / `--until-stopped`), a killed `ac2` lets the daemon fade it back to armed; `fire --detach` returns at once and the generator plays with no client until `gen stop M` or the `--for` time; `stop` with no names stops everything; `list` (`--json`) shows each generator |
| `ac2 gen pink / white / periodic-pink / sine`, `ac2 gen stop` | the generator in the foreground (Enter fires, Esc stops); `--for 10s` fires at once and stops after that long, `--until-stopped` fires at once and holds until Ctrl-C, SIGTERM, `ac2 gen stop` or a lost lease — for scripts: neither reads keys (end of input does not stop it), exit 0 on time up, a signal or `gen stop`; `stop` from any client; the quit stops its own generator only; `sine` is played on the nearest FFT bin of the running spectra (the bin lock) and the firing line says at what frequency and whether on a bin (`1000.49 Hz · on bin`, `1000 Hz · no spectrum running, played as typed`); `--as-typed` plays the frequency typed |
| `ac2 gen max-level [LEVEL] [--confirm LEVEL]` | the max level: shown with who set it last; a lower level applies at once, a higher one needs the level again as `--confirm` and nothing armed or playing on any client |
| `ac2 meas harmonics <meas> [--wait TIME] [--watch [--for TIME]]` | a running spectrum's reading of the generator's sine, the rows of the app's harmonics plate ([Harmonics of a sine](#harmonics-of-a-sine)): the fundamental, each harmonic re it, THD and THD+N in their band, and the fit. The next settled reading within `--wait` (default 10 s; still settling then is an error: a long average needs a longer wait), or with `--watch` each new frame (`--for` quits after that long); without a reading it says why and exits 0. `--json`: the frame's reading as sent (Hz, dB re the fundamental, the fundamental in the spectrum's unit), THD and THD+N also in percent, and the rows as text |
| `ac2 meas noise <meas> [--wait TIME] [--watch [--for TIME]]` | a running spectrum's level over the audio band, the row of the app's plate while no sine is read ([Level over the band](#level-over-the-band)), under a head naming the spectrum, its input, averaging and window. The next reading once the average has filled within `--wait` (default 10 s; still settling then is an error: a long average needs a longer wait), or with `--watch` each new frame (`--for` quits after that long); while the generator fires a sine it says so and exits 0. `--json`: `band` (`lo_hz`, `hi_hz`), `level` in the spectrum's `scale` (null while settling), and the row as `text` |
| `ac2 delay find / insert / set / nudge / track` | the delay finder and delay of a transfer measurement |
| `ac2 tf run <meas> --name N` | one settled capture of a transfer measurement: its stimulus fired, the first arrival inserted, the average waited for, the trace stored, the stimulus stopped ([`tf run`](#one-settled-capture-from-the-cli-tf-run)) |
| `ac2 sweep run <meas>` | a run of a sweep measurement with its settings, stored under it (`--now`: no Enter) |
| `ac2 ir capture`, `ac2 ir metrics` | a sweep with its settings as flags (runs the sweep measurement with exactly those settings, made when there is none); room parameters of a stored sweep |
| `ac2 rec start / stop / status / list / import` | raw recording of the inputs |
| `ac2 trace capture / list / show / rename / display / slot / move / rm / average / import / export / smooth / mic / delay-diff` | stored traces; `list` says what each is filed under; `move <traces> --to MEAS` (or `--imported`) files them elsewhere; `capture <meas> --name N --settle [TIMEOUT]` waits until a running transfer function's average is full (every stage, nothing still settling, no fault, no arrival waiting for a pick, from live frames of the current configuration; 2 min by default), then captures, or exits non-zero with how far it got (*average 62 % full after 30 s; not captured*, or what holds it: *average full after 30 s (low frequencies still settling)*) and stores nothing — a spectrum, an RTA or a stopped measurement is refused, since no frame states its fill; without `--settle`, a transfer capture not known full adds a line: *captured N (average 62 % full)*, *(average at least 62 % full)* when no frame came after it, *(average 50–75 % full)* between the frame before and the one after, or *(how full is unknown: …)*; `--json` adds `filled` (the least it can have been), `filled_max` (the most) — each `null` when unknown — and `full` |
| `ac2 cal spl / electrical / line / curve import / curve rename / curve rm / use / list / rm` | sensitivity and line calibrations and the mic library; `rm --line` deletes a line calibration |
| `ac2 levels`, `ac2 levels set [--ballistic true-peak\|type1\|type2\|vu\|momentary\|short-term] [--window 0.3s\|1s] [--over-threshold -1dbtp] [--gate -60dbfs] [--loudness-target -23lufs]`, `ac2 levels reset [--input N …]` | one frame of the programme meters of the open stream (per input: kind, ppm in the chosen ballistic, true peak in dBTP, max hold, overs, CLIP; under `momentary` or `short-term` the bars read each source's loudness, so every input's own columns read its *true peak* in dBTP, in the table and in `--json`'s `"ballistic"`; another rig's input reads as that rig sends it, named `ketunkolo in 3`, its ballistic the one that rig's value holds and a line under the table saying whose max and overs they are, or, with no level from that rig, `—` in every field and the reason (`--json`: `"state": "live"` with `"max_overs_of"` (the rig's name, `null` once the stream no longer names it) and that rig's `"face"`, or `"state": "absent"` with `"reason"` and `null` levels, overs and clip); per pair: correlation or which side is quiet, the window; per loudness source — each line or digital pair, `1+2`, and each unpaired line or digital input, `3 mono`; none on a mic — Mom, Short, Int, LRA, max Mom, max Short in LUFS / LU, TP max in dBTP and since when, *— (waiting for programme)* before the gate passes, *(settling)* on an LRA under 60 s; the column the bars read is headed `Mom (bars)` or `Short (bars)`); `--json` writes −∞ as `"-inf"` and *not yet* as `null`; the settings (kept by the rig, shown after; the loudness target, −36 … −5 LUFS, −23 by default, is the level the loudness bars are drawn around); the max holds, over counts and loudness cleared, of the inputs given (a pair restarts when either input is given) or of all |
| `ac2 spl watch / set / cal`, `ac2 spl leq watch / set / export / new` | SPL readout, the meter's weightings, acoustic calibration (as `cal spl`), Leq windows and presets, the per-second log and a new log |
| `ac2 spl bands watch / set / transfer / log / estimate` | the band meter and its transfer ([Band Leq](#band-leq-band-limits-at-a-neighbours)) |
| `ac2 timing --watch` | the loopback timing monitor |
| `ac2 state dump` | the daemon's whole state as JSON |
| `ac2 selftest duplex --backend jack\|coreaudio\|asio\|fake` | an interface checked without a daemon (stop one that holds it); the backend has no default, `--device` / `--out-device`, `--in`, `--outputs`, `--rate`, `--buffer` choose the stream. Runs it for `--duration` (default 30 s) and prints pass or fail with named reasons (xruns, gaps, clock rate, …) and the latency the backend states (each way and the round trip, where it states one); silent unless `--emit <level> --loopback-out N --loopback-in N` plays pink noise (at most −20 dBFS) on a loopback cable to time output→input and drift |
| `ac2 selftest stamps --backend … --minutes N --out <dir>` | capture-only timestamp log for the clock study (no outputs opened; on JACK it runs beside the daemon): every block's index and stamps, the stamp clock paired with the host clocks once a second, and the stream's metadata, written into `<dir>`; `--keep <channel>` also keeps that input as an f32 WAV. Same `--device`, `--in`, `--rate`, `--buffer` as `duplex`; analysis in `tools/experiments/timing/` |
| `ac2 selftest net --listen <addr:port> \| --connect <host:port> --server-key <key> --role send\|receive --minutes N --out <dir>` | network timing between two hosts for the clock study, no audio: block-sized messages of zeros at `--rate`/`--frames`/`--channels` (default 96000/256/1) over the data wire's transport (CURVE, byte credit). The listener prints its key and writes `<dir>/server.key`; listening and sending are independent. The receiver logs every arrival to `<dir>/arrivals.bin` and ends with the one-way spread, interval jitter, missing/reordered blocks and a suggested link offset; the sender records credit stalls and late sends. Analysis in `tools/experiments/timing/` |
| `ac2 selftest frames --meas <name\|id> [--seconds N] [--remote HOST]` | how one measurement's live frames reach this client, read-only (no sound, no state change; only hello, subscribe, unsubscribe): subscribes to its stream (`spec`, `rta`, `tf`, `spl`) as the app does and records every frame for `--seconds` (default 30, Ctrl-C ends early). Reports the arrival interval (mean, p50, p95, p99, max, gaps over twice the median), the age at arrival (this host's wall clock − the frame's `capture_wall_ns`: it includes the two hosts' clock offset, about ±1 ms with NTP) and its drift, seq gaps, the hop (`audio_sample` step at the stream rate) beside the interval, and bytes per frame and Mbit/s. Text: a line every 5 s and a summary; `--json`: one line per frame and a closing summary object |
| `ac2 discover`, `ac2 auth pair / show` | find network daemons, pair with one |
| `ac2 auth add NAME KEY --role viewer\|operator`, `ac2 auth add NAME --refused FINGERPRINT --role …`, `ac2 auth role NAME viewer\|operator`, `ac2 auth remove NAME`, `ac2 auth list` | on the rig's own host or from an operator: the client keys the daemon accepts and each one's role, at once (no restart); a refused client authorized by the fingerprint `auth list` shows; a role changed or a key removed drops that client's connections now and ends a generator lease it holds |
| `ac2 server info`, `ac2 server network [on [--interface NAME \| --addr IP \| --all] [--port N] \| off]` | on the rig's own host: how the daemon serves clients (local endpoints, the network's setting, status and why it waits or failed, server key, authorized and lately refused keys, interfaces); the network switched on or off live, stream and local clients running on, and kept across restarts (`on` alone keeps the last interface and port; first time every interface, port 47820); clients are authorized with `ac2 auth`. Refused from a remote client, while `ac2d --listen` fixes the network, and by a daemon with no network to serve |
| `ac2 auth admit-rig NAME --key KEY --rig-id ID`, `ac2 auth peer-add NAME --rig-id ID --at HOST[:PORT] --key KEY`, `ac2 auth peer-remove NAME`, `ac2 auth peer-shared-clock NAME on\|off`, `ac2 stream open … --remote-in RIG:IN [--link-offset TIME]`, `ac2 stream link-offset TIME\|default` | remote inputs (network mode on both rigs): the rig whose input is taken admits the other rig's server key, which may then read its inputs and nothing else; the taking rig pairs with it and opens a stream with that input beside its own (`--remote-in` names the paired rig and its input, 1-based). `ac2 status` adds a *between rigs* line per remote rig (clock relation, link), the link offset and a line per remote input. and a block per transfer function across rigs (its clock gate, relock, slip, drift and late cues, delay with its basis); `link-offset` reopens the audio I/O with that offset, the remote inputs anchoring again |

### `ac2 status`

The rig and its daemon's build first, then a section each, said only when it has something
to say: *AUDIO* (the audio I/O, its inputs and outputs, its clocks), *RIGS* (every rig this
one takes audio or levels from, once), *MEASUREMENTS* (transfer functions across rigs),
*INPUTS* (each input's mic, curve and calibration) and *AUTOSAVE*. A line that reports a
problem (clocks not locked or can't tell, a link down, late frames, a slip on a transfer
function, a stopped
measurement, stopped audio, a failed autosave, a damaged file) starts with `!`, so
`ac2 status | grep '^!'` lists them; an uncalibrated input is not a problem. A tracked
rig reads *TRACKED +7.3 ppm* under *RIGS* without the `!`, unless its servo is holding the
rate without stamps (*TRACKED +7.3 ppm · no capture stamps for 12 s*); `-v` adds the
Connection page's servo lines. Lines stay
within 100 columns:

```
pupu   ac2d 0.1.0+202486c6

AUDIO     open · jack · 96 kHz · 256 samples
  in      1–8 · ac2 on ac2pi-0ab1c6 in 1
          link offset 15 ms
  out     6
  clock   one clock · drift +1.3 ppm over 2.0 s
          ok · system time corrected

RIGS
! ac2 on ac2pi-0ab1c6   CLOCKS NOT LOCKED +7.8 ppm        measure across: no · not followed
!                       in 1 streaming · 1 late in last hour · 0 slips
  ac2 on ketunkolo      measuring clocks… at most 8 min   measure across: no · no audio from it

MEASUREMENTS
! Reference -> usb-behku   Clocks not locked: averaging stopped   meas from ac2 on ac2pi-0ab1c6
                           delay −145.062 ms
                           incl. the rigs' clock offset (not measured), not the link offset

INPUTS
  1+2                        mic MM1 34804   pair   L 90° · electrical ±1 dB · 43 d ago
                             R 90° · 114.0 dB SPL at 1.00 kHz · 27 d ago
  3                          line                   dBFS
  4                          mic                    uncalibrated
  5+6                        line            pair   dBFS
  7                          mic                    uncalibrated
  8                          mic                    uncalibrated
  ac2 on ac2pi-0ab1c6 in 1   mic                    uncalibrated

AUTOSAVE   saving…
```

The header's build is the version and the commit (`ac2d 0.1.0+202486c6`); `-v` prints the
daemon's whole string. *1 late in last hour* counts a remote input's frames that came
after the link offset in the last hour (marked `!`, as the app colours it); *+1 ppm vs
system clock* is the interface's rate against the system clock over the last minute, and
*corrected ±2.5 ms* the OS's stated bound on that clock. *drift* stands on the clock line only
with a loopback: nothing else measures it.

`-v` adds the identifiers (rig id, client id, incarnation, stream epoch, rev) and the long
words, the rigs' and measurements' facts one a line (the rig under whose row a line sits is
said as *it*), wider than 100 columns where a sentence needs it: why the
clocks are not locked and what to do, each rig's link window and arrival margin, the
levels' reading with its marks and verdict count, the delay's basis naming both rigs, and
each calibration's whole chain (how it was taken, the data sheet, the loading). `--json`
prints the same document with or without `-v`.
