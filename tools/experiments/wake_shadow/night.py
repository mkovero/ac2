"""Judge a night of wake-shadow rows: two hosts on one audio clock, host A minus host B per
second, as the module doc of crates/ac2d/src/wake_shadow.rs ("What a night must show")
sets out. Python 3 standard library only.

    python3 night.py HOST_A.txt HOST_B.txt [--stream OPEN_S ...]
    python3 night.py HOST.txt                  # one host's own series
    python3 night.py --selftest                # the committed fixtures and the decode rules

Input: journal lines, any prefix before `wake shadow, ...`; only `wake shadow, seconds:`
rows are read. A row names its line as `line N/OPEN_S`: the counter N starts again at every
stream open, so (OPEN_S, N) is the line's key. `--stream OPEN_S` keeps only the rows of the
stream opened at that Unix second (repeat it for the other host's stream).

Rules taken from the module doc:
- a minute cut short (its row ends with what cut it, `; ...`): its first and last seconds
  with a value are dropped (fewer blocks: a floor over fewer wakes is biased late); after a
  minute cut by a disagreement of wall time and frames, the next row's first second too;
- two rows of one key covering the same wall seconds (a wall clock stepped back): the later
  row's seconds are kept;
- `over` (more than 1 ms off the minute's median) stays out of every fit and counts as
  beyond both gates.

Per series the differences are detrended with one least-squares line per 10-minute piece
per pair of keys, once with the pieces on the wall's 10 minutes and once 5 minutes off; a
piece of under 120 paired seconds is not judged. (a) peak |residual| within 20 us, (b) no
run of 4 consecutive seconds beyond 40 us; each taken as the worse of the two placements.
"""

from __future__ import annotations

import argparse
import math
import pathlib
import re
import sys

HERE = pathlib.Path(__file__).resolve().parent
FIXTURES = HERE / "fixtures"

SERIES = ("floor", "stamp", "fit")
CANDIDATES = ("floor", "fit")
PIECE_S = 600
MIN_PIECE = 120
PEAK_US = 20.0
RUN_US = 40.0
RUN_S = 4
OVER = math.inf

ROW = re.compile(r"wake shadow, seconds: (\d+) line (\d+)/(\d+) in 0\.1 µs:(.*)$")


class Row:
    def __init__(self, first, line, opened, values, end):
        self.first = first
        self.key = (opened, line)
        self.values = values  # per series, 60 of float (us) / OVER / None
        self.end = end


def decode(text: str):
    """The seconds row in `text` (any prefix), or None."""
    m = ROW.search(text)
    if not m:
        return None
    first, line, opened, body = int(m[1]), int(m[2]), int(m[3]), m[4]
    body, _, end = body.partition(";")
    tok = body.split()
    values = []
    for name in SERIES:
        if not tok or tok[0] != name:
            raise ValueError(f"no {name} in: {text.strip()}")
        med, diffs, tok = tok[1], tok[2:62], tok[62:]
        if len(diffs) != 60:
            raise ValueError(f"short {name}: {text.strip()}")
        vals = []
        for d in diffs:
            if med == "-" or d == "-":
                vals.append(None)
            elif med == "over" or d == "over":
                vals.append(OVER)
            else:
                vals.append((int(med) + int(d)) / 10.0)
        values.append(vals)
    if tok:
        raise ValueError(f"trailing {tok[:3]}: {text.strip()}")
    return Row(first, line, opened, values, end.strip())


def read(lines, streams=None):
    """Per key, per Unix second: [floor, stamp, fit], with the cut-minute and duplicate
    rules applied; and the number of rows read."""
    table: dict = {}
    stepped: dict = {}
    n = 0
    for text in lines:
        row = decode(text)
        if row is None or (streams and row.key[0] not in streams):
            continue
        n += 1
        secs = table.setdefault(row.key, {})
        present = [k for k in range(60) if any(v[k] is not None for v in row.values)]
        drop = set()
        if row.end and present:
            drop |= {present[0], present[-1]}
        if stepped.get(row.key) and present:
            drop.add(present[0])
        stepped[row.key] = "disagree" in row.end
        for k in range(60):
            secs.pop(row.first + k, None)
            if k in present and k not in drop:
                secs[row.first + k] = [v[k] for v in row.values]
    return table, n


