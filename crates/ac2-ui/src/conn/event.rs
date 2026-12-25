//! What the link reports to the UI: [`ConnEvent`]s, drained once per frame, and the
//! stimulus lease's outcomes.

use super::*;

/// What the link reports.
#[derive(Clone, Debug)]
pub enum ConnEvent {
    Connecting {
        target: String,
    },
    Connected {
        target: String,
        server: String,
        client_id: ClientId,
        /// The daemon's identity and display name, from its hello reply.
        rig_id: RigId,
        name: String,
    },
    Failed {
        target: String,
        error: String,
        down: ac2_scene::chrome::RigDown,
        retry_in: Duration,
    },
    Mirror(Arc<MirrorView>),
    Data(Arc<DataSnapshot>),
    /// A stored trace's data and grid (fetched once per trace, again when its display
    /// smoothing changes).
    Trace(Arc<TraceData>, Arc<GridDef>),
    /// A command finished; `Err` carries the daemon's (or the transport's) message.
    Reply {
        what: String,
        result: Result<(), String>,
    },
    /// An edit of measurement `meas` (a [`Request::MeasEdit`]) finished, with the
    /// measurement as committed; `link` is the request's.
    MeasEdited {
        meas: MeasId,
        what: String,
        link: u64,
        result: Edited,
    },
    /// A command was refused as made on a configuration (or the rig settings) another
    /// client changed first: the daemon's `conflict`.
    Conflict {
        what: String,
        error: String,
    },
    /// A command succeeded with warnings the operator should hear about (sent before its
    /// `Reply`).
    Warnings(Vec<ac2_proto::Warning>),
    /// A `delay.find` answered; `pick` is what the operator asked to insert.
    DelayFound {
        meas: MeasId,
        pick: DelayPick,
        finding: Box<DelayFinding>,
    },
    /// A capture into a slot finished: per item of the request, in its order, the item's
    /// measurement name and the trace stored or why none was.
    Captured {
        slot: u8,
        results: Vec<(String, super::CaptureResult)>,
    },
    /// A stimulus outcome of no one generator's: a stop of every generator of the rig, a
    /// lost lease.
    Stimulus(StimEvent),
    /// The answer to a request of generator `gen`'s: its arm, fire, stop, change or run.
    StimFor {
        r#gen: GenRef,
        ev: StimEvent,
    },
    /// `stream.devices` answered (or could not be asked).
    Devices(Result<Vec<BackendInfo>, String>),
    /// `stream.preview` of `backend`/`device` answered.
    Preview {
        backend: BackendKind,
        device: DeviceId,
        result: Result<Preview, String>,
    },
    /// `stream.detect_loopback` answered (or could not run).
    LoopbackDetected(Result<LoopbackDetection, String>),
    /// The stream dialog's stream is open (and its mic names set).
    StreamOpened,
    /// The stream dialog's stream did not open (or its mic names were not set): said
    /// after the failed reply.
    StreamOpenFailed,
    /// A measurement was created (and, unless a reply says otherwise, started).
    MeasCreated(Box<Measurement>),
    /// `walk.new` answered with the walk.
    WalkCreated(Box<ac2_proto::model::WalkState>),
    /// `server.info` (`what: None`), or a `server.*` change named `what`, answered with the
    /// daemon's server info or why not.
    Server {
        what: Option<String>,
        result: Result<Box<ac2_proto::model::ServerInfo>, String>,
    },
    /// The Leq history of SPL meter `meas` as the daemon rebuilt it from the meter's log
    /// ([`Request::LeqBackfill`] number `ask`).
    LeqBackfill {
        meas: MeasId,
        ask: u64,
        result: Result<Box<SplHistory>, String>,
    },
    /// A span of an SPL meter's log at a resolution, for a history strip looking back
    /// ([`Request::LeqSpan`] number `ask`).
    LeqSpan {
        meas: MeasId,
        ask: u64,
        result: Result<Box<SplHistory>, String>,
    },
    /// A dynamics trace's step table (`dynamics.table`), fetched as the trace is listed.
    DynamicsTable(TraceId, Box<ac2_proto::model::DynamicsTable>),
    /// One step's envelopes of one input ([`Request::DynamicsEnvelope`]).
    DynamicsEnvelope {
        key: crate::state::dynamics::EnvelopeKey,
        result: Result<Box<ac2_proto::model::DynamicsEnvelope>, String>,
    },
    /// A span of a band log read back ([`Request::BandLogGet`]).
    BandLog {
        ask: crate::leq_dialog::Ask,
        result: Result<Box<ac2_proto::model::SplBandLog>, String>,
    },
    /// `spl.band_transfer` answered with the meter that took the transfer, or why not.
    BandTransfer(Result<Box<Measurement>, String>),
    /// A [`Request::Sessions`] job ended.
    Sessions(Box<crate::sessions::SessionOutcome>),
    /// A session file moving: `uploading fri.ac2session: 1.2 of 3.4 MB`.
    SessionProgress(String),
    /// `file.list` answered.
    SessionList(Result<Vec<ac2_proto::model::SessionFile>, String>),
}

