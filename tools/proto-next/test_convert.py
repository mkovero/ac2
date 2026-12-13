"""Checks of convert.py: `python3 -I tools/proto-next/test_convert.py`.

`samples/old` holds a file of every format the converter converts, as the 105 daemon wrote
them (a raw-capture sidecar as the 106 daemon wrote it); `samples/new` what the converter
makes of them, which the 111 daemon loads whole (`crates/ac2d/tests/it/converted.rs`).
"""

import contextlib
import io
import json
import os
import shutil
import sys
import tempfile
import unittest
from unittest import mock

try:
    import fcntl
except ImportError:
    fcntl = None

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import convert  # noqa: E402

# The daemon's runtime directory, this run's own: a daemon of this user running on this
# machine is not the one the tests stand in for.
RUNTIME = tempfile.TemporaryDirectory()
os.environ["AC2_RUNTIME_DIR"] = RUNTIME.name

OLD = os.path.join(HERE, "samples", "old")
NEW = os.path.join(HERE, "samples", "new")
FILES = [
    "rig.json",
    "calibrations.json",
    "plans/Hall.json",
    "authorized_clients",
    "recordings/take.ac2rec.json",
    "recordings/local.ac2rec.json",
]


def args(d):
    return [
        "--rig", os.path.join(d, "rig.json"),
        "--cal", os.path.join(d, "calibrations.json"),
        "--plans", os.path.join(d, "plans"),
        "--auth", os.path.join(d, "authorized_clients"),
        "--recordings", os.path.join(d, "recordings"),
    ]


def kept(f):
    """Where the converter keeps the original of sample file `f`."""
    if f == "rig.json":
        return f + ".pre111"
    return f + (".pre116" if f.endswith(".ac2rec.json") else ".pre106")


def read(p):
    with open(p, "rb") as f:
        return f.read()


def same(a, b):
    """Equal as the daemon reads them: JSON by value, the key list by text."""
    if a.endswith(".json"):
        return json.loads(read(a)) == json.loads(read(b))
    return read(a) == read(b)


def listing(d):
    return sorted(
        os.path.relpath(os.path.join(r, n), d) for r, _, ns in os.walk(d) for n in ns
    )


