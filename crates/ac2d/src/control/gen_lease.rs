//! The stimulus leases: one per client instance, never exclusive, liveness only. A fire puts
//! the generator's slot under the firing lease's gate; a refresh moves the gate of every
//! slot that lease last fired. A lease ends by expiry, a trip of a gate it opened, release,
//! the network or a revoked key, all alike: the generators it last fired fade out, a
//! measurement's back to plain armed with its outputs reserved, an ad-hoc one disarmed.

use std::time::Instant;

use ac2_audio::Slot;
use ac2_proto::model::{GenAction, GenKey, Lease as WireLease, LeaseInfo, SweepFailure};
use ac2_proto::units::{LeaseToken, Rev};
use ac2_proto::{ProtoError, ReplyBody};

use crate::route::Peer;
use crate::util::random_u128;

use super::gen_slots::Gate;
use super::generator::describe;
use super::{Control, Lease, lease_required};

impl Control {
    /// The leases as the state lists them.
    pub(super) fn lease_infos(&self) -> Vec<LeaseInfo> {
        self.out
            .leases
            .iter()
            .map(|l| LeaseInfo {
                lease: l.id,
                client: l.owner.id().clone(),
                local: l.owner.is_local(),
            })
            .collect()
    }

    pub(super) fn wire_lease(&self, token: LeaseToken) -> WireLease {
        WireLease {
            lease_token: token,
            expires_in_ms: u32::try_from(self.s.lease_expiry.as_millis()).unwrap_or(u32::MAX),
            lease: self
                .out
                .leases
                .iter()
                .find(|l| l.token == token)
                .map_or_else(Rev::default, |l| l.id),
        }
    }

    /// The id of `client`'s lease of `token`, while it is alive.
    pub(super) fn lease_check(&self, client: &Peer, token: LeaseToken) -> Result<Rev, ProtoError> {
        self.out
            .leases
            .iter()
            .find(|l| l.token == token && l.owner == *client && l.deadline > Instant::now())
            .map(|l| l.id)
            .ok_or_else(lease_required)
    }

    /// Lease `id`'s deadline moved out by a command under it, and with it the gate of every
    /// slot it last fired. Returns the gate a fire under it plays under.
    pub(super) fn refresh_lease(&mut self, id: Rev) -> Gate {
        let deadline = Instant::now() + self.s.lease_expiry;
        if let Some(l) = self.out.leases.iter_mut().find(|l| l.id == id) {
            l.deadline = deadline;
        }
        if let Some(rt) = &self.stream {
            for s in self.out.slots.iter().filter(|s| s.fired_by == Some(id)) {
                rt.gen_handle.refresh(s.slot, deadline);
            }
        }
        Gate {
            lease: Some(id),
            deadline,
        }
    }

    pub(super) fn check_lease(&mut self, now: Instant) {
        let due: Vec<Rev> = self
            .out
            .leases
            .iter()
            .filter(|l| l.deadline <= now)
            .map(|l| l.id)
            .collect();
        for id in due {
            self.end_lease(id, GenAction::Expiry, "expired: its generators muted");
        }
    }

    /// The soonest lease deadline, for the loop's wake.
    pub(super) fn lease_due(&self) -> Option<Instant> {
        self.out.leases.iter().map(|l| l.deadline).min()
    }

    /// The control loop was blocked since `since` in a backend call (opening a stream):
    /// the lease holders' refreshes waited unanswered meanwhile, which is no sign they
    /// walked away, so that time does not count against their leases. Only the leases move:
    /// every call that blocks closes or replaces the stream the gates guard, so no stimulus
    /// plays on through the excused time.
    pub(super) fn excuse_blocked(&mut self, since: Instant) {
        let d = since.elapsed();
        for l in &mut self.out.leases {
            l.deadline += d;
        }
    }

