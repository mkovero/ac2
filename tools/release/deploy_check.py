"""The JSON half of `deploy-check.sh` (run it through that script; usage there and in
`--help`). Python 3.9+, standard library only: the rigs have python3 but not jq.

Reads the daemon only through `ac2 --json status` and `ac2 --json state dump`, and the
host's ac2 config and data directories by file name, size, row count, run number and format
header. It never prints or copies a log's rows.
"""

import argparse
import datetime
import fnmatch
import json
import os
import re
import subprocess
import sys

FORMAT = "ac2-deploy-check"
VERSION = 1

USAGE = """\
deploy-check.sh capture <file> [options] [-- <ac2 global args>]
deploy-check.sh compare <file> [options] [-- <ac2 global args>]"""

ORDER = """\
order at a deploy:
  1. deploy-check.sh capture before.json   (daemon still running, before the stop)
  2. stop ac2d, swap binaries, start ac2d
  3. reopen the stream as the operator had it (an x86 rig: `ac2 stream open ...`;
     a rig with monitor at start on reopens it itself); when the session format
     changed, salvage the set-aside autosave first
  4. deploy-check.sh compare before.json   (exit 0: nothing changed)

Expected changes are stated, never guessed: --expect-proto, --expect-session-format,
--expect-rig-format, --expect-cal-format, --expect-bound, and --allow-new for a set-aside
file the deploy is known to make (e.g. --allow-new 'rig.json.v16*').

Output: one line per check, `ok: ...`, `DIFF: what, before → after`, `NOT CHECKED: what: why`
or `SKIPPED: what (flag)`. Exit 0 only when every check is ok or skipped by flag; 1 on any
DIFF or NOT CHECKED; 2 on unusable arguments."""

DISK_CHECKS = ["session-format", "rig-format", "cal-format", "rig-logs", "set-asides"]
CHECKS = [
    "proto",
    "session-format",
    "rig-format",
    "cal-format",
    "max-level",
    "bound",
    "calibrations",
    "rig-meters",
    "monitor-at-start",
    "network",
    "stream",
    "measurements",
    "running",
    "traces",
    "rig-logs",
    "set-asides",
    "damaged-files",
]

# The names the daemon gives what it sets aside: another format version (`rig.json.v16`,
# `autosave.v53-<time>`), a damaged file or directory, files it could not name, an autosave
# not restored.
SET_ASIDE = re.compile(r"(\.v\d+(-\d+)*$|\.damaged|\.unnamed-files|\.unrestored)")


def default_dirs():
    home = os.path.expanduser("~")
    if sys.platform == "darwin":
        both = os.path.join(home, "Library", "Application Support", "ac2")
        config, data = both, both
    else:
        xc = os.environ.get("XDG_CONFIG_HOME") or os.path.join(home, ".config")
        xd = os.environ.get("XDG_DATA_HOME") or os.path.join(home, ".local", "share")
        config, data = os.path.join(xc, "ac2"), os.path.join(xd, "ac2")
    config = os.environ.get("AC2_CONFIG_DIR") or config
    return config, data


class Ac2Error(Exception):
    pass


def run_ac2(args, cmd):
    argv = [args.ac2, "--json"] + ac2_globals(args) + cmd
    try:
        p = subprocess.run(argv, capture_output=True, text=True, timeout=120)
    except FileNotFoundError:
        raise Ac2Error(f"{args.ac2}: not found")
    except subprocess.TimeoutExpired:
        raise Ac2Error(f"`ac2 {' '.join(cmd)}` did not finish in 120 s")
    try:
        doc = json.loads(p.stdout) if p.stdout.strip() else None
    except ValueError:
        doc = None
    if p.returncode != 0 or doc is None:
        msg = None
        if isinstance(doc, dict) and isinstance(doc.get("error"), dict):
            msg = doc["error"].get("msg")
        msg = msg or (p.stderr.strip().splitlines() or [f"exit code {p.returncode}"])[0]
        raise Ac2Error(f"`ac2 {' '.join(cmd)}`: {msg}")
    return doc


