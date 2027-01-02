//! `ac2 dynamics run`: plays a dynamics measurement in the foreground under the stimulus
//! lease, follows its progress, and prints the stored trace's step table.

use std::fmt::Write as _;

use ac2_client::{Client, LeaseLost, OnDrop, StimulusLease, expect_body};
use ac2_core::dynamics::{Onset, Programme, ProgrammeConfig};
use ac2_proto::model::layout::DynamicsMetric;
use ac2_proto::model::{
    DynamicsBaseline, DynamicsConfig, DynamicsOnset, DynamicsPhase, DynamicsRow, DynamicsStatus,
    DynamicsTable, MeasKind, Measurement, State,
};
use ac2_proto::units::{DynamicsId, TraceId};
use ac2_proto::{Command, ReplyBody};
use ac2_scene::dynamics::{CANT_TELL, NO_SIGNAL, length_text, time_text};
use ac2_scene::format::{fixed, signed};
use serde_json::json;

use super::gen_::{Input, say, say_clocks_lost};
use super::run_fire::Fire;
use super::{connect, find_meas, find_trace, state};
use crate::CliError;
use crate::args::{Cli, DynamicsCmd, DynamicsRunArgs};
use crate::output::Out;
use crate::watch::{Key, quit_signal};

/// `dynamics …`.
pub(crate) async fn run(cli: &Cli, cmd: &DynamicsCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    match cmd {
        DynamicsCmd::Run(a) => dynamics_run(cli, a, out).await,
    }
}

/// What the run will play at the stream's rate: its highest level and its longest run
/// time, for the confirmation at arm.
struct Plan {
    carrier: f64,
    top: f64,
    longest: f64,
    steps: usize,
}

fn plan(st: &State, c: &DynamicsConfig, replay: Option<Vec<f64>>) -> Result<Plan, CliError> {
    let Some(open) = &st.stream.open else {
        return Err(CliError::Usage(
            "no audio I/O open; open it with `ac2 stream open`".into(),
        ));
    };
    let p = Programme::new(
        &ProgrammeConfig {
            carrier_hz: c.carrier.0,
            onset: match c.onset {
                DynamicsOnset::Zero => Onset::Zero,
                DynamicsOnset::Peak => Onset::Peak,
            },
            pilot_dbfs: c.pilot.0,
            bursts_dbfs: c.bursts.iter().map(|b| b.0).collect(),
            durations_s: c.durations.iter().map(|d| d.0).collect(),
            rest_max_s: c.rest_max.0,
            replay_rests_s: replay,
        },
        f64::from(open.sample_rate_hz),
    )
    .map_err(|e| CliError::Usage(e.to_string()))?;
    let top = p.highest_dbfs();
    let ceiling = st.generator.max_level;
    if top > ceiling.0 {
        return Err(CliError::Refused(format!(
            "level {} is above the max level {}",
            ac2_scene::format::dbfs(top),
            ac2_scene::format::dbfs(ceiling.0)
        )));
    }
    Ok(Plan {
        carrier: p.carrier_hz(),
        top,
        longest: p.longest_seconds(),
        steps: p.steps(),
    })
}

async fn dynamics_run(cli: &Cli, a: &DynamicsRunArgs, out: &mut Out<'_>) -> Result<(), CliError> {
    let c = connect(cli, true).await?;
    let st = state(&c).await?;
    let m = find_meas(&st, &a.meas)?.clone();
    let MeasKind::Dynamics { config } = &m.config.kind else {
        return Err(CliError::Usage(format!(
            "{} is not a dynamics measurement (`ac2 meas new dynamics …` makes one)",
            m.config.name
        )));
    };
    let (rests_from, replay) = match &a.rests_from {
        None => (None, None),
        Some(r) => {
            let t = find_trace(&st, r)?.id;
            let d = dynamics_table(&c, t).await?;
            (
                Some(t),
                Some(d.info.steps.iter().map(|s| s.rest.0).collect()),
            )
        }
    };
    let plan = plan(&st, config, replay)?;
    let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
    let fire = Fire::new(a.now)?;
    foreground(
        &c,
        lease,
        &m,
        config,
        &plan,
        a.name.clone(),
        rests_from,
        if a.wide {
            Columns::Wide
        } else {
            Columns::Narrow
        },
        out,
        fire,
    )
    .await
}

