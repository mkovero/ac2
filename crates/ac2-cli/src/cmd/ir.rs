//! `ir capture` and `sweep run`: a sweep measurement run in the foreground
//! (`docs/design/sweep-distortion.md`, `docs/design/measurement-tree.md`); `ir metrics`: the
//! room parameters of a stored sweep (`docs/design/room-metrics.md`).
//!
//! `ir capture` takes the sweep's settings as flags and runs the sweep measurement with
//! exactly those settings, making one when there is none: the same command again is the
//! next run of the same measurement. `sweep run` runs a measurement made with `meas new
//! sweep`. Each run is stored under its measurement.
//!
//! Safety as `gen`: the level is a required typed dBFS value, checked against the daemon's
//! ceiling before the lease is acquired; the command acquires and *arms* with the sweep
//! (arming does not emit) and only Enter plays it. Esc, q, Ctrl-C or end of input before
//! Enter cancels; while it plays they stop the sweep (`gen.stop`), and the daemon discards
//! the run. If the process dies, the daemon's lease expiry stops the output and the run.

use ac2_client::{Client, LeaseLost, OnDrop, StimulusLease, expect_body};
use ac2_proto::model::{
    EssSpec, LfHarmonics, MeasConfig, MeasKind, Measurement, Resolution, State, SweepConfig,
    SweepInputKind, SweepStatus, TraceData, TraceSource,
};
use ac2_proto::units::{Dbfs, Hz, Seconds, SweepId, TraceId};
use ac2_proto::{Command, ReplyBody};
use ac2_scene::distortion::{self, Reading};
use ac2_scene::room::{BandSet, room_table};
use ac2_scene::view::DistortionUnit;
use serde_json::json;

use super::gen_::{Input, say};
use super::run_fire::Fire;
use super::{connect, find_meas, find_trace, state};
use crate::CliError;
use crate::args::{Cli, IrCaptureArgs, IrCmd, IrMetricsArgs, SweepCmd, SweepRunArgs};
use crate::output::Out;
use crate::watch::{Key, quit_signal};
use ac2_scene::remote_inputs::StreamInputNames;
use ac2_scene::unit_text::channels_text;

pub(crate) async fn run(cli: &Cli, cmd: &IrCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    match cmd {
        IrCmd::Capture(a) => capture(cli, a, out).await,
        IrCmd::Metrics(a) => metrics(cli, a, out).await,
    }
}

async fn metrics(cli: &Cli, a: &IrMetricsArgs, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let st = state(&c).await?;
    let t = find_trace(&st, &a.trace)?;
    let data = c.call(Command::TraceGet { trace: t.id }).await?;
    let data = expect_body!("trace.get", data, ReplyBody::TraceData(d) => d)?;
    let set = if a.third {
        BandSet::Third
    } else {
        BandSet::Octave
    };
    print_room(out, &data, set)
}

/// The room parameters of a sweep trace: the table, or `{trace, name, room}` as JSON (every
/// band of both sets, refusals tagged with their reason).
pub fn print_room(out: &mut Out<'_>, data: &TraceData, set: BandSet) -> Result<(), CliError> {
    let Some(s) = &data.sweep else {
        return Err(CliError::Usage(format!(
            "trace {} is not a sweep: room parameters come from a sweep's impulse response \
             (`ac2 ir capture`)",
            data.meta.id
        )));
    };
    let Some(r) = &s.room else {
        return Err(CliError::Refused(format!(
            "trace {} has no room parameters (imported from an export written without them)",
            data.meta.id
        )));
    };
    out.emit(
        &json!({ "trace": data.meta.id, "name": data.meta.edit.name, "room": r }),
        || room_table(r, set).text().trim_end().to_owned(),
    )?;
    Ok(())
}

