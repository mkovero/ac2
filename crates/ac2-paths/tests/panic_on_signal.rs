//! The panic hook's way out after a termination signal, observed from outside: the test
//! runs its own binary again as a child that installs the hook and panics, because the
//! hook ends the process it runs in. Its own binary, because the hook and the flag are
//! global to a process.
#![cfg(feature = "log")]

use std::process::Command;

/// The child's marker: an extra name filter no test has, so only a run given it panics.
const CHILD: &str = "panicking-child";
/// With it, the child sets the flag first.
const SIGNALLED: &str = "after-a-signal";

#[test]
fn child() {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == CHILD) {
        return;
    }
    ac2_paths::log::install_panic_hook("test");
    if args.iter().any(|a| a == SIGNALLED) {
        ac2_paths::log::set_exiting();
    }
    panic!("a frame painted after its surface went");
}

fn run_child(signalled: bool) -> (Option<i32>, String) {
    let exe = std::env::current_exe().expect("own test binary");
    let mut cmd = Command::new(exe);
    cmd.args(["child", CHILD, "--exact", "--nocapture", "--test-threads=1"]);
    if signalled {
        cmd.arg(SIGNALLED);
    }
    let out = cmd.output().expect("run child");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_panic_after_a_signal_exits_with_its_own_code() {
    let (code, err) = run_child(true);
    assert_eq!(
        code,
        Some(ac2_paths::log::PANIC_WHILE_EXITING),
        "stderr: {err}"
    );
    assert!(
        err.contains("test: panic while exiting on a signal: thread")
            && err.contains("a frame painted after its surface went"),
        "{err}"
    );
}

/// Without the flag the hook returns as before and the panic runs its course (here a
/// failed test; in a release build an abort).
#[test]
fn a_panic_without_a_signal_is_left_as_it_was() {
    let (code, err) = run_child(false);
    assert_ne!(code, Some(ac2_paths::log::PANIC_WHILE_EXITING), "{err}");
    assert!(!err.contains("panic while exiting"), "{err}");
    assert!(
        err.contains("a frame painted after its surface went"),
        "{err}"
    );
}
