//! A frequency pane's axis kept in its measurement's layout (`PaneDisplay::freq_hz`): stored
//! as the client sent it (a range above this rig's Nyquist frequency included: a client cuts
//! it for display only), refused where no axis can show it, and back after a session save
//! and load and after a daemon restart from its autosave.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::Path;

use ac2_proto::Command;
use ac2_proto::ErrorCode;
use ac2_proto::model::layout::AxisSpan;
use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::{AutosaveConfig, Daemon, Handle};
use common::*;

fn start(name: &str, dir: &Path) -> Handle {
    init_log();
    let mut cfg = config(manual_rig(), inproc(&unique(name)));
    cfg.session_dir = Some(dir.join("sessions"));
    cfg.autosave = Some(AutosaveConfig {
        dir: dir.join("autosave"),
        restore: true,
    });
    Daemon::start(cfg).unwrap()
}

/// The frequency axis of each pane of measurement `id`'s layout.
fn axes(c: &mut Client, id: MeasId) -> Vec<Option<AxisSpan>> {
    c.state()
        .measurements
        .into_iter()
        .find(|m| m.id == id)
        .and_then(|m| m.layout)
        .map(|l| l.panes().iter().map(|p| p.display.freq_hz).collect())
        .unwrap_or_default()
}

/// The sample layout with every pane a transfer pane of `meas` on axis `freq`.
fn layout(meas: MeasId, freq: Option<AxisSpan>) -> PaneLayout {
    let mut l = ac2_proto::samples::pane_layout();
    for p in l.panes_mut() {
        p.kind = layout::PaneKind::Transfer;
        p.content = layout::PaneContent::group(meas);
        p.display.freq_hz = freq;
    }
    l
}

/// 40 Hz – 40 kHz: above the 24 kHz a 48 kHz rig measures, as a 96 kHz session left it.
const WIDE: AxisSpan = AxisSpan {
    lo: 40.0,
    hi: 40_000.0,
};

/// A transfer measurement laid out on [`WIDE`]: stored uncut.
fn laid_out(c: &mut Client) -> MeasId {
    let m = c.measurement(Command::MeasCreate {
        config: transfer("Main"),
    });
    c.ok(Command::MeasLayout {
        meas: m.id,
        layout: Some(layout(m.id, Some(WIDE))),
        automatic: false,
    });
    assert!(axes(c, m.id).iter().all(|a| *a == Some(WIDE)));
    m.id
}

#[test]
fn a_frequency_axis_no_axis_shows_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let h = start("freq-refused", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let id = laid_out(&mut c);
    for (lo, hi) in [
        (0.0, 20_000.0),
        (8_000.0, 50.0),
        (20.0, 2e6),
        (f64::NAN, 1e3),
    ] {
        let e = c
            .call(Command::MeasLayout {
                meas: id,
                layout: Some(layout(id, Some(AxisSpan { lo, hi }))),
                automatic: false,
            })
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid, "{lo} … {hi}");
    }
    assert!(axes(&mut c, id).iter().all(|a| *a == Some(WIDE)));
    h.shutdown();
}

#[test]
fn a_frequency_axis_survives_a_session_save_and_load() {
    let dir = tempfile::tempdir().unwrap();
    let h = start("freq-session", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let id = laid_out(&mut c);
    c.ok(Command::FileSave {
        session: SessionRef::Name {
            name: "zoom".into(),
        },
        overwrite: true,
    });
    c.ok(Command::FileNew { discard: true });
    assert!(c.state().measurements.is_empty());
    c.ok(Command::FileLoad {
        session: SessionRef::Name {
            name: "zoom".into(),
        },
        discard: true,
    });
    let got = axes(&mut c, id);
    assert!(
        !got.is_empty() && got.iter().all(|a| *a == Some(WIDE)),
        "{got:?}"
    );
    h.shutdown();
}

#[test]
fn a_frequency_axis_survives_a_daemon_restart() {
    let dir = tempfile::tempdir().unwrap();
    let h = start("freq-restart", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let id = laid_out(&mut c);
    drop(c);
    h.shutdown();

    let h = start("freq-restart-again", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    let got = axes(&mut c, id);
    assert!(
        !got.is_empty() && got.iter().all(|a| *a == Some(WIDE)),
        "{got:?}"
    );
    // Back home, and that is kept too.
    c.ok(Command::MeasLayout {
        meas: id,
        layout: Some(layout(id, None)),
        automatic: false,
    });
    drop(c);
    h.shutdown();
    let h = start("freq-restart-third", dir.path());
    let (mut c, _sub) = connect(&h, &[]);
    assert!(axes(&mut c, id).iter().all(Option::is_none));
    h.shutdown();
}