/// A sweep's settings as typed (`meas new sweep`, `ir capture`).
pub struct SweepFlags {
    pub reference: u16,
    /// Measurement inputs, each recorded into its own trace.
    pub mics: Vec<u16>,
    pub outputs: Vec<u16>,
    /// Levels, played in this order.
    pub levels: Vec<Dbfs>,
    pub from: Hz,
    pub to: Hz,
    pub duration: Seconds,
    pub repeats: u8,
    pub gate: Option<Seconds>,
    pub tail: Option<Seconds>,
    pub lf_harmonics: LfHarmonics,
    pub resolution: Resolution,
}

/// The sweep measurement settings of `f`, validated without a daemon.
pub fn sweep_config(f: &SweepFlags) -> Result<SweepConfig, CliError> {
    if f.from.0 >= f.to.0 {
        return Err(CliError::Usage("--from must be below --to".into()));
    }
    if f.duration.0 <= 0.0 {
        return Err(CliError::Usage("--duration must be positive".into()));
    }
    if f.outputs.is_empty() {
        return Err(CliError::Usage("--out needs at least one channel".into()));
    }
    ac2_proto::model::check_sweep_inputs(f.reference, &f.mics)
        .map_err(|e| CliError::Usage(e.to_string()))?;
    ac2_proto::model::check_sweep_levels(&f.levels)
        .map_err(|e| CliError::Usage(format!("--level: {e}")))?;
    Ok(SweepConfig {
        reference_input: f.reference,
        measurement_inputs: f.mics.clone(),
        outputs: f.outputs.clone(),
        levels: f.levels.clone(),
        sweep: EssSpec::with_fades(f.from, f.to, f.duration),
        repeats: f.repeats,
        gate: f.gate,
        tail: f.tail,
        lf_harmonics: f.lf_harmonics,
        resolution: f.resolution,
    })
}

/// The settings `ir capture` runs with; `inputs` (reference, mics) are the typed ones or
/// those of the `--meas` transfer measurement, resolved by the caller.
pub fn request(
    a: &IrCaptureArgs,
    (reference, mics): (u16, Vec<u16>),
) -> Result<SweepConfig, CliError> {
    sweep_config(&SweepFlags {
        reference,
        mics,
        outputs: a.outputs.0.clone(),
        levels: a.level.iter().map(|l| l.0).collect(),
        from: a.from.0,
        to: a.to.0,
        duration: a.duration.0,
        repeats: a.repeats,
        gate: a.gate.map(|g| g.0),
        tail: a.tail.map(|t| t.0),
        lf_harmonics: a.lf_harmonics.into(),
        resolution: a.resolution.columns().map_err(CliError::Usage)?,
    })
}

fn describe(r: &SweepConfig, names: &StreamInputNames<'_>) -> String {
    let lf = match r.lf_harmonics {
        LfHarmonics::Standard => "",
        LfHarmonics::Fine => " · LF harmonics fine",
    };
    format!(
        "sweep {} – {}, {} s × {} at {} on out {} · in {} re in {} · resolution {}{lf}",
        ac2_scene::format::freq_readout(r.sweep.start.0),
        ac2_scene::format::freq_readout(r.sweep.end.0),
        ac2_scene::format::fixed(r.sweep.duration.0, 1),
        r.repeats,
        ac2_scene::progress::sweep_levels(&r.levels),
        channels_text(&r.outputs),
        names.list(&r.measurement_inputs),
        names.name(r.reference_input),
        ac2_scene::format::resolution(r.resolution)
    )
}

/// The sweep measurement `ir capture` runs: the one with exactly these settings (repeating
/// the command is a re-run of the same measurement, as Space is in the app's sweep view),
/// else a new one named `Sweep <n>`.
pub(crate) async fn sweep_meas_for(
    c: &Client,
    st: &State,
    config: &SweepConfig,
) -> Result<Measurement, CliError> {
    if let Some(m) = st
        .measurements
        .iter()
        .find(|m| matches!(&m.config.kind, MeasKind::Sweep { config: x } if x == config))
    {
        return Ok(m.clone());
    }
    let name = (1u32..)
        .map(|n| format!("Sweep {n}"))
        .find(|n| st.measurements.iter().all(|m| m.config.name != *n))
        .unwrap_or_else(|| "Sweep".into());
    super::meas::meas_call(
        c,
        Command::MeasCreate {
            config: MeasConfig {
                scope: ac2_proto::model::MeasScope::Session,
                name,
                kind: MeasKind::Sweep {
                    config: config.clone(),
                },
                stimulus: None,
            },
        },
    )
    .await
}

