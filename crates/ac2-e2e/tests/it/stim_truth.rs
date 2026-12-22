//! What the app says plays is what the daemon plays, whatever becomes of the answers and
//! the states between them: held back, lost past the last try, one ahead of the other, with
//! another client at the same generators.

use std::time::{Duration, Instant};

use super::harness::{Cli, Driver, R, arm_a_dialog_sweep, measure_from_empty, stream_from_empty};
use super::link::Relayed;
use ac2_e2e::Setup;
use ac2_proto::Command;
use ac2_proto::model::{
    GenKey, GenState, GenWhich, NoiseColour, Route, State, StimSignal, StimSpec,
};
use ac2_proto::units::{Dbfs, MeasId};
use ac2_scene::stim_bar::{StimKeys, StimState};
use ac2_ui::conn::Request;
use ac2_ui::keys::Chord;
use ac2_ui::state::{AppState, Msg, Overlay, StimPhase};

/// The rig behind a relay, the app on it, and another client past the relay.
struct Rig {
    d: Driver,
    cli: Cli,
    lease: ac2_client::StimulusLease,
    relay: Relayed,
}

impl Rig {
    /// The app sends a call twice, `timeout` apart, before it gives it up.
    fn new(timeout: Duration, setup: impl Fn(&mut Driver) -> R) -> R<Self> {
        Self::quiet_for(timeout, None, setup)
    }

    /// [`Self::new`]; a daemon silent for `dead_after` is a link lost.
    fn quiet_for(
        timeout: Duration,
        dead_after: Option<Duration>,
        setup: impl Fn(&mut Driver) -> R,
    ) -> R<Self> {
        let relay = Relayed::new(Setup::Empty)?;
        let mut config = relay.config();
        config.dead_after = dead_after.unwrap_or(config.dead_after);
        config.retry = ac2_client::Retry {
            timeout,
            retries: 1,
        };
        let mut d = Driver::connect(config, "a relayed rig")?;
        d.keep_transfers_on_stop();
        setup(&mut d)?;
        let cli = Cli::connect(relay.endpoints())?;
        let lease = cli.block_on(
            cli.client()
                .acquire_lease(ac2_client::OnDrop::StopAndRelease),
        )?;
        Ok(Self {
            d,
            cli,
            lease,
            relay,
        })
    }

    /// A second transfer beside the first, on another output.
    fn second(&mut self) -> R<MeasId> {
        let a = self.d.st.selected_meas().cloned().ok_or("measurement")?;
        let mut config = a.config;
        config.name = "Second".into();
        config.stimulus = Some(StimSpec {
            signal: StimSignal::Noise {
                colour: NoiseColour::Pink,
                band: None,
                level: Dbfs(-30.0),
            },
            routes: vec![Route::unity(1)],
        });
        self.cli.call(Command::MeasCreate { config })?;
        self.d.until("the second transfer", |s| {
            s.measurements().iter().any(|m| m.config.name == "Second")
        })?;
        let m = self.d.st.measurements();
        let b = m.iter().find(|m| m.config.name == "Second");
        Ok(b.map(|m| m.id).ok_or("second")?)
    }

    /// The bar on measurement `m`.
    fn show(&mut self, m: MeasId) {
        let pane = self.d.st.layout.focus;
        self.d.drop_meas(pane, m);
        self.d.send(Msg::SelectMeas(m));
    }

