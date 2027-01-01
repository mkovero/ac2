//! `ac2 steps run`: plays a level-steps measurement in the foreground under the stimulus
//! lease, follows its steps, and prints the stored trace's table. A run stopped part-way
//! keeps its finished steps; their table is printed, marked incomplete.

use std::fmt::Write as _;

use ac2_client::{Client, LeaseLost, OnDrop, StimulusLease, expect_body};
use ac2_proto::model::{
    LevelStepsConfig, LevelStepsData, LevelStepsFailure, LevelStepsRun, LevelStepsStatus, MeasKind,
    Measurement,
};
use ac2_proto::units::{LevelStepsId, TraceId};
use ac2_proto::{Command, ReplyBody};
use serde_json::json;

use super::gen_::{Input, say, say_clocks_lost};
use super::run_fire::Fire;
use super::{connect, find_meas, state};
use crate::CliError;
use crate::args::{Cli, StepsCmd, StepsRunArgs};
use crate::output::Out;
use crate::watch::{Key, quit_signal};

/// `steps …`.
pub(crate) async fn run(cli: &Cli, cmd: &StepsCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    match cmd {
        StepsCmd::Run(a) => steps_run(cli, a, out).await,
    }
}

/// Says that run `r` ended early and why, and of the finished steps it kept whether the
/// clocks to another rig held through them.
fn say_ended(
    out: &mut Out<'_>,
    raw: bool,
    r: &LevelStepsRun,
    state: Option<&ac2_proto::model::State>,
) {
    let LevelStepsStatus::Failed { reason, msg, trace } = &r.status else {
        return;
    };
    say(
        out,
        raw,
        "failed",
        &format!("ENDED: {msg}"),
        json!({ "run": r.id, "reason": reason, "msg": msg, "trace": trace }),
    );
    if trace.is_some() {
        say_clocks_lost(out, raw, &r.name, &r.clocks_lost, state);
    }
}

/// Which columns the table prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Columns {
    /// Level played, the input's level, gain, THD, THD+N (a frequency first when several
    /// were played): within 100 columns.
    Narrow,
    /// Also the reference's level.
    Wide,
}

async fn steps_run(cli: &Cli, a: &StepsRunArgs, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, true).await?;
    let st = state(&c).await?;
    let m = find_meas(&st, &a.meas)?.clone();
    let MeasKind::LevelSteps { config } = &m.config.kind else {
        return Err(CliError::Usage(format!(
            "{} is not a level-steps measurement (`ac2 meas new steps …` makes one)",
            m.config.name
        )));
    };
    if st.stream.open.is_none() {
        return Err(CliError::Usage(
            "no audio I/O open; open it with `ac2 stream open`".into(),
        ));
    }
    let ceiling = st.generator.max_level.0;
    if let Some(l) = config.levels.iter().find(|l| l.0 > ceiling) {
        return Err(CliError::Refused(format!(
            "level {} is above the max level {}",
            ac2_scene::format::dbfs(l.0),
            ac2_scene::format::dbfs(ceiling)
        )));
    }
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let fire = Fire::new(a.now)?;
    let columns = if a.wide {
        Columns::Wide
    } else {
        Columns::Narrow
    };
    foreground(&c, lease, &m, config, a.name.clone(), columns, out, fire).await
}

/// The stored run.
pub(super) async fn trace_table(
    c: &Client,
    trace: TraceId,
) -> Result<Box<LevelStepsData>, CliError> {
    let r = c
        .call(Command::TraceGet {
            trace,
            peaks: Vec::new(),
        })
        .await?;
    let d = expect_body!("trace.get", r, ReplyBody::TraceData(d) => d)?;
    d.level_steps
        .ok_or_else(|| CliError::Refused(format!("trace {trace} holds no level-steps table")))
}

