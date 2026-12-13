//! What the help of a flag says.

/// Every level flag says what its number means: 0 dBFS is a full-scale sine's RMS.
#[test]
fn level_help_states_what_the_number_means() {
    use clap::CommandFactory;
    let root = ac2_cli::Cli::command();
    let help = |path: &[&str], arg: &str| -> String {
        let mut c = &root;
        for p in path {
            c = c.find_subcommand(p).unwrap_or_else(|| panic!("{path:?}"));
        }
        c.get_arguments()
            .find(|a| a.get_id() == arg)
            .and_then(|a| a.get_help())
            .unwrap_or_else(|| panic!("{path:?} {arg}"))
            .to_string()
    };
    for (path, arg) in [
        (&["gen", "sine"][..], "level"),
        (&["meas", "new", "tf"][..], "stim_level"),
        (&["meas", "new", "sweep"][..], "level"),
        (&["meas", "new", "dynamics"][..], "pilot"),
        (&["ir", "capture"][..], "level"),
    ] {
        let h = help(path, arg);
        assert!(
            h.contains("0 dBFS is a full-scale sine, so a sine at −20 dBFS peaks 20 dB below full scale; noise has the RMS of that sine"),
            "{path:?}: {h}"
        );
        assert!(
            h.contains("nothing is ever emitted at a default level"),
            "{path:?}: {h}"
        );
    }
}
