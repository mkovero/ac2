//! The `ac2d` processes the app starts: this computer's when none serves, the simulated rig,
//! and what their ends mean for the rigs they were started for ([`crate::spawn`]).

use super::*;
use crate::spawn::{self, Ended, Kind, Spawned};
use ac2_client::endpoint::LockHolder;
use ac2_client::{ClientConfig, Endpoints};
use ac2_proto::model::BackendKind;

/// How long the endpoints file of a daemon holding the lock may take to appear: it is
/// written once that daemon has bound its sockets.
const HOLDER_WAIT: Duration = Duration::from_secs(10);

/// The children the app started and what waits on them.
#[derive(Debug, Default)]
pub(super) struct Daemons {
    /// By the slot of the rig each was started for (none: this computer's, started as the
    /// app started for no rig yet): owned, or detached and watched until its rig's link
    /// connects (until then its end says whether it started).
    children: Vec<Watched>,
    /// Rigs whose `ac2d` lost the lock, since when: the holder's endpoints file is read
    /// until it says where that one listens.
    lost: Vec<(u32, Instant)>,
    /// Rigs started on a named backend (`ac2-ui --backend`): the daemon reached must run on
    /// it, judged once its device list arrives.
    wanted: Vec<Wanted>,
    /// Where owned children go when the window closes; `None`: stopped then and there.
    at_exit: Option<spawn::AtExit>,
    /// Why `--smoke` fails, when a daemon did not start or was refused.
    pub(super) smoke_failure: Option<String>,
    /// The `ac2d` to start in place of the one beside the app (`AppOptions::ac2d`).
    exe: Option<std::path::PathBuf>,
    /// This computer's `ac2d` was started, or its start tried and failed, this run: the
    /// launch start does not try again (a second try would only repeat the same error).
    local_tried: bool,
}

/// An app dropped without closing its window (a test harness, a panic unwinding) still
/// stops what it owns and waits for it: a child left running would hold its executable and
/// its sockets past the app.
impl Drop for Daemons {
    fn drop(&mut self) {
        let owned: Vec<Spawned> = std::mem::take(&mut self.children)
            .into_iter()
            .map(|c| c.child)
            .filter(Spawned::owned)
            .collect();
        spawn::stop_all(owned);
    }
}

#[derive(Debug)]
struct Watched {
    slot: Option<u32>,
    child: Spawned,
    /// The rig's link connected while it ran.
    served: bool,
}

#[derive(Debug)]
struct Wanted {
    slot: u32,
    backend: BackendKind,
    asked: bool,
}

impl Daemons {
    pub(super) fn new(at_exit: Option<spawn::AtExit>, exe: Option<std::path::PathBuf>) -> Self {
        let mut d = Self::default();
        d.at_exit = at_exit;
        d.exe = exe;
        d
    }

    /// This computer's `ac2d` started for no rig, still running: the one a rig on this
    /// computer takes rather than start another.
    fn unclaimed_local(&mut self) -> Option<&mut Watched> {
        self.children
            .iter_mut()
            .find(|c| c.slot.is_none() && c.child.kind() == Kind::Local)
    }

    /// The owned child of the rig in `slot`, given up to be stopped after its link. A
    /// detached one stays running and is no longer watched.
    pub(super) fn release(&mut self, slot: u32) -> Option<Spawned> {
        self.lost.retain(|l| l.0 != slot);
        self.wanted.retain(|w| w.slot != slot);
        let i = self.children.iter().position(|c| c.slot == Some(slot))?;
        let c = self.children.remove(i);
        c.child.owned().then_some(c.child)
    }

    /// The window closes and every link is closed: the owned children stop, after the
    /// window is gone when the caller takes them.
    pub(super) fn at_exit(&mut self) {
        let owned: Vec<Spawned> = std::mem::take(&mut self.children)
            .into_iter()
            .map(|c| c.child)
            .filter(Spawned::owned)
            .collect();
        match &self.at_exit {
            Some(a) => a.hand_over(owned),
            None => spawn::stop_all(owned),
        }
    }
}

impl App {
    /// A notice from the app itself (startup), as a failed reply.
    pub(super) fn startup_notice(&mut self, text: String) {
        self.dispatch(Msg::Conn(
            self.state.active(),
            Box::new(crate::conn::ConnEvent::Reply {
                what: "startup".into(),
                result: Err(text),
            }),
        ));
    }

    /// The first rig (`AppOptions::start`): one that cannot start opens the connect dialog
    /// with the reason, never a silent switch to another daemon.
    pub(super) fn start_first(&mut self, ctx: &egui::Context, choice: Choice) {
        let slot = if self.state.rig.link.is_none() {
            self.state.rig.slot
        } else {
            self.state.add_rig(String::new(), None, None)
        };
        if let Err(e) = self.start_rig(ctx, slot, choice) {
            tracing::error!("ac2-ui: {e}");
            self.daemon_failed(slot, e);
        }
    }

