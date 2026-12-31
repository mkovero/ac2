//! The rig of the display truth tests: a real daemon on fake cables whose gain, noise and
//! non-linearity the test states, and the app beside it. What a pane must read follows from
//! those numbers and the signal's definition alone.

use super::harness::{Cli, DEADLINE, Driver, NAME, R};
use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
use ac2_e2e::{Setup, sim_daemon_with};
use ac2_proto::model::{
    CurveChoice, DepthPolicy, GeneratorSettings, InputKind, InputSetup, MeasConfig, MeasKind,
    MeasScope, Resolution, Signal, StreamConfig, SweepConfig, TfAveraging, TransferConfig,
};
use ac2_proto::units::{DbSpl, Dbfs, Hz, MeasId, Seconds, TraceId, Volts};
use ac2_proto::{Command, ReplyBody};
use ac2_scene::axis::Mapping;
use ac2_scene::meas_list::TreeKey;
use ac2_scene::pane_edit::Edge;
use ac2_scene::primitives::Scene;
use ac2_ui::scenes::Now;
use ac2_ui::state::{PaneId, PaneKind};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Sample rate of the fake device, Hz.
pub const FS: f64 = 48_000.0;

/// The app, a second client and the daemon: dropped in this order.
pub struct Rig {
    pub d: Driver,
    pub cli: Cli,
    _daemon: Box<dyn std::any::Any>,
}

/// A cable of `gain` from output 1 to input `input` (zero-based), one block's worth of
/// delay or less.
pub fn cable(input: u16, gain: f32) -> FakePath {
    FakePath {
        fir: vec![gain],
        ..FakePath::loopback(0, input, 32)
    }
}

/// Two systems into two inputs: the first at 0.8 and 100 samples late on input 2, the second
/// at −0.4 (inverted) and `later` samples after it on input 3; input 1 is the reference.
pub const SYSTEM_A: f64 = 0.8;
pub const SYSTEM_B: f64 = -0.4;
pub const A_FRAMES: u32 = 100;

pub fn two_systems(later: u32) -> R<Rig> {
    two_systems_in_noise(later, 0.0)
}

/// [`two_systems`], each with white noise of its own at its input, `noise_rms` (full scale 1).
pub fn two_systems_in_noise(later: u32, noise_rms: f32) -> R<Rig> {
    let path = |input, gain: f64, delay_frames| FakePath {
        fir: vec![gain as f32],
        ..FakePath::loopback(0, input, delay_frames)
    };
    let paths = vec![
        path(0, 1.0, 0),
        FakePath {
            noise_rms,
            ..path(1, SYSTEM_A, A_FRAMES)
        },
        FakePath {
            noise_rms,
            ..path(2, SYSTEM_B, A_FRAMES + later)
        },
    ];
    Rig::new(3, paths, 1e-6)
}

/// What a sine at `dbfs` peaks at, full scale 1: 0 dBFS is the RMS of a full-scale sine.
pub fn peak_of(dbfs: f64) -> f64 {
    10f64.powf(dbfs / 20.0)
}

/// The gain in dB of the A and C weightings at `f` (IEC 61672-1, Annex E: the poles there,
/// normalised to 0 dB at 1 kHz).
pub fn weighting_db(f: f64) -> (f64, f64) {
    const F1: f64 = 20.598_997;
    const F2: f64 = 107.652_65;
    const F3: f64 = 737.862_23;
    const F4: f64 = 12_194.217;
    let c = |f: f64| F4 * F4 * f * f / ((f * f + F1 * F1) * (f * f + F4 * F4));
    let a = |f: f64| c(f) * f * f / ((f * f + F2 * F2) * (f * f + F3 * F3)).sqrt();
    let db = |r: f64| 20.0 * r.log10();
    (db(a(f) / a(1000.0)), db(c(f) / c(1000.0)))
}

pub fn sine(hz: f64, dbfs: f64) -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Sine {
            freq: Hz(hz),
            on_bin: false,
        },
        level: Dbfs(dbfs),
        band: None,
        outputs: vec![0],
    }
}

/// Pink noise at −20 dBFS on output 1.
pub fn pink() -> GeneratorSettings {
    GeneratorSettings {
        signal: Signal::Pink,
        ..sine(1000.0, -20.0)
    }
}

pub fn now() -> Now {
    Now {
        instant: Instant::now(),
        wall: ac2_proto::units::WallNs(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64),
        ),
    }
}

