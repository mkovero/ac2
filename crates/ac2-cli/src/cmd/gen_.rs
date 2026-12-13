//! `gen <signal>` (foreground, holds the lease), `gen stop` (universal) and `gen ceiling`
//! (the system max level).
//!
//! Safety: the level is a required typed dBFS value, checked against the daemon's ceiling
//! before the lease is even acquired. The command acquires and *arms* (arming does not
//! emit); only Enter fires. Esc, q, Ctrl-C, end of input, losing the lease or any error
//! stops output and releases the lease; if the process dies instead, the daemon's 1.5 s
//! lease expiry fades the output out. `--for` and `--until-stopped` replace only the keys
//! (fire at once, stop on time or on a signal), every other check stays.

use ac2_proto::{GenCeilingArgs, GenCeilingBoundArgs};
use std::io::IsTerminal;

use ac2_client::{Client, LeaseLost, OnDrop, StimulusLease, expect_body};
use ac2_proto::model::{
    BandLimit, BinLock, FilterOrder, GenKey, GenWhich, Generator, GeneratorSettings, MeasKind,
    Signal, State, StimSignal,
};
use ac2_proto::units::{MeasId, Rev, Samples};
use ac2_proto::{Command, ReplyBody};
use serde_json::json;
use tokio::sync::mpsc;

use super::connect;
use crate::CliError;
use crate::args::{Cli, GenCmd, GenOpts, SlopeArg};
use crate::output::Out;
use crate::watch::{Key, RawTerm, quit_signal};
use ac2_scene::bin_lock::{self, Fired, LockShown};
use ac2_scene::rig;
use ac2_scene::unit_text::LevelDbfs;
use ac2_scene::unit_text::channels_text;
use hold::{Until, unattended};
use std::time::Duration;

mod hold;

/// The settings `gen` would send, validated without a daemon.
pub fn settings(cmd: &GenCmd) -> Result<Option<(GeneratorSettings, bool)>, CliError> {
    let (signal, opts): (Signal, &GenOpts) = match cmd {
        GenCmd::Stop | GenCmd::Ceiling { .. } | GenCmd::Bound { .. } => return Ok(None),
        GenCmd::Pink(o) => (Signal::Pink, o),
        GenCmd::White(o) => (Signal::White, o),
        GenCmd::Sine {
            freq,
            as_typed,
            opts,
        } => (
            Signal::Sine {
                freq: freq.0,
                on_bin: !as_typed,
            },
            opts,
        ),
        GenCmd::PeriodicPink { period, opts } => {
            let p = period.0;
            if !(1024..=(1 << 22)).contains(&p) || (p & (p - 1)) != 0 {
                return Err(CliError::Usage(
                    "--period must be a power of two, 1024 … 4194304 samples".into(),
                ));
            }
            (Signal::PeriodicPink { period: Samples(p) }, opts)
        }
    };
    let noise = !matches!(signal, Signal::Sine { .. });
    let band = match (opts.hp, opts.lp) {
        (None, None) => None,
        _ if !noise => {
            return Err(CliError::Usage(
                "--hp/--lp apply to noise signals only".into(),
            ));
        }
        (hp, lp) => {
            if let (Some(h), Some(l)) = (hp, lp)
                && h.0.0 >= l.0.0
            {
                return Err(CliError::Usage("--hp must be below --lp".into()));
            }
            Some(BandLimit {
                highpass: hp.map(|f| f.0),
                lowpass: lp.map(|f| f.0),
                order: match opts.slope {
                    SlopeArg::Db12 => FilterOrder::Second,
                    SlopeArg::Db24 => FilterOrder::Fourth,
                },
            })
        }
    };
    if opts.outputs.0.is_empty() {
        return Err(CliError::Usage("--out needs at least one channel".into()));
    }
    Ok(Some((
        GeneratorSettings {
            signal,
            level: opts.level.0,
            band,
            outputs: opts.outputs.0.clone(),
        },
        opts.force,
    )))
}

