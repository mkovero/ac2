//! `gen.max_level`: the one limit every sound this daemon makes stays under.
//!
//! The control loop runs one command at a time, so a lowering and an arm or a start are
//! always in an order: what is checked after the lowering is checked against the new level,
//! and what was started before it is stopped by it. What runs beside the loop follows it
//! too: a stream opened on another thread takes the level in force when it arrives
//! ([`Control::after_open`]), an arm waiting for a fade is checked again when it is taken,
//! and a loopback detection's burst is cut.

use ac2_proto::model::{GenAction, GenKey, MaxLevelBy, SweepFailure};
use ac2_proto::units::{ClientId, Dbfs, MeasId};
use ac2_proto::{ProtoError, ReplyBody, Warning};

use super::Control;
use crate::rig::{LevelStored, RigSettings};
use crate::route::Peer;
use crate::util::{invalid, refused};

/// Local programs remembered by name ([`Programs`]).
const PROGRAMS: usize = 256;

/// What each local connection said it is at hello, the latest last: a local connection's id
/// is a random number, which names nobody.
#[derive(Debug, Default)]
pub(super) struct Programs(std::collections::VecDeque<(ClientId, String)>);

impl Programs {
    /// `client` said hello as `software` (`ac2-cli …`, `ac2-ui …`).
    pub(super) fn hello(&mut self, client: &ClientId, software: &str) {
        self.0.retain(|(c, _)| c != client);
        if self.0.len() == PROGRAMS {
            self.0.pop_front();
        }
        self.0.push_back((client.clone(), program(software)));
    }

    /// What `client` is to a person: `CLI`, `app`, or its own first word.
    fn name(&self, client: &ClientId) -> &str {
        self.0
            .iter()
            .find(|(c, _)| c == client)
            .map_or("a program", |(_, n)| n)
    }
}

/// The program a hello's software string names.
fn program(software: &str) -> String {
    match software.split_whitespace().next() {
        Some("ac2-cli") => "CLI".into(),
        Some("ac2-ui") => "app".into(),
        Some(w) => w
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect::<String>(),
        None => "a program".into(),
    }
}

impl Control {
    /// `peer` by a name a person knows: its name in the authorized list, or the program and
    /// this host.
    fn person(&self, peer: &Peer) -> String {
        match peer {
            Peer::Curve { id, .. } => id.0.clone(),
            Peer::Local(id) => format!(
                "{} on {}",
                self.programs.name(id),
                ac2_discovery::local_host_label()
            ),
        }
    }

    /// Anything of any client's that sounds or may sound: what a raise waits for. A fade
    /// still running counts, and an arm waiting for one.
    fn may_sound(&self) -> bool {
        self.generator.any_armed()
            || self.sweep.as_ref().is_some_and(|s| s.run.active())
            || self.dynamics.as_ref().is_some_and(|d| d.run.active())
            || self.level_steps.as_ref().is_some_and(|l| l.run.active())
            || self.pending.detecting.is_some()
            || !self.pending.arms.is_empty()
            || self.any_slot_sounding()
    }