def fit_out(points, shift):
    """Residuals of `points` [(s, v)] after one line per 10-minute piece `shift` s off the
    wall's; and how many pieces were too short to judge."""
    pieces: dict = {}
    for s, v in points:
        pieces.setdefault((s + shift) // PIECE_S, []).append((s, v))
    out, short = [], 0
    for part in pieces.values():
        ok = [(s, v) for s, v in part if math.isfinite(v)]
        if len(ok) < MIN_PIECE:
            short += 1
            continue
        s0 = ok[0][0]
        n = len(ok)
        mx = sum(s - s0 for s, _ in ok) / n
        my = sum(v for _, v in ok) / n
        sxx = sum((s - s0 - mx) ** 2 for s, _ in ok)
        b = sum((s - s0 - mx) * (v - my) for s, v in ok) / sxx if sxx > 0 else 0.0
        a = my - b * mx
        out += [(s, v - a - b * (s - s0) if math.isfinite(v) else OVER) for s, v in part]
    return out, short


class Figures:
    def __init__(self):
        self.n = 0
        self.peak = 0.0
        self.beyond = 0
        self.run = 0
        self.short = 0

    def add(self, residuals, short):
        """One pair of keys' residuals, in any order."""
        self.short += short
        run, prev = 0, None
        for s, r in sorted(residuals):
            a = abs(r)
            self.n += 1
            self.peak = max(self.peak, a)
            self.beyond += a > PEAK_US
            run = (run + 1 if prev == s - 1 else 1) if a > RUN_US else 0
            self.run = max(self.run, run)
            prev = s

    def worse(self, o):
        w = Figures()
        w.n = max(self.n, o.n)
        w.peak = max(self.peak, o.peak)
        w.beyond = max(self.beyond, o.beyond)
        w.run = max(self.run, o.run)
        w.short = self.short + o.short
        return w

    def verdict(self):
        """'holds', 'fails (a)', 'fails (b)', 'fails (a) (b)' or 'not judged'."""
        if self.n == 0:
            return "not judged"
        fails = [x for x, bad in (("(a)", self.peak > PEAK_US), ("(b)", self.run >= RUN_S)) if bad]
        return "fails " + " ".join(fails) if fails else "holds"


def us(v):
    return "over 1 ms" if math.isinf(v) else f"{v:.1f} us"


def judge(groups):
    """`groups`: per series, a list of [(s, v)] per pair of keys. Per series: (on, off,
    worse) figures."""
    result = {}
    for name in SERIES:
        placed = []
        for shift in (0, PIECE_S // 2):
            f = Figures()
            for points in groups[name]:
                f.add(*fit_out(points, shift))
            placed.append(f)
        result[name] = (placed[0], placed[1], placed[0].worse(placed[1]))
    return result


def report(result, out, label="acceptance"):
    for name in SERIES:
        on, off, w = result[name]
        share = w.beyond / w.n if w.n else 0.0
        out.append(
            f"{name}: {w.verdict()}; peak {us(w.peak)} (on {us(on.peak)}, off {us(off.peak)}), "
            f"beyond ±{PEAK_US:.0f} us {100 * share:.1f}% of {w.n} s, longest run beyond "
            f"±{RUN_US:.0f} us {w.run} s (on {on.run}, off {off.run}); pieces not judged "
            f"(under {MIN_PIECE} s): on {on.short}, off {off.short}"
        )
    stamp = result["stamp"][2].verdict()
    held = [c for c in CANDIDATES if result[c][2].verdict() == "holds"]
    if stamp.startswith("fails") and held:
        verb = "holds" if len(held) == 1 else "hold"
        out.append(
            f"{label}: worth building: {' and '.join(held)} {verb} (a) and (b) while today's "
            f"stamp {stamp}"
        )
    elif stamp == "holds":
        out.append(f"{label}: not worth building: today's stamp holds (a) and (b) itself")
    elif stamp == "not judged":
        out.append(f"{label}: not decided: the stamp has no judged seconds")
    else:
        out.append(
            f"{label}: not worth building: no candidate holds both (a) and (b); the stamp "
            f"{stamp}, so it carries the measured spread as its uncertainty"
        )


def present(table):
    return sum(len(v) for v in table.values())


def hours(seconds):
    hs = sorted({s // 3600 for s in seconds})
    return f"{len(hs)}" + (f" (from {hs[0] * 3600} to {(hs[-1] + 1) * 3600})" if hs else "")


def pair(a, b):
    """Report lines for host A minus host B, and the figures."""
    groups = {name: [] for name in SERIES}
    paired, pairs = set(), 0
    for ka, sa in sorted(a.items()):
        for kb, sb in sorted(b.items()):
            common = sorted(set(sa) & set(sb))
            if not common:
                continue
            pairs += 1
            for i, name in enumerate(SERIES):
                pts = []
                for s in common:
                    x, y = sa[s][i], sb[s][i]
                    if x is None or y is None:
                        continue
                    pts.append((s, OVER if math.isinf(x) or math.isinf(y) else x - y))
                    paired.add((ka, kb, s))
                groups[name].append(pts)
    out = [
        f"coverage: {len(paired)} s paired; present {present(a)} s on host A, {present(b)} s on "
        f"host B; {pairs} line pairs; hours covered {hours(s for *_, s in paired)}",
        f"lines (open second, counter): host A {sorted(a)}, host B {sorted(b)}",
    ]
    result = judge(groups)
    report(result, out)
    return out, result, pairs


def alone(t):
    groups = {name: [] for name in SERIES}
    for _, secs in sorted(t.items()):
        for i, name in enumerate(SERIES):
            groups[name].append([(s, v[i]) for s, v in sorted(secs.items()) if v[i] is not None])
    out = [
        f"coverage: {present(t)} s present; {len(t)} lines {sorted(t)}; hours covered "
        f"{hours(s for secs in t.values() for s in secs)}"
    ]
    result = judge(groups)
    # The rule is on the difference of two hosts; one host's own figures only say which
    # series already fails before any difference is taken.
    report(result, out, "one host alone (the rule needs two)")
    return out, result


def load(path, streams):
    with open(path, encoding="utf-8") as f:
        return read(f, streams)


def selftest():
    def row(first, line, opened, vals, end=""):
        body = " ".join(f"{name} 0 " + " ".join(vals) for name in SERIES)
        return f"x y: wake shadow, seconds: {first} line {line}/{opened} in 0.1 µs: {body}{end}"

    # A cut minute loses its first and last seconds; the row after a disagreement its
    # first; a later row of one key replaces the seconds an earlier one covered; `over`
    # is kept as beyond every gate; other lines and other streams are ignored.
    ten = ["5"] * 10 + ["-"] * 50
    lines = [
        "unrelated line",
        row(60, 1, 7, ten, "; stream stopped"),
        row(120, 1, 7, ["over"] + ["1"] * 59, "; wall time and frame count disagree by -30 s"),
        row(120, 1, 7, ["2"] * 60),
        row(120, 1, 9, ["3"] * 60),
    ]
    t, n = read(lines, {7})
    assert n == 3, n
    secs = t[(7, 1)]
    assert sorted(s for s in secs if s < 120) == list(range(61, 69)), sorted(secs)
    assert 120 not in secs and secs[121] == [0.2] * 3, secs.get(121)
    assert len([s for s in secs if s >= 120]) == 59
    t, _ = read([row(0, 2, 5, ["over"] + ["0"] * 59)])
    assert t[(5, 2)][0] == [OVER] * 3
    f = Figures()
    f.add(*fit_out([(s, 0.0) for s in range(130)] + [(130, OVER)], 0))
    assert f.peak == OVER and f.verdict() == "fails (a)", vars(f)

    a, _ = load(FIXTURES / "host_a.txt", None)
    b, _ = load(FIXTURES / "host_b.txt", None)
    out, result, pairs = pair(a, b)
    print("host A minus host B (fixtures):")
    print("\n".join("  " + x for x in out))
    verdicts = {name: result[name][2].verdict() for name in SERIES}
    assert verdicts == {"floor": "holds", "stamp": "fails (a) (b)", "fit": "holds"}, verdicts
    assert pairs == 2, pairs
    assert len(a) == 2 and len(b) == 1, (sorted(a), sorted(b))
    assert out[-1].startswith("acceptance: worth building: floor and fit hold"), out[-1]
    for name in ("floor", "fit"):
        on, off, _ = result[name]
        # Host A's first line ends 30 s into a piece on the wall's 10 minutes.
        assert on.short >= 1, (name, vars(on), vars(off))
    for host, t, want in (
        ("A", a, {"floor": "holds", "stamp": "fails (a) (b)", "fit": "holds"}),
        ("B", b, {"floor": "holds", "stamp": "holds", "fit": "holds"}),
    ):
        out, result = alone(t)
        print(f"host {host} alone (fixtures):")
        print("\n".join("  " + x for x in out))
        got = {name: result[name][2].verdict() for name in SERIES}
        assert got == want, (host, got)
    print("selftest: ok")


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("files", nargs="*", help="host A's journal lines [host B's]")
    p.add_argument("--stream", type=int, action="append", metavar="OPEN_S",
                   help="keep only the stream opened at this Unix second (repeatable)")
    p.add_argument("--selftest", action="store_true", help="judge the committed fixtures")
    args = p.parse_args(argv)
    if args.selftest:
        selftest()
        return 0
    streams = set(args.stream) if args.stream else None
    if len(args.files) == 1:
        t, n = load(args.files[0], streams)
        out, _ = alone(t)
        print(f"{args.files[0]}: {n} seconds rows")
    elif len(args.files) == 2:
        a, na = load(args.files[0], streams)
        b, nb = load(args.files[1], streams)
        out, _, _ = pair(a, b)
        print(f"host A {args.files[0]}: {na} seconds rows; host B {args.files[1]}: {nb}")
    else:
        p.error("one or two files")
    print("\n".join(out))
    return 0


if __name__ == "__main__":
    sys.exit(main())
