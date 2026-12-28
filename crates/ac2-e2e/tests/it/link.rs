//! The app's daemon link (no window) against real daemons on the simulated rig: quitting
//! stops and releases the stimulus when the daemon answers, and never waits longer than
//! `QUIT_GRACE` when it does not (the daemon's lease expiry is the safety net); preview
//! requests keep their order; the Leq log exports a page at a time; a silent daemon is
//! dropped and connected anew.
//!
//! A daemon that stops answering without closing its connections (a half-open link after a
//! lost network, a host frozen) is a TCP relay of its network pair (CURVE on loopback) the
//! test freezes: the link's connections stay open, nothing moves either way. The local pair
//! is ipc, with nothing between client and daemon to freeze.

use ac2_proto::samples::OneGen;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ac2_client::{ClientConfig, Endpoints};
use ac2_e2e::{Setup, SimDaemon, sim_daemon, sim_daemon_with};
use ac2_proto::model::{GenAction, Generator, GeneratorSettings, Signal};
use ac2_proto::units::Dbfs;
use ac2_ui::conn::{Conn, ConnEvent, QUIT_GRACE, Request, StimEvent, Target};
use ac2_zmq::{CurveClient, KeyPair};

use crate::cross_rig::{net_endpoints, on_loopback};
use crate::harness::{Cli, R};

/// The simulated rig with its network on, reached through a [`Relay`] of its network pair.
pub(crate) struct Relayed {
    relay: Relay,
    curve: CurveClient,
    daemon: SimDaemon,
    _keys: tempfile::TempDir,
}

impl Relayed {
    pub(crate) fn new(setup: Setup) -> R<Self> {
        let keys_dir = tempfile::tempdir()?;
        let app = KeyPair::generate()?;
        let keys = KeyPair::generate()?;
        let mut failed = None;
        let daemon = sim_daemon_with(setup, |cfg| {
            failed = on_loopback(cfg, keys_dir.path(), &app, &keys).err();
        })?;
        if let Some(e) = failed {
            return Err(e);
        }
        let h = daemon.handle().ok_or("no daemon")?;
        let (ctrl, data) = net_endpoints(h);
        let relay = Relay::to(&Endpoints { ctrl, data })?;
        let curve = CurveClient {
            keys: app,
            server_key: h.server_public_key().ok_or("no server key")?,
        };
        Ok(Self {
            relay,
            curve,
            daemon,
            _keys: keys_dir,
        })
    }

    /// The link's settings: through the relay, with the app's CURVE keys.
    pub(crate) fn config(&self) -> ClientConfig {
        let mut c = ClientConfig::new(self.relay.endpoints.clone(), "ac2-ui link test");
        c.curve = Some(self.curve.clone());
        c
    }

    /// The daemon's own endpoints, past the relay.
    pub(crate) fn endpoints(&self) -> &Endpoints {
        self.daemon.endpoints()
    }

    /// Holds back every reply of the daemon's, its state and data still passing and the
    /// link's requests reaching it.
    pub(crate) fn hold_answers(&self, on: bool) {
        self.relay.answers_held.store(on, Ordering::Release);
    }

    /// Holds back the daemon's state and data, its replies still passing.
    pub(crate) fn hold_state(&self, on: bool) {
        self.relay.data_held.store(on, Ordering::Release);
    }

    /// Holds back all the daemon says, the link's requests reaching it.
    pub(crate) fn hold_all(&self, on: bool) {
        self.hold_answers(on);
        self.hold_state(on);
    }
}

/// A relay of a daemon's two endpoints that can be frozen: while frozen it holds every
/// connection open and passes nothing either way.
struct Relay {
    endpoints: Endpoints,
    frozen: Arc<AtomicBool>,
    /// What the daemon says on its ctrl endpoint is held back.
    answers_held: Arc<AtomicBool>,
    /// What it says on its data endpoint is.
    data_held: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Connections accepted on the ctrl endpoint: one per connection the link makes.
    ctrl_accepted: Arc<AtomicUsize>,
}

