//! Requests from the UI turned into daemon calls, and their names and errors.

use super::missed::{Miss, Missed, Said, ask};
use super::*;
use ac2_proto::DelayFindArgs;

pub(super) fn describe_err(e: &ClientError, target: &Target) -> String {
    match e {
        ClientError::Timeout { .. } => not_responding(target),
        other => other.to_string(),
    }
}

/// "not responding", with what to check on a daemon on another host (its firewall, and
/// whether it authorized this client's key).
pub(super) fn not_responding(target: &Target) -> String {
    format!("not responding{}", target.config.not_responding_hints())
}

pub(crate) fn request_name(r: &Request) -> String {
    match r {
        Request::Call { cmd, what } => super::words::refused_what(cmd, what.clone()),
        Request::Act { failed, .. } => failed.clone(),
        Request::MaxLevel { .. } => ac2_scene::rig::MAX_LEVEL_NOT_CHANGED.into(),
        Request::StimArm { .. } => "arm".into(),
        Request::StimSettings(_) => "stimulus".into(),
        Request::StimFire(_) => "fire".into(),
        Request::StimStop | Request::StimStopGen(_) => "stop".into(),
        Request::Sweep { label, .. } => format!("sweep {label}"),
        Request::DynamicsRun { .. } => "dynamics run".into(),
        Request::LevelStepsRun { .. } => "level-steps run".into(),
        Request::Capture { slot, .. } => format!("capture slot {slot}"),
        Request::Import { path, .. } => format!("import {}", path.display()),
        Request::ImportCurve { path, .. } => format!("import curve {}", path.display()),
        Request::ExportTrace { name, .. } => format!("export {name}"),
        Request::FindDelay { .. } => "delay find".into(),
        Request::Devices => "list devices".into(),
        Request::OpenStream { what, .. } => super::words::not_open(what.clone()),
        Request::RemoteStream { what, .. } => super::words::not_done(what),
        Request::Preview { .. } => "device meters".into(),
        Request::PreviewStop => "close device meters".into(),
        Request::Meters(_) => "meters".into(),
        Request::DetectLoopback(_) => "detect loopback".into(),
        Request::CreateMeas { config } => format!("new measurement {}", config.name),
        Request::NewWalk { name, .. } => format!("new walk {name}"),
        Request::LeqBackfill { .. } => "SPL history".into(),
        Request::LeqSpan { .. } => "SPL history span".into(),
        Request::ExportLeqLog { info, .. } => format!("export {} log", info.name),
        Request::BandLogGet(_) => "band log".into(),
        Request::AlignOverlap { .. } => "alignment overlap".into(),
        Request::DynamicsEnvelope { .. } => "dynamics envelope".into(),
        Request::BandTransfer { .. } | Request::BandEstimate(_) => "band transfer".into(),
        Request::Topics(_) => "subscribe".into(),
        Request::DisplayPeriod(_) => "display rate".into(),
        Request::TracePeaks(_) => "peaks".into(),
        Request::EditLink(_) => "edit link".into(),
        Request::Reconnect => "reconnect".into(),
        Request::ServerInfo => "server info".into(),
        Request::ServerCall { failed, .. } => failed.clone(),
        Request::Sessions(_) => "session".into(),
        Request::SessionList => "list sessions".into(),
    }
}

/// The warnings a reply carried, to the UI ahead of the reply itself.
fn send_warnings(o: &Out, warnings: Vec<ac2_proto::Warning>) {
    if !warnings.is_empty() {
        o.send(ConnEvent::Warnings(warnings));
    }
}

