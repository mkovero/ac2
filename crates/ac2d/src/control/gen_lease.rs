//! The stimulus leases: one per client connection, liveness only. Acquiring one is never
//! refused and takes nothing from anyone; a command's token is checked against it; the
//! slots it fired last sound only while it is refreshed, and lapse when it ends (expiry,
//! release, the network going, a key revoked, a tripped gate).

use std::time::Instant;

use ac2_proto::model::{GenAction, GenKey, Lease as WireLease, SweepFailure};
use ac2_proto::units::{ClientInstance, LeaseToken, Rev};
use ac2_proto::{ProtoError, ReplyBody};

use super::gen_model::{LeaseRow, Voice};
use super::generator::describe;
use super::{Control, lease_required};
use crate::route::Peer;
use crate::util::random_u128;

/// How a lease ends.
#[derive(Clone, Copy)]
pub(super) enum LeaseEnd {
    /// It lapsed or its client is gone (the words say how): its generators lapse.
    Expired(&'static str),
    /// Its client released it: as a vanish.
    Released,
    /// Its client acquired a new one: what the old one drove is disarmed.
    Replaced,
}

impl Control {
    /// The lease of `token` as the wire states it.
    pub(super) fn wire_lease(&self, token: LeaseToken) -> WireLease {
        WireLease {
            lease_token: token,
            expires_in_ms: u32::try_from(self.s.lease_expiry.as_millis()).unwrap_or(u32::MAX),
            lease: self
                .generator
                .leases
                .iter()
                .find(|l| l.token == token)
                .and_then(|l| l.id)
                .unwrap_or_default(),
        }
    }

    /// The id of `client`'s live lease of `token`; refused without one.
    pub(super) fn lease_check(&self, client: &Peer, token: LeaseToken) -> Result<Rev, ProtoError> {
        self.generator
            .lease_of(client, token, Instant::now())
            .and_then(|l| l.id)
            .ok_or_else(lease_required)
    }

    /// Lease `lease`'s deadline moved out by a command under it, and with it the gate of
    /// every slot it fired.
    pub(super) fn refresh_deadline(&mut self, lease: Rev) -> Instant {
        let deadline = Instant::now() + self.s.lease_expiry;
        if let Some(l) = self
            .generator
            .leases
            .iter_mut()
            .find(|l| l.id == Some(lease))
        {
            l.deadline = deadline;
        }
        if let Some(rt) = &self.stream {
            for v in self
                .generator
                .voices
                .iter()
                .filter(|v| v.firing && v.fired_by == Some(lease))
            {
                rt.gen_handle.refresh(v.slot, deadline);
            }
        }
        deadline
    }

    /// The deadline of lease `lease`, the gate of what it fired; now when it is gone.
    pub(super) fn lease_deadline(&self, lease: Option<Rev>) -> Instant {
        self.generator
            .leases
            .iter()
            .find(|l| l.id.is_some() && l.id == lease)
            .map_or_else(Instant::now, |l| l.deadline)
    }

    pub(super) fn check_lease(&mut self, now: Instant) {
        let expired: Vec<Rev> = self
            .generator
            .leases
            .iter()
            .filter(|l| l.deadline <= now)
            .filter_map(|l| l.id)
            .collect();
        for id in expired {
            self.end_lease(id, LeaseEnd::Expired("expired"));
        }
        self.check_detached(now);
    }

    /// Before a run fails for what its recording lacks: a lease that ran out faded the
    /// stimulus on the audio thread, and the job reading the capture can say so first. The
    /// lease is then why the run ended, not the recording.
    pub(super) fn lease_before_fault(&mut self) {
        self.check_muted();
        self.check_lease(Instant::now());
    }

    /// The detached generators: a timed one whose time is up is stopped as `gen.stop`
    /// stops it, and the gates of those still firing are moved on, a third of the lease
    /// expiry at a time. No client keeps that gate open, the control loop does: if the loop
    /// stops running, the gate passes and the slot fades out on the audio thread as a
    /// vanished client's does.
    fn check_detached(&mut self, now: Instant) {
        let up: Vec<GenKey> = self
            .generator
            .voices
            .iter()
            .filter(|v| {
                v.firing
                    && v.detached
                        .and_then(|d| d.ends)
                        .is_some_and(|(end, _)| end <= now)
            })
            .map(|v| v.key)
            .collect();
        for key in up {
            tracing::info!("a detached generator's time is up: stopped");
            self.stop_voice(key, None, "its detached time is up");
        }
        let firing: Vec<_> = self
            .generator
            .voices
            .iter()
            .filter(|v| v.firing && v.detached.is_some())
            .map(|v| v.slot)
            .collect();
        if firing.is_empty() {
            self.out.detached_gate = None;
            return;
        }
        if self.out.detached_gate.is_some_and(|due| due > now) {
            return;
        }
        if let Some(rt) = &self.stream {
            for slot in firing {
                rt.gen_handle.refresh(slot, now + self.s.lease_expiry);
            }
        }
        self.out.detached_gate = Some(now + self.s.lease_expiry / 3);
    }

    /// A generator just fired detached, its gate open until `deadline`: the loop moves it
    /// on before it passes.
    pub(super) fn detached_gate_from(&mut self, deadline: Instant) {
        let due = deadline - self.s.lease_expiry * 2 / 3;
        self.out.detached_gate = Some(self.out.detached_gate.map_or(due, |d| d.min(due)));
    }

    /// The gate deadline a firing generator plays under: its lease's, or for a detached
    /// one a fresh one, which the control loop moves on ([`Self::check_detached`]).
    pub(super) fn gate_of(&self, v: &Voice) -> Instant {
        if v.detached.is_some() {
            Instant::now() + self.s.lease_expiry
        } else {
            self.lease_deadline(v.fired_by)
        }
    }

