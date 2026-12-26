# Live data and raw audio over QUIC, measured

A sandbox experiment, never product code. The question: what happens in practice if ac2's live
curves and meters and its raw audio go over QUIC in a fixed binary frame, while the control
channel stays on ZeroMQ. Nothing of ac2's own crates, daemon or wire is changed: the package
has its own `[workspace]` and lock file.

## Answer

Medians of 3 runs. Traffic is IP bytes in both directions, acknowledgements included, on a
clean LAN; overhead is everything but the compressed payload.

| Mbit/s, down + up | A today | A2 format alone | B transport alone | C both | C datagrams |
|---|---|---|---|---|---|
| session (curves and meters) | 3.09 | 2.89 (−6 %) | 2.69 (−13 %) | 2.58 (−17 %) | 2.80 (−9 %) |
| 2 audio channels | 4.28 | 3.73 (−13 %) | 3.83 (−11 %) | 3.47 (−19 %) | 3.46 (−19 %) |
| 8 audio channels | 16.7 | 14.3 (−14 %) | 15.1 (−10 %) | 13.6 (−19 %) | 13.5 (−19 %) |
| session + 2 channels | 7.40 | 6.64 (−10 %) | 6.52 (−12 %) | 6.05 (−18 %) | 6.25 (−16 %) |
| CPU of the sender, session + 2, ms/s | 47 | 44 | 32 | 33 | 34 |
| CPU of the receiver | 28 | 26 | 20 | 20 | 21 |

| poor Wi-Fi (2 % loss in bursts) | A today | A2 | B | C | C with BBR |
|---|---|---|---|---|---|
| session: curve age 95 %, ms | 58 (29–62) | 83 (36–202) | 11 (11–21) | 11 | 10 |
| session: curve age 99 %, ms | 671 (240–702) | 709 (302–1453) | 39 (34–58) | 37 | 24 |
| session: longest gap of a curve, ms | 919 (406–3487) | 938 (791–1727) | 560 (226–2858) | 404 (312–980) | 200 |
| 2 channels: blocks lost | 4.1 % | 2.5 % (1.6–30) | 1.5 % | 0.2 % (0–0.6) | 0 |
| 8 channels: blocks lost | 33 % (23–40) | 17 % (13–25) | 16 % (14–35) | 10 % (10–20) | 0 |
| 8 channels: playout delay for 99.9 % | none | none | none | none | 35 ms |

* **On a good network nobody would see a difference.** Age, gaps and STALE are the same on
  LAN and good Wi-Fi (median 0.35 and 2.4 ms, longest gap 180 ms, never stale).
* **On a lossy network QUIC keeps curves far fresher**: one lost packet delays one frame, not
  everything behind it.
* **For audio on a lossy link the congestion controller decides, not the transport.** With
  CUBIC, 8 channels lose blocks over QUIC too; with BBR none. TCP has a BBR as well, which
  this kernel lacks: **part of the gain may be there without QUIC, and was not measured.**
* **After an outage QUIC with CUBIC is no better and can be worse** (below).
* The format alone is worth most for audio: today's block header is a msgpack map with field
  names, 118 bytes more than the fixed one, a tenth of a 256-frame block.

### Where the bytes go

Per message on the LAN; the message includes its header.

| | message | transport, down | transport, up | packets down / up |
|---|---|---|---|---|
| transfer function alone: A | 1450 | 189 | 148 | 2.1 / 1.4 |
| A2 | 1402 | 154 | 148 | 2.1 / 1.4 |
| B | 1580 | 105 | 55 | 1.6 / 0.9 |
| C | 1533 | 103 | 55 | 1.6 / 0.9 |
| C datagrams | 1402 | 141 | 96 | 2.3 / 1.4 |
| session: A | 953 | 151 | 115 | 1.5 / 1.1 |
| A2 | 912 | 114 | 116 | 1.5 / 1.1 |
| B | 962 | 68 | 28 | 1.1 / 0.4 |
| C | 922 | 66 | 28 | 1.1 / 0.4 |
| 2 audio channels: A | 1172 | 164 | 91 | 1.0 / 1.0 |
| C | 1054 | 70 | 32 | 1.0 / 0.5 |

What was predicted, and what came out:

