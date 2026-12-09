//! The stimulus lease: acquiring, checking and refreshing it, and what ends it (expiry, a
//! trip of the output path's gate, the network, a revoked key).

use std::time::Instant;

use ac2_audio::Slot;
use ac2_proto::model::{GenAction, Lease as WireLease, SweepFailure};
use ac2_proto::units::LeaseToken;
use ac2_proto::{ErrorCode, ErrorDetail, ProtoError, ReplyBody};

use crate::route::Peer;
use crate::util::{perr_detail, random_u128};

use super::generator::describe;
use super::{Control, Lease, lease_required};

impl Control {
    pub(super) fn wire_lease(&self, token: LeaseToken) -> WireLease {
        WireLease {
            lease_token: token,
            expires_in_ms: u32::try_from(self.s.lease_expiry.as_millis()).unwrap_or(u32::MAX),
            lease: self.generator.lease.unwrap_or_default(),
        }
    }

    pub(super) fn lease_check(&self, client: &Peer, token: LeaseToken) -> Result<(), ProtoError> {
        match &self.out.lease {
            Some(l) if l.token == token && l.owner == *client && l.deadline > Instant::now() => {
                Ok(())
            }
            _ => Err(lease_required()),
        }
    }

    pub(super) fn check_lease(&mut self, now: Instant) {
        if self.out.lease.as_ref().is_some_and(|l| l.deadline <= now) {
            self.end_lease("expired");
        }
    }

    /// The control loop was blocked since `since` in a backend call (opening a stream):
    /// the lease holder's refreshes waited unanswered meanwhile, which is no sign it walked
    /// away, so that time does not count against its lease. Only the lease moves: every
    /// call that blocks closes or replaces the stream the gate guards, so no stimulus plays
    /// on through the excused time.
    pub(super) fn excuse_blocked(&mut self, since: Instant) {
        if let Some(l) = &mut self.out.lease {
            l.deadline += since.elapsed();
        }
    }

    /// The network went off, moved or failed: a network client holding the lease can no
    /// longer refresh or stop it, so its stimulus must not play on for the rest of the lease.
    pub(super) fn drop_network_lease(&mut self) {
        if self.out.lease.as_ref().is_some_and(|l| !l.owner.is_local()) {
            self.end_lease("ended with the network");
        }
    }

    /// Client key `key` was revoked or made a viewer: its connections are cut, so a lease
    /// it holds ends now for the same reason (a viewer never holds the lease).
    pub(super) fn drop_lease_of_key(&mut self, key: &ac2_zmq::PublicKey) {
        if self
            .out
            .lease
            .as_ref()
            .is_some_and(|l| l.owner.curve().is_some_and(|(_, k)| k == key))
        {
            self.end_lease("ended with its key revoked or made a viewer");
        }
    }

    /// Takes the lease away from its holder: output faded out, disarmed, audited as an
    /// expiry of that owner's lease.
    fn end_lease(&mut self, why: &str) {
        let owner = self.out.lease.take().map(|l| l.owner);
        tracing::warn!(
            "stimulus lease of {} {why}: output muted",
            owner.as_ref().map_or_else(|| "?".to_owned(), describe)
        );
        self.abort_runs(SweepFailure::LeaseExpired, "the stimulus lease expired");
        self.stop_output();
        let mut g = self.generator.clone();
        g.owner = None;
        g.owner_local = false;
        g.armed = false;
        g.firing = false;
        self.audit(&mut g, GenAction::Expiry, owner.as_ref());
        self.commit_gen(g);
    }

    /// The output path muted itself on an expired gate, or never started a fire: whatever
    /// the control side believed, the stimulus is silent, so the state must not say firing.
    /// A trip disarms with an expiry audit, and the lease goes with it; a dropped fire of
    /// the source in place stops the generator, armed still.
    pub(super) fn check_muted(&mut self) {
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        let tripped = rt.gen_handle.take_tripped(Slot::FIRST);
        let dropped = rt
            .gen_handle
            .take_dropped(Slot::FIRST)
            .is_some_and(|g| Some(g) == self.out.generation);
        if !self.generator.firing {
            return;
        }
        if dropped && !tripped {
            self.fire_dropped();
            return;
        }
        if !tripped {
            return;
        }
        let owner = self.out.lease.take().map(|l| l.owner);
        tracing::warn!(
            "stimulus lease of {} expired: output muted",
            owner.as_ref().map_or_else(|| "?".to_owned(), describe)
        );
        self.abort_runs(SweepFailure::LeaseExpired, "the stimulus lease expired");
        self.stop_output();
        let mut g = self.generator.clone();
        g.owner = None;
        g.owner_local = false;
        g.armed = false;
        g.firing = false;
        self.audit(&mut g, GenAction::Expiry, owner.as_ref());
        self.commit_gen(g);
    }