#[expect(
    clippy::too_many_arguments,
    reason = "one call site, every argument distinct"
)]
async fn foreground(
    c: &Client,
    mut lease: StimulusLease,
    meas: &Measurement,
    config: &LevelStepsConfig,
    name: Option<String>,
    columns: Columns,
    out: &mut Out<'_>,
    mut fire: Fire,
) -> Result<(), CliError> {
    let raw = fire.raw();
    // The measurement's own run generator: the daemon admits it at the loudest level.
    lease.arm_meas(meas.id).await?;
    let top = config.highest().map_or(f64::NAN, |l| l.0);
    say(
        out,
        raw,
        "armed",
        &format!(
            "ARMED  {} · sine {} · {} levels {} … {} · {} · {} steps of {:.1} s{}",
            meas.config.name,
            freqs(config.frequencies.iter().map(|f| f.0)),
            config.levels.len(),
            ac2_scene::format::dbfs(config.levels.first().map_or(f64::NAN, |l| l.0)),
            ac2_scene::format::dbfs(config.levels.last().map_or(f64::NAN, |l| l.0)),
            outs(&config.outputs),
            config.steps(),
            config.dwell.0,
            fire.armed_keys("the steps"),
        ),
        json!({
            "meas": meas.id,
            "settings": config,
            "highest_dbfs": top,
            "client_id": c.client_id(),
        }),
    );
    let mut watch = c.watch();
    let quit = quit_signal();
    tokio::pin!(quit);
    let mut run: Option<LevelStepsId> = None;
    let mut last: Option<LevelStepsStatus> = None;
    let mut start_now = fire.now();
    let mut stopping = false;
    // The trace stored, and whether the run ended before its last step.
    let outcome: Result<Option<(TraceId, bool)>, CliError> = loop {
        if std::mem::take(&mut start_now) {
            match play(c, &lease, meas, name.clone(), out, &fire).await {
                Ok(id) => run = Some(id),
                Err(e) => break Err(e),
            }
        }
        tokio::select! {
            _ = &mut quit, if !stopping => {
                if run.is_none() {
                    break Ok(None);
                }
                stopping = stop(c).await;
            }
            lost = lease.wait_lost() => {
                let LeaseLost::Refused { msg, .. } = &lost;
                say(out, raw, "lost", &format!("LEASE LOST: {msg}"), json!({ "reason": msg }));
                break Err(CliError::Refused(format!("stimulus lease lost: {msg}")));
            }
            i = fire.next(), if !stopping => match i {
                None | Some(Input::Eof) | Some(Input::Key(Key::Quit)) => {
                    if run.is_none() {
                        break Ok(None);
                    }
                    stopping = stop(c).await;
                }
                Some(Input::Key(Key::Enter)) if run.is_none() => {
                    match play(c, &lease, meas, name.clone(), out, &fire).await {
                        Ok(id) => run = Some(id),
                        Err(e) => break Err(e),
                    }
                }
                Some(Input::Key(Key::Enter)) => {}
            },
            silent = c.await_dead() => break Err(crate::watch::dead(c, silent)),
            changed = watch.changed(), if run.is_some() => {
                if changed.is_err() {
                    break Err(CliError::Refused("the connection to the daemon closed".into()));
                }
                let view = watch.borrow_and_update().clone();
                let Some(r) = view.state.as_ref().and_then(|s| s.level_steps.clone()) else {
                    continue;
                };
                if Some(r.id) != run || last.as_ref() == Some(&r.status) {
                    continue;
                }
                last = Some(r.status.clone());
                match r.status {
                    LevelStepsStatus::Playing { step, steps } => {
                        // Frequency outer, level inner, as the daemon plays them.
                        let n = r.levels.len().max(1);
                        let k = step as usize;
                        let what = match (r.played.get(k / n), r.levels.get(k % n)) {
                            (Some(f), Some(l)) => format!(
                                " · {} {}",
                                ac2_scene::format::freq_readout(f.0),
                                ac2_scene::format::dbfs(l.0)
                            ),
                            _ => String::new(),
                        };
                        say(
                            out,
                            raw,
                            "progress",
                            &format!("PLAYING step {}/{steps}{what}", step + 1),
                            json!({ "run": r.id, "step": step, "steps": steps }),
                        );
                    }
                    LevelStepsStatus::Done { trace } => {
                        say_clocks_lost(out, raw, &r.name, &r.clocks_lost, view.state.as_deref());
                        break Ok(Some((trace, false)));
                    }
                    LevelStepsStatus::Failed { reason, ref msg, trace } => {
                        say_ended(out, raw, &r, view.state.as_deref());
                        match trace {
                            Some(t) => break Ok(Some((t, true))),
                            None if reason == LevelStepsFailure::NoStimulus => {
                                break Err(CliError::Refused(format!("level-steps run: {msg}")))
                            }
                            None => break Err(CliError::Refused(format!(
                                "level-steps run ended before its first step: {msg}"
                            ))),
                        }
                    }
                }
            }
        }
    };
    let end = lease.end().await;
    drop(fire);
    let Some((trace, cut)) = outcome? else {
        say(
            out,
            false,
            "cancelled",
            "cancelled: nothing played, lease released",
            json!({}),
        );
        return end.map_err(CliError::from);
    };
    end.map_err(CliError::from)?;
    let d = trace_table(c, trace).await?;
    if out.json {
        let _ = out.json_line(&json!({
            "event": "stored",
            "trace": trace,
            "incomplete": d.incomplete(),
            "level_steps": d,
        }));
    } else {
        let _ = write!(out.w, "{}", table(trace, &d, columns));
    }
    if cut {
        return Err(CliError::Refused(format!(
            "level-steps run ended after {} of {} steps; those are stored",
            d.info.steps.len(),
            d.info.planned
        )));
    }
    Ok(())
}