def ac2_globals(args):
    g = []
    if args.remote:
        g += ["--remote", args.remote]
    if args.key_dir:
        g += ["--key-dir", args.key_dir]
    if args.timeout:
        g += ["--timeout", args.timeout]
    return g + args.passthrough


def ac2_version(args):
    try:
        p = subprocess.run([args.ac2, "--version"], capture_output=True, text=True, timeout=30)
    except (FileNotFoundError, subprocess.TimeoutExpired) as e:
        raise Ac2Error(f"{args.ac2}: {e}")
    return p.stdout.strip()


def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def short(v, n=160):
    s = v if isinstance(v, str) else canon(v)
    return s if len(s) <= n else s[: n - 1] + "…"


# --- snapshot -------------------------------------------------------------------------


def daemon_part(args, snap):
    try:
        status = run_ac2(args, ["status"])
    except Ac2Error as e:
        snap["errors"]["daemon"] = str(e)
        return
    snap["daemon"] = {
        "proto": status.get("proto"),
        "build_id": status.get("build_id"),
        "server": status.get("server"),
        "name": status.get("name"),
        "rig_id": status.get("rig_id"),
        "incarnation": status.get("daemon_incarnation"),
    }
    if status.get("proto") is None:
        snap["errors"]["proto"] = "this ac2 prints no `proto` in `status --json` (an older build)"
    try:
        dump = run_ac2(args, ["state", "dump"])
    except Ac2Error as e:
        snap["errors"]["state"] = str(e)
        return
    st = dump.get("state", dump)
    snap["state"] = extract(st)


def meas_name(m):
    return m.get("config", {}).get("name")


def extract(st):
    g = st.get("generator") or {}
    meas = st.get("measurements") or []
    o = (st.get("stream") or {}).get("open")
    stream = None
    if o:
        stream = {
            "backend": o.get("backend"),
            "input_device": o.get("input_device"),
            "output_device": o.get("output_device"),
            "sample_rate_hz": o.get("sample_rate_hz"),
            "inputs": (o.get("config") or {}).get("input_channels"),
        }
    srv = st.get("server") or {}
    rig = st.get("rig") or {}
    return {
        "max_level": g.get("ceiling"),
        "bound": g.get("ceiling_bound"),
        # Channels are 0-based on the wire and 1-based wherever the operator reads them.
        "inputs": {str(i.get("channel", -1) + 1): i.get("kind") for i in st.get("inputs") or []},
        "sensitivities": {canon(c.get("key")): c.get("spl") for c in st.get("calibrations") or []},
        "line_calibrations": sorted(canon(c) for c in st.get("line_calibrations") or []),
        "mics": {
            m.get("name"): sorted([c.get("label"), c.get("content_hash")] for c in m.get("curves") or [])
            for m in st.get("mics") or []
        },
        "rig_meters": {
            str(m["id"]): {"name": meas_name(m), "config": m.get("config")}
            for m in meas
            if m.get("config", {}).get("scope") == "rig"
        },
        "monitor_at_start": rig.get("monitor_at_start"),
        "network": {"status": srv.get("status"), "port": srv.get("port"), "ctrl": srv.get("ctrl")},
        "stream": stream,
        "measurements": [
            {
                "id": m.get("id"),
                "name": meas_name(m),
                "kind": ((m.get("config") or {}).get("kind") or {}).get("type"),
                "scope": (m.get("config") or {}).get("scope"),
                "running": bool(m.get("running")),
            }
            for m in meas
        ],
        "traces": [{"id": t.get("id"), "name": (t.get("edit") or {}).get("name")} for t in st.get("traces") or []],
        "damaged_files": sorted(
            canon({k: d.get(k) for k in ("kind", "path", "set_aside_as", "reason")})
            for d in rig.get("damaged_files") or []
        ),
    }


def read_json(path):
    with open(path, "rb") as f:
        return json.load(f)


