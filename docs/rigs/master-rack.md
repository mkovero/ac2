# Rig: master rack

A stereo analog master rack measured from ketunkolo through pupu. This page holds what ac2
learned on it and how to measure it so its own behaviour is not mistaken for a fault.
The test itself, step by step in the app and in the CLI, with the results of 2026-12-22:
[`master-rack-test.md`](master-rack-test.md).

- **Chain:** ketunkolo ac2 out 5/6 → `system:playback_5/6` → Orion DA → master rack →
  FF400 in 5/6 on pupu → ketunkolo's ac2d as remote inputs `pupu:5` (L), `pupu:6` (R).
  Session on ketunkolo's daemon. Checked 2026-12-20: out 5 reaches pupu in 5, out 6 pupu in 6.
- **Clock:** both interfaces run on one word clock (Orion); the pair is stated
  *shared clock* on ketunkolo (`ac2 auth peer-shared-clock pupu on`), so runs wait for no
  clock measurement after an audio reopen.
- **Reference:** the played output itself, taken as a source (`--ref out5`, `--ref out6`).
  The stream on ketunkolo is opened with `--out-source 5,6`, without spare inputs, a loopback
  or any JACK link made by hand.
- **Fully analog, nothing stored.** There are no settings to restore: every session starts
  from whatever the knobs are, so numbers from different days compare as reference only.
  Fader, pan, stereo balance and limiter threshold all move the gains seen here.

## The limiter is linked across L/R and releases slowly

The dynamics stage is a Studer 1.915.700 Dual Limiter (VCA, peak detector, hard knee; spec
20:1, attack 1 ms, release 50 ms…5 s programme-dependent). Hardware detail lives outside ac2:
`~/src/sys/audiorack/README.md` (the rack) and `~/src/studer-vca` (the limiter cards). The
card in the rack changed during December (bench card with SMD VCA boards since about 12-11;
the original master card was on the Fireface rig 12-08…12-11): check which card was in on a
date before comparing runs across days.

Measured 2026-12-20 with level steps (1 kHz, 2 s per step), build 2b38d483:

- **Above the knee it limits.** Knee near −5 dBFS input (L) and −4 dBFS (R) at the
  threshold then set; above it the output rises about 0.2 dB for 4 dB more input (≈ 20:1).
  The threshold moves the knee as expected (gain reduction at 0 dBFS 1.3 → 6.1 → 4.9 dB over
  three threshold settings).
- **Two detectors, one linked control voltage.** LINK joins only the gain-control drive, so
  the louder channel's detector sets both gains: a loud end of one channel's run reduces the
  other channel's gain too.
- **Release of several seconds.** The channel run right after the other's 0 dBFS step starts
  3–3.4 dB low and recovers over 6–8 s (−33.9 → −32.2 → −31.4 → −31.1 → −30.9 dB over the
  first four 2 s steps). Run after a rest, the same channel is flat from −60 dBFS.

This produced two false findings before it was understood: "L compresses over the whole
range" and "R dips at low level". Both were the start of a run inside the other channel's
release; the stereo balance was not the cause (R run first, balance on: flat within 0.1 dB
from −60 to −6 dBFS).

**How to measure it:** rest about 10 s between channels, or run each channel's level steps
from loud to quiet; when a low step reads lower than the middle of the run, look at what
played in the 10 s before it.

## Other readings

