//! The driver shared by every area: the app without its window, and measuring from an empty daemon.

use ac2_client::ClientConfig;
use ac2_e2e::{Setup, SimDaemon, sim_daemon};
use ac2_proto::FrameData;
use ac2_proto::frame::OperandStatus;
use ac2_proto::model::{MeasKind, TfAveraging};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::MeasId;
use ac2_ui::conn::{Conn, Target};
use ac2_ui::forms::FormKind;
use ac2_ui::keys::{Chord, CommandId, Keymap};
use ac2_ui::state::{AppState, ChoicePurpose, Msg, Overlay, StimPhase};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub type R<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub const DEADLINE: Duration = Duration::from_secs(30);
pub const NAME: &str = "ac2-ui e2e test";

/// The app without its window: messages through the reducer, its requests to the link.
pub struct Driver {
    pub st: AppState,
    pub keys: Keymap,
    pub conn: Conn,
}

impl Driver {
    pub fn connect(config: ClientConfig, describe: &str) -> R<Self> {
        let conn = Conn::start(
            Target {
                config,
                describe: describe.into(),
            },
            Arc::new(|| {}),
        )?;
        let mut st = AppState::default();
        st.set_prefs(crate::common::grid_ui_prefs());
        Ok(Self {
            st,
            keys: Keymap::default(),
            conn,
        })
    }

    /// Turns off "Stop transfers with the stimulus" (on as shipped) for a test that stops
    /// the stimulus between its steps and goes on reading the transfer it measures.
    pub fn keep_transfers_on_stop(&mut self) {
        self.st.prefs.stop_transfers_with_stimulus = false;
    }

    pub fn send(&mut self, m: Msg) {
        let mut reqs = self.st.update(m, &self.keys);
        reqs.extend(self.st.sync_link());
        // The harness holds the one rig's link.
        for (rig, r) in reqs {
            assert_eq!(rig, self.st.active(), "{r:?} for another rig");
            self.conn.send(r);
        }
    }

    /// Row `key` of the shown rig's list dragged and dropped on pane `pane` (near `edge`),
    /// as the pointer does it.
    pub fn drop_row(
        &mut self,
        key: ac2_scene::meas_list::TreeKey,
        pane: ac2_ui::state::PaneId,
        edge: Option<ac2_scene::pane_edit::Edge>,
    ) {
        use ac2_ui::state::{DragItem, DragMsg, DropTarget};
        let rig = self.st.active();
        self.send(Msg::RowDrag(DragMsg::Start(DragItem::Row { rig, key })));
        self.send(Msg::RowDrag(DragMsg::Over(Some(DropTarget { pane, edge }))));
        self.send(Msg::RowDrag(DragMsg::Drop));
    }

    /// Measurement `id`'s row dropped in the middle of pane `pane`.
    pub fn drop_meas(&mut self, pane: ac2_ui::state::PaneId, id: MeasId) {
        self.drop_row(ac2_scene::meas_list::TreeKey::Meas(id), pane, None);
    }

    pub fn key(&mut self, chord: &str) {
        let c = Chord::parse(chord).unwrap_or_else(|e| panic!("{e}"));
        self.send(Msg::Key(c));
    }

    pub fn pump(&mut self) {
        for e in self.conn.drain() {
            self.send(Msg::Conn(self.st.active(), Box::new(e)));
        }
    }

    /// Pumps the link until `cond` holds; on timeout fails with the toasts seen.
    pub fn until(&mut self, what: &str, cond: impl Fn(&AppState) -> bool) -> R {
        self.until_within(DEADLINE, what, cond)
    }

