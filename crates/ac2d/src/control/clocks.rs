//! The clocks entity (`docs/design/multi-rig.md` §4): the capture clock's rate, measured by
//! the fan-out ([`crate::capture_clock`]), beside the system clock's status, read here.

use std::time::{Duration, Instant};

use ac2_proto::Change;
use ac2_proto::model::{
    Clocks, DeviceClock, RtcState, SampleClock, StampMap, StampWatch, SystemClock,
};
use ac2_proto::units::StreamEpoch;

use super::Control;
use super::remote::capture_stamps;
use crate::hostclock::{self, HostClock, SharedHostClock};
use crate::quantise::watch_micros;

/// How often the system clock's status is read. The kernel's bound grows by half a
/// millisecond a second, so every read differs: reading more often would only commit more
/// often.
pub(super) const SYSTEM_EVERY: Duration = Duration::from_secs(5);

/// How often the time zone is read: a DST change or a reconfigured host shows within a
/// minute.
pub(super) const ZONE_EVERY: Duration = Duration::from_secs(60);

/// How often the RTC is read: a minute bounds how long an RTC that stopped, jumped or lost
/// its time is still published as vouching (the clock's own continuity is held against the
/// boot clock every second), and how long a stepped clock waits for the RTC's word again.
pub(super) const RTC_EVERY: Duration = Duration::from_secs(60);

/// How soon the RTC is read again when the clocks could not be read together (a stall at
/// every try): the stall is past by then, and waiting out the minute would leave a stepped
/// clock unanswered that long.
const RTC_RETRY: Duration = Duration::from_secs(1);

/// What the clocks entity is made from.
#[derive(Debug)]
pub(super) struct ClockWatch {
    system: SystemClock,
    next_system: Instant,
    rtc: RtcState,
    next_rtc: Instant,
    /// An earlier daemon's vouch on this boot is still to be taken over: at the first RTC
    /// reading, which a stall can put off past the start.
    inherit: bool,
    /// The newest reading of the capture clock and its stamp map, with the stream they are
    /// of.
    sample: Option<(
        StreamEpoch,
        SampleClock,
        Option<StampMap>,
        Option<StampWatch>,
    )>,
    /// What the meter jobs read of the clocks, kept current here.
    pub(super) host: SharedHostClock,
    next_zone: Instant,
}

impl ClockWatch {
    /// The system clock and the RTC read now, from the daemon's sources: the next reads are
    /// a period away.
    pub(super) fn new(s: &crate::control::Setup) -> Self {
        let system = s.system_clock.read();
        let boot_id = hostclock::boot_id(&s.boot_id);
        let host = HostClock::new(system, s.wall_clock.clone(), boot_id, s.local_clock)
            .keeping_vouch(s.rtc_vouch.clone());
        let mut inherit = true;
        let read = read_rtc(&host, &s.rtc, &mut inherit);
        // Published until the first reading when a stall put it off: the RTC not read yet.
        let rtc = read.unwrap_or(RtcState::NotRead);
        Self {
            system,
            next_system: Instant::now() + SYSTEM_EVERY,
            rtc,
            next_rtc: Instant::now() + if read.is_some() { RTC_EVERY } else { RTC_RETRY },
            inherit,
            sample: None,
            host: std::sync::Arc::new(host),
            next_zone: Instant::now(),
        }
    }

    /// The clocks as read at start, before any audio opened.
    pub(super) fn at_start(&self) -> Clocks {
        Clocks {
            system: self.system,
            rtc: self.rtc,
            capture: None,
            stamp_map: None,
            stamp_watch: None,
        }
    }
}

/// Reads the RTC against the clocks read together now ([`HostClock::read_rtc`]), first
/// taking over the vouch an earlier daemon made on this boot while `inherit` says it is
/// still to be tried: a daemon started again goes on from it, the drift since counted,
/// rather than holding the RTC to a fresh 2 s. `None` when a stall came between every try.
fn read_rtc(
    host: &HostClock,
    rtc: &crate::config::RtcSource,
    inherit: &mut bool,
) -> Option<RtcState> {
    let at = host.sample();
    if let Some(at) = at
        && std::mem::take(inherit)
    {
        host.inherit(at);
    }
    host.read_rtc(at, |wall_ns| rtc.read(wall_ns))
}

impl Control {
    /// The fan-out of `epoch` measured the capture clock.
    pub(super) fn sample_clock(
        &mut self,
        epoch: StreamEpoch,
        rate: SampleClock,
        map: Option<StampMap>,
        watch: Option<StampWatch>,
    ) {
        self.clocks.sample = Some((epoch, rate, map, watch));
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
            if let Some(rt) = &self.stream {
                rt.fanout.system_clock(self.clocks.system);
            }
            self.clocks.next_system = now + SYSTEM_EVERY;
        }
        // Held against the boot clock here too, so a step shows without a running meter.
        self.clocks.host.trust();
        self.clocks.host.drop_vouch_if_stepped();
        // A step seen (here or by a job): the RTC is asked again at once, so a clock set to
        // the RTC's time again (or set together with it) is trusted again without waiting
        // out the minute, and one that is not shows by how far it is off. Either way the
        // published RTC state is no longer `valid` for a clock the RTC does not cover, which
        // is what lets a client take the trust from the system clock and the RTC alone.
        let stepped = self.clocks.host.stepped() && self.clocks.rtc == RtcState::Valid;
        if now >= self.clocks.next_rtc || stepped {
            // Read on this thread: a hung I2C bus stalls this read about a second, which
            // once a minute only delays commands; the meters' audio and jobs do not wait.
            match read_rtc(&self.clocks.host, &self.s.rtc, &mut self.clocks.inherit) {
                Some(rtc) => {
                    self.clocks.rtc = rtc;
                    self.clocks.next_rtc = now + RTC_EVERY;
                }
                None => self.clocks.next_rtc = now + RTC_RETRY,
            }
        }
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
                    Some((e, rate, ..)) if e == r.epoch => rate,
                    _ => SampleClock::Measuring,
                }
            },
        });
        let c = Clocks {
            system: self.clocks.system,
            rtc: self.clocks.rtc,
            capture,
            stamp_map: match (&self.stream, self.clocks.sample) {
                (Some(r), Some((e, _, map, _))) if e == r.epoch && r.open.replay.is_none() => map,
                _ => None,
            },
            // A backend that stamps no capture gives the watch nothing to watch.
            stamp_watch: match (&self.stream, self.clocks.sample) {
                (Some(r), _) if r.open.replay.is_some() || !capture_stamps(r.open.backend) => None,
                (Some(r), Some((e, .., w))) if e == r.epoch => w.map(watch_micros),
                (Some(_), _) => Some(watch_micros(crate::fanout::opening_watch())),
                (None, _) => None,
            },
        };
        if self.store.state().clocks != c {
            self.commit(Change::Clocks(c));
        }
    }
}
