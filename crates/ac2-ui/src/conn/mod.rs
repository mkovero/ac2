//! The daemon link: one background thread with a small tokio runtime that owns the
//! [`Client`], the data subscription and the stimulus lease.
//!
//! The UI thread never awaits. It sends [`Request`]s and drains [`ConnEvent`]s once per
//! frame. What supersedes itself (the mirror, the newest frames) waits in a slot holding
//! only the newest, so a UI that stops drawing (minimised, occluded) never piles up
//! snapshots; replies and other events queue in order. The thread wakes the UI
//! (`request_repaint`) only for what changes the picture: new frame content, a stale or
//! liveness flip, a mirror change beyond a keepalive, a reply. Frames are drained as they
//! arrive ([`PollClock`]), and polled slower when idle or when the UI is not drawing. Ages between pushes are the UI's to count
//! ([`DataSnapshot::aged`]).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ac2_client::{
    Client, ClientConfig, ClientError, Latest, MirrorView, OnDrop, SentCall, StimulusLease,
    expect_body,
};
use ac2_proto::model::{
    BackendInfo, BackendKind, DelayFinding, DelayPick, DeviceId, FinderBand, Generator,
    GeneratorSettings, ImportFormat, ImportRole, InputSetup, LoopbackDetection, MeasConfig,
    Measurement, OwnedTraces, Preview, Smoothing, SplHistory, StreamConfig, TraceData, TraceMeta,
    TraceMicCurve, TraceSource,
};
use ac2_proto::topic::{Stream, Topic};
use ac2_proto::units::{ClientId, MeasId, Rev, RigId, Seconds, TraceId};
use ac2_proto::{Command, ErrorDetail, GridDef, GridId, ReplyBody, Subscription};
use tokio::sync::mpsc;

mod event;
mod fetch;
mod max_level;
mod meas_edit;
mod missed;
mod pacing;
mod request;
mod role;
mod stimulus;
pub(crate) mod words;

pub use missed::{CaptureResult, Miss};
use pacing::*;
use request::*;
use stimulus::*;

pub use event::{ConnEvent, GenRef, StimCall, StimEvent, StimRefusal};
pub use meas_edit::{Edited, MeasRefusal, target as meas_edit_target};
pub use pacing::{mirror_differs, same_picture};
pub(crate) use request::request_name;
pub use request::{export_format, write_new_file};

/// Where to connect.
#[derive(Clone, Debug)]
pub struct Target {
    /// Endpoints, CURVE and the name sent in `hello`.
    pub config: ClientConfig,
    /// `local daemon`, `daemon at host:port`.
    pub describe: String,
}

/// Newest frames per topic with their grids, as drained at `drained`.
#[derive(Clone, Debug)]
pub struct DataSnapshot {
    pub latest: Latest,
    pub grids: BTreeMap<GridId, Arc<GridDef>>,
    pub drained: Instant,
}

impl DataSnapshot {
    /// The same frames with their ages as of `now`: the link pushes a snapshot when frame
    /// content or a STALE flag changes, and in between the ages shown keep counting.
    pub fn aged(&self, now: Instant) -> Self {
        let dt = now.saturating_duration_since(self.drained);
        let mut latest = self.latest.clone();
        for f in latest.frames.values_mut() {
            f.since_new += dt;
            f.age = f.age.map(|a| a + dt.as_secs_f64());
        }
        Self {
            latest,
            grids: self.grids.clone(),
            drained: now.max(self.drained),
        }
    }
}

/// One measurement of a [`Request::Capture`]: `meas` stored as `name` (its name in the
/// toast is `label`), then deleting `replace` if the new capture displaced it from the slot.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureItem {
    pub meas: MeasId,
    pub label: String,
    pub name: String,
    pub replace: Option<TraceId>,
}

