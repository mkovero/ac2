//! The stimulus task: owns the generator lease and runs its ops in order. A stop waits for
//! no answer: it goes out at once, whatever call is unanswered.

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
    /// A stop sent, its answer still to come; `None`: there was nothing to send.
    StopSent(StopSent),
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

pub(super) struct StopSent {
    of: Option<GenRef>,
    sent: Option<Result<SentCall, ClientError>>,
}

/// What an op would have the rig play.
#[derive(Clone, Copy)]
enum Starts {
    /// It arms, changes, fires or runs this generator.
    Gen(GenRef),
    /// A loopback detection's burst, which only a stop of every generator ends.
    Burst,
    Nothing,
}

impl Starts {
    /// A stop of `of` (`None`: of every generator) ends it: what it would start is what the
    /// stop silences.
    fn ended_by(self, of: Option<GenRef>) -> bool {
        match self {
            Self::Gen(g) => of.is_none_or(|of| of == g),
            Self::Burst => of.is_none(),
            Self::Nothing => false,
        }
    }

    /// Ended by a stop, unanswered: a detection's dialog waits for a word of it.
    fn end(self, out: &Out) {
        if matches!(self, Self::Burst) {
            out.send(ConnEvent::LoopbackDetected(Err("stopped".into())));
        }
    }
}

