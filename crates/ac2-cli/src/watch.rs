//! Live terminal views (`--watch`, `spl watch`) and the keyboard used by `gen`.
//!
//! On a terminal: alternate screen, raw mode, redraw at most 10 Hz, q / Esc / Ctrl-C quit.
//! With `--json`: one JSON line per new frame (at most 10 Hz). Otherwise (piped): one text
//! line per new frame. The data socket is drained before every redraw.

use ac2_scene::remote_inputs::StreamInputNames;
use std::io::{IsTerminal, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ac2_client::{Client, Latest, MirrorView, TopicFrame};
use ac2_proto::model::MeasKind;
use ac2_proto::units::MeasId;
use ac2_proto::{FrameData, Stream, Subscription, Topic};
use ac2_scene::format;
use ac2_scene::meas_list::state_text;
use ac2_scene::time::Freshness;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::{cursor, execute, queue, terminal};
use serde_json::json;
use tokio::sync::mpsc;

use crate::CliError;
use crate::cmd::rate;
use crate::output::{self, Out};

mod bands;
pub(crate) mod harmonics;
mod leq;
pub(crate) mod noise;

pub use bands::bands;
pub use leq::leq;

/// Redraw period: 10 Hz.
pub const REDRAW: Duration = Duration::from_millis(100);

/// A key the live views and `gen` react to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// q, Esc, Ctrl-C.
    Quit,
    /// Enter.
    Enter,
}

/// Raw mode (+ alternate screen) for the lifetime of the guard; restored on drop, including
/// on early returns.
pub struct RawTerm {
    alt: bool,
    stop: Arc<AtomicBool>,
}

impl RawTerm {
    /// Enters raw mode and starts a key reader thread.
    pub fn enter(alt: bool) -> std::io::Result<(Self, mpsc::UnboundedReceiver<Key>)> {
        terminal::enable_raw_mode()?;
        if alt {
            execute!(
                std::io::stdout(),
                terminal::EnterAlternateScreen,
                cursor::Hide
            )?;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::unbounded_channel();
        let st = stop.clone();
        std::thread::spawn(move || {
            while !st.load(Ordering::Acquire) {
                match event::poll(Duration::from_millis(50)) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) => return,
                }
                let Ok(Event::Key(k)) = event::read() else {
                    continue;
                };
                if k.kind != KeyEventKind::Press {
                    continue;
                }
                let key = match k.code {
                    KeyCode::Esc | KeyCode::Char('q') => Some(Key::Quit),
                    KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                        Some(Key::Quit)
                    }
                    KeyCode::Enter => Some(Key::Enter),
                    _ => None,
                };
                if let Some(key) = key
                    && tx.send(key).is_err()
                {
                    return;
                }
            }
        });
        Ok((Self { alt, stop }, rx))
    }
}

impl Drop for RawTerm {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if self.alt {
            let _ = execute!(
                std::io::stdout(),
                cursor::Show,
                terminal::LeaveAlternateScreen
            );
        }
        let _ = terminal::disable_raw_mode();
    }
}

/// One rendering of a live view.
pub struct View {
    /// Text lines.
    pub lines: Vec<String>,
    /// JSON line.
    pub json: serde_json::Value,
    /// Changes when there is something new to print in line modes.
    pub key: Vec<u64>,
}

const NOT_RESPONDING: &str = "DAEMON NOT RESPONDING";

/// Resolves when the process is asked to quit: Ctrl-C, and on Unix also SIGTERM and SIGHUP
/// (a closed terminal or SSH session), so a foreground command always gets to clean up
/// (stop its stimulus, delete its own meter) instead of leaving it behind.
pub async fn quit_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut term), Ok(mut hup)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
        ) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
            _ = hup.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn live(
    c: &Client,
    out: &mut Out<'_>,
    subs: &[Subscription],
    render: impl FnMut(&MirrorView, &Latest) -> View,
) -> Result<(), CliError> {
    live_until(c, out, subs, None, render).await
}

