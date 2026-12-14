//! `trace capture`: a measurement's live result stored as a trace, optionally once its
//! average is full.
//!
//! Only a transfer function's frame states how full its average is (`TfMeta::filled`,
//! `TfMeta::settling`); a spectrum or RTA frame carries no such figure, so a wait for one
//! would be a guess and is refused. The fill is read from the frames this client receives,
//! not from the capture reply, which does not carry it: the captured frame's fill lies
//! between the newest frame held before the capture and the first frame after the reply,
//! since one average only fills up (a restart, after a configuration change or a
//! discontinuity, empties it, and is seen as a fall between the two). A frame counts as
//! evidence only while it is live (not stale or broken) and computed under the
//! measurement's current configuration and delay, as the client's mirror of the state
//! has them at that moment.

use std::io::IsTerminal;
use std::time::{Duration, Instant};

use ac2_client::{Client, Latest, TopicFrame, expect_body};
use ac2_proto::frame::{OperandStatus, ProtectionFlags};
use ac2_proto::model::*;
use ac2_proto::units::{MeasId, Rev};
use ac2_proto::{Command, FrameData, ReplyBody, Stream, Subscription, Topic};
use serde_json::Value;

use super::find_meas;
use crate::CliError;
use crate::args::MeasRef;
use crate::output::{self, Out};

/// How long a first usable frame of a running transfer function is waited for before a
/// plain capture goes ahead with its fill unknown: a few frame intervals.
const FIRST_FRAME: Duration = Duration::from_secs(2);
/// How long a frame newer than the one held at the reply is waited for.
const NEXT_FRAME: Duration = Duration::from_secs(1);
/// Progress lines on a terminal at most this often; also the longest wait between looks.
pub(crate) const PROGRESS_EVERY: Duration = Duration::from_secs(1);
/// The shortest turn of the wait loop: a wake that returns at once (a socket error the
/// next drain reports) must not spin.
const MIN_TURN: Duration = Duration::from_millis(20);

/// What a frame must have been computed under to count: the newer of the measurement's
/// configuration and its delay (a frame's `config_rev` stamp is the newer of the two),
/// and whether an ambiguous arrival waits for the operator's pick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Want {
    rev: Rev,
    awaiting_pick: bool,
}

impl Want {
    pub(crate) fn of(s: &State, m: MeasId) -> Option<Self> {
        let meas = s.measurements.iter().find(|x| x.id == m)?;
        let d = s.delays.iter().find(|d| d.meas == m);
        Some(Self {
            rev: d.map_or(meas.config_rev, |d| d.rev.max(meas.config_rev)),
            awaiting_pick: d.is_some_and(|d| d.awaiting_pick),
        })
    }

    /// From the client's mirror while it is synced, else from `snap` (taken before the
    /// subscription), so an edit made during the wait is seen at the next look.
    fn now(c: &Client, snap: Self, m: MeasId) -> Self {
        let v = c.view();
        v.state
            .as_deref()
            .filter(|_| v.synced())
            .and_then(|s| Self::of(s, m))
            .map_or(snap, |w| Self {
                rev: w.rev.max(snap.rev),
                ..w
            })
    }
}

/// What one transfer-function frame says about its average.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fill {
    seq: u64,
    pub(crate) filled: f32,
    /// Some frequencies are still filling.
    settling: bool,
    /// A fault refuses blocks, so the average does not grow.
    refused: bool,
    /// Of those faults, the reference below its floor: the stimulus does not reach it.
    pub(crate) no_reference: bool,
    /// Computed under the measurement's current configuration and delay.
    current: bool,
    /// No new frame for a while, or deltas lost since: the daemon's frames stopped.
    stale: bool,
    /// An ambiguous arrival waits for the operator's pick, so tracking is paused.
    awaiting_pick: bool,
}

impl Fill {
    fn of(tf: &TopicFrame, want: Want) -> Option<Self> {
        let FrameData::Tf(f) = &tf.frame.data else {
            return None;
        };
        Some(Self {
            seq: tf.frame.stamp.seq,
            filled: f.meta.filled,
            settling: f.meta.settling.is_some(),
            refused: tf.frame.stamp.protection.0 & OperandStatus::REFUSING.0 != 0,
            no_reference: tf.frame.stamp.protection.0 & ProtectionFlags::NO_REFERENCE.0 != 0,
            current: tf.frame.stamp.config_rev >= want.rev,
            stale: tf.stale || tf.broken,
            awaiting_pick: want.awaiting_pick,
        })
    }

    /// The frame is evidence of the average now: live, of the current configuration, with
    /// a fill figure.
    pub(crate) fn known(self) -> bool {
        self.filled.is_finite() && !self.stale && self.current
    }

    pub(crate) fn full(self) -> bool {
        self.known() && self.filled >= 1.0 && !self.settling && !self.refused && !self.awaiting_pick
    }

