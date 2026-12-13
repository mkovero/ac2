use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::backend::{
    Backend, BackendKind, ClockRelation, Delivery, DeviceCaps, DeviceId, DeviceSelector, Direction,
    DirectionCaps, DuplexRequest, FrameRange, IndexExactness, Negotiated, Presence, RateRange,
    SampleFormat, SparePort, StaticLatency,
};
use crate::error::{AudioError, Operation, Unsupported};
use crate::patch::OutputLinks;
use crate::stream::{DuplexStream, GraphPatch, Plumbing, Relinked, SpareLink, StreamParts};

use super::config::{FakeConfig, FakeConfigError, FakeDrive, FakeEndpoints, Pace};
use super::outage::{Outage, OutageKind};
use super::sim::{FakeDriver, Sim};
use super::{
    FAKE_DEVICE_ID, FAKE_INPUT_ID, FAKE_OUTPUT_ID, FAKE_SECOND_OUTPUT_ID, FAKE_SPARE_INPUTS,
    FAKE_SPLIT_NAME as SPLIT_NAME,
};

/// The simulated device. Cloning shares the parked manual driver slot, the device's
/// availability and its driver settings.
#[derive(Debug, Clone)]
pub struct FakeBackend {
    config: FakeConfig,
    parked: Arc<Mutex<Option<FakeDriver>>>,
    outage: Arc<Outage>,
    panel: Arc<Panel>,
    graph: Arc<Graph>,
}

/// The simulated host graph, for a test of what the daemon links: off until
/// [`FakeBackend::patch_graph`], as the device's own channels need no connections. Every
/// output `k` has a playback port `fake:playback_{k+1}`; a stream opened anew starts with no
/// links, as fresh JACK ports do.
#[derive(Debug, Default)]
struct Graph {
    on: AtomicBool,
    /// [`FAKE_SECOND_OUTPUT_ID`] is listed and opens ([`FakeBackend::second_output`]).
    second_output: AtomicBool,
    /// Ports outside the stream that do not exist now: a link to one cannot be made, as a
    /// JACK client not yet started has no ports ([`FakeBackend::port_absent`]).
    absent: Mutex<BTreeSet<String>>,
    /// The latest stream's output count, links and book.
    now: Mutex<GraphNow>,
}

#[derive(Debug, Default)]
struct GraphNow {
    outputs: u16,
    /// Ports each output is linked to.
    links: std::collections::BTreeMap<u16, Vec<String>>,
    book: crate::patch::PatchBook,
}

fn playback_port(k: u16) -> String {
    format!("fake:playback_{}", k + 1)
}

impl GraphNow {
    /// Every output's links; a playback port in `absent` is no port.
    fn seen(&self, absent: &BTreeSet<String>) -> Vec<crate::patch::Seen> {
        (0..self.outputs)
            .map(|k| crate::patch::Seen {
                output: k,
                own_port: Some(playback_port(k)).filter(|p| !absent.contains(p)),
                linked: self.links.get(&k).cloned().unwrap_or_default(),
            })
            .collect()
    }

    /// Whether the link is new.
    fn link(&mut self, k: u16, port: &str) -> bool {
        let l = self.links.entry(k).or_default();
        let new = !l.iter().any(|p| p == port);
        if new {
            l.push(port.to_owned());
        }
        new
    }

    fn unlink(&mut self, k: u16, port: &str) {
        if let Some(l) = self.links.get_mut(&k) {
            l.retain(|p| p != port);
        }
    }
}

impl GraphPatch for Graph {
    fn sync(&self, enabled: &[u16]) -> Result<Vec<OutputLinks>, AudioError> {
        let absent = locked(&self.absent).clone();
        let mut g = locked(&self.now);
        let seen = g.seen(&absent);
        g.book.observe(&seen);
        let plan = g.book.plan(enabled, &seen);
        for (k, p) in &plan.disconnect {
            g.unlink(*k, p);
        }
        for (k, p) in &plan.connect {
            g.link(*k, p);
        }
        g.book.done(enabled, &plan, &[]);
        let seen = g.seen(&absent);
        Ok(g.book.links(&seen))
    }