pub(super) fn handle(
    client: &Client,
    r: Request,
    edit_link: u64,
    stim: &mpsc::UnboundedSender<StimOp>,
    out: &Out,
) {
    let said = Said::of(&r);
    match r {
        Request::Call { cmd, what } if let Some(meas) = super::meas_edit_target(&cmd) => {
            super::meas_edit::send(client, meas, cmd, what, edit_link, out);
        }
        Request::Call { cmd, what } => {
            // Sent here, in the order the app made its requests; only the reply is awaited
            // apart.
            let sent = client.send_warned(cmd);
            let o = out.clone();
            tokio::spawn(async move {
                let (how, e) = match sent {
                    Err(e) => (Miss::NotDone, e),
                    Ok(sent) => match sent.reply().await {
                        Ok((_, warnings)) => {
                            send_warnings(&o, warnings);
                            let result = Ok(());
                            return o.send(ConnEvent::Reply { what, result });
                        }
                        Err(e) => (Miss::of_sent(&e), e),
                    },
                };
                let (what, error) = (said.when(how), e.to_string());
                o.send(if e.code() == Some(ac2_proto::ErrorCode::Conflict) {
                    ConnEvent::Conflict { what, error }
                } else {
                    let result = Err(error);
                    ConnEvent::Reply { what, result }
                });
            });
        }
        Request::FindDelay {
            meas,
            pick,
            band,
            observation,
        } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let r = c
                    .call(Command::DelayFind(DelayFindArgs {
                        meas,
                        band,
                        observation,
                    }))
                    .await
                    .and_then(|r| expect_body!("delay.find", r, ReplyBody::DelayFinding(f) => f));
                match r {
                    Ok(finding) => o.send(ConnEvent::DelayFound {
                        meas,
                        pick,
                        finding: Box::new(finding),
                    }),
                    Err(e) => o.send(ConnEvent::Reply {
                        what: "delay find".into(),
                        result: Err(e.to_string()),
                    }),
                }
            });
        }
        Request::Capture { slot, items } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let mut results = Vec::with_capacity(items.len());
                for i in items {
                    let r = match capture(&c, i.meas, slot, i.name, i.replace).await {
                        Ok(t) => Ok(Box::new(t)),
                        // The daemon's refusal names the measurement and why, in its words.
                        Err(m) => Err(match m.error {
                            ClientError::Daemon(e) => (m.how, e.msg),
                            e => (m.how, e.to_string()),
                        }),
                    };
                    results.push((i.label, r));
                }
                o.send(ConnEvent::Captured { slot, results });
            });
        }
        Request::ImportCurve { path, mic, input } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let what = format!("import curve {}", path.display());
                let result = import_curve(&c, &path, &mic, input).await;
                o.send(ConnEvent::Reply {
                    what: match &result {
                        Ok(label) => {
                            format!("curve {} imported", ac2_scene::cal::curve_name(&mic, label))
                        }
                        Err(_) => what,
                    },
                    result: result.map(|_| ()),
                });
            });
        }
        Request::Import {
            path,
            role,
            owner,
            ir,
        } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let what = format!("import {}", path.display());
                let result = import(&c, &path, role, owner, ir).await.map(|t| {
                    o.send(ConnEvent::Reply {
                        what: format!("{} imported", t.edit.name),
                        result: Ok(()),
                    });
                });
                if let Err((how, e)) = result {
                    o.send(ConnEvent::Reply {
                        what: how.said(what),
                        result: Err(e),
                    });
                }
            });
        }
        Request::ExportTrace { trace, name, path } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let result = export_trace(&c, trace, path).await;
                o.send(ConnEvent::Reply {
                    what: match &result {
                        Ok((p, n)) => format!("{name} exported to {} ({n} bytes)", p.display()),
                        Err(_) => format!("export {name}"),
                    },
                    result: result.map(|_| ()),
                });
            });
        }
        Request::Sessions(job) => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let outcome = session_job(&c, &o, job.steps).await;
                o.send(ConnEvent::Sessions(Box::new(outcome)));
            });
        }
        Request::SessionList => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let result = c
                    .call(Command::FileList)
                    .await
                    .and_then(|r| expect_body!("file.list", r, ReplyBody::Sessions(l) => l))
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::SessionList(result));
            });
        }
        Request::ServerInfo => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let result = c
                    .call(Command::ServerInfo)
                    .await
                    .and_then(
                        |r| expect_body!("server.info", r, ReplyBody::Server(s) => Box::new(s)),
                    )
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::Server { what: None, result });
            });
        }
        Request::Act {
            cmd, done, quiet, ..
        } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let (what, result) = match ask(&c, cmd).await {
                    Ok((_, warnings)) => {
                        send_warnings(&o, warnings);
                        (done, Ok(()))
                    }
                    Err(m) => (said.when(m.how), Err(m.error.to_string())),
                };
                if result.is_err() || !quiet {
                    o.send(ConnEvent::Reply { what, result });
                }
            });
        }
        Request::MaxLevel { args, level_key } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                use super::max_level::{Outcome, reply};
                let outcome = async {
                    let before = match c.snapshot().await {
                        Ok(s) => Box::new(s.state.generator),
                        Err(e) => return Outcome::NotSent(e),
                    };
                    let now = match c.call_warned(Command::GenMaxLevel(args)).await {
                        Ok((r, warnings)) => {
                            send_warnings(&o, warnings);
                            expect_body!("gen.max_level", r, ReplyBody::Generator(g) => g)
                        }
                        Err(e) => Err(e),
                    };
                    match now {
                        Ok(now) => Outcome::Done {
                            before,
                            now: Box::new(now),
                        },
                        Err(e) => Outcome::Sent(e),
                    }
                }
                .await;
                o.send(reply(outcome, &level_key));
            });
        }
        Request::ServerCall { cmd, what, .. } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let op = cmd.name();
                let r = ask(&c, cmd).await.and_then(|(r, _)| {
                    expect_body!(op, r, ReplyBody::Server(s) => Box::new(s)).map_err(Missed::sent)
                });
                // The words say what happened: a refused change did not happen.
                let (what, result) = match r {
                    Ok(s) => (Some(what), Ok(s)),
                    Err(m) => (Some(said.when(m.how)), Err(m.error.to_string())),
                };
                o.send(ConnEvent::Server { what, result });
            });
        }
        Request::Devices => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let r = c
                    .call(Command::StreamDevices)
                    .await
                    .and_then(|r| expect_body!("stream.devices", r, ReplyBody::Backends(d) => d))
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::Devices(r));
            });
        }
        Request::OpenStream {
            config,
            inputs,
            pairs,
            what,
        } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                match ask(&c, Command::StreamOpen { config }).await {
                    Ok((_, warnings)) => send_warnings(&o, warnings),
                    Err(m) => {
                        o.send(ConnEvent::Reply {
                            what: said.when(m.how),
                            result: Err(m.error.to_string()),
                        });
                        o.send(ConnEvent::StreamOpenFailed);
                        return;
                    }
                }
                if !inputs.is_empty()
                    && let Err(m) = ask(&c, Command::StreamInputs { inputs, pairs }).await
                {
                    let not = match m.how {
                        Miss::NotDone => "were not set",
                        Miss::NoAnswer => "are not confirmed",
                    };
                    o.send(ConnEvent::Reply {
                        what: format!("{what}, but the mic names {not}"),
                        result: Err(m.error.to_string()),
                    });
                    o.send(ConnEvent::StreamOpenFailed);
                    return;
                }
                o.send(ConnEvent::Reply {
                    what,
                    result: Ok(()),
                });
                o.send(ConnEvent::StreamOpened);
            });
        }
        Request::RemoteStream { pair, config, what } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let paired = pair.as_ref().map(|p| p.name.clone());
                if let Some(peer) = pair
                    && let Err(m) = ask(&c, Command::RigPair { peer }).await
                {
                    o.send(ConnEvent::Reply {
                        what: format!("{}: pairing the rigs", said.when(m.how)),
                        result: Err(m.error.to_string()),
                    });
                    return;
                }
                let (what, result) = match ask(&c, Command::StreamOpen { config }).await {
                    Ok((_, warnings)) => {
                        send_warnings(&o, warnings);
                        (what, Ok(()))
                    }
                    Err(m) => {
                        let (e, paired) = (m.error.to_string(), paired.as_deref());
                        let why = ac2_scene::remote_inputs::open_failed(&e, paired);
                        (said.when(m.how), Err(why))
                    }
                };
                o.send(ConnEvent::Reply { what, result });
            });
        }
        // Ordered through `preview_task`.
        Request::Preview { .. } | Request::PreviewStop | Request::Meters(_) => {}
        Request::DetectLoopback(d) => {
            let _ = stim.send(StimOp::Detect(d));
        }
        Request::NewWalk { cmd, name } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let made = c
                    .call(cmd)
                    .await
                    .and_then(|r| expect_body!("walk.new", r, ReplyBody::Walk(w) => w));
                o.send(match made {
                    Ok(w) => ConnEvent::WalkCreated(Box::new(w)),
                    Err(e) => ConnEvent::Reply {
                        what: format!("new walk {name}"),
                        result: Err(e.to_string()),
                    },
                });
            });
        }
        Request::CreateMeas { config } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let name = config.name.clone();
                let created = ask(&c, Command::MeasCreate { config })
                    .await
                    .and_then(|(r, _)| {
                        expect_body!("meas.create", r, ReplyBody::Measurement(m) => m)
                            .map_err(Missed::sent)
                    });
                let m = match created {
                    Ok(m) => m,
                    Err(Missed { how, error }) => {
                        o.send(ConnEvent::Reply {
                            what: how.said(format!("new measurement {name}")),
                            result: Err(error.to_string()),
                        });
                        return;
                    }
                };
                let id = m.id;
                let waits = super::words::made_waiting(&name, &m.config.kind);
                let job = m.config.kind.is_job();
                o.send(ConnEvent::MeasCreated(Box::new(m)));
                // A sweep measurement waits: only a fired run plays it.
                if !job {
                    o.send(ConnEvent::Reply {
                        what: waits,
                        result: Ok(()),
                    });
                    return;
                }
                // The dialog makes a running measurement or none: a stopped one left behind
                // would be made again by the operator's retry.
                let (what, result) = match ask(&c, Command::MeasStart { meas: id }).await {
                    Ok(_) => (super::words::made_started(&name), Ok(())),
                    Err(Missed { how, error: e }) => {
                        let undo = Command::MeasDelete {
                            meas: id,
                            traces: OwnedTraces::Delete,
                        };
                        let undone = ask(&c, undo).await.map(|_| ()).map_err(|m| m.how);
                        (name, Err(super::words::not_started(how, undone, &e)))
                    }
                };
                o.send(ConnEvent::Reply { what, result });
            });
        }
        Request::StimArm {
            settings,
            meas,
            store,
        } => {
            let _ = stim.send(StimOp::Arm {
                settings,
                meas,
                store,
            });
        }
        Request::StimSettings(settings) => {
            let _ = stim.send(StimOp::Settings(settings));
        }
        Request::StimFire(r#gen) => {
            let _ = stim.send(StimOp::Fire(r#gen));
        }
        Request::StimStop => {
            let _ = stim.send(StimOp::Stop);
        }
        Request::StimStopGen(r#gen) => {
            let _ = stim.send(StimOp::StopGen(r#gen));
        }
        Request::Sweep { meas, .. } => {
            let _ = stim.send(StimOp::Sweep { meas });
        }
        Request::DynamicsRun { meas, rests_from } => {
            let _ = stim.send(StimOp::Dynamics { meas, rests_from });
        }
        Request::LevelStepsRun { meas } => {
            let _ = stim.send(StimOp::LevelSteps { meas });
        }
        Request::LeqBackfill { meas, ask } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let result = c
                    .call(Command::SplHistoryGet {
                        meas,
                        span: ac2_proto::model::HistorySpan::Newest {
                            seconds: ac2_scene::leq::HISTORY_S as u32,
                        },
                    })
                    .await
                    .and_then(|r| expect_body!("spl.history_get", r, ReplyBody::SplHistory(h) => h))
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::LeqBackfill { meas, ask, result });
            });
        }
        Request::LeqSpan {
            meas,
            from,
            to,
            step_s,
            ask,
        } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let result = c
                    .call(Command::SplHistoryGet {
                        meas,
                        span: ac2_proto::model::HistorySpan::Range { from, to, step_s },
                    })
                    .await
                    .and_then(|r| expect_body!("spl.history_get", r, ReplyBody::SplHistory(h) => h))
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::LeqSpan { meas, ask, result });
            });
        }
        Request::ExportLeqLog { info, log, path } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let name = info.name.clone();
                let result = export_leq_log(&c, info, log, path).await;
                o.send(ConnEvent::Reply {
                    what: match &result {
                        Ok((p, n)) => format!("{n} seconds of {name} written to {}", p.display()),
                        Err(_) => format!("export {name} log"),
                    },
                    result: result.map(|_| ()),
                });
            });
        }
        Request::AlignOverlap { a, b } => super::align::overlap(client, out, (a, b)),
        Request::DynamicsEnvelope { trace, input, step } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let result = c
                    .call(Command::DynamicsEnvelope(ac2_proto::DynamicsEnvelopeArgs {
                        trace,
                        input,
                        step,
                    }))
                    .await
                    .and_then(|r| {
                        expect_body!("dynamics.envelope", r, ReplyBody::DynamicsEnvelope(e) => e)
                    })
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::DynamicsEnvelope {
                    key: (trace, input, step),
                    result,
                });
            });
        }
        Request::BandLogGet(ask) => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let result = c
                    .call(Command::SplBandLogGet(ac2_proto::SplBandLogGetArgs {
                        meas: ask.meas,
                        from: ask.from,
                        until: ask.until,
                        step: None,
                    }))
                    .await
                    .and_then(
                        |r| expect_body!("spl.band_log_get", r, ReplyBody::SplBandLog(l) => l),
                    )
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::BandLog { ask, result });
            });
        }
        Request::BandTransfer {
            meas,
            sources,
            place,
        } => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let (foh, at_place, background) = *sources;
                let result = c
                    .call(Command::SplBandTransfer {
                        meas,
                        foh,
                        at_place,
                        background,
                        place,
                    })
                    .await
                    .and_then(
                        |r| expect_body!("spl.band_transfer", r, ReplyBody::Measurement(m) => m),
                    )
                    .map(Box::new)
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::BandTransfer(result));
            });
        }
        Request::BandEstimate(cmd) => {
            let (c, o) = (client.clone(), out.clone());
            tokio::spawn(async move {
                let result = c
                    .call(*cmd)
                    .await
                    .and_then(|r| expect_body!("meas.update", r, ReplyBody::Measurement(m) => m))
                    .map(Box::new)
                    .map_err(|e| e.to_string());
                o.send(ConnEvent::BandTransfer(result));
            });
        }
        // Applied by the session loop.
        Request::Topics(_)
        | Request::DisplayPeriod(_)
        | Request::TracePeaks(_)
        | Request::EditLink(_)
        | Request::Reconnect => {}
    }
}

