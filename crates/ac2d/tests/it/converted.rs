//! The stored files `tools/proto-next/convert.py` writes are what this daemon reads: its
//! samples in the new shapes (`tools/proto-next/samples/new`, which its own test produces
//! from the old ones) load whole, nothing set aside.
#![allow(clippy::unwrap_used)]

use crate::common;

use std::path::{Path, PathBuf};

use ac2_proto::model::*;
use ac2_proto::units::*;
use ac2d::{Daemon, NetworkSecurity};
use common::*;

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/proto-next/samples/new")
}

fn copy(from: &Path, to: &Path) {
    std::fs::copy(from, to).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // As the converter leaves an authorized-clients file: the daemon trusts no other.
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[test]
fn the_converters_samples_load_whole() {
    init_log();
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    copy(&samples().join("rig.json"), &d.join("rig.json"));
    copy(
        &samples().join("calibrations.json"),
        &d.join("calibrations.json"),
    );
    copy(
        &samples().join("authorized_clients"),
        &d.join("authorized_clients"),
    );
    std::fs::create_dir(d.join("plans")).unwrap();
    copy(
        &samples().join("plans/Hall.json"),
        &d.join("plans/Hall.json"),
    );

    let mut cfg = net_config(
        manual_rig(),
        NetworkSecurity {
            server_key_file: d.join("server.key"),
            authorized_clients_file: d.join("authorized_clients"),
        },
    );
    cfg.session_dir = Some(d.join("sessions"));
    cfg.rig_settings = Some(d.join("rig.json"));
    cfg.rig_logs = Some(d.join("rig-logs"));
    cfg.cal_store = Some(d.join("calibrations.json"));
    cfg.plan_dir = Some(d.join("plans"));
    let h = Daemon::start(cfg).unwrap();
    net_endpoints(&h);
    let (mut c, _sub) = connect(&h, &[]);
    let st = c.state();
    assert!(
        st.rig.damaged_files.is_empty(),
        "{:?}",
        st.rig.damaged_files
    );
    let m = st.measurements.iter().find(|m| m.id == MeasId(1)).unwrap();
    assert_eq!(m.config.scope, MeasScope::Rig);
    let MeasKind::Spl { config } = &m.config.kind else {
        panic!("{m:?}")
    };
    assert!(config.bands.as_ref().unwrap().transfer.is_some());
    assert_eq!(
        st.remote.peers[0].rig,
        RigId(18_446_744_073_709_551_557),
        "{:?}",
        st.remote.peers
    );
    assert_eq!(st.calibrations.len(), 2);
    assert_eq!(st.line_calibrations.len(), 1);
    assert_eq!(st.mics.len(), 1);
    assert_eq!(st.plans.len(), 1);
    drop(c);
    h.shutdown();
}

#[test]
fn the_converters_sidecars_read_whole() {
    use ac2_traces::raw::{self, RemotePlacement};

    let dir = samples().join("recordings");
    let take = raw::read_sidecar(&dir, "take").unwrap();
    let remote: Vec<u16> = (0u16..)
        .zip(&take.audio.channels)
        .filter(|(_, c)| c.remote.is_some())
        .map(|(i, _)| i)
        .collect();
    assert_eq!(remote, [1, 3]);
    assert_eq!(
        take.remote_timing
            .iter()
            .map(|t| (t.channel, t.frame, t.stream_sample, t.placed))
            .collect::<Vec<_>>(),
        remote
            .iter()
            .map(|&c| (c, 0, take.start.stream_sample, RemotePlacement::Exact))
            .collect::<Vec<_>>()
    );
    let local = raw::read_sidecar(&dir, "local").unwrap();
    assert!(local.remote_timing.is_empty());
}

/// One row of every clock the old log versions knew, as this build writes them.
fn log_rows() -> (Vec<SplLogRow>, Vec<ac2_traces::band_log::BandLogRow>) {
    let clocks = [
        LogClock::Synced,
        LogClock::Unsynced,
        LogClock::Derived,
        LogClock::NotStated,
    ];
    let t0 = 1_795_867_200_000_000_000;
    let spl = clocks
        .iter()
        .enumerate()
        .map(|(k, &clock)| SplLogRow {
            second: k as u64,
            run: 0,
            start: WallNs(t0 + k as u64 * 1_000_000_000),
            clock,
            gap: (k == 0).then_some(LogGap::Known),
            measured: Seconds(1.0),
            laeq: Dbfs(-24.5),
            lceq: Dbfs(-22.0),
            lzeq: Dbfs(-20.25),
            lcpeak: Dbfs(-3.0),
            lafmax: Dbfs(-19.0),
            sensitivity: Some(Db(120.0)),
            position: None,
        })
        .collect();
    let bands = clocks
        .iter()
        .enumerate()
        .map(|(k, &clock)| ac2_traces::band_log::BandLogRow {
            second: k as u64,
            run: 0,
            start: WallNs(t0 + k as u64 * 1_000_000_000),
            clock,
            gap: (k == 0).then_some(LogGap::Known),
            measured: Seconds(1.0),
            utc_offset_s: 7200,
            levels: [-40.0; BAND_COUNT],
            correction: Db(0.0),
            period: (clock != LogClock::Unsynced).then_some(BandPeriod::Day),
            sensitivity: Some(Db(120.0)),
        })
        .collect();
    (spl, bands)
}

/// The converter's log samples are this build's logs: `samples/new` as written here, and
/// `samples/old` the same with the previous version's first line, which is all the
/// versions differ by. `AC2_UPDATE_FIXTURES=1` writes them.
#[test]
fn the_converters_log_samples_are_this_builds_logs() {
    use ac2_proto::spl_log::{self, SplLogInfo};
    use ac2_traces::band_log;
    let info = SplLogInfo {
        meas: MeasId(1),
        name: "FOH".into(),
        input: 0,
        mic: None,
        zone: "Europe/Helsinki".into(),
        started: WallNs(1_795_867_200_000_000_000),
    };
    let (spl_rows, band_rows) = log_rows();
    let spl = spl_log::export_csv(&info, &spl_rows);
    let bands = band_log::export_csv(&info, &band_rows);
    let old = |text: &str, line: &str| format!("{line}{}", &text[text.find('\n').unwrap()..]);
    let files = [
        ("new/logs/spl/1-1.csv", spl.clone()),
        ("new/logs/spl/1-1.bands.csv", bands.clone()),
        ("old/logs/spl/1-1.csv", old(&spl, "# ac2 spl log v3")),
        (
            "old/logs/spl/1-1.bands.csv",
            old(&bands, "# ac2 band log v2"),
        ),
    ];
    let root = samples().join("..");
    for (name, text) in &files {
        let p = root.join(name);
        if std::env::var_os("AC2_UPDATE_FIXTURES").is_some() {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        assert_eq!(&std::fs::read_to_string(&p).unwrap(), text, "{name}");
    }
    let read = spl_log::import_csv(spl.as_bytes()).unwrap();
    assert_eq!(read.rows, spl_rows);
    let read = band_log::import_csv(bands.as_bytes()).unwrap();
    assert_eq!(read.rows, band_rows);
}
