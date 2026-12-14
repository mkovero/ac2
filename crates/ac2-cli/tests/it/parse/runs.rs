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
