//! The stimulus task: owns the generator lease and runs its ops in order.

use super::*;

pub(super) enum StimOp {
    Arm {
        settings: GeneratorSettings,
        meas: Option<MeasId>,
    },
    Settings(GeneratorSettings),
    Fire,
    Stop,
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
}

/// Owns the lease. Ops run strictly in order, so a stop can never overtake an arm.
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
                let ev = match op {
                    StimOp::Arm { settings, meas } => arm(&client, &mut lease, settings, meas).await,
                    StimOp::Settings(settings) => answer(StimCall::Set, StimEvent::Set, match &lease {
                        Some(l) => l.settings(settings).await,
                        None => Err(no_lease()),
                    }),
                    StimOp::Fire => answer(StimCall::Fire, StimEvent::Fired, match &lease {
                        Some(l) => l.fire().await,
                        None => Err(no_lease()),
                    }),
                    StimOp::Stop => stop(&client, &mut lease).await,
                    StimOp::Sweep { meas, base, update } => sweep(&client, lease.as_ref(), meas, base, update, &out).await,
                    StimOp::Dynamics { meas, rests_from } => match &lease {
                        Some(l) => match client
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
                        None => failed(StimCall::DynamicsRun, &no_lease()),
                    },
                    StimOp::Detect(d) => {
                        let r = detect(&client, &mut lease, d).await;
                        out.send(ConnEvent::LoopbackDetected(r));
                        continue;
                    }
                };
                out.send(ConnEvent::Stimulus(ev));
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
    lease: Option<&StimulusLease>,
    meas: MeasId,
    base: Rev,
    update: Option<Box<ac2_proto::model::MeasConfig>>,
    out: &Out,
) -> StimEvent {
    let Some(l) = lease else {
        return failed(StimCall::SweepRun, &no_lease());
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
) -> StimEvent {
    if lease.is_none() {
        match client.acquire_lease(OnDrop::StopAndRelease).await {
            Ok(l) => *lease = Some(l),
            Err(e) => return failed(StimCall::Arm, &e),
        }
    }
    let r = match lease.as_ref() {
        Some(l) => arm_alone(client, l, settings, meas).await,
        None => Err(no_lease()),
    };
    answer(StimCall::Arm, StimEvent::Armed, r)
}

/// The arm of measurement `meas`'s generator, else of this lease's own playing `settings`.
/// The app arms one generator at a time: its previous one, under another key, is stopped
/// first, so the bar's one generator is the only one this app leaves armed.
async fn arm_alone(
    client: &Client,
    l: &StimulusLease,
    settings: GeneratorSettings,
    meas: Option<MeasId>,
) -> Result<ac2_proto::model::Generator, ClientError> {
    let key = meas.map_or_else(
        || l.own_key(),
        |meas| ac2_proto::model::GenKey::Meas { meas },
    );
    if let Some(previous) = l.armed().filter(|k| *k != key) {
        client
            .call(Command::GenStop {
                which: ac2_proto::model::GenWhich::Gens {
                    gens: vec![previous],
                },
            })
            .await?;
    }
    match meas {
        Some(m) => l.arm_meas(m).await,
        None => l.arm(settings).await,
    }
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

/// How a stop reaches the daemon.
#[derive(Debug, PartialEq, Eq)]
enum StopVia {
    /// Our lease still holds: ending it stops and releases our stimulus.
    Lease,
    /// Our lease was taken over: ending it stops nothing, yet the operator asked for silence,
    /// so the universal stop follows.
    LeaseThenUniversal,
    /// No lease here: the universal stop silences whoever plays.
    Universal,
}

fn stop_via(lease_lost: Option<bool>) -> StopVia {
    match lease_lost {
        Some(false) => StopVia::Lease,
        Some(true) => StopVia::LeaseThenUniversal,
        None => StopVia::Universal,
    }
}

pub(super) async fn stop(client: &Client, lease: &mut Option<StimulusLease>) -> StimEvent {
    let l = lease.take();
    let via = stop_via(l.as_ref().map(|l| l.lost().is_some()));
    let universal = || async {
        client
            .call(Command::GenStop {
                which: ac2_proto::model::GenWhich::All,
            })
            .await
            .map(|r| match r {
                ReplyBody::Generator(g) => Some(g.rev),
                _ => None,
            })
    };
    let r = match (via, l) {
        (StopVia::Lease, Some(l)) => l.end_at().await,
        (StopVia::LeaseThenUniversal, Some(l)) => {
            let _ = l.end_at().await;
            universal().await
        }
        _ => universal().await,
    };
    match r {
        Ok(rev) => StimEvent::Stopped(rev),
        Err(e) => StimEvent::Failed {
            call: StimCall::Stop,
            why: StimRefusal::of(&e),
            msg: format!("stop: {e}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_always_reaches_the_daemon() {
        assert_eq!(stop_via(Some(false)), StopVia::Lease);
        assert_eq!(stop_via(Some(true)), StopVia::LeaseThenUniversal);
        assert_eq!(stop_via(None), StopVia::Universal);
    }
}
