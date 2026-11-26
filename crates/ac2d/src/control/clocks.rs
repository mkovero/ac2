//! The clocks entity (`docs/design/multi-rig.md` §4): the capture clock's rate, measured by
//! the fan-out ([`crate::capture_clock`]), beside the system clock's status, read here.

use std::time::{Duration, Instant};

use ac2_proto::Change;
use ac2_proto::model::{Clocks, DeviceClock, RtcState, SampleClock, StampMap, SystemClock};
use ac2_proto::units::StreamEpoch;

use super::Control;
use crate::hostclock::{self, HostClock, SharedHostClock};

/// How often the system clock's status is read. The kernel's bound grows by half a
/// millisecond a second, so every read differs: reading more often would only commit more
/// often.
pub(super) const SYSTEM_EVERY: Duration = Duration::from_secs(5);

/// How often the time zone is read: a DST change or a reconfigured host shows within a
/// minute.
pub(super) const ZONE_EVERY: Duration = Duration::from_secs(60);

/// How often the RTC is read: a minute bounds how long a clock the RTC no longer agrees
/// with stays trusted, and how long a stepped clock waits for the RTC's word again.
pub(super) const RTC_EVERY: Duration = Duration::from_secs(60);

/// What the clocks entity is made from.
#[derive(Debug)]
pub(super) struct ClockWatch {
    system: SystemClock,
    next_system: Instant,
    rtc: RtcState,
    next_rtc: Instant,
    /// The newest reading of the capture clock and its stamp map, with the stream they are
    /// of.
    sample: Option<(StreamEpoch, SampleClock, Option<StampMap>)>,
    /// What the meter jobs read of the clocks, kept current here.
    pub(super) host: SharedHostClock,
    next_zone: Instant,
}

impl ClockWatch {
    /// The system clock and the RTC read now, from the daemon's sources: the next reads are
    /// a period away.
    pub(super) fn new(s: &crate::control::Setup) -> Self {
        let system = s.system_clock.read();
        let wall = s.wall_clock.clone();
        let rtc = s.rtc.read(wall.now_ns());
        let boot_id = hostclock::boot_id(&s.boot_id);
        Self {
            system,
            next_system: Instant::now() + SYSTEM_EVERY,
            rtc,
            next_rtc: Instant::now() + RTC_EVERY,
            sample: None,
            host: std::sync::Arc::new(HostClock::new(system, rtc, wall, boot_id, s.local_clock)),
            next_zone: Instant::now(),
        }
    }

    /// The clocks as read at start, before any audio opened.
    pub(super) fn at_start(&self) -> Clocks {
        Clocks {
            system: self.system,
            rtc: self.rtc,
            trust: self.host.trust(),
            capture: None,
            stamp_map: None,
        }
    }
}

impl Control {
    /// The fan-out of `epoch` measured the capture clock.
    pub(super) fn sample_clock(
        &mut self,
        epoch: StreamEpoch,
        rate: SampleClock,
        map: Option<StampMap>,
    ) {
        self.clocks.sample = Some((epoch, rate, map));
    }

    /// When the system clock is read next.
    pub(super) fn clocks_due(&self) -> Instant {
        self.clocks.next_system.min(self.clocks.next_rtc)
    }

    /// Reads the system clock when due, and commits the clocks when they changed.
    pub(super) fn clocks_tick(&mut self, now: Instant) {
        if now >= self.clocks.next_system {
            self.clocks.system = self.s.system_clock.read();
            self.clocks.host.set_system(self.clocks.system);
            self.clocks.next_system = now + SYSTEM_EVERY;
        }
        // Held against the boot clock here too, so a step shows without a running meter.
        self.clocks.host.trust();
        // A step seen (here or by a job): the RTC is asked again at once, so a clock set to
        // the RTC's time again (or set together with it) is trusted again without waiting
        // out the minute, and one that is not shows by how far it is off.
        let stepped = self.clocks.host.stepped() && self.clocks.rtc == RtcState::Valid;
        if now >= self.clocks.next_rtc || stepped {
            self.clocks.rtc = self.s.rtc.read(self.clocks.host.wall_ns());
            self.clocks.host.set_rtc(self.clocks.rtc);
            self.clocks.next_rtc = now + RTC_EVERY;
        }
        let trust = self.clocks.host.trust();
        if now >= self.clocks.next_zone {
            self.clocks.next_zone = now + ZONE_EVERY;
            let zone = hostclock::zone(self.s.local_clock, crate::util::wall_ns());
            if self.store.state().rig.zone != zone {
                self.commit_rig(|r| r.zone = zone);
            }
        }
        let capture = self.stream.as_ref().map(|r| DeviceClock {
            device: r.open.input_device.clone(),
            rate: if r.open.replay.is_some() {
                SampleClock::Synthetic
            } else {
                match self.clocks.sample {
                    Some((e, rate, _)) if e == r.epoch => rate,
                    _ => SampleClock::Measuring,
                }
            },
        });
        let c = Clocks {
            system: self.clocks.system,
            rtc: self.clocks.rtc,
            trust,
            capture,
            stamp_map: match (&self.stream, self.clocks.sample) {
                (Some(r), Some((e, _, map))) if e == r.epoch && r.open.replay.is_none() => map,
                _ => None,
            },
        };
        if self.store.state().clocks != c {
            self.commit(Change::Clocks(c));
        }
    }
}