pub(super) async fn capture(
    c: &Client,
    meas: MeasId,
    slot: u8,
    name: String,
    replace: Option<TraceId>,
) -> Result<TraceMeta, Missed> {
    let slot = Some(slot);
    let (r, _) = ask(c, Command::TraceCapture { meas, name, slot }).await?;
    let t = expect_body!("trace.capture", r, ReplyBody::Trace(t) => t).map_err(Missed::sent)?;
    // Only once the new trace is stored (a refused capture keeps the slot's old one), and
    // only if the new one displaced it: the daemon's state, read after the capture on the
    // same channel, shows it without the slot and still the same curve's. One moved or
    // re-slotted meanwhile by anyone is someone's choice, and stays. The capture stands
    // either way.
    if let Some(old) = replace
        && let Ok(r) = c.call(Command::TraceList).await
        && let Ok(all) = expect_body!("trace.list", r, ReplyBody::Traces(l) => l)
        && all
            .iter()
            .any(|o| o.id == old && o.edit.slot.is_none() && o.slot_holder() == t.slot_holder())
    {
        let _ = c.call(Command::TraceDelete { trace: old }).await;
    }
    Ok(t)
}

/// Runs `steps` in order; the first failure ends the job.
pub(super) async fn session_job(
    c: &Client,
    o: &Out,
    steps: Vec<crate::sessions::SessionStep>,
) -> crate::sessions::SessionOutcome {
    use crate::sessions::{SessionFailure, SessionOutcome};
    let mut done = Vec::new();
    let mut it = steps.into_iter();
    while let Some(step) = it.next() {
        match session_step(c, o, &step).await {
            Ok(d) => done.push(d),
            Err(e) => {
                let (code, detail) = match &e {
                    ClientError::Daemon(p) => (Some(p.code), p.detail.clone()),
                    _ => (None, None),
                };
                return SessionOutcome {
                    done,
                    failed: Some(SessionFailure {
                        step,
                        rest: it.collect(),
                        error: e.to_string(),
                        code,
                        detail,
                    }),
                };
            }
        }
    }
    SessionOutcome { done, failed: None }
}