/// What the UI asks for.
#[derive(Clone, Debug)]
pub enum Request {
    /// A command whose reply only matters as success / failure. A measurement edit
    /// ([`meas_edit_target`]) is answered with [`ConnEvent::MeasEdited`] instead.
    Call { cmd: Command, what: String },
    /// The app's chain of measurement edits moved to this link generation (the link went
    /// down or another daemon answers): the edits sent from here on are answered with it,
    /// so an answer to one sent before is told apart, in whatever order the answers come.
    EditLink(u64),
    /// As [`Request::Call`], with words for each outcome: `done` once it is done (`quiet`:
    /// an earlier toast already said it, so success says nothing), `failed` (then the
    /// daemon's words) when refused, so a refusal never reads as done.
    Act {
        cmd: Command,
        done: String,
        quiet: bool,
        failed: String,
    },
    /// A change of the max level; its toast says what became of it ([`max_level`]).
    MaxLevel {
        args: ac2_proto::GenMaxLevelArgs,
        /// The key that sets the stimulus level, as the toast after a raise names it.
        level_key: String,
    },
    /// Acquire the lease if none is held and arm: measurement `meas`'s generator (its
    /// stored stimulus, or a sweep's or dynamics run's), or with none, `settings` ad hoc.
    /// `store`: the stimulus stored with the measurement first (`meas.update`), for one
    /// that keeps none yet, or a sweep's settings changed before its arm could go; refused,
    /// nothing is armed.
    StimArm {
        settings: GeneratorSettings,
        meas: Option<MeasId>,
        store: Option<Box<Command>>,
    },
    /// `gen.settings` under the held lease: a change of the armed or playing settings,
    /// which can never arm or fire.
    StimSettings(GeneratorSettings),
    /// `gen.fire` of generator `gen`, under the held lease (one is taken if none is held).
    StimFire(GenRef),
    /// `gen.stop` of every generator of the rig (any client may stop any).
    StimStop,
    /// `gen.stop` of generator `gen` alone.
    StimStopGen(GenRef),
    /// `sweep.run` of sweep measurement `meas` under the held lease (its generator armed);
    /// `update` first stores the settings it is run with (a level or outputs changed while
    /// armed), so the run plays what the top bar said.
    Sweep {
        meas: MeasId,
        /// The measurement's name, for messages.
        label: String,
        /// The measurement's `edit_rev` the bar showed it at: the daemon refuses the update
        /// when it moved.
        base: ac2_proto::units::Rev,
        /// The settings to store first, made on `base`.
        update: Option<Box<ac2_proto::model::MeasConfig>>,
    },
    /// `dynamics.run` of dynamics measurement `meas` under the held lease (its generator
    /// armed), replaying `rests_from`'s rests if set.
    DynamicsRun {
        meas: MeasId,
        rests_from: Option<TraceId>,
    },
    /// `level_steps.run` of level-steps measurement `meas` under the held lease (its
    /// generator armed).
    LevelStepsRun { meas: MeasId },
    /// `delay.find` on `meas` in `band` over `observation`, to insert `pick` from; the
    /// reducer decides what to insert once the finding is back.
    FindDelay {
        meas: MeasId,
        pick: DelayPick,
        band: FinderBand,
        observation: Option<Seconds>,
    },
    /// `trace.capture` of each of `items` into `slot`, one after the other, answered by
    /// one [`ConnEvent::Captured`].
    Capture { slot: u8, items: Vec<CaptureItem> },
    /// Read a local file and `trace.import` it (`ir`: how a WAV impulse response is read;
    /// `None` for a text file). The client reads it, so a remote daemon gets its content.
    Import {
        path: std::path::PathBuf,
        role: ImportRole,
        /// Where it is listed.
        owner: ac2_proto::model::TraceOwner,
        ir: Option<ac2_proto::model::IrImport>,
    },
    /// Read a local mic-curve file and `cal.curve_import` it as a curve of `mic` (the label
    /// from the file), setting `input`'s mic name when given.
    ImportCurve {
        path: std::path::PathBuf,
        mic: String,
        input: Option<u16>,
    },
    /// `trace.export` of `trace` (named `name`) as ac2 CSV, written to `path`, or into it
    /// under the daemon's suggested file name when `path` is a folder.
    ExportTrace {
        trace: TraceId,
        name: String,
        path: std::path::PathBuf,
    },
    /// `stream.devices`, for the stream dialog.
    Devices,
    /// `stream.open`, then `stream.inputs` with the mic names; [`ConnEvent::StreamOpened`]
    /// once both succeeded.
    OpenStream {
        config: StreamConfig,
        inputs: Vec<InputSetup>,
        pairs: Vec<ac2_proto::model::Pair>,
        what: String,
    },
    /// Remote inputs changed: `rig.pair` first when `pair` is given (pairing with the
    /// input's rig), then `stream.open` with `config` (the open stream with the remote
    /// input added or removed, everything else kept).
    RemoteStream {
        pair: Option<ac2_proto::model::RigPeer>,
        config: StreamConfig,
        what: String,
    },
    /// Open or renew the capture-only preview of a device, with what its inputs are
    /// declared to be (its frames then say what each column is).
    Preview {
        backend: BackendKind,
        device: DeviceId,
        inputs: Vec<ac2_proto::model::PreviewInput>,
        pairs: Vec<ac2_proto::model::Pair>,
    },
    /// Close the preview.
    PreviewStop,
    /// Subscribe to the input meters (`stream/`), or stop.
    Meters(bool),
    /// `stream.detect_loopback` under the stimulus lease (taken for it when not held).
    DetectLoopback(crate::stream_dialog::DetectRequest),
    /// `meas.create` then `meas.start` (as `ac2 meas new --start`).
    CreateMeas { config: MeasConfig },
    /// `walk.new` (a [`ac2_proto::Command::WalkNew`]); the walk comes back as
    /// [`ConnEvent::WalkCreated`].
    NewWalk { cmd: Command, name: String },
    /// `spl.history_get` of SPL meter `meas` over the history the strip keeps
    /// ([`ConnEvent::LeqBackfill`]).
    LeqBackfill { meas: MeasId, ask: u64 },
    /// `spl.history_get` of a range of SPL meter `meas`'s log at `step_s` seconds a point
    /// ([`ConnEvent::LeqSpan`]).
    LeqSpan {
        meas: MeasId,
        /// Second indices of the meter's log, inclusive.
        from: u64,
        to: u64,
        step_s: u32,
        ask: u64,
    },
    /// Every row of one of SPL meter `info.meas`'s logs (`spl.log_get`, paged), written as
    /// the log CSV to `path` on this computer, its folder made first; a reply toast says
    /// how many seconds went where.
    ExportLeqLog {
        info: ac2_proto::spl_log::SplLogInfo,
        log: ac2_proto::model::SplLogWhich,
        path: std::path::PathBuf,
    },
    /// `spl.band_log_get` of a span, its average alone ([`ConnEvent::BandLog`]).
    BandLogGet(crate::leq_dialog::Ask),
    /// `dynamics.envelope` of one step of one input ([`ConnEvent::DynamicsEnvelope`]).
    DynamicsEnvelope {
        trace: TraceId,
        input: u16,
        step: u32,
    },
    /// `spl.band_transfer` into `meas` ([`ConnEvent::BandTransfer`]).
    BandTransfer {
        meas: MeasId,
        sources: Box<crate::leq_dialog::Sources>,
        /// The place the limits are for.
        place: String,
    },
    /// The measurement streams to receive: what the visible panes draw and what the
    /// reducer folds (an IR nobody shows is never computed, since the daemon derives it
    /// only for subscribers). Kept across reconnects.
    Topics(HashSet<Topic>),
    /// How often new frames may reach the UI: what the visible panes can show.
    DisplayPeriod(Duration),
    /// Drop the connection and connect again now.
    Reconnect,
    /// `server.info` ([`ConnEvent::Server`]).
    ServerInfo,
    /// `auth.authorize`, `auth.revoke`, `server.network`; answered with the new info
    /// ([`ConnEvent::Server`] carrying `what` when done, `failed` when not).
    ServerCall {
        cmd: Command,
        what: String,
        failed: String,
    },
    /// A Sessions-dialog job ([`ConnEvent::SessionProgress`] while it moves a file,
    /// [`ConnEvent::Sessions`] when it ends).
    Sessions(crate::sessions::SessionJob),
    /// `file.list` ([`ConnEvent::SessionList`]).
    SessionList,
}