def file_version(path):
    """The `version` of an ac2 JSON file; None when absent."""
    if not os.path.exists(path):
        return None
    v = read_json(path).get("version")
    if not isinstance(v, int):
        raise ValueError(f"{path}: no format version")
    return v


def log_facts(path):
    """Name-level facts of an SPL log: size, data rows, format header, highest run (its
    `.mark`). Reads the rows only to count them."""
    facts = {"size": os.path.getsize(path), "rows": 0, "format": None, "highest_run": None}
    with open(path, "rb") as f:
        first = True
        header_seen = False
        for line in f:
            if first:
                facts["format"] = line.decode("utf-8", "replace").strip()
                first = False
            if line.startswith(b"#") or not line.strip():
                continue
            if not header_seen:
                header_seen = True
                continue
            facts["rows"] += 1
    mark = path + ".mark"
    if os.path.exists(mark):
        facts["highest_run"] = read_json(mark).get("highest_run")
    return facts


def disk_part(args, snap):
    cfg, data = args.config_dir, args.data_dir
    for d in (cfg, data):
        if not os.path.isdir(d):
            snap["errors"]["files"] = f"{d}: not a directory"
            return
    disk = {"formats": {}, "rig_logs": {}, "set_asides": []}
    formats = {
        "rig": os.path.join(cfg, "rig.json"),
        "calibrations": os.path.join(cfg, "calibrations.json"),
        "autosave": os.path.join(data, "autosave", "session.json"),
        "rig_logs": os.path.join(data, "rig-logs", "session.json"),
    }
    for k, p in formats.items():
        try:
            disk["formats"][k] = file_version(p)
        except (OSError, ValueError) as e:
            snap["errors"][f"format:{k}"] = str(e)
    manifest = os.path.join(data, "rig-logs", "session.json")
    try:
        logs = read_json(manifest).get("spl_logs") or [] if os.path.exists(manifest) else []
        for entry in logs:
            rel = entry.get("file")
            p = os.path.join(data, "rig-logs", rel)
            facts = {"file": rel}
            if os.path.exists(p):
                facts.update(log_facts(p))
            else:
                facts["missing"] = True
            disk["rig_logs"][str(entry.get("meas"))] = facts
    except (OSError, ValueError) as e:
        snap["errors"]["rig-logs"] = f"{manifest}: {e}"
    seen = set()
    for label, root in (("config", cfg), ("data", data)):
        if os.path.realpath(root) in seen:
            continue
        seen.add(os.path.realpath(root))
        for dirpath, dirnames, filenames in os.walk(root, onerror=lambda e: snap["errors"].setdefault("set-asides", str(e))):
            keep = []
            for name in sorted(dirnames) + sorted(filenames):
                rel = os.path.relpath(os.path.join(dirpath, name), root)
                if SET_ASIDE.search(name):
                    disk["set_asides"].append(f"{label}:{rel}")
                elif name in dirnames:
                    keep.append(name)
            dirnames[:] = keep
    disk["set_asides"].sort()
    snap["disk"] = disk


def snapshot(args):
    snap = {
        "format": FORMAT,
        "version": VERSION,
        "taken_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "ac2": args.ac2,
        "files": not args.no_files,
        "config_dir": None if args.no_files else os.path.abspath(args.config_dir),
        "data_dir": None if args.no_files else os.path.abspath(args.data_dir),
        "errors": {},
        "daemon": None,
        "state": None,
        "disk": None,
    }
    try:
        snap["ac2_version"] = ac2_version(args)
    except Ac2Error as e:
        snap["errors"]["ac2"] = str(e)
        return snap
    daemon_part(args, snap)
    if not args.no_files:
        disk_part(args, snap)
    return snap


# --- compare --------------------------------------------------------------------------