async fn live_until(
    c: &Client,
    out: &mut Out<'_>,
    subs: &[Subscription],
    until: Option<Instant>,
    mut render: impl FnMut(&MirrorView, &Latest) -> View,
) -> Result<(), CliError> {
    for s in subs {
        c.subscribe(*s)?;
    }
    let tty = !out.json && std::io::stdout().is_terminal();
    let (term, mut keys) = if tty {
        let (t, k) = RawTerm::enter(true)?;
        (Some(t), k)
    } else {
        (None, mpsc::unbounded_channel().1)
    };
    let mut tick = tokio::time::interval(REDRAW);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_key: Option<Vec<u64>> = None;
    let mut refusal = crate::refused::LiveRefusal::new(ac2_client::DEAD_AFTER);
    let quit = quit_signal();
    tokio::pin!(quit);
    let result = loop {
        tokio::select! {
            _ = &mut quit => break Ok(()),
            k = keys.recv(), if term.is_some() => {
                if matches!(k, Some(Key::Quit) | None) { break Ok(()); }
            }
            silent = c.await_dead() => {
                // A half-open connection would otherwise show STALE values for good.
                break Err(dead(c, silent));
            }
            _ = tick.tick() => {
                if until.is_some_and(|u| Instant::now() >= u) {
                    break Ok(());
                }
                let latest = match refusal.take(c.latest(), Instant::now()) {
                    Ok(Some(l)) => l,
                    Ok(None) => continue,
                    Err(e) => break Err(e),
                };
                let view = render(&c.view(), &latest);
                if tty {
                    let mut w = std::io::stdout();
                    let _ = queue!(w, cursor::MoveTo(0, 0), terminal::Clear(terminal::ClearType::All));
                    let mut text = view.lines.join("\r\n");
                    text.push_str("\r\n\r\nq / Esc / Ctrl-C: quit");
                    let _ = write!(w, "{text}");
                    let _ = w.flush();
                } else if last_key.as_ref() != Some(&view.key) {
                    last_key = Some(view.key.clone());
                    let r = if out.json {
                        out.json_line(&view.json)
                    } else {
                        writeln!(out.w, "{}", view.lines.join("\n")).and_then(|()| out.w.flush())
                    };
                    if let Err(e) = r { break Err(e.into()); }
                }
            }
        }
    };
    drop(term);
    for s in subs {
        let _ = c.unsubscribe(*s);
    }
    result
}

/// The daemon has sent nothing for `silent`, longer than the client's watchdog allows.
pub(crate) fn dead(c: &Client, silent: Duration) -> CliError {
    // A refused data connection is served no keepalive: the daemon said why.
    if let Some(r) = c.data_refused() {
        return ac2_client::ClientError::from(r).into();
    }
    CliError::NotRunning(format!(
        "daemon not responding: no keepalive for {}",
        format::age(silent.as_secs_f64())
    ))
}

/// This machine's wall clock, Unix ns.
pub(crate) fn now_wall() -> ac2_proto::units::WallNs {
    ac2_proto::units::WallNs(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)),
    )
}

/// The frame's age, `STALE` when it is, and why when a frame after it was lost: the values
/// shown are then the last ones received whole, until the keyframe asked for arrives.
fn age_text(tf: &TopicFrame) -> String {
    let a = tf
        .age
        .map_or_else(|| format::NO_VALUE.to_owned(), format::age);
    match (tf.stale, tf.broken) {
        (_, true) => format!("{a} STALE (frame lost, awaiting keyframe)"),
        (true, false) => format!("{a} STALE"),
        (false, false) => a,
    }
}

fn now_secs_key(latest: &Latest, topic: &Topic) -> Vec<u64> {
    latest.get(topic).map_or(vec![0], |t| {
        vec![
            t.frame.stamp.seq,
            u64::from(t.stale),
            u64::from(latest.responding),
        ]
    })
}