// One message per operator action, moved once through the channel: boxing the request
// would add an allocation per action and buy nothing.
#[allow(clippy::large_enum_variant)]
enum Ctl {
    Req(Request),
    Shutdown,
}

/// Wakes the UI thread.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What the link has reported and the UI not yet taken.
#[derive(Default)]
struct Inbox {
    /// Ordered events (connection, replies, stimulus): each one matters.
    events: Vec<ConnEvent>,
    /// The newest mirror view.
    mirror: Option<Arc<MirrorView>>,
    /// The newest frames.
    data: Option<Arc<DataSnapshot>>,
    /// `leq` frames a newer snapshot replaced before the UI took them: the Leq history folds
    /// every second, so these are delivered (in order, before the newest) and never dropped
    /// while the UI is not drawing. Each holds only `leq` topics.
    leq: VecDeque<Arc<DataSnapshot>>,
    /// When the UI was woken without draining since: another wake adds nothing, and one
    /// long unanswered means the UI is not drawing (minimised, occluded).
    woken: Option<Instant>,
}

impl Inbox {
    /// Everything, in delivery order; the UI is awake again.
    fn take(&mut self) -> Vec<ConnEvent> {
        self.woken = None;
        let mut out = std::mem::take(&mut self.events);
        out.extend(self.leq.drain(..).map(ConnEvent::Data));
        out.extend(self.mirror.take().map(ConnEvent::Mirror));
        out.extend(self.data.take().map(ConnEvent::Data));
        out
    }
}