    /// The network went off, moved or failed: a network client can no longer refresh or
    /// stop its generators, so they must not play on for the rest of its lease.
    pub(super) fn drop_network_lease(&mut self) {
        let ids: Vec<Rev> = self
            .out
            .leases
            .iter()
            .filter(|l| !l.owner.is_local())
            .map(|l| l.id)
            .collect();
        for id in ids {
            self.end_lease(id, GenAction::Expiry, "ended with the network");
        }
    }

    /// Client key `key` was revoked or made a viewer: its connections are cut, so its
    /// leases end now for the same reason (a viewer never holds one).
    pub(super) fn drop_lease_of_key(&mut self, key: &ac2_zmq::PublicKey) {
        let ids: Vec<Rev> = self
            .out
            .leases
            .iter()
            .filter(|l| l.owner.curve().is_some_and(|(_, k)| k == key))
            .map(|l| l.id)
            .collect();
        for id in ids {
            self.end_lease(
                id,
                GenAction::Expiry,
                "ended with its key revoked or made a viewer",
            );
        }
    }

    /// The generator a sweep or dynamics run in progress plays.
    pub(super) fn run_key(&self) -> Option<GenKey> {
        let sweep = self
            .sweep
            .as_ref()
            .filter(|s| s.run.active())
            .map(|s| s.run.meas);
        let dynamics = self
            .dynamics
            .as_ref()
            .filter(|d| d.run.active())
            .map(|d| d.run.meas);
        sweep.or(dynamics).map(|meas| GenKey::Meas { meas })
    }

    /// Lease `id` ended (`action`: an expiry or a release): the generators it last fired
    /// fade out, a run among them aborted; a measurement's stays armed with its outputs
    /// (arming reserved them), an ad-hoc one it fired or that it names is disarmed. Its
    /// client's loopback burst is cut.
    pub(super) fn end_lease(&mut self, id: Rev, action: GenAction, why: &str) {
        let Some(i) = self.out.leases.iter().position(|l| l.id == id) else {
            return;
        };
        let lease = self.out.leases.remove(i);
        tracing::warn!("stimulus lease of {} {why}", describe(&lease.owner));
        self.refuse_waiting_arms(Some(id), "its client's lease ended");
        if self
            .pending
            .detecting
            .as_ref()
            .is_some_and(|d| d.reply.client == lease.owner)
        {
            self.cut_burst();
        }
        let fired: Vec<GenKey> = self
            .out
            .slots
            .iter()
            .filter(|s| s.fired_by == Some(id))
            .map(|s| s.key)
            .collect();
        if self.run_key().is_some_and(|k| fired.contains(&k)) {
            let (reason, msg) = match action {
                GenAction::Expiry => (SweepFailure::LeaseExpired, "the stimulus lease expired"),
                _ => (SweepFailure::Stopped, "the stimulus lease was released"),
            };
            self.abort_runs(reason, msg);
        }
        let mut g = self.generator.clone();
        for k in &fired {
            self.silence(*k);
            if let Some(v) = g.voice_mut(*k) {
                v.firing = false;
            }
        }
        let adhoc: Vec<GenKey> = g
            .voices
            .iter()
            .map(|v| v.key)
            .filter(|k| match k {
                GenKey::Adhoc { lease } => *lease == id || fired.contains(k),
                GenKey::Meas { .. } => false,
            })
            .collect();
        for k in adhoc {
            g.remove(k);
            self.release_slot(k);
        }
        g.detecting = self.generator.detecting;
        self.audit(&mut g, action, Some(&lease.owner), None);
        self.commit_gen(g);
    }

