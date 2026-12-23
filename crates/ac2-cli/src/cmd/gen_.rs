//! `gen <signal>` (foreground, holds the lease), `gen ceiling` (the system max level);
//! a measurement's generator by name (`gen arm | fire | run | stop | list`) in [`meas`].
//!
//! Safety: the level is a required typed dBFS value, checked against the daemon's ceiling
//! before the lease is even acquired. The command acquires and *arms* (arming does not
//! emit); only Enter fires. Esc, q, Ctrl-C, end of input, losing the lease or any error
//! stops output and releases the lease; if the process dies instead, the daemon's 1.5 s
//! lease expiry fades the output out. `--for` and `--until-stopped` replace only the keys
//! (fire at once, stop on time or on a signal), every other check stays.

use ac2_proto::{GenCeilingArgs, GenCeilingBoundArgs};
use std::io::IsTerminal;

use ac2_client::{Client, LeaseLost, OnDrop, StimulusLease, expect_body};
use ac2_proto::model::{
    BandLimit, BinLock, FilterOrder, GenKey, Generator, GeneratorSettings, MeasKind, Signal, State,
    StimSignal,
};
use ac2_proto::units::{MeasId, Rev, RigId, Samples};
use ac2_proto::{Command, ReplyBody};
use serde_json::json;
use tokio::sync::mpsc;

use super::connect;
use crate::CliError;
use crate::args::{Cli, GenCmd, GenOpts, SlopeArg};
use crate::output::Out;
use crate::watch::{Key, RawTerm, quit_signal};
use ac2_scene::bin_lock::{self, Fired, LockShown};
use ac2_scene::rig;
use ac2_scene::unit_text::LevelDbfs;
use ac2_scene::unit_text::channels_text;
use hold::{Until, unattended};
use std::time::Duration;

mod hold;
mod meas;

pub(crate) use hold::ended_view;
pub(crate) use meas::{Held, fire_meas, owner_name, stim_text};

/// The settings `gen` would send, validated without a daemon.
pub fn settings(cmd: &GenCmd) -> Result<Option<GeneratorSettings>, CliError> {
    let (signal, opts): (Signal, &GenOpts) = match cmd {
        GenCmd::Stop { .. }
        | GenCmd::Ceiling { .. }
        | GenCmd::Bound { .. }
        | GenCmd::Arm { .. }
        | GenCmd::Fire { .. }
        | GenCmd::Run { .. }
        | GenCmd::List => return Ok(None),
        GenCmd::Pink(o) => (Signal::Pink, o),
        GenCmd::White(o) => (Signal::White, o),
        GenCmd::Sine {
            freq,
            as_typed,
            opts,
        } => (
            Signal::Sine {
                freq: freq.0,
                on_bin: !as_typed,
            },
            opts,
        ),
        GenCmd::PeriodicPink { period, opts } => {
            let p = period.0;
            if !(1024..=(1 << 22)).contains(&p) || (p & (p - 1)) != 0 {
                return Err(CliError::Usage(
                    "--period must be a power of two, 1024 … 4194304 samples".into(),
                ));
            }
            (Signal::PeriodicPink { period: Samples(p) }, opts)
        }
    };
    let noise = !matches!(signal, Signal::Sine { .. });
    let band = match (opts.hp, opts.lp) {
        (None, None) => None,
        _ if !noise => {
            return Err(CliError::Usage(
                "--hp/--lp apply to noise signals only".into(),
            ));
        }
        (hp, lp) => {
            if let (Some(h), Some(l)) = (hp, lp)
                && h.0.0 >= l.0.0
            {
                return Err(CliError::Usage("--hp must be below --lp".into()));
            }
            Some(BandLimit {
                highpass: hp.map(|f| f.0),
                lowpass: lp.map(|f| f.0),
                order: match opts.slope {
                    SlopeArg::Db12 => FilterOrder::Second,
                    SlopeArg::Db24 => FilterOrder::Fourth,
                },
            })
        }
    };
    if opts.outputs.0.is_empty() {
        return Err(CliError::Usage("--out needs at least one channel".into()));
    }
    Ok(Some(GeneratorSettings {
        signal,
        level: opts.level.0,
        band,
        outputs: opts.outputs.0.clone(),
    }))
}

/// What the firing line names: the measurements by name, and whether a spectrum runs.
pub(crate) struct Known {
    names: Vec<(MeasId, String)>,
    spectra_running: bool,
}