/// Most `leq` backlog snapshots kept for a UI that is not drawing: the Leq history's span
/// at one a second, beyond which the history is rebuilt from the meter's log anyway.
const LEQ_BACKLOG: usize = ac2_scene::leq::HISTORY_S as usize;

type Shared = Arc<Mutex<Inbox>>;

fn lock(s: &Shared) -> std::sync::MutexGuard<'_, Inbox> {
    s.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Handle to the link thread. Dropping it stops the stimulus (if held) and releases the
/// lease, waiting at most [`QUIT_GRACE`] for that.
pub struct Conn {
    tx: mpsc::UnboundedSender<Ctl>,
    inbox: Shared,
    thread: Option<JoinHandle<()>>,
    /// Signalled (or dropped) when the link thread is done.
    done: std_mpsc::Receiver<()>,
}

impl std::fmt::Debug for Conn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Conn").finish_non_exhaustive()
    }
}

/// Longest a quit waits for the stimulus stop and lease release (decision K6). Past it the
/// app exits anyway: an unreachable daemon must not hold the window open, and its lease
/// expiry (1.5 s) fades the output out regardless.
pub const QUIT_GRACE: Duration = Duration::from_secs(1);

/// Retry delay after a failed connect.
pub const RETRY_EVERY: Duration = Duration::from_secs(2);
/// Deadline of one connect attempt (`hello` round trip).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Display period until the UI says otherwise: 30 frames a second.
pub const DISPLAY_PERIOD: Duration = Duration::from_millis(33);
/// Data poll period while no frame content changes or the UI is not drawing: still often
/// enough to see a STALE flag flip or a measurement start within a quarter second.
const IDLE_POLL: Duration = Duration::from_millis(250);
/// A UI that has not drained this long after a wake is not drawing (minimised, occluded):
/// the link polls at [`IDLE_POLL`] until it drains again.
const UI_AWAY: Duration = Duration::from_secs(1);
/// How long after the last new frame the link keeps polling at the display period.
const ACTIVE_HOLD: Duration = Duration::from_secs(1);

impl Conn {
    pub fn start(target: Target, wake: Wake) -> std::io::Result<Self> {
        let (tx, ctl_rx) = mpsc::unbounded_channel();
        let inbox = Shared::default();
        let out = Out {
            inbox: inbox.clone(),
            wake,
        };
        let (done_tx, done) = std_mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("ac2-ui link".into())
            .spawn(move || {
                // Dropped on every exit path, panics included: the closer stops waiting.
                let _done = done_tx;
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .thread_name("ac2-ui io")
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        out.send(ConnEvent::Failed {
                            target: target.describe.clone(),
                            error: format!("runtime: {e}"),
                            down: ac2_scene::chrome::RigDown::Unreachable,
                            retry_in: Duration::MAX,
                        });
                        return;
                    }
                };
                rt.block_on(run(target, ctl_rx, out));
            })?;
        Ok(Self {
            tx,
            inbox,
            thread: Some(thread),
            done,
        })
    }

    pub fn send(&self, r: Request) {
        let _ = self.tx.send(Ctl::Req(r));
    }

    /// Everything reported since the last call: the ordered events, then the `leq` frames
    /// that would otherwise be lost, then the newest mirror and the newest frames.
    pub fn drain(&self) -> Vec<ConnEvent> {
        lock(&self.inbox).take()
    }
}

impl Conn {
    /// Stops the stimulus (if held), releases the lease and ends the link, waiting at most
    /// [`QUIT_GRACE`]. `true` when the link finished in time; otherwise its thread is left
    /// to the process exit and the daemon's lease expiry stops the output.
    pub fn close(mut self) -> bool {
        self.shutdown()
    }

    fn shutdown(&mut self) -> bool {
        let _ = self.tx.send(Ctl::Shutdown);
        self.finish(Instant::now() + QUIT_GRACE)
    }

    /// Waits until `deadline` for the link to end after its shutdown was sent.
    fn finish(&mut self, deadline: Instant) -> bool {
        let Some(t) = self.thread.take() else {
            return true;
        };
        let left = deadline.saturating_duration_since(Instant::now());
        match self.done.recv_timeout(left) {
            Err(std_mpsc::RecvTimeoutError::Timeout) => false,
            Ok(()) | Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                let _ = t.join();
                true
            }
        }
    }
}

