"""The JSON half of `deploy-check.sh` (run it through that script; usage there and in
`--help`). Python 3.9+, standard library only: the rigs have python3 but not jq.

Reads the daemon only through `ac2 --json status` and `ac2 --json state dump`, and the
host's ac2 config and data directories by file name, size, row count, run number and format
header. It never prints or copies a log's rows.

Every value read is checked for its key and type: a field missing, null where a value
belongs, or of another type makes its check NOT CHECKED, never a quiet `ok` of two
missing values.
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
VERSION = 5

USAGE = """\
deploy-check.sh capture <file> [--force] [options] [-- <ac2 global args>]
deploy-check.sh compare <file> [options] [-- <ac2 global args>]"""

ORDER = """\
order at a deploy:
  1. deploy-check.sh capture before.json   (daemon still running, just before the stop)
  2. stop ac2d, swap binaries, start ac2d
  3. reopen the stream as the operator had it (an x86 rig: `ac2 stream open ...`;
     a rig with resume stream at start on reopens it whole itself, one with only
     monitor at start on reopens it capture-only); when the session format
     changed, salvage the set-aside autosave first
  4. deploy-check.sh compare before.json   (exit 0: nothing changed)

Expected changes are stated, never guessed: --expect-proto, --expect-session-format,
--expect-rig-format, --expect-cal-format, --expect-rig-logs-format, --expect-max-level, and
--allow-new for a set-aside file the deploy is known to make (e.g. --allow-new
'rig.json.v17*'). An --expect-*-format N
also takes the daemon's report of that file set aside as another format version, this build
reading N, as `ok (expected by …)`.

PROTO is the protocol version the ac2 run was built with (`status --json` `proto`). ac2
refuses a daemon on any other version, so a PROTO read at all is the daemon's too.

After `--` only ac2's global options: --remote, --key-dir, --timeout, --ctrl-endpoint,
--data-endpoint (as `--opt value` or `--opt=value`).

