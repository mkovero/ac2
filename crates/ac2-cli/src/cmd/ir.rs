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
use tokio::sync::mpsc;

use super::gen_::{Input, input, say};
use super::{connect, find_meas, find_trace, state};
use crate::CliError;
use crate::args::{Cli, IrCaptureArgs, IrCmd, IrMetricsArgs, SweepCmd, SweepRunArgs};
use crate::output::Out;
use crate::watch::{Key, RawTerm, quit_signal};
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
    let keys = input()?;
    foreground(&c, lease, &m, a.name.clone(), out, keys).await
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
    let keys = input()?;
    foreground(&c, lease, &m, a.name.clone(), out, keys).await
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

async fn foreground(
    c: &Client,
    mut lease: StimulusLease,
    meas: &Measurement,
    name: Option<String>,
    out: &mut Out<'_>,
    (term, mut rx): (Option<RawTerm>, mpsc::UnboundedReceiver<Input>),
) -> Result<(), CliError> {
    let MeasKind::Sweep { config: req } = &meas.config.kind else {
        return Err(CliError::Usage(format!(
            "{} is not a sweep measurement",
            meas.config.name
        )));
    };
    let raw = term.is_some();
    let st = super::inputs::state_naming_meas(c, meas).await?;
    lease.arm_meas(meas.id).await?;
    say(
        out,
        raw,
        "armed",
        &format!(
            "ARMED  {} · {}\nEnter: play the sweep   Esc, q, Ctrl-C: cancel",
            meas.config.name,
            describe(req, &super::inputs::names(st.as_ref()))
        ),
        json!({ "meas": meas.id, "settings": req, "client_id": c.client_id() }),
    );
    let mut watch = c.watch();
    let quit = quit_signal();
    tokio::pin!(quit);
    let mut run: Option<(SweepId, u8, Vec<Dbfs>)> = None;
    let mut last: Option<SweepStatus> = None;
    let outcome: Result<End, CliError> = loop {
        tokio::select! {
            _ = &mut quit => break stop(c, run.as_ref().map(|r| r.2.len()), out, raw).await,
            lost = lease.wait_lost() => {
                let LeaseLost::Refused { msg, .. } = &lost;
                say(out, raw, "lost", &format!("LEASE LOST: {msg}"), json!({ "reason": msg }));
                break Err(CliError::Refused(format!("stimulus lease lost: {msg}")));
            }
            i = rx.recv() => match i {
                None | Some(Input::Eof) | Some(Input::Key(Key::Quit)) => {
                    break stop(c, run.as_ref().map(|r| r.2.len()), out, raw).await;
                }
                Some(Input::Key(Key::Enter)) if run.is_none() => {
                    let r = c
                        .call(Command::SweepRun(ac2_proto::SweepRunArgs {
                            lease_token: lease.token(),
                            meas: meas.id,
                            name: name.clone(),
                        }))
                        .await
                        .and_then(|r| expect_body!("sweep.run", r, ReplyBody::Sweep(s) => s));
                    match r {
                        Ok(s) => {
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
                                raw,
                                "playing",
                                &format!(
                                    "PLAYING {level}sweep 1/{} ({:.1} s{}) · Esc stops",
                                    s.repeats,
                                    s.total().0,
                                    if s.levels.len() > 1 { " in all" } else { "" }
                                ),
                                json!({
                                    "run": s.id, "level": 1, "levels": s.levels.len(),
                                    "repeat": 1, "repeats": s.repeats
                                }),
                            );
                            run = Some((s.id, s.repeats, s.levels));
                        }
                        Err(e) => break Err(e.into()),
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
    drop(term);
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
mod tests {
    use super::*;
    use crate::args::LfHarmonicsArg;
    use crate::output::Out;
    use ac2_scene::unit_text::{Channels, Freq, InputChannel, InputChannels, LevelDbfs, Time};

    fn args() -> IrCaptureArgs {
        IrCaptureArgs {
            reference: Some(InputChannel::Local(1)),
            mic: Some(InputChannels(vec![InputChannel::Local(0)])),
            meas: None,
            outputs: Channels(vec![0, 1]),
            level: vec![LevelDbfs(Dbfs(-50.0))],
            from: Freq(Hz(20.0)),
            to: Freq(Hz(20_000.0)),
            duration: Time(Seconds(3.0)),
            repeats: 1,
            gate: None,
            tail: None,
            lf_harmonics: LfHarmonicsArg::Standard,
            resolution: crate::args::ResolutionArg::Grid(Resolution::FortyEighth),
            name: None,
        }
    }

    #[test]
    fn the_request_carries_the_typed_values() {
        let r = request(&args(), (1, vec![0])).expect("request");
        assert_eq!(
            (r.reference_input, r.measurement_inputs.clone()),
            (1, vec![0])
        );
        assert_eq!(r.levels, vec![Dbfs(-50.0)]);
        assert_eq!(r.outputs, vec![0, 1]);
        assert_eq!(
            r.sweep,
            EssSpec::with_fades(Hz(20.0), Hz(20_000.0), Seconds(3.0))
        );
        assert_eq!(
            describe(&r, &StreamInputNames::new(&[], None)),
            "sweep 20.0 Hz – 20.0 kHz, 3.0 s × 1 at −50.0 dBFS on out 1,2 · in 1 re in 2 · resolution 1/48 oct"
        );
        let mut a = args();
        a.lf_harmonics = LfHarmonicsArg::Fine;
        let r = request(&a, (1, vec![0])).expect("request");
        assert_eq!(r.lf_harmonics, LfHarmonics::Fine);
        assert_eq!(
            describe(&r, &StreamInputNames::new(&[], None)),
            "sweep 20.0 Hz – 20.0 kHz, 3.0 s × 1 at −50.0 dBFS on out 1,2 · in 1 re in 2 · \
             resolution 1/48 oct · LF harmonics fine"
        );
        let mut a = args();
        a.from = Freq(Hz(30_000.0));
        assert!(request(&a, (1, vec![0])).is_err());
        assert!(request(&args(), (1, vec![1])).is_err());
        let r = request(&args(), (1, vec![0, 2])).expect("two mics");
        assert_eq!(r.measurement_inputs, vec![0, 2]);
        assert!(describe(&r, &StreamInputNames::new(&[], None)).contains("in 1,3 re in 2"));
        assert!(request(&args(), (1, vec![0, 1])).is_err());
        assert!(request(&args(), (1, vec![])).is_err());
        // A sweep has no bins of its own to offer.
        let mut a = args();
        a.resolution = crate::args::ResolutionArg::Bins;
        let e = request(&a, (1, vec![0])).expect_err("bins");
        assert!(
            matches!(&e, CliError::Usage(m) if m.contains("bins is a tf's")),
            "{e}"
        );
    }

    #[test]
    fn ir_capture_takes_lf_harmonics_by_name() {
        use clap::Parser;
        let parse = |extra: &[&str]| {
            let base = [
                "ac2", "ir", "capture", "--ref", "2", "--mic", "1", "--out", "1,2",
            ];
            let argv: Vec<&str> = base
                .iter()
                .chain(&["--level", "-50dbfs"])
                .chain(extra)
                .copied()
                .collect();
            let cli = Cli::try_parse_from(argv).expect("parse");
            let crate::args::Cmd::Ir {
                cmd: IrCmd::Capture(a),
            } = cli.cmd
            else {
                panic!("not ir capture");
            };
            a.lf_harmonics
        };
        assert_eq!(parse(&[]), LfHarmonicsArg::Standard);
        assert_eq!(parse(&["--lf-harmonics", "fine"]), LfHarmonicsArg::Fine);
    }

    type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

    async fn ac2(ep: &ac2_client::Endpoints, args: &[&str]) -> R<(u8, String)> {
        use clap::Parser;
        let argv: Vec<&str> = [
            "ac2",
            "--ctrl-endpoint",
            &ep.ctrl,
            "--data-endpoint",
            &ep.data,
        ]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
        let cli = Cli::try_parse_from(argv)?;
        let (mut so, mut se) = (Vec::new(), Vec::new());
        let code = {
            let mut out = Out::new(cli.json, &mut so);
            crate::run_reporting(&cli, &mut out, &mut se).await
        };
        Ok((code, String::from_utf8(so)? + &String::from_utf8_lossy(&se)))
    }

    /// From an empty daemon on the simulated rig: open the stream with the CLI, capture a
    /// sweep (Enter plays it), read the summary, export every curve.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn slow_ir_capture_on_the_simulated_rig() -> R {
        use ac2_client::{ClientConfig, Endpoints};
        use ac2d::{BackendChoice, DaemonConfig, Listen};
        let backend = ac2d::backend(BackendChoice::Fake)?;
        let listen = Listen::apart();
        let mut config = DaemonConfig::new(backend, listen, -10.0);
        // The host's clock never decides a test: a synchronised clock, an RTC agreeing.
        config.system_clock =
            ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
                maxerror_us: 1000,
            });
        config.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
        let h = ac2d::Daemon::start(config)?;
        let ep = Endpoints {
            ctrl: h.ctrl_endpoint().to_owned(),
            data: h.data_endpoint().to_owned(),
        };
        let (code, text) = ac2(
            &ep,
            &[
                "stream",
                "open",
                "--backend",
                "fake",
                "--in",
                "1-3",
                "--loopback-out",
                "1",
                "--loopback-in",
                "1",
            ],
        )
        .await?;
        assert_eq!(code, 0, "{text}");

        let mut cfg = ClientConfig::new(ep.clone(), "ir-capture-test");
        cfg.mirror = true;
        let c = Client::connect(cfg).await?;
        c.wait_synced(std::time::Duration::from_secs(5)).await?;
        // The rig: out 1 → in 1 loopback, out 1 → in 2 through the distorting "speaker".
        let mut a = args();
        a.reference = Some(InputChannel::Local(0));
        a.mic = Some(InputChannels(vec![InputChannel::Local(1)]));
        a.outputs = Channels(vec![0]);
        a.level = vec![LevelDbfs(Dbfs(-20.0))];
        a.from = Freq(Hz(100.0));
        a.to = Freq(Hz(5000.0));
        a.duration = Time(Seconds(1.0));
        a.name = Some("rig sweep".into());
        let req = request(&a, (0, vec![1]))?;
        let st = c.snapshot().await?.state;
        let meas = sweep_meas_for(&c, &st, &req).await?;
        assert_eq!(meas.config.name, "Sweep 1");
        let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut buf = Vec::new();
        let mut out = Out::new(true, &mut buf);
        tx.send(Input::Key(Key::Enter))?;
        foreground(&c, lease, &meas, a.name.clone(), &mut out, (None, rx)).await?;
        let lines: Vec<serde_json::Value> = String::from_utf8(buf)?
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        let events: Vec<&str> = lines.iter().filter_map(|v| v["event"].as_str()).collect();
        assert_eq!(events.first(), Some(&"armed"));
        assert!(events.contains(&"playing") && events.contains(&"analysing"));
        let done = lines.last().ok_or("no output")?;
        assert_eq!(done["event"], "done", "{lines:?}");
        assert_eq!(done["name"], "rig sweep");
        // The fake rig's driver: H2 −40 dB, H3 −50 dB at −20 dBFS.
        let max = |k: u64| {
            done["max"]
                .as_array()
                .and_then(|m| m.iter().find(|x| x["order"] == k))
                .and_then(|x| x["db"].as_f64())
                .unwrap_or(f64::NAN)
        };
        assert!((max(2) + 40.0).abs() < 1.0, "H2 {}", max(2));
        // H3 sits near the rig's noise (about −76 dBFS against −80 dBFS of noise), so its
        // per-frequency estimate scatters and the maximum over the sweep is biased up (−49.0
        // on Linux, −48.9 on macOS); the level itself is checked as the median below.
        assert!((max(3) + 50.0).abs() < 2.0, "H3 {}", max(3));
        let thd_1k = &done["thd"][1];
        assert_eq!(thd_1k["hz"], 1000.0);
        assert!((thd_1k["db"].as_f64().unwrap_or(f64::NAN) + 39.6).abs() < 1.0);
        // The human summary of the same trace.
        let id: u32 = done["trace"].as_u64().ok_or("trace id")?.try_into()?;
        let data = c.call(Command::TraceGet { trace: TraceId(id) }).await?;
        let ReplyBody::TraceData(data) = data else {
            return Err("trace data".into());
        };
        let freqs = c.grid(data.meta.grid_id).await?.centres();
        // The rig's H3 is c3·A²/4 re the fundamental (A = 0.1 at −20 dBFS, the fundamental
        // itself gaining 3/4·c3·A²): −50.08 dB at every frequency. Its median over the band
        // where H3 lies inside the sweep (3·f ≤ 5 kHz) reads it without the noise's bias.
        let sweep = data.sweep.as_ref().ok_or("sweep data")?;
        let h3 = &sweep
            .harmonics
            .iter()
            .find(|h| h.order == 3)
            .ok_or("H3 curve")?
            .curve
            .level_db;
        let mut band: Vec<f64> = freqs
            .iter()
            .zip(h3)
            .filter(|(f, l)| (200.0..=1500.0).contains(*f) && l.is_finite())
            .map(|(_, l)| f64::from(*l))
            .collect();
        band.sort_by(f64::total_cmp);
        assert!(band.len() > 20, "{} H3 columns", band.len());
        let median = band[band.len() / 2];
        assert!((median + 50.08).abs() < 0.5, "H3 median {median}");
        let mut human = Vec::new();
        print_summary(&mut Out::new(false, &mut human), &data, &freqs);
        let human = String::from_utf8(human)?;
        eprintln!("{human}");
        assert!(human.starts_with("DONE   trace "), "{human}");
        assert!(human.contains("THD at  1.00 kHz"), "{human}");
        assert!(human.contains("THD at  10.0 kHz             —"), "{human}");
        assert!(human.contains("max H2 "), "{human}");
        // The loopback's own orders, each a line of its own (a clean digital loopback: within
        // the noise or far below the driver's).
        assert_eq!(
            done["reference_max"].as_array().map(Vec::len),
            Some(4),
            "{done}"
        );
        assert!(human.contains("max reference H2"), "{human}");
        // A line input's run (a device under test, not a room) names the room table's
        // command in place of printing it.
        let mut line = data.clone();
        if let ac2_proto::model::TraceSource::Sweep { input_kind, .. } = &mut line.meta.source {
            *input_kind = ac2_proto::model::SweepInputKind::Line;
        }
        let mut lh = Vec::new();
        print_summary(&mut Out::new(false, &mut lh), &line, &freqs);
        let lh = String::from_utf8(lh)?;
        assert!(
            lh.contains(&format!("  room parameters: ac2 ir metrics {id}\n")),
            "{lh}"
        );
        assert!(!lh.contains("T30 (s)") && human.contains("T30 (s)"), "{lh}");
        // Released and disarmed.
        let st = c.snapshot().await?.state;
        assert!(st.generator.leases.is_empty() && st.generator.generators.is_empty());

        let file = tempfile::NamedTempFile::new()?;
        let path = file.path().to_string_lossy().into_owned();
        let trace = done["trace"].to_string();
        let (code, text) = ac2(&ep, &["trace", "export", &trace, "--csv", &path]).await?;
        assert_eq!(code, 0, "{text}");
        let csv = std::fs::read_to_string(&path)?;
        assert!(csv.contains("# kind: sweep"));
        assert!(csv.contains(",h2_db,h2_floor_db,h3_db,h3_floor_db,h4_db,h4_floor_db,h5_db,h5_floor_db,thd_db,thd_floor_db,ref_h2_db,ref_h2_floor_db,"));
        assert!(csv.contains("\n# room_metrics: {"));

        // The rig's hall (in 3, T60 0.8 s): a sweep with 2 s of silence after it, then its
        // room parameters by name, as a table and as JSON.
        let mut a = args();
        a.reference = Some(InputChannel::Local(0));
        a.mic = Some(InputChannels(vec![InputChannel::Local(2)]));
        a.outputs = Channels(vec![0]);
        a.level = vec![LevelDbfs(Dbfs(-20.0))];
        a.from = Freq(Hz(100.0));
        a.to = Freq(Hz(10_000.0));
        a.duration = Time(Seconds(1.0));
        a.tail = Some(Time(Seconds(2.0)));
        a.name = Some("hall".into());
        let req = request(&a, (0, vec![2]))?;
        assert_eq!(req.tail, Some(Seconds(2.0)));
        let st = c.snapshot().await?.state;
        let hall = sweep_meas_for(&c, &st, &req).await?;
        assert_eq!(hall.config.name, "Sweep 2");
        let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut buf = Vec::new();
        let mut out = Out::new(true, &mut buf);
        tx.send(Input::Key(Key::Enter))?;
        foreground(&c, lease, &hall, a.name.clone(), &mut out, (None, rx)).await?;
        let (code, text) = ac2(&ep, &["ir", "metrics", "hall"]).await?;
        assert_eq!(code, 0, "{text}");
        eprintln!("{text}");
        assert!(
            text.starts_with("Room (ISO 3382-1) · octave bands · decay to "),
            "{text}"
        );
        assert!(text.contains("\nT30 (s)"), "{text}");
        let (code, text) = ac2(&ep, &["--json", "ir", "metrics", "hall"]).await?;
        assert_eq!(code, 0, "{text}");
        let j: serde_json::Value = serde_json::from_str(&text)?;
        let t30_1k = j["room"]["octave"]
            .as_array()
            .and_then(|b| b.iter().find(|b| b["centre"] == 1000.0))
            .map(|b| b["t30"].clone())
            .ok_or("no 1 kHz band")?;
        assert_eq!(t30_1k["type"], "value", "{t30_1k}");
        let t30 = t30_1k["value"].as_f64().unwrap_or(f64::NAN);
        assert!((t30 / 0.8 - 1.0).abs() < 0.1, "T30 at 1 kHz {t30}");
        let (code, text) = ac2(&ep, &["ir", "metrics", "rig sweep", "--third"]).await?;
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("⅓-octave bands"), "{text}");
        drop(c);
        h.shutdown();
        Ok(())
    }
}
