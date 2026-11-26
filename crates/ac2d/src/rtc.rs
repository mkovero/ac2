//! The host's real-time clock as the kernel gives it (`docs/design/protocol-next.md` §7).
//!
//! A meter without network keeps no synchronised clock, but the kernel set its clock from
//! a battery-backed RTC at boot, which kept the time while the power was off. Whether that
//! time can be trusted is read here, never inferred: some RTC's time reads, and it agrees
//! with the system clock. Linux gives each RTC's time in
//! `/sys/class/rtc/rtc<N>/since_epoch` (whole seconds, UTC): plain small files, readable
//! without privilege, where `/dev/rtc<N>` is not. A driver refuses the read while its chip
//! says its time is invalid (the PCF85063, for one, after its oscillator stopped for want
//! of power), so a time that reads is the chip's own.

use std::path::Path;

use ac2_proto::model::RtcState;

/// Most an RTC and the system clock may be apart and still agree, ms: the RTC's time is
/// whole seconds, and the kernel sets the clock from it at boot to the second.
pub(crate) const AGREE_MS: i64 = 2000;

/// The RTCs under `root` (a `/sys/class/rtc` tree) against the system clock now
/// (`wall_ns`, ns since the Unix epoch).
pub(crate) fn read_tree(root: &Path, wall_ns: u64) -> RtcState {
    let rd = match std::fs::read_dir(root) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RtcState::Absent,
        Err(_) => return RtcState::Invalid,
    };
    let mut rtcs: Vec<(u32, std::path::PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let n = name.to_str()?.strip_prefix("rtc")?.parse().ok()?;
            Some((n, e.path()))
        })
        .collect();
    if rtcs.is_empty() {
        return RtcState::Absent;
    }
    rtcs.sort();
    let wall_ms = i64::try_from(wall_ns / 1_000_000).unwrap_or(i64::MAX);
    let mut first = None;
    for (_, dir) in &rtcs {
        let Some(s) = since_epoch(&dir.join("since_epoch")) else {
            continue;
        };
        // The second the RTC reads is under way: its middle is the best guess of now.
        let by_ms = s.saturating_mul(1000).saturating_add(500) - wall_ms;
        if by_ms.abs() <= AGREE_MS {
            return RtcState::Valid;
        }
        first.get_or_insert(by_ms);
    }
    match first {
        Some(by_ms) => RtcState::Disagrees {
            by_s: (by_ms as f64 / 1000.0).round() as i64,
        },
        None => RtcState::Invalid,
    }
}

/// An RTC's `since_epoch`: `None` when the read fails or gives no count of seconds.
fn since_epoch(p: &Path) -> Option<i64> {
    let s = std::fs::read_to_string(p).ok()?;
    let n: u64 = s.trim().parse().ok()?;
    i64::try_from(n).ok().filter(|n| *n < i64::MAX / 1000)
}

/// The host's RTCs now: Linux reads the kernel's tree.
#[cfg(target_os = "linux")]
pub(crate) fn read_os(wall_ns: u64) -> RtcState {
    read_tree(Path::new("/sys/class/rtc"), wall_ns)
}

/// The host's RTCs now: macOS and Windows keep the clock themselves and give no RTC's time.
#[cfg(not(target_os = "linux"))]
pub(crate) fn read_os(_wall_ns: u64) -> RtcState {
    RtcState::NotRead
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_S: u64 = 1_790_000_000;
    const NOW: u64 = NOW_S * 1_000_000_000 + 300_000_000;

    fn tree(rtcs: &[(&str, Option<&str>)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        for (name, since) in rtcs {
            let r = d.path().join(name);
            std::fs::create_dir_all(&r).unwrap_or_else(|e| panic!("{e}"));
            std::fs::write(r.join("hctosys"), "1\n").unwrap_or_else(|e| panic!("{e}"));
            match since {
                Some(s) => std::fs::write(r.join("since_epoch"), s),
                // A read the driver refuses: a directory there fails the read as EINVAL
                // does, which a plain file cannot be made to do.
                None => std::fs::create_dir(r.join("since_epoch")),
            }
            .unwrap_or_else(|e| panic!("{e}"));
        }
        d
    }

    #[test]
    fn no_tree_or_no_rtc_in_it_is_absent() {
        let d = tree(&[]);
        assert_eq!(read_tree(&d.path().join("missing"), NOW), RtcState::Absent);
        assert_eq!(read_tree(d.path(), NOW), RtcState::Absent);
        std::fs::create_dir(d.path().join("alarmtimer")).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(read_tree(d.path(), NOW), RtcState::Absent);
    }

    #[test]
    fn a_refused_read_or_garbage_is_invalid() {
        let d = tree(&[("rtc0", None)]);
        assert_eq!(read_tree(d.path(), NOW), RtcState::Invalid);
        for junk in ["", "abc\n", "-5\n", "1.5\n", "99999999999999999999999\n"] {
            let d = tree(&[("rtc0", Some(junk))]);
            assert_eq!(read_tree(d.path(), NOW), RtcState::Invalid, "{junk:?}");
        }
    }

    #[test]
    fn an_agreeing_rtc_is_valid() {
        for s in [NOW_S - 1, NOW_S, NOW_S + 1] {
            let d = tree(&[("rtc0", Some(&format!("{s}\n")))]);
            assert_eq!(read_tree(d.path(), NOW), RtcState::Valid, "{s}");
        }
    }

    #[test]
    fn a_disagreeing_rtc_says_by_how_much() {
        let d = tree(&[("rtc0", Some(&format!("{}\n", NOW_S + 3)))]);
        assert_eq!(read_tree(d.path(), NOW), RtcState::Disagrees { by_s: 3 });
        let d = tree(&[("rtc0", Some(&format!("{}\n", NOW_S - 1800)))]);
        assert_eq!(
            read_tree(d.path(), NOW),
            RtcState::Disagrees { by_s: -1800 }
        );
    }

    /// Any RTC that agrees will do; disagreeing, the first in number order is told.
    #[test]
    fn of_several_rtcs_one_agreeing_is_enough() {
        let ok = format!("{NOW_S}\n");
        let off = format!("{}\n", NOW_S + 60);
        let far = format!("{}\n", NOW_S + 7200);
        let d = tree(&[("rtc1", Some(&ok)), ("rtc0", None)]);
        assert_eq!(read_tree(d.path(), NOW), RtcState::Valid);
        let d = tree(&[("rtc10", Some(&far)), ("rtc2", Some(&off)), ("rtc0", None)]);
        assert_eq!(read_tree(d.path(), NOW), RtcState::Disagrees { by_s: 60 });
    }
}