    /// The samples the open stream's output path limited, into the state when the count
    /// moved. Read at the keepalive's pace: a level path gone wrong limits every block, and
    /// one commit per keepalive keeps the state from flooding every client meanwhile.
    pub(super) fn check_limited(&mut self) {
        let n = self
            .stream
            .as_ref()
            .map_or(0, |rt| rt.gen_handle.limited_samples());
        if n != self.generator.limited {
            let mut g = self.generator.clone();
            g.limited = n;
            self.commit_gen(g);
        }
    }

    /// Injected faults: a stop of the output path's own overtakes the fire just issued, or
    /// an output limit tightened far below it.
    #[cfg(feature = "fault-injection")]
    pub(super) fn overtake_fault(&self) {
        if crate::fault::take_overtake_fire(self.s.incarnation)
            && let Some(rt) = &self.stream
        {
            rt.gen_handle.stop(Slot::FIRST);
        }
        if crate::fault::take_clamp_fire(self.s.incarnation)
            && let Some(rt) = &self.stream
            && let Ok(tiny) = ac2_audio::MaxLevel::from_peak_db(-90.0)
        {
            rt.gen_handle.set_max_level(tiny);
        }
    }

    /// The output path dropped the fire of the source in place (a stop overtook it, or the
    /// source never reached the callback): nothing sounds, so the generator is no longer
    /// firing; it stays armed, so a new fire can try again.
    fn fire_dropped(&mut self) {
        tracing::warn!("the output path dropped the generator's fire: it did not start");
        self.abort_runs(SweepFailure::Stopped, "the stimulus did not start");
        self.stop_output();
        self.firing_lost();
    }

    /// The output is silent though the state says firing: no longer firing, still armed.
    pub(super) fn firing_lost(&mut self) {
        let mut g = self.generator.clone();
        g.firing = false;
        self.audit(&mut g, GenAction::Stop, None);
        self.commit_gen(g);
    }

    pub(super) fn gen_acquire(
        &mut self,
        client: &Peer,
        force: bool,
    ) -> Result<ReplyBody, ProtoError> {
        self.check_lease(Instant::now());
        let mut g = self.generator.clone();
        // Ownership is bound to the authenticated key, but a lease belongs to one client
        // instance: the one holding its token. An acquisition carries no token, so it is
        // always a new instance (a reconnect, or another process with the same key) and
        // must never inherit armed or firing output it did not set. Whatever the old lease
        // drove fades out and disarms first; the new holder arms and fires explicitly.
        let action = match &self.out.lease {
            Some(l) if l.owner != *client && !force => {
                return Err(perr_detail(
                    ErrorCode::LeaseHeld,
                    format!("{} holds the stimulus lease", l.owner.id().0),
                    ErrorDetail::LeaseHeld {
                        owner: l.owner.id().clone(),
                    },
                ));
            }
            Some(l) if l.owner != *client => GenAction::Force,
            _ => GenAction::Acquire,
        };
        if self.out.lease.is_some() || g.armed || g.firing {
            let why = if action == GenAction::Force {
                "another client took the stimulus over"
            } else {
                "the stimulus lease was acquired again"
            };
            self.abort_runs(SweepFailure::Stopped, why);
            self.stop_output();
            g.armed = false;
            g.firing = false;
            g.detecting = self.generator.detecting;
        }
        let token = LeaseToken(random_u128());
        let deadline = Instant::now() + self.s.lease_expiry;
        self.out.lease = Some(Lease {
            token,
            owner: client.clone(),
            deadline,
        });
        g.owner = Some(client.id().clone());
        g.owner_local = client.is_local();
        // No lease id: the commit names the new lease by its rev.
        g.lease = None;
        self.audit(&mut g, action, Some(client));
        self.commit_gen(g);
        Ok(ReplyBody::Lease(self.wire_lease(token)))
    }

    /// The lease's deadline moved out by a command under it.
    pub(super) fn refresh_deadline(&mut self) -> Instant {
        let deadline = Instant::now() + self.s.lease_expiry;
        if let Some(l) = &mut self.out.lease {
            l.deadline = deadline;
        }
        deadline
    }
}
