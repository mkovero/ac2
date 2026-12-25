//! Several generators from the app against the real daemon, on a simulated device with a
//! loop of its own per output: each measurement's generator plays on its own outputs while
//! the bar follows focus, a chip's stop silences one alone, and one sine on the loopback
//! feeds every transfer referenced to it beside another measurement's noise.

use super::harness::{Cli, Driver, NAME, R};
use ac2_e2e::{Setup, SimDaemon, sim_daemon_with};
use ac2_proto::model::{
    GenKey, GenKind, GenWhich, GeneratorSettings, MeasConfig, MeasKind, MeasScope, Signal,
    StimSpec, TransferConfig,
};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{Dbfs, Hz, MeasId};
use ac2_proto::{Command, FrameData};
use ac2_scene::top_bar::Tone;
use ac2_ui::state::{AppState, BarMsg, Msg, Overlay, PaneKind, StimPhase};
use std::sync::Arc;

/// Frames from an output to its loop's input.
const LOOP: u32 = 32;
/// The transfer column at 1 kHz.
const MID: usize = 336;

/// Three outputs, four inputs: out 1 loops to in 1 (the loopback), out 2 reaches in 2 at
/// −6 dB and in 3 at −12 dB, out 3 loops to in 4.
fn device() -> R<Arc<dyn ac2_audio::Backend>> {
    use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
    let b = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: 4,
        outputs: 3,
        paths: vec![
            FakePath::loopback(0, 0, LOOP),
            FakePath::acoustic(1, 1, LOOP + 240, vec![0.5], 1e-5),
            FakePath::acoustic(1, 2, LOOP + 480, vec![0.25], 1e-5),
            FakePath::loopback(2, 3, LOOP),
        ],
        ..FakeConfig::default()
    })?;
    Ok(Arc::new(b))
}

/// The daemon on [`device`], its stream open on every input and output, out 1 → in 1 the
/// loopback; `meas` created and started, each a transfer `(name, reference, measurement,
/// stimulus)`; the app connected and holding them.
fn rig(meas: &[(&str, u16, u16, Option<StimSpec>)]) -> R<(SimDaemon, Driver)> {
    rig_on(device()?, meas)
}

/// [`rig`] on device `dev`.
fn rig_on(
    dev: Arc<dyn ac2_audio::Backend>,
    meas: &[(&str, u16, u16, Option<StimSpec>)],
) -> R<(SimDaemon, Driver)> {
    let daemon = sim_daemon_with(Setup::Empty, |c| {
        c.backends = vec![Arc::clone(&dev)];
        // A loaded host can hold the app back past the default lease, which would end what
        // the test plays.
        c.lease_expiry = std::time::Duration::from_secs(60);
    })?;
    let cli = Cli::connect(daemon.endpoints())?;
    let mut stream = ac2_ui::sim::demo_stream();
    stream.input_channels = vec![0, 1, 2, 3];
    stream.output_channels = 3;
    cli.call(Command::StreamOpen { config: stream })?;
    for (name, reference, measurement, stimulus) in meas {
        cli.call(Command::MeasCreate {
            config: MeasConfig {
                scope: MeasScope::Session,
                name: (*name).into(),
                kind: MeasKind::Transfer {
                    config: TransferConfig::with_inputs(*reference, *measurement),
                },
                stimulus: stimulus.clone(),
            },
        })?;
    }
    let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    d.synced()?;
    d.until("the measurements", |s| s.measurements().len() == meas.len())?;
    for m in d.st.measurements().iter().map(|m| m.id).collect::<Vec<_>>() {
        cli.call(Command::MeasStart { meas: m })?;
    }
    d.until("every measurement running", |s| {
        s.measurements().iter().all(|m| m.running)
    })?;
    Ok((daemon, d))
}

fn spec(signal: Signal, db: f64, outputs: &[u16]) -> StimSpec {
    StimSpec::of(&GeneratorSettings {
        signal,
        level: Dbfs(db),
        band: None,
        outputs: outputs.to_vec(),
    })
}

fn sine() -> Signal {
    Signal::Sine {
        freq: Hz(1000.0),
        on_bin: false,
    }
}

fn id(s: &AppState, name: &str) -> R<MeasId> {
    Ok(s.measurements()
        .iter()
        .find(|m| m.config.name == name)
        .ok_or(format!("no {name}"))?
        .id)
}

/// The transfer pane shows `meas`, which the bar then shows: Space arms its generator,
/// Enter fires it.
fn play(d: &mut Driver, meas: MeasId) -> R {
    // The row first: dropped on another's screen, it would change that one's panes.
    d.send(Msg::SelectMeas(meas));
    let pane = crate::common::pane(&d.st, PaneKind::Transfer);
    d.send(Msg::FocusPane(pane));
    d.drop_meas(pane, meas);
    d.until("the bar on it", |s| {
        s.pane_meas(pane).is_some_and(|m| m.id == meas)
    })?;
    d.key("Space");
    // Enter fires only once the app itself has its arm's reply, which can come after the
    // daemon's state shows it armed.
    d.until("armed", |s| {
        voice(s, meas) == Some(false) && s.rig.stimulus.phase == StimPhase::Armed
    })?;
    d.key("Enter");
    d.until("playing", |s| voice(s, meas) == Some(true))
}