class Report:
    def __init__(self, skip):
        self.skip = skip
        self.counts = {"ok": 0, "DIFF": 0, "NOT CHECKED": 0, "SKIPPED": 0}

    def line(self, kind, text):
        self.counts[kind] += 1
        print(f"{kind}: {text}")

    def ok(self, text):
        self.line("ok", text)

    def diff(self, what, before, after, note=""):
        self.line("DIFF", f"{what}, {before} → {after}{note}")

    def not_checked(self, check, what, why):
        if check in self.skip:
            self.line("SKIPPED", f"{what} (--skip {check}; {why})")
        else:
            self.line("NOT CHECKED", f"{what}: {why}")

    def skipped(self, what, flag):
        self.line("SKIPPED", f"{what} ({flag})")

    def failed(self):
        return self.counts["DIFF"] + self.counts["NOT CHECKED"] > 0


def get(snap, *path):
    v = snap
    for p in path:
        if not isinstance(v, dict):
            return None
        v = v.get(p)
    return v


def why_missing(b, a, part, err_keys):
    for which, s in (("before", b), ("after", a)):
        for k in err_keys:
            if k in s["errors"]:
                return f"{which}: {s['errors'][k]}"
        if s.get(part) is None:
            return f"{which}: not read"
    return None


def check_equal(r, what, bv, av, fmt=str):
    if bv == av:
        r.ok(f"{what} {fmt(bv)}")
    else:
        r.diff(what, fmt(bv), fmt(av))


def check_expected(r, what, bv, av, expected):
    if expected is None:
        check_equal(r, what, bv, av)
    elif av == expected:
        r.ok(f"{what} {av} (expected; was {bv})" if bv != av else f"{what} {av} (expected)")
    else:
        r.diff(what, bv, av, f" (expected {expected})")


def keyed_diff(r, what, bd, ad, fmt=short):
    """Each key of two dicts: one DIFF line per key that differs."""
    same = True
    for k in sorted(set(bd) | set(ad)):
        if bd.get(k) != ad.get(k):
            same = False
            r.diff(f"{what} {k}", fmt(bd[k]) if k in bd else "none", fmt(ad[k]) if k in ad else "none")
    return same


def multiset_diff(bl, al):
    b, a = list(bl), list(al)
    gone = [x for x in b if x not in a or b.count(x) > a.count(x)]
    new = [x for x in a if x not in b or a.count(x) > b.count(x)]
    return sorted(set(gone), key=str), sorted(set(new), key=str)


