//! `trace capture`: a measurement's live result stored as a trace, optionally once its
//! average is full.
//!
//! Only a transfer function's frame states how full its average is (`TfMeta::filled`,
//! `TfMeta::settling`); a spectrum or RTA frame carries no such figure, so a wait for one
//! would be a guess and is refused. The fill is read from the frames this client receives,
//! not from the capture reply, which does not carry it: the captured frame's fill lies
//! between the newest frame held before the capture and the first frame after the reply,
//! since one average only fills up (a restart, after a configuration change or a
//! discontinuity, empties it, and is seen as a fall between the two).

use std::io::IsTerminal;
use std::time::{Duration, Instant};

use ac2_client::{Client, Latest, expect_body};
use ac2_proto::frame::OperandStatus;
use ac2_proto::model::*;
use ac2_proto::units::Rev;
use ac2_proto::{Command, FrameData, ReplyBody, Stream, Subscription, Topic};

use super::find_meas;
use crate::CliError;
use crate::args::MeasRef;
use crate::output::{self, Out};

/// How long the first frame of a running transfer function is waited for before a plain
/// capture goes ahead without a fill to report: a few frame intervals.
const FIRST_FRAME: Duration = Duration::from_secs(2);
/// How long a frame newer than the one held at the reply is waited for.
const NEXT_FRAME: Duration = Duration::from_secs(1);
/// Progress lines on a terminal at most this often.
const PROGRESS_EVERY: Duration = Duration::from_secs(1);

/// What one transfer-function frame says about its average.
#[derive(Clone, Copy, Debug)]
struct Fill {
    seq: u64,
    filled: f32,
    /// Some frequencies are still filling.
    settling: bool,
    /// A fault refuses blocks, so the average does not grow.
    refused: bool,
    /// Computed under the measurement's current configuration.
    current: bool,
}

impl Fill {
    fn full(self) -> bool {
        self.filled >= 1.0 && !self.settling && !self.refused && self.current
    }
}

/// Whether `k` publishes a transfer-function frame, the only one with a fill figure.
fn publishes_tf(k: &MeasKind) -> bool {
    match k {
        MeasKind::Transfer { .. } => true,
        MeasKind::Math { config } => config.domain == MathDomain::Transfer,
        _ => false,
    }
}

fn percent(f: f32) -> u32 {
    // Floored: an average one block short must not read 100 %.
    (f.clamp(0.0, 1.0) * 100.0).floor() as u32
}

/// The newest transfer-function frame of `topic` held in `l`.
fn fill_of(l: &Latest, topic: &Topic, rev: Rev) -> Option<Fill> {
    let tf = l.get(topic)?;
    let FrameData::Tf(f) = &tf.frame.data else {
        return None;
    };
    Some(Fill {
        seq: tf.frame.stamp.seq,
        filled: f.meta.filled,
        settling: f.meta.settling.is_some(),
        refused: tf.frame.stamp.protection.0 & OperandStatus::REFUSING.0 != 0,
        current: tf.frame.stamp.config_rev >= rev,
    })
}

/// Drains frames until `done` holds for the newest one or `limit` passes; the newest seen.
async fn wait_until(
    c: &Client,
    l: &mut Latest,
    topic: &Topic,
    rev: Rev,
    limit: Duration,
    mut done: impl FnMut(Fill) -> bool,
    mut tick: impl FnMut(Option<Fill>),
) -> Result<Option<Fill>, CliError> {
    let end = Instant::now() + limit;
    loop {
        c.latest_into(l)?;
        let f = fill_of(l, topic, rev);
        if f.is_some_and(&mut done) {
            return Ok(f);
        }
        tick(f);
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(f);
        }
        // Also wakes on the daemon's keepalive, so a timeout is met within about a second
        // even while no frame comes; the bound makes it exact.
        let _ = tokio::time::timeout(left.min(PROGRESS_EVERY), c.data_changed()).await;
    }
}

pub(crate) async fn capture(
    c: &Client,
    s: &State,
    meas: &MeasRef,
    name: &str,
    slot: Option<u8>,
    settle: Option<Duration>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let m = find_meas(s, meas)?.clone();
    let tf = publishes_tf(&m.config.kind);
    if settle.is_some() {
        if !tf {
            return Err(CliError::Usage(format!(
                "{} is a {}, whose frames report no fill of their average; --settle needs a \
                 transfer function",
                m.config.name,
                ac2_scene::meas_list::kind_name(&m.config.kind)
            )));
        }
        if !m.running {
            return Err(CliError::Usage(format!(
                "{} is not running, so its average never fills (ac2 meas start)",
                m.config.name
            )));
        }
    }
    let watch = tf && m.running;
    let topic = Topic::Data {
        meas: m.id,
        stream: Stream::Tf,
    };
    if watch {
        c.subscribe(Subscription::Topic(topic))?;
    }
    let r = capture_watched(c, &m, &topic, watch, name, slot, settle, out).await;
    if watch {
        let _ = c.unsubscribe(Subscription::Topic(topic));
    }
    r
}

