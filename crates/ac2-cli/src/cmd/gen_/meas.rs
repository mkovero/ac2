//! A measurement's generator by name: `gen arm | fire | run | stop | list`.
//!
//! Arming reserves the measurement's outputs in the daemon and outlives the command; firing
//! plays only while a client holds the lease it fired under (its gate), so `gen fire` holds
//! the foreground, and a process that dies with it fires no more: the daemon fades the
//! generator back to armed. `--detach` alone hands the generator to the daemon.
//!
//! [`arm_meas`] and [`fire_meas`] are the pieces a command that plays a measurement's
//! generator without keys builds on (a run started at once, a transfer measured in one
//! command): arm, fire, hold, stop that one generator and nothing else.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ac2_client::{Client, ClientError, OnDrop, StimulusLease, expect_body};
use ac2_proto::model::{
    Detach, GenKey, GenKind, GenState, GenWhich, Generator, MeasKind, NoiseColour, State,
    StimSignal,
};
use ac2_proto::units::MeasId;
use ac2_proto::{Command, ErrorDetail, ReplyBody};
use serde_json::json;

use super::hold::{self, Until};
use super::{Known, Target, foreground, input, played, say, say_firing};
use crate::CliError;
use crate::args::{Cli, FireOpts, GenCmd, MeasRef};
use crate::cmd::{connect, find_meas};
use crate::output::{Notices, Out};
use crate::watch::quit_signal;
use ac2_scene::{format, rig, stim_bar};

/// How long an arm runs before the command says what it waits for: an arm on outputs still
/// fading out of the generator that left them answers once the fade has ended.
const WAIT_SAID_AFTER: Duration = Duration::from_millis(250);

/// `gen arm | fire | run | stop | list`; `None` for any other `gen` command.
pub(super) async fn run(
    cli: &Cli,
    cmd: &GenCmd,
    out: &mut Out<'_>,
) -> Option<Result<(), CliError>> {
    Some(match cmd {
        GenCmd::Arm { meas } => arm(cli, meas, out).await,
        GenCmd::Fire { meas, hold } => fire(cli, meas, hold, out).await,
        GenCmd::Run { meas } => keys(cli, meas, out).await,
        GenCmd::Stop { meas } => stop(cli, meas, out).await,
        GenCmd::List => list(cli, out).await,
        _ => return None,
    })
}

/// A measurement's generator fired under a lease of this process. The lease refreshes
/// itself while this is kept, and the generator plays while the lease lives; dropping it
/// stops that generator and releases, as [`Held::stop`] does with the replies awaited.
pub(crate) struct Held {
    pub(crate) lease: StimulusLease,
    pub(crate) key: GenKey,
    /// The generator entity as the fire left it.
    pub(crate) fired: Generator,
}

impl Held {
    /// Stops this generator (another plays on) and releases the lease.
    pub(crate) async fn stop(self) -> Result<(), CliError> {
        Ok(self.lease.end().await?)
    }
}

/// Arms measurement `meas`'s generator and leaves it armed: outputs reserved, silent, under
/// no lease once this returns.
pub(crate) async fn arm_meas(
    c: &Client,
    meas: MeasId,
    notices: &Notices,
) -> Result<Generator, CliError> {
    let lease = c.acquire_lease(OnDrop::Release).await?;
    let armed = arm_on(c, &lease, meas, notices).await;
    let end = lease.end().await;
    let g = armed?;
    end?;
    Ok(g)
}

/// Fires measurement `meas`'s generator, arming it first if it is not armed, under a new
/// lease of this process.
pub(crate) async fn fire_meas(
    c: &Client,
    meas: MeasId,
    notices: &Notices,
) -> Result<Held, CliError> {
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let key = GenKey::Meas { meas };
    if !is_armed(c, key).await? {
        arm_on(c, &lease, meas, notices).await?;
    }
    let fired = match lease.fire_gen(key).await {
        Ok(g) => g,
        Err(e) => return Err(said(c, e).await),
    };
    Ok(Held { lease, key, fired })
}

/// [`StimulusLease::arm_meas`], saying what it waits for when the outputs still fade, and
/// a refusal in words.
pub(super) async fn arm_on(
    c: &Client,
    lease: &StimulusLease,
    meas: MeasId,
    notices: &Notices,
) -> Result<Generator, CliError> {
    let arm = lease.arm_meas(meas);
    tokio::pin!(arm);
    let r = tokio::select! {
        r = &mut arm => r,
        () = tokio::time::sleep(WAIT_SAID_AFTER) => {
            notices.say(
                "waiting for its outputs to fade out of the generator that left them".into(),
            );
            arm.await
        }
    };
    match r {
        Ok(g) => Ok(g),
        Err(e) => Err(said(c, e).await),
    }
}