impl Known {
    pub(crate) fn of(st: &State) -> Self {
        Self {
            names: st
                .measurements
                .iter()
                .map(|m| (m.id, m.config.name.clone()))
                .collect(),
            spectra_running: st
                .measurements
                .iter()
                .any(|m| m.running && matches!(m.config.kind, MeasKind::Spectrum { .. })),
        }
    }
}

/// The sine generator `key` fires (`signal`: what it plays) as the daemon plays it:
/// `1000.49 Hz · on bin`, `1000 Hz · as typed`, `1000 Hz · no spectrum running, played as
/// typed`; `None` for any other signal.
pub(crate) fn played(
    g: &Generator,
    key: GenKey,
    signal: Option<StimSignal>,
    known: &Known,
) -> Option<LockShown> {
    let own = g.gen_of(key)?;
    let Some(StimSignal::Sine { freq, on_bin, .. }) = signal else {
        return None;
    };
    let locks: Vec<(String, BinLock)> = g
        .bin_lock
        .iter()
        .map(|b| {
            let name = known
                .names
                .iter()
                .find(|(id, _)| *id == b.meas)
                .map_or_else(|| b.meas.0.to_string(), |(_, n)| n.clone());
            (name, b.lock)
        })
        .collect();
    let fired = own.played.map(|played| Fired {
        played,
        locks: &locks,
        fs: None,
        spectra_running: known.spectra_running,
    });
    Some(bin_lock::shown(freq, on_bin, fired.as_ref(), false))
}

fn signal_text(s: &GeneratorSettings) -> String {
    let sig = match s.signal {
        Signal::White => "white noise".to_owned(),
        Signal::Pink => "pink noise".to_owned(),
        Signal::PeriodicPink { period } => format!("periodic pink ({} samples)", period.0),
        // To the hundredth of a hertz, as the app's top bar and the harmonics plate print
        // it: a sine on an FFT bin is told from the round number beside it.
        Signal::Sine { freq, .. } => format!("sine {}", ac2_scene::format::freq_exact(freq.0)),
    };
    format!(
        "{sig} at {} on out {}",
        ac2_scene::format::dbfs(s.level.0),
        channels_text(&s.outputs)
    )
}

#[derive(Debug)]
pub(crate) enum Input {
    Key(Key),
    Eof,
}

/// Enter / quit from the terminal (raw mode) or, when stdin is not a terminal, from lines:
/// an empty line is Enter, `q` or end of input is quit.
pub(crate) fn input() -> Result<(Option<RawTerm>, mpsc::UnboundedReceiver<Input>), CliError> {
    let (tx, rx) = mpsc::unbounded_channel();
    if std::io::stdin().is_terminal() {
        let (term, mut keys) = RawTerm::enter(false)?;
        tokio::spawn(async move {
            while let Some(k) = keys.recv().await {
                if tx.send(Input::Key(k)).is_err() {
                    return;
                }
            }
        });
        Ok((Some(term), rx))
    } else {
        std::thread::spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match std::io::stdin().read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(Input::Eof);
                        return;
                    }
                    Ok(_) => {
                        let k = match line.trim() {
                            "q" | "quit" | "stop" => Key::Quit,
                            _ => Key::Enter,
                        };
                        if tx.send(Input::Key(k)).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Ok((None, rx))
    }
}

/// Says that the clocks to another rig did not hold through run `run`, where the daemon
/// marked it so: its trace looks like any other.
pub(crate) fn say_clocks_lost(
    out: &mut Out<'_>,
    raw: bool,
    run: &str,
    rig: Option<RigId>,
    state: Option<&ac2_proto::model::State>,
) {
    let Some(rig) = rig else { return };
    let name = state.map_or_else(String::new, |s| {
        ac2_scene::between_rigs::name_of(&s.remote, rig)
    });
    say(
        out,
        raw,
        "clocks_lost",
        &ac2_scene::cross_rig::clocks_lost_text(run, &name),
        json!({ "run_name": run, "rig": name }),
    );
}