/// Checks before the lease is taken: every level against the daemon's ceiling, an open
/// stream.
fn check_runnable(st: &State, config: &SweepConfig) -> Result<(), CliError> {
    let ceiling = st.generator.ceiling;
    if let Some(l) = config.levels.iter().find(|l| l.0 > ceiling.0) {
        return Err(CliError::Refused(format!(
            "level {} is above the daemon's ceiling {}",
            ac2_scene::format::dbfs(l.0),
            ac2_scene::format::dbfs(ceiling.0)
        )));
    }
    if st.stream.open.is_none() {
        return Err(CliError::Usage(
            "no audio I/O open; open it with `ac2 stream open`".into(),
        ));
    }
    Ok(())
}

async fn capture(cli: &Cli, a: &IrCaptureArgs, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, true).await?;
    let st = state(&c).await?;
    let inputs = match (&a.meas, &a.reference, &a.mic) {
        (Some(m), _, _) => match &find_meas(&st, m)?.config.kind {
            MeasKind::Transfer { config } => {
                (config.reference_input, vec![config.measurement_input])
            }
            _ => {
                return Err(CliError::Usage(format!(
                    "{} is not a transfer measurement",
                    m.0
                )));
            }
        },
        (None, Some(r), Some(m)) => (
            super::inputs::resolve(r, Some(&st))?,
            super::inputs::resolve_list(m, Some(&st))?,
        ),
        _ => return Err(CliError::Usage("give --ref and --mic, or --meas".into())),
    };
    let config = request(a, inputs)?;
    check_runnable(&st, &config)?;
    let m = sweep_meas_for(&c, &st, &config).await?;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let fire = Fire::new(a.now)?;
    foreground(&c, lease, &m, a.name.clone(), out, fire).await
}

/// `sweep run`: a sweep measurement with its own settings.
async fn sweep_run(cli: &Cli, a: &SweepRunArgs, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, true).await?;
    let st = state(&c).await?;
    let m = find_meas(&st, &a.meas)?.clone();
    let MeasKind::Sweep { config } = &m.config.kind else {
        return Err(CliError::Usage(format!(
            "{} is not a sweep measurement (`ac2 meas new sweep …` makes one)",
            m.config.name
        )));
    };
    check_runnable(&st, config)?;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let fire = Fire::new(a.now)?;
    foreground(&c, lease, &m, a.name.clone(), out, fire).await
}

/// `sweep …`.
pub(crate) async fn sweep(cli: &Cli, cmd: &SweepCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    match cmd {
        SweepCmd::Run(a) => sweep_run(cli, a, out).await,
    }
}

/// How a run ended.
enum End {
    /// Quit before Enter: nothing played.
    Cancelled,
    /// One trace per level and measurement input.
    Stored(Vec<TraceId>),
    /// Ended before its last level: the traces of the levels finished before it, and why.
    Incomplete(Vec<TraceId>, String),
}

/// `sweep.run` of `meas` under `lease`, with its playing line: the run, its repeats and its
/// levels.
async fn play(
    c: &Client,
    lease: &StimulusLease,
    meas: &Measurement,
    name: Option<String>,
    out: &mut Out<'_>,
    fire: &Fire,
) -> Result<(SweepId, u8, Vec<Dbfs>), CliError> {
    let r = c
        .call(Command::SweepRun(ac2_proto::SweepRunArgs {
            lease_token: lease.token(),
            meas: meas.id,
            name,
        }))
        .await?;
    let s = expect_body!("sweep.run", r, ReplyBody::Sweep(s) => s)?;
    let level = match s.levels.as_slice() {
        [_] => String::new(),
        ls => format!(
            "level 1/{} {} · ",
            ls.len(),
            ac2_scene::format::dbfs(ls[0].0)
        ),
    };
    say(
        out,
        fire.raw(),
        "playing",
        &format!(
            "PLAYING {level}sweep 1/{} ({:.1} s{}) · {}",
            s.repeats,
            s.total().0,
            if s.levels.len() > 1 { " in all" } else { "" },
            fire.stops()
        ),
        json!({
            "run": s.id, "level": 1, "levels": s.levels.len(),
            "repeat": 1, "repeats": s.repeats
        }),
    );
    Ok((s.id, s.repeats, s.levels))
}