- **Phase near ±180°** across the band in both channels, with the delay set to the arrival:
  12-20 at 1 kHz L 148.6°, R 153.6°; 100 Hz ≈ 159°. Same shape on 12-11, 12-13 and 12-14.
  ac2 states no polarity verdict; this is what the phase curve shows.
  With the rack's EQ off (12-20) both channels read a straight −179.1…−179.4° from 500 Hz to
  16 kHz (−172.6° at 100 Hz, −158° at 31 Hz), magnitude flat within
  ±0.2 dB from 30 Hz to 16 kHz, gain about 10 dB above the EQ-on reading. The low-frequency
  phase with no level loss fits many low poles (coupling capacitors, two transformers, both
  converters' DC filters), not one high-pass. The EQ is set far from flat when on, so
  the lower level with it on is expected (owner, 12-20). The EQ only adds
  its own phase shift.
- **Converter baseline (12-20):** Orion monitor out L (column 1 top) straight into pupu FF400
  front in 3: +1.3 dB, flat within 0.3 dB 31 Hz–16 kHz, 0.1° at 1 kHz (+4.7° at 31 Hz);
  THD −101…−112 dB, max H2 −98.9 dB (sweep at −10 dBFS); noise floor of that path about
  −104 dBFS, so OUT4's noise reading (≤ −103 dBFS) was this floor, not OUT4.
  R (column 2): +1.2 dB, same shape (+4.9° at 31 Hz), THD −100…−111 dB; L/R within 0.1 dB.
- **Absolute level (12-20, Fluke 177 across tip–ring of column 1, sine at −20 dBFS):** 418.2 mV
  at 200 Hz, 414.2 mV at 1 kHz (0.08 dB apart, the meter holds at 1 kHz). Orion monitor out
  0 dBFS ≈ +14.6 dBu, loaded by the rack input, pupu in 3 and the meter in parallel (the
  monitor level is left fixed; volume is the analog fader after it);
  pupu FF400 front in 3 full scale ≈ +13.3 dBu at its current setting.
  Unplugging the pupu tap raised the reading to 415.5 mV (+0.03 dB): the Orion output is stiff
  (about 30 Ω if the FF400 input is 10 kΩ). The Studer input stays connected; at an assumed
  5–10 kΩ it costs 0.03–0.05 dB, so unloaded 0 dBFS ≈ +14.6…+14.7 dBu (estimate).
- **Level check against Studer nominal (12-20, ch 1 L, EQ off, LINE GAIN at detent, balance
  off; Studer nominal +6 dBu line, 0 dBu unbalanced inserts; pupu in 3 full scale +13.3 dBu,
  checked against the Fluke on column 23: 251.9 mV vs ac2 −9.7 dBu):**
  - Column 23 (after the balance network, pre-fader): +1.6 dB above nominal, flat ±0.15 dB
    31 Hz…16 kHz. With balance on (its 12-20 position) the same point was 7 dB lower: the
    balance network sits before column 23, so check levels with balance off.
  - Column 9 (LIMIT OUT): unity against column 23 below threshold (pink −32 dBFS: +0.1 dB).
    At pink −20 dBFS (−9.7 dBu RMS at column 23) the limiter took 8.3 dB with the threshold at
    the low end of its range; the earlier "1.6 dB lost in the limiter" was light limiting, not
    an offset. Level checks through the limiter: stimulus −32 dBFS or below, or threshold up.
  - Limiter with the threshold turned up (12-20, 1 kHz steps −60…0 dBFS, L then R with 15 s
    rest, read at master L/R on pupu in 5/6): both linear to −24 dBFS, knee at −18.5 dBFS
    in on both (Orion −3.9 dBu, −8.2 dBu at column 23 = the limiter input), then 18 dB more in gives
    0.4 dB more out (steeper than the 20:1 spec). L sits 2 dB under R in the linear range and
    at the ceiling alike, so the L/R difference is after the limiter, not in the thresholds.
    With the threshold pot at its far end the same run gave L about 2.6:1 from −60 dBFS with
    no knee, R near-linear: a pot wiper at the end of its track reads as nonsense, not as a
    threshold.
    Threshold range −15…+3 dBu is at the limiter's own input (column 23, insert level), per
    sys-master-rack; −8.2 dBu was 38 % up. The card has one 50k dual pot with 12k across each
    gang instead of the original pots (~/src/studer-vca), so the printed range and end stops
    are not to be trusted. A second setting (threshold up a little more, 12-20) gave R a knee
    at about −16.4 dBFS (−6.1 dBu at column 23) while L went back to the same 2.6:1 curve with
    no knee. Measured at column 9 together with master L, the L limiter output compresses
    about 3:1 already from −60 dBFS in (−4.3 dB at −60, −36.7 dB at −6 against unity −3.0 dB),
    the same curve at every pot position: L's threshold pinned far below its range while the
    wiper is open. After column 9 L is fine (master L = column 9 − 9.4 dB). The owner found the
    dual threshold pot tracking badly with a multimeter (12-20): replace the pot; until then
    the L limiter is not usable except where it happens to make contact (−8.2 dBu worked).
  - After the pot was replaced (12-22, owner: 10k lin pot with a buffer after it; same 1 kHz
    steps −60…0 dBFS, master L/R on pupu in 5/6): both channels limit and track within 0.1 dB.
    Threshold at min: knee about −16 dBFS in (about −5.7 dBu at column 23), then 12 dB more in
    gives 0.4–0.5 dB more out (about 25–30:1), THD while limiting −75…−87 dB. A setting a bit
    under half: knee about −4.6 dBFS (+5.7 dBu at column 23), 4.4 dB reduction at 0 dBFS on
    both. Half and max: no limiting up to 0 dBFS (+10.3 dBu at column 23, the most this
    stimulus reaches). So the knob covers about −6 dBu…above +10 dBu, all of it in roughly the
    first quarter-to-half of its turn: rough but usable (owner: "should not be limiting range
    now"). The printed −15…+3 dBu range does not apply to this pot. L still sits 2.1 dB under R
    both below and above the knee, with the knees at the same input level: the difference is
    after the detector. At 0 dBFS THD rises to −58…−62 dB on both with or without limiting
    (headroom somewhere in the chain, not the limiter).
- **Where the polarity flips (12-20, patch taps, EQ off).** Pink −20 dBFS from out 5/6, each
  tap into pupu FF400 front in 3 through a Bantam→XLR→TRS adapter (top-row jacks, parallel):

  | tap | phase 1 kHz | phase 31 Hz | gain |
  |---|---|---|---|
  | col 23 AF SEND / FADER OUT L (limiter in) | +0.5° | +13° | −10.3 dB |
  | col 9 LIMIT OUT L | +0.5° | +15° | −11.9 dB |
  | col 5 ch strip out 1 (Σ1) | −179.3° | −163° | −18.6 dB |
  | col 6 ch strip out 2 (Σ2) | −179.3° | −162° | −16.0 dB |
  | master out L (FF400 in 5) | −179.0° | −158° | −21.7 dB |

  Both channels invert between the limiter output and the Σ bus (AF return, spread, balance,
  bus summing); the DA, strip input, EQ, fader, limiter and line amp do not. Bus taps read
  a few dB low because the FF400 loads the 3k3 bus feed. Low-frequency phase builds up stage by
  stage (+13° → +22° at 31 Hz), as many small poles do.
  Cause, by design (sys-master-rack, from the strip schematic): the strip's output stage after
  BALANCE (IC103/IC203, NE5534) is an inverting amp, gain −1.42. In a full Studer console the
  3k3 bus feeds go into an inverting virtual-earth summing amp that undoes it; this rack has no
  summing amp, the bus feeds the line amp's non-inverting input directly. Net one inversion on
  every strip output (Σ and aux), mains and rear in phase with each other. Fix, owner's call:
  feed the bus to the line amp's input b and tie input a to the strip's 0 V (details in
  `~/src/sys/audiorack/README.md`).
- **AUX 4 → OUT4 (rear 1083) is a true L+R sum, inverted like the mains** (12-20, OUT4 XLR
  into pupu in 3, 1083 unplugged): stimulus on L only −179.4° / −23.1 dB, on R only −179.4° /
  −23.0 dB at 1 kHz, same low-frequency shape as the mains (−161° at 31 Hz).
  OUT4 is healthy: flat ±0.3 dB, THD −79…−86 dB at −20 dBFS in, noise ≤ −103 dBFS at pupu.
  Column 14 top (aux 4, L on tip, R on ring) read into a balanced input shows no signal with
  either channel driven, while the Σ bus is stereo (L into master R −78 dB): tip and ring
  carry the same signal. The strip's aux 4 is a true stereo send by its schematic, so the two
  legs are most likely tied together between the strip and column 14 (connector, loom or
  jack), giving (L+R)/2 on both, and OUT4 takes one leg. Not proven: a TS plug on column 14
  top, or tip-to-ring resistance with the strip off (≈0 Ω = tied), settles it.
- **OUT3 (fed by AUX 1, column 11) is faulty** (12-20): at the OUT3 XLR an inverted first-order
  band-pass around 1 kHz (−49.9 dB at 31 Hz, −19.3 dB at 1 kHz, −36 dB at 16 kHz, PRE), same
  shape with the send on PRE or POST. Column 11 top (the strip's aux 1 output) reads flat
  (−24.1 dB ±0.2 dB, 31 Hz–16 kHz, −179.5°), so the fault is between the bay and the OUT3
  XLR: the column 11 normal, its wiring, or the OUT3 line amp. AUX 3 (column 13) feeds no
  output.
- **Noise at pupu's inputs:** −107.6 / −108.4 dBFS (20 Hz – 20 kHz), A-weighted
  −110.0 / −110.7 dBFS: the FF400 input floor, the rack's own noise below it.
- **Converter at full scale:** THD steps from about −75 dB to −56…−59 dB at exactly 0 dBFS
  input (odd orders appear); the DA at digital full scale, not the rack.
- **Delay through the chain:** 7.495 ms (12-20), 7.536 ms (12-14), as ac2 reports it for a
  remote input (without the link offset).
