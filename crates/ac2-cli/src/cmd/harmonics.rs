//! `ac2 meas harmonics`: a running spectrum's reading of the generator's sine.

use std::time::{Duration, Instant};

use ac2_client::Client;
use ac2_proto::model::MeasKind;
use ac2_proto::{FrameData, Stream, Subscription, Topic};
use ac2_scene::remote_inputs::StreamInputNames;

use super::{find_meas, rate, state};
use crate::CliError;
use crate::args::MeasRef;
use crate::output::Out;
use crate::watch::{self, harmonics::Shown};

/// How long a reading may take: the first frame, then the sine's harmonics and THD+N
/// settled (the fit needs the longest window filled with a steady sine).
const WAIT: Duration = Duration::from_secs(10);

/// Frames without a reading this long after the first: the generator fires no sine.
const NO_SINE_AFTER: Duration = Duration::from_secs(1);

/// The newest reading of spectrum `r`, or with `live` each new one until quit.
pub(crate) async fn harmonics(
    c: &Client,
    r: &MeasRef,
    live: bool,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let st = state(c).await?;
    let m = find_meas(&st, r)?;
    let MeasKind::Spectrum { config } = &m.config.kind else {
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
    let mut shown = Shown {
        meas: m.id,
        name: m.config.name.clone(),
        input: StreamInputNames::of(&st).name(config.input),
        top: None,
    };
    let topic = Topic::Data {
        meas: m.id,
        stream: Stream::Spec,
    };
    let sub = Subscription::Topic(topic);
    c.subscribe(sub)?;
    let result = async {
        let end = Instant::now() + WAIT;
        let mut newest = None;
        let mut first: Option<Instant> = None;
        while Instant::now() < end {
            if let Some(tf) = c.latest()?.get(&topic).cloned()
                && let FrameData::Spec(f) = &tf.frame.data
            {
                if shown.top.is_none()
                    && let Some(g) = tf.frame.stamp.grid_id
                {
                    let top = c.grid(g).await?.centres().last().copied();
                    shown.top = top.map(|hz| (g, hz));
                }
                let first = *first.get_or_insert_with(Instant::now);
                // A frame read before the first keepalive has no age and counts as stale:
                // the one printed is read once the daemon's clock is known.
                let done = tf.age.is_some()
                    && (live
                        || match f.meta.harmonics.as_deref() {
                            Some(h) => !watch::harmonics::settling(h),
                            // Every frame carries the reading while the generator fires a sine.
                            None => first.elapsed() >= NO_SINE_AFTER,
                        });
                newest = Some(tf);
                if done {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok::<_, CliError>(newest)
    }
    .await;
    let _ = c.unsubscribe(sub);
    let Some(tf) = result? else {
        return Err(CliError::Usage(format!(
            "no frame from {} in {} s",
            shown.name,
            WAIT.as_secs()
        )));
    };
    if live {
        return watch::harmonics::harmonics(c, &shown, out).await;
    }
    let Some((lines, json)) = watch::harmonics::reading(&shown, &tf, rate(&st)) else {
        return Ok(());
    };
    out.emit(&json, || lines.join("\n"))?;
    Ok(())
}
