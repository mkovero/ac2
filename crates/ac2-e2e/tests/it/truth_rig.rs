//! The rig of the display truth tests: a real daemon on fake cables whose gain, noise and
//! non-linearity the test states, and the app beside it. What a pane must read follows from
//! those numbers and the signal's definition alone.

use super::harness::{Cli, DEADLINE, Driver, NAME, R};
use ac2_audio::fake::{FakeConfig, FakeDrive, FakePath, Pace};
use ac2_e2e::{Setup, SimDaemon, sim_daemon_with};
use ac2_proto::model::{GeneratorSettings, MeasConfig, MeasKind, MeasScope, Signal};
use ac2_proto::units::{DbSpl, Dbfs, Hz, MeasId, Volts};
use ac2_proto::{Command, ReplyBody};
use ac2_scene::meas_list::TreeKey;
use ac2_scene::pane_edit::Edge;
use ac2_ui::scenes::Now;
use ac2_ui::state::PaneId;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Sample rate of the fake device, Hz.
pub const FS: f64 = 48_000.0;

/// The app, a second client and the daemon: dropped in this order.
pub struct Rig {
    pub d: Driver,
    pub cli: Cli,
    _daemon: SimDaemon,
}

/// A cable of `gain` from output 1 to input `input` (zero-based), one block's worth of
/// delay or less.
pub fn cable(input: u16, gain: f32) -> FakePath {
    FakePath {
        fir: vec![gain],
        ..FakePath::loopback(0, input, 32)
    }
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

/// The number a scene writes at the start of `text` (its minus sign `−`).
pub fn number(text: &str) -> Option<f64> {
    super::truth_spectrum::number_after(text, "")
}

impl Rig {
    /// `paths` on a device whose inputs carry white Gaussian noise of `noise_rms` (full
    /// scale 1), the stream open on inputs 1 … `inputs` with input 1 as the reference.
    pub fn new(inputs: u16, paths: Vec<FakePath>, noise_rms: f32) -> R<Self> {
        let dev: Arc<dyn ac2_audio::Backend> = Arc::new(ac2_audio::FakeBackend::new(FakeConfig {
            drive: FakeDrive::Thread(Pace::Realtime),
            inputs,
            outputs: 1,
            input_noise_rms: noise_rms,
            paths,
            ..FakeConfig::default()
        })?);
        let daemon = sim_daemon_with(Setup::Empty, |c| c.backends = vec![Arc::clone(&dev)])?;
        let cli = Cli::connect(daemon.endpoints())?;
        let mut config = ac2_ui::sim::demo_stream();
        config.input_channels = (0..inputs).collect();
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
            _daemon: daemon,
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