| predicted | measured |
|---|---|
| today's overhead of a transfer delta about 129 bytes | too low: about 78 of header and 189 of transport down, 148 up. The frame takes two packets, and ZeroMQ's credit messages and TCP's acknowledgements were left out |
| about 63 with QUIC | session: 66 of transport and about 40 of header down, 28 up |
| overhead more than halved | yes: session about 226 to 110 bytes a frame down (−51 %), about −60 % with the way up |
| total traffic −4 to −5 % | −10 % down, −17 % both ways |
| more CPU with QUIC | no: about 30 % less, at these rates and packet sizes, without segmentation offload |

A transfer function *alone* on streams gains nothing down (0.36 against 0.36 Mbit/s): its base
is the newest frame acknowledged, acknowledgements may wait 25 ms, so the delta often spans two
frames and is 9 % larger. In a full session other traffic brings them sooner.

### After an outage

Session and 2 channels on good Wi-Fi, nine outage lengths from 1 to 5 s, two runs each: time from
the link's return to the first new curve, ms.

| outage, s | A | C | C datagrams | C with BBR |
|---|---|---|---|---|
| 1 | 499, 586 | 56, 1005 | 46, 75 | 23, 24 |
| 1.25 | 287, 314 | 749, 866 | 796, 813 | 34, 35 |
| 1.5 | 1689, 1695 | 471, 606 | 1667, 1690 | 27, 41 |
| 1.75 | 1417, 1465 | 255, 311 | 1403, 1480 | 25, 26 |
| 2 | 1181, 1224 | 80, 104 | 56, 4485 | 32, 36 |
| 2.5 | 690, 701 | 1524, 1671 | 3898, 3959 | 34, 34 |
| 3 | 197, 207 | 1072, 1122 | 921, 3334 | 38, 38 |
| 4 | 2519, 2538 | 5790, 5824 | 8535, 8831 | 31, 42 |
| 5 | 1520, 1570 | 4839, 4891 | 2742, 7947 | 102, 119 |
| audio, median (range) | 1205 (190–2538) | 964 (207–6008) | 1088 (205–5965) | 380 (51–1570) |

Both transports probe ever more rarely while nothing comes back (from about 30–50 ms for QUIC and
200 ms for TCP, doubling), so the wait depends on where the outage ends and can be as long as the
outage again. Two things make quinn worse: with a full congestion window it does not even
acknowledge the other end's packets while data waits (`poll_transmit` in quinn-proto 0.11.19;
seen in a packet trace: 2.4 s of unanswered probes), and there is no option to cap the interval.
BBR recovers almost at once, most likely because its window is larger and never full: new frames
keep going out and one of them finds the link (not traced). The sender or receiver could also open a new connection after half a second
of silence; not built.

### Slow link

| session, link 8 % too slow | A | A2 | B | C | A, 20 KiB window | C, 20 KiB window |
|---|---|---|---|---|---|---|
| curve age 50 % / 99 %, ms | 255 / 442 | 243 / 452 | 243 / 285 | 244 / 283 | 82 / 113 | 76 / 111 |
| frames shown | 76 % | 84 % | 64 % | 66 % | 73 % | 71 % |
| longest gap of a meter, ms | 308 | 305 | 130 | 130 | 112 | 117 |

The queue is what the 64 KiB window lets build up, on every path. **The smaller window does more
here than the transport.** On the poor Wi-Fi it does not help A (99 % 252 ms, gaps 855 ms).
B and C show *fewer* frames than A, spread more evenly. A transfer function alone on a
300 kbit/s link reads STALE most of the time on every path (A 74 %, B and C 100 %): the window is
then nearly 2 s of data. There QUIC is worse.

2 and 8 audio channels on a link just too slow: A loses 24 % of the blocks, A2 11–12 %, B 18–19 %,
C 9–10 %: what does not fit is lost, and the leaner path fits more.

### Variants

* **BBR** with datagrams is unkind to the control channel beside it: its 99 % round trip rose to
  1.1 s on the slow link (0.25 s with streams, 0.26 s for A) and 180 ms in one good-Wi-Fi group.
  Otherwise control latency follows the network, not the data path.
* **Datagrams** gain little over streams: a slightly better tail on poor Wi-Fi, but the
  acknowledgements they need cost 0.2 Mbit/s up, and they complicate both ends.
* **One stream per audio block** against one ordered stream: no clear difference; with BBR
  neither loses blocks. CUBIC's window, not head-of-line blocking, is the limit.