pub(crate) fn say(
    out: &mut Out<'_>,
    raw: bool,
    event: &str,
    human: &str,
    extra: serde_json::Value,
) {
    if out.json {
        let mut j = json!({ "event": event });
        if let (Some(o), serde_json::Value::Object(e)) = (j.as_object_mut(), extra) {
            o.extend(e);
        }
        let _ = out.json_line(&j);
    } else {
        // Raw mode needs explicit carriage returns.
        let nl = if raw { "\r\n" } else { "\n" };
        let _ = write!(out.w, "{}{nl}", human.replace('\n', nl));
        let _ = out.w.flush();
    }
}

/// `gen ceiling [LEVEL] [--yes]`.
async fn ceiling(
    cli: &Cli,
    level: Option<LevelDbfs>,
    yes: bool,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let g = c.snapshot().await?.state.generator;
    let Some(LevelDbfs(to)) = level else {
        return show_ceiling(&g, out);
    };
    if to.0 > g.ceiling.0 && !yes {
        return Err(CliError::Refused(format!(
            "raising the system max level from {} to {} needs --yes",
            ac2_scene::format::dbfs(g.ceiling.0),
            ac2_scene::format::dbfs(to.0)
        )));
    }
    let (r, warnings) = c
        .call_warned(Command::GenCeiling(GenCeilingArgs {
            ceiling: to,
            confirm_raise: yes,
        }))
        .await?;
    super::osc::note_warnings(&c, &warnings, out).await;
    let now = expect_body!("gen.ceiling", r, ReplyBody::Generator(g) => g)?;
    out.emit(
        &json!({
            "ceiling": now.ceiling.0,
            "bound": now.ceiling_bound.0,
            "previous": g.ceiling.0,
            "stopped": g.armed_or_firing() && !now.armed_or_firing(),
        }),
        || {
            let mut s = rig::ceiling_changed(g.ceiling, now.ceiling);
            if g.armed_or_firing() && !now.armed_or_firing() {
                s.push_str("; the stimulus above it was stopped");
            }
            s
        },
    )?;
    Ok(())
}

/// The system max level in force with its bound (`gen ceiling`, `gen bound`).
fn show_ceiling(g: &Generator, out: &mut Out<'_>) -> Result<(), CliError> {
    let change = rig::ceiling_change(g);
    out.emit(
        &json!({
            "ceiling": g.ceiling.0,
            "bound": g.ceiling_bound.0,
            "bound_at_start": g.ceiling_bound_at_start.0,
            "changed": change,
        }),
        || {
            let mut s = format!("system max level {}", rig::ceiling_line(g));
            if let Some(ch) = &change {
                s.push_str(&format!(" ({ch})"));
            }
            s
        },
    )?;
    Ok(())
}

/// `gen bound [LEVEL --confirm LEVEL]`.
async fn bound(
    cli: &Cli,
    level: Option<LevelDbfs>,
    confirm: Option<LevelDbfs>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let before = c.snapshot().await?.state;
    let g = before.generator.clone();
    let (Some(LevelDbfs(to)), Some(LevelDbfs(confirm))) = (level, confirm) else {
        return show_ceiling(&g, out);
    };
    let (r, warnings) = c
        .call_warned(Command::GenCeilingBound(GenCeilingBoundArgs {
            ceiling_bound: to,
            confirm,
        }))
        .await?;
    super::osc::note_warnings(&c, &warnings, out).await;
    let now = expect_body!("gen.ceiling_bound", r, ReplyBody::Generator(g) => g)?;
    let after = super::state(&c).await?.stream;
    let done = rig::bound_after(&before, &now, &after);
    let stopped = done.stopped;
    // The app shows the stream's state itself; here the command that shows it is named.
    let reopen = done.reopen.map(|l| match after.stopped {
        Some(_) => format!("{l} (ac2 stream status)"),
        None => l,
    });
    out.emit(
        &json!({
            "ceiling": now.ceiling.0,
            "bound": now.ceiling_bound.0,
            "bound_at_start": now.ceiling_bound_at_start.0,
            "previous_bound": g.ceiling_bound.0,
            "stopped": stopped,
        }),
        || {
            let mut s = format!("system max level {}", rig::ceiling_line(&now));
            if stopped {
                s.push_str("; ");
                s.push_str(rig::BOUND_STOPPED);
            }
            if let Some(l) = &reopen {
                s.push('\n');
                s.push_str(l);
            }
            s
        },
    )?;
    Ok(())
}

