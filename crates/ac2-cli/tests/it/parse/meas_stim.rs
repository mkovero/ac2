//! Grammar of the stimulus a live measurement keeps (`meas new` / `meas set`): a level and
//! outputs with every stimulus (there is no default level), `--no-stim` alone.

use super::{ok, parse};
use ac2_cli::args::*;
use ac2_proto::units::{Dbfs, Hz};
use ac2_scene::unit_text::*;

#[test]
fn a_stimulus_takes_a_level_and_outputs() {
    let c = ok(&[
        "meas",
        "new",
        "tf",
        "--ref",
        "1",
        "--meas",
        "2",
        "--name",
        "x",
        "--stim",
        "sine",
        "--stim-freq",
        "1khz",
        "--stim-level",
        "-30dbfs",
        "--stim-out",
        "1,2",
    ]);
    let Cmd::Meas {
        cmd: MeasCmd::New(MeasNewCmd::Tf(n)),
    } = c.cmd
    else {
        panic!("{:?}", c.cmd)
    };
    assert_eq!(n.live.stim.stim, Some(StimSignalArg::Sine));
    assert_eq!(n.live.stim.stim_freq, Some(Freq(Hz(1000.0))));
    assert_eq!(n.live.stim.stim_level, Some(LevelDbfs(Dbfs(-30.0))));
    assert_eq!(n.live.stim.stim_out, Some(Channels(vec![0, 1])));
    assert!(!n.live.stim.stim_as_typed);

    let tf = [
        "meas", "new", "tf", "--ref", "1", "--meas", "2", "--name", "x",
    ];
    let with = |more: &[&'static str]| -> Vec<&'static str> {
        tf.iter().copied().chain(more.iter().copied()).collect()
    };
    // No default level, no default outputs; no stimulus flag without `--stim`.
    for bad in [
        with(&["--stim", "pink", "--stim-out", "1"]),
        with(&["--stim", "pink", "--stim-level", "-30dbfs"]),
        with(&["--stim-level", "-30dbfs", "--stim-out", "1"]),
        with(&["--stim-hp", "30hz"]),
        with(&["--stim-as-typed"]),
    ] {
        assert!(parse(&bad).is_err(), "{bad:?}");
    }
}

#[test]
fn no_stim_clears_and_stands_alone() {
    let c = ok(&["meas", "set", "x", "--no-stim"]);
    assert!(matches!(
        c.cmd,
        Cmd::Meas {
            cmd: MeasCmd::Set { no_stim: true, .. }
        }
    ));
    let both = [
        "meas",
        "set",
        "x",
        "--no-stim",
        "--stim",
        "pink",
        "--stim-level",
        "-30dbfs",
        "--stim-out",
        "1",
    ];
    assert!(parse(&both).is_err());
}