/// What the firing line names: the measurements by name, and whether a spectrum runs.
pub(crate) struct Known {
    names: Vec<(MeasId, String)>,
    spectra_running: bool,
}

impl Known {
    pub(crate) fn of(st: &State) -> Self {
        Self {
            names: st
                .measurements
                .iter()
                .map(|m| (m.id, m.config.name.clone()))
                .collect(),
            spectra_running: st
                .measurements
                .iter()
                .any(|m| m.running && matches!(m.config.kind, MeasKind::Spectrum { .. })),
        }
    }
}

/// The sine `lease`'s own generator fires as the daemon plays it: `1000.49 Hz · on bin`,
/// `1000 Hz · as typed`, `1000 Hz · no spectrum running, played as typed`; `None` for any
/// other signal.
pub(crate) fn played(g: &Generator, lease: Rev, known: &Known) -> Option<LockShown> {
    let own = g.gen_of(GenKey::Adhoc { lease })?;
    let Some(StimSignal::Sine { freq, on_bin, .. }) = own.kind.spec().map(|s| s.signal) else {
        return None;
    };
    let locks: Vec<(String, BinLock)> = g
        .bin_lock
        .iter()
        .map(|b| {
            let name = known
                .names
                .iter()
                .find(|(id, _)| *id == b.meas)
                .map_or_else(|| b.meas.0.to_string(), |(_, n)| n.clone());
            (name, b.lock)
        })
        .collect();
    let fired = own.played.map(|played| Fired {
        played,
        locks: &locks,
        fs: None,
        spectra_running: known.spectra_running,
    });
    Some(bin_lock::shown(freq, on_bin, fired.as_ref()))
}

fn signal_text(s: &GeneratorSettings) -> String {
    let sig = match s.signal {
        Signal::White => "white noise".to_owned(),
        Signal::Pink => "pink noise".to_owned(),
        Signal::PeriodicPink { period } => format!("periodic pink ({} samples)", period.0),
        // To the hundredth of a hertz, as the app's top bar and the harmonics plate print
        // it: a sine on an FFT bin is told from the round number beside it.
        Signal::Sine { freq, .. } => format!("sine {}", ac2_scene::format::freq_exact(freq.0)),
    };
    format!(
        "{sig} at {} on out {}",
        ac2_scene::format::dbfs(s.level.0),
        channels_text(&s.outputs)
    )
}

#[derive(Debug)]
pub(crate) enum Input {
    Key(Key),
    Eof,
}

/// Enter / quit from the terminal (raw mode) or, when stdin is not a terminal, from lines:
/// an empty line is Enter, `q` or end of input is quit.
pub(crate) fn input() -> Result<(Option<RawTerm>, mpsc::UnboundedReceiver<Input>), CliError> {
    let (tx, rx) = mpsc::unbounded_channel();
    if std::io::stdin().is_terminal() {
        let (term, mut keys) = RawTerm::enter(false)?;
        tokio::spawn(async move {
            while let Some(k) = keys.recv().await {
                if tx.send(Input::Key(k)).is_err() {
                    return;
                }
            }
        });
        Ok((Some(term), rx))
    } else {
        std::thread::spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match std::io::stdin().read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(Input::Eof);
                        return;
                    }
                    Ok(_) => {
                        let k = match line.trim() {
                            "q" | "quit" | "stop" => Key::Quit,
                            _ => Key::Enter,
                        };
                        if tx.send(Input::Key(k)).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Ok((None, rx))
    }
}

pub(crate) fn say(
    out: &mut Out<'_>,
    raw: bool,
    event: &str,
    human: &str,
    extra: serde_json::Value,
) {
    if out.json {
        let mut j = json!({ "event": event });
        if let (Some(o), serde_json::Value::Object(e)) = (j.as_object_mut(), extra) {
            o.extend(e);
        }
        let _ = out.json_line(&j);
    } else {
        // Raw mode needs explicit carriage returns.
        let nl = if raw { "\r\n" } else { "\n" };
        let _ = write!(out.w, "{}{nl}", human.replace('\n', nl));
        let _ = out.w.flush();
    }
}