/// Closes every link at once: each stops the stimulus it holds and releases its lease in
/// parallel, all within one [`QUIT_GRACE`], so quitting with several rigs waits no longer
/// than with one. `true` when every link finished in time.
pub fn close_all(conns: Vec<Conn>) -> bool {
    for c in &conns {
        let _ = c.tx.send(Ctl::Shutdown);
    }
    let deadline = Instant::now() + QUIT_GRACE;
    let mut all = true;
    for mut c in conns {
        all &= c.finish(deadline);
    }
    all
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Clone)]
struct Out {
    inbox: Shared,
    wake: Wake,
}

impl Out {
    fn wake_once(&self, mut i: std::sync::MutexGuard<'_, Inbox>) {
        if i.woken.is_none() {
            i.woken = Some(Instant::now());
            drop(i);
            (self.wake)();
        }
    }

    fn send(&self, e: ConnEvent) {
        let mut i = lock(&self.inbox);
        if matches!(e, ConnEvent::Connecting { .. } | ConnEvent::Failed { .. }) {
            // What the previous connection left untaken describes a daemon that is gone.
            i.mirror = None;
            i.data = None;
            i.leq.clear();
        }
        i.events.push(e);
        self.wake_once(i);
    }

    /// The newest mirror view; the UI is woken only when `wake` (a change it shows).
    fn mirror(&self, v: Arc<MirrorView>, wake: bool) {
        let mut i = lock(&self.inbox);
        i.mirror = Some(v);
        if wake {
            self.wake_once(i);
        }
    }

    /// The newest frames; the UI is woken only when `wake` (a change it shows). A snapshot
    /// the UI has not taken keeps its `leq` frames that this one does not carry.
    fn data(&self, d: Arc<DataSnapshot>, wake: bool) {
        let mut i = lock(&self.inbox);
        if let Some(old) = i.data.take()
            && let Some(lost) = leq_only(&old, &d)
        {
            if i.leq.len() >= LEQ_BACKLOG {
                i.leq.pop_front();
            }
            i.leq.push_back(Arc::new(lost));
        }
        i.data = Some(d);
        if wake {
            self.wake_once(i);
        }
    }

    /// Wakes the UI for what it already holds.
    fn wake(&self) {
        self.wake_once(lock(&self.inbox));
    }

    /// The UI has not drained for [`UI_AWAY`] since it was woken: it is not drawing.
    fn ui_behind(&self) -> bool {
        lock(&self.inbox)
            .woken
            .is_some_and(|t| t.elapsed() >= UI_AWAY)
    }
}

enum Next {
    Reconnect,
    /// The rig said it turned its network off: the link is down on purpose.
    NetworkOff,
    /// The daemon refused a data connection of this app: said as the reason, retried;
    /// `served`: frames came in the session before.
    Refused {
        reason: ac2_proto::DataRefusal,
        served: bool,
    },
    Exit,
}

/// What the UI asked to receive; kept across reconnects and applied to each connection.
#[derive(Debug)]
struct Wants {
    /// The input meters (`stream/`).
    meters: bool,
    topics: HashSet<Topic>,
    period: Duration,
    /// [`Request::EditLink`]'s generation, carried by every measurement edit's answer.
    edit_link: u64,
}

use ac2_scene::chrome::RigDown;

async fn run(target: Target, mut ctl: mpsc::UnboundedReceiver<Ctl>, out: Out) {
    let mut wants = Wants {
        meters: false,
        topics: HashSet::new(),
        period: DISPLAY_PERIOD,
        edit_link: 0,
    };
    // The rig turned its network off and has not answered since: every failed attempt
    // reads as that, not as a fault, until it answers again.
    let mut off = false;
    let mut refused = pacing::RefusedBackoff::default();
    loop {
        out.send(ConnEvent::Connecting {
            target: target.describe.clone(),
        });
        let attempt =
            tokio::time::timeout(CONNECT_TIMEOUT, Client::connect(target.config.clone())).await;
        let client = match attempt {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                let why = describe_err(&e, &target);
                let down = match e {
                    ac2_client::ClientError::NotAuthorized { .. } => RigDown::NotAuthorized,
                    _ if off => RigDown::NetworkOff,
                    _ => RigDown::Unreachable,
                };
                if wait_retry(
                    &target,
                    &mut ctl,
                    &out,
                    (why, down),
                    RETRY_EVERY,
                    &mut wants,
                )
                .await
                {
                    continue;
                }
                return;
            }
            Err(_) => {
                let why = not_responding(&target);
                let down = if off {
                    RigDown::NetworkOff
                } else {
                    RigDown::Unreachable
                };
                if wait_retry(
                    &target,
                    &mut ctl,
                    &out,
                    (why, down),
                    RETRY_EVERY,
                    &mut wants,
                )
                .await
                {
                    continue;
                }
                return;
            }
        };
        off = false;
        let w = client.welcome();
        out.send(ConnEvent::Connected {
            target: target.describe.clone(),
            server: w.server,
            client_id: w.client_id,
            rig_id: w.rig_id,
            name: w.name,
        });
        let next = session(client, &mut ctl, &out, &mut wants).await;
        if !matches!(next, Next::Refused { .. }) {
            refused.ended();
        }
        match next {
            Next::Reconnect => continue,
            Next::NetworkOff => {
                off = true;
                let why = ac2_scene::network::RIG_NETWORK_OFF.to_owned();
                if !wait_retry(
                    &target,
                    &mut ctl,
                    &out,
                    (why, RigDown::NetworkOff),
                    RETRY_EVERY,
                    &mut wants,
                )
                .await
                {
                    return;
                }
            }
            Next::Refused { reason, served } => {
                let pause = refused.refused(served);
                let ac2_proto::DataRefusal::TooManyConnections { limit } = reason;
                let retry_s = pause.as_secs();
                let why = ac2_scene::chrome::rig_refused(limit, retry_s);
                let down = (why, RigDown::Refused { limit, retry_s });
                if !wait_retry(&target, &mut ctl, &out, down, pause, &mut wants).await {
                    return;
                }
            }
            Next::Exit => return,
        }
    }
}