pub(crate) async fn run(cli: &Cli, cmd: &GenCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    if let GenCmd::Ceiling { level, yes } = cmd {
        return ceiling(cli, *level, *yes, out).await;
    }
    if let GenCmd::Bound { level, confirm } = cmd {
        return bound(cli, *level, *confirm, out).await;
    }
    if let Some(r) = meas::run(cli, cmd, out).await {
        return r;
    }
    let Some(settings) = settings(cmd)? else {
        return Err(CliError::Usage("not a generator signal".into()));
    };
    let until = match gen_opts(cmd) {
        Some(o) if o.until_stopped => Some(Until::Stopped),
        Some(GenOpts { for_: Some(t), .. }) if t.0.0 > 0.0 => {
            Some(Until::Elapsed(Duration::from_secs_f64(t.0.0)))
        }
        Some(GenOpts { for_: Some(_), .. }) => {
            return Err(CliError::Usage("--for needs a duration above zero".into()));
        }
        _ => None,
    };
    // A hold learns that another client stopped its generator only from the mirrored
    // state, so it mirrors, keyed or not.
    let c = connect(cli, true).await?;
    let st = c.snapshot().await?.state;
    let ceiling = st.generator.ceiling;
    if settings.level.0 > ceiling.0 {
        return Err(CliError::Refused(format!(
            "level {} is above the daemon's ceiling {}",
            ac2_scene::format::dbfs(settings.level.0),
            ac2_scene::format::dbfs(ceiling.0)
        )));
    }
    if st.stream.open.is_none() {
        return Err(CliError::Usage(
            "no audio I/O open; open it with `ac2 stream open`".into(),
        ));
    }
    let Some(until) = until else {
        let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
        let keys = input()?;
        let what = signal_text(&settings);
        let target = Target::Adhoc(settings);
        return foreground(&c, lease, &target, &what, out, keys, false).await;
    };
    // Spawned so the signal handlers are in place before anything is armed: a SIGTERM
    // during the arm or the fire then stops cleanly instead of killing the process.
    let quit = tokio::spawn(quit_signal());
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    unattended(&c, lease, settings, out, until, async {
        let _ = quit.await;
    })
    .await
}

fn gen_opts(cmd: &GenCmd) -> Option<&GenOpts> {
    match cmd {
        GenCmd::Pink(o) | GenCmd::White(o) => Some(o),
        GenCmd::PeriodicPink { opts, .. } | GenCmd::Sine { opts, .. } => Some(opts),
        _ => None,
    }
}

/// What a keyed or held generator command plays: its own ad-hoc spec, or a measurement's
/// generator.
pub(crate) enum Target {
    Adhoc(GeneratorSettings),
    Meas(MeasId),
}

impl Target {
    fn key(&self, lease: &StimulusLease) -> GenKey {
        match self {
            Self::Adhoc(_) => lease.own_key(),
            Self::Meas(meas) => GenKey::Meas { meas: *meas },
        }
    }

    /// Armed (again): silent, what it holds; the generator rev of the arm.
    async fn arm(&self, c: &Client, lease: &StimulusLease, out: &Out<'_>) -> Result<Rev, CliError> {
        let g = match self {
            Self::Adhoc(settings) => lease.arm(settings.clone()).await?,
            Self::Meas(meas) => meas::arm_on(c, lease, *meas, &out.notices).await?,
        };
        Ok(g.rev)
    }

    async fn fire(&self, lease: &StimulusLease) -> Result<Generator, CliError> {
        Ok(lease.fire_gen(self.key(lease)).await?)
    }
}