/// `gen ceiling [LEVEL] [--yes]`.
async fn ceiling(
    cli: &Cli,
    level: Option<LevelDbfs>,
    yes: bool,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let g = c.snapshot().await?.state.generator;
    let Some(LevelDbfs(to)) = level else {
        return show_ceiling(&g, out);
    };
    if to.0 > g.ceiling.0 && !yes {
        return Err(CliError::Refused(format!(
            "raising the system max level from {} to {} needs --yes",
            ac2_scene::format::dbfs(g.ceiling.0),
            ac2_scene::format::dbfs(to.0)
        )));
    }
    let (r, warnings) = c
        .call_warned(Command::GenCeiling(GenCeilingArgs {
            ceiling: to,
            confirm_raise: yes,
        }))
        .await?;
    super::osc::note_warnings(&c, &warnings, out).await;
    let now = expect_body!("gen.ceiling", r, ReplyBody::Generator(g) => g)?;
    out.emit(
        &json!({
            "ceiling": now.ceiling.0,
            "bound": now.ceiling_bound.0,
            "previous": g.ceiling.0,
            "stopped": g.armed_or_firing() && !now.armed_or_firing(),
        }),
        || {
            let mut s = rig::ceiling_changed(g.ceiling, now.ceiling);
            if g.armed_or_firing() && !now.armed_or_firing() {
                s.push_str("; the stimulus above it was stopped");
            }
            s
        },
    )?;
    Ok(())
}

/// The system max level in force with its bound (`gen ceiling`, `gen bound`).
fn show_ceiling(g: &Generator, out: &mut Out<'_>) -> Result<(), CliError> {
    let change = rig::ceiling_change(g);
    out.emit(
        &json!({
            "ceiling": g.ceiling.0,
            "bound": g.ceiling_bound.0,
            "bound_at_start": g.ceiling_bound_at_start.0,
            "changed": change,
        }),
        || {
            let mut s = format!("system max level {}", rig::ceiling_line(g));
            if let Some(ch) = &change {
                s.push_str(&format!(" ({ch})"));
            }
            s
        },
    )?;
    Ok(())
}

/// `gen bound [LEVEL --confirm LEVEL]`.
async fn bound(
    cli: &Cli,
    level: Option<LevelDbfs>,
    confirm: Option<LevelDbfs>,
    out: &mut Out<'_>,
) -> Result<(), CliError> {
    let c = connect(cli, false).await?;
    let g = c.snapshot().await?.state.generator;
    let (Some(LevelDbfs(to)), Some(LevelDbfs(confirm))) = (level, confirm) else {
        return show_ceiling(&g, out);
    };
    let (r, warnings) = c
        .call_warned(Command::GenCeilingBound(GenCeilingBoundArgs {
            ceiling_bound: to,
            confirm,
        }))
        .await?;
    super::osc::note_warnings(&c, &warnings, out).await;
    let now = expect_body!("gen.ceiling_bound", r, ReplyBody::Generator(g) => g)?;
    let stopped = g.armed_or_firing() && !now.armed_or_firing();
    out.emit(
        &json!({
            "ceiling": now.ceiling.0,
            "bound": now.ceiling_bound.0,
            "bound_at_start": now.ceiling_bound_at_start.0,
            "previous_bound": g.ceiling_bound.0,
            "stopped": stopped,
        }),
        || {
            let mut s = format!("system max level {}", rig::ceiling_line(&now));
            if stopped {
                s.push_str("; the stimulus above it was stopped");
            }
            // An open stream's output limit is fixed when it opens and only ever tightened.
            if now.ceiling_bound.0 > g.ceiling_bound.0 {
                s.push_str("\nan open stream keeps the earlier bound until audio I/O is reopened");
            }
            s
        },
    )?;
    Ok(())
}