    /// This computer's `ac2d` as the app starts, whatever rig it shows first, unless
    /// Settings › Connection says not to start one or a rig's start already tried. It
    /// belongs to no rig until one on this computer takes it ([`Self::start_local`]).
    /// Which `ac2d` serves is the instance lock's to decide, and how it listens (this
    /// computer only, or the network) its own setting's.
    pub(super) fn start_at_launch(&mut self) {
        let prefs = self.state.prefs.daemon;
        if !prefs.start_local || std::mem::replace(&mut self.daemons.local_tried, true) {
            return;
        }
        // An install with no `ac2d` beside the app (one that only reaches other computers'
        // rigs) has nothing to start: said in the log, not at every launch.
        let exe = match self.ac2d() {
            Ok(p) if p.is_file() => p,
            Ok(p) => {
                tracing::info!("ac2-ui: no ac2d at {} to start", p.display());
                return;
            }
            Err(e) => {
                tracing::info!("ac2-ui: {e}");
                return;
            }
        };
        let owned = prefs.stop_on_quit || spawn::stop_forced();
        match spawn::spawn_local(&exe, None, owned) {
            Ok(child) => self.daemons.children.push(Watched {
                slot: None,
                child,
                served: false,
            }),
            Err(e) => self.local_failed(&e),
        }
    }

    /// The `ac2d` children the app watches: which, and the slot of the rig each was
    /// started for (`None`: started as the app started, for no rig yet).
    pub fn watched_daemons(&self) -> Vec<(Kind, Option<u32>)> {
        self.daemons
            .children
            .iter()
            .map(|c| (c.child.kind(), c.slot))
            .collect()
    }

    /// This computer's `ac2d`, started for no rig, did not start: said once, the shown rig
    /// (another computer's) untouched.
    fn local_failed(&mut self, e: &str) {
        let e = format!("this computer's ac2d: {e}");
        tracing::warn!("ac2-ui: {e}");
        self.state.fault(e);
    }

    fn ac2d(&self) -> Result<std::path::PathBuf, String> {
        match &self.daemons.exe {
            Some(p) => Ok(p.clone()),
            None => spawn::find_ac2d(),
        }
    }

    fn client_name(&self) -> String {
        self.connect_setup
            .as_ref()
            .map_or_else(|| "ac2-ui".to_owned(), |c| c.client_name.clone())
    }

    /// This computer's `ac2d` for the rig in `slot`: its default endpoints, reached at once,
    /// and the bundled `ac2d` started beside the link unless Settings › Connection says not
    /// to; one started as the app started and still running is taken instead, as a second
    /// would only find it holding the lock. Which of them serves is the daemon's instance
    /// lock's to decide.
    pub(super) fn start_local(
        &mut self,
        slot: u32,
        backend: Option<BackendKind>,
    ) -> Result<Target, String> {
        let prefs = self.state.prefs.daemon;
        // The one started at launch runs on the platform's backend: a backend asked for is
        // started as asked, and meets that one at the instance lock like any running
        // `ac2d` (refused once its device list says another backend).
        if prefs.start_local
            && backend.is_none()
            && let Some(c) = self.daemons.unclaimed_local()
        {
            c.slot = Some(slot);
        } else if prefs.start_local {
            self.daemons.local_tried = true;
            let exe = self.ac2d()?;
            let owned = prefs.stop_on_quit || spawn::stop_forced();
            let child = spawn::spawn_local(&exe, backend, owned)?;
            self.daemons.children.push(Watched {
                slot: Some(slot),
                child,
                served: false,
            });
        }
        if let Some(backend) = backend {
            self.daemons.wanted.push(Wanted {
                slot,
                backend,
                asked: false,
            });
        }
        Ok(Target {
            config: ClientConfig::local(self.client_name()),
            describe: "local daemon".into(),
        })
    }

    /// The simulated rig for the rig in `slot`, started, set up measuring and owned. One per
    /// app.
    pub(super) fn start_simulated(&mut self, slot: u32) -> Result<Target, String> {
        if self
            .daemons
            .children
            .iter()
            .any(|c| c.child.kind() == Kind::Simulated)
        {
            return Err("Simulated rig is already a rig here".into());
        }
        let exe = self.ac2d()?;
        let (child, endpoints) = spawn::spawn_simulated(&exe)?;
        let config = ClientConfig::new(endpoints, self.client_name());
        if let Err(e) = crate::sim::set_up_demo(config.clone()) {
            child.release().finish_in_time();
            return Err(e);
        }
        self.daemons.children.push(Watched {
            slot: Some(slot),
            child,
            served: false,
        });
        Ok(Target {
            config,
            describe: "simulated rig".into(),
        })
    }

