//! The stimulus task: owns the generator lease and runs its ops in order.

use super::*;

pub(super) enum StimOp {
    Arm {
        settings: GeneratorSettings,
        meas: Option<MeasId>,
        store: Option<Box<Command>>,
    },
    Settings(GeneratorSettings),
    Fire(GenRef),
    /// Every generator of the rig.
    Stop,
    StopGen(GenRef),
    Detect(crate::stream_dialog::DetectRequest),
    Sweep {
        meas: MeasId,
        base: Rev,
        update: Option<Box<ac2_proto::model::MeasConfig>>,
    },
    Dynamics {
        meas: MeasId,
        rests_from: Option<ac2_proto::units::TraceId>,
    },
    LevelSteps {
        meas: MeasId,
    },
}

/// Holds the lease, taken at the first call that needs one and again after a loss. Ops run
/// strictly in order, so a stop can never overtake an arm; each generator's answer names it.
pub(super) async fn stimulus_task(
    client: Client,
    mut ops: mpsc::UnboundedReceiver<StimOp>,
    out: Out,
) {
    let mut lease: Option<StimulusLease> = None;
    let mut check = tokio::time::interval(Duration::from_millis(100));
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            op = ops.recv() => {
                let Some(op) = op else { break };
                let (r#gen, ev) = match op {
                    StimOp::Arm { settings, meas, store } => (
                        meas.map_or(GenRef::Own, GenRef::meas),
                        arm(&client, &mut lease, settings, meas, store).await,
                    ),
                    StimOp::Settings(settings) => (GenRef::Own, answer(StimCall::Set, StimEvent::Set, match &lease {
                        Some(l) => l.settings(settings).await,
                        None => Err(no_lease()),
                    })),
                    StimOp::Fire(r#gen) => (r#gen, fire(&client, &mut lease, r#gen).await),
                    StimOp::Stop => {
                        out.send(ConnEvent::Stimulus(stop(&client, None).await));
                        continue;
                    }
                    StimOp::StopGen(r#gen) => {
                        let key = match r#gen {
                            GenRef::Key(k) => Some(k),
                            GenRef::Own => lease.as_ref().map(StimulusLease::own_key),
                        };
                        let ev = match key {
                            Some(k) => stop(&client, Some(k)).await,
                            // No lease, so no generator of its own to stop.
                            None => StimEvent::Stopped(None),
                        };
                        (r#gen, ev)
                    }
                    StimOp::Sweep { meas, base, update } => {
                        let l = held(&client, &mut lease).await;
                        (GenRef::meas(meas), sweep(&client, l, meas, base, update, &out).await)
                    }
                    StimOp::Dynamics { meas, rests_from } => {
                        let ev = match held(&client, &mut lease).await {
                            Ok(l) => match client
                                .call(Command::DynamicsRun(ac2_proto::DynamicsRunArgs {
                                    lease_token: l.token(),
                                    meas,
                                    name: None,
                                    rests_from,
                                }))
                                .await
                                .and_then(|r| expect_body!("dynamics.run", r, ReplyBody::Dynamics(d) => d))
                            {
                                Ok(run) => StimEvent::DynamicsStarted(Box::new(run)),
                                Err(e) => failed(StimCall::DynamicsRun, &e),
                            },
                            Err(e) => failed(StimCall::DynamicsRun, &e),
                        };
                        (GenRef::meas(meas), ev)
                    }
                    StimOp::LevelSteps { meas } => {
                        let ev = match held(&client, &mut lease).await {
                            Ok(l) => match client
                                .call(Command::LevelStepsRun(ac2_proto::LevelStepsRunArgs {
                                    lease_token: l.token(),
                                    meas,
                                    name: None,
                                }))
                                .await
                                .and_then(|r| expect_body!("level_steps.run", r, ReplyBody::LevelSteps(s) => s))
                            {
                                Ok(run) => StimEvent::LevelStepsStarted(Box::new(run)),
                                Err(e) => failed(StimCall::LevelStepsRun, &e),
                            },
                            Err(e) => failed(StimCall::LevelStepsRun, &e),
                        };
                        (GenRef::meas(meas), ev)
                    }
                    StimOp::Detect(d) => {
                        let r = detect(&client, &mut lease, d).await;
                        out.send(ConnEvent::LoopbackDetected(r));
                        continue;
                    }
                };
                out.send(ConnEvent::StimFor { r#gen, ev });
            }
            // Only a held lease can be lost.
            _ = check.tick(), if lease.is_some() => {
                if let Some(lost) = lease.as_ref().and_then(StimulusLease::lost) {
                    lease = None;
                    let ac2_client::LeaseLost::Refused { msg, .. } = lost;
                    out.send(ConnEvent::Stimulus(StimEvent::Lost(msg)));
                }
            }
        }
    }
    if let Some(l) = lease.take() {
        let _ = l.end().await;
    }
}

/// The lease held, else one taken now: any generator may be fired or run under any lease.
async fn held<'a>(
    client: &Client,
    lease: &'a mut Option<StimulusLease>,
) -> Result<&'a StimulusLease, ClientError> {
    if lease.as_ref().is_some_and(|l| l.lost().is_some()) {
        *lease = None;
    }
    if lease.is_none() {
        *lease = Some(client.acquire_lease(OnDrop::StopAndRelease).await?);
    }
    lease.as_ref().ok_or_else(no_lease)
}

/// Why a call under the lease was not even sent.
fn no_lease() -> ClientError {
    ClientError::Invalid("no stimulus lease held".into())
}