* **Good Wi-Fi, 2 audio channels**: QUIC with CUBIC needs *more* playout delay than A for
  99.9 % of the blocks, 23 ms against 9 ms; with BBR 7 ms. With 8 channels 7 ms against 9 ms.
* **A larger audio window (256 KiB)** does not save A on poor Wi-Fi (2 channels 2.4 % lost and
  ages over 1.6 s, 8 channels 30 %).
* **No periodic keyframes**: 3–4 % less traffic on both transports.
* **Connecting**: LAN 5 ms A, 7 ms QUIC; good Wi-Fi 22 and 11 ms; poor 73 and 26 ms.
* **Memory**: QUIC holds 2 MB more in the sender and 3–5 MB more in the receiver.

### What went wrong

* One QUIC handshake of the core runs lost its first packets and gave up after 15 s; the harness
  tried only once. It now tries again every 2 s and that run was replaced. libzmq does this by
  itself; with QUIC it is ours to write, as is reconnecting.
* The first datagram version let QUIC queue 1 MiB of datagrams, which were old after an outage
  and overran the receiver's list of bases. It is bounded to 8 KiB now.
* The QUIC sender's CPU on the slow link (36 against 25 ms/s) includes the harness encoding the
  waiting frame again at every wake; `ac2d` remembers that it is blocked, the QUIC side here does
  not.

## What it would take in ac2

| step | touches | rough size | new for the operator |
|---|---|---|---|
| the audio block's fixed header, still on ZeroMQ | `ac2-proto` (audio), `ac2d` remote link, fixtures, `PROTO_VERSION` | 200–300 lines | nothing |
| the fixed live frame, still on ZeroMQ (A2) | `ac2-proto` (frame), `ac2d` `chain.rs` and `peers.rs`, `ac2-client`, Python fixtures, `docs/protocol.md` | 1000–1500 lines | nothing |
| the data plane on QUIC | a new transport crate, `ac2d` network and remote link, `ac2-client`, revoking and roles per connection, reconnecting; quinn, rustls and tokio in the daemon | 3000–5000 lines | a UDP port in the firewall |

The sizes are estimates, not measured. A CURVE key cannot sign, so TLS needs a key of its own; the
control channel, already authenticated, can hand each side the other's certificate, and pairing
stays as it is. Without a UDP path the ZeroMQ one would have to stay as a fallback, or the rig
shows nothing: two data planes to keep right.

**Recommendation**: take the fixed audio header first, and the fixed frame when the wire changes
anyway: most of audio's saving, no new port, no new failure modes. Leave QUIC until a rig
is used over a link that loses packets, and before that try TCP with BBR there: it is a
setting of the sending machine, and may give much of the same.

## The four paths

| path | transport | frame |
|---|---|---|
| **A** | ZeroMQ over TCP with CURVE, as today | today's: topic part + msgpack header ++ deflate |
| **A2** | as A, one part per message | the new fixed binary frame |
| **B** | QUIC (quinn 0.11.12, rustls 0.23.49, TLS 1.3) | today's bytes |
| **C** | QUIC | the new fixed binary frame |

A to A2 is the format alone, A to B the transport alone. "C datagrams" sends a frame that fits
one datagram as a datagram and the rest on streams; its audio is one stream per block. Plain C
and B send every frame on a stream of its own and audio on one ordered stream per channel.
Today's data is not JSON: the header is msgpack, the arrays are deflated 16-bit (or packed)
codes with a stated unit and step. The payload is therefore the same in all four paths.

**A is a reimplementation** of `ac2d`'s ROUTER (credit, slots, rotation, keyframe rule, audio
FIFO), `ac2-client`'s DEALER and the rig link's DEALER, through `ac2-zmq`, with their socket
options: `SNDBUF` 64 KiB, HWM, TCP keepalive, 64 KiB credit window, libzmq's `TCP_NODELAY`.
Checked against the real thing (`run.py cross`: `ac2d` with its fake backend, `ac2-client`):

| LAN | down Mbit/s | packets/s | up Mbit/s | packets/s |
|---|---|---|---|---|
| real `ac2d` and `ac2-client` | 2.77 | 425 | 0.239 | 312 |
| harness path A | 2.80 | 435 | 0.247 | 316 |

## The frame