/// Reports the failure and waits `pause`; `false` when the UI is shutting down.
async fn wait_retry(
    target: &Target,
    ctl: &mut mpsc::UnboundedReceiver<Ctl>,
    out: &Out,
    (error, down): (String, RigDown),
    pause: Duration,
    wants: &mut Wants,
) -> bool {
    out.send(ConnEvent::Failed {
        target: target.describe.clone(),
        error,
        down,
        retry_in: pause,
    });
    let deadline = tokio::time::sleep(pause);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => return true,
            c = ctl.recv() => match c {
                None | Some(Ctl::Shutdown) => return false,
                Some(Ctl::Req(Request::Reconnect)) => return true,
                Some(Ctl::Req(Request::StimStop)) => {
                    // Nothing to stop through: no connection, so no lease of ours either.
                    out.send(ConnEvent::Stimulus(StimEvent::Stopped(None)));
                }
                Some(Ctl::Req(Request::StimStopGen(r#gen))) => {
                    out.send(ConnEvent::StimFor {
                        r#gen,
                        ev: StimEvent::Stopped(None),
                    });
                }
                Some(Ctl::Req(Request::Devices)) => {
                    out.send(ConnEvent::Devices(Err("not connected".into())));
                }
                Some(Ctl::Req(Request::Preview { backend, device, .. })) => {
                    out.send(ConnEvent::Preview {
                        backend,
                        device,
                        result: Err("not connected".into()),
                    });
                }
                Some(Ctl::Req(Request::DetectLoopback(_))) => {
                    out.send(ConnEvent::LoopbackDetected(Err("not connected".into())));
                }
                Some(Ctl::Req(Request::ServerInfo)) => out.send(ConnEvent::Server {
                    what: None,
                    result: Err("not connected".into()),
                }),
                Some(Ctl::Req(Request::ServerCall { failed, .. })) => out.send(ConnEvent::Server {
                    what: Some(failed),
                    result: Err("not connected".into()),
                }),
                // Applied on the next connection.
                Some(Ctl::Req(Request::Meters(on))) => wants.meters = on,
                Some(Ctl::Req(Request::Topics(t))) => wants.topics = t,
                Some(Ctl::Req(Request::DisplayPeriod(p))) => wants.period = p,
                // Asked again once connected: the history follows the daemon's log.
                Some(Ctl::Req(Request::LeqBackfill { .. })) => {}
                Some(Ctl::Req(Request::LeqSpan { meas, ask, .. })) => out.send(ConnEvent::LeqSpan {
                    meas,
                    ask,
                    result: Err("not connected".into()),
                }),
                Some(Ctl::Req(Request::BandLogGet(ask))) => out.send(ConnEvent::BandLog {
                    ask,
                    result: Err("not connected".into()),
                }),
                Some(Ctl::Req(Request::DynamicsEnvelope { trace, input, step })) => {
                    out.send(ConnEvent::DynamicsEnvelope {
                        key: (trace, input, step),
                        result: Err("not connected".into()),
                    });
                }
                Some(Ctl::Req(Request::BandTransfer { .. })) => {
                    out.send(ConnEvent::BandTransfer(Err("not connected".into())));
                }
                // Answered per curve, as a capture the daemon refused: the slot's toast and
                // its capture in flight end the usual way.
                Some(Ctl::Req(Request::Capture { slot, items })) => {
                    out.send(ConnEvent::Captured {
                        slot,
                        results: items
                            .into_iter()
                            .map(|i| (i.label, Err((Miss::NotDone, "not connected".into()))))
                            .collect(),
                    });
                }
                Some(Ctl::Req(Request::PreviewStop)) => {}
                Some(Ctl::Req(Request::Act { failed, .. })) => out.send(ConnEvent::Reply {
                    what: failed,
                    result: Err("not connected".into()),
                }),
                Some(Ctl::Req(Request::EditLink(n))) => wants.edit_link = n,
                Some(Ctl::Req(Request::Call { cmd, what })) if let Some(meas) = meas_edit_target(&cmd) => {
                    let what = words::refused_what(&cmd, what);
                    out.send(meas_edit::not_connected(meas, what, wants.edit_link));
                }
                Some(Ctl::Req(r)) => out.send(ConnEvent::Reply {
                    what: request_name(&r),
                    result: Err("not connected".into()),
                }),
            },
        }
    }
}