/// A session reference for `from`: a file here is uploaded first.
pub(super) async fn session_source(
    c: &Client,
    o: &Out,
    from: &crate::sessions::Source,
) -> Result<ac2_proto::model::SessionRef, ClientError> {
    use ac2_client::sessions::LocalSession;
    match from {
        crate::sessions::Source::Daemon(r) => Ok(r.clone()),
        crate::sessions::Source::Here(p) => {
            let local = LocalSession::at(p).ok_or_else(|| ClientError::Io {
                path: p.clone(),
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "not an .ac2session file or a session folder",
                ),
            })?;
            let file = p.to_string_lossy().into_owned();
            let transfer = ac2_client::sessions::upload(c, &local, |done, total| {
                o.send(ConnEvent::SessionProgress(
                    ac2_scene::sessions::transfer_progress("uploading", &file, done, total),
                ));
            })
            .await?;
            Ok(ac2_proto::model::SessionRef::Upload { transfer })
        }
    }
}

/// Tells the Sessions dialog the daemon is still `doing` `file`: a file operation is waited
/// for while the daemon is alive, which for a large session is a minute.
fn working<'a>(
    o: &'a Out,
    doing: &'a str,
    file: &'a str,
) -> impl FnMut(std::time::Duration) + Send + 'a {
    move |w| {
        o.send(ConnEvent::SessionProgress(
            ac2_scene::sessions::daemon_working(doing, file, w),
        ))
    }
}