    /// What keeps the average from counting as full, besides its fill.
    fn hold(self) -> Option<&'static str> {
        if self.stale {
            Some("the daemon's frames stopped")
        } else if !self.filled.is_finite() {
            Some("the frame states no fill")
        } else if !self.current {
            Some("computed under an older configuration")
        } else if self.refused {
            Some("a fault refuses its blocks")
        } else if self.awaiting_pick {
            Some("an ambiguous arrival waits for a pick (ac2 delay)")
        } else if self.filled >= 1.0 && self.settling {
            Some("low frequencies still settling")
        } else {
            None
        }
    }

    /// `62 % full`, `full`; `None` when the frame is no evidence.
    fn figure(self) -> Option<String> {
        if !self.known() {
            None
        } else if self.filled >= 1.0 {
            Some("full".to_owned())
        } else {
            percent(self.filled).map(|p| format!("{p} % full"))
        }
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

/// A fill below 1 in whole percent. Floored and kept below 100: only a frame that counts
/// as full reads full.
fn percent(f: f32) -> Option<u32> {
    f.is_finite()
        .then(|| ((f.clamp(0.0, 1.0) * 100.0).floor() as u32).min(99))
}

/// Drains frames until `done` holds for the newest one or `limit` passes; the newest seen.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn wait_until(
    c: &Client,
    l: &mut Latest,
    topic: &Topic,
    snap: Want,
    m: MeasId,
    limit: Duration,
    mut done: impl FnMut(Fill) -> bool,
    mut tick: impl FnMut(Option<Fill>),
) -> Result<Option<Fill>, CliError> {
    let end = Instant::now() + limit;
    let mut refusal = crate::refused::Refusal::default();
    loop {
        let turn = Instant::now();
        let read = refusal.take(c.latest_into(l))?.is_some();
        let f = l
            .get(topic)
            .and_then(|tf| Fill::of(tf, Want::now(c, snap, m)));
        if f.is_some_and(&mut done) {
            return Ok(f);
        }
        tick(f);
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            // Refused to the end with nothing read meanwhile: that is the answer.
            if !read && let Some(e) = refusal.standing() {
                return Err(e);
            }
            return Ok(f);
        }
        // Also wakes on the daemon's keepalive, so the stale flag and the timeout are seen
        // while no frame comes; the bound makes the timeout exact.
        let _ = tokio::time::timeout(left.min(PROGRESS_EVERY), c.data_changed()).await;
        let spent = turn.elapsed();
        if spent < MIN_TURN {
            tokio::time::sleep(MIN_TURN - spent).await;
        }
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
        // A stopped measurement publishes no frame, so nothing states how full its kept
        // average is; capturing it anyway would claim a settle nobody saw.
        if !m.running {
            return Err(CliError::Usage(format!(
                "{} is not running, so nothing is being averaged and no frame says how full \
                 its kept average is (ac2 meas start, or capture without --settle)",
                m.config.name
            )));
        }
    }
    let topic = Topic::Data {
        meas: m.id,
        stream: Stream::Tf,
    };
    let snap = Want::of(s, m.id).unwrap_or(Want {
        rev: m.config_rev,
        awaiting_pick: false,
    });
    let watch = tf && m.running;
    if watch {
        c.subscribe(Subscription::Topic(topic))?;
    }
    let w = Watch {
        c,
        m: &m,
        topic,
        snap,
    };
    let r = w.capture(tf, watch, name, slot, settle, out).await;
    if watch {
        let _ = c.unsubscribe(Subscription::Topic(topic));
    }
    r
}

struct Watch<'a> {
    c: &'a Client,
    m: &'a Measurement,
    topic: Topic,
    snap: Want,
}

impl Watch<'_> {
    async fn wait(
        &self,
        l: &mut Latest,
        limit: Duration,
        done: impl FnMut(Fill) -> bool,
        tick: impl FnMut(Option<Fill>),
    ) -> Result<Option<Fill>, CliError> {
        wait_until(
            self.c,
            l,
            &self.topic,
            self.snap,
            self.m.id,
            limit,
            done,
            tick,
        )
        .await
    }

    async fn capture(
        &self,
        tf: bool,
        watch: bool,
        name: &str,
        slot: Option<u8>,
        settle: Option<Duration>,
        out: &mut Out<'_>,
    ) -> Result<(), CliError> {
        let mut l = Latest::default();
        // The frame before the capture: one that counts as evidence, or why there is none.
        let before: Result<Fill, Option<Fill>> = match (watch, settle) {
            (false, _) => Err(None),
            (true, None) => {
                let f = self.wait(&mut l, FIRST_FRAME, Fill::known, |_| ()).await?;
                f.filter(|f| f.known()).ok_or(f)
            }
            (true, Some(limit)) => {
                let started = Instant::now();
                let tty = std::io::stderr().is_terminal();
                let mut said = None::<Instant>;
                let notices = out.notices.clone();
                let f = self
                    .wait(&mut l, limit, Fill::full, |f| {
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
                f.ok_or(None)
            }
        };
        let r = self
            .c
            .call(Command::TraceCapture {
                meas: self.m.id,
                name: name.to_owned(),
                slot,
            })
            .await?;
        let t = expect_body!("trace.capture", r, ReplyBody::Trace(t) => t)?;
        let after = match before {
            Ok(b) if !b.full() => self
                .wait(&mut l, NEXT_FRAME, |f| f.seq > b.seq, |_| ())
                .await?
                .filter(|f| f.seq > b.seq && f.known()),
            _ => None,
        };
        let span = Span::of(before, after, watch);
        let mut doc = serde_json::to_value(&t).map_err(std::io::Error::other)?;
        if tf && let Some(o) = doc.as_object_mut() {
            let n = |v: Option<f32>| v.map_or(Value::Null, |v| f64::from(v).into());
            o.insert("filled".into(), n(span.lo));
            o.insert("filled_max".into(), n(span.hi));
            o.insert("full".into(), span.full.into());
        }
        out.emit(&doc, || {
            let mut text = output::traces(std::slice::from_ref(&t));
            if let Some(line) = tf.then(|| span.line(&t.edit.name)).flatten() {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&line);
            }
            text
        })?;
        Ok(())
    }
}