/// A link problem that is not a command's failure, as an error toast.
fn tracing_free_note(out: &Out, what: &str, e: &str) {
    out.send(ConnEvent::Reply {
        what: what.into(),
        result: Err(e.into()),
    });
}

async fn session(
    client: Client,
    ctl: &mut mpsc::UnboundedReceiver<Ctl>,
    out: &Out,
    wants: &mut Wants,
) -> Next {
    let mut subscribed: HashSet<Topic> = HashSet::new();
    resubscribe(&client, &mut subscribed, &wants.topics, out);
    if wants.meters {
        let _ = client.subscribe(Subscription::InputMeters);
    }
    let (stim_tx, stim_rx) = mpsc::unbounded_channel();
    let stim = tokio::spawn(stimulus_task(client.clone(), stim_rx, out.clone()));
    let (preview_tx, preview_rx) = mpsc::unbounded_channel();
    let preview = tokio::spawn(preview_task(client.clone(), preview_rx, out.clone()));
    let mut mirror = client.watch();
    let mut shown_mirror: Option<Arc<MirrorView>> = None;
    let mut poll = DataPoll::default();
    let mut clock = PollClock::new(tokio::time::Instant::now());
    // Served columns carry the trace's display smoothing and mic curve, and an EQ curve its
    // set's rev: a new setting means new data.
    type Shown = (Option<Smoothing>, Option<Box<TraceMicCurve>>, Option<u32>);
    let mut fetched: HashMap<TraceId, Shown> = HashMap::new();
    let (fetch_tx, fetch_rx) = mpsc::unbounded_channel();
    let mut fetcher = tokio::spawn(fetch::fetch_worker(
        fetch_rx,
        {
            let (client, out) = (client.clone(), out.clone());
            move |id, job| fetch::fetch_curve(client.clone(), id, job, out.clone())
        },
        fetch::RETRY_PAUSE,
    ));
    let next = loop {
        tokio::select! {
            c = ctl.recv() => match c {
                None | Some(Ctl::Shutdown) => break Next::Exit,
                Some(Ctl::Req(Request::Reconnect)) => break Next::Reconnect,
                Some(Ctl::Req(Request::Meters(on))) => {
                    if on != wants.meters {
                        wants.meters = on;
                        let r = if on {
                            client.subscribe(Subscription::InputMeters)
                        } else {
                            client.unsubscribe(Subscription::InputMeters)
                        };
                        if let Err(e) = r {
                            tracing_free_note(out, "meters", &e.to_string());
                        }
                    }
                }
                Some(Ctl::Req(Request::Topics(t))) => {
                    wants.topics = t;
                    resubscribe(&client, &mut subscribed, &wants.topics, out);
                    // A new stream's first frame is worth showing at the display rate.
                    clock.poll_now(tokio::time::Instant::now());
                }
                Some(Ctl::Req(Request::DisplayPeriod(p))) => wants.period = p,
                Some(Ctl::Req(Request::EditLink(n))) => wants.edit_link = n,
                Some(Ctl::Req(r @ (Request::Preview { .. } | Request::PreviewStop))) => {
                    let _ = preview_tx.send(r);
                }
                Some(Ctl::Req(r)) => handle(&client, r, wants.edit_link, &stim_tx, out),
            },
            silent = client.await_dead() => {
                if client.network_turned_off() {
                    break Next::NetworkOff;
                }
                if let Some(reason) = client.data_refused() {
                    break Next::Refused { reason, served: poll.last_new.is_some() };
                }
                // The transport may still look connected (a half-open TCP connection after
                // the link dropped), so libzmq would never reconnect by itself: drop the
                // client, which closes all three sockets, and connect anew.
                tracing_free_note(
                    out,
                    "daemon",
                    &format!(
                        "no keepalive for {}, reconnecting",
                        ac2_scene::format::age(silent.as_secs_f64())
                    ),
                );
                break Next::Reconnect;
            },
            changed = mirror.changed() => {
                if changed.is_err() {
                    break Next::Reconnect;
                }
                let v = mirror.borrow_and_update().clone();
                // A want the worker cannot take would be lost while `fetched` says it is
                // shown; a new session starts a new worker and fetches everything again.
                let mut worker_gone = false;
                if let Some(st) = &v.state {
                    for t in &st.traces {
                        // An EQ set's filter curve is recomputed on every edit of the set.
                        let eq_rev = match t.source {
                            TraceSource::Eq { rev, .. } => Some(rev),
                            _ => None,
                        };
                        let shown = (t.edit.smoothing, t.mic_curve.clone(), eq_rev);
                        let before = fetched.insert(t.id, shown.clone());
                        if before.as_ref() != Some(&shown) {
                            let job = if t.kind == ac2_proto::model::TraceKind::Dynamics {
                                fetch::CurveJob::Dynamics
                            } else {
                                fetch::CurveJob::Trace(t.grid_id)
                            };
                            let want = if before.is_some() {
                                fetch::Want::Refetch(t.id, job)
                            } else {
                                fetch::Want::Fetch(t.id, job)
                            };
                            worker_gone |= fetch_tx.send(want).is_err();
                        }
                    }
                    let listed: HashSet<TraceId> = st.traces.iter().map(|t| t.id).collect();
                    fetched.retain(|id, _| {
                        let kept = listed.contains(id);
                        if !kept {
                            worker_gone |= fetch_tx.send(fetch::Want::Gone(*id)).is_err();
                        }
                        kept
                    });
                }
                if worker_gone {
                    tracing_free_note(out, "traces", "the curve fetcher stopped, reconnecting");
                    break Next::Reconnect;
                }
                // Keepalives arrive four times a second and change only their own time:
                // the UI takes those with its next pass, and liveness flips wake it (the
                // data poll sees `responding` change).
                let wake = shown_mirror.as_ref().is_none_or(|s| mirror_differs(s, &v));
                if wake {
                    shown_mirror = Some(v.clone());
                }
                out.mirror(v, wake);
            },
            () = tokio::time::sleep_until(clock.next) => {
                let active = poll.poll(&client, out).await;
                clock.polled(tokio::time::Instant::now(), active, out.ui_behind(), wants.period);
                // Said before the rig closed the connection: no keepalive will come, and
                // waiting for their silence would read as a fault meanwhile.
                if client.network_turned_off() {
                    break Next::NetworkOff;
                }
                // A refused connection is served nothing: what is shown would go stale
                // without a word, so the link says why and connects again.
                if let Some(reason) = client.data_refused() {
                    break Next::Refused { reason, served: poll.last_new.is_some() };
                }
            },
            () = client.data_changed(), if clock.watch => {
                clock.arrived(tokio::time::Instant::now());
            },
        }
    };
    // The fetch worker stops its fetches in flight when its channel closes, so no curve of
    // this session lands after the next one began.
    drop(fetch_tx);
    let _ = tokio::time::timeout(QUIT_GRACE, &mut fetcher).await;
    fetcher.abort();
    // The preview task ends with its channel; the daemon expires a preview nobody renews.
    drop(preview_tx);
    preview.abort();
    // Closing the channel makes the stimulus task stop the output and release the lease.
    drop(stim_tx);
    let _ = tokio::time::timeout(QUIT_GRACE, stim).await;
    next
}

/// Subscribes to the topics in `want` not yet in `have` and drops the rest.
fn resubscribe(client: &Client, have: &mut HashSet<Topic>, want: &HashSet<Topic>, out: &Out) {
    let gone: Vec<Topic> = have.difference(want).copied().collect();
    for t in gone {
        have.remove(&t);
        if let Err(e) = client.unsubscribe(Subscription::Topic(t)) {
            tracing_free_note(out, "unsubscribe", &e.to_string());
        }
    }
    for t in want {
        if !have.contains(t) {
            match client.subscribe(Subscription::Topic(*t)) {
                Ok(()) => {
                    have.insert(*t);
                }
                Err(e) => tracing_free_note(out, "subscribe", &e.to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests;
