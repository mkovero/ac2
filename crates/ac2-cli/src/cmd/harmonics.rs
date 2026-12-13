//! `ac2 meas harmonics`: a running spectrum's reading of the generator's sine.

use std::time::{Duration, Instant};

use ac2_client::Client;
use ac2_proto::model::{Measurement, State};
use ac2_proto::{FrameData, Stream, Subscription, Topic};
use ac2_scene::format;

use super::{find_meas, rate, state};
use crate::CliError;
use crate::args::MeasRef;
use crate::output::Out;
use crate::watch::{
    self,
    harmonics::{Shown, half_rate, settling},
};

/// Frames without a reading this long after the first: the generator fires no sine.
const NO_SINE_AFTER: Duration = Duration::from_secs(1);

/// The running spectrum `r` names, as it is shown.
fn spectrum<'s>(st: &'s State, r: &MeasRef) -> Result<(&'s Measurement, Shown), CliError> {
    let m = find_meas(st, r)?;
    let Some(shown) = Shown::of(st, m) else {
        return Err(CliError::Usage(format!(
            "{} is not a spectrum: harmonics are read from a spectrum measurement",
            m.config.name
        )));
    };
    if !m.running {
        return Err(CliError::Usage(format!(
            "{} is not running (ac2 meas start {})",
            m.config.name, m.config.name
        )));
    }
    Ok((m, shown))
}

/// `meas harmonics --watch`: the live view, from the first frame on.
pub(crate) async fn watch(
    c: &Client,
    r: &MeasRef,
    until: Option<Instant>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let st = state(c).await?;
    let (m, _) = spectrum(&st, r)?;
    watch::harmonics::harmonics(c, m.id, until, out).await
}

/// `meas harmonics`: the first settled reading of spectrum `r` within `wait`; none by then
/// (still settling, or no current frame) is an error.
pub(crate) async fn once(
    c: &Client,
    r: &MeasRef,
    wait: Duration,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let st = state(c).await?;
    let (m, shown) = spectrum(&st, r)?;
    let topic = Topic::Data {
        meas: m.id,
        stream: Stream::Spec,
    };
    let sub = Subscription::Topic(topic);
    c.subscribe(sub)?;
    let result = async {
        let end = Instant::now() + wait;
        let mut newest = None;
        let mut first: Option<Instant> = None;
        loop {
            if let Some(tf) = c.latest()?.get(&topic).cloned()
                && let FrameData::Spec(f) = &tf.frame.data
            {
                let first = *first.get_or_insert_with(Instant::now);
                // A frame read before the first keepalive has no age and counts as stale:
                // the one printed is read once the daemon's clock is known.
                let done = tf.age.is_some()
                    && match f.meta.harmonics.as_deref() {
                        Some(h) => !settling(h),
                        // Every frame carries the reading while the generator fires a sine.
                        None => first.elapsed() >= NO_SINE_AFTER,
                    };
                newest = Some(tf);
                if done {
                    return Ok((newest, true));
                }
            }
            if Instant::now() >= end {
                return Ok::<_, CliError>((newest, false));
            }
            tokio::time::sleep(Duration::from_millis(100).min(wait)).await;
        }
    }
    .await;
    let _ = c.unsubscribe(sub);
    let waited = format::duration(wait.as_secs_f64());
    let (newest, done) = result?;
    let Some(tf) = newest.clone().filter(|_| done) else {
        let still = newest.as_ref().is_some_and(|tf| {
            matches!(&tf.frame.data, FrameData::Spec(f)
                if f.meta.harmonics.as_deref().is_some_and(settling))
        });
        return Err(CliError::Usage(if still {
            format!(
                "{} is still settling after {waited}: give it longer with --wait, e.g. --wait 60s",
                shown.name
            )
        } else {
            // No frame, or none yet known to be current (no keepalive gave its age), or
            // too few frames to tell that the generator fires no sine.
            format!(
                "no reading from {} in {waited}: give it longer with --wait",
                shown.name
            )
        }));
    };
    let top = match tf.frame.stamp.grid_id {
        Some(g) => c.grid(g).await?.centres().last().copied(),
        None => None,
    }
    .unwrap_or_else(|| half_rate(rate(&st)));
    let Some((lines, json)) = watch::harmonics::reading(&shown, &tf, top) else {
        return Ok(());
    };
    out.emit(&json, || lines.join("\n"))?;
    Ok(())
}