def compare_daemon(r, args, b, a):
    miss = why_missing(b, a, "daemon", ["ac2", "daemon"])
    info_b, info_a = b.get("daemon") or {}, a.get("daemon") or {}
    if not miss:
        restarted = info_b.get("incarnation") != info_a.get("incarnation")
        print(
            f"info: daemon {info_a.get('name')} build {info_b.get('build_id')} → {info_a.get('build_id')}, "
            f"{'restarted' if restarted else 'not restarted'}"
        )
        if info_b.get("rig_id") != info_a.get("rig_id"):
            r.diff("rig id", info_b.get("rig_id"), info_a.get("rig_id"))
    if miss or "proto" in b["errors"] or "proto" in a["errors"]:
        why = miss or b["errors"].get("proto") or a["errors"].get("proto")
        r.not_checked("proto", "PROTO", why)
    else:
        check_expected(r, "PROTO", info_b["proto"], info_a["proto"], args.expect_proto)

    miss = why_missing(b, a, "state", ["ac2", "daemon", "state"])
    names = {
        "max-level": "max level in force",
        "bound": "max level bound",
        "calibrations": "calibrations",
        "rig-meters": "rig meters",
        "monitor-at-start": "monitor at start",
        "network": "network",
        "stream": "stream",
        "measurements": "measurements",
        "running": "running measurements",
        "traces": "traces",
        "damaged-files": "damaged files the daemon reports",
    }
    if miss:
        for c, what in names.items():
            r.not_checked(c, what, miss)
        return
    sb, sa = b["state"], a["state"]

    def dbfs(v):
        return "none" if v is None else f"{v:.1f} dBFS"

    check_equal(r, "max level in force", sb["max_level"], sa["max_level"], dbfs)
    if args.expect_bound is None:
        check_equal(r, "max level bound", sb["bound"], sa["bound"], dbfs)
    elif sa["bound"] == args.expect_bound:
        r.ok(f"max level bound {dbfs(sa['bound'])} (expected; was {dbfs(sb['bound'])})")
    else:
        r.diff("max level bound", dbfs(sb["bound"]), dbfs(sa["bound"]), f" (expected {dbfs(args.expect_bound)})")

    same = keyed_diff(r, "input", sb["inputs"], sa["inputs"])
    same &= keyed_diff(r, "sensitivity calibration", sb["sensitivities"], sa["sensitivities"])
    gone, new = multiset_diff(sb["line_calibrations"], sa["line_calibrations"])
    for x in gone:
        r.diff("line calibration", short(x), "none")
        same = False
    for x in new:
        r.diff("line calibration", "none", short(x))
        same = False
    same &= keyed_diff(r, "mic library", sb["mics"], sa["mics"])
    if same:
        r.ok(
            f"calibrations: {len(sa['inputs'])} inputs (kind, mic, active curve), "
            f"{len(sa['sensitivities'])} sensitivity, {len(sa['line_calibrations'])} line, "
            f"{len(sa['mics'])} mics in the library"
        )

    rb, ra = sb["rig_meters"], sa["rig_meters"]
    same = True
    for k in sorted(set(rb) | set(ra), key=int):
        mb, ma = rb.get(k), ra.get(k)
        if mb is None or ma is None:
            r.diff(f"rig meter {k}", mb["name"] if mb else "none", ma["name"] if ma else "none")
            same = False
            continue
        if mb["name"] != ma["name"]:
            r.diff(f"rig meter {k} name", mb["name"], ma["name"])
            same = False
        if mb["config"] != ma["config"]:
            for path, x, y in json_paths(mb["config"], ma["config"]):
                r.diff(f"rig meter {k} ({ma['name']}) {path}", short(x, 80), short(y, 80))
            same = False
    if same:
        listed = ", ".join(f"{k} {m['name']}" for k, m in sorted(ra.items(), key=lambda i: int(i[0])))
        r.ok(f"rig meters (ids, names, limits): {listed or 'none'}")

    check_equal(r, "monitor at start", sb["monitor_at_start"], sa["monitor_at_start"],
                lambda v: "on" if v else "off")
    check_equal(r, "network", sb["network"], sa["network"],
                lambda v: f"{v['status']}" + (f" port {v['port']}" if v.get("port") else ""))
    if sb["stream"] == sa["stream"]:
        r.ok(f"stream {stream_text(sa['stream'])}")
    else:
        note = " (reopen the stream before compare)" if sa["stream"] is None else ""
        r.diff("stream", stream_text(sb["stream"]), stream_text(sa["stream"]), note)

    def named(ms):
        return [f"{m['name']} ({m['scope']} {m['kind']})" for m in ms]

    gone, new = multiset_diff(named(sb["measurements"]), named(sa["measurements"]))
    if gone or new:
        r.diff("measurements", len(sb["measurements"]), len(sa["measurements"]),
               (f", gone: {'; '.join(gone)}" if gone else "") + (f", new: {'; '.join(new)}" if new else ""))
    else:
        r.ok(f"measurements: {len(sa['measurements'])}")
    run_b = sorted(m["name"] for m in sb["measurements"] if m["running"])
    run_a = sorted(m["name"] for m in sa["measurements"] if m["running"])
    if run_b == run_a:
        r.ok(f"running: {len(run_a)} ({', '.join(run_a) or 'none'})")
    else:
        gone, new = multiset_diff(run_b, run_a)
        r.diff("running measurements", len(run_b), len(run_a),
               (f", stopped: {', '.join(gone)}" if gone else "") + (f", started: {', '.join(new)}" if new else ""))
    tb = [t["name"] for t in sb["traces"]]
    ta = [t["name"] for t in sa["traces"]]
    gone, new = multiset_diff(tb, ta)
    if gone or new:
        r.diff("traces", len(tb), len(ta),
               (f", gone: {', '.join(gone)}" if gone else "") + (f", new: {', '.join(new)}" if new else ""))
    else:
        r.ok(f"traces: {len(ta)}")
    new = [d for d in sa["damaged_files"] if d not in sb["damaged_files"]]
    if new:
        for d in new:
            r.diff("damaged file the daemon reports", "none", short(json.loads(d), 200))
    else:
        r.ok(f"no new damaged file reported by the daemon ({len(sa['damaged_files'])} listed)")


