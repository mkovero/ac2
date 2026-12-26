//! `quic-data`: the sending and the receiving program of the experiment, and their keys.
//! See the README beside `Cargo.toml`; `run.py` starts both in network namespaces.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ac2_proto::Topic;
use quic_data::content::{self, Content, Item, now_ns, sleep_until_ns};
use quic_data::quic_side::{self, AudioMode, Curves, Quic};
use quic_data::rx::{self, AudioRx, Rx, Seen, Source, Timing};
use quic_data::tx::{Counters, Format, Options};
use quic_data::{keys, recording, zmq_side};
use serde_json::json;

type R<T> = Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transport {
    Zmq,
    Quic,
}

/// No run outlives this, whatever its arguments say.
const LONGEST_S: f64 = 600.0;

#[derive(Debug, Clone)]
struct Args {
    ip: IpAddr,
    port: u16,
    keys: PathBuf,
    rec: PathBuf,
    transport: Transport,
    format: Format,
    content: Content,
    quic: Quic,
    window: u32,
    key_interval: Option<Duration>,
    secs: f64,
    warm: f64,
    /// Content start on the machine's monotonic clock; without it the sender's own start
    /// plus `wait`, and the receiver knows no common clock.
    start_ns: Option<u64>,
    wait: f64,
    outage: Option<(f64, f64)>,
    out: Option<PathBuf>,
}

const USAGE: &str = "quic-data keygen DIR
quic-data sizes RECORDING
quic-data send --ip BIND-IP --keys DIR --rec FILE [options]
quic-data recv --ip SENDER-IP --keys DIR --rec FILE [options]
  --port N (48630; control on N+1)   --mode A|A2|B|C (A)
  --content tf|session|audioN|bothN  --secs S (30, at most 600)  --warm S (2)
  --curves streams|datagrams  --audio ordered|blocks  --cc cubic|bbr
  --window BYTES (65536)  --key-interval MS (500, 0: only when needed)
  --wait S (5: sender's pause before the content)  --out FILE
  --start-ns T, --outage FROM,TO: one machine only";

fn args(v: &[String]) -> R<Args> {
    let mut a = Args {
        ip: IpAddr::from([127, 0, 0, 1]),
        port: 48_630,
        keys: PathBuf::new(),
        rec: PathBuf::new(),
        transport: Transport::Zmq,
        format: Format::Today,
        content: Content::Session,
        quic: Quic {
            curves: Curves::Streams,
            audio: AudioMode::Ordered,
            bbr: false,
        },
        window: 65_536,
        key_interval: Some(Duration::from_millis(500)),
        secs: 30.0,
        warm: 2.0,
        start_ns: None,
        wait: 5.0,
        outage: None,
        out: None,
    };
    for p in v.chunks(2) {
        let [k, v] = p else {
            return Err(USAGE.into());
        };
        let bad = || format!("{k} {v}?\n{USAGE}");
        let num = || v.parse::<f64>().map_err(|_| bad());
        match k.as_str() {
            "--ip" => a.ip = v.parse().map_err(|_| bad())?,
            "--port" => {
                a.port = v
                    .parse()
                    .ok()
                    .filter(|p| *p > 1024 && !(47_815..=47_825).contains(p))
                    .ok_or_else(bad)?;
            }
            "--keys" => a.keys = v.into(),
            "--rec" => a.rec = v.into(),
            "--mode" => {
                (a.transport, a.format) = match v.as_str() {
                    "A" => (Transport::Zmq, Format::Today),
                    "A2" => (Transport::Zmq, Format::Flat),
                    "B" => (Transport::Quic, Format::Today),
                    "C" => (Transport::Quic, Format::Flat),
                    _ => return Err(bad()),
                }
            }
            "--content" => a.content = Content::parse(v).ok_or_else(bad)?,
            "--curves" => {
                a.quic.curves = match v.as_str() {
                    "streams" => Curves::Streams,
                    "datagrams" => Curves::Datagrams,
                    _ => return Err(bad()),
                }
            }
            "--audio" => {
                a.quic.audio = match v.as_str() {
                    "ordered" => AudioMode::Ordered,
                    "blocks" => AudioMode::Blocks,
                    _ => return Err(bad()),
                }
            }
            "--cc" => {
                a.quic.bbr = match v.as_str() {
                    "cubic" => false,
                    "bbr" => true,
                    _ => return Err(bad()),
                }
            }
            "--window" => a.window = v.parse().map_err(|_| bad())?,
            "--key-interval" => {
                let ms: u64 = v.parse().map_err(|_| bad())?;
                a.key_interval = (ms > 0).then(|| Duration::from_millis(ms));
            }
            "--secs" => a.secs = num()?.clamp(1.0, LONGEST_S),
            "--warm" => a.warm = num()?.clamp(0.0, LONGEST_S),
            "--wait" => a.wait = num()?.clamp(0.0, 60.0),
            "--start-ns" => a.start_ns = Some(v.parse().map_err(|_| bad())?),
            "--outage" => {
                let (x, y) = v.split_once(',').ok_or_else(bad)?;
                a.outage = Some((x.parse().map_err(|_| bad())?, y.parse().map_err(|_| bad())?));
            }
            "--out" => a.out = Some(v.into()),
            _ => return Err(format!("{k}?\n{USAGE}")),
        }
    }
    if a.quic.curves == Curves::Datagrams && a.format == Format::Today {
        return Err("datagrams need the topic numbers of mode C".into());
    }
    Ok(a)
}

fn ns(s: f64) -> u64 {
    (s * 1e9) as u64
}

/// CPU time of this process so far, seconds: (user, system).
fn cpu() -> (f64, f64) {
    // SAFETY: a zeroed rusage is valid, and the call fills it.
    let u = unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        u
    };
    let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    (s(u.ru_utime), s(u.ru_stime))
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split(' ').nth(1)?.parse::<u64>().ok())
        .unwrap_or(0)
        * 4
}