pub(crate) async fn run(cli: &Cli, cmd: &GenCmd, out: &mut Out<'_>) -> Result<(), CliError> {
    if let GenCmd::Ceiling { level, yes } = cmd {
        return ceiling(cli, *level, *yes, out).await;
    }
    if let GenCmd::Bound { level, confirm } = cmd {
        return bound(cli, *level, *confirm, out).await;
    }
    let Some((settings, force)) = settings(cmd)? else {
        let c = connect(cli, false).await?;
        let r = c
            .call(Command::GenStop {
                which: GenWhich::All,
            })
            .await?;
        let rev = expect_body!("gen.stop", r, ReplyBody::Generator(g) => g.rev)?;
        out.emit(&json!({ "stopped": true, "rev": rev }), || {
            "stopped: output faded out and disarmed".to_owned()
        })?;
        return Ok(());
    };
    let until = match gen_opts(cmd) {
        Some(o) if o.until_stopped => Some(Until::Stopped),
        Some(GenOpts { for_: Some(t), .. }) if t.0.0 > 0.0 => {
            Some(Until::Elapsed(Duration::from_secs_f64(t.0.0)))
        }
        Some(GenOpts { for_: Some(_), .. }) => {
            return Err(CliError::Usage("--for needs a duration above zero".into()));
        }
        _ => None,
    };
    // An unattended hold learns that another client stopped its generator only from the
    // mirrored state, so it mirrors; the keyed mode reads keys, not state.
    let c = connect(cli, until.is_some()).await?;
    let st = c.snapshot().await?.state;
    let ceiling = st.generator.ceiling;
    if settings.level.0 > ceiling.0 {
        return Err(CliError::Refused(format!(
            "level {} is above the daemon's ceiling {}",
            ac2_scene::format::dbfs(settings.level.0),
            ac2_scene::format::dbfs(ceiling.0)
        )));
    }
    if st.stream.open.is_none() {
        return Err(CliError::Usage(
            "no audio I/O open; open it with `ac2 stream open`".into(),
        ));
    }
    let Some(until) = until else {
        let lease = c.acquire_lease(force, OnDrop::StopAndRelease).await?;
        let keys = input()?;
        return foreground(&c, lease, settings, out, keys).await;
    };
    // Spawned so the signal handlers are in place before anything is armed: a SIGTERM
    // during the arm or the fire then stops cleanly instead of killing the process.
    let quit = tokio::spawn(quit_signal());
    let lease = c.acquire_lease(force, OnDrop::StopAndRelease).await?;
    unattended(&c, lease, settings, out, until, async {
        let _ = quit.await;
    })
    .await
}

fn gen_opts(cmd: &GenCmd) -> Option<&GenOpts> {
    match cmd {
        GenCmd::Pink(o) | GenCmd::White(o) => Some(o),
        GenCmd::PeriodicPink { opts, .. } | GenCmd::Sine { opts, .. } => Some(opts),
        GenCmd::Stop | GenCmd::Ceiling { .. } | GenCmd::Bound { .. } => None,
    }
}

