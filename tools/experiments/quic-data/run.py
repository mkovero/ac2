#!/usr/bin/env python3
"""Runs the experiment's cases in network namespaces, without root.

  run.py one  --rec FILE --mode C --content session --profile poor [--opt "--cc bbr"] [--secs 30]
  run.py all  --rec FILE --plan core|variants|outage --out DIR [--repeats 3] [--parallel 3]
  run.py table DIR
  run.py csv DIR ...

Topology: srv --- rtr --- cli, veth pairs. netem sits on the router's two outgoing sides, so
neither end sees the emulated link's queue as its own. Packets are counted in the router's
forward hook, after segmentation and before the emulated loss.
"""
import argparse, json, os, random, statistics, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor

HERE = os.path.dirname(os.path.abspath(__file__))
BIN = os.environ.get("QUIC_DATA_BIN", os.path.expanduser("~/.cache/ac2-target/exp-quic/release/quic-data"))
PORT = 48630
# netem per direction. `rate` also keeps packets in order whatever the jitter: netem places
# each behind the one before it.
PROFILES = {
    "lan": "limit 5000 delay 0.1ms rate 1gbit",
    "good": "limit 1000 delay 1.5ms 0.75ms loss 0.1% rate 50mbit",
    "poor": "limit 1000 delay 5ms 3ms loss gemodel 0.5% 25% rate 20mbit",
    "slow": "limit 64 delay 10ms rate {slow}kbit",
    "outage": "limit 1000 delay 1.5ms 0.75ms loss 0.1% rate 50mbit",
}
CUT = "limit 1000 delay 1.5ms 0.75ms loss 100% rate 50mbit"
OUTAGE_FROM = 10.0
# The slow link, kbit/s: 5-10 % below what the leanest path needs for the content.
SLOW = {"tf": 300, "session": 2300, "audio2": 3100, "audio8": 12500, "both2": 5500}


def sh(c):
    r = subprocess.run(c, shell=True, capture_output=True, text=True)
    if r.returncode:
        raise SystemExit(f"{c}\n{r.stdout}{r.stderr}")
    return r.stdout


def counters():
    j = json.loads(sh("ip netns exec rtr nft -j list counters"))
    return {c["counter"]["name"]: (c["counter"]["bytes"], c["counter"]["packets"])
            for c in j["nftables"] if "counter" in c}


def until(ns):
    d = ns - time.monotonic_ns()
    if d > 0:
        time.sleep(d / 1e9)


def setup(prof):
    sh("mount -t tmpfs none /run && mkdir -p /run/netns")
    for n in ("srv", "rtr", "cli"):
        sh(f"ip netns add {n} && ip -n {n} link set lo up")
    for n, r, net in (("srv", "rs", 1), ("cli", "rc", 2)):
        sh(f"ip link add e0 netns {n} type veth peer name {r} netns rtr")
        # One segment per packet: netem would lose a whole super-packet as one.
        sh(f"ip -n {n} link set e0 gso_max_segs 1; ip -n rtr link set {r} gso_max_segs 1")
        sh(f"ip -n {n} addr add 10.9.{net}.2/24 dev e0 && ip -n {n} link set e0 up")
        sh(f"ip -n rtr addr add 10.9.{net}.1/24 dev {r} && ip -n rtr link set {r} up")
        sh(f"ip -n {n} route add default via 10.9.{net}.1")
        sh(f"ip netns exec rtr tc qdisc add dev {r} root netem {prof}")
    sh("ip netns exec rtr sysctl -qw net.ipv4.ip_forward=1")
    rules = "table ip t {\n"
    for n in ("data_down", "data_up", "ctrl_down", "ctrl_up"):
        rules += f" counter {n} {{ }}\n"
    rules += " chain f { type filter hook forward priority 0;\n"
    # The last two: the real daemon of the cross-check, whose control port comes first.
    for p, n in ((PORT, "data"), (PORT + 1, "ctrl"), (48621, "data"), (48620, "ctrl")):
        rules += f"  meta l4proto {{ tcp, udp }} th sport {p} counter name {n}_down\n"
        rules += f"  meta l4proto {{ tcp, udp }} th dport {p} counter name {n}_up\n"
    rules += " }\n}\n"
    with tempfile.NamedTemporaryFile("w", suffix=".nft") as f:
        f.write(rules)
        f.flush()
        sh(f"ip netns exec rtr nft -f {f.name}")


def netem(prof):
    for r in ("rs", "rc"):
        sh(f"ip netns exec rtr tc qdisc change dev {r} root netem {prof}")