Little-endian. Lengths are checked before every read, undefined bits and values are refused,
no input panics (`tests/flat.rs`: every kind round-trips bit-exact, cut at every length,
500 bit flips a kind, random bytes, wrong bases, a missing description).

**Live frame** (30 bytes before the payload)

| offset | size | field |
|---|---|---|
| 0 | 1 | type = 2 |
| 1 | 1 | flags: 1 protection, 2 per-frame block, 4 extension; others refused |
| 2 | 2 | topic number |
| 4 | 2 | description id |
| 6 | 4 | sequence, counted from the description's `seq_origin` |
| 10 | 2 | distance to the base frame; 0 = keyframe |
| 12 | 6 | sample index of the newest sample |
| 18 | 8 | capture wall time, ns |
| 26 | 4 | CRC-32 of the codes |
| 30 | 4 | protection bits, with flag 1 |
| | per kind | per-frame block, with flag 2: transfer function: a bit byte, then filled f32, settling 2×f64, median coherence f64, each if present; `spl`: 6×f64; bins: u64, f32; spectrum: noise level and band ages; ir: u8, 2×f64; gonio: f32 per pair; source levels: 4×u64 |
| | 2 + n | extension, with flag 4: length, msgpack |
| | rest | today's compressed payload: key or delta, same codes, same deflate |

The extension holds what is structured and rare (peaks, harmonics, alignment). `leq` and
`band_leq`, once a second, still carry their whole metadata there: giving them a byte layout
too would save perhaps 1 kbit/s.

**Description** (once per topic and per change, reliable, before the first frame that needs it)

| offset | size | field |
|---|---|---|
| 0 | 1 | type = 1 |
| 1 | 1 | 1 if there is a grid |
| 2 | 2 | protocol version |
| 4 | 2 | topic number |
| 6 | 2 | description id |
| 8 | 8 | `seq_origin` |
| 16 | 4 | stream epoch |
| 20 | 8 | daemon incarnation |
| 28 | 8 | configuration revision |
| 36 | 8 | sample index it was applied at |
| 44 | 8 | grid id |
| 52 | 1 + t | topic text |
| 53 + t | 4 | n |
| 57 + t | rest | msgpack: array list (name, unit, element, length) and the metadata that changes only with the configuration |

**Audio block** (30 bytes, then f32 samples): type = 4 (1), flags (1, bits 0x40 and 0x80:
which clock stamps are there), topic number (2), description id (2), frames (2), start sample
(6), capture time ns (8), system capture time ns (8). **Audio description** (23 bytes):
type = 3, topic number, id, channel, version, rate, incarnation, epoch.

### What became implicit, and what that costs

| field today, in every keyframe | now | still guarded by |
|---|---|---|
| topic text | number, tied to the text by the description | an unknown number or id is refused; numbers live as long as the connection |
| protocol version | description, and the TLS handshake (ALPN) | another version does not connect |
| epoch, incarnation, config revision, grid, n, arrays | description id | any change makes a new id; a frame that names an id not held is not drawn |
| base `seq` | distance, at most 65535 | the base held must have exactly that seq, epoch, incarnation, grid and arrays |
| stale detection | unchanged: seq, sample index, wall time in every frame | |
| CRC | unchanged, over the codes | |

The cost: a frame alone no longer explains itself. A capture of the wire from the middle, or a
receiver that lost the description, can read nothing until the next one. Over a reliable
stream that cannot happen without the connection ending; the receiver holds a frame up to
250 ms for a description still under way, then asks. Leaving the CRC to the transport's own
authentication would save 4 bytes a frame (about 10 kbit/s, 0.4 %) and give up the check of
the delta arithmetic itself: not worth it.

## QUIC mapping

* **Base of a delta = newest frame the receiver is known to have**, not the last one sent. On
  streams the transport's own acknowledgement says so (`SendStream::stopped`); with datagrams
  the receiver sends the newest sequence per topic back. A lost or abandoned frame costs that
  frame, never a chain. The price: a delta spans a round trip more, and the receiver keeps the
  frames since the last base.
* A frame not acknowledged after 1.5 round trips + 30 ms is reset (or, a datagram, given up)
  once a newer one of its topic is ready.
* The 64 KiB window and "the newest replaces what waits" are kept, over unacknowledged bytes.
* A datagram that was its topic's last and got lost goes again on a stream.
* Audio waits in the same 64 KiB FIFO, oldest dropped, so a gap is always visible.
* Both ends present a self-signed certificate, compared byte for byte with the one expected:
  the same trust as CURVE's pinned keys.