async fn foreground(
    c: &Client,
    mut lease: StimulusLease,
    settings: GeneratorSettings,
    out: &mut Out<'_>,
    (term, mut rx): (Option<RawTerm>, mpsc::UnboundedReceiver<Input>),
) -> Result<(), CliError> {
    lease.arm(settings.clone()).await?;
    let what = signal_text(&settings);
    let raw = term.is_some();
    say(
        out,
        raw,
        "armed",
        &format!("ARMED  {what}\nEnter: fire / hold   Esc, q, Ctrl-C: stop"),
        json!({ "settings": settings, "client_id": c.client_id() }),
    );
    let quit = quit_signal();
    tokio::pin!(quit);
    let mut firing = false;
    let outcome: Result<(), CliError> = loop {
        tokio::select! {
            _ = &mut quit => break Ok(()),
            lost = lease.wait_lost() => {
                let LeaseLost::Refused { msg, .. } = &lost;
                say(out, raw, "lost", &format!("LEASE LOST: {msg}"), json!({ "reason": msg }));
                break Err(CliError::Refused(format!("stimulus lease lost: {msg}")));
            }
            i = rx.recv() => match i {
                None | Some(Input::Eof) | Some(Input::Key(Key::Quit)) => break Ok(()),
                Some(Input::Key(Key::Enter)) => {
                    firing = !firing;
                    // Holding re-arms what was armed: silent, the same settings.
                    let r = if firing { lease.fire().await } else { lease.arm(settings.clone()).await };
                    match r {
                        // A sine says what the daemon plays it at, and whether on a bin.
                        // The spectra as they run at this fire, not as when the sine was asked.
                        Ok(g) if firing => {
                            if let Err(e) = say_firing(c, &lease, &g, &what, out, raw).await {
                                break Err(e);
                            }
                        }
                        Ok(_) => say(out, raw, "holding", "HOLD   armed, not emitting", json!({})),
                        Err(e) => break Err(e.into()),
                    }
                }
            },
        }
    };
    let lost = lease.lost().is_some();
    let end = lease.end().await;
    drop(term);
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

/// The firing line: a sine says what the daemon plays it at, and whether on a bin, by the
/// spectra as they run at this fire, not as when the sine was asked.
async fn say_firing(
    c: &Client,
    lease: &StimulusLease,
    g: &Generator,
    what: &str,
    out: &mut Out<'_>,
    raw: bool,
) -> Result<(), CliError> {
    let known = Known::of(&c.snapshot().await?.state);
    let own = GenKey::Adhoc { lease: lease.id() };
    match played(g, lease.id(), &known) {
        Some(l) => say(
            out,
            raw,
            "firing",
            &format!("FIRING {what}: {}", l.line()),
            json!({
                "played": g.gen_of(own).and_then(|o| o.played),
                "bin_lock": g.bin_lock,
            }),
        ),
        None => say(out, raw, "firing", &format!("FIRING {what}"), json!({})),
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use ac2_client::{ClientConfig, Endpoints};
    use ac2_proto::model::{DeviceSelector, Generator, SpecResolution, StreamConfig};
    use ac2_proto::units::Dbfs;

    use super::*;
    use ac2_scene::unit_text::{Channels, LevelDbfs};

    pub(crate) type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

    pub(crate) fn generator(c: &Client) -> Option<Generator> {
        c.watch()
            .borrow()
            .state
            .as_ref()
            .map(|s| s.generator.clone())
    }

    pub(crate) async fn until(what: &str, mut f: impl FnMut() -> bool) -> R {
        let end = Instant::now() + Duration::from_secs(10);
        while !f() {
            if Instant::now() > end {
                return Err(format!("timed out waiting for {what}").into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Ok(())
    }

    /// The daemon on its simulated rig (no audio leaves the process), a stream open on
    /// both outputs.
    pub(crate) async fn daemon() -> R<(ac2d::Handle, Client)> {
        let listen = ac2d::Listen::apart();
        let backend = Arc::new(ac2d::fake_rig()?);
        let mut config = ac2d::DaemonConfig::new(backend, listen, -10.0);
        // The host's clock never decides a test: a synchronised clock, an RTC agreeing.
        config.system_clock =
            ac2d::SystemClockSource::Stated(ac2_proto::model::SystemClock::Synced {
                maxerror_us: 1000,
            });
        config.rtc = ac2d::RtcSource::Following(ac2d::FollowingRtc::new(0, 0));
        let h = ac2d::Daemon::start(config)?;
        let ep = Endpoints {
            ctrl: h.ctrl_endpoint().to_owned(),
            data: h.data_endpoint().to_owned(),
        };
        let c = Client::connect(ClientConfig::new(ep, "gen-test")).await?;
        c.wait_synced(Duration::from_secs(5)).await?;
        c.call(Command::StreamOpen {
            config: StreamConfig {
                backend: None,
                input_device: DeviceSelector::Default,
                output_device: DeviceSelector::Default,
                input_channels: vec![0],
                spare_inputs: 0,
                output_channels: 2,
                sample_rate_hz: None,
                buffer_frames: None,
                loopback: None,
                remote_inputs: Vec::new(),
                link_offset: None,
                stimulus_outputs: Vec::new(),
            },
        })
        .await?;
        Ok((h, c))
    }

    /// A bin of the shortest FFT among several spectra is a bin of each of them, as the
    /// analyzer judges it: every length the daemon takes and the multi-resolution
    /// spectrum's longest window are powers of two, so the shorter's bins are among the
    /// longer's.
    #[test]
    fn a_bin_of_the_shortest_fft_is_a_bin_of_every_longer_one() {
        use ac2_core::harmonics::is_on_bin;
        use ac2_proto::model::{SpectrumConfig, nearest_bin};
        let lens: Vec<u32> = (0..32)
            .map(|k| 1u32 << k)
            .filter(|n| SpectrumConfig::fft_len_ok(*n))
            .collect();
        assert_eq!(lens.first(), Some(&SpectrumConfig::MIN_FFT_LEN));
        assert_eq!(lens.last(), Some(&SpectrumConfig::MAX_FFT_LEN));
        for fs in [8000.0, 44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
            let all: Vec<SpecResolution> = lens
                .iter()
                .map(|&fft_len| SpecResolution::Fixed { fft_len })
                .chain([SpecResolution::MULTI])
                .collect();
            assert!(SpecResolution::MULTI.sine_fft_len(fs).is_power_of_two());
            assert_eq!(SpecResolution::shared_sine_fft_len([], fs), None);
            for shortest in &all {
                // This one with every one at least as long.
                let n = shortest.sine_fft_len(fs);
                let with: Vec<SpecResolution> = all
                    .iter()
                    .copied()
                    .filter(|r| r.sine_fft_len(fs) >= n)
                    .collect();
                assert_eq!(
                    SpecResolution::shared_sine_fft_len(with.iter().rev().copied(), fs),
                    Some(n)
                );
                for f in [19.9, 997.0, 1000.0, 12_345.678, 0.45 * fs] {
                    let bin = nearest_bin(f, fs, n);
                    assert_eq!(bin, shortest.nearest_bin(f, fs));
                    for r in &with {
                        assert!(
                            is_on_bin(bin, fs, r.sine_fft_len(fs)),
                            "{f} Hz at {fs}: bin {bin} of {n} points is off the bins of {r:?}"
                        );
                    }
                }
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn arm_enter_fires_quit_stops_and_releases() -> R {
        let (_h, c) = daemon().await?;
        let opts = GenOpts {
            outputs: Channels(vec![0, 1]),
            level: LevelDbfs(Dbfs(-30.0)),
            hp: None,
            lp: None,
            slope: SlopeArg::Db24,
            force: false,
            for_: None,
            until_stopped: false,
        };
        let (settings, _) = settings(&GenCmd::Pink(opts))?.ok_or("no settings")?;
        let lease = c.acquire_lease(false, OnDrop::StopAndRelease).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut buf = Vec::new();
        let mut out = Out::new(true, &mut buf);
        let drive = async {
            until("armed", || {
                generator(&c).is_some_and(|g| g.generators.iter().any(|o| o.armed))
            })
            .await?;
            // Arming alone never emits.
            assert!(generator(&c).is_some_and(|g| !g.firing()));
            tx.send(Input::Key(Key::Enter))?;
            until("firing", || generator(&c).is_some_and(|g| g.firing())).await?;
            tx.send(Input::Key(Key::Quit))?;
            R::Ok(())
        };
        let (ran, drove) =
            tokio::join!(foreground(&c, lease, settings, &mut out, (None, rx)), drive);
        drove?;
        ran?;
        // Stopped, disarmed and released.
        until("released", || {
            generator(&c).is_some_and(|g| g.generators.is_empty() && g.leases.is_empty())
        })
        .await?;
        let text = String::from_utf8(buf)?;
        let events: Vec<String> = text
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .filter_map(|v| v["event"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(events, ["armed", "firing", "stopped"]);
        Ok(())
    }

    /// `gen sine` armed, fired and quit on `c`: what it printed.
    async fn fire_sine(c: &Client, as_typed: bool, json: bool) -> R<String> {
        let opts = GenOpts {
            outputs: Channels(vec![0]),
            level: LevelDbfs(Dbfs(-30.0)),
            hp: None,
            lp: None,
            slope: SlopeArg::Db24,
            force: false,
            for_: None,
            until_stopped: false,
        };
        let cmd = GenCmd::Sine {
            freq: ac2_scene::unit_text::Freq(ac2_proto::units::Hz(1000.0)),
            as_typed,
            opts,
        };
        let (settings, _) = settings(&cmd)?.ok_or("no settings")?;
        let lease = c.acquire_lease(false, OnDrop::StopAndRelease).await?;
        let (tx, rx) = mpsc::unbounded_channel();
        let mut buf = Vec::new();
        let mut out = Out::new(json, &mut buf);
        let drive = async {
            until("armed", || {
                generator(c).is_some_and(|g| g.generators.iter().any(|o| o.armed))
            })
            .await?;
            tx.send(Input::Key(Key::Enter))?;
            until("firing", || generator(c).is_some_and(|g| g.firing())).await?;
            tx.send(Input::Key(Key::Quit))?;
            R::Ok(())
        };
        let (ran, drove) =
            tokio::join!(foreground(c, lease, settings, &mut out, (None, rx)), drive);
        drove?;
        ran?;
        until("released", || {
            generator(c).is_some_and(|g| g.leases.is_empty())
        })
        .await?;
        Ok(String::from_utf8(buf)?)
    }

    /// `gen sine` locks by default: the daemon plays it on the nearest bin of the running
    /// spectrum, and the firing line says so; with no spectrum, or `--as-typed`, it plays
    /// the frequency typed and says why.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sine_fires_on_a_bin_unless_as_typed() -> R {
        use ac2_proto::model::{MeasConfig, MeasKind, MeasScope, Played, SpectrumConfig};
        let (_h, c) = daemon().await?;
        let text = fire_sine(&c, false, false).await?;
        assert!(
            text.contains("FIRING sine 1000 Hz at −30.0 dBFS on out 1: 1000 Hz · no spectrum running, played as typed"),
            "{text}"
        );

        let r = c
            .call(Command::MeasCreate {
                config: MeasConfig {
                    scope: MeasScope::Session,
                    name: "fft".into(),
                    kind: MeasKind::Spectrum {
                        config: SpectrumConfig {
                            resolution: SpecResolution::Fixed { fft_len: 4096 },
                            ..SpectrumConfig::on_input(0)
                        },
                    },
                    stimulus: None,
                },
            })
            .await?;
        let id = expect_body!("meas.create", r, ReplyBody::Measurement(m) => m.id)?;
        c.call(Command::MeasStart { meas: id }).await?;
        let fs = c
            .snapshot()
            .await?
            .state
            .stream
            .open
            .ok_or("no stream")?
            .sample_rate_hz;
        let bin = (1000.0 * 4096.0 / f64::from(fs)).round() * f64::from(fs) / 4096.0;
        let text = fire_sine(&c, false, true).await?;
        let firing: serde_json::Value = text
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .find(|v| v["event"] == "firing")
            .ok_or("no firing line")?;
        let played: Played = serde_json::from_value(firing["played"].clone())?;
        assert_eq!(
            played,
            Played {
                freq: ac2_proto::units::Hz(bin),
                bins_of: Some(4096)
            }
        );
        let text = fire_sine(&c, false, false).await?;
        assert!(
            text.contains(&format!(
                ": {} · on bin",
                ac2_scene::format::freq_exact(bin)
            )),
            "{text}"
        );

        let text = fire_sine(&c, true, false).await?;
        assert!(text.contains(": 1000 Hz · as typed"), "{text}");
        Ok(())
    }
}