/// CPU per second over the measured span and the memory grown since `base_kb`.
fn meter(from: u64, to: u64, base_kb: u64) -> serde_json::Value {
    sleep_until_ns(from);
    let a = cpu();
    let mut most = rss_kb();
    while now_ns() < to {
        sleep_until_ns((now_ns() + 200_000_000).min(to));
        most = most.max(rss_kb());
    }
    let b = cpu();
    let s = (to.saturating_sub(from)) as f64 / 1e9;
    json!({"cpu_ms_per_s": ((b.0 - a.0) + (b.1 - a.1)) * 1e3 / s,
           "user_ms_per_s": (b.0 - a.0) * 1e3 / s, "sys_ms_per_s": (b.1 - a.1) * 1e3 / s,
           "rss_grown_kb": most.saturating_sub(base_kb), "rss_kb": most})
}

fn put(a: &Args, v: &serde_json::Value) -> R<()> {
    let s = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    match &a.out {
        Some(p) => std::fs::write(p, s).map_err(|e| e.to_string()),
        None => {
            println!("{s}");
            Ok(())
        }
    }
}

/// QUIC runs on one thread, as one of the daemon's I/O threads would.
fn runtime() -> R<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

type Outs = Arc<Mutex<Vec<tokio::sync::mpsc::UnboundedSender<Item>>>>;

