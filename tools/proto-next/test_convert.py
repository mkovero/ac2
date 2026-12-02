"""Checks of convert.py: `python3 -I tools/proto-next/test_convert.py`.

`samples/old` holds a file of every format the converter converts, as the 105 daemon wrote
them (a raw-capture sidecar as the 106 daemon wrote it; the logs: as a 111, 112 or 113 daemon
wrote them, one row of every clock they knew); `samples/new` what the converter makes of
them, which the 114 daemon loads
whole and whose logs it continues (`crates/ac2d/tests/it/converted.rs`, which also writes
both logs from this build's format code).
"""

import contextlib
import errno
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
LOGS = ["logs/spl/1-1.csv", "logs/spl/1-1.bands.csv"]


def args(d):
    return [
        "--rig", os.path.join(d, "rig.json"),
        "--cal", os.path.join(d, "calibrations.json"),
        "--plans", os.path.join(d, "plans"),
        "--auth", os.path.join(d, "authorized_clients"),
        "--recordings", os.path.join(d, "recordings"),
        "--logs", os.path.join(d, "logs"),
    ]


def kept(f):
    """Where the converter keeps the original of sample file `f`."""
    if f == "rig.json":
        return f + ".pre111"
    return f + (".pre108" if f.endswith(".ac2rec.json") else ".pre106")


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
        for f in LOGS:
            p = os.path.join(self.d, f)
            self.assertEqual(read(p), read(os.path.join(NEW, f)), f)
            backups = log_backups(p)
            self.assertEqual(len(backups), 1, f)
            self.assertEqual(read(backups[0]), read(os.path.join(OLD, f)), f)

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
        self.assertEqual(new["version"], 6)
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
                    "take.ac2rec.json", "take.ac2rec.json.pre108", "take.wav",
                ]),
            )


def log_backups(p):
    d, name = os.path.split(p)
    return sorted(os.path.join(d, n) for n in os.listdir(d) if n.startswith(name + ".v"))


def set_aside_shaped(name):
    """The daemon's `ac2_paths::is_set_aside`: `<name>.<damaged|v<N>>-<digits>[-<digits>]`,
    the names its autosave keeps where it deletes files it does not name."""
    tail = name.rsplit(".", 1)[-1]
    tag, _, stamp = tail.partition("-")
    t, _, n = stamp.partition("-")
    digits = lambda x: x.isdigit() and x.isascii()  # noqa: E731
    tag_ok = tag == "damaged" or (tag.startswith("v") and digits(tag[1:]))
    return tag_ok and digits(t) and (n == "" or digits(n))