def cross_inner(a):
    """The real daemon (fake audio) and ac2-client over the same link, for harness path A."""
    prof = PROFILES[a.profile].format(slow=2200)
    setup(prof)
    rig = os.path.join(os.path.dirname(BIN), "ac2d-rig")
    with tempfile.TemporaryDirectory() as d:
        s = subprocess.Popen(["ip", "netns", "exec", "srv", rig, "serve", "10.9.1.2", d, str(a.secs + 8)])
        c = subprocess.Popen(["ip", "netns", "exec", "cli", rig, "follow", "10.9.1.2", d, str(a.secs + 5), f"{d}/o"])
        while not os.path.exists(f"{d}/rig"):
            time.sleep(0.05)
        time.sleep(4)
        c0 = counters()
        time.sleep(a.secs)
        c1 = counters()
        for p in (c, s):
            p.wait(60)
        w = {k: [round((c1[k][0] - c0[k][0]) * 8 / a.secs / 1e6, 3), round((c1[k][1] - c0[k][1]) / a.secs, 1)] for k in c1}
        print(a.profile, "Mbit/s, packets/s:", json.dumps(w))
        print(open(f"{d}/o").read())


def cpu_idle():
    v = [int(x) for x in open("/proc/stat").readline().split()[1:]]
    return v[3] + v[4], sum(v[:8])


def inner(a):
    """One case, inside `unshare -Urnm`."""
    prof = PROFILES[a.profile].format(slow=SLOW.get(a.content, 2200))
    setup(prof)
    with tempfile.TemporaryDirectory() as d:
        sh(f"{BIN} keygen {d}/k")
        t0 = time.monotonic_ns() + int(4e9)
        warm = 3.0
        common = [BIN, None, "--keys", f"{d}/k", "--rec", a.rec, "--mode", a.mode, "--content", a.content,
                  "--port", str(PORT), "--secs", str(a.secs), "--warm", str(warm), "--start-ns", str(t0)]
        common += a.opt.split()
        if a.profile == "outage":
            common += ["--outage", f"{OUTAGE_FROM},{OUTAGE_FROM + a.outage}"]
        ps = []
        for ns, what, ip in (("srv", "send", "10.9.1.2"), ("cli", "recv", "10.9.1.2")):
            c = list(common)
            c[1] = what
            ps.append(subprocess.Popen(["ip", "netns", "exec", ns] + c + ["--ip", ip, "--out", f"{d}/{what}.json"],
                                       stderr=open(f"{d}/{what}.err", "w")))
            time.sleep(0.5)
        until(t0 + int(warm * 1e9))
        c0, i0 = counters(), cpu_idle()
        if a.profile == "outage":
            until(t0 + int(OUTAGE_FROM * 1e9))
            netem(CUT)
            until(t0 + int((OUTAGE_FROM + a.outage) * 1e9))
            netem(prof)
        until(t0 + int(a.secs * 1e9))
        c1, i1 = counters(), cpu_idle()
        err = ""
        for p in ps:
            p.wait(60)
        for p, what in zip(ps, ("send", "recv")):
            e = open(f"{d}/{what}.err").read()
            err += e
            if p.returncode:
                raise SystemExit(f"{a.mode} {a.content} {a.profile}: exit {p.returncode}\n{e}")
        out = {"mode": a.mode, "content": a.content, "profile": a.profile, "opt": a.opt, "secs": a.secs - warm,
               "wire": {k: [c1[k][0] - c0[k][0], c1[k][1] - c0[k][1]] for k in c1},
               "outage": a.outage, "idle": (i1[0] - i0[0]) / max(1, i1[1] - i0[1]), "stderr": err,
               "tc": sh("ip netns exec rtr tc -s qdisc show"),
               "send": json.load(open(f"{d}/send.json")), "recv": json.load(open(f"{d}/recv.json"))}
        s = json.dumps(out)
        if a.out:
            open(a.out, "w").write(s)
        else:
            print(s)


def spawn(a, mode, content, profile, opt, out=None, outage=2.0):
    c = ["unshare", "-Urnm", sys.executable, os.path.abspath(__file__), "inner", "--rec", os.path.abspath(a.rec),
         "--mode", mode, "--content", content, "--profile", profile, "--secs", str(a.secs), f"--opt={opt}", "--outage", str(outage)]
    if out:
        c += ["--out", out]
    return subprocess.run(c, capture_output=True, text=True)