/// `call` refused (or never sent) with `e`, its typed refusal kept.
fn failed(call: StimCall, e: &ClientError) -> StimEvent {
    StimEvent::Failed {
        call,
        why: StimRefusal::of(e),
        msg: e.to_string(),
    }
}

/// A generator call's answer: taken with the generator as the daemon's reply has it.
fn answer(
    call: StimCall,
    taken: fn(Box<Generator>) -> StimEvent,
    r: Result<Generator, ClientError>,
) -> StimEvent {
    match r {
        Ok(g) => taken(Box::new(g)),
        Err(e) => failed(call, &e),
    }
}

/// The sweep measurement's settings stored (when `update` has them, on the measurement's
/// edit rev as the bar showed it), then its run under the held lease, its generator armed.
/// A refused update sends no run: it would play what the bar no longer shows.
async fn sweep(
    client: &Client,
    lease: Result<&StimulusLease, ClientError>,
    meas: MeasId,
    base: Rev,
    update: Option<Box<ac2_proto::model::MeasConfig>>,
    out: &Out,
) -> StimEvent {
    let l = match lease {
        Ok(l) => l,
        Err(e) => return failed(StimCall::SweepRun, &e),
    };
    match update {
        None => {}
        Some(config) => match client
            .call(Command::MeasUpdate {
                meas,
                base,
                config: *config,
            })
            .await
            .and_then(|r| expect_body!("meas.update", r, ReplyBody::Measurement(m) => m))
        {
            Ok(m) => {
                // Said before the run's answer: a refused run is sent again on this rev,
                // which the mirror may not show yet.
                out.send(ConnEvent::Stimulus(StimEvent::SweepStored {
                    meas,
                    edit_rev: m.edit_rev,
                }));
            }
            Err(e) => return failed(StimCall::MeasUpdate, &e),
        },
    }
    match client
        .call(Command::SweepRun(ac2_proto::SweepRunArgs {
            lease_token: l.token(),
            meas,
            name: None,
        }))
        .await
        .and_then(|r| expect_body!("sweep.run", r, ReplyBody::Sweep(s) => s))
    {
        Ok(run) => StimEvent::SweepStarted(Box::new(run)),
        Err(e) => failed(StimCall::SweepRun, &e),
    }
}

pub(super) async fn arm(
    client: &Client,
    lease: &mut Option<StimulusLease>,
    settings: GeneratorSettings,
    meas: Option<MeasId>,
    store: Option<Box<Command>>,
) -> StimEvent {
    if let Some(cmd) = store
        && let Err(e) = client.call(*cmd).await
    {
        return failed(StimCall::Arm, &e);
    }
    let l = match held(client, lease).await {
        Ok(l) => l,
        Err(e) => return failed(StimCall::Arm, &e),
    };
    let r = match meas {
        Some(m) => l.arm_meas(m).await,
        None => l.arm(settings).await,
    };
    answer(StimCall::Arm, StimEvent::Armed, r)
}

/// `gen.fire` of `gen` under the held lease, one taken if none is: a generator armed by
/// another client, or under a lease since lost, fires under this one.
async fn fire(client: &Client, lease: &mut Option<StimulusLease>, r#gen: GenRef) -> StimEvent {
    let l = match held(client, lease).await {
        Ok(l) => l,
        Err(e) => return failed(StimCall::Fire, &e),
    };
    let key = match r#gen {
        GenRef::Own => l.own_key(),
        GenRef::Key(k) => k,
    };
    answer(StimCall::Fire, StimEvent::Fired, l.fire_gen(key).await)
}

/// Runs a loopback detection under the lease: the held one, else one taken for it and
/// released after.
pub(super) async fn detect(
    client: &Client,
    lease: &mut Option<StimulusLease>,
    d: crate::stream_dialog::DetectRequest,
) -> Result<LoopbackDetection, String> {
    let taken = if lease.is_none() {
        Some(
            client
                .acquire_lease(OnDrop::StopAndRelease)
                .await
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };
    let token = match (&taken, lease.as_ref()) {
        (Some(l), _) | (None, Some(l)) => l.token(),
        (None, None) => return Err("no stimulus lease".into()),
    };
    let r = client
        .call(Command::StreamDetectLoopback {
            lease_token: token,
            backend: d.backend,
            input_device: d.device,
            output_device: d.output_device,
            output: d.output,
            level: d.level,
        })
        .await
        .and_then(
            |r| expect_body!("stream.detect_loopback", r, ReplyBody::LoopbackDetection(x) => x),
        )
        .map_err(|e| e.to_string());
    if let Some(l) = taken {
        let _ = l.end().await;
    }
    r
}

/// `gen.stop` of generator `key`, else of every generator of the rig: a stop needs no
/// lease, and the lease held stays for the next arm.
pub(super) async fn stop(client: &Client, key: Option<ac2_proto::model::GenKey>) -> StimEvent {
    let which = match key {
        Some(k) => ac2_proto::model::GenWhich::Gens { gens: vec![k] },
        None => ac2_proto::model::GenWhich::All,
    };
    let r = client
        .call(Command::GenStop { which })
        .await
        .map(|r| match r {
            ReplyBody::Generator(g) => Some(Box::new(g)),
            _ => None,
        });
    match r {
        Ok(g) => StimEvent::Stopped(g),
        Err(e) => StimEvent::Failed {
            call: StimCall::Stop,
            why: StimRefusal::of(&e),
            msg: format!("stop: {e}"),
        },
    }
}
