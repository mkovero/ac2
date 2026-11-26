//! The host's real-time clock as the kernel gives it (`docs/design/protocol-next.md` §7).
//!
//! A meter without network keeps no synchronised clock, but the kernel set its clock from
//! a battery-backed RTC at boot, which kept the time while the power was off. Whether that
//! time can be trusted is read here, never inferred: the RTC's time reads, and it agrees
//! with the system clock. Linux gives each RTC's time in
//! `/sys/class/rtc/rtc<N>/since_epoch` (whole seconds, UTC): plain small files, readable
//! without privilege, where `/dev/rtc<N>` is not. A driver refuses the read while its chip
//! says its time is invalid (the PCF85063, for one, after its oscillator stopped for want
//! of power), so a time that reads is the chip's own.
//!
//! Only one RTC is asked: the one the kernel set the clock from at boot (its `hctosys`
//! reads 1), else the lowest-numbered, which is the one the kernel would take. Another
//! RTC proves nothing: a SoC's volatile RTC is set from the system clock once that runs,
//! so it agrees by construction while the battery-backed one has lost its time.
//!
//! What a reading means for the clock is decided by [`crate::hostclock::HostClock`]: it
//! knows since when the RTC vouches for the clock and whether the clock was stepped since.

use std::path::Path;

use ac2_proto::model::RtcState;

/// Most an RTC and the system clock may be apart for the RTC to vouch for the clock
/// afresh, ms: the RTC's time is whole seconds, and the kernel sets the clock from it at
/// boot to the second.
pub(crate) const AGREE_MS: i64 = 2000;

/// What one read of the RTC gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RtcReading {
    /// The host has no RTC.
    Absent,
    /// The RTC gives no time (a refused read, or not a count of seconds).
    Invalid,
    /// The RTC's time minus the system clock's, ms.
    Time { by_ms: i64 },
    /// Not read on this OS (macOS, Windows: only their build gives it).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    NotRead,
}

impl RtcReading {
    /// The state this reading gives when the RTC and the clock may be `bound_ms` apart.
    pub(crate) fn within(self, bound_ms: i64) -> RtcState {
        match self {
            Self::Absent => RtcState::Absent,
            Self::Invalid => RtcState::Invalid,
            Self::NotRead => RtcState::NotRead,
            Self::Time { by_ms } if by_ms.abs() <= bound_ms => RtcState::Valid,
            Self::Time { by_ms } => RtcState::Disagrees {
                by_s: (by_ms as f64 / 1000.0).round() as i64,
            },
        }
    }
}

impl RtcReading {
    /// The reading that gives `state` to a clock the RTC has yet to vouch for.
    #[cfg(test)]
    pub(crate) fn stating(state: RtcState) -> Self {
        match state {
            RtcState::Absent => Self::Absent,
            RtcState::Invalid => Self::Invalid,
            RtcState::Disagrees { by_s } => Self::Time { by_ms: by_s * 1000 },
            RtcState::Valid => Self::Time { by_ms: 0 },
            RtcState::NotRead => Self::NotRead,
        }
    }
}