def plan(name):
    """(mode, content, profile, options), and for `outage` its length, s."""
    contents = ["tf", "session", "audio2", "audio8", "both2"]
    if name == "outage":
        # Both transports probe ever more rarely while nothing comes back, so when they find
        # the link again depends on where the outage ends: many lengths, not one.
        for s in (1, 1.25, 1.5, 1.75, 2, 2.5, 3, 4, 5):
            for mode, opt in (("A", ""), ("C", ""), ("C", "--curves datagrams --audio blocks"), ("C", "--cc bbr")):
                yield mode, "both2", "outage", opt, s
        return
    for prof in PROFILES:
        if name == "core":
            for c in contents:
                for mode, opt in (("A", ""), ("A2", ""), ("B", ""), ("C", ""), ("C", "--curves datagrams --audio blocks")):
                    yield mode, c, prof, opt
        else:
            yield "A", "session", prof, "--window 20480"
            yield "C", "session", prof, "--window 20480"
            yield "C", "session", prof, "--cc bbr"
            yield "C", "session", prof, "--curves datagrams --cc bbr"
            yield "A2", "session", prof, "--key-interval 0"
            yield "C", "session", prof, "--key-interval 0"
            yield "C", "session", prof, "--curves datagrams --key-interval 0"
            for c in ("audio2", "audio8"):
                yield "A", c, prof, "--window 262144"
                yield "C", c, prof, "--window 262144"
                yield "C", c, prof, "--window 262144 --audio blocks"
                yield "C", c, prof, "--cc bbr"
                yield "C", c, prof, "--audio blocks --cc bbr"


def every(a):
    os.makedirs(a.out, exist_ok=True)
    jobs = [(r, *p) for r in range(a.repeats) for p in plan(a.plan)]
    # Interleaved: a repeat is finished before the next begins, shuffled inside.
    rng = random.Random(1)
    jobs.sort(key=lambda j: (j[0], rng.random()))
    t = time.time()

    def go(x):
        i, (r, mode, content, prof, opt, *length) = x
        name = "_".join([mode, content, prof, opt.replace("--", "").replace(" ", "-") or "plain", *map(str, length), str(r)])
        out = os.path.join(os.path.abspath(a.out), name + ".json")
        if os.path.exists(out):
            return
        p = spawn(a, mode, content, prof, opt, out, *length)
        if p.returncode:
            print(f"FAILED {name}: {p.stdout}{p.stderr}", flush=True)
        elif i % 25 == 0:
            print(f"{i}/{len(jobs)} {time.time() - t:.0f} s", flush=True)

    with ThreadPoolExecutor(a.parallel) as ex:
        list(ex.map(go, enumerate(jobs)))


def figures(j):
    d, w, s = j["recv"]["data"], j["wire"], j["secs"]
    down, up = w["data_down"], w["data_up"]
    c = j["send"]["counters"]
    f = lambda x, k: (x or {}).get(k)
    return {
        "Mbit/s down": down[0] * 8 / s / 1e6, "Mbit/s up": up[0] * 8 / s / 1e6,
        "pkt/s down": down[1] / s, "pkt/s up": up[1] / s,
        "msg Mbit/s": (c["frame_bytes"] + c["desc_bytes"] + c["audio_bytes"]) * 8 / (s + 3) / 1e6,
        "curve p50": f(d["curves"], "p50"), "curve p95": f(d["curves"], "p95"), "curve p99": f(d["curves"], "p99"),
        "curve max": f(d["curves"], "max"),
        "meter p50": f(d["meters"], "p50"), "meter p95": f(d["meters"], "p95"), "meter p99": f(d["meters"], "p99"),
        "meter max": f(d["meters"], "max"),
        "gap curves": d["gap_curves_ms"], "gap meters": d["gap_meters_ms"],
        "stale %": d["stale_mean"] * 100, "stale max %": d["stale_max"] * 100,
        "shown %": 100 * d["frames_shown"] / d["frames_due"] if d["frames_due"] else None,
        "replaced": c["replaced"], "resets": c["resets"], "broken": d["broken"],
        "audio p50": f(d["audio"], "p50"), "audio p99": f(d["audio"], "p99"), "audio max": f(d["audio"], "max"),
        "audio lost %": 100 * d["audio_lost"] / d["audio_blocks"] if d["audio_blocks"] else None,
        "playout 99.9": d["playout_999_ms"],
        "cpu send": j["send"]["process"]["cpu_ms_per_s"], "cpu recv": j["recv"]["process"]["cpu_ms_per_s"],
        "mem send": j["send"]["process"]["rss_grown_kb"] / 1024, "mem recv": j["recv"]["process"]["rss_grown_kb"] / 1024,
        "ctrl p50": f(j["recv"]["ctrl_rtt_ms"], "p50"), "ctrl p99": f(j["recv"]["ctrl_rtt_ms"], "p99"),
        "connect": j["recv"]["connect_ms"],
        "back p50": f(d["back_ms"], "p50"), "back max": f(d["back_ms"], "max"),
        "audio back": f(d["audio_back_ms"], "max"),
        "wrong": d["wrong"] + d["malformed"], "idle %": j["idle"] * 100 if 0 <= j["idle"] <= 1 else None,  # a tickless kernel's counters may step back
        "late max": c["lateness_max_us"] / 1000,
    }


