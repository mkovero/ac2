//! Grammar of the foreground runs: `sweep run`, `dynamics run`, `ir capture`, with and
//! without `--now`.

use super::ok;
use ac2_cli::args::*;

#[test]
fn now_plays_at_once_and_is_off_by_default() {
    let sweep = |args: &[&str]| match ok(args).cmd {
        Cmd::Sweep {
            cmd: SweepCmd::Run(a),
        } => a.now,
        c => panic!("{c:?}"),
    };
    assert!(sweep(&["sweep", "run", "Rack L", "--now"]));
    assert!(!sweep(&["sweep", "run", "Rack L"]));

    let dynamics = |args: &[&str]| match ok(args).cmd {
        Cmd::Dynamics {
            cmd: DynamicsCmd::Run(a),
        } => (a.now, a.rests_from),
        c => panic!("{c:?}"),
    };
    assert_eq!(
        dynamics(&["dynamics", "run", "VCA", "--now", "--rests-from", "Run 1"]),
        (true, Some(MeasRef("Run 1".into())))
    );
    assert!(!dynamics(&["dynamics", "run", "VCA"]).0);

    let ir = |args: &[&str]| match ok(args).cmd {
        Cmd::Ir {
            cmd: IrCmd::Capture(a),
        } => a.now,
        c => panic!("{c:?}"),
    };
    let base = [
        "ir", "capture", "--ref", "2", "--mic", "1", "--out", "1,2", "--level", "-50dbfs",
    ];
    assert!(ir(&[&base[..], &["--now"]].concat()));
    assert!(!ir(&base));
}

#[test]
fn now_help_says_what_ends_the_run() {
    use clap::CommandFactory;
    let root = ac2_cli::Cli::command();
    for path in [
        &["sweep", "run"][..],
        &["dynamics", "run"][..],
        &["ir", "capture"][..],
    ] {
        let mut c = &root;
        for p in path {
            c = c.find_subcommand(p).unwrap_or_else(|| panic!("{path:?}"));
        }
        let h = c
            .get_arguments()
            .find(|a| a.get_id() == "now")
            .and_then(|a| a.get_help())
            .unwrap_or_else(|| panic!("{path:?}"))
            .to_string();
        assert_eq!(
            h,
            "Play at once; no keys are read and end of input does not stop it. Ctrl-C, \
             SIGTERM or `ac2 gen stop` end it sooner (the run is discarded)",
            "{path:?}"
        );
    }
}

#[test]
fn tf_run_takes_a_name_and_defaults_to_two_minutes_and_the_auto_band() {
    use ac2_proto::units::Seconds;
    use ac2_scene::unit_text::Time;
    let c = ok(&["tf", "run", "TF L", "--name", "L pink -20"]);
    let Cmd::Tf { cmd: TfCmd::Run(a) } = c.cmd else {
        panic!("{:?}", c.cmd)
    };
    assert_eq!(a.meas, MeasRef("TF L".into()));
    assert_eq!(a.name, "L pink -20");
    assert_eq!((a.slot, a.timeout), (None, Time(Seconds(120.0))));
    assert!(matches!(a.band, BandArg::Auto));
    let c = ok(&[
        "tf",
        "run",
        "TF L",
        "--name",
        "n",
        "--slot",
        "1",
        "--timeout",
        "30s",
        "--band",
        "sub",
    ]);
    let Cmd::Tf { cmd: TfCmd::Run(a) } = c.cmd else {
        panic!("{:?}", c.cmd)
    };
    assert_eq!((a.slot, a.timeout), (Some(1), Time(Seconds(30.0))));
    assert!(matches!(a.band, BandArg::Sub));
    assert!(
        super::parse(&["tf", "run", "TF L"]).is_err(),
        "the trace's name is required"
    );
}