fn send(a: &Args) -> R<()> {
    let rec = recording::load(&a.rec).map_err(|e| e.to_string())?;
    let items = content::schedule(&rec, a.content, Duration::from_secs_f64(a.secs));
    let base_kb = rss_kb();
    let c = Arc::new(Counters::default());
    let stop = Arc::new(AtomicBool::new(false));
    let t0 = a.start_ns.unwrap_or_else(|| now_ns() + ns(a.wait));
    let (ctx, server) = zmq_side::secure(&a.keys)?;
    let ctx = Arc::new(ctx);
    let at = |port: u16| format!("tcp://{}", SocketAddr::new(a.ip, port));
    let mut threads = Vec::new();
    {
        let (ctx, stop, ep) = (Arc::clone(&ctx), Arc::clone(&stop), at(a.port + 1));
        let server = keys::curve(&a.keys, "server")?;
        threads.push(std::thread::spawn(move || {
            zmq_side::serve_ctrl(&ctx, &server, &ep, &stop).map_err(|e| format!("control: {e}"))
        }));
    }
    let o = Options {
        format: a.format,
        window: a.window,
        key_interval: a.key_interval,
    };
    let outs: Outs = Outs::default();
    let (tx, rx) = std::sync::mpsc::channel();
    match a.transport {
        Transport::Zmq => {
            let (ctx, stop, c, ep) = (
                Arc::clone(&ctx),
                Arc::clone(&stop),
                Arc::clone(&c),
                at(a.port),
            );
            threads.push(std::thread::spawn(move || {
                zmq_side::serve(&ctx, &server, &ep, &rx, &o, &c, &stop)
                    .map_err(|e| format!("data: {e}"))
            }));
        }
        Transport::Quic => {
            let mut sc = keys::quic_server(&a.keys)?;
            sc.transport_config(Arc::new(quic_side::transport(&a.quic)));
            let addr = SocketAddr::new(a.ip, a.port);
            let (q, c, stop, outs) = (a.quic, Arc::clone(&c), Arc::clone(&stop), Arc::clone(&outs));
            threads.push(std::thread::spawn(move || {
                runtime()?.block_on(async {
                    let ep = quinn::Endpoint::server(sc, addr).map_err(|e| e.to_string())?;
                    loop {
                        tokio::select! {
                            i = ep.accept() => {
                                let Some(i) = i else { return Ok(()) };
                                let (c, outs) = (Arc::clone(&c), Arc::clone(&outs));
                                tokio::spawn(async move {
                                    match i.await {
                                        Ok(conn) => {
                                            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                                            outs.lock().expect("not poisoned").push(tx);
                                            quic_side::serve(conn, q, o, c, rx).await;
                                        }
                                        Err(e) => eprintln!("connection refused: {e}"),
                                    }
                                });
                            }
                            () = tokio::time::sleep(Duration::from_millis(100)) => {
                                if stop.load(Relaxed) {
                                    ep.close(0u32.into(), b"done");
                                    return Ok(());
                                }
                            }
                        }
                    }
                })
            }));
        }
    }
    let n = items.len();
    let pacer = {
        let (c, zmq) = (Arc::clone(&c), a.transport == Transport::Zmq);
        std::thread::spawn(move || -> R<()> {
            let e = |x: ac2_zmq::Error| format!("pacer: {x}");
            let wake = if zmq {
                let s = ctx.context().socket(ac2_zmq::SocketType::Push).map_err(e)?;
                s.set_send_hwm(100_000).map_err(e)?;
                s.connect(zmq_side::WAKE).map_err(e)?;
                Some(s)
            } else {
                None
            };
            for (at, i) in items {
                let due = t0 + at.as_nanos() as u64;
                sleep_until_ns(due);
                let late = (now_ns() - due) / 1000;
                c.lateness_max_us.fetch_max(late, Relaxed);
                if let Some(w) = &wake {
                    let _ = tx.send(i);
                    let _ = w.try_send(&[&b""[..]]);
                } else {
                    outs.lock()
                        .expect("not poisoned")
                        .retain(|o| o.send(i.clone()).is_ok());
                }
            }
            Ok(())
        })
    };
    let m = meter(t0 + ns(a.warm), t0 + ns(a.secs), base_kb);
    pacer.join().map_err(|_| "the pacer panicked")??;
    // What is under way arrives before the end.
    std::thread::sleep(Duration::from_millis(1500));
    stop.store(true, Relaxed);
    for t in threads {
        t.join().map_err(|_| "a thread panicked")??;
    }
    put(a, &json!({"items": n, "process": m, "counters": c.json()}))
}