* Congestion control: quinn's default is CUBIC; its BBR ("experimental") is tried as a variant.
  TCP here is the kernel's CUBIC. TCP BBR is not in this kernel and could not be tried.

## Method

* **Content**: 62 s of a real `ac2d` on its fake backend, as codes (`ac2d-rig record`): three
  transfer functions and an average, four spectra, an RTA, two SPL meters with Leq and band
  Leq, input meters; 317 frames/s. Every path encodes live from the codes, since what a delta
  refers to depends on what was dropped. Audio is noise made from channel and block number,
  f32 at 48 kHz, 256-frame blocks. `both2` is the session and two audio channels on two
  connections, as an app and a rig are.
* **Check**: every decoded frame is compared with the source (stamp, arrays, every code,
  metadata), every audio block bit for bit.
* **Network**: three namespaces, sender – router – receiver; netem on the router's two
  outgoing sides, loss both ways. Values are round trips.

| profile | rate | round trip | loss |
|---|---|---|---|
| lan | 1 Gbit/s | 0.2 ms | 0 |
| good (Wi-Fi) | 50 Mbit/s | 3 ± 1.5 ms | 0.1 % |
| poor (Wi-Fi) | 20 Mbit/s | 10 ± 6 ms | 2 % in bursts of 4 (Gilbert-Elliott) |
| slow | 5–10 % under what C needs for the content | 20 ms | queue of 64 packets |
| outage | as good, nothing passes for 2 s | | |

  netem's `rate` keeps packets in order whatever the jitter: reordering was not tested.
  Segmentation offload is off (`gso_max_segs 1`) so that one lost packet is one packet; real
  hosts would spend less CPU per packet, TCP more so than quinn.
* **Counting**: IP bytes and packets in the router's forward hook, before the emulated loss,
  both directions, acknowledgements included. Not counted: Ethernet framing.
* **Time**: one monotonic clock on one machine; an age is from when the frame was due to when
  it was decoded and checked, so encoding and scheduling are inside.
* **Runs**: 30 s, the first 3 s not measured; 3 repeats, shuffled within a repeat, five at a
  time on 12 cores (over 90 % idle). Tables give the median and, where they differ by more
  than 3 %, the least and the largest.
* CPU is the whole process, the harness's own checking included, the same on every path.

## Limits

* One machine and an emulated network: no real Wi-Fi, switch, driver or NAT, no reordering.
* TCP BBR, segmentation offload, IPv6, several apps on one rig, and a connection that ends and
  must be resumed were not tested.
* Synthetic audio stamps; no resampler or playout behind the audio, only its arrival times.
* Three runs a case: on the poor profile the spread is wide, so read the ranges.
* The QUIC side is an experiment: its frame repair and window are not tuned beyond what is said.

All runs, one line each: `results.csv` (`run.py csv`). In 702 runs 2.9 million frames and
8.4 million audio blocks were compared with their source; none differed.

## Run it

```
cargo build --release --features daemon                  # quic-data and ac2d-rig
export QUIC_DATA_BIN=<target>/release/quic-data
ac2d-rig record session.rec 62                           # fake audio backend, no device
./run.py one --rec session.rec --mode C --content both2 --profile poor --opt "--cc bbr"
./run.py all --rec session.rec --plan core --out res/core        # also: variants, outage
./run.py table res/core
./run.py cross                                           # path A against the real ac2d
quic-data sizes session.rec                              # bytes per frame, no transport
```

Needs unprivileged user namespaces, `ip`, `tc` with netem, `nft`. No root.

**Two machines** (data on port 48630, control on 48631, TCP or UDP by the mode; copy the key
folder and the recording to both; both programs end by themselves):

```
quic-data keygen keys                                    # throwaway; copy, then delete
quic-data send --ip 0.0.0.0    --keys keys --rec session.rec --mode C --content both2 --secs 60 --wait 10
quic-data recv --ip <sender>   --keys keys --rec session.rec --mode C --content both2 --secs 70
```

There is no common clock then: ages are over the least age seen (queueing and loss, not the
path's fixed delay). Gaps, STALE share on that basis, loss, control round trips, CPU and
connect time are as here; bytes on the wire are not counted.