class Samples(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = os.path.join(self.tmp.name, "host")
        shutil.copytree(OLD, self.d)
        os.chmod(os.path.join(self.d, "authorized_clients"), 0o600)

    def tearDown(self):
        self.tmp.cleanup()

    def test_every_format_converts_to_the_new_shape(self):
        self.assertEqual(convert.main(args(self.d)), 0)
        for f in FILES:
            self.assertTrue(same(os.path.join(self.d, f), os.path.join(NEW, f)), f)
            self.assertEqual(read(os.path.join(self.d, kept(f))), read(os.path.join(OLD, f)), f)

    def test_a_second_run_changes_nothing(self):
        self.assertEqual(convert.main(args(self.d)), 0)
        before = {f: read(os.path.join(self.d, f)) for f in listing(self.d)}
        self.assertEqual(convert.main(args(self.d)), 0)
        self.assertEqual(listing(self.d), sorted(before))
        for f, b in before.items():
            self.assertEqual(read(os.path.join(self.d, f)), b, f)

    def test_the_new_shapes_are_left_alone(self):
        for f, conv in [
            ("rig.json", convert.convert_rig),
            ("calibrations.json", convert.convert_cal),
            ("plans/Hall.json", convert.convert_plan),
            ("recordings/take.ac2rec.json", convert.convert_sidecar),
        ]:
            with open(os.path.join(NEW, f), encoding="utf-8") as fh:
                self.assertIsNone(conv(json.load(fh)), f)
        with open(os.path.join(NEW, "authorized_clients"), encoding="utf-8") as fh:
            self.assertIsNone(convert.convert_auth(fh.read()))

    def test_modes_are_kept_and_the_key_list_is_the_owners_alone(self):
        rig = os.path.join(self.d, "rig.json")
        os.chmod(rig, 0o640)
        os.chmod(os.path.join(self.d, "authorized_clients"), 0o644)
        self.assertEqual(convert.main(args(self.d)), 0)
        mode = lambda f: os.stat(os.path.join(self.d, f)).st_mode & 0o777  # noqa: E731
        self.assertEqual(mode("rig.json"), 0o640)
        self.assertEqual(mode("rig.json.pre111"), 0o640)
        self.assertEqual(mode("authorized_clients"), 0o600)
        self.assertEqual(mode("authorized_clients.pre106"), 0o600)
        take = "recordings/take.ac2rec.json"
        self.assertEqual(mode(kept(take)), mode(take))

    @unittest.skipUnless(hasattr(os, "geteuid"), "no file owners")
    def test_a_file_of_another_user_is_refused_untouched(self):
        other = os.geteuid() + 1
        with mock.patch.object(convert.os, "geteuid", return_value=other):
            self.assertEqual(convert.main(args(self.d)), 1)
        self.assertEqual(listing(self.d), listing(OLD))
        for f in FILES:
            self.assertEqual(read(os.path.join(self.d, f)), read(os.path.join(OLD, f)), f)

    def test_another_format_is_refused_untouched(self):
        p = os.path.join(self.d, "calibrations.json")
        with mock.patch("sys.stderr"):
            self.assertEqual(convert.main(["--rig", p]), 1)
        self.assertEqual(read(p), read(os.path.join(OLD, "calibrations.json")))
        self.assertFalse(os.path.exists(p + ".pre106"))


def sidecar():
    with open(os.path.join(OLD, "recordings", "take.ac2rec.json"), encoding="utf-8") as f:
        return json.load(f)


class Sidecars(unittest.TestCase):
    def test_each_remote_channel_is_placed_exactly_from_the_first_frame(self):
        new = convert.convert_sidecar(sidecar())
        self.assertEqual(new["version"], 7)
        self.assertEqual(
            new["remote_timing"],
            [
                {"channel": 1, "frame": 0, "stream_sample": 1000, "placed": {"type": "exact"}},
                {"channel": 3, "frame": 0, "stream_sample": 1000, "placed": {"type": "exact"}},
            ],
        )

    def test_a_recording_without_frames_has_no_placement(self):
        doc = sidecar()
        doc["end"]["frames"] = 0
        self.assertEqual(convert.convert_sidecar(doc)["remote_timing"], [])

    def test_an_unfinished_recording_keeps_its_placements_for_recovery_to_trim(self):
        doc = sidecar()
        doc["end"] = None
        self.assertEqual(len(convert.convert_sidecar(doc)["remote_timing"]), 2)

    def test_a_107_capture_gains_the_generator_stamps_alone(self):
        with open(os.path.join(NEW, "recordings", "take.ac2rec.json"), encoding="utf-8") as f:
            new = json.load(f)
        old = json.loads(json.dumps(new))
        old["version"] = 5
        del old["initial"]["generator"]["rev"]
        del old["initial"]["generator"]["lease"]
        self.assertEqual(convert.convert_sidecar(old), new)

    def test_each_recorded_generator_change_is_stamped(self):
        doc = sidecar()
        g = dict(doc["initial"]["generator"])
        doc["timeline"] = [
            {"at_sample": 1, "frame": 0, "wall_ns": "1", "change": {"type": "generator", "value": g}},
            {"at_sample": 2, "frame": 1, "wall_ns": "2", "change": {"type": "inputs", "value": []}},
        ]
        new = convert.convert_sidecar(doc)
        self.assertEqual(new["timeline"][0]["change"]["value"], {**g, "rev": 0, "lease": None})
        self.assertEqual(new["timeline"][1], doc["timeline"][1])

    def test_a_version_6_capture_gains_the_version_number_alone(self):
        with open(os.path.join(NEW, "recordings", "take.ac2rec.json"), encoding="utf-8") as f:
            new = json.load(f)
        old = json.loads(json.dumps(new))
        old["version"] = 6
        self.assertEqual(convert.convert_sidecar(old), new)

    def test_a_version_7_capture_is_current(self):
        with open(os.path.join(NEW, "recordings", "take.ac2rec.json"), encoding="utf-8") as f:
            self.assertIsNone(convert.convert_sidecar(json.load(f)))

    def test_a_105_capture_is_refused_saying_to_keep_the_wav(self):
        doc = sidecar()
        doc["version"] = 3
        with self.assertRaisesRegex(ValueError, "keep the WAV"):
            convert.convert_sidecar(doc)

    def test_only_sidecars_are_taken_from_a_recording_directory(self):
        with tempfile.TemporaryDirectory() as d:
            shutil.copy(os.path.join(OLD, "recordings", "take.ac2rec.json"), d)
            for n in [
                "take.wav",
                ".gone.ac2rec.json.deleting",
                "notes.json",
                "older.ac2rec.json.pre108",
            ]:
                with open(os.path.join(d, n), "w") as f:
                    f.write("not a sidecar\n")
            self.assertEqual(convert.main(["--recordings", d]), 0)
            self.assertEqual(read(os.path.join(d, "take.wav")), b"not a sidecar\n")
            self.assertEqual(
                sorted(os.listdir(d)),
                sorted([
                    ".gone.ac2rec.json.deleting", "notes.json", "older.ac2rec.json.pre108",
                    "take.ac2rec.json", "take.ac2rec.json.pre116", "take.wav",
                ]),
            )


class Lock(unittest.TestCase):
    """The daemon's lock, held through the run: a daemon running meanwhile rewrites its
    files, and a conversion then would be written over."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.plans = os.path.join(self.tmp.name, "plans")
        shutil.copytree(os.path.join(OLD, "plans"), self.plans)
        self.plan = os.path.join(self.plans, "Hall.json")

    def tearDown(self):
        self.tmp.cleanup()

    @unittest.skipIf(fcntl is None, "no flock")
    def test_nothing_is_converted_while_a_daemon_holds_its_lock(self):
        lock = os.path.join(RUNTIME.name, "ac2d.lock")
        with open(lock, "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with mock.patch("sys.stderr"):
                self.assertEqual(convert.main(["--plans", self.plans]), 1)
            self.assertEqual(read(self.plan), read(os.path.join(OLD, "plans/Hall.json")))
            self.assertFalse(os.path.exists(self.plan + ".pre106"))
        # Released (the daemon stopped): the run goes ahead.
        self.assertEqual(convert.main(["--plans", self.plans]), 0)
        os.unlink(lock)

    @unittest.skipIf(fcntl is None, "no flock")
    def test_without_a_lock_file_one_is_made_and_held_through_the_run(self):
        run = os.path.join(RUNTIME.name, "after-reboot", "ac2")
        lock = os.path.join(run, "ac2d.lock")
        seen = []
        write_beside = convert.write_beside

        def held(*a):
            with open(lock, "rb") as f:
                try:
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    seen.append(False)
                except BlockingIOError:
                    seen.append(True)
            return write_beside(*a)

        with mock.patch.dict(os.environ, {"AC2_RUNTIME_DIR": run}):
            with mock.patch.object(convert, "write_beside", held):
                self.assertEqual(convert.main(["--plans", self.plans]), 0)
        self.assertEqual(seen, [True])
        self.assertEqual(os.stat(run).st_mode & 0o777, 0o700)

    @unittest.skipIf(fcntl is None, "no flock")
    def test_a_runtime_directory_of_another_user_is_refused(self):
        run = os.path.join(RUNTIME.name, "foreign")
        os.makedirs(run, mode=0o700)
        with mock.patch.dict(os.environ, {"AC2_RUNTIME_DIR": run}):
            with mock.patch.object(convert.os, "geteuid", lambda: os.getuid() + 1):
                with mock.patch("sys.stderr"):
                    self.assertEqual(convert.main(["--plans", self.plans]), 1)
        self.assertEqual(os.listdir(run), [])
        self.assertEqual(read(self.plan), read(os.path.join(OLD, "plans/Hall.json")))

    @unittest.skipIf(fcntl is None, "no flock")
    def test_a_runtime_directory_or_lock_that_is_a_link_is_refused(self):
        elsewhere = os.path.join(RUNTIME.name, "elsewhere")
        os.makedirs(elsewhere, mode=0o700)
        link = os.path.join(RUNTIME.name, "linked-run")
        os.symlink(elsewhere, link)
        with mock.patch.dict(os.environ, {"AC2_RUNTIME_DIR": link}):
            with mock.patch("sys.stderr"):
                self.assertEqual(convert.main(["--plans", self.plans]), 1)
        self.assertEqual(os.listdir(elsewhere), [])

        run = os.path.join(RUNTIME.name, "planted")
        os.makedirs(run, mode=0o700)
        target = os.path.join(elsewhere, "made-through-the-link")
        os.symlink(target, os.path.join(run, "ac2d.lock"))
        with mock.patch.dict(os.environ, {"AC2_RUNTIME_DIR": run}):
            with mock.patch("sys.stderr"):
                self.assertEqual(convert.main(["--plans", self.plans]), 1)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(read(self.plan), read(os.path.join(OLD, "plans/Hall.json")))

    @unittest.skipIf(fcntl is None, "no flock")
    def test_the_lock_is_taken_before_the_plans_are_listed(self):
        lock = os.path.join(RUNTIME.name, "ac2d.lock")
        seen = []
        listdir = os.listdir

        def listed(d):
            with open(lock, "rb") as f:
                try:
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    seen.append(False)
                except BlockingIOError:
                    seen.append(True)
            return listdir(d)

        with mock.patch.object(convert.os, "listdir", listed):
            self.assertEqual(convert.main(["--plans", self.plans]), 0)
        self.assertEqual(seen, [True])
        os.unlink(lock)

    def test_the_runtime_directory_falls_back_as_the_daemons_does(self):
        clear = {"AC2_RUNTIME_DIR": "", "XDG_RUNTIME_DIR": "", "USER": "meter"}
        with mock.patch.dict(os.environ, clear):
            os.environ.pop("TMPDIR", None)
            self.assertEqual(convert.runtime_dir(), "/tmp/ac2-meter")
            os.environ["TMPDIR"] = "/var/tmp/x"
            self.assertEqual(convert.runtime_dir(), "/var/tmp/x/ac2-meter")


class Directories(unittest.TestCase):
    """A directory argument that names no file of a kind this converts is a failed run: in a
    deploy it is a wrong path, and the real files would be left for the new daemon to set
    aside."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = os.path.join(self.tmp.name, "host")
        shutil.copytree(OLD, self.d)
        os.chmod(os.path.join(self.d, "authorized_clients"), 0o600)

    def tearDown(self):
        self.tmp.cleanup()

    def run_main(self, argv):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = convert.main(argv)
        return code, out.getvalue(), err.getvalue()

    def test_an_empty_directory_is_nothing_to_convert(self):
        empty = os.path.join(self.tmp.name, "empty")
        os.mkdir(empty)
        code, _, err = self.run_main(["--plans", empty])
        self.assertEqual(code, 1)
        self.assertIn(f"{empty}: nothing to convert", err)

    def test_an_empty_plan_directory_fails_and_the_rest_converts(self):
        empty = os.path.join(self.tmp.name, "empty")
        os.mkdir(empty)
        rig = os.path.join(self.d, "rig.json")
        code, out, err = self.run_main(["--rig", rig, "--plans", empty])
        self.assertEqual(code, 1)
        self.assertIn(f"{empty}: nothing to convert", err)
        self.assertIn(f"{rig}: converted", out)
        self.assertTrue(same(rig, os.path.join(NEW, "rig.json")))

    def test_a_second_run_finds_every_file_already_converted(self):
        self.assertEqual(self.run_main(args(self.d))[0], 0)
        code, out, err = self.run_main(args(self.d))
        self.assertEqual(code, 0, err)
        self.assertIn(f"{os.path.join(self.d, 'plans')}: 1 already converted", out)
        self.assertNotIn("nothing to convert", err)


def new_rig():
    with open(os.path.join(NEW, "rig.json"), encoding="utf-8") as fh:
        return json.load(fh)


def without_display(node):
    """`node` with no pane keeping its display switches, as before 15."""
    if isinstance(node, dict):
        pane = "chrome" in node and "content" in node
        return {
            k: without_display(v)
            for k, v in node.items()
            if not (pane and k in ("sweep_reference", "sweep_peaks", "min_max", "display"))
        }
    if isinstance(node, list):
        return [without_display(v) for v in node]
    return node


def without_freq(node):
    """`node` with no pane keeping a frequency axis, as before 16."""
    if isinstance(node, dict):
        out = {k: without_freq(v) for k, v in node.items()}
        if "chrome" in out and "content" in out and isinstance(out.get("display"), dict):
            out["display"] = {k: v for k, v in out["display"].items() if k != "freq_hz"}
        return out
    if isinstance(node, list):
        return [without_freq(v) for v in node]
    return node


def rig_16(new):
    """`new` as a 110 daemon wrote it: no meter keeps whether it is shown."""
    v16 = dict(new)
    v16["meters"] = [{k: v for k, v in m.items() if k != "visible"} for m in new["meters"]]
    v16["version"] = 16
    return v16


def rig_15(new):
    """`new` as a 109 daemon wrote it: no pane keeps a frequency axis."""
    v15 = rig_16(new)
    v15["meters"] = without_freq(v15["meters"])
    v15["version"] = 15
    return v15


def rig_14(new):
    """`new` as a 108 daemon wrote it: no pane keeps its display switches."""
    v14 = rig_16(new)
    v14["meters"] = without_display(v14["meters"])
    v14["version"] = 14
    return v14


def rig_13(new):
    """`new` as a 107 daemon wrote it: no meter keeps a stimulus, nor a pane its display
    switches."""
    v13 = rig_14(new)
    v13["meters"] = [
        {**m, "config": {k: v for k, v in m["config"].items() if k != "stimulus"}}
        for m in v13["meters"]
    ]
    v13["version"] = 13
    return v13


def panes(node):
    """Every pane layout under `node`."""
    if isinstance(node, dict):
        here = [node] if "chrome" in node and "content" in node else []
        return here + [p for v in node.values() for p in panes(v)]
    if isinstance(node, list):
        return [p for v in node for p in panes(v)]
    return []


class Rig12(unittest.TestCase):
    def test_a_106_rig_file_gains_the_sacn_section_and_the_meters_stimulus_alone(self):
        new = new_rig()
        v12 = {k: v for k, v in rig_13(new).items() if k != "sacn_target"}
        v12["version"] = 12
        self.assertEqual(convert.convert_rig(v12), new)

    def test_a_107_rig_file_gains_the_meters_stimulus_alone(self):
        new = new_rig()
        v13 = rig_13(new)
        self.assertTrue(v13["meters"])
        self.assertEqual(convert.convert_rig(v13), new)

    def test_a_108_rig_file_gains_the_display_switches_alone(self):
        new = new_rig()
        v14 = rig_14(new)
        self.assertTrue(panes(v14["meters"]))
        self.assertEqual(convert.convert_rig(v14), new)

    def test_a_109_rig_file_gains_the_frequency_axes_alone(self):
        new = new_rig()
        v15 = rig_15(new)
        self.assertTrue(panes(v15["meters"]))
        self.assertNotIn("freq_hz", json.dumps(v15))
        self.assertEqual(convert.convert_rig(v15), new)
        for p in panes(new["meters"]):
            self.assertIn("freq_hz", p["display"])
            self.assertIsNone(p["display"]["freq_hz"])

    def test_a_110_rig_file_gains_the_meters_shown_alone(self):
        new = new_rig()
        v16 = rig_16(new)
        self.assertTrue(v16["meters"])
        self.assertNotIn("visible", json.dumps(v16))
        self.assertEqual(convert.convert_rig(v16), new)
        for m in new["meters"]:
            self.assertIs(m["visible"], True)

    def test_a_split_spectrum_pane_shows_the_curve_and_the_input_is_left_as_it_was(self):
        new = new_rig()
        v14 = rig_14(new)
        for p in panes(v14["meters"]):
            p["spectrum_view"] = "spectrum_spectrograph"
        before = json.dumps(v14, sort_keys=True)
        out = convert.convert_rig(v14)
        self.assertEqual(json.dumps(v14, sort_keys=True), before)
        self.assertEqual(out["version"], 20)
        for p in panes(out["meters"]):
            self.assertEqual(p["spectrum_view"], "spectrum")
            self.assertIs(p["sweep_reference"], True)
            self.assertIs(p["sweep_peaks"], False)
            self.assertIs(p["min_max"], False)
            self.assertEqual(p["display"], {**convert.PANE_DISPLAY, "freq_hz": None})
        # Every other view is left as it is.
        self.assertIn("spectrograph_3d", [p["spectrum_view"] for p in panes(new["meters"])])

    def test_a_rig_file_without_meters_steps_its_version_alone(self):
        for version in (14, 15, 16, 17):
            doc = {"format": convert.RIG_FORMAT, "version": version, "peers": []}
            self.assertEqual(
                convert.convert_rig(doc),
                {**doc, "version": 20, "resume_at_start": False, "resume_stream": None, "output_links": []},
            )

    def test_a_stored_stream_comes_over_with_every_output_enabled(self):
        doc = {
            "format": convert.RIG_FORMAT,
            "version": 19,
            "monitor_stream": {"output_channels": 3},
            "resume_stream": {"output_channels": True},
        }
        out = convert.convert_rig(doc)
        self.assertEqual(out["version"], 20)
        self.assertEqual(out["monitor_stream"]["enabled_outputs"], [0, 1, 2])
        self.assertEqual(out["output_links"], [])
        # Not a count (as the daemon reads it): left as it is, for the daemon to report.
        self.assertEqual(out["resume_stream"], {"output_channels": True})
        doc["monitor_stream"] = {"input_channels": [0]}
        self.assertEqual(convert.convert_rig(doc)["monitor_stream"], {"input_channels": [0]})

    def test_another_version_is_refused(self):
        with self.assertRaisesRegex(ValueError, "reads 11 to 20"):
            convert.convert_rig({"format": convert.RIG_FORMAT, "version": 10})
        with self.assertRaises(ValueError):
            convert.convert_rig({"format": convert.RIG_FORMAT, "version": 21})


class Backups(unittest.TestCase):
    def test_an_earlier_backup_is_never_written_over(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "authorized_clients")
            with open(p, "w") as f:
                f.write("laptop KEY1\n")
            with open(p + ".pre106", "w") as f:
                f.write("the first run's original\n")
            convert.rewrite_auth(p, None)
            with open(p + ".pre106") as f:
                self.assertEqual(f.read(), "the first run's original\n")
            with open(p + ".pre106.1") as f:
                self.assertEqual(f.read(), "laptop KEY1\n")
            self.assertEqual(os.stat(p + ".pre106.1").st_mode & 0o777, 0o600)
            with open(p) as f:
                self.assertEqual(f.read(), "laptop KEY1 operator\n")


if __name__ == "__main__":
    unittest.main(buffer=True)