def json_paths(x, y, path=""):
    """The paths where two JSON values differ (at most 8)."""
    out = []

    def walk(x, y, p):
        if len(out) >= 8 or x == y:
            return
        if isinstance(x, dict) and isinstance(y, dict):
            for k in sorted(set(x) | set(y)):
                walk(x.get(k), y.get(k), f"{p}.{k}" if p else k)
        elif isinstance(x, list) and isinstance(y, list) and len(x) == len(y):
            for i, (u, v) in enumerate(zip(x, y)):
                walk(u, v, f"{p}[{i}]")
        else:
            out.append((p or "config", x, y))

    walk(x, y, path)
    return out


def stream_text(s):
    if s is None:
        return "closed"
    ins = s.get("inputs") or []
    return (f"open on {s.get('backend')} {s.get('input_device')} / {s.get('output_device')}, "
            f"inputs {','.join(str(i + 1) for i in ins)}, {s.get('sample_rate_hz')} Hz")


def compare_disk(r, args, b, a):
    if args.no_files:
        for c in DISK_CHECKS:
            r.skipped(c, "--no-files")
        return
    if not b.get("files"):
        for c in DISK_CHECKS:
            r.not_checked(c, c, "the capture was taken with --no-files")
        return
    if (b.get("config_dir"), b.get("data_dir")) != (a.get("config_dir"), a.get("data_dir")):
        print(f"info: directories differ from the capture's: {b.get('config_dir')}, {b.get('data_dir')}")
    miss = why_missing(b, a, "disk", ["files"])
    if miss:
        for c in DISK_CHECKS:
            r.not_checked(c, c, miss)
        return
    db, da = b["disk"], a["disk"]

    def fmt_check(check, what, key, expected):
        ek = f"format:{key}"
        err = b["errors"].get(ek) or a["errors"].get(ek)
        if err:
            r.not_checked(check, what, err)
            return
        bv, av = db["formats"].get(key), da["formats"].get(key)
        if bv is None and av is None and expected is None:
            r.ok(f"{what}: no file, before and after")
        elif bv is None and expected is None:
            # Nothing on disk at the capture had a format to change.
            r.ok(f"{what} {av} (no file at the capture)")
        else:
            check_expected(r, what, bv if bv is not None else "none", av if av is not None else "none", expected)

    fmt_check("session-format", "session format (autosave/session.json)", "autosave", args.expect_session_format)
    fmt_check("session-format", "session format (rig-logs/session.json)", "rig_logs", args.expect_session_format)
    fmt_check("rig-format", "rig.json format", "rig", args.expect_rig_format)
    fmt_check("cal-format", "calibrations.json format", "calibrations", args.expect_cal_format)

    compare_rig_logs(r, b, a)

    err = b["errors"].get("set-asides") or a["errors"].get("set-asides")
    if err:
        r.not_checked("set-asides", "set-aside files", err)
    else:
        new = [n for n in da["set_asides"] if n not in db["set_asides"]]
        bad = []
        for n in new:
            rel = n.split(":", 1)[1]
            if any(fnmatch.fnmatchcase(rel, g) or fnmatch.fnmatchcase(os.path.basename(rel), g) for g in args.allow_new):
                r.ok(f"new set-aside {n} (expected by --allow-new)")
            else:
                bad.append(n)
        for n in bad:
            r.diff("set-aside file", "none", n)
        if not new:
            r.ok(f"no new set-aside file (*.v<N>, *.damaged*, *.unnamed-files, *.unrestored; {len(da['set_asides'])} there before and after)")