pub(super) async fn session_step(
    c: &Client,
    o: &Out,
    step: &crate::sessions::SessionStep,
) -> Result<crate::sessions::SessionDone, ClientError> {
    use crate::sessions::{SessionDone as D, SessionStep as S, Source};
    Ok(match step {
        S::Save { session, overwrite } => {
            let (r, _) = c
                .call_waiting(
                    Command::FileSave {
                        session: session.clone(),
                        overwrite: *overwrite,
                    },
                    working(o, "saving", &Source::Daemon(session.clone()).name()),
                )
                .await?;
            D::Saved(expect_body!("file.save", r, ReplyBody::SessionFile(f) => f)?)
        }
        S::Export { session, path } => {
            let file = path.to_string_lossy().into_owned();
            let (path, bytes, working) =
                ac2_client::sessions::export(c, session.clone(), path, |p| {
                    o.send(ConnEvent::SessionProgress(match p {
                        ac2_client::sessions::Progress::Packing(w) => {
                            ac2_scene::sessions::daemon_working("packing", &file, w)
                        }
                        ac2_client::sessions::Progress::Fetched { done, total } => {
                            ac2_scene::sessions::transfer_progress("exporting", &file, done, total)
                        }
                    }));
                })
                .await?;
            D::Exported {
                path,
                bytes,
                working,
            }
        }
        S::New { discard } => {
            let (_, warnings) = c
                .call_warned(Command::FileNew { discard: *discard })
                .await?;
            send_warnings(o, warnings);
            D::New
        }
        S::Open { from, discard } => {
            let session = session_source(c, o, from).await?;
            let (r, warnings) = c
                .call_waiting(
                    Command::FileLoad {
                        session,
                        discard: *discard,
                    },
                    working(o, "reading", &from.name()),
                )
                .await?;
            send_warnings(o, warnings);
            let file = expect_body!("file.load", r, ReplyBody::SessionFile(f) => f)?;
            D::Opened {
                file,
                here: match from {
                    Source::Here(p) => Some(p.clone()),
                    Source::Daemon(_) => None,
                },
            }
        }
        S::Recover => {
            let (_, warnings) = c.call_warned(Command::FileRecover).await?;
            send_warnings(o, warnings);
            D::Recovered
        }
        S::Salvage { from } => {
            let session = session_source(c, o, from).await?;
            let (r, _) = c
                .call_waiting(
                    Command::FileSalvage { session },
                    working(o, "reading", &from.name()),
                )
                .await?;
            D::Salvaged {
                name: from.name(),
                salvage: expect_body!("file.salvage", r, ReplyBody::Salvage(s) => s)?,
            }
        }
        S::Delete { name } => {
            ac2_client::sessions::delete(c, name).await?;
            D::Deleted { name: name.clone() }
        }
        S::Rename { name, to } => D::Renamed {
            from: name.clone(),
            file: ac2_client::sessions::rename(c, name, to).await?,
        },
        S::Quit => D::Quit,
    })
}