    /// `gen.max_level`.
    pub(super) fn gen_max_level(
        &mut self,
        client: &Peer,
        level: Dbfs,
        confirm: Option<Dbfs>,
    ) -> Result<ReplyBody, ProtoError> {
        let new = level.0;
        let old = self.s.max_level_dbfs;
        if !new.is_finite() {
            return Err(invalid("the max level must be finite"));
        }
        if new > 0.0 {
            return Err(invalid(format!(
                "{new:.1} dBFS is above full scale: the max level is at most 0.0 dBFS"
            )));
        }
        if new == old {
            // The level in force, kept where a restart reads it if the file has none yet
            // (its start could not write it). A read-only store cannot keep it, and it is in
            // force already: nothing to do.
            if self.rig.settings.stored_level() != Some(new) && self.rig.settings.check().is_ok() {
                let s = self.rig_settings_now();
                if self.rig.settings.store_level(&s, old)? == LevelStored::Written {
                    self.rig_written(&s);
                }
            }
            return Ok(ReplyBody::Generator(self.store.state().generator.clone()));
        }
        let peak = crate::stimulus::peak_limit(new).map_err(|e| invalid(e.to_string()))?;
        let raising = new > old;
        if raising {
            // The level twice, so that a slip of one argument cannot raise it.
            match confirm {
                None => {
                    return Err(refused(format!(
                        "raising the max level from {old:.1} to {new:.1} dBFS needs the level \
                         typed twice"
                    )));
                }
                Some(c) if c != level => {
                    return Err(refused(format!(
                        "the max level {new:.1} dBFS and its confirmation {:.1} dBFS differ: \
                         nothing changed",
                        c.0
                    )));
                }
                Some(_) => {}
            }
            if self.may_sound() {
                return Err(refused(
                    "a stimulus is armed or playing: stop it before raising the max level",
                ));
            }
        }
        let by = MaxLevelBy {
            name: self.person(client),
            client: Some(client.id().clone()),
        };
        // Kept first: a level that would quietly come back different after a restart is
        // worse than a refused change. A lowering that cannot be stored is the exception
        // (`store_level`): louder than asked is worse than a lowering lost at a restart.
        let s = RigSettings {
            max_level_dbfs: Some(new),
            max_level_by: Some(by.name.clone()),
            ..self.rig_settings_now()
        };
        let stored = self.rig.settings.store_level(&s, old)?;
        if stored == LevelStored::Written {
            self.rig_written(&s);
        }
        self.s.max_level_dbfs = new;
        self.s.peak_limit = peak;
        // The handle's limits first: from here nothing above it can start or ramp, before
        // the generators above it are stopped below.
        self.limit_stream();
        if !raising {
            // The burst plays on a stream of its own, under the level it started with.
            if self
                .pending
                .detecting
                .as_ref()
                .is_some_and(|d| d.level.0 > new)
            {
                self.cut_burst();
            }
            // Each run above it is aborted; a run within it plays on.
            let runs_above: Vec<MeasId> = self
                .sweep
                .as_ref()
                .filter(|s| s.run.active() && s.run.levels.iter().any(|l| l.0 > new))
                .map(|s| s.run.meas)
                .into_iter()
                .chain(
                    self.dynamics
                        .as_ref()
                        .filter(|d| d.run.active() && d.run.bursts.iter().any(|b| b.0 > new))
                        .map(|d| d.run.meas),
                )
                .chain(
                    self.level_steps
                        .as_ref()
                        .filter(|d| d.run.active() && d.run.levels.iter().any(|l| l.0 > new))
                        .map(|d| d.run.meas),
                )
                .collect();
            for &meas in &runs_above {
                self.abort_run(
                    meas,
                    SweepFailure::Stopped,
                    "the max level was lowered below the run's level",
                );
            }
            // Stopped, not turned down: the owner's level and the measurement's level
            // must never silently disagree; re-arming at a level within the new maximum is
            // the owner's explicit step. The others play on.
            let above: Vec<_> = self
                .generator
                .voices
                .iter()
                .filter(|v| {
                    v.plays.level().0 > new
                        || matches!(v.key, GenKey::Meas { meas } if v.is_run() && runs_above.contains(&meas))
                })
                .map(|v| v.key)
                .collect();
            for k in above {
                self.stop_voice(
                    k,
                    Some(client),
                    "the max level was lowered below the run's level",
                );
            }
        }
        let mut g = self.generator.clone();
        tracing::warn!(
            target: crate::AUDIT_TARGET,
            "max level {} from {old:.1} to {new:.1} dBFS by {} ({})",
            if raising { "raised" } else { "lowered" },
            by.name,
            client.id().0
        );
        g.max_level = level;
        g.max_level_by = Some(by);
        match stored {
            LevelStored::Written => g.max_level_not_stored = None,
            LevelStored::NotKept => {}
            LevelStored::ForThisRun(n) => {
                self.reply_warnings.push(Warning::MaxLevelNotStored {
                    max_level: level,
                    not_stored: n.clone(),
                });
                g.max_level_not_stored = Some(n);
            }
        }
        self.audit(
            &mut g,
            if raising {
                GenAction::MaxLevelRaised
            } else {
                GenAction::MaxLevelLowered
            },
            Some(client),
            None,
        );
        self.commit_generator(g)
    }

    /// The max level in force on the open stream: its RMS on the handle, which refuses any
    /// source or level above it, and its sample peak in the output path.
    pub(super) fn limit_stream(&mut self) {
        let Some(rt) = &mut self.stream else {
            return;
        };
        rt.gen_handle.set_max_level(self.s.peak_limit);
        if let Err(e) = rt
            .gen_handle
            .set_ceiling_rms(ac2_core::generator::dbfs_to_rms(self.s.max_level_dbfs))
        {
            tracing::error!("generator limit not set: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_named_by_what_it_said_and_never_by_its_id() {
        let id = |s: &str| ClientId(s.into());
        let mut p = Programs::default();
        p.hello(&id("local/00ff"), "ac2-cli 0.1.0 (abc)");
        p.hello(&id("local/00fe"), "ac2-ui 0.1.0");
        p.hello(&id("local/00fd"), "probe\u{7}r 2");
        p.hello(&id("local/00fc"), "  ");
        assert_eq!(p.name(&id("local/00ff")), "CLI");
        assert_eq!(p.name(&id("local/00fe")), "app");
        assert_eq!(p.name(&id("local/00fd")), "prober");
        assert_eq!(p.name(&id("local/00fc")), "a program");
        assert_eq!(p.name(&id("local/0000")), "a program");
        for n in 0..PROGRAMS {
            p.hello(&id(&format!("local/{n}")), "ac2-ui 0.1.0");
        }
        assert_eq!(p.0.len(), PROGRAMS);
        assert_eq!(p.name(&id("local/00ff")), "a program", "the oldest left");
    }
}