/// The RTC under `root` (a `/sys/class/rtc` tree) that vouches for the clock, against
/// the system clock at `wall_ns` (ns since the Unix epoch).
pub(crate) fn read_tree(root: &Path, wall_ns: u64) -> RtcReading {
    let rd = match std::fs::read_dir(root) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RtcReading::Absent,
        Err(_) => return RtcReading::Invalid,
    };
    let mut rtcs: Vec<(u32, std::path::PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let n = name.to_str()?.strip_prefix("rtc")?.parse().ok()?;
            Some((n, e.path()))
        })
        .collect();
    rtcs.sort();
    let set_clock =
        |dir: &Path| std::fs::read_to_string(dir.join("hctosys")).is_ok_and(|s| s.trim() == "1");
    let Some((_, dir)) = rtcs
        .iter()
        .find(|(_, d)| set_clock(d))
        .or_else(|| rtcs.first())
    else {
        return RtcReading::Absent;
    };
    let Some(s) = since_epoch(&dir.join("since_epoch")) else {
        return RtcReading::Invalid;
    };
    let wall_ms = i64::try_from(wall_ns / 1_000_000).unwrap_or(i64::MAX);
    // The second the RTC reads is under way: its middle is the best guess of now.
    RtcReading::Time {
        by_ms: s.saturating_mul(1000).saturating_add(500) - wall_ms,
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
pub(crate) fn read_os(wall_ns: u64) -> RtcReading {
    read_tree(Path::new("/sys/class/rtc"), wall_ns)
}

/// The host's RTCs now: macOS and Windows keep the clock themselves and give no RTC's time.
#[cfg(not(target_os = "linux"))]
pub(crate) fn read_os(_wall_ns: u64) -> RtcReading {
    RtcReading::NotRead
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_S: u64 = 1_790_000_000;
    const NOW: u64 = NOW_S * 1_000_000_000 + 300_000_000;

    /// The tree read at `NOW`, as a clock the RTC has yet to vouch for takes it.
    fn read(root: &Path) -> RtcState {
        read_tree(root, NOW).within(AGREE_MS)
    }

    /// A tree of RTCs: name, `hctosys` (`None`: no such file), `since_epoch` (`None`: a
    /// refused read).
    fn tree_of(rtcs: &[(&str, Option<&str>, Option<&str>)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        for (name, hctosys, since) in rtcs {
            let r = d.path().join(name);
            std::fs::create_dir_all(&r).unwrap_or_else(|e| panic!("{e}"));
            if let Some(h) = hctosys {
                std::fs::write(r.join("hctosys"), h).unwrap_or_else(|e| panic!("{e}"));
            }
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

    /// RTCs that each set the clock at boot, as a single one does.
    fn tree(rtcs: &[(&str, Option<&str>)]) -> tempfile::TempDir {
        let all: Vec<_> = rtcs.iter().map(|(n, s)| (*n, Some("1\n"), *s)).collect();
        tree_of(&all)
    }

    #[test]
    fn no_tree_or_no_rtc_in_it_is_absent() {
        let d = tree(&[]);
        assert_eq!(read(&d.path().join("missing")), RtcState::Absent);
        assert_eq!(read(d.path()), RtcState::Absent);
        std::fs::create_dir(d.path().join("alarmtimer")).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(read(d.path()), RtcState::Absent);
    }

    #[test]
    fn a_refused_read_or_garbage_is_invalid() {
        let d = tree(&[("rtc0", None)]);
        assert_eq!(read(d.path()), RtcState::Invalid);
        for junk in ["", "abc\n", "-5\n", "1.5\n", "99999999999999999999999\n"] {
            let d = tree(&[("rtc0", Some(junk))]);
            assert_eq!(read(d.path()), RtcState::Invalid, "{junk:?}");
        }
    }

    #[test]
    fn an_agreeing_rtc_is_valid() {
        for s in [NOW_S - 1, NOW_S, NOW_S + 1] {
            let d = tree(&[("rtc0", Some(&format!("{s}\n")))]);
            assert_eq!(read(d.path()), RtcState::Valid, "{s}");
        }
    }

    #[test]
    fn a_disagreeing_rtc_says_by_how_much() {
        let d = tree(&[("rtc0", Some(&format!("{}\n", NOW_S + 3)))]);
        assert_eq!(read(d.path()), RtcState::Disagrees { by_s: 3 });
        let d = tree(&[("rtc0", Some(&format!("{}\n", NOW_S - 1800)))]);
        assert_eq!(read(d.path()), RtcState::Disagrees { by_s: -1800 });
    }

    /// Only the RTC that set the clock at boot is asked: a volatile one beside it, set from
    /// the system clock and so agreeing, never vouches while the battery-backed one is
    /// invalid or off.
    #[test]
    fn only_the_rtc_that_set_the_clock_vouches() {
        let ok = format!("{NOW_S}\n");
        let off = format!("{}\n", NOW_S + 60);
        let d = tree_of(&[
            ("rtc0", Some("1\n"), None),
            ("rtc1", Some("0\n"), Some(&ok)),
        ]);
        assert_eq!(read(d.path()), RtcState::Invalid);
        let d = tree_of(&[
            ("rtc0", Some("1\n"), Some(&off)),
            ("rtc1", Some("0\n"), Some(&ok)),
        ]);
        assert_eq!(read(d.path()), RtcState::Disagrees { by_s: 60 });
        // The one that set the clock need not be the first.
        let d = tree_of(&[
            ("rtc0", Some("0\n"), Some(&off)),
            ("rtc2", Some("1\n"), Some(&ok)),
        ]);
        assert_eq!(read(d.path()), RtcState::Valid);
        let d = tree_of(&[
            ("rtc0", Some("0\n"), Some(&ok)),
            ("rtc2", Some("1\n"), None),
        ]);
        assert_eq!(read(d.path()), RtcState::Invalid);
    }

    /// No RTC set the clock (or none says): the lowest-numbered is asked, by number, not by
    /// name order, and no other.
    #[test]
    fn without_one_that_set_the_clock_the_lowest_numbered_is_asked() {
        let ok = format!("{NOW_S}\n");
        let far = format!("{}\n", NOW_S + 7200);
        let d = tree_of(&[("rtc10", None, Some(&ok)), ("rtc2", None, Some(&far))]);
        assert_eq!(read(d.path()), RtcState::Disagrees { by_s: 7200 });
        let d = tree_of(&[
            ("rtc0", Some("0\n"), None),
            ("rtc1", Some("0\n"), Some(&ok)),
        ]);
        assert_eq!(read(d.path()), RtcState::Invalid);
        let d = tree_of(&[("rtc1", None, Some(&ok)), ("rtc3", None, None)]);
        assert_eq!(read(d.path()), RtcState::Valid);
    }
}