impl Relay {
    fn to(daemon: &Endpoints) -> R<Self> {
        let frozen = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let ctrl_accepted = Arc::new(AtomicUsize::new(0));
        let answers_held = Arc::new(AtomicBool::new(false));
        let data_held = Arc::new(AtomicBool::new(false));
        let ctrl = relay(
            &daemon.ctrl,
            [&frozen, &answers_held],
            &stop,
            Some(&ctrl_accepted),
        )?;
        let data = relay(&daemon.data, [&frozen, &data_held], &stop, None)?;
        Ok(Self {
            endpoints: Endpoints { ctrl, data },
            frozen,
            answers_held,
            data_held,
            stop,
            ctrl_accepted,
        })
    }

    fn freeze(&self, on: bool) {
        self.frozen.store(on, Ordering::Release);
    }

    fn accepted(&self) -> usize {
        self.ctrl_accepted.load(Ordering::Acquire)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// Listens on a loopback port of its own and relays every connection to `target`
/// (`tcp://host:port`); its endpoint. `held` stops both directions, then the daemon's alone.
fn relay(
    target: &str,
    held: [&Arc<AtomicBool>; 2],
    stop: &Arc<AtomicBool>,
    accepted: Option<&Arc<AtomicUsize>>,
) -> R<String> {
    let to = target
        .strip_prefix("tcp://")
        .ok_or_else(|| format!("not TCP: {target}"))?
        .to_owned();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let endpoint = format!("tcp://{}", listener.local_addr()?);
    let held = held.map(Arc::clone);
    let (stop, accepted) = (stop.clone(), accepted.cloned());
    std::thread::spawn(move || {
        while !stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((a, _)) => {
                    if let Some(n) = &accepted {
                        n.fetch_add(1, Ordering::AcqRel);
                    }
                    let Ok(b) = TcpStream::connect(&to) else {
                        continue;
                    };
                    for (from, into, holds) in [(&a, &b, 1), (&b, &a, 2)] {
                        let (Ok(from), Ok(into)) = (from.try_clone(), into.try_clone()) else {
                            continue;
                        };
                        let (held, stop) = (held.clone(), stop.clone());
                        std::thread::spawn(move || {
                            let held =
                                || held.iter().take(holds).any(|h| h.load(Ordering::Acquire));
                            pump(from, into, held, &stop);
                        });
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    Ok(endpoint)
}

/// Copies `from` into `into` until either closes or the relay stops; `held`, reads nothing.
fn pump(mut from: TcpStream, mut into: TcpStream, held: impl Fn() -> bool, stop: &AtomicBool) {
    let _ = from.set_nonblocking(false);
    let _ = from.set_read_timeout(Some(Duration::from_millis(10)));
    let mut buf = [0u8; 16384];
    while !stop.load(Ordering::Acquire) {
        if held() {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                // Bytes read just as the hold began are kept until it ends.
                while held() && !stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                if into.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
    }
    let _ = into.shutdown(Shutdown::Both);
    let _ = from.shutdown(Shutdown::Both);
}

fn link(endpoints: Endpoints) -> R<Conn> {
    link_with(ClientConfig::new(endpoints, "ac2-ui link test"))
}

fn link_with(config: ClientConfig) -> R<Conn> {
    Ok(Conn::start(
        Target {
            config,
            describe: "simulated rig".into(),
        },
        Arc::new(|| {}),
    )?)
}

fn wait_for(conn: &Conn, what: &str, ok: impl FnMut(&ConnEvent) -> bool) {
    wait_within(conn, what, Duration::from_secs(10), ok);
}

/// [`wait_for`] with its own limit, for a wait whose length is the work asked for.
fn wait_within(conn: &Conn, what: &str, limit: Duration, mut ok: impl FnMut(&ConnEvent) -> bool) {
    let deadline = Instant::now() + limit;
    loop {
        if conn.drain().iter().any(&mut ok) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The generator as `cli` mirrors it, once `ok` holds.
fn generator_until(cli: &Cli, what: &str, ok: impl Fn(&Generator) -> bool) -> Generator {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(g) = cli.state().map(|s| s.generator.clone())
            && ok(&g)
        {
            return g;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Connects and arms (never fires: arming is enough to hold the lease).
fn armed(config: ClientConfig) -> R<Conn> {
    let conn = link_with(config)?;
    wait_for(&conn, "connected", |e| {
        matches!(e, ConnEvent::Connected { .. })
    });
    conn.send(Request::StimArm {
        settings: GeneratorSettings {
            signal: Signal::Pink,
            level: Dbfs(-30.0),
            band: None,
            outputs: vec![0],
        },
        meas: None,
        store: None,
    });
    wait_for(&conn, "armed", |e| {
        matches!(
            e,
            ConnEvent::StimFor {
                ev: StimEvent::Armed(_),
                ..
            }
        )
    });
    Ok(conn)
}

/// The simulated rig as the app sets it up, and a client of the test's own on it.
fn rig() -> R<(SimDaemon, Cli)> {
    let daemon = sim_daemon(Setup::Demo)?;
    let cli = Cli::connect(daemon.endpoints())?;
    Ok((daemon, cli))
}

#[test]
fn quit_stops_and_releases_the_stimulus() -> R {
    let (daemon, cli) = rig()?;
    let conn = armed(daemon.client_config("ac2-ui link test"))?;
    generator_until(&cli, "armed", |g| g.armed());
    assert!(conn.close(), "the link finished within the grace period");
    let g = generator_until(&cli, "released", |g| !g.armed() && g.owner().is_none());
    assert_eq!(g.last_action.map(|a| a.action), Some(GenAction::Release));
    Ok(())
}

#[test]
fn quit_waits_at_most_the_grace_period_for_a_silent_daemon() -> R {
    let silent = Relayed::new(Setup::Demo)?;
    let cli = Cli::connect(silent.daemon.endpoints())?;
    let conn = armed(silent.config())?;
    generator_until(&cli, "armed", |g| g.armed());
    // The daemon stops answering: stop and release can never complete.
    silent.relay.freeze(true);
    let t0 = Instant::now();
    // The link gives up on the stop at the same deadline, so `close` may see it finish
    // just in time or not; either way the quit takes the grace period and no longer.
    conn.close();
    let took = t0.elapsed();
    assert!(took >= QUIT_GRACE - Duration::from_millis(50), "{took:?}");
    assert!(took <= QUIT_GRACE + Duration::from_millis(500), "{took:?}");
    // The daemon side's lease expiry is what stops the output.
    let g = generator_until(&cli, "the lease expired", |g| !g.armed());
    assert_eq!(g.last_action.map(|a| a.action), Some(GenAction::Expiry));
    Ok(())
}

/// The reducer's preview requests reach the daemon in the order it issued them. Closing and
/// reopening the stream dialog sends `preview_stop` then `preview` back to back; were they
/// to cross on the way, the daemon would close the preview just asked for and the meters
/// would stay blank until the next renewal: after the last round the device's meters
/// still arrive.
#[test]
fn preview_requests_reach_the_daemon_in_order() -> R {
    use ac2_proto::model::{BackendKind, DeviceId};
    use ac2_proto::topic::Topic;
    let daemon = sim_daemon(Setup::Empty)?;
    let conn = link(daemon.endpoints().clone())?;
    wait_for(&conn, "connected", |e| {
        matches!(e, ConnEvent::Connected { .. })
    });
    conn.send(Request::Meters(true));
    let dev = DeviceId(ac2_audio::fake::FAKE_DEVICE_ID.into());
    let preview = || Request::Preview {
        backend: BackendKind::Fake,
        device: dev.clone(),
        inputs: Vec::new(),
        pairs: Vec::new(),
    };
    let rounds = 100;
    for _ in 0..rounds {
        conn.send(Request::PreviewStop);
        conn.send(preview());
    }
    let mut answered = 0;
    let mut newest = 0;
    let seq = |e: &ConnEvent| match e {
        ConnEvent::Data(d) => d
            .latest
            .get(&Topic::PreviewLevels)
            .map(|f| f.frame.stamp.seq),
        _ => None,
    };
    // A hundred devices opened and closed: how long that takes is the host's to say, so
    // the limit is one only a hang reaches.
    wait_within(
        &conn,
        "every preview answered",
        Duration::from_secs(120),
        |e| {
            if let ConnEvent::Preview { result, .. } = e {
                assert!(result.is_ok(), "{result:?}");
                answered += 1;
            }
            newest = newest.max(seq(e).unwrap_or(0));
            answered == rounds
        },
    );
    // Frames of the preview opened last, after every request was answered.
    let mut later = 0;
    wait_for(&conn, "the device's meters after the last round", |e| {
        if seq(e).is_some_and(|s| s > newest) {
            later += 1;
        }
        later >= 3
    });
    Ok(())
}

/// The input meters come without the goniometer's points, which start as soon as a pane asks
/// for them, whole from the first frame, stop when it goes, and start again as fast.
#[test]
fn goniometer_points_come_only_while_asked_for() -> R {
    use ac2_proto::frame::FrameData;
    use ac2_proto::model::{InputKind, InputSetup, Pair};
    use ac2_proto::topic::Topic;
    let (daemon, cli) = rig()?;
    let line = |channel| InputSetup {
        channel,
        kind: InputKind::Line,
        pair: None,
    };
    cli.call(ac2_proto::Command::StreamInputs {
        inputs: vec![line(0), line(1)],
        pairs: vec![Pair {
            left: 0,
            right: 1,
            name: None,
        }],
    })?;
    let conn = link(daemon.endpoints().clone())?;
    wait_for(&conn, "connected", |e| {
        matches!(e, ConnEvent::Connected { .. })
    });
    conn.send(Request::Meters(true));
    let seq = |e: &ConnEvent, topic: Topic| match e {
        ConnEvent::Data(d) => d.latest.get(&topic).map(|f| f.frame.stamp.seq),
        _ => None,
    };
    // `n` new levels frames, which come at the points' rate; whether points came meanwhile.
    let levels = |n: usize| {
        let (mut seen, mut points) = (std::collections::BTreeSet::new(), false);
        wait_for(&conn, "the input meters", |e| {
            seen.extend(seq(e, Topic::StreamLevels));
            points |= seq(e, Topic::StreamGonio).is_some();
            seen.len() >= n
        });
        points
    };
    assert!(!levels(20), "points nobody asked for");
    for round in 0..3 {
        let asked = Instant::now();
        conn.send(Request::Topics([Topic::StreamGonio].into()));
        wait_for(&conn, "the goniometer's points", |e| {
            match e {
            ConnEvent::Data(d) => d
                .latest
                .get(&Topic::StreamGonio)
                .is_some_and(|f| matches!(&f.frame.data, FrameData::StreamGonio(g) if g.pairs.iter().any(|p| (p.left, p.right) == (0, 1)))),
            _ => false,
        }
        });
        eprintln!("round {round}: first points after {:?}", asked.elapsed());
        conn.send(Request::Topics(std::collections::HashSet::new()));
        // Frames on their way when it was turned off, then none.
        levels(5);
        assert!(!levels(20), "points after the pane went");
    }
    Ok(())
}

/// "Export Leq log…": every row of the meter's log (a loaded session's, longer than a page
/// of `spl.log_get`), read a page at a time off the UI thread, written as the log CSV in a
/// folder made for it; the toast counts the seconds.
#[test]
fn the_leq_log_exports_as_csv_in_a_new_folder() -> R {
    use ac2_proto::model::{
        LeqConfig, MeasConfig, MeasKind, PeakWeighting, SessionRef, SplConfig, SplLogPage,
        SplLogRow, SplLogWhich, TimeWeighting, Weighting,
    };
    use ac2_proto::spl_log::SplLogInfo;
    use ac2_proto::units::{MeasId, Seconds, WallNs};
    use ac2_traces::session::{SavedMeasurement, SavedSplLog, Session};
    let (daemon, cli) = rig()?;
    let meas = MeasId(4);
    let n = SplLogPage::MAX_ROWS as u64 + 5000;
    let t0 = 1_792_000_000_000_000_000;
    let rows: Vec<SplLogRow> = (0..n)
        .map(|k| SplLogRow {
            second: k,
            run: 0,
            start: WallNs(t0 + k * 1_000_000_000),
            clock: ac2_proto::model::LogClock::CORRECTED,
            gap: (k == 0).then_some(ac2_proto::model::LogGap::Known),
            measured: Seconds(1.0),
            laeq: Dbfs(-20.0),
            lceq: Dbfs(-18.0),
            lzeq: Dbfs(-17.0),
            lcpeak: Dbfs(-5.0),
            lafmax: Dbfs(-12.0),
            sensitivity: None,
            position: None,
        })
        .collect();
    let info = SplLogInfo {
        meas,
        name: "FOH SPL".into(),
        input: 1,
        mic: None,
        curve: ac2_proto::model::LogCurve::None,
        zone: "UTC".into(),
        started: WallNs(t0),
    };
    let dir = tempfile::tempdir()?;
    let stream = dir.path().join("long");
    ac2_traces::session::save(
        &stream,
        &Session {
            saved_at: WallNs(t0),
            measurements: vec![SavedMeasurement {
                id: meas,
                config: MeasConfig {
                    scope: ac2_proto::model::MeasScope::Session,
                    name: info.name.clone(),
                    kind: MeasKind::Spl {
                        config: SplConfig {
                            cue: None,
                            bands: None,
                            input: 1,
                            weighting: Weighting::A,
                            time_weighting: TimeWeighting::Fast,
                            peak_weighting: PeakWeighting::C,
                            leq: LeqConfig::default_windows(ac2_proto::model::Weighting::A),
                            position: None,
                        },
                    },
                    stimulus: None,
                },
                running: false,
                delay: None,
                colour: None,
                layout: None,
                offset: ac2_proto::units::Db(0.0),
                polarity: ac2_proto::model::Polarity::Normal,
                coherence_mask: None,
                phase_reference: None,
                visible: true,
                eq: Vec::new(),
                next_run: 1,
            }],
            spl_logs: vec![SavedSplLog {
                info: info.clone(),
                rows,
                bands: Vec::new(),
                mark: None,
            }],
            traces: Vec::new(),
            walks: Vec::new(),
            plans: Vec::new(),
            remote_inputs: Vec::new(),
        },
    )?;
    cli.call(ac2_proto::Command::FileLoad {
        session: SessionRef::Path {
            path: stream.to_string_lossy().into_owned(),
        },
        discard: true,
    })?;
    let conn = link(daemon.endpoints().clone())?;
    wait_for(&conn, "connected", |e| {
        matches!(e, ConnEvent::Connected { .. })
    });
    let path = dir.path().join("ac2-exports").join("FOH-SPL-leq.csv");
    conn.send(Request::ExportLeqLog {
        info,
        log: SplLogWhich::Current,
        path: path.clone(),
    });
    let mut said = String::new();
    wait_for(&conn, "the export", |e| match e {
        ConnEvent::Reply { what, .. } if what.contains("written to") => {
            said = what.clone();
            true
        }
        _ => false,
    });
    assert!(
        said.starts_with(&format!("{n} seconds of FOH SPL written to ")),
        "{said}"
    );
    assert!(said.ends_with("FOH-SPL-leq.csv"), "{said}");
    let csv = std::fs::read_to_string(&path)?;
    let data = csv
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .count();
    // The rows and the column header.
    assert_eq!(data, n as usize + 1, "{}", &csv[..300.min(csv.len())]);
    Ok(())
}

#[test]
fn a_silent_daemon_is_dropped_and_connected_anew() -> R {
    // The relay keeps every TCP connection open but passes nothing: the transport looks
    // healthy, as a half-open connection after a lost link does, so only the watchdog
    // notices.
    let silent = Relayed::new(Setup::Empty)?;
    let relay = &silent.relay;
    let mut config = silent.config();
    config.dead_after = Duration::from_millis(600);
    let conn = link_with(config)?;
    wait_for(&conn, "connected", |e| {
        matches!(e, ConnEvent::Connected { .. })
    });
    let connections = relay.accepted();
    relay.freeze(true);
    // The note and the new connection can arrive in one drain: watch for both in order.
    let mut noted = false;
    wait_for(
        &conn,
        "the watchdog's note, then a new connection",
        |e| match e {
            ConnEvent::Reply {
                what,
                result: Err(m),
            } if what == "daemon" && m.contains("no keepalive for") => {
                // A fresh connection must be heard from again before it counts.
                relay.freeze(false);
                noted = true;
                false
            }
            ConnEvent::Connected { .. } => noted,
            _ => false,
        },
    );
    assert!(
        relay.accepted() > connections,
        "the reconnect must be a new connection with its own hello"
    );
    conn.close();
    Ok(())
}

/// Quitting with two rigs: each link stops and releases its own stimulus, in parallel, so
/// a silent rig costs the quit one grace period, not one per rig, and never keeps the
/// answering rig from being released.
#[test]
fn quit_with_two_rigs_stops_both_within_one_grace_period() -> R {
    let (answering, cli) = rig()?;
    let silent = Relayed::new(Setup::Demo)?;
    let links = vec![
        armed(silent.config())?,
        armed(answering.client_config("ac2-ui link test"))?,
    ];
    generator_until(&cli, "armed", |g| g.armed());
    silent.relay.freeze(true);
    let t0 = Instant::now();
    ac2_ui::conn::close_all(links);
    let took = t0.elapsed();
    assert!(took <= QUIT_GRACE + Duration::from_millis(500), "{took:?}");
    let g = generator_until(&cli, "released", |g| !g.armed() && g.owner().is_none());
    assert_eq!(g.last_action.map(|a| a.action), Some(GenAction::Release));
    Ok(())
}

/// Every kind of request whose toast says what it did, asked of a measurement, a client, a
/// device and rigs that are not there, so nothing can be done; with what is said of it when
/// it was not done, and when nobody answered.
fn said_requests() -> Vec<(Request, &'static str, &'static str)> {
    use ac2_proto::Command;
    use ac2_proto::units::MeasId;
    let meas = MeasId(999);
    let config = || {
        let mut c = (ac2_proto::samples::commands().into_iter())
            .find_map(|c| match c {
                Command::StreamOpen { config } => Some(config),
                _ => None,
            })
            .expect("a stream to open");
        c.input_device = ac2_proto::model::DeviceSelector::Id {
            id: ac2_proto::model::DeviceId("no such device".into()),
        };
        c.output_device = c.input_device.clone();
        c
    };
    vec![
        (
            Request::Call {
                cmd: Command::MeasStart { meas },
                what: "TF 9 started".into(),
            },
            "TF 9 not started",
            "not confirmed: TF 9 started",
        ),
        (
            Request::Call {
                cmd: Command::MeasDelete {
                    meas,
                    traces: ac2_proto::model::OwnedTraces::Delete,
                },
                what: "TF 9 deleted".into(),
            },
            "not done: TF 9 deleted",
            "not confirmed: TF 9 deleted",
        ),
        (
            Request::Call {
                cmd: Command::MeasVisible(ac2_proto::MeasVisibleArgs {
                    meas,
                    visible: false,
                }),
                what: "TF 9 hidden: it keeps measuring · A shows it".into(),
            },
            "TF 9 not hidden",
            "not confirmed: TF 9 hidden",
        ),
        (
            Request::Call {
                cmd: Command::MeasOffset {
                    meas,
                    offset: ac2_proto::units::Db(1.0),
                },
                what: "TF 9: +1 dB".into(),
            },
            "not done: TF 9: +1 dB",
            "not confirmed: TF 9: +1 dB",
        ),
        (
            Request::Act {
                cmd: Command::MeasStop { meas },
                done: "TF 9 at rest".into(),
                quiet: true,
                failed: "TF 9 not at rest".into(),
            },
            "TF 9 not at rest",
            "not confirmed: TF 9 at rest",
        ),
        (
            Request::ServerCall {
                cmd: Command::AuthRevoke {
                    name: "nobody".into(),
                },
                what: "a revoked".into(),
                failed: "a not revoked".into(),
            },
            "a not revoked",
            "not confirmed: a revoked",
        ),
        (
            Request::OpenStream {
                config: config(),
                inputs: Vec::new(),
                pairs: Vec::new(),
                what: "audio I/O open on b".into(),
            },
            "audio I/O not open on b",
            "not confirmed: audio I/O open on b",
        ),
        (
            Request::RemoteStream {
                pair: None,
                config: config(),
                what: "c added".into(),
            },
            "not done: c added",
            "not confirmed: c added",
        ),
        (
            Request::Capture {
                slot: 1,
                items: vec![ac2_ui::conn::CaptureItem {
                    meas,
                    label: "TF 9".into(),
                    name: "TF 9 S1".into(),
                    replace: None,
                }],
            },
            "TF 9 NotDone",
            "TF 9 NoAnswer",
        ),
    ]
}

/// What `conn` says of each of [`said_requests`], sorted.
fn said_of_each(conn: &Conn) -> Vec<String> {
    let requests = said_requests();
    let n = requests.len();
    for (r, ..) in requests {
        conn.send(r);
    }
    let mut said = Vec::new();
    wait_for(conn, "every request answered", |e| {
        match e {
            ConnEvent::Reply {
                what,
                result: Err(_),
            }
            | ConnEvent::Server {
                what: Some(what),
                result: Err(_),
            }
            | ConnEvent::MeasEdited {
                what,
                result: Err(_),
                ..
            } => said.push(what.clone()),
            ConnEvent::Captured { results, .. } => {
                for (label, r) in results {
                    let how = r.as_ref().err().map(|(how, _)| *how);
                    said.push(format!("{label} {:?}", how.expect("not captured")));
                }
            }
            _ => {}
        }
        said.len() == n
    });
    said.sort();
    said
}

/// Refused, or asked while not connected: not done. Sent to a daemon that went silent: not
/// confirmed, since it may have been.
#[test]
fn a_request_nobody_answered_is_not_said_to_be_undone() -> R {
    let words = |pick: fn(&(Request, &'static str, &'static str)) -> &'static str| {
        let mut w: Vec<_> = said_requests().iter().map(|r| pick(r).to_owned()).collect();
        w.sort();
        w
    };
    let (not_done, not_confirmed) = (words(|r| r.1), words(|r| r.2));

    let nobody = TcpListener::bind("127.0.0.1:0")?;
    let at = format!("tcp://{}", nobody.local_addr()?);
    let away = link(Endpoints {
        ctrl: at.clone(),
        data: at,
    })?;
    wait_for(&away, "not connected", |e| {
        matches!(e, ConnEvent::Failed { .. })
    });
    assert_eq!(said_of_each(&away), not_done, "never sent");

    let rig = Relayed::new(Setup::Demo)?;
    let mut config = rig.config();
    config.retry = ac2_client::Retry {
        timeout: Duration::from_millis(500),
        retries: 1,
    };
    let conn = link_with(config)?;
    wait_for(&conn, "connected", |e| {
        matches!(e, ConnEvent::Connected { .. })
    });
    assert_eq!(said_of_each(&conn), not_done, "refused");
    rig.relay.freeze(true);
    assert_eq!(said_of_each(&conn), not_confirmed, "unanswered");
    Ok(())
}