/// Arms `target` (unless `firing`: then it was fired already) and reads keys: Enter fires
/// and holds in turn; Esc, q, Ctrl-C or end of input stop it. A stop from anywhere else,
/// a lost lease or an error end it too; its generator is then stopped and the lease
/// released (another client's generator plays on).
pub(crate) async fn foreground(
    c: &Client,
    mut lease: StimulusLease,
    target: &Target,
    what: &str,
    out: &mut Out<'_>,
    (term, mut rx): (Option<RawTerm>, mpsc::UnboundedReceiver<Input>),
    firing: bool,
) -> Result<(), CliError> {
    let raw = term.is_some();
    let key = target.key(&lease);
    let mut view = c.watch();
    // The generator rev of the fire it holds while firing; of the arm while armed.
    let mut fired: Option<Rev> = None;
    let mut armed = Rev(0);
    if firing {
        let g = target.fire(&lease).await?;
        fired = Some(g.rev);
        say_firing(c, key, &g, what, out, raw).await?;
        if !out.json {
            say(
                out,
                raw,
                "keys",
                "Enter: hold / fire   Esc, q, Ctrl-C: stop",
                json!({}),
            );
        }
    } else {
        armed = target.arm(c, &lease, out).await?;
        let extra = match target {
            Target::Adhoc(settings) => json!({ "settings": settings, "client_id": c.client_id() }),
            Target::Meas(meas) => json!({ "meas": meas, "client_id": c.client_id() }),
        };
        say(
            out,
            raw,
            "armed",
            &format!("ARMED  {what}\nEnter: fire / hold   Esc, q, Ctrl-C: stop"),
            extra,
        );
    }
    let quit = quit_signal();
    tokio::pin!(quit);
    let mut by_other = false;
    let outcome: Result<(), CliError> = loop {
        tokio::select! {
            _ = &mut quit => break Ok(()),
            lost = lease.wait_lost() => {
                let LeaseLost::Refused { msg, .. } = &lost;
                say(out, raw, "lost", &format!("LEASE LOST: {msg}"), json!({ "reason": msg }));
                break Err(CliError::Refused(format!("stimulus lease lost: {msg}")));
            }
            changed = view.changed() => {
                if changed.is_err() {
                    break Err(CliError::NotRunning("the connection to the daemon closed".into()));
                }
                let ended = match fired {
                    Some(f) => hold::ended_view(&mut view, key, f),
                    None => hold::disarmed_view(&mut view, key, armed),
                };
                if let Some(ended) = ended {
                    by_other = ended.is_ok();
                    break ended.map(drop);
                }
            }
            i = rx.recv() => match i {
                None | Some(Input::Eof) | Some(Input::Key(Key::Quit)) => break Ok(()),
                Some(Input::Key(Key::Enter)) => {
                    // Holding re-arms what was armed: silent, the same settings.
                    if fired.is_none() {
                        match target.fire(&lease).await {
                            // A sine says what the daemon plays it at, and whether on a bin,
                            // by the spectra as they run at this fire.
                            Ok(g) => {
                                fired = Some(g.rev);
                                if let Err(e) = say_firing(c, key, &g, what, out, raw).await {
                                    break Err(e);
                                }
                            }
                            Err(e) => break Err(e),
                        }
                    } else {
                        fired = None;
                        match target.arm(c, &lease, out).await {
                            Ok(rev) => {
                                armed = rev;
                                say(out, raw, "holding", "HOLD   armed, not emitting", json!({}));
                            }
                            Err(e) => break Err(e),
                        }
                    }
                }
            },
        }
    };
    let lost = lease.lost().is_some();
    let end = lease.end().await;
    drop(term);
    if !lost {
        let text = if by_other {
            "stopped (stopped by `gen stop`): output faded out, disarmed, lease released"
        } else {
            "stopped: output faded out, disarmed, lease released"
        };
        let reason = if by_other { "gen_stop" } else { "quit" };
        say(out, false, "stopped", text, json!({ "reason": reason }));
    }
    outcome?;
    end.map_err(CliError::from)
}

/// The firing line: a sine says what the daemon plays it at, and whether on a bin, by the
/// spectra as they run at this fire, not as when the sine was asked.
async fn say_firing(
    c: &Client,
    own: GenKey,
    g: &Generator,
    what: &str,
    out: &mut Out<'_>,
    raw: bool,
) -> Result<(), CliError> {
    let st = c.snapshot().await?.state;
    let known = Known::of(&st);
    let signal = match own {
        GenKey::Adhoc { .. } => g.gen_of(own).and_then(|o| o.kind.spec()).map(|s| s.signal),
        GenKey::Meas { meas } => st
            .measurements
            .iter()
            .find(|m| m.id == meas)
            .and_then(|m| m.config.stimulus.as_ref())
            .map(|s| s.signal),
    };
    match played(g, own, signal, &known) {
        Some(l) => say(
            out,
            raw,
            "firing",
            &format!("FIRING {what}: {}", l.line()),
            json!({
                "played": g.gen_of(own).and_then(|o| o.played),
                "bin_lock": g.bin_lock,
            }),
        ),
        None => say(out, raw, "firing", &format!("FIRING {what}"), json!({})),
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