    /// Pumps for `time`; the app asks for no sound of its own accord.
    fn pump_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        loop {
            for e in self.d.conn.drain() {
                let what = format!("{e:?}");
                let r = self.d.sent(Msg::Conn(self.d.st.active(), Box::new(e)));
                assert!(
                    !r.iter().any(starts),
                    "sound unasked: {r:?} on {}",
                    &what[..what.len().min(200)]
                );
            }
            if Instant::now() >= end {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn press(&mut self, chord: &str) -> Vec<Request> {
        self.d.sent(Msg::Key(Chord::parse(chord).expect("a chord")))
    }

    /// The daemon as the other client sees it, past the relay.
    fn truth(&self) -> StimPhase {
        self.cli
            .state()
            .map_or(StimPhase::Idle, |s| phase_in(&self.d.st, &s))
    }

    /// Nothing held any more: the app's word becomes the daemon's, and stays.
    fn settles(&mut self, what: &str) -> R {
        self.relay.hold_all(false);
        let end = Instant::now() + Duration::from_secs(20);
        let mut since = None;
        loop {
            self.pump_for(Duration::from_millis(20));
            let truth = self.truth();
            if agrees(&self.d.st, truth) {
                // Longer than every try of a call.
                let t = *since.get_or_insert_with(Instant::now);
                if t.elapsed() > Duration::from_millis(700) {
                    return Ok(());
                }
            } else {
                since = None;
            }
            if Instant::now() > end {
                return Err(format!(
                    "{what}: the app says {:?} ({:?}, keys {:?}), the daemon {truth:?}",
                    self.d.st.rig.stimulus.phase,
                    self.d.st.stim_state(),
                    self.d.st.stim_keys(),
                )
                .into());
            }
        }
    }
}

/// It may start sound, or arm it.
fn starts(r: &Request) -> bool {
    matches!(
        r,
        Request::StimArm { .. }
            | Request::StimFire(_)
            | Request::Sweep { .. }
            | Request::DynamicsRun { .. }
            | Request::LevelStepsRun { .. }
    )
}

fn stops(r: &Request) -> bool {
    matches!(r, Request::StimStop | Request::StimStopGen(_))
}

/// The measurement whose generator the bar shows; `None`: this client's own.
fn shown(s: &AppState) -> Option<MeasId> {
    let r = &s.rig;
    r.sweep
        .plan
        .as_ref()
        .map(|p| p.meas)
        .or_else(|| {
            let m = s.pane_meas(s.layout.focus)?;
            matches!(m.config.kind, ac2_proto::model::MeasKind::Sweep { .. }).then_some(m.id)
        })
        .or_else(|| r.stimulus.bound.as_ref().map(|b| b.meas))
}

/// The shown generator in the daemon's state `d`.
fn shown_in<'a>(s: &AppState, d: &'a State) -> Option<&'a GenState> {
    match shown(s) {
        Some(meas) => d.generator.gen_of(GenKey::Meas { meas }),
        None => {
            let me = match &s.rig.conn {
                ac2_ui::state::ConnState::Connected { client_id, .. } => client_id,
                _ => return None,
            };
            let leases = d.generator.leases.iter().filter(|l| l.client == *me);
            let lease = leases.map(|l| l.lease).max()?;
            d.generator.gen_of(GenKey::Adhoc { lease })
        }
    }
}

fn phase_in(s: &AppState, d: &State) -> StimPhase {
    match shown_in(s, d) {
        Some(g) if g.firing => StimPhase::Firing,
        Some(g) if g.armed => StimPhase::Armed,
        _ => StimPhase::Idle,
    }
}

/// The phase, the bar and its keys say `truth`.
fn agrees(s: &AppState, truth: StimPhase) -> bool {
    let run = s.rig.sweep.plan.is_some() || s.rig.sweep.run.is_some();
    let (bar, keys) = match truth {
        StimPhase::Firing if run => (StimState::Firing, StimKeys::Run),
        StimPhase::Firing => (StimState::Firing, StimKeys::Playing),
        StimPhase::Armed => (StimState::Armed, StimKeys::Armed),
        _ => (StimState::Off, StimKeys::Off),
    };
    s.connected()
        && s.rig.stimulus.phase == truth
        && s.stim_state() == Some(bar)
        && s.stim_keys() == keys
}

/// The daemon is seen by the app to play the shown generator, and not in a run.
fn seen_playing(s: &AppState) -> bool {
    s.rig.sweep.plan.is_none()
        && s.rig.sweep.run.is_none()
        && s.daemon()
            .is_some_and(|d| phase_in(s, d) == StimPhase::Firing)
}

fn said(s: &AppState, x: &str) -> bool {
    s.toasts.list.iter().any(|t| t.text.contains(x))
}

/// Longer than every try of a call of the listed cases.
const GIVEN_UP: Duration = Duration::from_millis(900);
const TRY: Duration = Duration::from_millis(300);

/// A fire given up with neither answer nor state, then a level typed: the change's answer,
/// ahead of the state of the same moment, leaves the bar on what plays.
#[test]
fn a_change_answered_after_a_lost_fire_leaves_the_bar_on_what_plays() -> R {
    let mut r = Rig::new(TRY, stream_from_empty)?;
    r.d.arm()?;
    r.relay.hold_all(true);
    r.press("Enter");
    r.d.until("the fire given up", |s| said(s, "not confirmed"))?;
    r.press("Down");
    r.pump_for(Duration::from_millis(100));
    r.relay.hold_answers(false);
    r.pump_for(Duration::from_millis(150));
    r.settles("the change answered")?;
    assert_eq!(r.d.st.rig.stimulus.phase, StimPhase::Firing);
    assert!(r.press("Space").iter().any(stops));
    r.settles("stopped")
}