/// The step table: what the CLI prints and replays, without the envelopes `trace.get`
/// carries (tens of MB for a long high-carrier run).
pub(super) async fn dynamics_table(
    c: &Client,
    trace: TraceId,
) -> Result<Box<DynamicsTable>, CliError> {
    let r = c.call(Command::DynamicsTable { trace }).await?;
    Ok(expect_body!("dynamics.table", r, ReplyBody::DynamicsTable(d) => d)?)
}

#[expect(
    clippy::too_many_arguments,
    reason = "one call site, every argument distinct"
)]
async fn foreground(
    c: &Client,
    mut lease: StimulusLease,
    meas: &Measurement,
    config: &DynamicsConfig,
    plan: &Plan,
    name: Option<String>,
    rests_from: Option<TraceId>,
    columns: Columns,
    out: &mut Out<'_>,
    mut fire: Fire,
) -> Result<(), CliError> {
    let raw = fire.raw();
    // The measurement's own run generator: the daemon admits it at the loudest burst.
    lease.arm_meas(meas.id).await?;
    say(
        out,
        raw,
        "armed",
        &format!(
            "ARMED  {} · {} steps at {:.2} Hz, up to {} · at most {}{}",
            meas.config.name,
            plan.steps,
            plan.carrier,
            ac2_scene::format::dbfs(plan.top),
            minutes(plan.longest),
            fire.armed_keys("the programme"),
        ),
        json!({
            "meas": meas.id,
            "settings": config,
            "carrier_hz": plan.carrier,
            "highest_dbfs": plan.top,
            "longest_s": plan.longest,
            "client_id": c.client_id(),
        }),
    );
    let mut watch = c.watch();
    let quit = quit_signal();
    tokio::pin!(quit);
    let mut run: Option<DynamicsId> = None;
    let mut last: Option<DynamicsStatus> = None;
    let mut start_now = fire.now();
    let outcome: Result<Option<TraceId>, CliError> = loop {
        if std::mem::take(&mut start_now) {
            match play(c, &lease, meas, name.clone(), rests_from, out, &fire).await {
                Ok(id) => run = Some(id),
                Err(e) => break Err(e),
            }
        }
        tokio::select! {
            _ = &mut quit => break stop(c, run.is_some(), out, raw).await,
            lost = lease.wait_lost() => {
                let LeaseLost::Refused { msg, .. } = &lost;
                say(out, raw, "lost", &format!("LEASE LOST: {msg}"), json!({ "reason": msg }));
                break Err(CliError::Refused(format!("stimulus lease lost: {msg}")));
            }
            i = fire.next() => match i {
                None | Some(Input::Eof) | Some(Input::Key(Key::Quit)) => {
                    break stop(c, run.is_some(), out, raw).await;
                }
                Some(Input::Key(Key::Enter)) if run.is_none() => {
                    match play(c, &lease, meas, name.clone(), rests_from, out, &fire).await {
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
                let Some(r) = view.state.as_ref().and_then(|s| s.dynamics.clone()) else {
                    continue;
                };
                if Some(r.id) != run || last.as_ref() == Some(&r.status) {
                    continue;
                }
                last = Some(r.status.clone());
                match r.status {
                    DynamicsStatus::Playing { step, steps, phase } => {
                        let what = match phase {
                            DynamicsPhase::Waiting => "waiting for the reference".to_owned(),
                            DynamicsPhase::Check => "linearity check".to_owned(),
                            DynamicsPhase::Burst => format!("step {step}/{steps} burst"),
                            DynamicsPhase::Rest => format!("step {step}/{steps} rest"),
                        };
                        say(
                            out,
                            raw,
                            "progress",
                            &format!("PLAYING {what}"),
                            json!({ "run": r.id, "step": step, "steps": steps, "phase": phase }),
                        );
                    }
                    DynamicsStatus::Done { trace } => {
                        say_clocks_lost(out, raw, &r.name, &r.clocks_lost, view.state.as_deref());
                        break Ok(Some(trace));
                    }
                    DynamicsStatus::Failed { reason, msg } => {
                        say(
                            out,
                            raw,
                            "failed",
                            &format!("FAILED: {msg}"),
                            json!({ "run": r.id, "reason": reason, "msg": msg }),
                        );
                        break Err(CliError::Refused(format!("dynamics run failed: {msg}")));
                    }
                }
            }
        }
    };
    let end = lease.end().await;
    drop(fire);
    let Some(trace) = outcome? else {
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
    let d = dynamics_table(c, trace).await?;
    if out.json {
        let _ = out.json_line(&json!({
            "event": "stored",
            "trace": trace,
            "dynamics": d,
            "verdict": verdicts(&d),
        }));
    } else {
        let st = super::inputs::state_naming(c, d.inputs.iter().map(|i| i.input)).await?;
        let names = super::inputs::names(st.as_ref());
        let _ = write!(out.w, "{}", step_table(trace, &d, &names, columns));
    }
    Ok(())
}

/// `dynamics.run` of `meas` under `lease`, with its playing line.
async fn play(
    c: &Client,
    lease: &StimulusLease,
    meas: &Measurement,
    name: Option<String>,
    rests_from: Option<TraceId>,
    out: &mut Out<'_>,
    fire: &Fire,
) -> Result<DynamicsId, CliError> {
    let r = c
        .call(Command::DynamicsRun(ac2_proto::DynamicsRunArgs {
            lease_token: lease.token(),
            meas: meas.id,
            name,
            rests_from,
        }))
        .await?;
    let s = expect_body!("dynamics.run", r, ReplyBody::Dynamics(s) => s)?;
    say(
        out,
        fire.raw(),
        "playing",
        &format!(
            "PLAYING (at most {}) · {}",
            minutes(s.longest.0),
            fire.stops()
        ),
        json!({ "run": s.id, "longest_s": s.longest.0 }),
    );
    Ok(s.id)
}

/// Stops a playing run (the daemon discards it); before Enter there is nothing to stop.
async fn stop(
    c: &Client,
    playing: bool,
    out: &mut Out<'_>,
    raw: bool,
) -> Result<Option<TraceId>, CliError> {
    if !playing {
        return Ok(None);
    }
    let _ = c
        .call(Command::GenStop {
            which: ac2_proto::model::GenWhich::All,
        })
        .await;
    say(
        out,
        raw,
        "stopped",
        "STOPPED: the run was discarded",
        json!({}),
    );
    Err(CliError::Refused(
        "dynamics run stopped; nothing stored".into(),
    ))
}

fn minutes(s: f64) -> String {
    if s < 60.0 {
        format!("{s:.0} s")
    } else {
        format!("{} min {:02.0} s", (s / 60.0).floor(), s % 60.0)
    }
}

/// Columns of the printed step table, as their header reads.
pub(crate) const STEP_COLUMNS: [&str; 18] = [
    "in",
    "step",
    "dBFS",
    "burst",
    "rest",
    "GR end",
    "GR set",
    "attack τ",
    "attack 2dB",
    "settle 0.5",
    "overshoot",
    "release τ",
    "recov 2dB",
    "recov 0.5",
    "THD atk",
    "THD set",
    "thump end",
    "gain drift",
];

/// One metric's cell, as the pane's Table prints it.
fn cell(r: &DynamicsRow, m: DynamicsMetric) -> String {
    ac2_scene::dynamics::value_text(ac2_scene::dynamics::value(r, m), m)
}

/// Which columns of [`STEP_COLUMNS`] the step table prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Columns {
    /// The nine of [`NARROW`]: the verdict's evidence, in a terminal's width.
    Narrow,
    /// Every column but `in` (each input is its own block).
    Wide,
}

/// The default table's columns, as indices into [`STEP_COLUMNS`]: `dBFS`, `burst`, `rest`,
/// `GR end`, `GR set`, `attack τ`, `release τ`, `recov 0.5`, `THD set`.
const NARROW: [usize; 9] = [2, 3, 4, 5, 6, 7, 11, 13, 15];

/// Each measured input's verdict, as `--json` gives it beside the table.
pub(crate) fn verdicts(d: &DynamicsTable) -> serde_json::Value {
    d.inputs
        .iter()
        .enumerate()
        .map(|(n, i)| {
            json!({
                "input": i.input,
                "name": i.name,
                "text": ac2_scene::dynamics::verdict(d, n),
            })
        })
        .collect()
}

/// The step table of a stored run: a block per measured input (its head line, its verdict,
/// a row per step), the rest marked `*` where it reached the longest rest without
/// recovering.
pub(crate) fn step_table(
    trace: TraceId,
    d: &DynamicsTable,
    names: &ac2_scene::remote_inputs::StreamInputNames<'_>,
    columns: Columns,
) -> String {
    let i = &d.info;
    let shown: Vec<usize> = match columns {
        Columns::Narrow => NARROW.to_vec(),
        Columns::Wide => (1..STEP_COLUMNS.len()).collect(),
    };
    // A rest at its longest is marked in the block of an input the burst took gain from.
    let unrecovered = |n: usize, k: usize| {
        let step = d.judged.get(n).and_then(|j| j.steps.get(k));
        step.is_some_and(|s| s.baseline == DynamicsBaseline::NotRecovered)
    };
    let header: Vec<String> = shown.iter().map(|c| STEP_COLUMNS[*c].to_owned()).collect();
    let blocks: Vec<Vec<Vec<String>>> = d
        .inputs
        .iter()
        .enumerate()
        .map(|(n, input)| {
            input
                .rows
                .iter()
                .zip(&i.steps)
                .enumerate()
                .map(|(k, (r, s))| {
                    let cell = |m| cell(r, m);
                    let all = [
                        names.name(input.input),
                        format!("{}", k + 1),
                        fixed(s.level.0, 1),
                        length_text(s.burst.0),
                        format!(
                            "{:.1} s{}",
                            s.rest.0,
                            if unrecovered(n, k) { "*" } else { "" }
                        ),
                        cell(DynamicsMetric::GrEnd),
                        r.gr_settled
                            .map_or_else(|| CANT_TELL.into(), |g| format!("{} dB", fixed(g.0, 1))),
                        cell(DynamicsMetric::AttackTau),
                        cell(DynamicsMetric::Attack2Db),
                        cell(DynamicsMetric::Settle05Db),
                        r.overshoot.map_or_else(
                            || CANT_TELL.into(),
                            |o| format!("{} dB @ {}", fixed(o.level.0, 1), time_text(o.at.0)),
                        ),
                        cell(DynamicsMetric::ReleaseTau),
                        cell(DynamicsMetric::Recovery2Db),
                        cell(DynamicsMetric::Recovery05Db),
                        cell(DynamicsMetric::ThdAttack),
                        cell(DynamicsMetric::ThdSettled),
                        cell(DynamicsMetric::ThumpEnd),
                        cell(DynamicsMetric::Drift),
                    ];
                    shown.iter().map(|c| all[*c].clone()).collect()
                })
                .collect()
        })
        .collect();
    // One width per column over every block, so the blocks' columns line up.
    let widths: Vec<usize> = (0..shown.len())
        .map(|c| {
            std::iter::once(&header)
                .chain(blocks.iter().flatten())
                .map(|r| r[c].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |r: &[String]| {
        let cells: Vec<String> = r
            .iter()
            .zip(&widths)
            .map(|(v, w)| format!("{v:>w$}", w = *w))
            .collect();
        format!("  {}", cells.join("  ").trim_end())
    };
    let mut s = String::new();
    let _ = writeln!(
        s,
        "trace {trace}: {} steps at {:.2} Hz ({}-sample period), pilot {}{}",
        i.steps.len(),
        i.carrier.0,
        i.period,
        ac2_scene::format::dbfs(i.pilot.0),
        if i.replayed { ", rests replayed" } else { "" }
    );
    for (n, (input, rows)) in d.inputs.iter().zip(&blocks).enumerate() {
        // Another rig's input is named with its rig (`ketunkolo in 1`); this rig's by its
        // number alone, which needs the word.
        let name = names.name(input.input);
        let _ = writeln!(
            s,
            "{}{name} · {}",
            if ac2_proto::model::remote_slot(input.input).is_some() {
                ""
            } else {
                "in "
            },
            match input.delay.zip(input.g0) {
                Some((delay, g0)) => format!(
                    "envelope delay at the carrier {} · gain at pilot {} dB",
                    ac2_scene::format::delay(delay.0),
                    signed(g0.0, 2)
                ),
                None => format!("{NO_SIGNAL} at the pilot"),
            }
        );
        let _ = writeln!(s, "  {}", ac2_scene::dynamics::verdict(d, n));
        let _ = writeln!(s, "{}", line(&header));
        for r in rows {
            let _ = writeln!(s, "{}", line(r));
        }
    }
    if (0..d.inputs.len()).any(|n| (0..i.steps.len()).any(|k| unrecovered(n, k))) {
        let _ = writeln!(s, "* rest reached its longest without recovering");
    }
    if columns == Columns::Narrow {
        let _ = writeln!(
            s,
            "every column: --wide, or ac2 trace export {trace} --csv FILE"
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use ac2_audio::fake::{FakeDrive, FakePath};
    use ac2_audio::{FakeBackend, FakeConfig};
    use ac2_client::{ClientConfig, Endpoints};
    use ac2_proto::model::{DeviceSelector, DynamicsLevel, DynamicsTime, MeasConfig, StreamConfig};
    use clap::Parser;

    use super::*;
    use crate::args::{Cmd, MeasCmd};
    use tokio::sync::mpsc;

    type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// Steps the device a batch at a time whenever the daemon has read the last, so the
    /// programme's seconds of device time take a fraction of that in wall time and no
    /// audio is lost.
    fn drive(backend: &FakeBackend, stop: &AtomicBool) {
        let mut current = None;
        while !stop.load(Ordering::Relaxed) {
            if let Some(d) = backend.take_driver() {
                current = Some(d);
            }
            match current.as_mut() {
                Some(d) if d.capture_queued() == 0 => d.run_blocks(16),
                _ => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    /// `ac2 meas new dynamics …` parsed as the CLI parses it.
    fn meas_new(args: &[&str]) -> R<MeasConfig> {
        let cli = Cli::try_parse_from(
            ["ac2", "meas", "new", "dynamics", "--name", "VCA"]
                .iter()
                .chain(args),
        )?;
        let Cmd::Meas {
            cmd: MeasCmd::New(n),
        } = &cli.cmd
        else {
            return Err("not meas new".into());
        };
        Ok(super::super::meas_config::meas_config(n, None)?)
    }

    /// The CLI's own parse of `meas new dynamics` makes the measurement, and `dynamics run`
    /// plays it on the real daemon (a linear simulated path: out 1 to in 1 and in 2) and
    /// prints its step table.
    #[tokio::test(flavor = "multi_thread")]
    async fn slow_meas_new_then_run_prints_the_step_table() -> R {
        let backend = FakeBackend::new(FakeConfig {
            drive: FakeDrive::Manual,
            paths: vec![
                FakePath::loopback(0, 0, 32),
                FakePath::acoustic(0, 1, 32 + 240, vec![0.5], 1e-6),
            ],
            ..FakeConfig::default()
        })?;
        let stop = Arc::new(AtomicBool::new(false));
        let driver = std::thread::spawn({
            let (b, stop) = (backend.clone(), stop.clone());
            move || drive(&b, &stop)
        });
        let listen = ac2d::Listen::apart();
        let mut config = ac2d::DaemonConfig::new(Arc::new(backend), listen);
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
        let c = Client::connect(ClientConfig::new(ep, "dynamics-test")).await?;
        c.wait_synced(Duration::from_secs(5)).await?;
        c.call(Command::StreamOpen {
            config: StreamConfig {
                backend: None,
                input_device: DeviceSelector::Default,
                output_device: DeviceSelector::Default,
                input_channels: vec![0, 1],
                spare_inputs: 0,
                output_channels: 2,
                sample_rate_hz: None,
                buffer_frames: None,
                loopback: None,
                remote_inputs: Vec::new(),
                link_offset: None,
                stimulus_outputs: Vec::new(),
            },
        })
        .await?;

        // Flags as typed: 1-based channels, units on every value.
        assert!(meas_new(&["--ref", "1", "--meas", "2", "--out", "1"]).is_err());
        let config = meas_new(&[
            "--ref",
            "1",
            "--meas",
            "2",
            "--out",
            "1",
            "--carrier",
            "1khz",
            "--pilot",
            "-33dbfs",
            "--bursts",
            "-20dbfs",
            "--durations",
            "10ms,100ms",
            "--rest-max",
            "2s",
        ])?;
        let MeasKind::Dynamics { config: d } = &config.kind else {
            return Err("not a dynamics measurement".into());
        };
        assert_eq!(
            (d.reference_input, &d.measurement_inputs, &d.outputs),
            (0, &vec![1], &vec![0])
        );
        let defaults = meas_new(&[
            "--ref",
            "1",
            "--meas",
            "2",
            "--out",
            "1",
            "--carrier",
            "1khz",
            "--pilot",
            "-33dbfs",
            "--bursts",
            "-8dbfs,-5dbfs,0dbfs",
        ])?;
        let MeasKind::Dynamics { config: x } = &defaults.kind else {
            return Err("not a dynamics measurement".into());
        };
        // 1 ms is one period of 1 kHz, too short to read: the defaults start at 3 ms.
        assert_eq!(x.durations.len(), 8);
        assert_eq!(x.durations[0].0, 0.003);
        assert_eq!(x.rest_max.0, 30.0);
        assert_eq!(x.bursts.len(), 3);
        let m = expect_body!(
            "meas.create",
            c.call(Command::MeasCreate { config }).await?,
            ReplyBody::Measurement(m) => m
        )?;
        let MeasKind::Dynamics { config: cfg } = &m.config.kind else {
            return Err("not a dynamics measurement".into());
        };
        let st = c.snapshot().await?.state;
        let plan = plan(&st, cfg, None)?;
        assert!((plan.carrier - 1000.0).abs() < 1e-9 && plan.top == -20.0);

        let lease = c.acquire_lease(OnDrop::StopAndRelease).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut buf = Vec::new();
        let mut out = Out::new(false, &mut buf);
        let drive_keys = async {
            let end = Instant::now() + Duration::from_secs(10);
            while !c
                .watch()
                .borrow()
                .state
                .as_ref()
                .is_some_and(|s| s.generator.armed_or_firing())
            {
                if Instant::now() > end {
                    return Err::<(), Box<dyn std::error::Error>>("never armed".into());
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tx.send(Input::Key(Key::Enter))?;
            Ok(())
        };
        let run = foreground(
            &c,
            lease,
            &m,
            cfg,
            &plan,
            None,
            None,
            Columns::Narrow,
            &mut out,
            Fire::Keys(None, rx),
        );
        let (keys, ran) = tokio::time::timeout(Duration::from_secs(120), async {
            tokio::join!(drive_keys, run)
        })
        .await?;
        keys?;
        ran?;
        let text = String::from_utf8(buf)?;
        assert!(
            text.contains("ARMED  VCA · 2 steps at 1000.00 Hz, up to −20.0 dBFS"),
            "{text}"
        );
        let header: Vec<&str> = NARROW.iter().map(|c| STEP_COLUMNS[*c]).collect();
        let words = |l: &str| l.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let header_words = words(&header.join("  "));
        assert!(
            text.lines().any(|l| words(l) == header_words),
            "no narrow step table header in\n{text}"
        );
        assert!(
            text.contains("  no gain reduction at any level\n"),
            "{text}"
        );
        let rows: Vec<&str> = text
            .lines()
            .filter(|l| l.trim_start().starts_with("−20.0  "))
            .collect();
        assert_eq!(rows.len(), 2, "{text}");
        assert!(rows.iter().all(|r| r.contains("no GR")), "{text}");
        assert!(
            text.contains("every column: --wide, or ac2 trace export"),
            "{text}"
        );

        // `--wide`: every column of the stored run but `in`.
        let trace = c
            .snapshot()
            .await?
            .state
            .traces
            .iter()
            .map(|t| t.id)
            .max()
            .ok_or("no trace stored")?;
        let d = dynamics_table(&c, trace).await?;
        let names = ac2_scene::remote_inputs::StreamInputNames::new(&[], None);
        let wide = step_table(trace, &d, &names, Columns::Wide);
        // `trace show` prints the pane's table of the run, a block per input.
        let st = c.snapshot().await?.state;
        let meta = st
            .traces
            .iter()
            .find(|t| t.id == trace)
            .ok_or("no such trace")?;
        let shown = super::super::traces::run_table(&c, &st, meta)
            .await?
            .ok_or("no table for a dynamics trace")?;
        assert_eq!(shown.blocks.len(), 1, "{shown:?}");
        assert_eq!(shown.blocks[0].title, "in 2");
        assert_eq!(shown.blocks[0].rows.len(), 2);
        assert!(shown.text().contains("GR end"), "{}", shown.text());
        let all = words(&STEP_COLUMNS[1..].join("  "));
        assert!(wide.lines().any(|l| words(l) == all), "{wide}");
        assert!(!wide.contains("every column"), "{wide}");
        stop.store(true, Ordering::Relaxed);
        drop(h);
        let _ = driver.join();
        Ok(())
    }

    /// Each input's head line says its delay is the envelope's at the carrier, to the
    /// finder's and sweep's precision (a third decimal where there is one).
    #[test]
    fn the_head_line_says_envelope_delay_at_the_carrier() {
        let mut t = ac2_proto::samples::dynamics_table();
        t.inputs[0].delay = Some(ac2_proto::units::Seconds(0.007_515));
        let names = ac2_scene::remote_inputs::StreamInputNames::new(&[], None);
        let text = step_table(TraceId(3), &t, &names, Columns::Narrow);
        assert!(
            text.contains("in 5 · envelope delay at the carrier 7.515 ms · gain at pilot"),
            "{text}"
        );
    }

    /// Every value reads as the pane's Table reads it: the same words, the same minus. A
    /// reduction and a gain drift have opposite signs, so the column says which it is.
    #[test]
    fn the_table_reads_as_the_panes_does() {
        use ac2_proto::model::layout::DynamicsMetric as M;
        use ac2_scene::dynamics::{metric_heading, value, value_text};
        let mut t = ac2_proto::samples::dynamics_table();
        t.inputs[0].g0 = Some(ac2_proto::units::Db(-0.25));
        let r = &mut t.inputs[0].rows[0];
        r.gr_end = Some(ac2_proto::units::Db(-0.04));
        r.gr_settled = Some(ac2_proto::units::Db(-1.5));
        r.attack_tau = DynamicsTime::WithinPeriod;
        r.release_tau = DynamicsTime::NoGainReduction;
        r.drift = Some(ac2_proto::units::Db(-0.15));
        let r = r.clone();
        let names = ac2_scene::remote_inputs::StreamInputNames::new(&[], None);
        let text = step_table(TraceId(3), &t, &names, Columns::Wide);
        for m in [
            M::GrEnd,
            M::AttackTau,
            M::ReleaseTau,
            M::ThdAttack,
            M::ThdSettled,
            M::ThumpEnd,
            M::Drift,
        ] {
            let cell = value_text(value(&r, m), m);
            assert!(text.contains(&cell), "{m:?} {cell} in\n{text}");
        }
        assert!(text.contains(metric_heading(M::Drift)), "{text}");
        assert!(text.contains("−1.5 dB"), "{text}");
        assert!(text.contains("gain at pilot −0.25 dB"), "{text}");
        let hyphen = text
            .lines()
            .find(|l| l.contains(" -") || l.starts_with('-'));
        assert_eq!(hyphen, None, "a minus is a minus");
    }

    /// A run of two inputs, the second another rig's, every step `r`.
    fn two_inputs(r: &ac2_proto::model::DynamicsRow, steps: usize) -> DynamicsTable {
        let mut t = ac2_proto::samples::dynamics_table();
        let step = t.info.steps[0];
        t.info.steps = vec![step; steps];
        let mut other = t.inputs[0].clone();
        other.input = ac2_proto::model::REMOTE_BASE;
        other.name = "Studer master-std2 VCA right".into();
        t.inputs.push(other);
        for i in &mut t.inputs {
            i.rows = vec![r.clone(); steps];
        }
        ac2_traces::dynamics::table(&t.info, &t.inputs)
    }

    fn remote() -> [ac2_proto::model::RemoteInput; 1] {
        [ac2_proto::model::RemoteInput {
            slot: 0,
            rig: ac2_proto::units::RigId(7),
            rig_name: "ketunkolo".into(),
            channel: 31,
        }]
    }

    /// The default table fits 100 columns even at its widest: another rig's input on the
    /// head line, `can't tell` in every time column, 10 s bursts, unrecovered rests.
    #[test]
    fn the_narrow_table_fits_100_columns() {
        let mut r = ac2_proto::samples::dynamics_data().inputs[0].rows[0].clone();
        let ct = DynamicsTime::CantTell;
        (r.attack_tau, r.attack_2db, r.settle_0_5db) = (ct, ct, ct);
        (r.release_tau, r.recovery_2db, r.recovery_0_5db) = (ct, ct, ct);
        r.gr_settled = None;
        r.gr_end = Some(ac2_proto::units::Db(-60.0));
        r.harmonics.settled.thd = DynamicsLevel::CantTell;
        let mut t = two_inputs(&r, 3);
        for s in &mut t.info.steps {
            s.level = ac2_proto::units::Dbfs(-60.0);
            s.burst = ac2_proto::units::Seconds(10.0);
            s.rest = ac2_proto::units::Seconds(300.0);
            s.recovered = false;
        }
        for i in &mut t.inputs {
            i.delay = Some(ac2_proto::units::Seconds(-0.123_456));
            i.g0 = Some(ac2_proto::units::Db(-60.0));
        }
        let t = ac2_traces::dynamics::table(&t.info, &t.inputs);
        let remote = remote();
        let names = ac2_scene::remote_inputs::StreamInputNames::new(&remote, None);
        let text = step_table(TraceId(12_345), &t, &names, Columns::Narrow);
        assert!(text.contains("ketunkolo in 32"), "{text}");
        assert!(text.contains("10 s"), "{text}");
        let widest = text.lines().map(|l| l.chars().count()).max().unwrap_or(0);
        assert!(widest <= 100, "{widest} columns:\n{text}");
    }

    /// `*` marks a rest that reached its longest with gain still to come back: none in the
    /// block of an input that reduced no gain, and no note without one.
    #[test]
    fn a_rest_without_gain_reduction_is_not_marked() {
        let mut r = ac2_proto::samples::dynamics_data().inputs[0].rows[0].clone();
        r.release_tau = DynamicsTime::Seconds {
            value: ac2_proto::units::Seconds(0.2),
        };
        r.drift = Some(ac2_proto::units::Db(0.0));
        let mut t = two_inputs(&r, 1);
        t.info.steps[0].recovered = false;
        let flat = &mut t.inputs[0].rows[0];
        flat.release_tau = DynamicsTime::NoGainReduction;
        let names = ac2_scene::remote_inputs::StreamInputNames::new(&[], None);
        let text = |t: &DynamicsTable| {
            let t = ac2_traces::dynamics::table(&t.info, &t.inputs);
            step_table(TraceId(3), &t, &names, Columns::Narrow)
        };
        let both = text(&t);
        assert_eq!(both.matches(" s*").count(), 1, "{both}");
        assert!(both.contains("* rest reached its longest"), "{both}");
        t.inputs.truncate(1);
        let none = text(&t);
        assert!(!none.contains('*'), "{none}");
    }

    /// `--wide` heads every column but `in`; each input is a block under its own head line,
    /// its verdict and its header.
    #[test]
    fn wide_has_every_column_but_in_and_a_block_per_input() {
        let r = ac2_proto::samples::dynamics_data().inputs[0].rows[0].clone();
        let t = two_inputs(&r, 2);
        let remote = remote();
        let names = ac2_scene::remote_inputs::StreamInputNames::new(&remote, None);
        let text = step_table(TraceId(3), &t, &names, Columns::Wide);
        let lines: Vec<&str> = text.lines().collect();
        let words = |l: &str| l.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let header = words(&STEP_COLUMNS[1..].join("  "));
        let heads: Vec<usize> = (0..lines.len())
            .filter(|k| words(lines[*k]) == header)
            .collect();
        assert_eq!(heads.len(), 2, "{text}");
        let verdict = ac2_scene::dynamics::verdict(&t, 0);
        for (h, name) in heads.iter().zip(["in 5 · ", "ketunkolo in 32 · "]) {
            assert!(lines[h - 2].starts_with(name), "{text}");
            assert_eq!(lines[h - 1], format!("  {verdict}"), "{text}");
            assert!(lines[h + 1].trim_start().starts_with("1  "), "{text}");
            assert!(lines[h + 2].trim_start().starts_with("2  "), "{text}");
        }
        assert!(!text.contains("every column"), "{text}");
        let v = verdicts(&t);
        assert_eq!(v[1]["input"], ac2_proto::model::REMOTE_BASE);
        assert_eq!(v[1]["name"], "Studer master-std2 VCA right");
        assert_eq!(v[1]["text"], verdict.as_str());
    }
}