/// Stimulus lease outcomes.
#[derive(Clone, Debug, PartialEq)]
pub enum StimEvent {
    /// Lease held and the generator armed (not emitting). Each accepted call carries the
    /// generator as the daemon's reply has it: its `rev` says whether it is newer than a
    /// mirror, its `lease` which lease the mirror's states belong to.
    Armed(Box<Generator>),
    /// A change of the armed or playing settings ([`super::Request::StimSettings`]) was
    /// taken.
    Set(Box<Generator>),
    /// The fire ([`super::Request::StimFire`]) was taken: the generator plays.
    Fired(Box<Generator>),
    /// Output stopped and the lease released (or no lease was held and `gen.stop` was sent),
    /// with the generator as the daemon's reply has it (`None`: nothing was sent): a mirror
    /// below its revision still shows the generator as it was before the stop.
    Stopped(Option<Box<Generator>>),
    /// The daemon refused a refresh: the lease expired or was taken over.
    Lost(String),
    /// `call` was refused or never reached the daemon. Each call says which it was, since
    /// what the app goes back to differs: a refused change leaves the lease as the daemon
    /// holds it, a refused arm leaves nothing armed, a refused run leaves it armed.
    Failed {
        call: StimCall,
        why: StimRefusal,
        msg: String,
    },
    /// A sweep run's new settings stored as its measurement's, at `edit_rev`, before the
    /// run, or its arm, was sent.
    SweepStored {
        meas: MeasId,
        edit_rev: Rev,
    },
    /// `ir.capture` started this run.
    SweepStarted(Box<ac2_proto::model::SweepRun>),
    DynamicsStarted(Box<ac2_proto::model::DynamicsRun>),
    LevelStepsStarted(Box<ac2_proto::model::LevelStepsRun>),
}

/// Which generator a stimulus request acts on: this connection's own (ad hoc, keyed by the
/// lease the link holds, which the app does not name before it is taken), or one by its key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GenRef {
    #[default]
    Own,
    Key(ac2_proto::model::GenKey),
}

impl GenRef {
    /// Measurement `meas`'s generator.
    pub fn meas(meas: MeasId) -> Self {
        Self::Key(ac2_proto::model::GenKey::Meas { meas })
    }
}

/// What the daemon's refusal of a stimulus call says, as its typed detail has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StimRefusal {
    /// The lease is not armed (the daemon disarmed it): nothing the app sent can play.
    NotArmed,
    /// The run's measurement was changed since the app read it: it would play settings
    /// nobody here saw.
    MeasChanged,
    /// An output another generator plays on (outputs are owned, never summed): the
    /// output and the generator owning it, for the app to name.
    OutputOwned {
        output: u16,
        owner: ac2_proto::model::GenKey,
    },
    /// Sent, and no answer came: it may have been done, which only the daemon's state says.
    NoAnswer,
    /// Anything else, said in the daemon's words.
    Other,
}

impl StimRefusal {
    /// The refusal `e` carries, of a call that was sent.
    pub fn of(e: &ac2_client::ClientError) -> Self {
        match e {
            ac2_client::ClientError::Daemon(e) => match e.detail {
                Some(ErrorDetail::NotArmed) => Self::NotArmed,
                Some(ErrorDetail::StaleMeas { .. }) => Self::MeasChanged,
                Some(ErrorDetail::OutputOwned { output, owner }) => {
                    Self::OutputOwned { output, owner }
                }
                _ => Self::Other,
            },
            // Never sent.
            ac2_client::ClientError::Encode(_)
            | ac2_client::ClientError::TooLarge { .. }
            | ac2_client::ClientError::Invalid(_) => Self::Other,
            _ => Self::NoAnswer,
        }
    }
}

/// The stimulus call a [`StimEvent::Failed`] answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StimCall {
    /// The lease taken and the generator armed.
    Arm,
    /// A change of the armed or playing settings.
    Set,
    /// The generator's own fire.
    Fire,
    Stop,
    /// The sweep measurement's settings stored before its run: refused, no run is sent.
    MeasUpdate,
    SweepRun,
    DynamicsRun,
    LevelStepsRun,
}