fn recv(a: &Args) -> R<()> {
    let rec = recording::load(&a.rec).map_err(|e| e.to_string())?;
    let source = Arc::new(Source::new(&rec, a.content));
    let topics: HashSet<Topic> = source.by.keys().map(|k| k.0).collect();
    let mut topics: Vec<Topic> = topics.into_iter().collect();
    topics.sort_by_key(|t| t.to_string());
    let channels: Vec<Topic> = (0..a.content.channels())
        .map(|channel| Topic::Audio { channel })
        .collect();
    drop(rec);
    let base_kb = rss_kb();
    let begun = now_ns();
    let stop = Arc::new(AtomicBool::new(false));
    let frames_seen: rx::SharedSeen = Arc::new(Mutex::new(Seen::default()));
    let audio_seen: rx::SharedSeen = Arc::new(Mutex::new(Seen::default()));
    let at = |port: u16| format!("tcp://{}", SocketAddr::new(a.ip, port));
    let ctrl = {
        let (k, ep, stop) = (
            keys::curve_client(&a.keys)?,
            at(a.port + 1),
            Arc::clone(&stop),
        );
        std::thread::spawn(move || zmq_side::follow_ctrl(&k, &ep, &stop))
    };
    let mut threads = Vec::new();
    let frames = Rx::new(
        a.format,
        a.transport == Transport::Zmq,
        Arc::clone(&source),
        Arc::clone(&frames_seen),
    );
    let audio = AudioRx::new(a.format, Arc::clone(&audio_seen));
    let window = a.window;
    match a.transport {
        Transport::Zmq => {
            let both = [
                (zmq_side::Taker::Frames(frames), topics, &frames_seen),
                (zmq_side::Taker::Audio(audio), channels, &audio_seen),
            ];
            for (taker, subs, seen) in both {
                if subs.is_empty() {
                    continue;
                }
                let (k, ep, stop, seen) = (
                    keys::curve_client(&a.keys)?,
                    at(a.port),
                    Arc::clone(&stop),
                    Arc::clone(seen),
                );
                threads.push(std::thread::spawn(move || {
                    zmq_side::follow(&k, &ep, &subs, window, taker, &seen, &stop)
                        .map_err(|e| e.to_string())
                }));
            }
        }
        Transport::Quic => {
            let mut cc = keys::quic_client(&a.keys)?;
            cc.transport_config(Arc::new(quic_side::transport(&a.quic)));
            let (q, stop, to) = (a.quic, Arc::clone(&stop), SocketAddr::new(a.ip, a.port));
            let any: SocketAddr = if a.ip.is_ipv4() {
                ([0, 0, 0, 0], 0).into()
            } else {
                ([0u16; 8], 0).into()
            };
            let seen = [Arc::clone(&frames_seen), Arc::clone(&audio_seen)];
            threads.push(std::thread::spawn(move || {
                runtime()?.block_on(async {
                    let mut ep = quinn::Endpoint::client(any).map_err(|e| e.to_string())?;
                    ep.set_default_client_config(cc);
                    let [frames_seen, audio_seen] = seen;
                    let both = [
                        (quic_side::Taker::Frames(frames), topics, frames_seen),
                        (quic_side::Taker::Audio(audio), channels, audio_seen),
                    ];
                    for (taker, subs, seen) in both {
                        if subs.is_empty() {
                            continue;
                        }
                        let ep = ep.clone();
                        tokio::spawn(async move {
                            // A handshake that lost its first packets is begun again, as
                            // libzmq begins its own again.
                            loop {
                                let Ok(c) = ep.connect(to, "quic-data") else {
                                    return;
                                };
                                match tokio::time::timeout(Duration::from_secs(2), c).await {
                                    Ok(Ok(conn)) => {
                                        quic_side::follow(conn, q, subs, window, taker, seen).await;
                                        return;
                                    }
                                    Ok(Err(e)) => eprintln!("connect: {e}"),
                                    Err(_) => eprintln!("connect: no answer in 2 s"),
                                }
                                tokio::time::sleep(Duration::from_millis(100)).await;
                            }
                        });
                    }
                    while !stop.load(Relaxed) {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    ep.close(0u32.into(), b"done");
                    let _ = tokio::time::timeout(Duration::from_millis(300), ep.wait_idle()).await;
                    Ok(())
                })
            }));
        }
    }
    let known = a.start_ns.is_some();
    let t0 = a.start_ns.unwrap_or_else(now_ns);
    let m = meter(t0 + ns(a.warm), t0 + ns(a.secs), base_kb);
    std::thread::sleep(Duration::from_millis(1000));
    stop.store(true, Relaxed);
    for t in threads {
        t.join().map_err(|_| "a thread panicked")??;
    }
    let mut rtt = ctrl
        .join()
        .map_err(|_| "the control thread panicked")?
        .map_err(|e| e.to_string())?;
    if known {
        rtt.retain(|(t, _)| *t >= t0 + ns(a.warm) && *t < t0 + ns(a.secs));
    }
    let (f, s) = (
        frames_seen.lock().expect("not poisoned").clone(),
        audio_seen.lock().expect("not poisoned").clone(),
    );
    let connect = |s: &Seen| s.connected_ns.map(|t| (t - begun) as f64 / 1e6);
    let first = |s: &Seen| s.first_ns.map(|t| (t - begun) as f64 / 1e6);
    let mut all = f.clone();
    all.audio.clone_from(&s.audio);
    all.bytes += s.bytes;
    all.wrong += s.wrong;
    all.malformed += s.malformed;
    all.duplicate_audio = s.duplicate_audio;
    // Without a common clock the span is what was received, past the warm-up.
    let (from, to) = if known {
        (ns(a.warm), ns(a.secs))
    } else {
        let due: Vec<u64> = all
            .frames
            .values()
            .flatten()
            .map(|x| x.0)
            .chain(all.audio.values().flat_map(|v| {
                v.iter()
                    .enumerate()
                    .filter(|x| x.1.is_some())
                    .map(|x| content::block_due(x.0 as u64).as_nanos() as u64)
            }))
            .collect();
        let lo = due.iter().min().copied().unwrap_or(0) + ns(a.warm);
        (lo, due.iter().max().copied().unwrap_or(0).max(lo + 1))
    };
    let t = Timing {
        t0,
        known,
        from,
        to,
        outage: a.outage.map(|(x, y)| (ns(x), ns(y))),
    };
    let mut ms: Vec<f64> = rtt.iter().map(|x| x.1 as f64 / 1e6).collect();
    ms.sort_by(f64::total_cmp);
    let q = |p: f64| (!ms.is_empty()).then(|| ms[((ms.len() - 1) as f64 * p).round() as usize]);
    put(
        a,
        &json!({
            "process": m,
            "connect_ms": connect(&f).or(connect(&s)), "first_frame_ms": first(&f),
            "ctrl_rtt_ms": {"n": ms.len(), "p50": q(0.5), "p95": q(0.95), "p99": q(0.99), "max": q(1.0)},
            "data": rx::report(&all, &source, t),
        }),
    )
}

/// Bytes of a frame in both formats, by the last part of the topic, for an undisturbed chain:
/// messages alone, no transport.
fn sizes(rec: &std::path::Path) -> R<()> {
    use quic_data::tx::{Enc, Keying};
    let rec = recording::load(rec).map_err(|e| e.to_string())?;
    #[derive(Default)]
    struct Sum {
        frames: u64,
        keys: u64,
        bytes: u64,
        described: u64,
        desc_bytes: u64,
    }
    let start = std::time::Instant::now();
    let mut all: std::collections::BTreeMap<String, [Sum; 2]> = Default::default();
    for (i, format) in [Format::Today, Format::Flat].into_iter().enumerate() {
        let mut e = Enc::new(format);
        let mut chains: std::collections::HashMap<Topic, (Keying, Arc<_>)> = Default::default();
        let c = Counters::default();
        for r in &rec {
            let t = r.frame.topic.to_string();
            let kind = t.rsplit('/').next().unwrap_or(&t).to_owned();
            let sum = &mut all.entry(kind).or_default()[i];
            if let Some(d) = e.describe(&r.frame) {
                sum.described += 1;
                sum.desc_bytes += d.len() as u64;
            }
            let (mut k, base) = match chains.remove(&r.frame.topic) {
                Some((k, b)) => (k, Some(b)),
                None => (Keying::default(), None),
            };
            let now = start + r.at;
            let m = e.form(
                &r.frame,
                base.as_deref(),
                &k,
                Some(Duration::from_millis(500)),
                now,
            );
            sum.frames += 1;
            sum.keys += u64::from(m.key);
            sum.bytes += m.len() as u64;
            k.sent(&m, now, &c);
            chains.insert(r.frame.topic, (k, Arc::clone(&r.frame)));
        }
    }
    println!(
        "| kind | frames | keyframes today / new | bytes per frame today | new | descriptions | bytes each |"
    );
    println!("|---|---|---|---|---|---|---|");
    for (k, [a, c]) in &all {
        println!(
            "| {k} | {} | {} / {} | {:.0} | {:.0} | {} | {:.0} |",
            a.frames,
            a.keys,
            c.keys,
            a.bytes as f64 / a.frames as f64,
            c.bytes as f64 / c.frames as f64,
            c.described,
            c.desc_bytes as f64 / c.described.max(1) as f64
        );
    }
    Ok(())
}

fn main() {
    let v: Vec<String> = std::env::args().skip(1).collect();
    // The last resort of the duration limit.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs_f64(LONGEST_S + 90.0));
        eprintln!("the longest run is over");
        std::process::exit(3);
    });
    let r = match v.split_first() {
        Some((c, [dir])) if c == "keygen" => keys::generate(&PathBuf::from(dir)),
        Some((c, [rec])) if c == "sizes" => sizes(&PathBuf::from(rec)),
        Some((c, rest)) if c == "send" => args(rest).and_then(|a| send(&a)),
        Some((c, rest)) if c == "recv" => args(rest).and_then(|a| recv(&a)),
        _ => Err(USAGE.into()),
    };
    if let Err(e) = r {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