/// Measurement `meas`'s generator: `Some(firing)` while armed or playing.
fn voice(s: &AppState, meas: MeasId) -> Option<bool> {
    s.daemon()?
        .generator
        .gen_of(GenKey::Meas { meas })
        .filter(|g| g.armed || g.firing)
        .map(|g| g.firing)
}

/// Input `ch`'s RMS, dBFS, as the stream's meters read it.
fn rms(s: &AppState, ch: usize) -> Option<f32> {
    let f = s.rig.data.as_ref()?.latest.get(&Topic::StreamLevels)?;
    match &f.frame.data {
        FrameData::StreamLevels(l) => l.rms.get(ch).copied(),
        _ => None,
    }
}

fn near(v: Option<f32>, db: f32) -> bool {
    v.is_some_and(|v| (v - db).abs() < 1.5)
}

fn silent(v: Option<f32>) -> bool {
    v.is_some_and(|v| v < -60.0)
}

/// Measurement `meas`'s transfer magnitude at 1 kHz within half a dB of `db`.
fn tf_at_1k(s: &AppState, meas: MeasId, db: f32) -> bool {
    let topic = Topic::Data {
        meas,
        stream: Stream::Tf,
    };
    s.rig
        .data
        .as_ref()
        .and_then(|d| d.latest.get(&topic))
        .is_some_and(|f| match &f.frame.data {
            FrameData::Tf(tf) => tf
                .mag
                .get(MID)
                .is_some_and(|m| m.is_finite() && (m - db).abs() < 0.5),
            _ => false,
        })
}

/// Two measurements armed and fired from the app in turn, each on an output of its own:
/// both rows red, each loop carries its own generator's signal, the bar shows the focused
/// one's with the other as a chip; the chip's ■ silences that loop alone.
#[test]
fn two_measurements_play_on_distinct_outputs_from_the_app() -> R {
    let (_daemon, mut d) = rig(&[
        ("Sine loop", 0, 1, Some(spec(sine(), -20.0, &[0]))),
        ("Noise loop", 3, 2, Some(spec(Signal::Pink, -30.0, &[2]))),
    ])?;
    let a = id(&d.st, "Sine loop")?;
    let b = id(&d.st, "Noise loop")?;
    play(&mut d, a)?;
    play(&mut d, b)?;
    d.until("each loop its own signal", |s| {
        near(rms(s, 0), -20.0) && near(rms(s, 3), -30.0)
    })?;
    let rows = d.st.meas_rows();
    for m in [a, b] {
        let row = rows.iter().find(|r| r.id == m).ok_or("a row")?;
        assert_eq!(row.gen_tone, Some(Tone::Fault), "{}", row.text);
    }
    // The bar is the focused one's, the other a chip.
    let bar = d.st.stim_bar();
    assert_eq!(bar.source.map(|f| f.text).as_deref(), Some("Noise loop"));
    let names: Vec<String> = bar.gen_chips.iter().map(|c| c.name.clone()).collect();
    assert_eq!(names, ["Sine loop"]);
    d.send(Msg::Bar(BarMsg::ChipStop(GenKey::Meas { meas: a })));
    d.until("the sine loop silent, the noise on", |s| {
        voice(s, a).is_none() && silent(rms(s, 0)) && near(rms(s, 3), -30.0)
    })?;
    assert_eq!(voice(&d.st, b), Some(true));
    d.stop()
}

/// The limiter bench: one sine generator on the loopback and a second output, two
/// transfers referenced to the loopback reading the paths from that output, beside a
/// second measurement's noise on an output of its own. Both transfers read against the
/// sine's owner (−6 and −12 dB at its frequency); Esc silences every generator.
#[test]
fn the_limiter_bench() -> R {
    let (_daemon, mut d) = rig(&[
        ("Limiter in", 0, 1, Some(spec(sine(), -20.0, &[0, 1]))),
        ("Limiter out", 0, 2, None),
        ("Room noise", 3, 2, Some(spec(Signal::Pink, -30.0, &[2]))),
    ])?;
    let sine_meas = id(&d.st, "Limiter in")?;
    let other = id(&d.st, "Limiter out")?;
    let noise = id(&d.st, "Room noise")?;
    play(&mut d, sine_meas)?;
    play(&mut d, noise)?;
    d.until("both transfers on the sine, the noise on its loop", |s| {
        tf_at_1k(s, sine_meas, -6.02) && tf_at_1k(s, other, -12.04) && near(rms(s, 3), -30.0)
    })?;
    d.key("Escape");
    d.until("every generator silent", |s| {
        s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
            && silent(rms(s, 0))
            && silent(rms(s, 3))
    })
}

