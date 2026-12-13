//! `ac2 trace capture --settle [TIMEOUT]`: bare, with a time, and what is refused.

use super::{ok, parse};
use ac2_cli::args::*;

#[test]
fn trace_capture_settle() {
    let settle = |args: &[&str]| match ok(args).cmd {
        Cmd::Trace {
            cmd: TraceCmd::Capture { settle, .. },
        } => settle.map(|t| t.0.0),
        c => panic!("{c:?}"),
    };
    let base = ["trace", "capture", "main-l", "--name", "x"];
    assert_eq!(settle(&base), None);
    // Bare: long enough for a deep average's lowest stage.
    assert_eq!(settle(&[&base[..], &["--settle"]].concat()), Some(120.0));
    assert_eq!(
        settle(&[&base[..], &["--settle", "30s"]].concat()),
        Some(30.0)
    );
    assert_eq!(
        settle(&[&base[..], &["--settle", "200ms"]].concat()),
        Some(0.2)
    );
    for bad in ["30", "soon", "-1s"] {
        assert!(
            parse(&[&base[..], &["--settle", bad]].concat()).is_err(),
            "{bad}"
        );
    }
}