/// Two play and Esc's answer is lost; another client fires the one not shown: shown again,
/// it plays and Space stops it.
#[test]
fn a_lost_stop_of_all_leaves_no_generator_stopping() -> R {
    let mut r = Rig::new(TRY, measure_from_empty)?;
    let a = r.d.st.selected_meas().ok_or("a measurement")?.id;
    let b = r.second()?;
    for m in [b, a] {
        r.show(m);
        r.d.arm()?;
        r.d.play()?;
        r.d.until("it playing", |s| s.rig.stimulus.phase == StimPhase::Firing)?;
    }
    r.relay.hold_answers(true);
    assert!(r.press("Escape").iter().any(stops));
    r.pump_for(GIVEN_UP);
    r.relay.hold_answers(false);
    r.cli.block_on(async {
        r.lease.arm_meas(b).await?;
        r.lease.fire_gen(GenKey::Meas { meas: b }).await
    })?;
    r.settles("the first")?;
    r.show(b);
    r.settles("the second")?;
    assert_eq!(r.d.st.rig.stimulus.phase, StimPhase::Firing);
    assert!(r.press("Space").iter().any(stops));
    r.settles("stopped")
}

/// A fire the daemon reported playing, then stopped by another client, its answer lost and
/// the bar on another generator: it was confirmed, whatever plays now.
#[test]
fn a_fire_reported_playing_is_never_not_confirmed() -> R {
    let mut r = Rig::new(TRY, measure_from_empty)?;
    let a = r.d.st.selected_meas().ok_or("a measurement")?.id;
    let b = r.second()?;
    r.show(a);
    r.d.arm()?;
    r.relay.hold_answers(true);
    r.press("Enter");
    r.show(b);
    r.d.until("the first playing", |s| {
        s.daemon().is_some_and(|d| d.generator.firing())
    })?;
    r.cli.call(Command::GenStop {
        which: GenWhich::All,
    })?;
    r.d.until("silent", |s| {
        s.daemon().is_some_and(|d| !d.generator.firing())
    })?;
    r.pump_for(GIVEN_UP);
    assert!(!said(&r.d.st, "not confirmed: stimulus fired"));
    r.settles("after")
}

/// Another client's run of the same sweep got in first: Enter's is refused, and that is said
/// although the measurement plays.
#[test]
fn a_run_refused_for_another_clients_says_so() -> R {
    let mut r = Rig::new(TRY, |d| {
        measure_from_empty(d)?;
        arm_a_dialog_sweep(d)
    })?;
    r.d.until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
    let meas = shown(&r.d.st).ok_or("a sweep")?;
    r.relay.hold_all(true);
    r.cli.call(Command::SweepRun(ac2_proto::SweepRunArgs {
        lease_token: r.lease.token(),
        meas,
        name: None,
    }))?;
    assert!(r.press("Enter").iter().any(starts));
    // The state first, the refusal behind it.
    r.relay.hold_state(false);
    r.d.until("it playing", |s| {
        s.daemon().is_some_and(|d| d.generator.firing())
    })?;
    r.pump_for(Duration::from_millis(50));
    r.relay.hold_answers(false);
    r.d.until("the refusal said", |s| said(s, "refused"))?;
    r.press("Escape");
    r.settles("stopped")
}

/// A small generator of its own: a seed names its run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) % n
    }
}

/// What a seed's run is of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    /// Two measurements' generators.
    Two,
    /// This client's own generator, nothing measured.
    Own,
    /// A sweep's beside a measurement's.
    Sweep,
}