pub(super) async fn import(
    c: &Client,
    path: &std::path::Path,
    role: ImportRole,
    owner: ac2_proto::model::TraceOwner,
    ir: Option<ac2_proto::model::IrImport>,
) -> Result<TraceMeta, (Miss, String)> {
    let content = tokio::task::spawn_blocking({
        let p = path.to_owned();
        move || std::fs::read(&p)
    })
    .await
    .map_err(|e| (Miss::NotDone, e.to_string()))?
    .map_err(|e| (Miss::NotDone, format!("cannot read: {e}")))?;
    let file_name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    ac2_client::sessions::import_trace(c, file_name, &content, ImportFormat::Auto, role, ir, owner)
        .await
        .map_err(|e| (Miss::of_sent(&e), e.to_string()))
}

/// What a typed export path asks for: its impulse response for a `.wav` file, ac2 CSV
/// otherwise (a folder too).
pub fn export_format(path: &std::path::Path) -> ac2_proto::model::ExportFormat {
    let wav = !path.is_dir()
        && path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    if wav {
        ac2_proto::model::ExportFormat::IrWav
    } else {
        ac2_proto::model::ExportFormat::Ac2Csv
    }
}

/// `trace.export`s `trace` and writes it to `path` (into it, under the daemon's suggested
/// name or the next free one, when `path` is a folder); returns where it went and its size.
/// A `.wav` path takes the trace's impulse response as WAV, anything else ac2 CSV.
pub(super) async fn export_trace(
    c: &Client,
    trace: TraceId,
    path: std::path::PathBuf,
) -> Result<(std::path::PathBuf, usize), String> {
    let (file_name, content) = ac2_client::sessions::export_trace(c, trace, export_format(&path))
        .await
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let path = if path.is_dir() {
            ac2_paths::free_path(&path.join(file_name))
        } else {
            path
        };
        // Said back absolute: a relative path is relative to where the app was started.
        let path = std::path::absolute(&path).unwrap_or(path);
        write_new(&path, &content).map(|()| (path, content.len()))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Every row of one of a meter's logs, paged off the daemon, written as the log CSV to
/// `path` (its folder made first); returns the absolute path and the rows written.
pub(super) async fn export_leq_log(
    c: &Client,
    info: ac2_proto::spl_log::SplLogInfo,
    log: ac2_proto::model::SplLogWhich,
    path: std::path::PathBuf,
) -> Result<(std::path::PathBuf, usize), String> {
    let d = ac2_client::spl_log::all_rows(c, info.meas, log)
        .await
        .map_err(|e| e.to_string())?;
    // The header's start is the log's as read, whatever the request was made with.
    let info = ac2_proto::spl_log::SplLogInfo {
        started: d.started_at,
        ..info
    };
    tokio::task::spawn_blocking(move || {
        let csv = ac2_proto::spl_log::export_csv(&info, &d.rows);
        write_new_file(&path, csv.as_bytes()).map(|p| (p, d.rows.len()))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Writes `bytes` to the new file `path`, making its folder first; one that exists is left
/// as it is and refused. Returns the path made absolute (a relative one is relative to where
/// the app was started).
pub fn write_new_file(path: &std::path::Path, bytes: &[u8]) -> Result<std::path::PathBuf, String> {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    }
    write_new(&path, bytes).map(|()| path)
}

/// Writes `bytes` to the new file `path`, in a folder that is there.
fn write_new(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    ac2_paths::write_new(path, bytes).map_err(|e| match e.kind() {
        // A folder is no file of that name.
        std::io::ErrorKind::AlreadyExists if !path.is_dir() => {
            format!("{} exists: give another file name", path.display())
        }
        _ => format!("cannot write {}: {e}", path.display()),
    })
}

/// Reads `path` and imports it into the mic library; returns the curve's label.
pub(super) async fn import_curve(
    c: &Client,
    path: &std::path::Path,
    mic: &str,
    input: Option<u16>,
) -> Result<String, String> {
    let content = tokio::task::spawn_blocking({
        let p = path.to_owned();
        move || std::fs::read(&p)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("cannot read: {e}"))?;
    let file_name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let r = c
        .call(Command::CalCurveImport(ac2_proto::CalCurveImportArgs {
            mic: mic.to_owned(),
            label: None,
            file_name,
            content: ac2_proto::units::Blob(content),
            channel: input,
        }))
        .await
        .map_err(|e| e.to_string())?;
    let m =
        expect_body!("cal.curve_import", r, ReplyBody::Mic(m) => m).map_err(|e| e.to_string())?;
    // The curve just imported is the newest of the mic's.
    Ok(m.curves
        .iter()
        .max_by_key(|c| c.imported_at)
        .map(|c| c.label.clone())
        .unwrap_or_default())
}

/// Opens, renews and stops the device preview strictly in the order the reducer asked:
/// closing the stream dialog and opening it again sends a stop and then a preview, and a
/// stop that overtook its preview would close the preview just asked for, leaving the
/// meters blank until the next renewal.
pub(super) async fn preview_task(
    client: Client,
    mut reqs: mpsc::UnboundedReceiver<Request>,
    out: Out,
) {
    while let Some(r) = reqs.recv().await {
        match r {
            Request::Preview {
                backend,
                device,
                inputs,
                pairs,
            } => {
                let result = client
                    .call(Command::StreamPreview {
                        backend,
                        device: device.clone(),
                        inputs,
                        pairs,
                    })
                    .await
                    .and_then(|r| expect_body!("stream.preview", r, ReplyBody::Preview(p) => p))
                    .map_err(|e| e.to_string());
                out.send(ConnEvent::Preview {
                    backend,
                    device,
                    result,
                });
            }
            // A preview the daemon already closed (stream open, expiry) is fine.
            _ => {
                let _ = client.call(Command::StreamPreviewStop).await;
            }
        }
    }
}