/// `spl watch`.
/// `spl watch` of measurement `meas` on (zero-based) `input`.
pub async fn spl(
    c: &Client,
    meas: MeasId,
    input: u16,
    until: Option<Instant>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let topic = Topic::Data {
        meas,
        stream: Stream::Spl,
    };
    live_until(
        c,
        out,
        &[Subscription::Topic(topic)],
        until,
        |view, latest| {
            let mut lines = Vec::new();
            if !latest.responding {
                lines.push(NOT_RESPONDING.to_owned());
            }
            let key = now_secs_key(latest, &topic);
            // The input's mic name, from the mirrored input setup.
            let mic = view.state.as_ref().and_then(|s| {
                s.inputs
                    .iter()
                    .find(|i| i.channel == input)
                    .and_then(|i| i.kind.mic().map(str::to_owned))
            });
            // 1-based, as the operator typed it.
            let input_no = u32::from(input) + 1;
            let input_name = view.state.as_deref().map_or_else(
                || StreamInputNames::new(&[], None).name(input),
                |s| StreamInputNames::of(s).name(input),
            );
            let Some(tf) = latest.get(&topic) else {
                lines.push(format!("waiting for {topic} …"));
                return View {
                    lines,
                    json: json!({ "topic": topic.to_string(), "frame": null }),
                    key,
                };
            };
            let FrameData::Spl(f) = &tf.frame.data else {
                return View {
                    lines,
                    json: json!(null),
                    key,
                };
            };
            let m = &f.meta;
            let name = format!("L{}{}", m.weighting.letter(), m.time_weighting.letter());
            lines.push(format!(
                "{name} {}   Leq {}   Lmax {}   Lmin {}   L{}peak {}",
                format::scaled_level(m.level, m.scale),
                format::level_on(m.leq, m.scale),
                format::level_on(m.lmax, m.scale),
                format::level_on(m.lmin, m.scale),
                m.peak_weighting.letter(),
                format::level_on(m.lpeak, m.scale),
            ));
            lines.push(format!(
                "integrated {}   age {}",
                format::duration(m.duration.0),
                age_text(tf)
            ));
            // Every level above includes the measuring-position correction: said, never
            // left to be guessed.
            if let Some(p) = &m.position {
                lines.push(ac2_scene::leq::position_text(p));
            }
            let offset = view.clock_offset_ns.map_or(0, |o| {
                o.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
            });
            let cal = output::cal_status(m.cal, m.mic_curve, now_wall(), offset);
            let cal = match &mic {
                Some(name) => format!("{name} · {cal}"),
                None => cal,
            };
            let cal = format!("in {input_name} · {cal}");
            lines.push(cal.clone());
            View {
                lines,
                json: json!({
                    "topic": topic.to_string(),
                    "meas": meas.0,
                    "input": input_no,
                    "seq": tf.frame.stamp.seq,
                    "age_s": tf.age,
                    "stale": tf.stale,
                    "broken": tf.broken,
                    "responding": latest.responding,
                    "spl": m,
                    "mic": mic,
                    "cal_text": cal,
                }),
                key,
            }
        },
    )
    .await
}

/// Three-row block digits for the Leq view: `0`–`9`, `.`, `−`, `—`.
fn big_glyph(c: char) -> [&'static str; 3] {
    match c {
        '0' => ["█▀█", "█ █", "▀▀▀"],
        '1' => [" ▀█", "  █", "  ▀"],
        '2' => ["▀▀█", "█▀▀", "▀▀▀"],
        '3' => ["▀▀█", " ▀█", "▀▀▀"],
        '4' => ["█ █", "▀▀█", "  ▀"],
        '5' => ["█▀▀", "▀▀█", "▀▀▀"],
        '6' => ["█▀▀", "█▀█", "▀▀▀"],
        '7' => ["▀▀█", "  █", "  ▀"],
        '8' => ["█▀█", "█▀█", "▀▀▀"],
        '9' => ["█▀█", "▀▀█", "▀▀▀"],
        '.' => [" ", " ", "▄"],
        '\u{2212}' | '-' | '—' => ["   ", "▀▀▀", "   "],
        _ => ["   ", "   ", "   "],
    }
}

/// `text` (a level) in block digits, three rows.
pub(crate) fn big_number(text: &str) -> [String; 3] {
    let mut rows = [String::new(), String::new(), String::new()];
    for c in text.chars() {
        let g = big_glyph(c);
        for (r, part) in rows.iter_mut().zip(g) {
            r.push_str(part);
            r.push(' ');
        }
    }
    rows
}