async fn foreground(
    c: &Client,
    mut lease: StimulusLease,
    meas: &Measurement,
    name: Option<String>,
    out: &mut Out<'_>,
    mut fire: Fire,
) -> Result<(), CliError> {
    let MeasKind::Sweep { config: req } = &meas.config.kind else {
        return Err(CliError::Usage(format!(
            "{} is not a sweep measurement",
            meas.config.name
        )));
    };
    let raw = fire.raw();
    let st = super::inputs::state_naming_meas(c, meas).await?;
    lease.arm_meas(meas.id).await?;
    say(
        out,
        raw,
        "armed",
        &format!(
            "ARMED  {} · {}{}",
            meas.config.name,
            describe(req, &super::inputs::names(st.as_ref())),
            fire.armed_keys("the sweep")
        ),
        json!({ "meas": meas.id, "settings": req, "client_id": c.client_id() }),
    );
    let mut watch = c.watch();
    let quit = quit_signal();
    tokio::pin!(quit);
    let mut run: Option<(SweepId, u8, Vec<Dbfs>)> = None;
    let mut last: Option<SweepStatus> = None;
    let mut start_now = fire.now();
    let outcome: Result<End, CliError> = loop {
        if std::mem::take(&mut start_now) {
            match play(c, &lease, meas, name.clone(), out, &fire).await {
                Ok(r) => run = Some(r),
                Err(e) => break Err(e),
            }
        }
        tokio::select! {
            _ = &mut quit => break stop(c, run.as_ref().map(|r| r.2.len()), out, raw).await,
            lost = lease.wait_lost() => {
                let LeaseLost::Refused { msg, .. } = &lost;
                say(out, raw, "lost", &format!("LEASE LOST: {msg}"), json!({ "reason": msg }));
                break Err(CliError::Refused(format!("stimulus lease lost: {msg}")));
            }
            i = fire.next() => match i {
                None | Some(Input::Eof) | Some(Input::Key(Key::Quit)) => {
                    break stop(c, run.as_ref().map(|r| r.2.len()), out, raw).await;
                }
                Some(Input::Key(Key::Enter)) if run.is_none() => {
                    match play(c, &lease, meas, name.clone(), out, &fire).await {
                        Ok(r) => run = Some(r),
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
                let Some(r) = view.state.as_ref().and_then(|s| s.sweep.clone()) else {
                    continue;
                };
                let Some((id, repeats, levels)) = &run else { continue };
                let (id, repeats) = (*id, *repeats);
                if r.id != id || last.as_ref() == Some(&r.status) {
                    continue;
                }
                last = Some(r.status.clone());
                let progress = json!({
                    "run": id, "levels": levels.len(), "repeats": repeats
                });
                match r.status {
                    SweepStatus::Playing { level, repeat: 1 } if level > 1 => say(
                        out,
                        raw,
                        "playing",
                        &format!(
                            "PLAYING level {level}/{} {}",
                            levels.len(),
                            levels
                                .get(usize::from(level - 1))
                                .map_or_else(String::new, |l| ac2_scene::format::dbfs(l.0))
                        ),
                        json!({ "level": level, "repeat": 1, "progress": progress }),
                    ),
                    SweepStatus::Playing { level, repeat } if repeat > 1 => say(
                        out,
                        raw,
                        "playing",
                        &format!("PLAYING sweep {repeat}/{repeats}"),
                        json!({ "run": id, "level": level, "repeat": repeat, "repeats": repeats }),
                    ),
                    SweepStatus::Playing { .. } => {}
                    SweepStatus::Analysing => say(
                        out,
                        raw,
                        "analysing",
                        "ANALYSING",
                        json!({ "run": id }),
                    ),
                    SweepStatus::Done { traces } => break Ok(End::Stored(traces)),
                    SweepStatus::Failed { reason, msg, traces } if !traces.is_empty() => {
                        say(
                            out,
                            raw,
                            "failed",
                            &format!(
                                "INCOMPLETE: {msg} · {} trace(s) of the levels before kept",
                                traces.len()
                            ),
                            json!({ "run": id, "reason": reason, "msg": msg, "traces": traces }),
                        );
                        break Ok(End::Incomplete(traces, msg));
                    }
                    SweepStatus::Failed { reason, msg, .. } => {
                        say(
                            out,
                            raw,
                            "failed",
                            &format!("FAILED: {msg}"),
                            json!({ "run": id, "reason": reason, "msg": msg }),
                        );
                        break Err(CliError::Refused(format!("sweep failed: {msg}")));
                    }
                }
            }
        }
    };
    let end = lease.end().await;
    drop(fire);
    let traces = match outcome? {
        End::Cancelled => {
            say(
                out,
                false,
                "cancelled",
                "cancelled: nothing played, lease released",
                json!({}),
            );
            return end.map_err(CliError::from);
        }
        End::Stored(t) => (t, None),
        End::Incomplete(t, msg) => (t, Some(msg)),
    };
    end.map_err(CliError::from)?;
    let (traces, incomplete) = traces;
    for trace in traces {
        let data = c.call(Command::TraceGet { trace }).await?;
        let data = expect_body!("trace.get", data, ReplyBody::TraceData(d) => d)?;
        let grid = c.grid(data.meta.grid_id).await?;
        let freqs = grid.centres();
        print_summary(out, &data, &freqs);
    }
    match incomplete {
        Some(msg) => Err(CliError::Refused(format!("sweep incomplete: {msg}"))),
        None => Ok(()),
    }
}

/// Stops a playing run of `levels` levels (the daemon discards the level playing and keeps
/// those finished before it); before Enter there is nothing to stop.
async fn stop(
    c: &Client,
    levels: Option<usize>,
    out: &mut Out<'_>,
    raw: bool,
) -> Result<End, CliError> {
    let Some(levels) = levels else {
        return Ok(End::Cancelled);
    };
    let _ = c
        .call(Command::GenStop {
            which: ac2_proto::model::GenWhich::All,
        })
        .await;
    if levels > 1 {
        say(
            out,
            raw,
            "stopped",
            "STOPPED: the level playing was discarded; levels finished before it are kept",
            json!({}),
        );
        return Err(CliError::Refused(
            "sweep stopped; the run is incomplete".into(),
        ));
    }
    say(
        out,
        raw,
        "stopped",
        "STOPPED: the sweep was discarded",
        json!({}),
    );
    Err(CliError::Refused("sweep stopped; nothing stored".into()))
}

fn reading_json(r: Reading) -> serde_json::Value {
    match r {
        Reading::NotMeasured => json!({ "measured": false }),
        Reading::BelowFloor(f) => json!({ "below_floor": true, "floor_db": f }),
        Reading::Level(v) => json!({ "db": v, "percent": distortion::percent(v) }),
    }
}

/// The summary of a stored sweep: THD at 100 Hz / 1 kHz / 10 kHz, each order's highest
/// valid point, the arrival and the reference level.
pub fn print_summary(out: &mut Out<'_>, data: &TraceData, freqs: &[f64]) {
    let Some(s) = &data.sweep else {
        return;
    };
    let sum = distortion::summary(s, freqs);
    let unit = DistortionUnit::Db;
    if out.json {
        let j = json!({
            "event": "done",
            "trace": data.meta.id,
            "name": data.meta.edit.name,
            "arrival_ms": s.info.arrival.0 * 1000.0,
            "reference_db": s.info.reference_level.0,
            "repeats": s.info.repeats,
            "clipped": s.info.clipped,
            "thd": sum.thd.iter().map(|(f, r)| {
                let mut v = reading_json(*r);
                v["hz"] = json!(f);
                v
            }).collect::<Vec<_>>(),
            "max": sum.peaks.iter().map(|(k, p)| json!({
                "order": k,
                "hz": p.map(|x| x.0),
                "db": p.map(|x| x.1),
            })).collect::<Vec<_>>(),
            "reference_max": sum.reference_peaks.iter().map(|(k, p)| json!({
                "order": k,
                "hz": p.map(|x| x.0),
                "db": p.map(|x| x.1),
            })).collect::<Vec<_>>(),
            "near_reference": sum.near_reference.iter().map(|n| json!({
                "order": n.order,
                "points": n.columns,
                "lo_hz": n.span_hz.0,
                "hi_hz": n.span_hz.1,
            })).collect::<Vec<_>>(),
            "room": s.room,
        });
        let _ = out.json_line(&j);
        return;
    }
    let mut t = format!(
        "DONE   trace {} {:?}: arrival {} · reference {} · {} × {} s{}\n",
        data.meta.id,
        data.meta.edit.name,
        ac2_scene::format::delay(s.info.arrival.0),
        ac2_scene::format::db_readout(s.info.reference_level.0),
        s.info.repeats,
        ac2_scene::format::fixed(s.info.duration.0, 2),
        if s.info.clipped {
            " · CLIPPED: lower the level"
        } else {
            ""
        }
    );
    for (f, r) in &sum.thd {
        let _ = std::fmt::Write::write_fmt(
            &mut t,
            format_args!(
                "  THD at {:>9}  {:>12}  {}\n",
                ac2_scene::format::freq_readout(*f),
                distortion::reading_text(*r, unit),
                match r {
                    Reading::Level(v) => distortion::percent_text(*v),
                    _ => String::new(),
                }
            ),
        );
    }
    for (k, p) in &sum.peaks {
        let line = match p {
            Some((f, v)) => format!(
                "  max {:<3}         {:>12}  {} at {}\n",
                distortion::order_name(*k),
                distortion::db_text(*v),
                distortion::percent_text(*v),
                ac2_scene::format::freq_readout(*f)
            ),
            None => format!(
                "  max {:<3}         below the noise floor everywhere\n",
                distortion::order_name(*k)
            ),
        };
        t.push_str(&line);
    }
    for (k, p) in &sum.reference_peaks {
        let name = distortion::reference_order_name(*k);
        let line = match p {
            Some((f, v)) => format!(
                "  max {name:<12}{:>12}  {} at {}\n",
                distortion::db_text(*v),
                distortion::percent_text(*v),
                ac2_scene::format::freq_readout(*f)
            ),
            None => format!("  max {name:<12} below the noise floor everywhere\n"),
        };
        t.push_str(&line);
    }
    for n in &sum.near_reference {
        t.push_str(&format!(
            "  {}: the loopback's own distortion may be in it\n",
            distortion::near_reference_text(n)
        ));
    }
    // A line input's decay is an electrical path's, not a room's: its table is there when
    // asked for, not in every summary.
    let line = matches!(
        data.meta.source,
        TraceSource::Sweep {
            input_kind: SweepInputKind::Line,
            ..
        }
    );
    match &s.room {
        Some(_) if line => t.push_str(&format!(
            "  room parameters: ac2 ir metrics {}\n",
            data.meta.id
        )),
        Some(r) => {
            for l in room_table(r, BandSet::Octave).text().lines() {
                t.push_str(&format!("  {l}\n"));
            }
        }
        None => {}
    }
    let _ = std::fmt::Write::write_fmt(
        &mut t,
        format_args!(
            "  every curve: ac2 trace export {} --csv FILE\n  \
             one-third octaves: ac2 ir metrics {} --third",
            data.meta.id, data.meta.id
        ),
    );
    let _ = writeln!(out.w, "{t}");
}

#[cfg(test)]
mod tests;