    fn output_links(&self) -> Result<Vec<OutputLinks>, AudioError> {
        let absent = locked(&self.absent).clone();
        let mut g = locked(&self.now);
        let seen = g.seen(&absent);
        g.book.observe(&seen);
        Ok(g.book.links(&seen))
    }

    fn link_outputs(&self, links: &[(u16, Vec<String>)]) -> Relinked {
        let absent = locked(&self.absent).clone();
        let mut g = locked(&self.now);
        let mut done = Relinked::default();
        for (k, ports) in links {
            for p in ports {
                if absent.contains(p) {
                    done.problems
                        .push(format!("fake:out_{} → {p}: no such port", k + 1));
                } else if g.link(*k, p) {
                    done.made.push((*k, p.clone()));
                }
            }
        }
        done
    }

    fn hold(&self, outputs: &[u16]) {
        locked(&self.now).book.hold(outputs);
    }

    fn spare_links(&self) -> Result<Vec<SpareLink>, AudioError> {
        Ok(Vec::new())
    }

    fn link_spares(&self, _links: &[SpareLink]) -> Vec<String> {
        Vec::new()
    }
}

/// The simulated driver's own settings, as an ASIO driver's control panel changes them.
#[derive(Debug, Default)]
struct Panel {
    /// The rate and buffer size the device runs at, once changed from the configuration's.
    now: Mutex<Option<(u32, u32)>>,
    /// What opening the control panel changes next, if anything.
    on_open: Mutex<Option<(u32, u32)>>,
    /// Control panel calls so far.
    opened: AtomicU64,
    /// Driver resets so far; a stream running when one happens ends.
    resets: AtomicU64,
    /// Streams still to open that never deliver a block.
    silent_opens: AtomicU64,
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl FakeBackend {
    /// A fake device with `config`.
    pub fn new(config: FakeConfig) -> Result<Self, FakeConfigError> {
        config.validate()?;
        Ok(Self {
            config,
            parked: Arc::new(Mutex::new(None)),
            outage: Arc::new(Outage::new()),
            panel: Arc::new(Panel::default()),
            graph: Arc::new(Graph::default()),
        })
    }

    /// Streams opened from now on have their outputs in a simulated host graph, as on JACK:
    /// the stream's owner links them ([`DuplexStream::graph_patch`]) and
    /// [`FakeBackend::connected_outputs`] says which reach their playback port.
    pub fn patch_graph(&self) {
        self.graph.on.store(true, Ordering::Release);
    }

    /// The outputs of the latest stream linked to their own playback port, by anyone,
    /// ascending; empty without [`FakeBackend::patch_graph`].
    pub fn connected_outputs(&self) -> Vec<u16> {
        let g = locked(&self.graph.now);
        g.links
            .iter()
            .filter(|(k, l)| l.contains(&playback_port(**k)))
            .map(|(k, _)| *k)
            .collect()
    }

    /// [`FAKE_SECOND_OUTPUT_ID`] is listed as a playback device from now on, and a stream
    /// naming it as its output device opens on it.
    pub fn second_output(&self) {
        self.graph.second_output.store(true, Ordering::Release);
    }

    /// Port `port` (outside the stream, or a playback port `fake:playback_k`) is gone
    /// (`true`), its links with it, or back (`false`), linked to nothing: while gone, a link
    /// to it cannot be made, and a playback port gone reads as no port.
    pub fn port_absent(&self, port: &str, absent: bool) {
        let mut a = locked(&self.graph.absent);
        if absent {
            a.insert(port.to_owned());
            for l in locked(&self.graph.now).links.values_mut() {
                l.retain(|p| p != port);
            }
        } else {
            a.remove(port);
        }
    }

    /// Someone outside ac2 links output `output` of the latest stream to `port`, as with
    /// the host's own tools.
    pub fn link_by_hand(&self, output: u16, port: &str) {
        locked(&self.graph.now).link(output, port);
    }

    /// Someone outside ac2 removes the link of output `output` to `port`.
    pub fn unlink_by_hand(&self, output: u16, port: &str) {
        locked(&self.graph.now).unlink(output, port);
    }

    /// The driver resets itself to run at `sample_rate` and `block_frames` from now on, as
    /// an ASIO driver does after a change in its control panel: a running stream ends with
    /// [`EventSnapshot::reset`](crate::EventSnapshot::reset), and the device lists and
    /// opens at the new settings. The new settings are not validated again: a rate that
    /// cannot carry [`InputContent::Tones`](super::InputContent::Tones) is the caller's to
    /// avoid.
    pub fn driver_reset(&self, sample_rate: u32, block_frames: u32) {
        *locked(&self.panel.now) = Some((sample_rate.max(1), block_frames.max(1)));
        self.panel.resets.fetch_add(1, Ordering::AcqRel);
    }

    /// What the next [`Backend::control_panel`] call does: change the driver to this rate
    /// and buffer size ([`Self::driver_reset`]), or nothing.
    pub fn script_panel(&self, change: Option<(u32, u32)>) {
        *locked(&self.panel.on_open) = change;
    }

    /// The next `n` streams opened in [`FakeDrive::Thread`] mode open but never deliver a
    /// block, as a server that takes the client and never runs its callback.
    pub fn open_silent(&self, n: u64) {
        self.panel.silent_opens.store(n, Ordering::Release);
    }

    /// [`Backend::control_panel`] calls so far.
    pub fn panel_opens(&self) -> u64 {
        self.panel.opened.load(Ordering::Acquire)
    }

    /// The configuration with the driver's current rate and buffer size.
    fn current(&self) -> FakeConfig {
        let mut c = self.config.clone();
        if let Some((rate, frames)) = *locked(&self.panel.now) {
            c.sample_rate = rate;
            c.block_frames = frames;
        }
        c
    }

    /// The device stops delivering without an error ([`OutageKind::Stall`]) for `lasts`, or
    /// until [`Self::restore`] when `None`. Acts on [`FakeDrive::Thread`] streams; a manual
    /// stream simply is not stepped.
    pub fn stall(&self, lasts: Option<Duration>) {
        self.outage.begin(OutageKind::Stall, lasts);
    }

    /// The device goes away with an error ([`OutageKind::Vanish`]) for `lasts`, or until
    /// [`Self::restore`] when `None`.
    pub fn vanish(&self, lasts: Option<Duration>) {
        self.outage.begin(OutageKind::Vanish, lasts);
    }

    /// Ends the outage: streams opened from now on deliver again.
    pub fn restore(&self) {
        self.outage.end();
    }

    /// The outage in force, if any.
    pub fn outage(&self) -> Option<OutageKind> {
        self.outage.active()
    }

    /// The device settings.
    pub fn config(&self) -> &FakeConfig {
        &self.config
    }

    /// The driver of the most recent [`Backend::open`] in [`FakeDrive::Manual`] mode.
    pub fn take_driver(&self) -> Option<FakeDriver> {
        self.parked.lock().ok().and_then(|mut slot| slot.take())
    }

    /// `device` is the second playback device, listed now.
    fn second_output_named(&self, device: &DeviceSelector) -> bool {
        self.graph.second_output.load(Ordering::Acquire)
            && matches!(device, DeviceSelector::Id(id) if id.0 == FAKE_SECOND_OUTPUT_ID)
    }

    /// Opens a stream and returns its driver, regardless of [`FakeConfig::drive`].
    pub fn open_manual(
        &self,
        mut request: DuplexRequest,
    ) -> Result<(DuplexStream, FakeDriver), AudioError> {
        request.validate()?;
        self.outage.admit()?;
        let outputs = request.output_channels;
        let c = &self.current();
        for (selector, direction) in [
            (&request.input_device, Direction::Input),
            (&request.output_device, Direction::Output),
        ] {
            // A capture-only stream opens no output device, whatever it names (as Core Audio).
            let used = direction == Direction::Input || request.output_channels > 0;
            if used
                && let DeviceSelector::Id(id) = selector
                && id.0 != c.endpoints.id(direction)
                && !(direction == Direction::Output && self.second_output_named(selector))
            {
                return Err(AudioError::DeviceNotFound {
                    direction,
                    selector: selector.to_string(),
                });
            }
        }
        if let Some(r) = request.sample_rate.filter(|&r| r != c.sample_rate) {
            return Err(Unsupported::SampleRate {
                requested: r,
                offered: format!("{} Hz only", c.sample_rate),
            }
            .into());
        }
        if let Some(b) = request.buffer_frames.filter(|&b| b != c.block_frames) {
            return Err(Unsupported::BufferFrames {
                requested: b,
                fixed: Some(c.block_frames),
            }
            .into());
        }
        crate::backend::check_spare_inputs(
            BackendKind::Fake,
            &request,
            c.inputs,
            FAKE_SPARE_INPUTS,
        )?;
        if request.output_channels > c.outputs {
            return Err(Unsupported::OutputChannels {
                requested: request.output_channels,
                available: c.outputs,
            }
            .into());
        }

        let plumbing = Plumbing::new(&mut request, c.sample_rate, c.block_frames as usize);
        let negotiated = Negotiated {
            backend: BackendKind::Fake,
            input_device: DeviceId(c.endpoints.id(Direction::Input).into()),
            output_device: DeviceId(
                if self.second_output_named(&request.output_device) {
                    FAKE_SECOND_OUTPUT_ID
                } else {
                    c.endpoints.id(Direction::Output)
                }
                .into(),
            ),
            sample_rate: c.sample_rate,
            input_channels: request.input_map.len() as u16,
            device_input_channels: c.inputs,
            output_channels: request.output_channels,
            device_output_channels: request.output_channels,
            buffer_frames: Some(c.block_frames),
            input_format: SampleFormat::F32,
            output_format: Some(SampleFormat::F32),
            // The simulation runs one callback either way; two devices are reported as a
            // host reports them, with no proof they share a clock.
            clock: match c.endpoints {
                FakeEndpoints::Duplex => ClockRelation::SingleCallback,
                FakeEndpoints::Split => ClockRelation::Unknown,
            },
            index: IndexExactness::Exact,
            latency: StaticLatency::Unknown,
            clock_source: None,
            delivery: Delivery::Stepped,
            spare_ports: request
                .input_map
                .iter()
                .filter(|&&ch| ch >= c.inputs)
                .map(|&channel| SparePort {
                    channel,
                    port: format!("fake:in_{}", channel + 1),
                })
                .collect(),
        };
        let sim = Sim::new(
            c.clone(),
            &request,
            plumbing.producer,
            plumbing.renderer,
            Arc::clone(&plumbing.events),
        );
        let mut stream = DuplexStream::new(StreamParts {
            negotiated,
            capture: plumbing.consumer,
            output: plumbing.output,
            events: plumbing.events,
            // Simulated: nothing to drain in wall-clock time.
            drain: Duration::ZERO,
            guard: Box::new(()),
            patch: self.graph.on.load(Ordering::Acquire).then(|| {
                *locked(&self.graph.now) = GraphNow {
                    outputs,
                    ..GraphNow::default()
                };
                Arc::clone(&self.graph) as Arc<dyn GraphPatch>
            }),
        });
        stream.set_stamp_clock(Arc::new(sim.stamp_clock()));
        Ok((stream, FakeDriver { sim: Box::new(sim) }))
    }
}

impl Backend for FakeBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Fake
    }

    fn probe(&self, device: &DeviceSelector) -> Presence {
        match device {
            DeviceSelector::Id(id) if id.0 != self.config.endpoints.id(Direction::Input) => {
                Presence::Absent
            }
            _ => self.outage.presence(),
        }
    }

    /// Counts the call and applies what [`FakeBackend::script_panel`] scripted.
    fn control_panel(&self, device: &DeviceSelector) -> Result<(), AudioError> {
        if let DeviceSelector::Id(id) = device
            && id.0 != self.config.endpoints.id(Direction::Input)
            && id.0 != self.config.endpoints.id(Direction::Output)
        {
            return Err(AudioError::DeviceNotFound {
                direction: Direction::Input,
                selector: device.to_string(),
            });
        }
        self.panel.opened.fetch_add(1, Ordering::AcqRel);
        if let Some((rate, frames)) = locked(&self.panel.on_open).take() {
            self.driver_reset(rate, frames);
        }
        Ok(())
    }

    fn enumerate(&self) -> Result<Vec<DeviceCaps>, AudioError> {
        let c = &self.current();
        let dir = |channels: u16, names: &Option<Vec<String>>, spare: u16| DirectionCaps {
            max_channels: channels,
            rates: vec![RateRange {
                min: c.sample_rate,
                max: c.sample_rate,
            }],
            buffer_frames: Some(FrameRange {
                min: c.block_frames,
                max: c.block_frames,
            }),
            formats: vec![SampleFormat::F32],
            default_rate: Some(c.sample_rate),
            default_buffer: Some(c.block_frames),
            channel_names: names.clone(),
            system_default: true,
            spare_channels: spare,
        };
        let input = Some(dir(c.inputs, &c.input_names, FAKE_SPARE_INPUTS));
        let output = (c.outputs > 0).then(|| dir(c.outputs, &c.output_names, 0));
        let device = |id: &str, name: &str, input, output, duplex_clock| DeviceCaps {
            backend: BackendKind::Fake,
            host: "fake".into(),
            id: DeviceId(id.into()),
            name: name.into(),
            input,
            output,
            duplex_clock,
            index: IndexExactness::Exact,
            latency: StaticLatency::Unknown,
            clock_sources: Vec::new(),
            notes: Vec::new(),
        };
        let mut list = match c.endpoints {
            FakeEndpoints::Duplex => vec![device(
                FAKE_DEVICE_ID,
                "simulated duplex device",
                input,
                output,
                ClockRelation::SingleCallback,
            )],
            FakeEndpoints::Split => vec![
                device(
                    FAKE_INPUT_ID,
                    SPLIT_NAME,
                    input,
                    None,
                    ClockRelation::Unknown,
                ),
                device(
                    FAKE_OUTPUT_ID,
                    SPLIT_NAME,
                    None,
                    output,
                    ClockRelation::Unknown,
                ),
            ],
        };
        if self.graph.second_output.load(Ordering::Acquire) {
            list.push(device(
                FAKE_SECOND_OUTPUT_ID,
                "simulated second playback device",
                None,
                (c.outputs > 0).then(|| dir(c.outputs, &c.output_names, 0)),
                ClockRelation::Unknown,
            ));
        }
        Ok(list)
    }

    fn open(&self, request: DuplexRequest) -> Result<DuplexStream, AudioError> {
        let (mut stream, driver) = self.open_manual(request)?;
        match self.config.drive {
            FakeDrive::Manual => {
                let mut slot = self.parked.lock().map_err(|_| AudioError::Backend {
                    backend: BackendKind::Fake,
                    operation: Operation::Open,
                    detail: "driver slot poisoned".into(),
                })?;
                *slot = Some(driver);
            }
            FakeDrive::Thread(pace) => {
                stream.set_delivery(Delivery::Device);
                let outage = Arc::clone(&self.outage);
                let mut c = self.current();
                let silent = self.panel.silent_opens.fetch_update(
                    Ordering::AcqRel,
                    Ordering::Acquire,
                    |n| n.checked_sub(1),
                );
                if silent.is_ok() {
                    c.stop_after_blocks = Some(0);
                }
                let panel = Arc::clone(&self.panel);
                let guard = spawn_driver(driver, pace, &c, outage, panel).map_err(|e| {
                    AudioError::Backend {
                        backend: BackendKind::Fake,
                        operation: Operation::Start,
                        detail: e.to_string(),
                    }
                })?;
                let drain = Duration::from_nanos(c.ns(2 * u64::from(c.block_frames)));
                stream.set_guard(Box::new(guard), drain);
            }
        }
        Ok(stream)
    }
}