async fn is_armed(c: &Client, key: GenKey) -> Result<bool, CliError> {
    let st = c.snapshot().await?.state;
    Ok(st.generator.gen_of(key).is_some_and(|g| g.armed))
}

/// A daemon refusal, the owned output named by its number and label and its owner by name.
async fn said(c: &Client, e: ClientError) -> CliError {
    let ClientError::Daemon(p) = &e else {
        return e.into();
    };
    let Some(ErrorDetail::OutputOwned { output, owner }) = p.detail else {
        return e.into();
    };
    let Ok(snap) = c.snapshot().await else {
        return e.into();
    };
    let st = &snap.state;
    let label = format!(
        "output {}",
        rig::outputs_text(&[output], &st.outputs, |_| None)
    );
    CliError::Refused(stim_bar::output_owned(
        &label,
        owner_name(st, owner).as_deref(),
    ))
}

/// The measurement owning generator `key`; `None` for an ad-hoc generator.
pub(crate) fn owner_name(st: &State, key: GenKey) -> Option<String> {
    match key {
        GenKey::Meas { meas } => Some(st.measurements.iter().find(|m| m.id == meas).map_or_else(
            || format!("measurement {}", meas.0),
            |m| m.config.name.clone(),
        )),
        GenKey::Adhoc { .. } => None,
    }
}

/// The measurement named, and the command its run is made with when it is a sweep or a
/// dynamics measurement (those play only as runs, never fired by hand).
struct Named {
    id: MeasId,
    name: String,
    runs_with: Option<&'static str>,
}

fn named(st: &State, r: &MeasRef) -> Result<Named, CliError> {
    let m = find_meas(st, r)?;
    Ok(Named {
        id: m.id,
        name: m.config.name.clone(),
        runs_with: match m.config.kind {
            MeasKind::Sweep { .. } => Some("ac2 sweep run"),
            MeasKind::Dynamics { .. } => Some("ac2 dynamics run"),
            _ => None,
        },
    })
}

impl Named {
    /// Refused for a sweep or dynamics measurement: its generator plays its run.
    fn firable(&self) -> Result<(), CliError> {
        match self.runs_with {
            Some(cmd) => Err(CliError::Usage(format!(
                "{} plays a run, not a signal: run it with `{cmd} {}`",
                self.name, self.name
            ))),
            None => Ok(()),
        }
    }
}

async fn arm(cli: &Cli, r: &MeasRef, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let st = c.snapshot().await?.state;
    let m = named(&st, r)?;
    let g = arm_meas(&c, m.id, &out.notices.clone()).await?;
    let key = GenKey::Meas { meas: m.id };
    let line = g
        .gen_of(key)
        .map_or_else(|| m.name.clone(), |gs| describe(&st, &g, gs));
    let gs = g.gen_of(key);
    out.emit(
        &json!({ "armed": true, "meas": m.id, "generator": gs }),
        || format!("ARMED  {line}\nfire it with `ac2 gen fire {}`", m.name),
    )?;
    Ok(())
}

async fn fire(cli: &Cli, r: &MeasRef, o: &FireOpts, out: &mut Out<'_>) -> Result<(), CliError> {
    let until = match o.for_ {
        Some(t) if t.0.0 > 0.0 => Some(Until::Elapsed(Duration::from_secs_f64(t.0.0))),
        Some(_) => return Err(CliError::Usage("--for needs a duration above zero".into())),
        None if o.until_stopped => Some(Until::Stopped),
        None => None,
    };
    // A hold learns that another client stopped its generator only from the mirrored state.
    let c = connect(cli, !o.detach).await?;
    let st = c.snapshot().await?.state;
    let m = named(&st, r)?;
    m.firable()?;
    if o.detach {
        let detach = match until {
            Some(Until::Elapsed(d)) => Detach::For {
                ms: u64::try_from(d.as_millis()).unwrap_or(u64::MAX).max(1),
            },
            _ => Detach::UntilStopped,
        };
        return detached(&c, &m, detach, out).await;
    }
    let what = stim_what(&st, &m);
    let Some(until) = until else {
        let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
        if !is_armed(&c, GenKey::Meas { meas: m.id }).await? {
            arm_on(&c, &lease, m.id, &out.notices.clone()).await?;
        }
        let keys = input()?;
        return foreground(&c, lease, &Target::Meas(m.id), &what, out, keys, true).await;
    };
    // In place before the fire: a SIGTERM during it still stops cleanly.
    let quit = tokio::spawn(quit_signal());
    held(&c, m.id, &what, out, until, async {
        let _ = quit.await;
    })
    .await
}