/// What is drawn at pixel column `x`, read through the level axis `y`: the value of every
/// curve, top to bottom, and the edges (low, high) of every shaded band.
pub fn drawn_at(s: &Scene, y: &Mapping, x: f32) -> (Vec<f64>, Vec<(f64, f64)>) {
    let mut curves: Vec<f64> = s
        .layers
        .iter()
        .flat_map(|l| &l.polylines)
        // The marks and the grid are a few points each.
        .filter(|l| l.points.len() > 20)
        .filter_map(|l| {
            let at = l.points.iter().filter(|p| (p[0] - x).abs() <= 0.5);
            at.map(|p| p[1])
                .filter(|v| v.is_finite())
                .min_by(f32::total_cmp)
        })
        .map(|v| y.from_px(v))
        .collect();
    curves.sort_by(|a, b| b.total_cmp(a));
    let bands = s
        .layers
        .iter()
        .flat_map(|l| &l.bands)
        .filter_map(|b| b.points.iter().find(|p| (p.x - x).abs() <= 0.5))
        .map(|p| (y.from_px(p.y0), y.from_px(p.y1)))
        .collect();
    (curves, bands)
}

/// The number a scene writes at the start of `text` (its minus sign `−`).
pub fn number(text: &str) -> Option<f64> {
    super::truth_spectrum::number_after(text, "")
}

impl Rig {
    /// `paths` on a device whose inputs carry white Gaussian noise of `noise_rms` (full
    /// scale 1), the stream open on inputs 1 … `inputs` with input 1 as the reference.
    pub fn new(inputs: u16, paths: Vec<FakePath>, noise_rms: f32) -> R<Self> {
        Self::wired(inputs, 1, paths, noise_rms)
    }

    /// [`Self::new`] on a device of `outputs` outputs.
    pub fn wired(inputs: u16, outputs: u16, paths: Vec<FakePath>, noise_rms: f32) -> R<Self> {
        let dev: Arc<dyn ac2_audio::Backend> = Arc::new(ac2_audio::FakeBackend::new(FakeConfig {
            drive: FakeDrive::Thread(Pace::Realtime),
            inputs,
            outputs,
            input_noise_rms: noise_rms,
            paths,
            ..FakeConfig::default()
        })?);
        let daemon = sim_daemon_with(Setup::Empty, |c| c.backends = vec![Arc::clone(&dev)])?;
        let cli = Cli::connect(daemon.endpoints())?;
        let mut config = ac2_ui::sim::demo_stream();
        config.input_channels = (0..inputs).collect();
        config.output_channels = outputs;
        if inputs < 2 {
            config.loopback = None;
        }
        cli.call(Command::StreamOpen { config })?;
        let mut d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
        d.synced()?;
        d.until("the stream", |s| s.open_stream().is_some())?;
        Ok(Self {
            d,
            cli,
            _daemon: Box::new(daemon),
        })
    }

    /// A daemon already running, its stream opened as `config`, and an app on it.
    pub fn on(daemon: ac2d::Handle, config: StreamConfig) -> R<Self> {
        let at = ac2_client::Endpoints {
            ctrl: daemon.ctrl_endpoint().into(),
            data: daemon.data_endpoint().into(),
        };
        let cli = Cli::connect(&at)?;
        cli.call(Command::StreamOpen { config })?;
        let mut d = Driver::connect(ac2_client::ClientConfig::new(at, NAME), "a rig")?;
        d.synced()?;
        d.until("the stream", |s| s.open_stream().is_some())?;
        Ok(Self {
            d,
            cli,
            _daemon: Box::new(daemon),
        })
    }

    /// A measurement made as `ac2 meas new` makes it, listed in the app; `start`ed unless
    /// its runs are fired one by one.
    pub fn measure(&mut self, name: &str, kind: MeasKind, start: bool) -> R<MeasId> {
        let config = MeasConfig {
            scope: MeasScope::Session,
            name: name.into(),
            kind,
            stimulus: None,
        };
        let ReplyBody::Measurement(m) = self.cli.call(Command::MeasCreate { config })? else {
            return Err("no measurement".into());
        };
        if start {
            self.cli.call(Command::MeasStart { meas: m.id })?;
        }
        self.d.until(name, |s| s.meas(m.id).is_some())?;
        Ok(m.id)
    }

    /// Measurement `id` dragged to the right edge of the focused pane: a pane of its own,
    /// focused.
    pub fn show(&mut self, id: MeasId) -> PaneId {
        let at = self.d.st.layout.focus;
        self.d.drop_row(TreeKey::Meas(id), at, Some(Edge::Right));
        let p = self.d.st.layout.focus;
        assert_eq!(self.d.st.pane_meas(p).map(|m| m.id), Some(id));
        p
    }