struct ThreadGuard {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for ThreadGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            // A panicked driver thread has nothing left to clean up.
            let _ = t.join();
        }
    }
}

fn spawn_driver(
    mut driver: FakeDriver,
    pace: Pace,
    c: &FakeConfig,
    outage: Arc<Outage>,
    panel: Arc<Panel>,
) -> std::io::Result<ThreadGuard> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_t = Arc::clone(&stop);
    let limit = c.stop_after_blocks;
    let (sleeper, _) = crate::timer::sleeper()?;
    // Read before the thread starts: an outage begun after the open hits this stream.
    let born = outage.begun.load(Ordering::Acquire);
    let born_resets = panel.resets.load(Ordering::Acquire);
    let period = Duration::from_nanos(c.ns(u64::from(c.block_frames)));
    let late_xruns = c.late_xruns;
    let thread = std::thread::Builder::new()
        .name("ac2-fake-audio".into())
        .spawn(move || {
            // Paced from the instant the frames are stamped from, not from when this thread
            // first runs: the stamps then say when each frame was delivered.
            let mut t0 = driver.sim.origin();
            let mut ended = false;
            // Whether the device sat still (outage, reset, block limit) since the last block:
            // the time it sat is not lateness of the simulation. Nor is the time before this
            // thread first ran.
            let mut paused = true;
            while !stop_t.load(Ordering::Acquire) {
                if panel.resets.load(Ordering::Acquire) != born_resets {
                    // The driver reset itself under this stream, which is over.
                    if !ended {
                        ended = true;
                        driver
                            .sim
                            .events
                            .reset(crate::events::ResetReason::ResetRequest);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                    paused = true;
                    continue;
                }
                if outage.begun.load(Ordering::Acquire) != born {
                    // The device was reset under this stream: it never delivers again; a
                    // vanished one is reported ended by the host, a stalled one says nothing.
                    if !ended && outage.kind.load(Ordering::Acquire) == 2 {
                        ended = true;
                        driver.sim.events.end();
                    }
                    std::thread::sleep(Duration::from_millis(1));
                    paused = true;
                    continue;
                }
                if limit.is_some_and(|l| driver.blocks() >= l) {
                    std::thread::sleep(Duration::from_millis(1));
                    paused = true;
                    continue;
                }
                driver.step();
                if pace == Pace::Realtime {
                    // Paced by the device's own clock, as its stamps are: paced at the
                    // nominal rate, a fast device's capture would fall behind its delivery
                    // (8.4 ms in 20 min at +7 ppm), late frames no real device makes.
                    let due = driver.true_elapsed();
                    // A simulation that took longer than the device's period to make a
                    // block cannot hold real time: like a real device whose callback ran
                    // over, it counts an xrun and goes on from now, rather than catching up
                    // in a burst that would hide it (and make a load reading on it wrong).
                    if late_xruns {
                        let late = Instant::now().saturating_duration_since(t0 + due);
                        if late > period {
                            if !paused {
                                driver.sim.events.xrun();
                            }
                            t0 += late;
                        }
                        paused = false;
                    }
                    // A coalesced sleep would deliver the audio in lumps a real device
                    // never produces.
                    while Instant::now() < t0 + due {
                        sleeper.sleep_until(t0 + due);
                    }
                }
            }
        })?;
    Ok(ThreadGuard {
        stop,
        thread: Some(thread),
    })
}