def table(a):
    g = {}
    for n in sorted(os.listdir(a.dir)):
        if n.endswith(".json"):
            j = json.load(open(os.path.join(a.dir, n)))
            g.setdefault((j["content"], j["profile"], j["mode"], j["opt"]), []).append(figures(j))
    cols = a.cols.split(",") if a.cols else None
    last = None
    for (content, prof, mode, opt), v in sorted(g.items(), key=lambda x: (x[0][0], list(PROFILES).index(x[0][1]), x[0][2:])):
        if (a.content and content != a.content) or (a.profile and prof != a.profile):
            continue
        keys = cols or [k for k in v[0] if any(x[k] is not None for x in v)]
        if last != (content, prof):
            print(f"\n**{content}, {prof}**\n\n| path | n | " + " | ".join(keys) + " |\n|" + "---|" * (len(keys) + 2))
            last = (content, prof)
        row = []
        for k in keys:
            x = [y[k] for y in v if y[k] is not None]
            if not x:
                row.append("–")
                continue
            m, lo, hi = statistics.median(x), min(x), max(x)
            p = lambda z: f"{z:.0f}" if abs(z) >= 100 else f"{z:.1f}" if abs(z) >= 10 else f"{z:.2f}"
            row.append(p(m) if hi - lo <= 0.03 * abs(m) + 0.005 else f"{p(m)} ({p(lo)}–{p(hi)})")
        print(f"| {mode} {opt.replace('--', '')} | {len(v)} | " + " | ".join(row) + " |")


def csv(a):
    """Every run's figures, one line each."""
    head = None
    for d in a.dirs:
        for n in sorted(os.listdir(d)):
            j = json.load(open(os.path.join(d, n)))
            f = figures(j)
            if head is None:
                head = list(f)
                print(",".join(["content", "profile", "outage s", "mode", "options"] + head))
            cut = str(j.get("outage", 2.0)) if j["profile"] == "outage" else ""
            row = [j["content"], j["profile"], cut, j["mode"], j["opt"].replace("--", "")]
            print(",".join(row + ["" if f[k] is None else f"{f[k]:.4g}" for k in head]))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    s = p.add_subparsers(dest="cmd", required=True)
    for n in ("one", "inner"):
        q = s.add_parser(n)
        q.add_argument("--mode", default="A")
        q.add_argument("--content", default="session")
        q.add_argument("--profile", default="lan", choices=PROFILES)
        q.add_argument("--opt", default="")
        q.add_argument("--outage", type=float, default=2.0, help="length, s")
        q.add_argument("--out")
        q.add_argument("--rec", required=True)
        q.add_argument("--secs", type=float, default=30)
    q = s.add_parser("all")
    q.add_argument("--plan", default="core", choices=["core", "variants", "outage"])
    q.add_argument("--repeats", type=int, default=3)
    q.add_argument("--parallel", type=int, default=3)
    q.add_argument("--out", required=True)
    q.add_argument("--rec", required=True)
    q.add_argument("--secs", type=float, default=30)
    for n in ("cross", "cross-inner"):
        q = s.add_parser(n)
        q.add_argument("--profile", default="lan", choices=PROFILES)
        q.add_argument("--secs", type=float, default=20)
    q = s.add_parser("table")
    q.add_argument("dir")
    q.add_argument("--cols")
    q.add_argument("--content")
    q.add_argument("--profile")
    q = s.add_parser("csv")
    q.add_argument("dirs", nargs="+")
    a = p.parse_args()
    if a.cmd == "inner":
        inner(a)
    elif a.cmd == "one":
        r = spawn(a, a.mode, a.content, a.profile, a.opt, outage=a.outage)
        if r.returncode:
            raise SystemExit(r.stdout + r.stderr)
        j = json.loads(r.stdout)
        if a.out:
            json.dump(j, open(a.out, "w"), indent=1)
        for k, v in figures(j).items():
            print(f"{k:14} {v if v is None else round(v, 3)}")
        print(j["stderr"], end="")
    elif a.cmd == "cross-inner":
        cross_inner(a)
    elif a.cmd == "cross":
        subprocess.run(["unshare", "-Urnm", sys.executable, os.path.abspath(__file__), "cross-inner",
                        "--profile", a.profile, "--secs", str(a.secs)], check=True)
    elif a.cmd == "all":
        every(a)
    elif a.cmd == "csv":
        csv(a)
    else:
        table(a)


main()