Output: one line per check, `ok: ...`, `DIFF: what, before → after`, `NOT CHECKED: what: why`
or `SKIPPED: what (flag)`; `WARN:` when the daemon has not restarted since the capture. Exit 0
only when every check is ok or skipped by flag; 1 on any DIFF or NOT CHECKED; 2 on unusable
arguments or capture file."""

DISK_CHECKS = ["session-format", "rig-format", "cal-format", "rig-logs-format", "rig-logs", "set-asides"]
STATE_CHECKS = {
    "max-level": "max level",
    "calibrations": "calibrations",
    "rig-meters": "rig meters",
    "monitor-at-start": "monitor at start",
    "resume-stream-at-start": "resume stream at start",
    "network": "network",
    "stream": "stream",
    "measurements": "measurements",
    "running": "running measurements",
    "traces": "traces",
    "damaged-files": "damaged or other-version files the daemon reports",
    "autosave": "autosave",
}
CHECKS = ["proto", "rig-id"] + list(STATE_CHECKS) + DISK_CHECKS

# ac2's global options, each taking a value: all that may follow `--`.
AC2_GLOBALS = ["--remote", "--key-dir", "--timeout", "--ctrl-endpoint", "--data-endpoint"]

# What the daemon sets aside (`ac2_paths::is_set_aside` and the autosave's own names):
# `<name>.{damaged,unnamed,ended,v<N>}-<time>[-<n>]`; `<name>.v<N>` and `<name>.damaged`
# without a time; `<dir>.unrestored`; `<dir>.set-aside-<time>[-<n>]`.
SET_ASIDE = re.compile(
    r"\.(damaged|unnamed|ended|v\d+|session-v\d+)-\d+(-\d+)?$"
    r"|\.(v\d+|session-v\d+|damaged|unrestored)$"
    r"|\.set-aside-\d+(-\d+)?$"
)
# Directories the daemon moves set-aside files into, one by one over time: every entry in
# them is recorded, so one added to a directory already there is new.
SET_ASIDE_DIR = re.compile(r"\.(damaged|unnamed|old-version)-files$")


class Unusable(Exception):
    """Unusable arguments or capture file: exit 2."""


class Ac2Error(Exception):
    pass


class Shape(Exception):
    """A field missing or of another type than the check needs."""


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


def checked_globals(extra):
    """The arguments after `--`, as long as each is one of ac2's global options with its
    value."""
    out = []
    i = 0
    while i < len(extra):
        a = extra[i]
        name, eq, value = a.partition("=")
        if name not in AC2_GLOBALS:
            raise Unusable(f"after `--` only {', '.join(AC2_GLOBALS)}: not {a!r}")
        if not eq:
            if i + 1 >= len(extra):
                raise Unusable(f"{name} needs a value")
            value = extra[i + 1]
            i += 1
        out += [name, value]
        i += 1
    return out


def run_ac2(args, cmd):
    # The subcommand first, the global options after it, so nothing given can be read as
    # another subcommand.
    argv = [args.ac2, "--json"] + cmd + args.globals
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
    if p.returncode != 0 or not isinstance(doc, dict):
        msg = None
        if isinstance(doc, dict) and isinstance(doc.get("error"), dict):
            msg = doc["error"].get("msg")
        msg = msg or (p.stderr.strip().splitlines() or [f"exit code {p.returncode}"])[0]
        raise Ac2Error(f"`ac2 {' '.join(cmd)}`: {msg}")
    return doc


def ac2_version(args):
    try:
        p = subprocess.run([args.ac2, "--version"], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired) as e:
        raise Ac2Error(f"{args.ac2}: {e}")
    if p.returncode != 0:
        raise Ac2Error(f"{args.ac2} --version: exit code {p.returncode}")
    return p.stdout.strip()


def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def short(v, n=160):
    s = v if isinstance(v, str) else canon(v)
    return s if len(s) <= n else s[: n - 1] + "…"


# --- strict reading of ac2's JSON -----------------------------------------------------

NUM = "number"
INT = "integer"
BOOL = "bool"
STR = "string"
LIST = "list"
DICT = "object"


def is_type(v, t):
    if t == NUM:
        return isinstance(v, (int, float)) and not isinstance(v, bool)
    if t == INT:
        return isinstance(v, int) and not isinstance(v, bool)
    return isinstance(v, {BOOL: bool, STR: str, LIST: list, DICT: dict}[t])


def need(obj, path, t, nullable=False):
    """`obj` at the dotted `path`, of type `t` (or None when `nullable`); Shape otherwise."""
    v = obj
    done = []
    for key in path.split("."):
        if not isinstance(v, dict):
            raise Shape(f"`{'.'.join(done) or 'document'}` is not an object")
        if key not in v:
            raise Shape(f"no `{'.'.join(done + [key])}`")
        v = v[key]
        done.append(key)
    if v is None and nullable:
        return None
    if not is_type(v, t):
        raise Shape(f"`{path}` is {'null' if v is None else type(v).__name__}, not a {t}")
    return v


def items(obj, path):
    """A list of objects at `path`."""
    lst = need(obj, path, LIST)
    for i, x in enumerate(lst):
        if not isinstance(x, dict):
            raise Shape(f"`{path}[{i}]` is not an object")
    return lst


# --- snapshot -------------------------------------------------------------------------


def daemon_part(args, snap):
    try:
        status = run_ac2(args, ["status"])
    except Ac2Error as e:
        snap["errors"]["daemon"] = str(e)
        return
    try:
        snap["daemon"] = {
            "build_id": need(status, "build_id", STR, nullable=True),
            "server": need(status, "server", STR),
            "name": need(status, "name", STR),
            "rig_id": need(status, "rig_id", STR),
            "incarnation": need(status, "daemon_incarnation", STR),
        }
    except Shape as e:
        snap["errors"]["daemon"] = f"`status --json`: {e}"
        return
    if "proto" not in status:
        snap["errors"]["proto"] = "this ac2 prints no `proto` in `status --json` (an older build)"
    else:
        try:
            snap["daemon"]["proto"] = need(status, "proto", INT)
        except Shape as e:
            snap["errors"]["proto"] = f"`status --json`: {e}"
    try:
        dump = run_ac2(args, ["state", "dump"])
        st = need(dump, "state", DICT)
    except (Ac2Error, Shape) as e:
        snap["errors"]["state"] = str(e)
        return
    snap["state"] = {}
    for check, read in STATE_READERS.items():
        try:
            snap["state"][check] = read(st)
        except Shape as e:
            snap["errors"][f"state:{check}"] = f"`state dump`: {e}"


def meas_rows(st):
    rows = []
    for m in items(st, "measurements"):
        rows.append(
            {
                "id": need(m, "id", INT),
                "name": need(m, "config.name", STR),
                "kind": need(m, "config.kind.type", STR),
                "scope": need(m, "config.scope", STR),
                "running": need(m, "running", BOOL),
            }
        )
    return rows


def read_calibrations(st):
    inputs = {}
    for i in items(st, "inputs"):
        # Channels are 0-based on the wire and 1-based wherever the operator reads them.
        inputs[str(need(i, "channel", INT) + 1)] = need(i, "kind", DICT)
    sens = {}
    for c in items(st, "calibrations"):
        sens[canon(need(c, "key", DICT))] = need(c, "spl", DICT)
    mics = {}
    for m in items(st, "mics"):
        mics[need(m, "name", STR)] = sorted(
            [need(c, "label", STR), need(c, "content_hash", STR)] for c in items(m, "curves")
        )
    return {
        "inputs": inputs,
        "sensitivities": sens,
        "line_calibrations": sorted(canon(c) for c in items(st, "line_calibrations")),
        "mics": mics,
    }


def read_rig_meters(st):
    out = {}
    for m in items(st, "measurements"):
        if need(m, "config.scope", STR) == "rig":
            out[str(need(m, "id", INT))] = {
                "name": need(m, "config.name", STR),
                "kind": need(m, "config.kind.type", STR),
                "config": need(m, "config", DICT),
            }
    return out


def read_stream(st):
    o = need(st, "stream.open", DICT, nullable=True)
    if o is None:
        return None
    return {
        "backend": need(o, "backend", STR),
        "input_device": need(o, "input_device", STR),
        "output_device": need(o, "output_device", STR),
        "sample_rate_hz": need(o, "sample_rate_hz", INT),
        "inputs": need(o, "config.input_channels", LIST),
    }


def read_max_level(st):
    """The max level in force, which is the stored one unless the daemon says otherwise: a
    level the next start would not read back is not compared."""
    level = need(st, "generator.max_level", NUM)
    held = need(st, "generator.max_level_not_stored", DICT, nullable=True)
    if held is not None:
        raise Shape(f"{dbfs(level)} is in force but not stored ({short(held.get('reason'))})")
    return level


STATE_READERS = {
    "max-level": read_max_level,
    "calibrations": read_calibrations,
    "rig-meters": read_rig_meters,
    "monitor-at-start": lambda st: need(st, "rig.monitor_at_start", BOOL),
    "resume-stream-at-start": lambda st: {
        "on": need(st, "rig.resume_stream_at_start", BOOL),
        "stream": need(st, "rig.resume_stream", DICT, nullable=True),
        "not_stored": need(st, "rig.resume_not_stored", STR, nullable=True),
        "progress": need(st, "rig.resume_progress.type", STR),
    },
    "network": lambda st: {
        "status": need(st, "server.status", STR),
        "port": need(st, "server.port", INT, nullable=True),
        "ctrl": need(st, "server.ctrl", STR, nullable=True),
        "fingerprint": need(st, "server.fingerprint", STR, nullable=True),
    },
    "stream": read_stream,
    "measurements": meas_rows,
    "traces": lambda st: [
        {"id": need(t, "id", INT), "name": need(t, "edit.name", STR)} for t in items(st, "traces")
    ],
    "damaged-files": lambda st: sorted(
        canon(
            {
                "kind": need(d, "kind", STR),
                "cause": read_cause(d),
                "path": need(d, "path", STR),
                "set_aside_as": need(d, "set_aside_as", STR, nullable=True),
                "reason": need(d, "reason", STR),
            }
        )
        for d in items(st, "rig.damaged_files")
    ),
    "autosave": lambda st: {
        "type": need(st, "autosave.state.type", STR),
        "reason": need(st, "autosave.state.reason", STR) if need(st, "autosave.state.type", STR)
        in ("failed", "off_this_run") else None,
        # A daemon before PROTO 113 has no such key; the comparison allows that before only.
        "rig_logs_held": need(st, "autosave.rig_logs_held", BOOL)
        if "rig_logs_held" in need(st, "autosave", DICT) else None,
    },
    # Which meters the daemon keeps an SPL log for: the rig-logs manifest must name each
    # rig meter among them.
    "spl-logs": lambda st: sorted(str(need(s, "meas", INT)) for s in items(st, "spl_logs")),
}


def read_json(path):
    with open(path, "rb") as f:
        return json.load(f)


def file_version(path):
    """The `version` of an ac2 JSON file; None when absent."""
    if not os.path.exists(path):
        return None
    v = read_json(path)
    if not isinstance(v, dict) or not is_type(v.get("version"), INT):
        raise ValueError(f"{path}: no format version")
    return v["version"]


def log_facts(path, header):
    """Name-level facts of a per-second log: size, data rows, format header (only a line
    starting with `header`), highest run (its `.mark`). Rows are counted by newlines; no
    row is kept."""
    facts = {"size": os.path.getsize(path), "rows": 0, "format": "no header", "highest_run": None}
    newlines = 0
    head = b""
    with open(path, "rb") as f:
        while True:
            chunk = f.read(1 << 20)
            if not chunk:
                break
            if len(head) < 1 << 16:
                head += chunk[: (1 << 16) - len(head)]
            newlines += chunk.count(b"\n")
    lines = head.split(b"\n")
    if lines and lines[0].startswith(header):
        facts["format"] = lines[0].decode("utf-8", "replace").strip()
    # The comment lines and the column line come first; every newline after them ends a row.
    preamble = 0
    for line in lines[:-1]:
        if line.startswith(b"#"):
            preamble += 1
        else:
            preamble += 1
            break
    facts["rows"] = max(0, newlines - preamble)
    mark = path + ".mark"
    if os.path.exists(mark):
        m = read_json(mark)
        if not isinstance(m, dict) or not is_type(m.get("highest_run"), INT):
            raise ValueError(f"{mark}: no highest_run")
        facts["highest_run"] = m["highest_run"]
    return facts


def walk_set_asides(label, root, out, errors):
    visited = set()

    def visit(path, rel, inside):
        real = os.path.realpath(path)
        if real in visited:
            return
        visited.add(real)
        try:
            names = sorted(os.listdir(path))
        except OSError as e:
            errors.setdefault("set-asides", f"{path}: {e}")
            return
        for name in names:
            p = os.path.join(path, name)
            r = os.path.join(rel, name) if rel else name
            # Directories are followed through symbolic links (each real one once).
            is_dir = os.path.isdir(p)
            if inside or SET_ASIDE_DIR.search(name):
                out.append(f"{label}:{r}")
                if is_dir:
                    visit(p, r, True)
            elif SET_ASIDE.search(name):
                out.append(f"{label}:{r}")
            elif is_dir:
                visit(p, r, False)

    visit(root, "", False)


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
        "rig_logs": os.path.join(data, "rig-logs", "logs.json"),
    }
    for k, p in formats.items():
        try:
            disk["formats"][k] = file_version(p)
        except (OSError, ValueError) as e:
            snap["errors"][f"format:{k}"] = str(e)
    base = os.path.join(data, "rig-logs")
    manifest = os.path.join(base, "logs.json")
    try:
        logs = items(read_json(manifest), "logs") if os.path.exists(manifest) else []
        for entry in logs:
            rel = need(entry, "file", STR)
            facts = {"file": rel}
            p = os.path.join(base, rel)
            if os.path.exists(p):
                facts.update(log_facts(p, b"# ac2 spl log"))
            else:
                facts["missing"] = True
            bands = need(entry, "bands", STR, nullable=True)
            if bands is not None:
                bp = os.path.join(base, bands)
                facts["bands"] = {"file": bands}
                if os.path.exists(bp):
                    facts["bands"].update(log_facts(bp, b"# ac2 band log"))
                else:
                    facts["bands"]["missing"] = True
            disk["rig_logs"][str(need(entry, "meas", INT))] = facts
    except (OSError, ValueError, Shape) as e:
        snap["errors"]["rig-logs"] = f"{manifest}: {e}"
    roots = []
    for label, root in (("config", cfg), ("data", data)):
        if os.path.realpath(root) not in [os.path.realpath(r) for _, r in roots]:
            roots.append((label, root))
    for label, root in roots:
        walk_set_asides(label, root, disk["set_asides"], snap["errors"])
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
        self.counts = {"ok": 0, "DIFF": 0, "NOT CHECKED": 0, "SKIPPED": 0, "WARN": 0}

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

    def warn(self, text):
        self.line("WARN", text)

    def failed(self):
        return self.counts["DIFF"] + self.counts["NOT CHECKED"] > 0


def first_error(b, a, keys):
    for which, s in (("before", b), ("after", a)):
        for k in keys:
            if k in s["errors"]:
                return f"{which}: {s['errors'][k]}"
    return None


def check_equal(r, what, bv, av, fmt=str):
    if bv == av:
        r.ok(f"{what} {fmt(bv)}")
    else:
        r.diff(what, fmt(bv), fmt(av))


def check_expected(r, what, bv, av, expected, fmt=str):
    if expected is None:
        check_equal(r, what, bv, av, fmt)
    elif av == expected:
        r.ok(f"{what} {fmt(av)} (expected; was {fmt(bv)})" if bv != av else f"{what} {fmt(av)} (expected)")
    else:
        r.diff(what, fmt(bv), fmt(av), f" (expected {fmt(expected)})")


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


def dbfs(v):
    # repr: the compare is exact, so a DIFF shows the digits that differ.
    return f"{v!r} dBFS"


def restarted(b, a):
    ib, ia = b.get("daemon"), a.get("daemon")
    if ib is None or ia is None:
        return None
    return ib["incarnation"] != ia["incarnation"]


def compare_daemon(r, args, b, a):
    err = first_error(b, a, ["ac2", "daemon"])
    if err:
        r.not_checked("rig-id", "rig id", err)
        r.not_checked("proto", "PROTO", err)
    else:
        info_b, info_a = b["daemon"], a["daemon"]
        print(f"info: daemon {info_a['name']} build {info_b['build_id']} → {info_a['build_id']}")
        if not restarted(b, a):
            r.warn("the daemon has not restarted since the capture")
        check_equal(r, "rig id", info_b["rig_id"], info_a["rig_id"])
        err = first_error(b, a, ["proto"])
        if err:
            r.not_checked("proto", "PROTO", err)
        else:
            check_expected(r, "PROTO", info_b["proto"], info_a["proto"], args.expect_proto)

    sb, sa = b.get("state"), a.get("state")
    for check, what in STATE_CHECKS.items():
        keys = ["ac2", "daemon", "state", f"state:{check}"]
        if check == "running":
            keys.append("state:measurements")
        err = first_error(b, a, keys)
        if err:
            r.not_checked(check, what, err)
            continue
        COMPARERS[check](r, args, sb, sa)


def cmp_max_level(r, args, sb, sa):
    check_expected(r, "max level", sb["max-level"], sa["max-level"], args.expect_max_level, dbfs)


def cmp_calibrations(r, args, sb, sa):
    cb, ca = sb["calibrations"], sa["calibrations"]
    same = keyed_diff(r, "input", cb["inputs"], ca["inputs"])
    same &= keyed_diff(r, "sensitivity calibration", cb["sensitivities"], ca["sensitivities"])
    gone, new = multiset_diff(cb["line_calibrations"], ca["line_calibrations"])
    for x in gone:
        r.diff("line calibration", short(x), "none")
        same = False
    for x in new:
        r.diff("line calibration", "none", short(x))
        same = False
    same &= keyed_diff(r, "mic library", cb["mics"], ca["mics"])
    if same:
        r.ok(
            f"calibrations: {len(ca['inputs'])} inputs (kind, mic, active curve), "
            f"{len(ca['sensitivities'])} sensitivity, {len(ca['line_calibrations'])} line, "
            f"{len(ca['mics'])} mics in the library"
        )


def cmp_rig_meters(r, args, sb, sa):
    rb, ra = sb["rig-meters"], sa["rig-meters"]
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


def cmp_monitor(r, args, sb, sa):
    check_equal(r, "monitor at start", sb["monitor-at-start"], sa["monitor-at-start"],
                lambda v: "on" if v else "off")


def cmp_resume(r, args, sb, sa):
    def text(v):
        # The run's attempts and an unwritten change say the start did not come back as
        # the stop left it, whatever the setting.
        extra = ""
        if v["progress"] != "idle":
            extra += f", {v['progress'].replace('_', ' ')}"
        if v["not_stored"] is not None:
            extra += f", not stored ({v['not_stored']})"
        if not v["on"]:
            return "off" + extra
        c = v["stream"]
        if c is None:
            return "on, nothing to resume" + extra
        ins = ",".join(str(i + 1) for i in c["input_channels"])
        return f"on, reopens inputs {ins} and {c['output_channels']} output(s)" + extra

    check_equal(r, "resume stream at start", sb["resume-stream-at-start"],
                sa["resume-stream-at-start"], text)


def cmp_network(r, args, sb, sa):
    def text(v):
        s = v["status"] + (f" port {v['port']}" if v["port"] is not None else "")
        return s + (f", key {v['fingerprint']}" if v["fingerprint"] else "")

    check_equal(r, "network", sb["network"], sa["network"], text)


def cmp_stream(r, args, sb, sa):
    if sb["stream"] == sa["stream"]:
        r.ok(f"stream {stream_text(sa['stream'])}")
    else:
        note = " (reopen the stream before compare)" if sa["stream"] is None else ""
        r.diff("stream", stream_text(sb["stream"]), stream_text(sa["stream"]), note)


def cmp_measurements(r, args, sb, sa):
    def named(ms):
        return [f"{m['name']} ({m['scope']} {m['kind']})" for m in ms]

    mb, ma = sb["measurements"], sa["measurements"]
    gone, new = multiset_diff(named(mb), named(ma))
    if gone or new:
        r.diff("measurements", len(mb), len(ma),
               (f", gone: {'; '.join(gone)}" if gone else "") + (f", new: {'; '.join(new)}" if new else ""))
    else:
        r.ok(f"measurements: {len(ma)}")


def cmp_running(r, args, sb, sa):
    run_b = sorted(m["name"] for m in sb["measurements"] if m["running"])
    run_a = sorted(m["name"] for m in sa["measurements"] if m["running"])
    if run_b == run_a:
        r.ok(f"running: {len(run_a)} ({', '.join(run_a) or 'none'})")
    else:
        gone, new = multiset_diff(run_b, run_a)
        r.diff("running measurements", len(run_b), len(run_a),
               (f", stopped: {', '.join(gone)}" if gone else "") + (f", started: {', '.join(new)}" if new else ""))


def cmp_traces(r, args, sb, sa):
    tb = [t["name"] for t in sb["traces"]]
    ta = [t["name"] for t in sa["traces"]]
    gone, new = multiset_diff(tb, ta)
    if gone or new:
        r.diff("traces", len(tb), len(ta),
               (f", gone: {', '.join(gone)}" if gone else "") + (f", new: {', '.join(new)}" if new else ""))
    else:
        r.ok(f"traces: {len(ta)}")


def read_cause(d):
    """Why the daemon did not read a file: `damaged`, or `other_version` with the version
    found and the one it reads."""
    if isinstance(d, dict) and "cause" not in d:
        # Without a cause a damaged file and one of another format version read alike, so a
        # new entry cannot be told expected or not.
        raise Shape(
            "an entry without `cause` (a daemon before PROTO 113, which does not say whether "
            "a file was damaged or of another format version); across the deploy that brings "
            "PROTO 113 pass --skip damaged-files to capture and compare"
        )
    t = need(d, "cause.type", STR)
    if t == "other_version":
        return {"type": t, "found": need(d, "cause.found", INT), "reads": need(d, "cause.reads", INT)}
    if t != "damaged":
        raise Shape(f"`cause.type` is {t!r}, not damaged or other_version")
    return {"type": t}


# The `--expect-*-format` flag that expects each kind's set-aside as another version.
EXPECT_FORMAT = {
    "rig_settings": ("--expect-rig-format", "expect_rig_format"),
    "calibrations": ("--expect-cal-format", "expect_cal_format"),
    "autosave": ("--expect-session-format", "expect_session_format"),
    "rig_logs": ("--expect-rig-logs-format", "expect_rig_logs_format"),
}


def cmp_damaged(r, args, sb, sa):
    new = [d for d in sa["damaged-files"] if d not in sb["damaged-files"]]
    for d in new:
        v = json.loads(d)
        cause = v["cause"]
        other = cause["type"] == "other_version"
        flag, attr = EXPECT_FORMAT.get(v["kind"], (None, None))
        expected = getattr(args, attr) if attr else None
        expected_here = other and expected is not None and cause["reads"] == expected
        if expected_here and v["set_aside_as"] is None:
            # Expected to be set aside, but left where it was: the daemon holds it and runs
            # without what it would have written there.
            r.diff(
                f"{v['kind']} {v['path']} of format {cause['found']} could not be set aside",
                "none",
                short(v["reason"], 200),
            )
            continue
        if expected_here:
            r.ok(
                f"{v['kind']} {v['path']} set aside as format {cause['found']}, this build "
                f"reads {cause['reads']} (expected by {flag} {expected})"
            )
            continue
        what = (
            "file of another format version the daemon set aside"
            if other
            else "damaged file the daemon reports"
        )
        # The reason first: it says what the start runs without (the max level), and the
        # line is cut at its end.
        shown = {"reason": v["reason"], **{k: x for k, x in v.items() if k != "reason"}}
        r.diff(what, "none", short(json.dumps(shown, separators=(",", ":"), ensure_ascii=False), 200))
    if not new:
        r.ok(f"no new damaged or other-version file reported by the daemon ({len(sa['damaged-files'])} listed)")


def cmp_autosave(r, args, sb, sa):
    b, a = sb["autosave"], sa["autosave"]
    same = True
    # Off for the run (its folder not out of the way), failing, or no longer on: the
    # session is not kept. Said whatever else the capture lacks.
    if a["type"] in ("off_this_run", "failed"):
        r.diff("autosave", b["type"], f"{a['type']} ({a['reason']})")
        same = False
    elif a["type"] == "off" and b["type"] != "off":
        r.diff("autosave", b["type"], "off")
        same = False
    if a.get("rig_logs_held") is None:
        r.not_checked("autosave", "rig logs", "after: `state dump`: no `autosave.rig_logs_held`")
        return
    # The rig meters' history not written this run (its folder not out of the way).
    if a["rig_logs_held"]:
        before = {None: "not stated", False: "written", True: "held"}[b.get("rig_logs_held")]
        r.diff("rig logs", before, "held this run")
        same = False
    if same:
        r.ok(f"autosave {a['type']}")


COMPARERS = {
    "max-level": cmp_max_level,
    "calibrations": cmp_calibrations,
    "rig-meters": cmp_rig_meters,
    "monitor-at-start": cmp_monitor,
    "resume-stream-at-start": cmp_resume,
    "network": cmp_network,
    "stream": cmp_stream,
    "measurements": cmp_measurements,
    "running": cmp_running,
    "traces": cmp_traces,
    "damaged-files": cmp_damaged,
    "autosave": cmp_autosave,
}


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
    ins = ",".join(str(i + 1) if isinstance(i, int) else str(i) for i in s["inputs"])
    return (f"open on {s['backend']} {s['input_device']} / {s['output_device']}, "
            f"inputs {ins}, {s['sample_rate_hz']} Hz")


def compare_disk(r, args, b, a):
    if args.no_files:
        for c in DISK_CHECKS:
            r.skipped(c, "--no-files")
        return
    if not b.get("files"):
        for c in DISK_CHECKS:
            r.not_checked(c, c, "the capture was taken with --no-files")
        return
    dirs_b = (b.get("config_dir"), b.get("data_dir"))
    dirs_a = (a.get("config_dir"), a.get("data_dir"))
    if dirs_b != dirs_a:
        r.diff("config and data directories", ", ".join(map(str, dirs_b)), ", ".join(map(str, dirs_a)))
    err = first_error(b, a, ["files"])
    if err or b.get("disk") is None or a.get("disk") is None:
        for c in DISK_CHECKS:
            r.not_checked(c, c, err or "not read")
        return
    db, da = b["disk"], a["disk"]

    def fmt_check(check, what, key, expected):
        err = first_error(b, a, [f"format:{key}"])
        if err:
            r.not_checked(check, what, err)
            return
        bv, av = db["formats"][key], da["formats"][key]
        if bv is None and av is None:
            if expected is None:
                r.ok(f"{what}: no file, before and after")
            else:
                r.diff(what, "no file", "no file", f" (expected format {expected}: there is no file to read it from)")
        elif bv is None and expected is None:
            # Nothing on disk at the capture had a format to change.
            r.ok(f"{what} {av} (no file at the capture)")
        else:
            check_expected(r, what, "no file" if bv is None else bv, "no file" if av is None else av, expected)

    fmt_check("session-format", "session format (autosave/session.json)", "autosave", args.expect_session_format)
    fmt_check("rig-logs-format", "rig logs format (rig-logs/logs.json)", "rig_logs", args.expect_rig_logs_format)
    fmt_check("rig-format", "rig.json format", "rig", args.expect_rig_format)
    fmt_check("cal-format", "calibrations.json format", "calibrations", args.expect_cal_format)

    compare_rig_logs(r, b, a)

    err = first_error(b, a, ["set-asides"])
    if err:
        r.not_checked("set-asides", "set-aside files", err)
        return
    new = [n for n in da["set_asides"] if n not in db["set_asides"]]
    for n in new:
        rel = n.split(":", 1)[1]
        if any(fnmatch.fnmatchcase(rel, g) or fnmatch.fnmatchcase(os.path.basename(rel), g) for g in args.allow_new):
            r.ok(f"new set-aside {n} (expected by --allow-new)")
        else:
            r.diff("set-aside file", "none", n)
    if not new:
        r.ok(
            "no new set-aside file (*.v<N>[-t], *.damaged[-t], *.unnamed-t, *.ended-t, *.unrestored, "
            f"*.set-aside-t, entries of *.damaged-files / *.unnamed-files / *.old-version-files; "
            f"{len(da['set_asides'])} there before and after)"
        )


def compare_rig_logs(r, b, a):
    err = first_error(b, a, ["rig-logs", "ac2", "daemon", "state", "state:measurements",
                             "state:rig-meters", "state:spl-logs"])
    if err:
        r.not_checked("rig-logs", "rig meter logs", err)
        return
    lb, la = b["disk"]["rig_logs"], a["disk"]["rig_logs"]
    sb, sa = b["state"], a["state"]
    running_b = {str(m["id"]) for m in sb["measurements"] if m["running"]}
    running_a = {str(m["id"]) for m in sa["measurements"] if m["running"]}
    meters = {**sb["rig-meters"], **sa["rig-meters"]}
    logged = set(sb["spl-logs"]) | set(sa["spl-logs"])
    # Across a restart a running meter's log goes on in a new run of the same file; with no
    # restart between the two snapshots the run in progress is the same one.
    new_daemon = restarted(b, a)
    ids = sorted(set(lb) | set(la) | set(meters), key=int)
    if not ids:
        r.ok("rig meter logs: no rig meter")
    for k in ids:
        m = meters.get(k)
        what = f"rig meter {k} ({m['name'] if m else 'not a rig meter'}) log"
        fb, fa = lb.get(k), la.get(k)
        if m is None:
            r.not_checked("rig-logs", what, "rig-logs/logs.json names it, but the daemon has no such rig meter")
            continue
        if fb is None and fa is None:
            if k in logged or m["kind"] == "spl":
                r.not_checked("rig-logs", what, "an SPL meter the daemon logs, but rig-logs/logs.json "
                              "names no file for it, before and after")
            else:
                r.ok(f"{what}: none (a {m['kind']} meter keeps no log)")
            continue
        if fb is None or fa is None:
            r.diff(f"{what} file", fb["file"] if fb else "none", fa["file"] if fa else "none")
            continue
        compare_one_log(r, what, fb, fa, k in running_b, k in running_a, new_daemon, True)
        if "bands" in fb or "bands" in fa:
            bb, ba = fb.get("bands"), fa.get("bands")
            bwhat = f"rig meter {k} ({m['name']}) band log"
            if bb is None or ba is None:
                r.diff(f"{bwhat} file", bb["file"] if bb else "none", ba["file"] if ba else "none")
            else:
                compare_one_log(r, bwhat, bb, ba, k in running_b, k in running_a, new_daemon, False)


def compare_one_log(r, what, fb, fa, ran, runs, new_daemon, with_run):
    """One log file: the same file, its header unchanged, rows only added (more across a
    restart of a meter that was running), and across a restart of a running meter a new run."""
    if fb["file"] != fa["file"]:
        r.diff(f"{what} file", fb["file"], fa["file"])
        return
    if fa.get("missing") or fb.get("missing"):
        r.diff(f"{what} file", "missing on disk" if fb.get("missing") else fb["file"],
               "missing on disk" if fa.get("missing") else fa["file"])
        return
    name = f"{what} {fa['file']}"
    bad = False
    if fb["format"] != fa["format"]:
        r.diff(f"{name} header", fb["format"], fa["format"])
        bad = True
    # A meter running at the capture logs rows until the stop flushes them; one that was not
    # adds none.
    if new_daemon and ran and fa["rows"] <= fb["rows"]:
        r.diff(f"{name} rows", fb["rows"], fa["rows"], " (expected more)")
        bad = True
    elif fa["rows"] < fb["rows"]:
        r.diff(f"{name} rows", fb["rows"], fa["rows"], " (fewer)")
        bad = True
    runs_text = ""
    if with_run:
        before_run = -1 if fb["highest_run"] is None else fb["highest_run"]
        after_run = -1 if fa["highest_run"] is None else fa["highest_run"]
        if new_daemon and runs:
            if after_run == before_run:
                r.diff(f"{name} run", run_name(before_run), run_name(after_run),
                       " (no new run on disk yet: rerun the compare in a few seconds; was the stream reopened?)")
                bad = True
            elif after_run < before_run:
                r.diff(f"{name} run", run_name(before_run), run_name(after_run), " (went back)")
                bad = True
        elif after_run != before_run:
            r.diff(f"{name} run", run_name(before_run), run_name(after_run),
                   " (expected unchanged: no restart, or the meter is not running)")
            bad = True
        runs_text = f", run {run_name(before_run)} → {run_name(after_run)}"
    if not bad:
        r.ok(f"{name}: rows {fb['rows']} → {fa['rows']}{runs_text}, {fb['size']} → {fa['size']} bytes")


def run_name(v):
    return "none" if v < 0 else str(v)


def load(path):
    try:
        snap = read_json(path)
    except (OSError, ValueError) as e:
        raise Unusable(f"{path}: {e}")
    if not isinstance(snap, dict) or snap.get("format") != FORMAT or snap.get("version") != VERSION:
        raise Unusable(f"{path}: not a deploy-check capture of version {VERSION} (capture again with this script)")
    return snap


def print_not_read(snap, skip):
    bad = 0
    for k, v in sorted(snap["errors"].items()):
        check = k.split(":", 1)[1] if k.startswith("state:") else k
        if check in skip:
            print(f"SKIPPED: {k} not read (--skip {check}): {v}")
            continue
        print(f"NOT READ: {k}: {v}")
        bad += 1
    return bad


def age_text(taken_at):
    try:
        t = datetime.datetime.fromisoformat(taken_at)
    except (TypeError, ValueError):
        return "age unknown"
    s = int((datetime.datetime.now(datetime.timezone.utc) - t).total_seconds())
    return f"{s // 3600} h {s % 3600 // 60} min ago" if s >= 3600 else f"{s // 60} min {s % 60} s ago"


def parser():
    config, data = default_dirs()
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
    p.add_argument("--force", action="store_true", help="capture: replace an existing capture file")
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
    p.add_argument("--expect-rig-logs-format", type=int, metavar="N", help="compare: rig-logs/logs.json format after the start is N")
    p.add_argument("--expect-max-level", type=float, metavar="DBFS", help="compare: the stored max level after the start")
    p.add_argument("--allow-new", action="append", default=[], metavar="GLOB",
                   help="compare: a new set-aside file matching GLOB (path in the config or data dir, or its name) is expected")
    p.add_argument("--skip", action="append", default=[], metavar="CHECK", choices=CHECKS,
                   help=f"a check expected not to be checkable: SKIPPED, not failed ({', '.join(CHECKS)})")
    return p


def run(argv):
    extra = []
    if "--" in argv:
        i = argv.index("--")
        argv, extra = argv[:i], argv[i + 1 :]
    p = parser()
    args = p.parse_args(argv)
    args.globals = []
    for flag, value in (("--remote", args.remote), ("--key-dir", args.key_dir), ("--timeout", args.timeout)):
        if value:
            args.globals += [flag, value]
    args.globals += checked_globals(extra)
    if args.action == "capture":
        compare_only = [args.expect_proto, args.expect_session_format, args.expect_rig_format,
                        args.expect_cal_format, args.expect_rig_logs_format, args.expect_max_level]
        if any(v is not None for v in compare_only) or args.allow_new:
            raise Unusable("--expect-* and --allow-new belong to compare")
        if os.path.exists(args.file) and not args.force:
            raise Unusable(f"{args.file} exists: a capture is not replaced without --force")
        snap = snapshot(args)
        tmp = args.file + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(snap, f, indent=1, sort_keys=True)
            f.write("\n")
        os.replace(tmp, args.file)
        st = snap.get("state") or {}
        disk = snap.get("disk") or {}
        print(f"captured {args.file}: PROTO {(snap.get('daemon') or {}).get('proto')}, "
              f"{len(st.get('measurements') or [])} measurements, {len(st.get('traces') or [])} traces, "
              f"{len(st.get('rig-meters') or {})} rig meters, {len(disk.get('rig_logs') or {})} rig meter logs"
              + ("" if snap["files"] else " (--no-files)"))
        return 1 if print_not_read(snap, args.skip) else 0
    if args.force:
        raise Unusable("--force belongs to capture")
    before = load(args.file)
    print(f"capture: {args.file}, taken {before.get('taken_at')} ({age_text(before.get('taken_at'))}), "
          f"by {before.get('ac2_version')}, daemon build {(before.get('daemon') or {}).get('build_id')}")
    after = snapshot(args)
    r = Report(set(args.skip))
    compare_daemon(r, args, before, after)
    compare_disk(r, args, before, after)
    c = r.counts
    warn = " (WARN: the daemon has not restarted since the capture)" if c["WARN"] else ""
    print(f"deploy-check: {c['ok']} ok, {c['DIFF']} DIFF, {c['NOT CHECKED']} NOT CHECKED, {c['SKIPPED']} SKIPPED{warn}")
    return 1 if r.failed() else 0


def main(argv):
    try:
        return run(argv)
    except Unusable as e:
        print(f"deploy-check: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