    /// Each frame: the children that ended, the lock holder looked for, the backend asked
    /// for judged.
    pub(super) fn watch_daemons(&mut self, ctx: &egui::Context) {
        let connected = |st: &AppState, slot: u32| {
            st.rig_in_slot(slot)
                .is_some_and(|r| matches!(r.conn, crate::state::ConnState::Connected { .. }))
        };
        let mut ends = Vec::new();
        for c in &mut self.daemons.children {
            c.served |= c.slot.is_some_and(|s| connected(&self.state, s));
        }
        self.daemons.children.retain_mut(|c| {
            if let Some(st) = c.child.exited() {
                ends.push((c.slot, spawn::ended(st, c.served, c.child.log())));
                return false;
            }
            // A detached child serving is this computer's daemon, not the app's to watch.
            c.child.owned() || !c.served
        });
        for (slot, e) in ends {
            match (slot, e) {
                (Some(slot), Ended::LostLock) => self.daemons.lost.push((slot, Instant::now())),
                // Another `ac2d` serves this computer, which is all the start was for: no
                // rig waits on it. A rig on this computer added later finds the holder as
                // its own start does.
                (None, Ended::LostLock) => {
                    tracing::info!(
                        "ac2-ui: another ac2d runs for this user; the one started ended"
                    );
                }
                (Some(slot), Ended::AtStart(e)) => self.daemon_failed(slot, e),
                (None, Ended::AtStart(e)) => self.local_failed(&e),
                (_, Ended::Stopped(e)) => {
                    tracing::warn!("ac2-ui: {e}");
                    self.state.fault(e);
                }
            }
        }
        for (slot, since) in std::mem::take(&mut self.daemons.lost) {
            match LockHolder::read() {
                Some(LockHolder { endpoints }) => {
                    if endpoints != Endpoints::local() {
                        self.retarget(ctx, slot, endpoints);
                    }
                }
                None if since.elapsed() > HOLDER_WAIT => self.state.fault(holder_unread()),
                None => self.daemons.lost.push((slot, since)),
            }
        }
        self.judge_backends();
    }

    /// The daemon of a rig started on a named backend must run on it: its device list
    /// (default backend first) is asked for once connected, and another backend is refused,
    /// never used in its place.
    fn judge_backends(&mut self) {
        let mut refused = Vec::new();
        for w in &mut self.daemons.wanted {
            let Some(r) = self.state.rig_in_slot(w.slot) else {
                continue;
            };
            if !matches!(r.conn, crate::state::ConnState::Connected { .. }) {
                continue;
            }
            if !w.asked
                && let Some(c) = &r.link
            {
                c.send(crate::conn::Request::Devices);
                w.asked = true;
            }
            if let Some(have) = r.devices.as_ref().and_then(|d| d.first()).map(|b| b.kind) {
                refused.push((w.slot, (have != w.backend).then_some((have, w.backend))));
            }
        }
        for (slot, verdict) in refused {
            self.daemons.wanted.retain(|w| w.slot != slot);
            if let Some((have, want)) = verdict {
                if let Some(r) = self.state.rig_in_slot_mut(slot) {
                    r.devices = None;
                }
                self.daemon_failed(
                    slot,
                    format!(
                        "ac2d on this computer runs on {}, not {}",
                        spawn::backend_arg(have),
                        spawn::backend_arg(want)
                    ),
                );
            }
        }
    }

    /// The rig in `slot` reaches the lock holder at `ep` instead of the default endpoints.
    fn retarget(&mut self, ctx: &egui::Context, slot: u32, ep: Endpoints) {
        let describe = format!("daemon at {}", ep.ctrl);
        let config = ClientConfig::new(ep, self.client_name());
        self.relink(ctx, slot, Target { config, describe });
    }