    /// The earliest lease deadline, for the loop's wake: a lease's, a detached generator's
    /// end, and the next move of the detached generators' gates.
    pub(super) fn next_lease_deadline(&self) -> Option<Instant> {
        let ends = self
            .generator
            .voices
            .iter()
            .filter(|v| v.firing)
            .filter_map(|v| v.detached.and_then(|d| d.ends))
            .map(|(end, _)| end);
        self.generator
            .leases
            .iter()
            .map(|l| l.deadline)
            .chain(ends)
            .chain(self.out.detached_gate)
            .min()
    }

    /// The control loop was blocked since `since` in a backend call (opening a stream):
    /// the lease holders' refreshes waited unanswered meanwhile, which is no sign they
    /// walked away, so that time does not count against their leases. Only the leases
    /// move: every call that blocks closes or replaces the stream the gates guard, so no
    /// stimulus plays on through the excused time.
    pub(super) fn excuse_blocked(&mut self, since: Instant) {
        let blocked = since.elapsed();
        for l in &mut self.generator.leases {
            l.deadline += blocked;
        }
    }

    /// The network went off, moved or failed: a network client can no longer refresh its
    /// lease or stop what it fired, so that must not play on for the rest of the lease.
    pub(super) fn drop_network_lease(&mut self) {
        let gone: Vec<Rev> = self
            .generator
            .leases
            .iter()
            .filter(|l| !l.peer.is_local())
            .filter_map(|l| l.id)
            .collect();
        for id in gone {
            self.end_lease(id, LeaseEnd::Expired("ended with the network"));
        }
    }

    /// Client key `key` was revoked or made a viewer: its connections are cut, so its
    /// leases end now for the same reason (a viewer never holds one).
    pub(super) fn drop_lease_of_key(&mut self, key: &ac2_zmq::PublicKey) {
        let gone: Vec<Rev> = self
            .generator
            .leases
            .iter()
            .filter(|l| l.peer.curve().is_some_and(|(_, k)| k == key))
            .filter_map(|l| l.id)
            .collect();
        for id in gone {
            self.end_lease(
                id,
                LeaseEnd::Expired("ended with its key revoked or made a viewer"),
            );
        }
    }

    /// Ends lease `id`: the generators it fired last lapse (a measurement's back to armed
    /// with its claims, an ad-hoc one ended), the ad-hoc generator it names ends whoever
    /// fired it, a run it fired is aborted, and the loopback burst of its client is cut.
    pub(super) fn end_lease(&mut self, id: Rev, end: LeaseEnd) {
        let Some(row) = self
            .generator
            .leases
            .iter()
            .find(|l| l.id == Some(id))
            .cloned()
        else {
            return;
        };
        let (action, reason, why, disarm) = match end {
            LeaseEnd::Expired(how) => {
                tracing::warn!(
                    "stimulus lease of {} {how}: its generators faded",
                    describe(&row.peer)
                );
                (
                    GenAction::Expiry,
                    SweepFailure::LeaseExpired,
                    "the stimulus lease expired",
                    false,
                )
            }
            LeaseEnd::Released => (
                GenAction::Release,
                SweepFailure::Stopped,
                "the stimulus lease was released",
                false,
            ),
            LeaseEnd::Replaced => (
                GenAction::Stop,
                SweepFailure::Stopped,
                "the stimulus lease was acquired again",
                true,
            ),
        };
        if self
            .pending
            .detecting
            .as_ref()
            .is_some_and(|d| d.reply.client == row.peer)
        {
            self.cut_burst();
        }
        self.end_waits(|l| l == id, super::gen_wait::WaitEnd::Lease(why));
        let keys: Vec<GenKey> = self
            .generator
            .voices
            .iter()
            .filter(|v| {
                (v.firing && v.fired_by == Some(id)) || v.key == GenKey::Adhoc { lease: id }
            })
            .map(|v| v.key)
            .collect();
        let mut g = self.generator.clone();
        g.leases.retain(|l| l.id != Some(id));
        self.lapse_voices(&mut g, &keys, disarm, reason, why);
        if matches!(end, LeaseEnd::Replaced) && keys.is_empty() {
            // Nothing it drove: the new lease's commit says the rest.
            self.generator = g;
            return;
        }
        self.audit(&mut g, action, Some(&row.peer), keys.first().copied());
        self.commit_gen(g);
    }

    /// `gen.acquire`: a new lease for `client`'s process `instance`, never refused. A
    /// lease belongs to one client instance: an acquisition carries no token, so the
    /// instance acquiring again must never inherit sound it did not set, and what its
    /// previous lease drove is disarmed first. Another process with the same key (a
    /// network peer is its key) is another instance: its lease and generators play on.
    pub(super) fn gen_acquire(
        &mut self,
        client: &Peer,
        instance: ClientInstance,
    ) -> Result<ReplyBody, ProtoError> {
        self.check_lease(Instant::now());
        let old: Vec<Rev> = self
            .generator
            .leases
            .iter()
            .filter(|l| l.peer == *client && l.instance == instance)
            .filter_map(|l| l.id)
            .collect();
        for id in old {
            self.end_lease(id, LeaseEnd::Replaced);
        }
        let token = LeaseToken(random_u128());
        let mut g = self.generator.clone();
        g.leases.push(LeaseRow {
            token,
            peer: client.clone(),
            instance,
            deadline: Instant::now() + self.s.lease_expiry,
            // The commit names the new lease by its rev.
            id: None,
        });
        self.audit(&mut g, GenAction::Acquire, Some(client), None);
        self.commit_gen(g);
        Ok(ReplyBody::Lease(self.wire_lease(token)))
    }
}