/// Fires `meas`'s generator and holds it until `until`, `quit`, a stop from anywhere or
/// the lease's loss; then stops it alone and releases.
async fn held(
    c: &Client,
    meas: MeasId,
    what: &str,
    out: &mut Out<'_>,
    until: Until,
    quit: impl std::future::Future<Output = ()>,
) -> Result<(), CliError> {
    tokio::pin!(quit);
    let view = c.watch();
    let mut held = fire_meas(c, meas, &out.notices.clone()).await?;
    say_firing(c, held.key, &held.fired, what, out, false).await?;
    let fired = held.fired.rev;
    let outcome = tokio::select! {
        () = &mut quit => Ok(hold::Ended::Signal),
        r = hold::hold(&mut held.lease, view, held.key, fired, out, until) => r,
    };
    let lost = held.lease.lost().is_some();
    let end = held.stop().await;
    if !lost {
        let (reason, why) = hold::ended_words(&outcome);
        say(
            out,
            false,
            "stopped",
            &format!("stopped ({why}): {what} faded out and disarmed, lease released"),
            json!({ "reason": reason }),
        );
    }
    outcome?;
    end
}

/// Fires with no client attached and returns.
async fn detached(
    c: &Client,
    m: &Named,
    detach: Detach,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let lease = c.acquire_lease(OnDrop::Release).await?;
    let key = GenKey::Meas { meas: m.id };
    let fired = async {
        if !is_armed(c, key).await? {
            arm_on(c, &lease, m.id, &out.notices.clone()).await?;
        }
        match lease.fire_detached(key, detach).await {
            Ok(g) => Ok(g),
            Err(e) => Err(said(c, e).await),
        }
    }
    .await;
    let end = lease.end().await;
    let g = fired?;
    end?;
    let st = c.snapshot().await?.state;
    let line = g.gen_of(key).map(|gs| describe(&st, &g, gs));
    let line = line.unwrap_or_else(|| m.name.clone());
    out.emit(
        &json!({ "firing": true, "meas": m.id, "detached": detach }),
        || {
            let until = match detach {
                Detach::UntilStopped => "until stopped".to_owned(),
                Detach::For { ms } => format!(
                    "for {}",
                    stim_bar::running(Duration::from_millis(ms).as_secs_f64())
                ),
            };
            format!(
                "FIRING {line}, detached {until}: no client holds it; stop it with `ac2 gen stop {}`",
                m.name
            )
        },
    )?;
    Ok(())
}

/// `gen run M`: armed, Enter fires and holds in turn, quit stops it and releases.
async fn keys(cli: &Cli, r: &MeasRef, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, true).await?;
    let st = c.snapshot().await?.state;
    let m = named(&st, r)?;
    m.firable()?;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let keys = input()?;
    let what = stim_what(&st, &m);
    foreground(&c, lease, &Target::Meas(m.id), &what, out, keys, false).await
}

async fn stop(cli: &Cli, names: &[MeasRef], out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let st = c.snapshot().await?.state;
    let (which, idle) = if names.is_empty() {
        (GenWhich::All, Vec::new())
    } else {
        let mut gens = Vec::new();
        let mut idle = Vec::new();
        for r in names {
            let m = named(&st, r)?;
            let key = GenKey::Meas { meas: m.id };
            if st.generator.gen_of(key).is_some() {
                gens.push(key);
            } else {
                idle.push(m.name);
            }
        }
        (GenWhich::Gens { gens }, idle)
    };
    let stopping: Vec<String> = match &which {
        GenWhich::All => st
            .generator
            .generators
            .iter()
            .map(|g| owner_name(&st, g.key).unwrap_or_else(|| stim_bar::ADHOC.to_owned()))
            .collect(),
        GenWhich::Gens { gens } => gens.iter().filter_map(|k| owner_name(&st, *k)).collect(),
    };
    let rev = match &which {
        GenWhich::Gens { gens } if gens.is_empty() => st.generator.rev,
        _ => {
            let r = c.call(Command::GenStop { which }).await?;
            expect_body!("gen.stop", r, ReplyBody::Generator(g) => g.rev)?
        }
    };
    out.emit(
        &json!({ "stopped": true, "rev": rev, "generators": stopping, "not_armed": idle }),
        || {
            let mut t = if stopping.is_empty() {
                "nothing armed: nothing stopped".to_owned()
            } else {
                format!("stopped: {} faded out and disarmed", stopping.join(", "))
            };
            for n in &idle {
                t.push_str(&format!("\n{n}: not armed"));
            }
            t
        },
    )?;
    Ok(())
}

async fn list(cli: &Cli, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let st = c.snapshot().await?.state;
    let g = &st.generator;
    out.emit(
        &json!({
            "generators": g.generators,
            "leases": g.leases,
            "detecting": g.detecting,
        }),
        || list_text(&st),
    )?;
    Ok(())
}

