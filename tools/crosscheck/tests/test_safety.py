"""Every refusal of the emission policy, without a sound card."""
import sys
import tomllib
from argparse import Namespace
from dataclasses import replace
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import pytest

from crosscheck import jackio, levels, run, stages
from crosscheck.levels import PolicyError
from crosscheck.ac2 import Ac2, Ac2Error
from crosscheck.run import ORDER, build_policy, check_stored_level, level_accepted, level_needed, path_policy

RIG = tomllib.loads((Path(__file__).resolve().parent.parent / "rigs" / "pupu.toml").read_text())


def pol(emit=None, speaker=None, allow=None, path="xone"):
    return path_policy(RIG, build_policy(RIG, emit, speaker, allow), path)


def test_levels_need_their_unit():
    for bad in ("-50", "-50 db", "50dbfs", "+3dbfs", "loud"):
        with pytest.raises(PolicyError):
            levels.parse_dbfs(bad)
    assert levels.parse_dbfs("-50dbfs") == -50.0
    assert levels.parse_dbfs(" -30.5 dBFS ") == -30.5


def test_full_scale_sine_convention():
    assert levels.peak_amplitude(0.0) == 1.0
    assert abs(levels.dbfs_of_rms(levels.rms_of_sine(-50.0)) + 50.0) < 1e-12


def test_nothing_without_emit():
    with pytest.raises(PolicyError, match="--emit"):
        pol().check([5, 2], -50, speaker_stage=False)
    with pytest.raises(PolicyError, match="--emit-speaker"):
        pol(emit="-50dbfs", path="genelec").check([1, 2], -50, speaker_stage=True)


def test_xone_never_touches_out_1():
    p = pol(emit="-50dbfs", speaker="-50dbfs")
    with pytest.raises(PolicyError):
        p.check([1, 2], -50, speaker_stage=False)
    with pytest.raises(PolicyError):
        p.check([5, 1], -60, speaker_stage=False)
    assert p.check([5, 2], -50, speaker_stage=False) == -50


def test_unknown_output_refused():
    with pytest.raises(PolicyError, match="not described"):
        pol(emit="-50dbfs").check([4, 2], -60, speaker_stage=False)


def test_electrical_above_the_rigs_max_level_needs_allowance():
    with pytest.raises(PolicyError, match="allow-electrical-level"):
        pol(emit="-30dbfs").check([5, 2], -30, speaker_stage=False)
    assert pol(emit="-30dbfs", allow="-30dbfs").check([5, 2], -30, speaker_stage=False) == -30
    with pytest.raises(PolicyError, match="electrical cap"):
        pol(emit="-8dbfs", allow="-8dbfs").check([5, 2], -8, speaker_stage=False)  # above pupu.toml's -10
    with pytest.raises(PolicyError, match="above --emit"):
        pol(emit="-40dbfs", allow="-30dbfs").check([5, 2], -35, speaker_stage=False)


def test_speaker_hard_ceiling_whatever_the_config():
    loose = replace(pol(emit="-30dbfs", speaker="-40dbfs", allow="-30dbfs", path="genelec"), speaker_max_dbfs=-10.0)
    with pytest.raises(PolicyError, match="speaker ceiling"):
        loose.check([1, 2], -40, speaker_stage=True)
    rig = {**RIG, "rig": {**RIG["rig"], "speaker_max_dbfs": -10.0}}
    assert build_policy(rig, None, "-50dbfs").speaker_max_dbfs == -50.0


def test_electrical_allowance_never_reaches_the_speaker():
    p = pol(emit="-30dbfs", speaker="-50dbfs", allow="-30dbfs", path="genelec")
    with pytest.raises(PolicyError):
        p.check([1, 2], -30, speaker_stage=True)
    with pytest.raises(PolicyError, match="speaker"):
        p.check([1, 2], -30, speaker_stage=False)
    assert p.check([1, 2], -50, speaker_stage=True) == -50


def test_speaker_stage_drives_one_speaker_beside_electrical_outputs():
    p = pol(speaker="-50dbfs", path="genelec")
    with pytest.raises(PolicyError, match="exactly one"):
        p.check([2, 5], -50, speaker_stage=True)


def test_stimulus_peak():
    with pytest.raises(PolicyError):
        levels.check_stimulus_peak(-45.0, -40.0, speaker_ceiling_dbfs=-50.0)
    with pytest.raises(PolicyError):
        levels.check_stimulus_peak(-49.0, -50.0, speaker_ceiling_dbfs=None)
    levels.check_stimulus_peak(-50.0, -50.0, speaker_ceiling_dbfs=-50.0)
    levels.check_stimulus_peak(-30.0, -30.0, speaker_ceiling_dbfs=-30.0)
    with pytest.raises(PolicyError):  # a looser ceiling never lifts the stimulus past the backstop
        levels.check_stimulus_peak(-20.0, -20.0, speaker_ceiling_dbfs=-10.0)