/// What is known of the captured frame's fill.
#[derive(Clone, Debug, PartialEq)]
struct Span {
    /// The least it can have been; `None`: unknown.
    lo: Option<f32>,
    /// The most; `None`: unknown (no usable frame after the capture).
    hi: Option<f32>,
    /// The frame before the capture counted as full.
    full: bool,
    /// `hi` is from a frame that counted as full.
    hi_full: bool,
    /// The average restarted between the two frames.
    restarted: bool,
    /// Why the fill is unknown, or what held a known fill back.
    why: Option<&'static str>,
}

impl Span {
    /// From the frame before the capture (or why there was none usable), the first usable
    /// frame after the reply, and whether frames were watched at all.
    fn of(before: Result<Fill, Option<Fill>>, after: Option<Fill>, watched: bool) -> Self {
        let b = match before {
            Ok(b) => b,
            Err(last) => {
                return Self {
                    lo: None,
                    hi: None,
                    full: false,
                    hi_full: false,
                    restarted: false,
                    why: Some(match last {
                        _ if !watched => "not running, no frame states it",
                        Some(f) => f.hold().unwrap_or("no usable frame"),
                        None => "no frame came",
                    }),
                };
            }
        };
        let lo = b.filled.clamp(0.0, 1.0);
        if b.full() {
            return Self {
                lo: Some(1.0),
                hi: Some(1.0),
                full: true,
                hi_full: true,
                restarted: false,
                why: None,
            };
        }
        let (lo, hi, hi_full, restarted) = match after {
            Some(a) if a.filled >= b.filled => (lo, Some(a.filled.min(1.0)), a.full(), false),
            Some(a) => (a.filled.max(0.0), Some(lo), false, true),
            None => (lo, None, false, false),
        };
        Self {
            lo: Some(lo),
            hi,
            full: false,
            hi_full,
            restarted,
            why: b.hold(),
        }
    }

    /// `captured NAME (average 62 % full)`, `… at least 62 % full`, `… 50–75 % full`, or
    /// what is unknown; `None` once the average was known full.
    fn line(&self, name: &str) -> Option<String> {
        if self.full {
            return None;
        }
        let Some(lo) = self.lo.and_then(percent) else {
            let why = self.why.unwrap_or("no usable frame");
            return Some(format!("captured {name} (how full is unknown: {why})"));
        };
        // `lo` came from a frame that did not count as full, so it never reads 100 %.
        let lo_full = self.lo.is_some_and(|f| f >= 1.0);
        let lo_text = if lo_full {
            "full".to_owned()
        } else {
            format!("{lo} %")
        };
        let hi = self.hi.map(|h| {
            if self.hi_full {
                "100 %".to_owned()
            } else if h >= 1.0 && !self.restarted {
                "full".to_owned()
            } else {
                percent(h).map_or_else(String::new, |p| format!("{p} %"))
            }
        });
        let mut figure = match hi {
            None if lo_full => "full".to_owned(),
            None => format!("at least {lo} % full"),
            Some(h) if h == lo_text || lo_full => format!("{lo_text}{}", full_word(&lo_text)),
            Some(h) if h == "full" => format!("{lo} % to full"),
            Some(h) => format!("{lo}–{} full", h),
        };
        if self.restarted {
            figure.push_str(", it restarted during the capture");
        }
        if let Some(why) = self.why {
            figure.push_str(&format!(", {why}"));
        }
        Some(format!("captured {name} (average {figure})"))
    }
}

fn full_word(t: &str) -> &'static str {
    if t == "full" { "" } else { " full" }
}

/// `average 62 % full after 30 s (what holds it)`, or why no frame counts.
pub(crate) fn progress(f: Option<Fill>, waited: Duration) -> String {
    let secs = waited.as_secs_f64();
    let secs = if secs < 10.0 {
        format!("{secs:.1}")
    } else {
        format!("{secs:.0}")
    };
    let Some(f) = f else {
        return format!("no frame after {secs} s");
    };
    let why = f.hold().map(|w| format!(" ({w})")).unwrap_or_default();
    match f.figure() {
        Some(fig) => format!("average {fig} after {secs} s{why}"),
        None => format!("no usable frame after {secs} s{why}"),
    }
}

#[cfg(test)]
mod tests;