class Logs(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.d = os.path.join(self.tmp.name, "logs")
        shutil.copytree(os.path.join(OLD, "logs"), self.d)
        self.spl = os.path.join(self.d, "spl", "1-1.csv")

    def tearDown(self):
        self.tmp.cleanup()

    def test_backups_are_named_as_the_daemon_sets_files_aside_and_never_replaced(self):
        with mock.patch.object(convert.time, "time", return_value=1_795_867_200):
            for _ in range(3):
                shutil.copy(os.path.join(OLD, "logs/spl/1-1.csv"), self.spl)
                self.assertEqual(convert.main(["--logs", self.d]), 0)
        names = [os.path.basename(p) for p in log_backups(self.spl)]
        self.assertEqual(
            names,
            ["1-1.csv.v4-1795867200", "1-1.csv.v4-1795867200-2", "1-1.csv.v4-1795867200-3"],
        )
        self.assertTrue(all(set_aside_shaped(n) for n in names), names)
        band = log_backups(os.path.join(self.d, "spl", "1-1.bands.csv"))
        self.assertEqual([os.path.basename(p) for p in band], ["1-1.bands.csv.v3-1795867200"])

    def test_the_clock_column_becomes_two_and_a_torn_row_stays(self):
        tail = b"9,0,2026-11-25T12:\x00\xff"
        with open(self.spl, "ab") as f:
            f.write(tail)
        os.chmod(self.spl, 0o640)
        self.assertEqual(convert.main(["--logs", self.d]), 0)
        self.assertEqual(read(self.spl), read(os.path.join(NEW, "logs/spl/1-1.csv")) + tail)
        self.assertEqual(os.stat(self.spl).st_mode & 0o777, 0o640)
        self.assertEqual(os.stat(log_backups(self.spl)[0]).st_mode & 0o777, 0o640)

    def test_other_files_the_marks_and_new_logs_are_left_alone(self):
        mark = self.spl + ".mark"
        other = os.path.join(self.d, "spl", "notes.csv")
        for p, text in [(mark, "ac2 log mark v1\n"), (other, "a,b\n1,2\n")]:
            with open(p, "w") as f:
                f.write(text)
        self.assertEqual(convert.main(["--logs", self.d]), 0)
        before = {f: read(os.path.join(self.d, f)) for f in listing(self.d)}
        self.assertEqual(convert.main(["--logs", self.d]), 0)
        self.assertEqual(listing(self.d), sorted(before))
        self.assertEqual(read(mark), b"ac2 log mark v1\n")
        self.assertEqual(read(other), b"a,b\n1,2\n")

    def test_every_old_clock_has_its_two_columns(self):
        self.assertEqual(convert.main(["--logs", self.d]), 0)
        for name in LOGS:
            rows = [
                r.split(b",")
                for r in read(os.path.join(self.d, name.split("/", 1)[1])).splitlines()
                if r[:1].isdigit()
            ]
            old = [
                r.split(b",")[4]
                for r in read(os.path.join(OLD, name)).splitlines()
                if r[:1].isdigit()
            ]
            self.assertEqual(sorted(old), sorted(convert.CLOCKS), name)
            self.assertEqual(
                [b",".join(r[4:6]) for r in rows], [convert.CLOCKS[c] for c in old], name
            )

    def test_a_clock_outside_the_old_six_is_refused_with_its_line(self):
        band = os.path.join(self.d, "spl", "1-1.bands.csv")
        for p, line in [(self.spl, 9), (band, 10)]:
            lines = read(p).split(b"\n")
            f = lines[line - 1].split(b",")
            f[4] = b"maybe"
            lines[line - 1] = b",".join(f)
            with open(p, "wb") as out:
                out.write(b"\n".join(lines))
        before = {f: read(os.path.join(self.d, f)) for f in listing(self.d)}
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(convert.main(["--logs", self.d]), 1)
        self.assertIn(f"{self.spl}: line 9: clock `maybe`", err.getvalue())
        self.assertIn(f"{band}: line 10: clock `maybe`", err.getvalue())
        self.assertEqual({f: read(os.path.join(self.d, f)) for f in listing(self.d)}, before)

    def test_a_log_already_in_the_new_version_is_reported_and_left_alone(self):
        shutil.rmtree(self.d)
        shutil.copytree(os.path.join(NEW, "logs"), self.d)
        before = {f: read(os.path.join(self.d, f)) for f in listing(self.d)}
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(convert.main(["--logs", self.d]), 0)
        self.assertIn(f"{self.spl}: already converted", out.getvalue())
        self.assertIn(f"{self.d}: {len(LOGS)} already converted", out.getvalue())
        self.assertEqual({f: read(os.path.join(self.d, f)) for f in listing(self.d)}, before)

    def test_a_log_of_another_version_is_refused_untouched(self):
        v2 = b"# ac2 spl log v2\n# meas: 1\n"
        with open(self.spl, "wb") as f:
            f.write(v2)
        with mock.patch("sys.stderr"):
            self.assertEqual(convert.main(["--logs", self.d]), 1)
        self.assertEqual(read(self.spl), v2)
        self.assertEqual(log_backups(self.spl), [])

    def test_the_backup_is_the_original_inode_and_the_new_file_another(self):
        before = os.stat(self.spl)
        self.assertEqual(convert.main(["--logs", self.d]), 0)
        kept = log_backups(self.spl)[0]
        self.assertEqual(os.stat(kept).st_ino, before.st_ino)
        self.assertEqual(os.stat(kept).st_nlink, 1)
        self.assertNotEqual(os.stat(self.spl).st_ino, before.st_ino)
        self.assertEqual(read(kept), read(os.path.join(OLD, "logs/spl/1-1.csv")))
        self.assertEqual(read(self.spl), read(os.path.join(NEW, "logs/spl/1-1.csv")))

    def test_without_hard_links_a_whole_copy_is_kept(self):
        def no_link(_src, _dst):
            raise OSError(errno.EPERM, "Operation not permitted")

        with mock.patch.object(convert.os, "link", no_link):
            self.assertEqual(convert.main(["--logs", self.d]), 0)
        kept = log_backups(self.spl)
        self.assertEqual(len(kept), 1)
        self.assertEqual(read(kept[0]), read(os.path.join(OLD, "logs/spl/1-1.csv")))
        self.assertEqual(read(self.spl), read(os.path.join(NEW, "logs/spl/1-1.csv")))
        self.assertFalse([n for n in listing(self.d) if ".convert-" in n], listing(self.d))

    def test_a_copy_cut_short_leaves_no_backup_and_the_log_untouched(self):
        def no_link(_src, _dst):
            raise OSError(errno.EOPNOTSUPP, "Operation not supported")

        def full(_src, _dst, *a, **k):
            raise OSError(errno.ENOSPC, "No space left on device")

        with mock.patch.object(convert.os, "link", no_link):
            with mock.patch.object(convert.shutil, "copyfileobj", full):
                with mock.patch("sys.stderr"):
                    self.assertEqual(convert.main(["--logs", self.d]), 1)
        self.assertEqual(log_backups(self.spl), [])
        self.assertEqual(read(self.spl), read(os.path.join(OLD, "logs/spl/1-1.csv")))
        self.assertFalse([n for n in listing(self.d) if ".convert-" in n], listing(self.d))

    def test_a_file_without_a_short_first_line_is_left_unread(self):
        p = os.path.join(self.d, "spl", "blob.csv")
        with open(p, "wb") as f:
            f.write(b"# ac2 spl log v3" + b"x" * convert.FIRST_LINE_MAX)
        self.assertEqual(convert.main(["--logs", self.d]), 0)
        self.assertEqual(log_backups(p), [])

    @unittest.skipIf(fcntl is None, "no flock")
    def test_nothing_is_converted_while_a_daemon_holds_its_lock(self):
        lock = os.path.join(RUNTIME.name, "ac2d.lock")
        with open(lock, "w") as held:
            fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
            with mock.patch("sys.stderr"):
                self.assertEqual(convert.main(["--logs", self.d]), 1)
            self.assertEqual(read(self.spl), read(os.path.join(OLD, "logs/spl/1-1.csv")))
            self.assertEqual(log_backups(self.spl), [])
        # Released (the daemon stopped): the run goes ahead.
        self.assertEqual(convert.main(["--logs", self.d]), 0)
        os.unlink(lock)

    @unittest.skipIf(fcntl is None, "no flock")
    def test_without_a_lock_file_one_is_made_and_held_through_the_run(self):
        run = os.path.join(RUNTIME.name, "after-reboot", "ac2")
        lock = os.path.join(run, "ac2d.lock")
        seen = []
        write_log = convert.write_log

        def held(*a):
            with open(lock, "rb") as f:
                try:
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    seen.append(False)
                except BlockingIOError:
                    seen.append(True)
            return write_log(*a)

        with mock.patch.dict(os.environ, {"AC2_RUNTIME_DIR": run}):
            with mock.patch.object(convert, "write_log", held):
                self.assertEqual(convert.main(["--logs", self.d]), 0)
        self.assertEqual(seen, [True, True])
        self.assertEqual(os.stat(run).st_mode & 0o777, 0o700)

    @unittest.skipIf(fcntl is None, "no flock")
    def test_a_runtime_directory_of_another_user_is_refused(self):
        run = os.path.join(RUNTIME.name, "foreign")
        os.makedirs(run, mode=0o700)
        with mock.patch.dict(os.environ, {"AC2_RUNTIME_DIR": run}):
            with mock.patch.object(convert.os, "geteuid", lambda: os.getuid() + 1):
                with mock.patch("sys.stderr"):
                    self.assertEqual(convert.main(["--logs", self.d]), 1)
        self.assertEqual(os.listdir(run), [])
        self.assertEqual(read(self.spl), read(os.path.join(OLD, "logs/spl/1-1.csv")))

    @unittest.skipIf(fcntl is None, "no flock")
    def test_a_runtime_directory_or_lock_that_is_a_link_is_refused(self):
        elsewhere = os.path.join(RUNTIME.name, "elsewhere")
        os.makedirs(elsewhere, mode=0o700)
        link = os.path.join(RUNTIME.name, "linked-run")
        os.symlink(elsewhere, link)
        with mock.patch.dict(os.environ, {"AC2_RUNTIME_DIR": link}):
            with mock.patch("sys.stderr"):
                self.assertEqual(convert.main(["--logs", self.d]), 1)
        self.assertEqual(os.listdir(elsewhere), [])

        run = os.path.join(RUNTIME.name, "planted")
        os.makedirs(run, mode=0o700)
        target = os.path.join(elsewhere, "made-through-the-link")
        os.symlink(target, os.path.join(run, "ac2d.lock"))
        with mock.patch.dict(os.environ, {"AC2_RUNTIME_DIR": run}):
            with mock.patch("sys.stderr"):
                self.assertEqual(convert.main(["--logs", self.d]), 1)
        self.assertFalse(os.path.lexists(target))
        self.assertEqual(read(self.spl), read(os.path.join(OLD, "logs/spl/1-1.csv")))

    @unittest.skipIf(fcntl is None, "no flock")
    def test_the_lock_is_taken_before_the_logs_are_listed(self):
        lock = os.path.join(RUNTIME.name, "ac2d.lock")
        seen = []
        log_files = convert.log_files

        def listed(d):
            with open(lock, "rb") as f:
                try:
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    seen.append(False)
                except BlockingIOError:
                    seen.append(True)
            return log_files(d)

        with mock.patch.object(convert, "log_files", listed):
            self.assertEqual(convert.main(["--logs", self.d]), 0)
        self.assertEqual(seen, [True])
        os.unlink(lock)

    def test_the_runtime_directory_falls_back_as_the_daemons_does(self):
        clear = {"AC2_RUNTIME_DIR": "", "XDG_RUNTIME_DIR": "", "USER": "meter"}
        with mock.patch.dict(os.environ, clear):
            os.environ.pop("TMPDIR", None)
            self.assertEqual(convert.runtime_dir(), "/tmp/ac2-meter")
            os.environ["TMPDIR"] = "/var/tmp/x"
            self.assertEqual(convert.runtime_dir(), "/var/tmp/x/ac2-meter")

    def test_a_log_without_room_for_its_copy_is_refused_and_the_others_converted(self):
        band = os.path.join(self.d, "spl", "1-1.bands.csv")
        small, big = sorted([self.spl, band], key=lambda p: os.stat(p).st_size)
        self.assertLess(os.stat(small).st_size, os.stat(big).st_size)
        free = convert.SPACE_MARGIN + os.stat(small).st_size
        usage = mock.Mock(return_value=shutil._ntuple_diskusage(1 << 40, 0, free))
        with mock.patch.object(convert.shutil, "disk_usage", usage):
            with mock.patch("sys.stderr") as err:
                self.assertEqual(convert.main(["--logs", self.d]), 1)
        said = "".join(c.args[0] for c in err.write.call_args_list)
        self.assertIn(f"{big}: not converted:", said)
        self.assertIn("MiB free", said)
        self.assertEqual(log_backups(big), [])
        self.assertEqual(read(big), read(os.path.join(OLD, "logs/spl", os.path.basename(big))))
        self.assertEqual(len(log_backups(small)), 1)
        self.assertEqual(read(small), read(os.path.join(NEW, "logs/spl", os.path.basename(small))))

    @unittest.skipUnless(hasattr(os, "geteuid"), "no file owners")
    def test_a_log_of_another_user_is_refused_untouched(self):
        with mock.patch.object(convert.os, "geteuid", return_value=os.geteuid() + 1):
            with mock.patch("sys.stderr"):
                self.assertEqual(convert.main(["--logs", self.d]), 1)
        self.assertEqual(read(self.spl), read(os.path.join(OLD, "logs/spl/1-1.csv")))
        self.assertEqual(log_backups(self.spl), [])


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
        for flag in ("--logs", "--plans"):
            code, _, err = self.run_main([flag, empty])
            self.assertEqual(code, 1, flag)
            self.assertIn(f"{empty}: nothing to convert", err, flag)

    def test_only_foreign_csvs_is_nothing_to_convert_and_the_rest_converts(self):
        foreign = os.path.join(self.tmp.name, "foreign")
        os.mkdir(foreign)
        with open(os.path.join(foreign, "notes.csv"), "w") as f:
            f.write("a,b\n1,2\n")
        rig = os.path.join(self.d, "rig.json")
        code, out, err = self.run_main(["--rig", rig, "--logs", foreign])
        self.assertEqual(code, 1)
        self.assertIn(f"{foreign}: nothing to convert", err)
        self.assertIn(f"{rig}: converted", out)
        self.assertTrue(same(rig, os.path.join(NEW, "rig.json")))
        self.assertEqual(read(os.path.join(foreign, "notes.csv")), b"a,b\n1,2\n")

    def test_a_second_run_finds_every_file_already_converted(self):
        self.assertEqual(self.run_main(args(self.d))[0], 0)
        code, out, err = self.run_main(args(self.d))
        self.assertEqual(code, 0, err)
        self.assertIn(f"{os.path.join(self.d, 'plans')}: 1 already converted", out)
        self.assertIn(f"{os.path.join(self.d, 'logs')}: {len(LOGS)} already converted", out)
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
        self.assertEqual(out["version"], 17)
        for p in panes(out["meters"]):
            self.assertEqual(p["spectrum_view"], "spectrum")
            self.assertIs(p["sweep_reference"], True)
            self.assertIs(p["sweep_peaks"], False)
            self.assertIs(p["min_max"], False)
            self.assertEqual(p["display"], {**convert.PANE_DISPLAY, "freq_hz": None})
        # Every other view is left as it is.
        self.assertIn("spectrograph_3d", [p["spectrum_view"] for p in panes(new["meters"])])

    def test_a_rig_file_without_meters_steps_its_version_alone(self):
        for version in (14, 15, 16):
            doc = {"format": convert.RIG_FORMAT, "version": version, "peers": []}
            self.assertEqual(convert.convert_rig(doc), {**doc, "version": 17})

    def test_another_version_is_refused(self):
        with self.assertRaises(ValueError):
            convert.convert_rig({"format": convert.RIG_FORMAT, "version": 10})
        with self.assertRaises(ValueError):
            convert.convert_rig({"format": convert.RIG_FORMAT, "version": 18})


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