def test_speaker_allowance_lifts_only_to_the_backstop():
    def spk(level, allow=None):
        return path_policy(RIG, build_policy(RIG, None, level, None, allow_speaker=allow), "genelec")
    with pytest.raises(PolicyError, match="speaker ceiling"):
        spk("-30dbfs").check([1, 2], -30, speaker_stage=True)
    assert spk("-30dbfs", "-30dbfs").check([1, 2], -30, speaker_stage=True) == -30
    with pytest.raises(PolicyError, match="speaker ceiling"):
        spk("-30dbfs", "-40dbfs").check([1, 2], -30, speaker_stage=True)
    with pytest.raises(PolicyError, match="backstop"):
        spk("-20dbfs", "-20dbfs").check([1, 2], -20, speaker_stage=True)


def test_speaker_allowance_never_reaches_electrical_stages():
    p = path_policy(RIG, build_policy(RIG, "-50dbfs", "-30dbfs", None, allow_speaker="-30dbfs"), "xone")
    with pytest.raises(PolicyError):
        p.check([5, 2], -30, speaker_stage=False)


def test_signal_above_its_ceiling_is_refused_before_jack():
    a = levels.peak_amplitude(-50)
    s = jackio.sine(1000, a * 1.01, 0.5, 96000, 0.05)
    with pytest.raises(PolicyError):
        jackio.check_plays([jackio.Play("system:playback_3", s, a)])
    jackio.check_plays([jackio.Play("system:playback_3", jackio.sine(1000, a, 0.5, 96000, 0.05), a)])


def test_fades_start_and_end_at_zero():
    s = jackio.sine(50, 1.0, 1.0, 48000, 0.1)
    assert abs(s[0]) < 1e-12 and abs(s[-1]) < 1e-3
    assert np.max(np.abs(s[:100])) < 0.01


def test_electrical_hard_backstop_whatever_the_config():
    loose = replace(pol(emit="-3dbfs", allow="-3dbfs"), electrical_max_dbfs=0.0)
    with pytest.raises(PolicyError, match="electrical cap"):
        loose.check([5, 2], -3, speaker_stage=False)
    ok = replace(pol(emit="-10dbfs", allow="-10dbfs"), electrical_max_dbfs=-10.0)
    assert ok.check([5, 2], -10, speaker_stage=False) == -10


class FakeAc2(Ac2):
    """`ac2 gen max-level` as ac2d answers it: up only with the level again."""

    def __init__(self, level):
        super().__init__(["ac2"])
        self.level = level

    def run(self, *a, **_):
        self.argv(*a)
        if a[:2] == ("gen", "max-level") and len(a) > 2:
            new = levels.parse_dbfs(a[2])
            if new > self.level:
                raise Ac2Error("raising the max level needs the level typed twice")
            self.level = new
        return {"max_level": self.level}


class FakeCtx:
    def __init__(self, level):
        self.ac2, self.rig, self.manifest = FakeAc2(level), RIG, {}

    def save(self):
        pass


def start(stored, want, **flags):
    """What preflight makes of a stored max level for these stages and flags."""
    base = build_policy(RIG, flags.get("emit"), flags.get("speaker"), flags.get("allow"),
                        allow_speaker=flags.get("allow_speaker"))
    check_stored_level(RIG, stored, level_accepted(base, want), level_needed(base, want))


def test_a_run_needing_more_than_is_stored_is_refused_with_the_operators_command():
    cmd = "gen max-level -10dbfs --confirm -10dbfs"
    with pytest.raises(PolicyError, match="never raises") as e:
        start(-50.0, {"xone"}, emit="-10dbfs", allow="-10dbfs")
    assert " ".join(RIG["ac2"]["cmd"]) + " " + cmd in str(e.value)
    with pytest.raises(PolicyError, match="--confirm -30dbfs"):
        start(-50.0, {"genelec"}, speaker="-30dbfs", allow_speaker="-30dbfs")
    with pytest.raises(PolicyError, match="--confirm -50dbfs"):
        start(-60.0, {"xone"}, emit="-50dbfs")
    start(-60.0, {"ambient"}, emit="-50dbfs")  # nothing emits


def test_a_stored_level_is_accepted_up_to_the_typed_allowance():
    start(-10.0, {"xone", "genelec"}, emit="-10dbfs", allow="-10dbfs", speaker="-50dbfs")
    start(-20.0, {"xone"}, emit="-30dbfs", allow="-20dbfs")
    start(-50.0, {"xone", "genelec"}, emit="-50dbfs", speaker="-50dbfs")
    for want, flags in (({"xone"}, {"emit": "-50dbfs"}),
                        ({"xone"}, {"emit": "-30dbfs", "allow": "-30dbfs"}),
                        # an allowance counts only for the stages it is for
                        ({"genelec"}, {"speaker": "-50dbfs", "allow": "-20dbfs"}),
                        ({"xone"}, {"emit": "-50dbfs", "allow_speaker": "-20dbfs"}),
                        ({"genelec"}, {"speaker": "-50dbfs", "allow_speaker": "-20dbfs"})):
        with pytest.raises(PolicyError, match="Lower it first") as e:
            start(-20.0, want, **flags)
        assert "--confirm" not in str(e.value)


