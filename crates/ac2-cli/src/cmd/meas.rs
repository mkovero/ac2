//! `ac2 meas new|list|set|eq|layout|harmonics|start|stop|rm`.

use ac2_client::{Client, expect_body};
use ac2_proto::model::*;
use ac2_proto::{Command, ReplyBody};
use serde_json::json;

use ac2_scene::remote_inputs::StreamInputNames;

use super::meas_config::{MeasSet, meas_config, meas_set, spec_level, uncaptured, window};
use super::{connect, find_meas, state};
use crate::CliError;
use crate::args::*;
use crate::output::{self, Out};
use crate::watch;

pub(crate) async fn meas_call(c: &Client, cmd: Command) -> Result<Measurement, CliError> {
    let op = cmd.name();
    let r = c.call(cmd).await?;
    Ok(expect_body!(op, r, ReplyBody::Measurement(m) => m)?)
}

pub(crate) async fn meas(cli: &Cli, cmd: &MeasCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    if let MeasCmd::List { watch: true } = cmd {
        let c = connect(cli, true).await?;
        return watch::meas_list(&c, out).await;
    }
    // A reading of frames needs the mirrored state they are read against.
    let c = connect(
        cli,
        matches!(cmd, MeasCmd::Harmonics { .. } | MeasCmd::Noise { .. }),
    )
    .await?;
    match cmd {
        MeasCmd::New(n) => {
            let remote = super::inputs::any_remote(n.inputs());
            let st = super::inputs::state_if(&c, remote || n.start()).await?;
            let config = meas_config(n, st.as_ref())?;
            if let Some(st) = &st
                && let Some(open) = &st.stream.open
                && n.start()
            {
                let names = StreamInputNames::of(st);
                uncaptured(&config.kind, &open.config.input_channels, &names)?;
            }
            let mut m = meas_call(&c, Command::MeasCreate { config }).await?;
            if n.start() {
                match meas_call(&c, Command::MeasStart { meas: m.id }).await {
                    Ok(started) => m = started,
                    Err(e) => {
                        // `--start` is one request from the operator's side: a measurement
                        // left behind stopped would be duplicated by the retry.
                        let undo = Command::MeasDelete {
                            meas: m.id,
                            traces: OwnedTraces::Delete,
                        };
                        if let Err(d) = c.call(undo).await {
                            return Err(CliError::Usage(format!(
                                "{e}; measurement {} ({}) was created stopped and could not \
                                 be removed: {d}",
                                m.id.0, m.config.name
                            )));
                        }
                        return Err(e);
                    }
                }
            }
            let st = match st {
                Some(st) => Some(st),
                None => super::inputs::state_naming_meas(&c, &m).await?,
            };
            let names = super::inputs::names(st.as_ref());
            out.emit(&m, || output::measurement(&m, None, &names))?;
        }
        MeasCmd::List { .. } => {
            let s = state(&c).await?;
            out.emit(&s.measurements, || {
                output::measurements(&s.measurements, &s.delays, &StreamInputNames::of(&s))
            })?;
        }
        MeasCmd::Set {
            meas,
            average,
            blocks,
            fft,
            window: win,
            resolution,
            level,
            colour,
            style,
            peak,
            span,
            colours,
            offset,
            stim,
            no_stim,
        } => {
            let s = state(&c).await?;
            let mut m = find_meas(&s, meas)?.clone();
            // `Some(None)`: cleared; `Some(Some(_))`: replaced whole.
            let stimulus = match super::meas_stim::stimulus(stim)? {
                Some(st) => Some(Some(st)),
                None => no_stim.then_some(None),
            };
            let set = MeasSet {
                average: average.map(|a| a.0),
                blocks: *blocks,
                fft: *fft,
                window: win.map(window),
                resolution: *resolution,
                level: level.map(spec_level),
                style: style.map(Into::into),
                peak: peak.map(Into::into),
                span_s: *span,
                colours: colours.map(Into::into),
            };
            if !set.is_empty() || stimulus.is_some() || (colour.is_none() && offset.is_none()) {
                let mut config = if set.is_empty() && stimulus.is_some() {
                    m.config.clone()
                } else {
                    meas_set(&m.config, set)?
                };
                if let Some(st) = stimulus {
                    super::meas_stim::fits(&config.kind, st.as_ref())?;
                    config.stimulus = st;
                }
                m = meas_call(
                    &c,
                    Command::MeasUpdate {
                        meas: m.id,
                        base: m.edit_rev,
                        config,
                    },
                )
                .await?;
            }
            if let Some(colour) = colour {
                m = meas_call(
                    &c,
                    Command::MeasColour {
                        meas: m.id,
                        colour: colour.0,
                    },
                )
                .await?;
            }
            if let Some(offset) = offset {
                m = meas_call(
                    &c,
                    Command::MeasOffset {
                        meas: m.id,
                        offset: ac2_proto::units::Db(*offset),
                    },
                )
                .await?;
            }
            let st = super::inputs::state_naming_meas(&c, &m).await?;
            let names = super::inputs::names(st.as_ref());
            out.emit(&m, || output::measurement(&m, None, &names))?;
        }
        MeasCmd::Layout {
            cmd: MeasLayoutCmd::Clear { meas },
        } => {
            let s = state(&c).await?;
            let id = find_meas(&s, meas)?.id;
            let m = meas_call(
                &c,
                Command::MeasLayout {
                    meas: id,
                    layout: None,
                    automatic: false,
                },
            )
            .await?;
            let st = super::inputs::state_naming_meas(&c, &m).await?;
            let names = super::inputs::names(st.as_ref());
            out.emit(&m, || output::measurement(&m, None, &names))?;
        }
        MeasCmd::Harmonics {
            meas,
            watch,
            wait,
            duration,
        } => {
            let secs =
                |t: &ac2_scene::unit_text::Time| std::time::Duration::from_secs_f64(t.0.0.max(0.0));
            if *watch {
                let until = duration
                    .as_ref()
                    .map(|t| std::time::Instant::now() + secs(t));
                super::harmonics::watch(&c, meas, until, out).await?;
            } else {
                super::harmonics::once(&c, meas, secs(wait), out).await?;
            }
        }
        MeasCmd::Noise {
            meas,
            watch,
            wait,
            duration,
        } => {
            let secs =
                |t: &ac2_scene::unit_text::Time| std::time::Duration::from_secs_f64(t.0.0.max(0.0));
            if *watch {
                let until = duration
                    .as_ref()
                    .map(|t| std::time::Instant::now() + secs(t));
                super::noise::watch(&c, meas, until, out).await?;
            } else {
                super::noise::once(&c, meas, secs(wait), out).await?;
            }
        }
        MeasCmd::Eq { cmd } => super::eq::meas_eq(&c, cmd, out).await?,
        MeasCmd::Scope { meas, scope } => super::osc::meas_scope(&c, meas, *scope, out).await?,
        MeasCmd::Start { meas } | MeasCmd::Stop { meas } => {
            let s = state(&c).await?;
            let id = find_meas(&s, meas)?.id;
            let cmd = if matches!(cmd, MeasCmd::Start { .. }) {
                Command::MeasStart { meas: id }
            } else {
                Command::MeasStop { meas: id }
            };
            let m = meas_call(&c, cmd).await?;
            let st = super::inputs::state_naming_meas(&c, &m).await?;
            let names = super::inputs::names(st.as_ref());
            out.emit(&m, || output::measurement(&m, None, &names))?;
        }
        MeasCmd::Rm {
            meas,
            keep_traces,
            delete_traces,
        } => {
            let snap = c.snapshot().await?;
            let m = find_meas(&snap.state, meas)?;
            let owner = TraceOwner::Meas { meas: m.id };
            let traces = snap
                .state
                .traces
                .iter()
                .filter(|t| t.edit.owner == owner)
                .count();
            let maths = snap
                .state
                .measurements
                .iter()
                .filter(|x| matches!(&x.config.kind, MeasKind::Math { config } if config.owner == owner))
                .count();
            // What it owns goes nowhere by default: the operator says which.
            let what = match (keep_traces, delete_traces) {
                (true, _) => OwnedTraces::Keep,
                (_, true) => OwnedTraces::Delete,
                _ if traces + maths == 0 => OwnedTraces::Keep,
                _ => {
                    return Err(CliError::Usage(format!(
                        "{} owns {traces} stored trace(s) and {maths} math trace(s): add \
                         --keep-traces (moved to the imported group) or --delete-traces",
                        m.config.name
                    )));
                }
            };
            // By the id the name was resolved to: ids are never reused, so a measurement
            // deleted or renamed in between is refused or still the one named, never another.
            let r = c
                .call(Command::MeasDelete {
                    meas: m.id,
                    traces: what,
                })
                .await?;
            let rev = expect_body!("meas.delete", r, ReplyBody::Ack { rev } => rev)?;
            let name = m.config.name.clone();
            out.emit(&json!({ "deleted": m.id, "rev": rev }), || {
                format!("deleted measurement {} {name}", m.id)
            })?;
        }
    }
    Ok(())
}