def compare_rig_logs(r, b, a):
    err = b["errors"].get("rig-logs") or a["errors"].get("rig-logs")
    if err:
        r.not_checked("rig-logs", "rig meter logs", err)
        return
    if b.get("state") is None or a.get("state") is None:
        r.not_checked("rig-logs", "rig meter logs", "the daemon's state was not read, so which meters run is unknown")
        return
    lb, la = b["disk"]["rig_logs"], a["disk"]["rig_logs"]
    running_b = {str(m["id"]) for m in b["state"]["measurements"] if m["running"]}
    running_a = {str(m["id"]) for m in a["state"]["measurements"] if m["running"]}
    names = {k: m["name"] for k, m in {**b["state"]["rig_meters"], **a["state"]["rig_meters"]}.items()}
    # Across a restart a running meter's log goes on in a new run of the same file; with no
    # restart between the two snapshots the run in progress is the same one.
    restarted = get(b, "daemon", "incarnation") != get(a, "daemon", "incarnation")
    ids = sorted(set(lb) | set(la) | set(names), key=lambda k: int(k) if k.isdigit() else 0)
    if not ids:
        r.ok("rig meter logs: no rig meter")
    for k in ids:
        what = f"rig meter {k} ({names.get(k, '?')}) log"
        fb, fa = lb.get(k), la.get(k)
        if fb is None and fa is None:
            r.ok(f"{what}: none, before and after")
            continue
        if fb is None or fa is None:
            r.diff(f"{what} file", fb["file"] if fb else "none", fa["file"] if fa else "none")
            continue
        if fb["file"] != fa["file"]:
            r.diff(f"{what} file", fb["file"], fa["file"])
            continue
        if fa.get("missing"):
            r.diff(f"{what} file", fb["file"], "missing on disk")
            continue
        if fb.get("missing"):
            r.diff(f"{what} file", "missing on disk", fa["file"])
            continue
        problems = []
        if fb["format"] != fa["format"]:
            problems.append(("format", fb["format"], fa["format"], ""))
        # A meter running at the capture logs rows until the stop flushes them; one that
        # was not adds none.
        if restarted and k in running_b and fa["rows"] <= fb["rows"]:
            problems.append(("rows", fb["rows"], fa["rows"], " (expected more)"))
        elif fa["rows"] < fb["rows"]:
            problems.append(("rows", fb["rows"], fa["rows"], " (fewer)"))
        before_run = -1 if fb["highest_run"] is None else fb["highest_run"]
        new_run = restarted and k in running_a
        expect_run = before_run + 1 if new_run else before_run
        after_run = -1 if fa["highest_run"] is None else fa["highest_run"]
        if after_run != expect_run:
            note = " (expected +1; reopen the stream before compare)" if new_run else (
                " (expected unchanged: no restart, or the meter is not running)")
            problems.append(("run", run_name(before_run), run_name(after_run), note))
        for field, x, y, note in problems:
            r.diff(f"{what} {fa['file']} {field}", x, y, note)
        if not problems:
            r.ok(f"{what} {fa['file']}: rows {fb['rows']} → {fa['rows']}, "
                 f"run {run_name(before_run)} → {run_name(after_run)}, {fb['size']} → {fa['size']} bytes")


def run_name(v):
    return "none" if v < 0 else str(v)


def load(path):
    try:
        snap = read_json(path)
    except (OSError, ValueError) as e:
        sys.exit(f"deploy-check: {path}: {e}")
    if snap.get("format") != FORMAT or snap.get("version") != VERSION:
        sys.exit(f"deploy-check: {path}: not a deploy-check capture of version {VERSION}")
    return snap


def print_not_read(snap, skip):
    bad = 0
    for k, v in sorted(snap["errors"].items()):
        if k in skip:
            print(f"SKIPPED: {k} not read (--skip {k}): {v}")
            continue
        print(f"NOT READ: {k}: {v}")
        bad += 1
    return bad