    /// Pumps the link for `time`: a reading settles, or a known time passes.
    pub fn wait(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.d.pump();
            std::thread::sleep(Duration::from_millis(10));
        }
        self.d.pump();
    }

    /// Input `channel` calibrated as `ac2 cal spl`: the tone playing on it is `spl`.
    pub fn calibrate_mic(&mut self, channel: u16, spl: f64) -> R {
        self.calibrate(&Command::CalSpl {
            channel,
            mic: "Truth mic".into(),
            calibrator_level: DbSpl(spl),
            calibrator_freq: Hz(1000.0),
        })
    }

    /// Input `channel` calibrated as `ac2 cal line`: the tone playing on it is `volts` RMS.
    pub fn calibrate_line(&mut self, channel: u16, volts: f64) -> R {
        self.calibrate(&Command::CalLine {
            channel,
            volts: Volts(volts),
        })
    }

    /// The transfer of input `input` over input 1, its delay set to the path's own `frames`.
    pub fn transfer(&mut self, name: &str, input: u16, frames: u32) -> R<MeasId> {
        let config = TransferConfig {
            resolution: Resolution::FortyEighth.into(),
            averaging: TfAveraging::Fifo { blocks: 8 },
            depth: DepthPolicy::FastLf {
                max_settle_s: Seconds(1.0),
            },
            ..TransferConfig::with_inputs(0, input)
        };
        let meas = self.measure(name, MeasKind::Transfer { config }, true)?;
        self.cli.call(Command::DelaySet(ac2_proto::DelaySetArgs {
            meas,
            delay: Seconds(f64::from(frames) / FS),
        }))?;
        Ok(meas)
    }

    /// `config` swept once, shown in the focused pane, its trace stored.
    pub fn sweep(&mut self, config: SweepConfig) -> R<(PaneId, TraceId)> {
        let meas = self.measure("Sweep", MeasKind::Sweep { config }, false)?;
        let pane = self.d.st.layout.focus;
        // A transfer pane would keep its kind and draw the sweep's response alone.
        self.d.st.layout.view_mut(pane).ok_or("no pane")?.kind = PaneKind::Distortion;
        self.d.drop_meas(pane, meas);
        let lease = self.cli.armed_meas_lease(meas)?;
        self.cli.call(Command::SweepRun(ac2_proto::SweepRunArgs {
            lease_token: lease.token(),
            meas,
            name: None,
        }))?;
        self.d.until("the sweep stored", |s| {
            s.rig.traces.values().any(|(t, _)| t.sweep.is_some())
        })?;
        let trace = *self.d.st.rig.traces.keys().next().ok_or("no trace")?;
        Ok((pane, trace))
    }

    /// `file` imported as curve `label` of input `channel`'s mic, as `ac2 cal curve import`
    /// does: the mic's only curve, so in use at once.
    pub fn import_curve(&mut self, channel: u16, label: &str, file: &str) -> R {
        self.cli
            .call(Command::CalCurveImport(ac2_proto::CalCurveImportArgs {
                mic: "Truth mic".into(),
                label: Some(label.into()),
                file_name: format!("{label}.txt"),
                content: ac2_proto::units::Blob(file.as_bytes().to_vec()),
                channel: Some(channel),
            }))?;
        Ok(())
    }

    /// The curve input `channel`'s mic uses from now on, as `ac2 cal use` sets it.
    pub fn use_curve(&mut self, channel: u16, curve: CurveChoice) -> R {
        self.cli.call(Command::StreamInputs {
            inputs: vec![InputSetup {
                channel,
                kind: InputKind::Mic {
                    mic: Some("Truth mic".into()),
                    curve,
                },
                pair: None,
            }],
            pairs: Vec::new(),
        })?;
        Ok(())
    }

    /// The result measurement `id` shows now, captured as `ac2 trace capture` does.
    pub fn capture(&mut self, id: MeasId, name: &str) -> R<TraceId> {
        let c = Command::TraceCapture {
            meas: id,
            name: name.into(),
            slot: None,
        };
        let ReplyBody::Trace(t) = self.cli.call(c)? else {
            return Err("no trace".into());
        };
        self.d.until(name, |s| s.rig.traces.contains_key(&t.id))?;
        Ok(t.id)
    }

    /// `command` sent until the tone has been steady for as long as the daemon asks.
    fn calibrate(&mut self, command: &Command) -> R {
        let end = Instant::now() + DEADLINE;
        loop {
            match self.cli.call(command.clone()) {
                Ok(_) => return Ok(()),
                Err(e) if e.to_string().contains("not steady") && Instant::now() < end => {}
                Err(e) => return Err(e),
            }
            self.wait(Duration::from_millis(200));
        }
    }
}