    /// Drains what the output path did on its own before a command acts: a slot whose gate
    /// passed faded out and latched silent (its lease ends, as an expiry), and a fire the
    /// path dropped (a stop overtook it, or its source never arrived) never started, so
    /// the state never says firing while the output is silent. Outputs whose fade ended
    /// are let go first, so a claim is checked against the fades as they stand.
    pub(super) fn check_muted(&mut self) {
        let Some(rt) = self.stream.as_mut() else {
            return;
        };
        rt.settle();
        let rt = &*rt;
        let mut tripped = Vec::new();
        let mut dropped = Vec::new();
        for i in 0..rt.output_channels {
            let slot = Slot::new(i);
            let t = rt.gen_handle.take_tripped(slot);
            let d = rt.gen_handle.take_dropped(slot);
            let Some(s) = self.out.slots.iter().find(|s| s.slot == slot) else {
                continue;
            };
            if t {
                tripped.push((s.key, s.fired_by));
            } else if d.is_some() && d == s.generation {
                dropped.push(s.key);
            }
        }
        for (key, lease) in tripped {
            if !self.generator.voice(key).is_some_and(|v| v.firing) {
                continue;
            }
            match lease {
                Some(id) if self.out.leases.iter().any(|l| l.id == id) => {
                    self.end_lease(id, GenAction::Expiry, "expired: output muted");
                }
                _ => {
                    if self.run_key() == Some(key) {
                        self.abort_runs(SweepFailure::LeaseExpired, "the stimulus lease expired");
                    }
                    self.silence(key);
                    self.voice_silenced(key, GenAction::Expiry);
                }
            }
        }
        for key in dropped {
            if self.generator.voice(key).is_some_and(|v| v.firing) {
                tracing::warn!("the output path dropped a generator's fire: it did not start");
                if self.run_key() == Some(key) {
                    self.abort_runs(SweepFailure::Stopped, "the stimulus did not start");
                }
                self.silence(key);
                self.voice_silenced(key, GenAction::Stop);
            }
        }
    }

    /// Generator `key`'s output is silent though the state says firing: no longer firing,
    /// still armed; audited as `action` by the daemon.
    pub(super) fn voice_silenced(&mut self, key: GenKey, action: GenAction) {
        let mut g = self.generator.clone();
        let Some(v) = g.voice_mut(key) else {
            return;
        };
        if !v.firing {
            return;
        }
        v.firing = false;
        self.audit(&mut g, action, None, Some(key));
        self.commit_gen(g);
    }

    /// The samples the open stream's output path limited, into the state when the count
    /// moved, and the daemon's log when it rose: a sample past the limit means a level got
    /// by admission and the handle's guard. Read at the keepalive's pace: a level path gone
    /// wrong limits every block, and one commit per keepalive keeps the state from flooding
    /// every client meanwhile.
    pub(super) fn check_limited(&mut self) {
        let n = self
            .stream
            .as_ref()
            .map_or(0, |rt| rt.gen_handle.limited_samples());
        let was = self.generator.limited;
        if n > was {
            tracing::warn!(
                "the output path limited {} samples ({n} since the stream opened)",
                n - was
            );
        }
        if n != was {
            let mut g = self.generator.clone();
            g.limited = n;
            self.commit_gen(g);
        }
    }

    /// `gen.acquire`: a new lease for this client instance, never refused and never taking
    /// anything from another. Its id is the generator rev this acquisition makes.
    pub(super) fn gen_acquire(&mut self, client: &Peer) -> Result<ReplyBody, ProtoError> {
        self.check_lease(Instant::now());
        let token = LeaseToken(random_u128());
        let id = Rev(self.store.rev().0 + 1);
        self.out.leases.push(Lease {
            id,
            token,
            owner: client.clone(),
            deadline: Instant::now() + self.s.lease_expiry,
        });
        let mut g = self.generator.clone();
        self.audit(&mut g, GenAction::Acquire, Some(client), None);
        let rev = self.commit_gen(g);
        debug_assert_eq!(rev, id, "a new lease changes the generator");
        Ok(ReplyBody::Lease(self.wire_lease(token)))
    }

    /// `gen.release`: the lease ends as if its client had vanished.
    pub(super) fn gen_release(
        &mut self,
        client: &Peer,
        token: LeaseToken,
    ) -> Result<ReplyBody, ProtoError> {
        let id = self.lease_check(client, token)?;
        self.end_lease(id, GenAction::Release, "released");
        Ok(ReplyBody::Generator(self.store.state().generator.clone()))
    }
}