impl StimOp {
    fn starts(&self) -> Starts {
        match self {
            Self::Arm { meas, .. } => Starts::Gen(meas.map_or(GenRef::Own, GenRef::meas)),
            Self::Settings(_) => Starts::Gen(GenRef::Own),
            Self::Fire(r#gen) => Starts::Gen(*r#gen),
            Self::Sweep { meas, .. } | Self::Dynamics { meas, .. } | Self::LevelSteps { meas } => {
                Starts::Gen(GenRef::meas(*meas))
            }
            Self::Detect(_) => Starts::Burst,
            Self::Stop | Self::StopGen(_) | Self::StopSent(_) => Starts::Nothing,
        }
    }

    /// The generator it stops (`Some(None)`: every one of the rig), when it is a stop still
    /// to be sent.
    fn stops(&self) -> Option<Option<GenRef>> {
        match self {
            Self::Stop => Some(None),
            Self::StopGen(r#gen) => Some(Some(*r#gen)),
            _ => None,
        }
    }
}

/// Holds the lease, taken at the first call that needs one and again after a loss. Ops run
/// strictly in order, so a stop can never overtake an arm sent before it; each generator's
/// answer names it.
///
/// A stop never waits behind a call without an answer. Of the generator it stops, a call
/// not yet sent is dropped and one sent is neither awaited nor sent again (sent again after
/// the stop, it would start the sound anew); the stop then follows it on the same
/// connection, which keeps the order.
pub(super) async fn stimulus_task(
    client: Client,
    mut ops: mpsc::UnboundedReceiver<StimOp>,
    out: Out,
) {
    let mut lease: Option<StimulusLease> = None;
    let mut queue: VecDeque<StimOp> = VecDeque::new();
    let mut closed = false;
    let mut check = tokio::time::interval(Duration::from_millis(100));
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let op = match queue.pop_front() {
            Some(op) => op,
            None if closed => break,
            None => tokio::select! {
                op = ops.recv() => match op {
                    Some(op) => op,
                    None => break,
                },
                // Only a held lease can be lost.
                _ = check.tick(), if lease.is_some() => {
                    if let Some(lost) = lease.as_ref().and_then(StimulusLease::lost) {
                        lease = None;
                        let ac2_client::LeaseLost::Refused { msg, .. } = lost;
                        out.send(ConnEvent::Stimulus(StimEvent::Lost(msg)));
                    }
                    continue;
                }
            },
        };
        let own = lease.as_ref().map(StimulusLease::own_key);
        let starts = op.starts();
        let mut ended_by = None;
        {
            let run = perform(&client, &mut lease, op, &out);
            tokio::pin!(run);
            loop {
                tokio::select! {
                    biased;
                    next = ops.recv(), if !closed => {
                        let Some(next) = next else {
                            closed = true;
                            continue;
                        };
                        let Some(of) = next.stops() else {
                            queue.push_back(next);
                            continue;
                        };
                        queue.retain(|q| {
                            let q = q.starts();
                            let ended = q.ended_by(of);
                            if ended {
                                q.end(&out);
                            }
                            !ended
                        });
                        if starts.ended_by(of) {
                            ended_by = Some(of);
                            break;
                        }
                        queue.push_back(StimOp::StopSent(send_stop(&client, of, own)));
                    }
                    ev = &mut run => {
                        out.send(ev);
                        break;
                    }
                }
            }
        }
        if let Some(of) = ended_by {
            starts.end(&out);
            let own = lease.as_ref().map(StimulusLease::own_key);
            queue.push_front(StimOp::StopSent(send_stop(&client, of, own)));
        }
    }
    if let Some(l) = lease.take() {
        let _ = l.end().await;
    }
}

/// One op done, and what the app is told of it.
async fn perform(
    client: &Client,
    lease: &mut Option<StimulusLease>,
    op: StimOp,
    out: &Out,
) -> ConnEvent {
    let (r#gen, ev) = match op {
        StimOp::Arm {
            settings,
            meas,
            store,
        } => (
            meas.map_or(GenRef::Own, GenRef::meas),
            arm(client, lease, settings, meas, store, out).await,
        ),
        StimOp::Settings(settings) => (
            GenRef::Own,
            answer(
                StimCall::Set,
                StimEvent::Set,
                match &lease {
                    Some(l) => l.settings(settings).await,
                    None => Err(no_lease()),
                },
            ),
        ),
        StimOp::Fire(r#gen) => (r#gen, fire(client, lease, r#gen).await),
        StimOp::Stop => return send_stop(client, None, None).answer().await,
        StimOp::StopGen(r#gen) => {
            let own = lease.as_ref().map(StimulusLease::own_key);
            return send_stop(client, Some(r#gen), own).answer().await;
        }
        StimOp::StopSent(stop) => return stop.answer().await,
        StimOp::Sweep { meas, base, update } => {
            let l = held(client, lease).await;
            (
                GenRef::meas(meas),
                sweep(client, l, meas, base, update, out).await,
            )
        }
        StimOp::Dynamics { meas, rests_from } => {
            let ev = match held(client, lease).await {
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
                Err(e) => unsent(StimCall::DynamicsRun, &e),
            };
            (GenRef::meas(meas), ev)
        }
        StimOp::LevelSteps { meas } => {
            let ev = match held(client, lease).await {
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
                Err(e) => unsent(StimCall::LevelStepsRun, &e),
            };
            (GenRef::meas(meas), ev)
        }
        StimOp::Detect(d) => {
            return ConnEvent::LoopbackDetected(detect(client, lease, d).await);
        }
    };
    ConnEvent::StimFor { r#gen, ev }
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

/// `call` was not sent, for want of a lease (`e`): nothing it asks for can have happened.
fn unsent(call: StimCall, e: &ClientError) -> StimEvent {
    let why = match StimRefusal::of(e) {
        StimRefusal::NoAnswer => StimRefusal::Other,
        why => why,
    };
    StimEvent::Failed {
        call,
        why,
        msg: e.to_string(),
    }
}

/// `call` refused or unanswered with `e`, its typed refusal kept.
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
        Err(e) => return unsent(StimCall::SweepRun, &e),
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
    out: &Out,
) -> StimEvent {
    if let Some(cmd) = store {
        match client.call(*cmd).await {
            // Said before the arm's answer: the run is sent on this rev, which the mirror
            // may not show yet.
            Ok(ReplyBody::Measurement(m))
                if matches!(m.config.kind, ac2_proto::model::MeasKind::Sweep { .. }) =>
            {
                out.send(ConnEvent::Stimulus(StimEvent::SweepStored {
                    meas: m.id,
                    edit_rev: m.edit_rev,
                }));
            }
            Ok(_) => {}
            Err(e) => return unsent(StimCall::Arm, &e),
        }
    }
    let l = match held(client, lease).await {
        Ok(l) => l,
        Err(e) => return unsent(StimCall::Arm, &e),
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
        Err(e) => return unsent(StimCall::Fire, &e),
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

/// Sends `gen.stop` of generator `of` (`own`: this client's own one's key), else of every
/// generator of the rig, awaiting nothing: a stop needs no lease, and the lease held stays
/// for the next arm.
fn send_stop(
    client: &Client,
    of: Option<GenRef>,
    own: Option<ac2_proto::model::GenKey>,
) -> StopSent {
    use ac2_proto::model::GenWhich;
    let one = |k| GenWhich::Gens { gens: vec![k] };
    let which = match of {
        None => Some(GenWhich::All),
        Some(GenRef::Key(k)) => Some(one(k)),
        // No lease, so no generator of its own to stop.
        Some(GenRef::Own) => own.map(one),
    };
    StopSent {
        of,
        sent: which.map(|which| client.send_warned(Command::GenStop { which })),
    }
}

impl StopSent {
    /// The daemon's answer to it, as the app is told.
    async fn answer(self) -> ConnEvent {
        let r = match self.sent {
            None => Ok(None),
            Some(Err(e)) => Err(e),
            Some(Ok(sent)) => sent.reply().await.map(|(r, _)| match r {
                ReplyBody::Generator(g) => Some(Box::new(g)),
                _ => None,
            }),
        };
        let ev = match r {
            Ok(g) => StimEvent::Stopped(g),
            Err(e) => StimEvent::Failed {
                call: StimCall::Stop,
                why: StimRefusal::of(&e),
                msg: format!("stop: {e}"),
            },
        };
        match self.of {
            Some(r#gen) => ConnEvent::StimFor { r#gen, ev },
            None => ConnEvent::Stimulus(ev),
        }
    }
}
