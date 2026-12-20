//! Grammar of an output opened as a source where an input of the stream is taken.

use super::{ok, parse};
use ac2_cli::args::*;
use ac2_scene::unit_text::*;

/// `--ref out6`, `--ref pupu:out6`, `--meas "pupu out 6"`: typed by the output, on this rig
/// or another.
#[test]
fn an_output_source_is_typed_by_its_output() {
    let tf = |reference: &str, meas: &str| {
        let c = ok(&[
            "meas", "new", "tf", "--name", "m", "--ref", reference, "--meas", meas,
        ]);
        match c.cmd {
            Cmd::Meas {
                cmd: MeasCmd::New(MeasNewCmd::Tf(n)),
            } => (n.reference, n.measurement),
            other => panic!("not tf: {other:?}"),
        }
    };
    let pupu_out6 = InputChannel::Remote {
        rig: "pupu".into(),
        channel: ac2_proto::model::OUT_BASE + 5,
    };
    assert_eq!(tf("out6", "1").0, Some(InputChannel::Output(5)));
    assert_eq!(tf("pupu:out6", "1").0, Some(pupu_out6.clone()));
    assert_eq!(
        tf("pupu out 6", "out6").1,
        Some(InputChannels(vec![InputChannel::Output(5)]))
    );
    assert_eq!(tf("1", "pupu:out6").1, Some(InputChannels(vec![pupu_out6])));
    assert!(
        parse(&[
            "meas", "new", "tf", "--name", "m", "--ref", "out0", "--meas", "1"
        ])
        .is_err()
    );
}