    /// [`Self::until`] for a wait longer than [`DEADLINE`]: one a daemon's own timing
    /// sets, such as the minutes a clock verdict needs.
    pub fn until_within(
        &mut self,
        within: Duration,
        what: &str,
        cond: impl Fn(&AppState) -> bool,
    ) -> R {
        let end = Instant::now() + within;
        loop {
            self.pump();
            if cond(&self.st) {
                return Ok(());
            }
            if Instant::now() > end {
                let toasts: Vec<&str> = self
                    .st
                    .toasts
                    .list
                    .iter()
                    .map(|t| t.text.as_str())
                    .collect();
                let mut held: Vec<String> = self
                    .st
                    .rig
                    .data
                    .as_ref()
                    .map(|d| {
                        d.latest
                            .frames
                            .iter()
                            .map(|(k, f)| format!("{k} {:?} old", f.received.elapsed()))
                            .collect()
                    })
                    .unwrap_or_default();
                held.sort();
                let mut wanted: Vec<String> = self
                    .st
                    .wanted_topics()
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                wanted.sort();
                // What the stimulus and every math trace stood at: a refused capture or a
                // late frame names an operand left out, and a lost lease the tone with it.
                let generator = self.st.daemon().map(|d| {
                    let gens: Vec<String> = d
                        .generator
                        .generators
                        .iter()
                        .map(|g| format!("{:?} armed {} firing {}", g.key, g.armed, g.firing))
                        .collect();
                    format!(
                        "firing {}, leases {}, rev {:?}, {gens:?}; app phase {:?}",
                        d.generator.firing(),
                        d.generator.leases.len(),
                        d.generator.rev,
                        self.st.rig.stimulus.phase
                    )
                });
                let math: Vec<String> = self
                    .st
                    .rig
                    .data
                    .as_ref()
                    .map(|d| {
                        d.latest
                            .frames
                            .iter()
                            .filter_map(|(k, f)| {
                                let m = match &f.frame.data {
                                    FrameData::Tf(t) => t.meta.math.as_deref(),
                                    FrameData::Spec(t) => t.meta.math.as_deref(),
                                    FrameData::Rta(t) => t.meta.math.as_deref(),
                                    _ => None,
                                }?;
                                let ops: Vec<String> = m
                                    .operands
                                    .iter()
                                    .map(|o| format!("{:?} {:?}", o.operand, o.status))
                                    .collect();
                                Some(format!(
                                    "{k} ({:?} old): {}",
                                    f.received.elapsed(),
                                    ops.join(", ")
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let msg = format!(
                    "timed out waiting for {what}; overlay {:?}; toasts {toasts:?}; \
                     frames held {held:?}; topics wanted {wanted:?}; generator {generator:?}; \
                     math {math:?}",
                    self.st.overlay
                );
                // On stderr as well: a try that fails and passes on retry shows only what
                // the test printed.
                eprintln!("{msg}");
                return Err(msg.into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn synced(&mut self) -> R {
        self.until("sync", |s| {
            s.connected() && s.rig.mirror.as_ref().is_some_and(|m| m.synced())
        })
    }

    /// Types a level, arms and fires through the keys (the simulated rig: no real audio).
    pub fn fire(&mut self) -> R {
        self.send(Msg::Command(CommandId::StimulusLevel));
        self.send(Msg::Text("-20".into()));
        self.key("Enter");
        self.until("level", |s| s.rig.stimulus.level.0 == -20.0)?;
        self.arm()?;
        self.play()
    }

    /// Space arms the stimulus.
    pub fn arm(&mut self) -> R {
        self.key("Space");
        self.until("armed", |s| s.rig.stimulus.phase == StimPhase::Armed)
    }

    /// Enter on the armed stimulus: the generator plays.
    pub fn play(&mut self) -> R {
        self.key("Enter");
        self.until("firing", |s| {
            s.daemon().is_some_and(|d| d.generator.firing())
        })
    }

    /// Frames of `meas`'s transfer function arrive, and once averaged the mid band shows the
    /// rig's −6 dB acoustic path (column `mid` is 1 kHz).
    ///
    /// The frame must also be free of fault banners: a reference silent for longer than the
    /// banner's raise time (a stop, then a fire, on a loaded machine) leaves NO REFERENCE up
    /// until the tone has been back for its clear time, and a math trace leaves the
    /// measurement out meanwhile, so a capture taken then is refused.
    pub fn tf_frames(&mut self, meas: MeasId, mid: usize) -> R {
        let topic = Topic::Data {
            meas,
            stream: Stream::Tf,
        };
        self.until("the −6 dB path at 1 kHz, no fault banner", |s| {
            s.rig.data.as_ref().is_some_and(|d| {
                d.latest.get(&topic).is_some_and(|f| {
                    f.frame.stamp.protection.0 & OperandStatus::REFUSING.0 == 0
                        && match &f.frame.data {
                            FrameData::Tf(tf) => tf
                                .mag
                                .get(mid)
                                .is_some_and(|m| m.is_finite() && (m - (-6.02)).abs() < 0.5),
                            _ => false,
                        }
                })
            })
        })
    }

    /// A `tf` frame of `meas` from at least half a second of audio after the newest one held
    /// now, with every stage averaged and a reference to average on: a result the daemon
    /// renews, which a capture takes (one from before a start or a restart it refuses).
    pub fn renewed(&mut self, meas: MeasId) -> R {
        use ac2_proto::frame::ProtectionFlags;
        let topic = Topic::Data {
            meas,
            stream: Stream::Tf,
        };
        // Its audio position, protection and how full its stages are.
        let newest = |s: &AppState| {
            let f = &s.rig.data.as_ref()?.latest.get(&topic)?.frame;
            let filled = match &f.data {
                FrameData::Tf(tf) => tf.meta.filled,
                _ => 0.0,
            };
            Some((f.stamp.audio_sample.0, f.stamp.protection, filled))
        };
        let from = newest(&self.st).map_or(0, |(at, ..)| at);
        let half_s = u64::from(self.st.open_stream().map_or(48_000, |o| o.sample_rate_hz)) / 2;
        self.until("a renewed result", |s| {
            newest(s).is_some_and(|(at, p, filled)| {
                at >= from + half_s
                    && !p.contains(ProtectionFlags::NO_REFERENCE)
                    && !p.contains(ProtectionFlags::WEAK_REFERENCE)
                    && filled > 0.0
            })
        })
    }

    /// `chord` captures into slot `slot` (1-based) with the stimulus sounding: a stopped
    /// stimulus leaves the transfer `meas` running on a silent reference, whose held result
    /// a capture refuses once it is older than its averaging span. Stopped again after.
    pub fn capture_sounding(&mut self, meas: MeasId, chord: &str, slot: usize) -> R {
        self.arm()?;
        self.play()?;
        self.renewed(meas)?;
        self.key(chord);
        self.until("the capture", |s| {
            crate::common::slots(s)[slot - 1].is_some()
        })?;
        self.stop()
    }

    /// Esc, until the daemon says stopped and the app has taken the stop's reply: the
    /// mirror's generator event and the link's reply arrive separately, and Space is not
    /// taken while the app still waits for the stop to finish.
    pub fn stop(&mut self) -> R {
        self.key("Escape");
        self.until("stopped", |s| {
            s.rig.stimulus.phase == StimPhase::Idle
                && s.daemon().is_some_and(|d| !d.generator.armed_or_firing())
        })
    }
}

/// A stream just opened on a daemon without measurements: the New measurement chooser it
/// opens, Enter on Transfer (highlighted on the transfer pane), Enter on its form; until the
/// measurement runs. The form lays out the transfer stack (magnitude, phase, coherence) in
/// the focused transfer pane: Q on phase and coherence, so the tests that follow start on
/// the panes they had, the first focused.
pub fn first_transfer(d: &mut Driver) -> R {
    let panes = crate::common::visible(&d.st);
    d.until(
        "the New measurement chooser",
        |s| matches!(&s.overlay, Overlay::Choose(c) if c.purpose == ChoicePurpose::NewMeasurement),
    )?;
    d.key("Enter");
    d.until(
        "the transfer form",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Transfer),
    )?;
    d.key("Enter");
    d.until("the measurement, running and selected", |s| {
        s.selected_meas().is_some_and(|m| m.running)
    })?;
    d.until("the transfer stack", |s| {
        crate::common::visible(s).len() == panes.len() + 2
    })?;
    for _ in 0..2 {
        d.key("Alt+2");
        d.key("Q");
    }
    d.key("Alt+1");
    assert_eq!(crate::common::visible(&d.st), panes);
    Ok(())
}

/// From a daemon with no stream to an open one and no measurement: Shift+O, Enter on the
/// simulated rig's roles, Esc on the New measurement chooser the stream opens.
pub fn stream_from_empty(d: &mut Driver) -> R {
    d.synced()?;
    d.key("Shift+O");
    d.send(Msg::Text("O".into()));
    d.until("the device list", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.stream.device_info().is_some())
    })?;
    d.key("Enter");
    d.until(
        "the New measurement chooser",
        |s| matches!(&s.overlay, Overlay::Choose(c) if c.purpose == ChoicePurpose::NewMeasurement),
    )?;
    d.key("Escape");
    Ok(())
}

/// The app connected to a simulated rig with no stream. Bind the daemon first, as the
/// pattern `(daemon, mut d)` does: the app then goes before the daemon it talks to.
pub fn connected() -> R<(SimDaemon, Driver)> {
    let daemon = sim_daemon(Setup::Empty)?;
    let d = Driver::connect(daemon.client_config(NAME), &daemon.describe())?;
    Ok((daemon, d))
}

/// The app without its window on the window tests' rig (stream, four measurements running),
/// its panes given the rig's measurements by name as the operator dropped them; once every
/// pane holds a frame.
pub fn on_rig(rig: &crate::window::Rig) -> R<Driver> {
    let mut d = Driver::connect(rig.daemon.client_config(NAME), &rig.daemon.describe())?;
    let mut p = crate::common::grid_ui_prefs();
    p.layout.panes = p.layout.panes.map(crate::common::rig_picks);
    d.st.set_prefs(p);
    d.until("the rig live", crate::window::rig_live)?;
    Ok(d)
}

/// Pink noise on out 1 at −20 dBFS from a client of its own, playing until the lease is
/// dropped: the rig's paths carry something to measure (the simulated rig only).
pub fn noise(cli: &Cli) -> R<ac2_client::StimulusLease> {
    use ac2_proto::model::{GeneratorSettings, Signal};
    cli.lease(GeneratorSettings {
        signal: Signal::Pink,
        level: ac2_proto::units::Dbfs(-20.0),
        band: None,
        outputs: vec![0],
    })
}

/// [`connected`], then a stream opened and a measurement made and started, all from the
/// app.
pub fn measuring() -> R<(SimDaemon, Driver)> {
    let (daemon, mut d) = connected()?;
    measure_from_empty(&mut d)?;
    Ok((daemon, d))
}

/// [`measuring`] for a test that stops the stimulus between its steps and goes on reading
/// its transfer: [`Driver::keep_transfers_on_stop`] first.
pub fn measuring_kept() -> R<(SimDaemon, Driver)> {
    let (daemon, mut d) = connected()?;
    d.keep_transfers_on_stop();
    measure_from_empty(&mut d)?;
    Ok((daemon, d))
}

/// From a daemon with no stream to frames, using only the app: the hint, Alt+S and its
/// New session, the audio dialog's roles for the simulated rig with its meters, Enter; the chooser's transfer
/// measurement, Enter twice; the stimulus.
pub fn measure_from_empty(d: &mut Driver) -> R {
    d.synced()?;
    assert!(d.st.open_stream().is_none());
    let hint =
        d.st.empty_hint(d.st.layout.focus, &d.keys)
            .map(|h| h.text)
            .unwrap_or_default();
    assert_eq!(
        hint,
        format!(
            "No session open — {}, then New session",
            Chord::parse("Alt+S")?.label()
        )
    );

    d.key("Alt+S");
    d.until("the Sessions dialog", |s| s.sessions_dialog().is_some())?;
    // The first row: New session, then the audio settings.
    d.key("Enter");
    d.until("the new session's audio", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.heading() == ac2_ui::settings::NEW_SESSION_AUDIO)
    })?;
    d.until("the device list", |s| {
        s.overlay
            .settings()
            .is_some_and(|x| x.stream.device_info().is_some())
    })?;
    // The rig's own wiring as roles: in 1 the reference (loopback of out 1), in 2 the mic;
    // every input of the device metered before the stream opens.
    d.until("the meters of the device", |s| s.input_meters().len() == 4)?;
    d.key("Enter");
    d.until("the stream", |s| s.open_stream().is_some())?;
    let open = d.st.open_stream().cloned().ok_or("stream")?;
    assert_eq!(open.config.input_channels, vec![0, 1]);
    assert_eq!(
        open.config.loopback.map(|l| (l.output, l.input)),
        Some((0, 0))
    );
    first_transfer(d)?;
    let m = d.st.selected_meas().cloned().ok_or("measurement")?;
    assert!(
        m.config.name.starts_with("Reference → "),
        "{}",
        m.config.name
    );
    assert_eq!(d.st.empty_hint(d.st.layout.focus, &d.keys), None);
    let MeasKind::Transfer { config } = &m.config.kind else {
        return Err("not a transfer measurement".into());
    };
    assert_eq!((config.reference_input, config.measurement_input), (0, 1));
    assert_eq!(config.averaging, TfAveraging::Fifo { blocks: 8 });

    // The palette still makes more: Ctrl+K, "new transfer", Enter opens the dialog.
    d.key("Ctrl+K");
    d.send(Msg::Text("new transfer".into()));
    d.key("Enter");
    assert!(
        matches!(&d.st.overlay, Overlay::Form(f) if f.kind == FormKind::Transfer),
        "{:?}",
        d.st.overlay
    );
    d.key("Escape");

    d.fire()?;
    d.tf_frames(m.id, 336)?;
    d.stop()
}

/// Calibrates input 2 of the simulated rig against a 1 kHz tone as `ac2 cal spl` would (the
/// app has no calibration flow of its own): a client of its own takes the stimulus lease,
/// plays the tone at −20 dBFS and asks for 94 dB until the reading is steady, then gives
/// the lease back.
pub fn calibrate(config: &ClientConfig) -> R {
    use ac2_client::{Client, ClientError, OnDrop};
    use ac2_proto::model::{GeneratorSettings, Signal};
    use ac2_proto::units::{DbSpl, Dbfs, Hz};
    use ac2_proto::{Command, ReplyBody};
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let mut config = config.clone();
        config.name = "ac2-ui e2e calibrator".into();
        let c = Client::connect(config).await?;
        c.wait_synced(Duration::from_secs(10)).await?;
        let lease = c.acquire_lease(OnDrop::Release).await?;
        lease
            .arm(GeneratorSettings {
                signal: Signal::Sine {
                    freq: Hz(1000.0),
                    on_bin: false,
                },
                level: Dbfs(-20.0),
                band: None,
                outputs: vec![0],
            })
            .await?;
        lease.fire().await?;
        let end = Instant::now() + DEADLINE;
        loop {
            match c
                .call(Command::CalSpl {
                    channel: 1,
                    mic: "Room mic".into(),
                    calibrator_level: DbSpl(94.0),
                    calibrator_freq: Hz(1000.0),
                })
                .await
            {
                Ok(ReplyBody::Calibration(_)) => break,
                Err(ClientError::Daemon(p)) if p.msg.contains("not steady") => {}
                other => return Err(format!("cal.spl: {other:?}").into()),
            }
            if Instant::now() > end {
                return Err("the calibrator never read steady".into());
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        lease.end().await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

/// Sweep measurements the daemon lists.
pub fn sweep_count(s: &AppState) -> usize {
    s.daemon().map_or(0, |x| {
        x.measurements
            .iter()
            .filter(|m| matches!(m.config.kind, ac2_proto::model::MeasKind::Sweep { .. }))
            .count()
    })
}

/// After the sweep dialog's Enter: the new sweep measurement is listed and selected, and
/// making it armed nothing; Space on the sweep pane then arms its run.
pub fn arm_new_sweep(d: &mut Driver, before: usize) -> R {
    d.until("the sweep measurement made, nothing armed", |s| {
        sweep_count(s) > before
            && s.rig.stimulus.phase == StimPhase::Idle
            && s.sweep_meas().is_some_and(|m| Some(m.id) == s.rig.selected)
    })?;
    d.key("Space");
    Ok(())
}

/// One short sweep from the dialog, played and stored (the simulated rig: no real audio).
pub fn sweep_from_the_dialog(d: &mut Driver) -> R<ac2_proto::units::TraceId> {
    use ac2_ui::forms::FieldId;
    let before = d.st.sweep_traces().len();
    let sweeps_before = sweep_count(&d.st);
    d.key("Shift+S");
    d.send(Msg::Text("S".into()));
    d.until(
        "the sweep dialog",
        |s| matches!(&s.overlay, Overlay::Form(f) if f.kind == FormKind::Sweep),
    )?;
    if let Overlay::Form(f) = &mut d.st.overlay {
        f.set_text(FieldId::Level, "-20");
        f.set_text(FieldId::From, "100 Hz");
        f.set_text(FieldId::To, "5 kHz");
        f.focus = f
            .fields
            .iter()
            .position(|x| x.id == FieldId::Duration)
            .ok_or("duration")?;
        f.cycle(-1);
    }
    d.key("Enter");
    arm_new_sweep(d, sweeps_before)?;
    d.until("armed with the sweep", |s| {
        s.rig.stimulus.phase == StimPhase::Armed
            && s.daemon()
                .and_then(|x| run_gen(&x.generator))
                .is_some_and(|g| g.armed)
    })?;
    d.key("Enter");
    d.until("the sweep stored with its data", |s| {
        s.rig.sweep.run.is_none() && s.sweep_traces().len() == before + 1
    })?;
    d.until("the stimulus off and the lease given back", |s| {
        s.rig.stimulus.phase == StimPhase::Idle
            && s.daemon().is_some_and(|x| all_released(&x.generator))
    })?;
    // The new result is the selection.
    d.st.rig
        .selected_trace
        .ok_or_else(|| "the new sweep is not selected".into())
}

/// Commands as `ac2` sends them: a client of its own.
pub struct Cli {
    rt: tokio::runtime::Runtime,
    c: ac2_client::Client,
}

impl Cli {
    pub fn connect(ep: &ac2_client::Endpoints) -> R<Self> {
        let rt = tokio::runtime::Runtime::new()?;
        let c = rt.block_on(async {
            let config = ClientConfig::new(ep.clone(), "ac2-ui e2e cli");
            let c = ac2_client::Client::connect(config).await?;
            c.wait_synced(Duration::from_secs(10)).await?;
            Ok::<_, Box<dyn std::error::Error>>(c)
        })?;
        Ok(Self { rt, c })
    }

    pub fn call(&self, cmd: ac2_proto::Command) -> R<ac2_proto::ReplyBody> {
        Ok(self.rt.block_on(self.c.call(cmd))?)
    }

    /// The client itself, for calls made on [`Cli::block_on`].
    pub fn client(&self) -> &ac2_client::Client {
        &self.c
    }

    /// The stimulus lease taken and the generator armed with `settings` and fired; held
    /// (refreshed in the background) until the lease is dropped.
    pub fn lease(
        &self,
        settings: ac2_proto::model::GeneratorSettings,
    ) -> R<ac2_client::StimulusLease> {
        self.rt.block_on(async {
            let lease = self
                .c
                .acquire_lease(ac2_client::OnDrop::StopAndRelease)
                .await?;
            lease.arm(settings).await?;
            lease.fire().await?;
            Ok(lease)
        })
    }

    /// The stimulus lease taken and the generator armed with `settings`, silent; held
    /// (refreshed in the background) until the lease is dropped.
    pub fn armed_lease(
        &self,
        settings: ac2_proto::model::GeneratorSettings,
    ) -> R<ac2_client::StimulusLease> {
        self.rt.block_on(async {
            let lease = self
                .c
                .acquire_lease(ac2_client::OnDrop::StopAndRelease)
                .await?;
            lease.arm(settings).await?;
            Ok(lease)
        })
    }

    /// A lease acquired and `settings` armed and fired under it; dropped, it stops.
    pub fn sounding_lease(
        &self,
        settings: ac2_proto::model::GeneratorSettings,
    ) -> R<ac2_client::StimulusLease> {
        let lease = self.armed_lease(settings)?;
        self.rt.block_on(lease.fire())?;
        Ok(lease)
    }

    /// A lease acquired and measurement `meas`'s generator armed under it.
    pub fn armed_meas_lease(&self, meas: ac2_proto::units::MeasId) -> R<ac2_client::StimulusLease> {
        self.rt.block_on(async {
            let lease = self
                .c
                .acquire_lease(ac2_client::OnDrop::StopAndRelease)
                .await?;
            lease.arm_meas(meas).await?;
            Ok(lease)
        })
    }

    /// `f` run to its end on this client's runtime (a lease's own calls).
    pub fn block_on<F: std::future::Future>(&self, f: F) -> F::Output {
        self.rt.block_on(f)
    }

    /// The daemon's state as this client mirrors it.
    pub fn state(&self) -> Option<std::sync::Arc<ac2_proto::model::State>> {
        self.c.view().state.clone()
    }
}

/// The text labels of a scene.
pub fn scene_texts(s: &ac2_scene::primitives::Scene) -> Vec<String> {
    s.layers
        .iter()
        .flat_map(|l| l.labels.iter().map(|l| l.text.clone()))
        .collect()
}

/// The lease `client` holds on the daemon, if any.
pub fn lease_of<'a>(
    g: &'a ac2_proto::model::Generator,
    client: Option<&ac2_proto::units::ClientId>,
) -> Option<&'a ac2_proto::model::LeaseInfo> {
    g.leases.iter().find(|l| Some(&l.client) == client)
}

/// The app's own ad-hoc generator as its mirror shows it: the one under its lease.
pub fn my_adhoc(s: &AppState) -> Option<&ac2_proto::model::GenState> {
    let g = &s.daemon()?.generator;
    let lease = lease_of(g, s.my_client_id())?.lease;
    g.gen_of(ac2_proto::model::GenKey::Adhoc { lease })
}

/// What the app's own ad-hoc generator plays, as the settings that armed it.
pub fn my_settings(s: &AppState) -> Option<ac2_proto::model::GeneratorSettings> {
    my_adhoc(s)?
        .kind
        .spec()
        .map(ac2_proto::model::StimSpec::settings)
}

/// A measurement's sweep or dynamics run, armed or firing.
pub fn run_gen(g: &ac2_proto::model::Generator) -> Option<&ac2_proto::model::GenState> {
    g.generators.iter().find(|x| {
        matches!(x.key, ac2_proto::model::GenKey::Meas { .. })
            && matches!(x.kind, ac2_proto::model::GenKind::Run { .. })
    })
}

/// Nothing armed or playing, and no lease held.
pub fn all_released(g: &ac2_proto::model::Generator) -> bool {
    !g.armed_or_firing() && g.leases.is_empty()
}

/// An ad-hoc generator (a client's own, under its lease) is armed.
pub fn adhoc_armed(g: &ac2_proto::model::Generator) -> bool {
    g.generators
        .iter()
        .any(|x| x.armed && matches!(x.key, ac2_proto::model::GenKey::Adhoc { .. }))
}