#[allow(clippy::too_many_arguments)]
async fn capture_watched(
    c: &Client,
    m: &Measurement,
    topic: &Topic,
    watch: bool,
    name: &str,
    slot: Option<u8>,
    settle: Option<Duration>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let mut l = Latest::default();
    let rev = m.config_rev;
    let before = match (watch, settle) {
        (false, _) => None,
        (true, None) => wait_until(c, &mut l, topic, rev, FIRST_FRAME, |_| true, |_| ()).await?,
        (true, Some(limit)) => {
            let started = Instant::now();
            let tty = std::io::stderr().is_terminal();
            let mut said = None::<Instant>;
            let notices = out.notices.clone();
            let f = wait_until(c, &mut l, topic, rev, limit, Fill::full, |f| {
                if !tty || said.is_some_and(|t| t.elapsed() < PROGRESS_EVERY) {
                    return;
                }
                said = Some(Instant::now());
                notices.say(progress(f, started.elapsed()));
            })
            .await?;
            if !f.is_some_and(Fill::full) {
                return Err(CliError::Usage(format!(
                    "{}; not captured",
                    progress(f, started.elapsed())
                )));
            }
            f
        }
    };
    let r = c
        .call(Command::TraceCapture {
            meas: m.id,
            name: name.to_owned(),
            slot,
        })
        .await?;
    let t = expect_body!("trace.capture", r, ReplyBody::Trace(t) => t)?;
    let after = match before {
        Some(b) => wait_until(c, &mut l, topic, rev, NEXT_FRAME, |f| f.seq > b.seq, |_| ()).await?,
        None => None,
    };
    let span = before.map(|b| bracket(b, after));
    let mut doc = serde_json::to_value(&t).map_err(std::io::Error::other)?;
    if let (Some(o), Some((lo, hi))) = (doc.as_object_mut(), span) {
        o.insert("filled".into(), lo.into());
        o.insert("filled_max".into(), hi.into());
    }
    out.emit(&doc, || {
        let mut text = output::traces(std::slice::from_ref(&t));
        if let Some(line) = span.and_then(|s| fill_line(&t.edit.name, s)) {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&line);
        }
        text
    })?;
    Ok(())
}

/// The captured frame's fill as a span: from the frame before the capture to the first
/// after the reply. A fall between them means the average restarted, and the captured
/// frame may be anywhere from empty to the earlier fill.
fn bracket(before: Fill, after: Option<Fill>) -> (f64, f64) {
    let lo = f64::from(before.filled.clamp(0.0, 1.0));
    match after {
        Some(a) if a.filled >= before.filled => (lo, f64::from(a.filled.min(1.0))),
        Some(a) => (f64::from(a.filled.max(0.0)).min(lo), lo),
        None => (lo, lo),
    }
}

/// `captured NAME (average 62 % full)`; `None` once the average was known full.
fn fill_line(name: &str, (lo, hi): (f64, f64)) -> Option<String> {
    if lo >= 1.0 {
        return None;
    }
    let (a, b) = (percent(lo as f32), percent(hi as f32));
    Some(if a == b {
        format!("captured {name} (average {a} % full)")
    } else {
        format!("captured {name} (average {a}–{b} % full)")
    })
}

/// `average 62 % full after 30 s` and what holds it back.
fn progress(f: Option<Fill>, waited: Duration) -> String {
    let secs = waited.as_secs_f64();
    let secs = if secs < 10.0 {
        format!("{secs:.1}")
    } else {
        format!("{secs:.0}")
    };
    let Some(f) = f else {
        return format!("no frame after {secs} s");
    };
    let why = if f.refused {
        " (a fault refuses its blocks)"
    } else if !f.current {
        " (computed under an older configuration)"
    } else if f.filled >= 1.0 && f.settling {
        " (low frequencies still settling)"
    } else {
        ""
    };
    format!("average {} % full after {secs} s{why}", percent(f.filled))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(seq: u64, filled: f32) -> Fill {
        Fill {
            seq,
            filled,
            settling: filled < 1.0,
            refused: false,
            current: true,
        }
    }

    #[test]
    fn full_needs_every_stage_and_no_fault() {
        assert!(fill(1, 1.0).full());
        assert!(!fill(1, 0.99).full());
        let mut f = fill(1, 1.0);
        f.refused = true;
        assert!(!f.full());
    }

    #[test]
    fn the_fill_line_brackets_the_capture() {
        assert_eq!(fill_line("a", bracket(fill(1, 1.0), None)), None);
        assert_eq!(
            fill_line("a", bracket(fill(1, 0.625), Some(fill(2, 0.625)))).as_deref(),
            Some("captured a (average 62 % full)")
        );
        assert_eq!(
            fill_line("a", bracket(fill(1, 0.5), Some(fill(2, 0.75)))).as_deref(),
            Some("captured a (average 50–75 % full)")
        );
        // A restart between the two frames: anywhere from the later to the earlier fill.
        assert_eq!(
            bracket(fill(1, 0.8), Some(fill(2, 0.1))),
            (0.1f32 as f64, 0.8f32 as f64)
        );
    }

    #[test]
    fn progress_names_what_holds_it() {
        assert_eq!(
            progress(Some(fill(1, 0.62)), Duration::from_secs(30)),
            "average 62 % full after 30 s"
        );
        assert_eq!(
            progress(None, Duration::from_millis(200)),
            "no frame after 0.2 s"
        );
    }
}