def test_a_run_only_ever_lowers_the_max_level(capsys):
    """The levels a run asks for, in the order it does: a kill between any two leaves the
    level no higher than the run found it."""
    assert ORDER[-1] == "genelec", "lowered for the speaker, nothing brings it back"
    ctx = FakeCtx(-10.0)
    seen = [ctx.ac2.level]
    for most in (levels.SPEAKER_HARD_MAX_DBFS, RIG["rig"]["system_max_dbfs"]):
        stages.lower_max_level(ctx, most)
        seen.append(ctx.ac2.level)
    assert seen == [-10.0, -50.0, -50.0]
    assert "lowered to -50 dBFS" in capsys.readouterr().out
    back = stages.how_to_restore(ctx)
    assert "from -10 dBFS" in back and back.endswith("gen max-level -10dbfs --confirm -10dbfs")
    assert ctx.manifest["max_level"] == {"before": -10.0, "after": -50.0}


def test_a_level_already_low_enough_stays():
    ctx = FakeCtx(-70.0)
    assert stages.lower_max_level(ctx, -50.0) == -70.0 == ctx.ac2.level
    assert stages.how_to_restore(ctx) == "" and ctx.manifest == {}


def test_a_lowering_that_did_not_take_is_an_error():
    ctx = FakeCtx(-20.0)
    ctx.ac2.run = lambda *_, **__: {"max_level": -20.0}
    with pytest.raises(RuntimeError, match="above -50"):
        stages.lower_max_level(ctx, levels.SPEAKER_HARD_MAX_DBFS)


def test_no_call_of_the_suite_can_raise_the_max_level():
    """ac2d raises only with the level again, and the suite's one way to ac2 refuses to send
    that, whoever calls it."""
    ac2 = Ac2(["/nonexistent/ac2"])
    for send in (lambda *a: ac2.run(*a), lambda *a: ac2.foreground([*a], None, 1.0, Path("/dev/null"))):
        with pytest.raises(Ac2Error, match="never raises"):
            send("gen", "max-level", "-30dbfs", "--confirm", "-30dbfs")
        with pytest.raises(Ac2Error, match="never raises"):
            send("gen", "max-level", "-30dbfs", "--confirm=-30dbfs")


def whole_run(monkeypatch, tmp_path, stored, stage_list, **flags):
    """`run.main` with JACK, REW and the players replaced: the exit code or refusal, and ac2d's
    max level at the moment each path would play."""
    ports = [SimpleNamespace(name=v["port"]) for k in ("outputs", "inputs") for v in RIG[k].values()]
    client = SimpleNamespace(samplerate=RIG["rig"]["sample_rate"], get_ports=lambda: ports, close=lambda: None)
    monkeypatch.setitem(sys.modules, "jack", SimpleNamespace(Client=lambda *_, **__: client))
    ac2 = FakeAc2(stored)
    ac2.status = lambda: {"build_id": "test", "stream": {"open": {}}, "inputs": []}
    ac2.max_level = lambda: {"max_level": ac2.level}
    ac2.cal_list = lambda: []
    monkeypatch.setattr(run, "Ac2", lambda *_, **__: ac2)

    def no_rew():
        raise run.RewError("not running")

    monkeypatch.setattr(run, "Rew", lambda *_: SimpleNamespace(version=no_rew))
    cal = {"input": 3, "mic": "M", "sensitivity_db": 120.0, "curve_label": "none"}
    monkeypatch.setattr(stages, "cal_excerpt", lambda _: dict(cal))
    monkeypatch.setattr(stages, "cal_mapping", lambda *_: {})
    monkeypatch.setattr(stages, "ensure_stream", lambda *_: None)
    monkeypatch.setattr(run.signal, "signal", lambda *_: None)
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path))
    played = []
    monkeypatch.setattr(run, "run_path", lambda _, s, __: played.append((s, ac2.level)) or 0)
    a = Namespace(cmd="run", rig=Path(run.__file__).parent.parent / "rigs" / "pupu.toml", out=tmp_path / "out",
                  stages=stage_list, skip="", yes=True, emit=flags.get("emit"), emit_speaker=flags.get("speaker"),
                  allow_electrical_level=flags.get("allow"), allow_speaker_level=flags.get("allow_speaker"))
    try:
        return run.main(a), played, ac2.level
    except PolicyError as e:
        return str(e), played, ac2.level


def test_a_whole_run_lowers_before_the_speaker_plays(monkeypatch, tmp_path):
    rc, played, after = whole_run(monkeypatch, tmp_path, -10.0, "xone,genelec", emit="-10dbfs", allow="-10dbfs",
                                  speaker="-50dbfs")
    assert (rc, played, after) == (0, [("xone", -10.0), ("genelec", -50.0)], -50.0)


def test_a_whole_run_refuses_a_wrong_stored_level_before_anything_plays(monkeypatch, tmp_path):
    why, played, after = whole_run(monkeypatch, tmp_path, -50.0, "xone", emit="-10dbfs", allow="-10dbfs")
    assert "never raises" in why and (played, after) == ([], -50.0)
    why, played, after = whole_run(monkeypatch, tmp_path, -20.0, "genelec", speaker="-50dbfs")
    assert "Lower it first" in why and (played, after) == ([], -20.0)
