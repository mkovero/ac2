//! `ac2 tf run`: one settled transfer capture in one command. The measurement's stimulus
//! is fired under a lease of this process, the first arrival found and inserted, the
//! average waited for until full (counted from the insert: only frames computed under the
//! inserted delay count, and the fire restarted the averages), the result captured, and the
//! stimulus faded out and released again whatever happened in between.

use std::io::IsTerminal;
use std::time::{Duration, Instant};

use ac2_client::{Client, Latest, LeaseLost, expect_body};
use ac2_proto::model::{
    DelayFinding, DelayOutcome, DelayPick, GenKey, MeasKind, Measurement, NoEstimateReason, State,
};
use ac2_proto::units::Rev;
use ac2_proto::{Command, DelayFindArgs, DelayInsertArgs, ReplyBody, Stream, Subscription, Topic};
use ac2_scene::across::{self, Across};
use ac2_scene::finding as sf;
use serde_json::json;

use super::capture::{Fill, PROGRESS_EVERY, Want, progress, wait_until};
use super::delay::{band, delay_call, finding_text, transfer};
use super::gen_::{Held, ended_view, fire_meas, say, stim_text};
use super::{connect, rate, state};
use crate::CliError;
use crate::args::{Cli, TfCmd, TfRunArgs};
use crate::output::Out;
use crate::watch::quit_signal;

/// `tf …`.
pub(crate) async fn run(cli: &Cli, cmd: &TfCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    match cmd {
        TfCmd::Run(a) => tf_run(cli, a, out).await,
    }
}

async fn tf_run(cli: &Cli, a: &TfRunArgs, out: &mut Out<'_>) -> Result<(), CliError> {
    let limit = a.timeout.0.0;
    if !(limit > 0.0 && limit.is_finite()) {
        return Err(CliError::Usage(
            "--timeout needs a duration above zero".into(),
        ));
    }
    let limit = Duration::from_secs_f64(limit);
    // The hold learns of a stop from another client only from the mirrored state.
    let c = connect(cli, true).await?;
    // In place before the fire: a SIGTERM during it still stops cleanly.
    let quit = tokio::spawn(quit_signal());
    measure(&c, a, limit, out, async {
        let _ = quit.await;
    })
    .await
}

/// `tf run` on `c` until done or until `quit` resolves (the process's signals).
async fn measure(
    c: &Client,
    a: &TfRunArgs,
    limit: Duration,
    out: &mut Out<'_>,
    quit: impl std::future::Future<Output = ()>,
) -> Result<(), CliError> {
    let st = state(c).await?;
    let m = transfer(&st, &a.meas)?.clone();
    if m.config.stimulus.is_none() {
        let n = &m.config.name;
        return Err(CliError::Usage(format!(
            "{n} has no stimulus: ac2 meas set \"{n}\" --stim pink --stim-level … --stim-out …"
        )));
    }
    let Held {
        mut lease,
        key,
        fired,
    } = fire_meas(c, m.id, &out.notices.clone()).await?;
    say(
        out,
        false,
        "armed",
        &format!("ARMED   {}", stim_text(&st, m.id, &m.config.name)),
        json!({ "meas": m.id, "client_id": c.client_id() }),
    );
    say(
        out,
        false,
        "firing",
        "FIRING",
        json!({ "meas": m.id, "generator": fired.gen_of(key) }),
    );
    let start = !m.running;
    let view = c.watch();
    let outcome = tokio::select! {
        _ = quit => Err(CliError::Refused("stopped by a signal; nothing captured".into())),
        lost = lease.wait_lost() => {
            let LeaseLost::Refused { msg, .. } = &lost;
            Err(CliError::Refused(format!("stimulus lease lost: {msg}; nothing captured")))
        }
        e = stopped_elsewhere(view, key, fired.rev) => Err(e),
        silent = c.await_dead() => Err(crate::watch::dead(c, silent)),
        r = steps(c, &m, a, start, limit, out) => r,
    };
    let lost = lease.lost().is_some();
    let end = lease.end().await;
    if start {
        let _ = c.call(Command::MeasStop { meas: m.id }).await;
    }
    if !lost {
        say(
            out,
            false,
            "stopped",
            "stopped: output faded out, disarmed, lease released",
            json!({}),
        );
    }
    outcome?;
    end.map_err(CliError::from)
}

/// Resolves once generator `key`, fired at generator revision `fired`, no longer fires: a
/// `gen stop` from another client, a chip in the app, the daemon's own stop.
async fn stopped_elsewhere(
    mut view: tokio::sync::watch::Receiver<std::sync::Arc<ac2_client::MirrorView>>,
    key: GenKey,
    fired: Rev,
) -> CliError {
    loop {
        if view.changed().await.is_err() {
            return CliError::NotRunning("the connection to the daemon closed".into());
        }
        if let Some(ended) = ended_view(&mut view, key, fired) {
            return match ended {
                Ok(_) => CliError::Refused(
                    "the stimulus was stopped (`gen stop`); nothing captured".into(),
                ),
                Err(e) => e,
            };
        }
    }
}