/// `timing --watch`.
pub async fn timing(c: &Client, out: &mut Out<'_>) -> Result<(), CliError> {
    let topic = Topic::Timing;
    live(c, out, &[Subscription::Topic(topic)], |view, latest| {
        let mut lines = Vec::new();
        if !latest.responding {
            lines.push(NOT_RESPONDING.to_owned());
        }
        let rate = view.state.as_deref().and_then(rate);
        let key = now_secs_key(latest, &topic);
        if let Some(g) = &view.generator {
            lines.push(format!(
                "generator {}",
                if g.firing {
                    "FIRING"
                } else if g.armed {
                    "armed"
                } else {
                    "idle"
                }
            ));
        }
        let Some(tf) = latest.get(&topic) else {
            if let Some(t) = &view.timing {
                lines.push(format!("timing   {}", output::timing_state(t, rate)));
            }
            lines.push("waiting for timing frames …".to_owned());
            return View {
                lines,
                json: json!({ "topic": "timing", "frame": null, "ka_timing": view.timing }),
                key,
            };
        };
        let FrameData::Timing(t) = &tf.frame.data else {
            return View {
                lines,
                json: json!(null),
                key,
            };
        };
        lines.push(output::timing(&t.status, rate));
        if let Some(w) = &t.window {
            lines.push(format!(
                "window   offset {}   PSR {}   loopback {}   stimulus {}",
                w.offset.map_or_else(
                    || format::NO_VALUE.to_owned(),
                    |o| format!("{} samples", o.0)
                ),
                w.psr
                    .map_or_else(|| format::NO_VALUE.to_owned(), |p| format::db_readout(p.0)),
                ac2_scene::format::dbfs(w.loopback.0),
                ac2_scene::format::dbfs(w.stimulus.0),
            ));
        }
        lines.push(format!("age {}", age_text(tf)));
        View {
            lines,
            json: json!({
                "topic": "timing",
                "seq": tf.frame.stamp.seq,
                "age_s": tf.age,
                "stale": tf.stale,
                "broken": tf.broken,
                "responding": latest.responding,
                "timing": t,
            }),
            key,
        }
    })
    .await
}

/// `meas list --watch`.
pub async fn meas_list(c: &Client, out: &mut Out<'_>) -> Result<(), CliError> {
    let started = Instant::now();
    live(c, out, &[Subscription::AllData], |view, latest| {
        let mut lines = Vec::new();
        if !latest.responding {
            lines.push(NOT_RESPONDING.to_owned());
        }
        let Some(state) = view.state.as_deref() else {
            lines.push(format!(
                "syncing state … ({})",
                format::age(started.elapsed().as_secs_f64())
            ));
            return View {
                lines,
                json: json!({ "synced": false }),
                key: vec![u64::MAX],
            };
        };
        let names = StreamInputNames::of(state);
        let mut t = output::table(&["id", "name", "kind", "state", "stream", "age"]);
        let mut rows = Vec::new();
        let mut key = vec![view.rev.0, u64::from(latest.responding)];
        let audio_stopped = state.stream.stopped.is_some();
        for m in &state.measurements {
            // A sweep measurement publishes nothing: its results are its runs.
            let Some(stream) = m.config.kind.stream() else {
                t.add_row(vec![
                    m.id.to_string(),
                    m.config.name.clone(),
                    output::meas_kind(&m.config.kind, &names),
                    state_text(m, Freshness::of_no_frame(audio_stopped)),
                    format::NO_VALUE.to_owned(),
                    format::NO_VALUE.to_owned(),
                ]);
                rows.push(json!({ "id": m.id, "name": m.config.name, "running": m.running }));
                continue;
            };
            let topic = Topic::Data { meas: m.id, stream };
            let tf = latest.get(&topic);
            key.push(tf.map_or(0, |t| t.frame.stamp.seq));
            key.push(tf.map_or(0, |t| u64::from(t.stale)));
            let freshness = match tf {
                Some(t) => {
                    let since = t.since_new.as_secs_f64();
                    let age_s = t.age.unwrap_or(since).max(since);
                    Some(Freshness::of_frame(
                        m.running,
                        audio_stopped,
                        t.stale,
                        age_s,
                    ))
                }
                None => Freshness::of_no_frame(audio_stopped),
            };
            t.add_row(vec![
                m.id.to_string(),
                m.config.name.clone(),
                output::meas_kind(&m.config.kind, &names),
                state_text(m, freshness),
                topic.to_string(),
                tf.map_or_else(|| format::NO_VALUE.to_owned(), age_text),
            ]);
            rows.push(json!({
                "id": m.id,
                "name": m.config.name,
                "running": m.running,
                "topic": topic.to_string(),
                "seq": tf.map(|t| t.frame.stamp.seq),
                "age_s": tf.and_then(|t| t.age),
                "stale": tf.map(|t| t.stale),
                "broken": tf.map(|t| t.broken),
            }));
        }
        lines.extend(t.to_string().lines().map(str::to_owned));
        View {
            lines,
            json: json!({ "rev": view.rev, "responding": latest.responding, "measurements": rows }),
            key,
        }
    })
    .await
}