    /// The rig its advert moved ([`crate::state::AppState::adverts_seen`]) is linked again
    /// where it answers now, with the key pinned for it: never another key because an
    /// advert says so. A rig with no link stays without one.
    pub(super) fn follow_rig(&mut self, ctx: &egui::Context, m: crate::state::RigMoved) {
        if self
            .state
            .rig_in_slot(m.slot)
            .is_none_or(|r| r.link.is_none())
        {
            return;
        }
        let Some(setup) = &self.connect_setup else {
            return;
        };
        let key_dir = ac2_client::KeyDir::new(setup.key_dir.clone());
        match crate::connect::reach(&key_dir, &setup.client_name, &m.addr) {
            Ok(Choice::Target(t, _)) => {
                tracing::info!("ac2-ui: {} moved, following its advert", t.describe);
                self.relink(ctx, m.slot, *t);
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("ac2-ui: a moved rig cannot be followed: {e}"),
        }
    }

    /// The rig in `slot` linked to `target` in place of its link.
    fn relink(&mut self, ctx: &egui::Context, slot: u32, mut target: Target) {
        target.config.received_bytes = Arc::clone(&self.health.received);
        let describe = target.describe.clone();
        let daemon_addr = network_host(&target);
        let wake = crate::pace::link_wake(ctx.clone(), Arc::clone(&self.pacer));
        let c = match Conn::start(target, wake) {
            Ok(c) => c,
            Err(e) => return self.daemon_failed(slot, format!("link thread: {e}")),
        };
        if let Some(r) = self.state.rig_in_slot_mut(slot) {
            r.daemon_addr = daemon_addr;
            if let Some(old) = r.relinked(c) {
                self.closers.push(std::thread::spawn(move || {
                    old.close();
                }));
            }
            r.conn = crate::state::ConnState::Connecting { target: describe };
        }
    }

    /// The rig in `slot` has no daemon: its link closed, and the connect dialog opens with
    /// `error` (the operator chooses again; never a silent switch to another daemon).
    pub(super) fn daemon_failed(&mut self, slot: u32, error: String) {
        if self.smoke {
            self.daemons.smoke_failure = Some(error.clone());
        }
        if let Some(r) = self.state.rig_in_slot_mut(slot) {
            if let Some(c) = r.link.take() {
                self.closers.push(std::thread::spawn(move || {
                    c.close();
                }));
            }
            let target = match &r.conn {
                crate::state::ConnState::Connecting { target }
                | crate::state::ConnState::Connected { target, .. }
                | crate::state::ConnState::Failed { target, .. } => target.clone(),
            };
            r.conn = crate::state::ConnState::Failed {
                target,
                error: error.clone(),
                down: ac2_scene::chrome::RigDown::Unreachable,
            };
        }
        match &self.connect_setup {
            Some(c) if self.connect.is_none() => {
                let mut d = c.dialog();
                d.closable = self.state.rigs().any(|r| r.link.is_some());
                d.error = Some(error);
                self.connect = Some(d);
            }
            Some(_) => dialog_error(&mut self.connect, error),
            None => self.state.fault(error),
        }
    }
}

impl App {
    /// Shows the rig already in the list at the place `choice` names, even one still
    /// retrying, and closes the connect dialog; `false` when no rig is held there. A rig
    /// held is shown rather than added again: a second link to one daemon is a second row
    /// that can never connect either.
    pub(super) fn show_held(&mut self, choice: &Choice) -> bool {
        let held = choice.place().and_then(|a| self.state.rig_at(&a));
        let Some(id) = held else {
            return false;
        };
        self.connect = None;
        self.dispatch(Msg::RigPick(crate::state::RigRow::Rig(id)));
        true
    }
}

/// Why the instance lock's holder cannot be reached after waiting for it: its directory is
/// not this user's own (the file is not read from there), or the file does not say where it
/// listens.
fn holder_unread() -> String {
    if let Err(e) = ac2_paths::socket_dir::check(&ac2_client::endpoint::runtime_dir()) {
        return format!("another ac2d is running for this user, but {e}");
    }
    format!(
        "another ac2d is running for this user, but {} does not say where it listens",
        ac2_client::endpoint::endpoints_file().display()
    )
}

/// Whether `ctrl` is a daemon on this computer: a local socket, a loopback address (an
/// IPv4 one mapped into IPv6 too), or the unspecified address (which a client reaches on
/// this computer). Names and this computer's own network addresses are not resolved: a
/// daemon named so counts as another computer's, and the `ac2d` started beside it finds
/// that one holding the instance lock and exits before it opens any audio.
pub(super) fn on_this_computer(ctrl: &str) -> bool {
    use std::net::IpAddr;
    if ctrl.starts_with("ipc://") {
        return true;
    }
    let Some(rest) = ctrl.strip_prefix("tcp://") else {
        return false;
    };
    let host = rest.rsplit_once(':').map_or(rest, |(h, _)| h);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let local = |a: IpAddr| a.is_loopback() || a.is_unspecified();
    host.eq_ignore_ascii_case("localhost")
        || host == "*"
        || host.parse::<IpAddr>().is_ok_and(|a| match a {
            IpAddr::V6(v6) => local(a) || v6.to_ipv4_mapped().is_some_and(|m| local(m.into())),
            IpAddr::V4(_) => local(a),
        })
}