def main(argv):
    config, data = default_dirs()
    passthrough = []
    if "--" in argv:
        i = argv.index("--")
        argv, passthrough = argv[:i], argv[i + 1 :]
    p = argparse.ArgumentParser(
        prog="deploy-check.sh",
        usage=USAGE,
        description="Capture the rig's state before a daemon stop and compare after the start: "
        "fails loudly on any difference. Read-only towards the daemon (`ac2 --json status`, "
        "`ac2 --json state dump`); prints no log contents.",
        epilog=ORDER,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    p.add_argument("action", choices=["capture", "compare"])
    p.add_argument("file", help="the capture (written by capture, read by compare)")
    p.add_argument("--ac2", default="ac2", help="the ac2 to run (default: ac2 on PATH)")
    p.add_argument("--remote", metavar="HOST[:PORT]", help="passed to ac2: a daemon on another host")
    p.add_argument("--key-dir", metavar="DIR", help="passed to ac2")
    p.add_argument("--timeout", metavar="TIME", help="passed to ac2 (reply deadline per try)")
    p.add_argument("--config-dir", default=config, metavar="DIR", help=f"the daemon's ac2 config directory (default: {config})")
    p.add_argument("--data-dir", default=data, metavar="DIR", help=f"the daemon's ac2 data directory (default: {data})")
    p.add_argument("--no-files", action="store_true",
                   help="no on-disk checks (formats, rig meter logs, set-aside files): for a run from another host")
    p.add_argument("--expect-proto", type=int, metavar="N", help="compare: PROTO after the start is N")
    p.add_argument("--expect-session-format", type=int, metavar="N", help="compare: session format after the start is N")
    p.add_argument("--expect-rig-format", type=int, metavar="N", help="compare: rig.json format after the start is N")
    p.add_argument("--expect-cal-format", type=int, metavar="N", help="compare: calibrations.json format after the start is N")
    p.add_argument("--expect-bound", type=float, metavar="DBFS", help="compare: the max level bound after the start (ac2d --max-level)")
    p.add_argument("--allow-new", action="append", default=[], metavar="GLOB",
                   help="compare: a new set-aside file matching GLOB (path in the config or data dir, or its name) is expected")
    p.add_argument("--skip", action="append", default=[], metavar="CHECK", choices=CHECKS,
                   help=f"a check expected not to be checkable: SKIPPED, not failed ({', '.join(CHECKS)})")
    args = p.parse_args(argv)
    args.passthrough = passthrough
    if args.action == "capture":
        compare_only = [args.expect_proto, args.expect_session_format, args.expect_rig_format,
                        args.expect_cal_format, args.expect_bound]
        if any(v is not None for v in compare_only) or args.allow_new:
            p.error("--expect-* and --allow-new belong to compare")
        snap = snapshot(args)
        tmp = args.file + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(snap, f, indent=1, sort_keys=True)
            f.write("\n")
        os.replace(tmp, args.file)
        st = snap.get("state") or {}
        disk = snap.get("disk") or {}
        print(f"captured {args.file}: PROTO {get(snap, 'daemon', 'proto')}, "
              f"{len(st.get('measurements') or [])} measurements, {len(st.get('traces') or [])} traces, "
              f"{len(st.get('rig_meters') or {})} rig meters, {len(disk.get('rig_logs') or {})} rig meter logs"
              + ("" if snap["files"] else " (--no-files)"))
        return 1 if print_not_read(snap, args.skip) else 0
    before = load(args.file)
    after = snapshot(args)
    r = Report(set(args.skip))
    compare_daemon(r, args, before, after)
    compare_disk(r, args, before, after)
    c = r.counts
    print(f"deploy-check: {c['ok']} ok, {c['DIFF']} DIFF, {c['NOT CHECKED']} NOT CHECKED, {c['SKIPPED']} SKIPPED")
    return 1 if r.failed() else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