fn random_run(case: Case, seed: u64) -> R {
    const STEPS: usize = 60;
    // Every other seed loses the link in its longer silences.
    let dead_after = (seed % 2 == 1).then_some(Duration::from_millis(800));
    let mut r = Rig::quiet_for(Duration::from_millis(120), dead_after, |d| match case {
        Case::Own => stream_from_empty(d),
        _ => measure_from_empty(d),
    })?;
    let mut all = Vec::new();
    if case != Case::Own {
        all.push(r.d.st.selected_meas().ok_or("a measurement")?.id);
    }
    match case {
        Case::Two => all.push(r.second()?),
        Case::Sweep => {
            arm_a_dialog_sweep(&mut r.d)?;
            all.push(shown(&r.d.st).ok_or("a sweep")?);
        }
        Case::Own => {}
    }
    let mut x = Random(0x9e37_79b9_7f4a_7c15 ^ (seed + 1).wrapping_mul(0x2545_f491_4f6c_dd1d));
    let mut log = Vec::new();
    for _ in 0..STEPS {
        let playing = seen_playing(&r.d.st);
        // Back from a lost link the bar is empty until a state comes; the arm's answer may
        // be here before it.
        let armed = match r.d.st.stim_state() {
            Some(s) => s == StimState::Armed,
            None => r.d.st.own_stim() == ac2_ui::state::OwnStim::Armed,
        };
        let connected = r.d.st.connected() && r.d.st.overlay == Overlay::None;
        let act = x.below(20);
        log.push(act);
        let at = || format!("{case:?} seed {seed} at {log:?}");
        match act {
            0..=3 => {
                let q = r.press("Space");
                assert!(
                    !q.iter()
                        .any(|q| starts(q) && !matches!(q, Request::StimArm { .. }))
                );
                if playing && connected {
                    assert!(q.iter().any(stops), "Space sent {q:?}: {}", at());
                    assert!(!q.iter().any(starts), "Space sent {q:?}: {}", at());
                }
            }
            4..=7 => {
                let q = r.press("Enter");
                assert!(armed || !q.iter().any(starts), "Enter sent {q:?}: {}", at());
            }
            8 => {
                let q = r.press("Escape");
                assert!(!connected || q.iter().any(stops), "Esc: {}", at());
            }
            9 => drop(r.press("Down")),
            10 | 11 if all.len() > 1 => {
                let m = all[x.below(all.len() as u64) as usize];
                r.show(m);
            }
            12 | 13 if !all.is_empty() => {
                let meas = all[x.below(all.len() as u64) as usize];
                // Refused or not, it is what another client would do.
                let _ = r.cli.block_on(async {
                    r.lease.arm_meas(meas).await?;
                    r.lease.fire_gen(GenKey::Meas { meas }).await
                });
            }
            12 | 13 => {
                // The app's own generator, armed: any client may fire it.
                let s = r.cli.state();
                if let Some(g) = s.as_ref().and_then(|s| shown_in(&r.d.st, s)) {
                    let _ = r.cli.block_on(r.lease.fire_gen(g.key));
                }
            }
            14 => {
                r.cli.call(Command::GenStop {
                    which: GenWhich::All,
                })?;
            }
            15 => r.relay.hold_answers(true),
            16 => r.relay.hold_state(true),
            17 => r.relay.hold_answers(false),
            18 => r.relay.hold_state(false),
            _ => r.relay.hold_all(x.below(2) == 0),
        }
        // Past the last try of a call once in a while, else in the middle of it.
        let wait = [0, 0, 5, 20, 60, 330][x.below(6) as usize];
        r.pump_for(Duration::from_millis(wait));
    }
    r.settles(&format!("{case:?} seed {seed} after {log:?}"))?;
    for m in all {
        r.show(m);
        r.settles(&format!("{case:?} seed {seed}, {m:?} after {log:?}"))?;
    }
    // The stop key still stops, whatever went before.
    if seen_playing(&r.d.st) {
        assert!(r.press("Space").iter().any(stops));
    }
    assert!(r.press("Escape").iter().any(stops));
    r.settles(&format!("{case:?} seed {seed} stopped"))?;
    assert_eq!(r.truth(), StimPhase::Idle);
    Ok(())
}

fn seeds(case: Case, n: u64) -> R {
    let failed: Vec<String> = (0..n)
        .filter_map(|s| {
            let run =
                std::panic::AssertUnwindSafe(|| random_run(case, s).map_err(|e| e.to_string()));
            std::panic::catch_unwind(run)
                .unwrap_or_else(|_| Err(format!("{case:?} seed {s}: a panic above")))
                .err()
        })
        .collect();
    assert!(
        failed.is_empty(),
        "{} of {n} seeds:\n{}",
        failed.len(),
        failed.join("\n")
    );
    Ok(())
}

/// Keys, answers and states held, lost and out of order, and another client, at random.
#[test]
fn slow_the_app_says_what_the_daemon_plays_of_two_generators() -> R {
    seeds(Case::Two, 8)
}

#[test]
fn slow_the_app_says_what_the_daemon_plays_of_its_own_generator() -> R {
    seeds(Case::Own, 8)
}

#[test]
fn slow_the_app_says_what_the_daemon_plays_of_a_sweep() -> R {
    seeds(Case::Sweep, 8)
}