/// `gen list`: a line per armed or firing generator, then a loopback detection's burst.
pub(crate) fn list_text(st: &State) -> String {
    let g = &st.generator;
    let mut lines: Vec<String> = g.generators.iter().map(|gs| describe(st, g, gs)).collect();
    if g.detecting {
        lines.push("loopback detection playing its burst".into());
    }
    if lines.is_empty() {
        "nothing armed".into()
    } else {
        lines.join("\n")
    }
}

/// One generator as `gen list` says it: `main: pink noise at −20.0 dBFS on 1 · Main L ·
/// firing`.
fn describe(st: &State, g: &Generator, gs: &GenState) -> String {
    let owner = owner_name(st, gs.key).unwrap_or_else(|| stim_bar::ADHOC.to_owned());
    let spec = match gs.key {
        GenKey::Adhoc { .. } => gs.kind.spec(),
        GenKey::Meas { meas } => st
            .measurements
            .iter()
            .find(|m| m.id == meas)
            .and_then(|m| m.config.stimulus.as_ref()),
    };
    let (what, level) = match (&gs.kind, spec) {
        (GenKind::Run { level }, _) => {
            let run = match gs.key {
                GenKey::Meas { meas } => st.measurements.iter().find(|m| m.id == meas),
                GenKey::Adhoc { .. } => None,
            };
            let run = match run.map(|m| &m.config.kind) {
                Some(MeasKind::Dynamics { .. }) => "dynamics run",
                _ => "sweep run",
            };
            (run.to_owned(), *level)
        }
        (GenKind::Live { .. }, Some(spec)) => (
            signal_words(st, g, gs.key, spec.signal),
            spec.signal.level(),
        ),
        (GenKind::Live { .. }, None) => (
            "a signal no longer stored".to_owned(),
            ac2_proto::units::Dbfs(f64::NAN),
        ),
    };
    let outputs: Vec<u16> = gs.outputs.iter().map(|r| r.output).collect();
    let state = match (gs.firing, gs.detached) {
        (true, Some(d)) => match d.until {
            None => "firing, detached until stopped".to_owned(),
            Some(until) => format!(
                "firing, detached, {} left",
                stim_bar::running(until.0.saturating_sub(wall_ns()) as f64 / 1e9)
            ),
        },
        (true, None) => "firing".to_owned(),
        (false, _) => "armed".to_owned(),
    };
    let level = if level.0.is_finite() {
        format!(" at {}", format::dbfs(level.0))
    } else {
        String::new()
    };
    format!(
        "{owner}: {what}{level} on {} · {state}",
        rig::outputs_text(&outputs, &st.outputs, |_| None)
    )
}

/// What measurement `m`'s stored stimulus plays, before it fires: `main: pink noise at
/// −20.0 dBFS on 1 · Main L`.
fn stim_what(st: &State, m: &Named) -> String {
    stim_text(st, m.id, &m.name)
}

/// What measurement `meas` (named `name`)'s stored stimulus plays: `main: pink noise at
/// −20.0 dBFS on 1 · Main L`.
pub(crate) fn stim_text(st: &State, meas: MeasId, name: &str) -> String {
    let spec = st
        .measurements
        .iter()
        .find(|x| x.id == meas)
        .and_then(|x| x.config.stimulus.as_ref());
    let Some(spec) = spec else {
        return name.to_owned();
    };
    let what = match spec.signal {
        StimSignal::Sine { freq, .. } => format!("sine {}", format::freq_exact(freq.0)),
        s => noise_words(s),
    };
    format!(
        "{name}: {what} at {} on {}",
        format::dbfs(spec.signal.level().0),
        rig::outputs_text(&spec.outputs(), &st.outputs, |_| None)
    )
}

fn noise_words(s: StimSignal) -> String {
    match s {
        StimSignal::Noise { colour, .. } => match colour {
            NoiseColour::White => "white noise".into(),
            NoiseColour::Pink => "pink noise".into(),
            NoiseColour::PeriodicPink { period } => {
                format!("periodic pink ({} samples)", period.0)
            }
        },
        StimSignal::Sine { freq, .. } => format!("sine {}", format::freq_exact(freq.0)),
    }
}

/// What a live generator plays: a sine as the daemon plays it, with its bin-lock word.
fn signal_words(st: &State, g: &Generator, key: GenKey, s: StimSignal) -> String {
    match played(g, key, Some(s), &Known::of(st)) {
        Some(l) => format!("sine {}", l.line()),
        None => noise_words(s),
    }
}

/// The wall clock, as the daemon states a detached generator's end.
fn wall_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests;