/// Out 1 loops to in 1 and in 2 (what a run plays on and reads), out 2 to in 3, out 3 to
/// in 4.
fn run_device() -> R<Arc<dyn ac2_audio::Backend>> {
    use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
    let b = ac2_audio::FakeBackend::new(FakeConfig {
        drive: FakeDrive::Thread(Pace::Realtime),
        inputs: 4,
        outputs: 3,
        paths: vec![
            FakePath::loopback(0, 0, LOOP),
            FakePath::acoustic(0, 1, LOOP + 240, vec![0.5], 1e-5),
            FakePath::loopback(1, 2, LOOP),
            FakePath::loopback(2, 3, LOOP),
        ],
        ..FakeConfig::default()
    })?;
    Ok(Arc::new(b))
}

/// The run set up by `create` played to its end, then again and stopped by another client:
/// each time its generator ends, and this app's other generator and another client's play
/// on throughout.
fn a_run_ends_alone(create: fn(&mut Driver) -> R) -> R {
    let (daemon, mut d) = rig_on(
        run_device()?,
        &[
            ("Own noise", 0, 2, Some(spec(Signal::Pink, -30.0, &[1]))),
            ("Their noise", 0, 3, Some(spec(Signal::Pink, -30.0, &[2]))),
            ("Run loop", 0, 1, Some(spec(sine(), -20.0, &[0]))),
        ],
    )?;
    let own = id(&d.st, "Own noise")?;
    let theirs = id(&d.st, "Their noise")?;
    let cli = Cli::connect(daemon.endpoints())?;
    let lease = cli.armed_meas_lease(theirs)?;
    cli.block_on(lease.fire_gen(GenKey::Meas { meas: theirs }))?;
    play(&mut d, own)?;
    // A new run plays where the selected measurement does.
    let run_loop = id(&d.st, "Run loop")?;
    d.send(Msg::SelectMeas(run_loop));
    create(&mut d)?;
    for stopped in [false, true] {
        d.until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)?;
        d.key("Enter");
        d.until("the run under way", |s| {
            followed(s)
                && s.rig.stimulus.phase == StimPhase::Firing
                && s.daemon().is_some_and(|x| {
                    let mut gens = x.generator.generators.iter();
                    gens.any(|g| g.firing && matches!(g.kind, GenKind::Run { .. }))
                })
        })?;
        let run = d.st.daemon().and_then(|x| {
            let mut gens = x.generator.generators.iter();
            gens.find_map(|g| match (g.key, &g.kind) {
                (GenKey::Meas { meas }, GenKind::Run { .. }) => Some(meas),
                _ => None,
            })
        });
        let run = run.ok_or("the run's generator")?;
        if stopped {
            cli.call(Command::GenStop {
                which: GenWhich::Gens {
                    gens: vec![GenKey::Meas { meas: run }],
                },
            })?;
        }
        d.until("the run over, its stop answered", |s| {
            !followed(s) && s.rig.stimulus.phase == StimPhase::Idle && voice(s, run).is_none()
        })?;
        // The daemon as it is after that stop, not as last mirrored.
        let ac2_proto::ReplyBody::Generator(g) = cli.call(Command::GenStop {
            which: GenWhich::Gens { gens: Vec::new() },
        })?
        else {
            return Err("no generator".into());
        };
        let firing = |meas| g.gen_of(GenKey::Meas { meas }).is_some_and(|x| x.firing);
        assert!(g.gen_of(GenKey::Meas { meas: run }).is_none(), "{g:?}");
        assert!(firing(own) && firing(theirs), "stopped {stopped}: {g:?}");
        if !stopped {
            // Ended by the daemon itself: the app's stop only makes sure.
            let last = g.last_action.as_ref().ok_or("a last action")?;
            assert_eq!(
                (&last.client, last.r#gen),
                (&None, Some(GenKey::Meas { meas: run }))
            );
            d.key("Space");
            // A dynamics run asks whose rests to play: its own.
            if matches!(d.st.overlay, Overlay::Choose(_)) {
                d.key("Enter");
            }
        }
    }
    d.until("both still heard", |s| {
        near(rms(s, 2), -30.0) && near(rms(s, 3), -30.0)
    })?;
    // Esc is still everything's stop.
    d.key("Escape");
    d.until("every generator silent", |s| {
        s.daemon().is_some_and(|x| !x.generator.armed_or_firing())
    })
}

/// This app follows a run.
fn followed(s: &AppState) -> bool {
    let r = &s.rig;
    r.sweep.run.is_some() || r.dynamics_run.run.is_some() || r.steps_run.run.is_some()
}

#[test]
fn a_sweeps_end_leaves_the_other_generators_playing() -> R {
    a_run_ends_alone(super::harness::arm_a_dialog_sweep)
}

#[test]
fn a_dynamics_runs_end_leaves_the_other_generators_playing() -> R {
    a_run_ends_alone(|d| {
        super::dynamics::create(d)?;
        d.key("Space");
        Ok(())
    })
}

#[test]
fn a_level_steps_runs_end_leaves_the_other_generators_playing() -> R {
    a_run_ends_alone(|d| {
        super::level_steps::create(d)?;
        d.key("Space");
        Ok(())
    })
}