/// Start (when stopped), find and insert the first arrival, wait until settled, capture.
async fn steps(
    c: &Client,
    m: &Measurement,
    a: &TfRunArgs,
    start: bool,
    limit: Duration,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    if start {
        c.call(Command::MeasStart { meas: m.id }).await?;
    }
    let f = find(c, m, a, limit).await?;
    if !matches!(f.outcome, DelayOutcome::Accepted { .. }) {
        let rate = rate(&state(c).await?);
        say(
            out,
            false,
            "delay",
            &finding_text(&f, rate),
            json!({ "finding": f, "inserted": null }),
        );
        return Err(CliError::Refused(
            "the delay finder accepted no arrival; nothing captured".into(),
        ));
    }
    let d = delay_call(
        c,
        Command::DelayInsert(DelayInsertArgs {
            meas: m.id,
            pick: DelayPick::FirstArrival,
        }),
    )
    .await?;
    say(
        out,
        false,
        "delay",
        &format!(
            "delay   {} inserted ({}, {})",
            ac2_scene::format::delay(d.applied.0),
            sf::outcome_text(&f.outcome),
            sf::confidence_text(&f.confidence)
        ),
        json!({ "finding": f, "inserted": d }),
    );
    let topic = Topic::Data {
        meas: m.id,
        stream: Stream::Tf,
    };
    c.subscribe(Subscription::Topic(topic))?;
    let r = settle_and_capture(c, m, a, topic, limit, out).await;
    let _ = c.unsubscribe(Subscription::Topic(topic));
    r
}

/// How often the finder is asked again while it has too little audio since the fire.
const FIND_AGAIN: Duration = Duration::from_millis(250);

/// The finder's result once it has read the audio its band needs: the finder answers *not
/// enough audio yet* until a band's observation has played since the fire, so it is asked
/// again until then (within `limit`); any other finding is the answer. A measurement that ran
/// before the fire also names its silent reference beside *not enough audio yet*: the
/// reference was silent until the fire, and the audio that would show it carries the
/// stimulus has not been read yet, so that is waited out too.
async fn find(
    c: &Client,
    m: &Measurement,
    a: &TfRunArgs,
    limit: Duration,
) -> Result<DelayFinding, CliError> {
    let end = Instant::now() + limit;
    loop {
        let r = c
            .call(Command::DelayFind(DelayFindArgs {
                meas: m.id,
                band: band(a.band),
                observation: None,
            }))
            .await?;
        let f = expect_body!("delay.find", r, ReplyBody::DelayFinding(f) => f)?;
        let short = f.no_estimate().is_some_and(|rs| {
            matches!(
                rs,
                [NoEstimateReason::ObservationTooShort]
                    | [
                        NoEstimateReason::NoReference,
                        NoEstimateReason::ObservationTooShort
                    ]
            )
        });
        if !short || Instant::now() + FIND_AGAIN > end {
            return Ok(f);
        }
        tokio::time::sleep(FIND_AGAIN).await;
    }
}

async fn settle_and_capture(
    c: &Client,
    m: &Measurement,
    a: &TfRunArgs,
    topic: Topic,
    limit: Duration,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    // Taken after the insert: only frames computed under the inserted delay count.
    let st = c.snapshot().await?.state;
    let snap = Want::of(&st, m.id)
        .ok_or_else(|| CliError::NotFound(format!("{} is no longer listed", m.config.name)))?;
    let silent = |f: Fill| f.known() && f.no_reference;
    let started = Instant::now();
    let tty = std::io::stderr().is_terminal();
    let mut said = None::<Instant>;
    let notices = out.notices.clone();
    let mut l = Latest::default();
    let f = wait_until(
        c,
        &mut l,
        &topic,
        snap,
        m.id,
        limit,
        |f| f.full() || silent(f),
        |f| {
            if !tty || said.is_some_and(|t| t.elapsed() < PROGRESS_EVERY) {
                return;
            }
            said = Some(Instant::now());
            notices.say(progress(f, started.elapsed()));
        },
    )
    .await?;
    let waited = started.elapsed();
    if f.is_some_and(silent) {
        return Err(CliError::Usage(format!(
            "reference silent after {}: the stimulus does not reach the reference input; \
             not captured",
            seconds(waited)
        )));
    }
    let Some(f) = f.filter(|f| f.full()) else {
        let st = c.snapshot().await?.state;
        let across = across_words(&st, m)
            .map(|w| format!(" · {w}"))
            .unwrap_or_default();
        return Err(CliError::Usage(format!(
            "{}{across}; not captured",
            progress(f, waited)
        )));
    };
    say(
        out,
        false,
        "settled",
        &format!("settled after {}: average full", seconds(waited)),
        json!({ "filled": f.filled, "after_s": waited.as_secs_f64() }),
    );
    let r = c
        .call(Command::TraceCapture {
            meas: m.id,
            name: a.name.clone(),
            slot: a.slot,
        })
        .await?;
    let t = expect_body!("trace.capture", r, ReplyBody::Trace(t) => t)?;
    say(
        out,
        false,
        "stored",
        &format!(
            "stored  trace {} \"{}\" under {}",
            t.id.0, t.edit.name, m.config.name
        ),
        json!({ "trace": t }),
    );
    Ok(())
}

/// `26 s`, `3.5 s`.
fn seconds(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 10.0 {
        format!("{s:.1} s")
    } else {
        format!("{s:.0} s")
    }
}

/// Why a measurement across another rig does not run now, when either input of `m` is that
/// rig's: *pupu: measure across: wait · its clock being measured*.
fn across_words(st: &State, m: &Measurement) -> Option<String> {
    let MeasKind::Transfer { config } = &m.config.kind else {
        return None;
    };
    let remote = &st.stream.open.as_ref()?.config.remote_inputs;
    let input = remote.iter().find(|r| {
        let ch = r.stream_channel();
        ch == config.measurement_input || ch == config.reference_input
    })?;
    let answer = across::measure_across(&st.remote, input.rig, remote)?;
    (answer != Across::Yes).then(|| format!("{}: {}", input.rig_name, across::across_text(&answer)))
}

#[cfg(test)]
mod tests;