/// `level_steps.run` of `meas` under `lease`, with its playing line.
async fn play(
    c: &Client,
    lease: &StimulusLease,
    meas: &Measurement,
    name: Option<String>,
    out: &mut Out<'_>,
    fire: &Fire,
) -> Result<LevelStepsId, CliError> {
    let r = c
        .call(Command::LevelStepsRun(ac2_proto::LevelStepsRunArgs {
            lease_token: lease.token(),
            meas: meas.id,
            name,
        }))
        .await?;
    let s = expect_body!("level_steps.run", r, ReplyBody::LevelSteps(s) => s)?;
    let freqs: Vec<String> = s
        .played
        .iter()
        .map(|f| ac2_scene::format::freq_exact(f.0))
        .collect();
    say(
        out,
        fire.raw(),
        "playing",
        &format!("PLAYING at {} · {}", freqs.join(", "), fire.stops()),
        json!({ "run": s.id, "played_hz": s.played }),
    );
    Ok(s.id)
}

/// Stops a playing run; the daemon keeps its finished steps and the watch reports the end.
async fn stop(c: &Client) -> bool {
    let _ = c
        .call(Command::GenStop {
            which: ac2_proto::model::GenWhich::All,
        })
        .await;
    true
}

/// `1.00 kHz`, `100 Hz, 1.00 kHz`.
fn freqs(f: impl Iterator<Item = f64>) -> String {
    f.map(ac2_scene::format::freq_readout)
        .collect::<Vec<_>>()
        .join(", ")
}

/// `out 5, out 6`.
fn outs(o: &[u16]) -> String {
    o.iter()
        .map(|o| format!("out {}", o + 1))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The table of a stored run: its head line, then a block per measured input (its name and
/// gain line, a row per step; a `freq` column leads when the run played several), as the
/// app's level-steps table reads.
pub(crate) fn table(trace: TraceId, d: &LevelStepsData, columns: Columns) -> String {
    let t = ac2_scene::distortion::level_steps::table(d, columns == Columns::Wide);
    let mut s = format!("trace {trace}: {}\n{}", t.head, t.text());
    if columns == Columns::Narrow {
        let _ = writeln!(
            s,
            "the reference's level too: --wide; every value: ac2 trace export {trace} --csv FILE"
        );
    }
    s
}

#[cfg(test)]
mod tests;
