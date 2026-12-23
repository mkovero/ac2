//! Remote inputs on the control thread (`docs/design/remote-inputs.md`): the links to the
//! paired rigs (`rig.pair`, `rig.unpair`), the source side's filtered state (`source.state`) and tap, the
//! joined feed of a stream with remote inputs, and the `remote` entity they report into.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ac2_core::mic_curve::MicCurve;
use ac2_proto::event::Change;
use ac2_proto::model::{
    Anchor, BackendKind, CalStatus, CantTellReason, InputKind, MeasKind, NotLockedReason,
    PeerClock, PeerRelation, RemoteAudio, RemoteInput, RemoteInputStatus, RemoteLink, RemoteRig,
    RemoteState, RigPeer, SourceCurve, SourceInput, SourceState, SourceStream, StreamConfig,
    StreamIncarnation, TimeCorrection, input_words, remote_slot,
};
use ac2_proto::units::{RigId, Seconds, StreamEpoch, WallNs};
use ac2_proto::{ProtoError, ReplyBody};
use ac2_scene::remote_inputs::source_row;
use ac2_zmq::PublicKey;

use crate::calstore::{self, InputCal};
use crate::outbox::Outbox;
use crate::remote::follow::Followed;
use crate::remote::join::{JoinInput, JoinSetup, Joiner};
use crate::remote::link::{self, LinkFrame, LinkHandle};
use crate::remote::peer_clock::{Evidence, Feed, PeerClockWatch};
use crate::remote::peer_levels::PeerLevels;
use crate::remote::standing::{LocalClock, StandingReport};
use crate::remote::standing_verdict::StandingWatch;
use crate::remote::tap::SourceTap;
use crate::remote::track::ServoReport;
use crate::remote::{InputReport, RemoteMsg, RemoteRun, RigReport};
use crate::rig::RigSettings;
use crate::stream::Runtime;
use crate::util::{invalid, missing, refused, wall_ns};

/// Audio queued for other rigs while the I/O thread does not take it, s: well past the
/// longest link offset, so a hiccup loses nothing a rig could still use, and no more, since
/// anything older reaches the other rig late.
const TAP_QUEUE_S: f64 = 4.0 * crate::remote::MAX_LINK_OFFSET_S;

use super::Control;

/// Frames a link may hold for the fan-out: a second of 64-frame blocks of one channel; past
/// that the fan-out is behind and the audio shows late there.
const LINK_QUEUE: usize = 1024;
/// The most rigs paired with one rig.
const MAX_PEERS: usize = 16;
/// The most rigs' adverts kept.
const MAX_ADVERTS: usize = 64;

/// The joined feed's last report.
pub(super) struct Joined {
    pub(super) epoch: StreamEpoch,
    pub(super) inputs: Vec<InputReport>,
    rigs: Vec<RigReport>,
    link_offset: Seconds,
}

/// What the control thread keeps for remote inputs.
pub(super) struct RemoteCtl {
    links: BTreeMap<RigId, LinkHandle>,
    /// Each link's last report: state, bytes per second, window.
    pub(super) link_state: BTreeMap<RigId, (RemoteLink, f64, u32)>,
    pub(super) sources: BTreeMap<RigId, Box<SourceState>>,
    pub(super) joined: Option<Joined>,
    pub(super) watches: BTreeMap<RigId, PeerClockWatch>,
    /// The running transfer functions between this rig and one remote rig.
    pub(super) cross: BTreeMap<ac2_proto::units::MeasId, super::cross_rig::CrossTf>,
    /// The links feeding the open stream.
    fed: BTreeSet<RigId>,
    /// The last mDNS advert seen per server key: a rig may announce its new address before
    /// its link here notices the old one is gone, or before it is paired.
    adverts: BTreeMap<String, ac2_discovery::Rig>,
    /// Per paired rig, the addresses adverts moved it to since its link was last up.
    followed: BTreeMap<RigId, Followed>,
    system_synced: Arc<AtomicBool>,
    pub(super) started: Instant,
    /// This rig's own timing, written by the fan-out, read by every link.
    pub(super) local_clock: Arc<LocalClock>,
    /// Each link's newest levels frame, written by the links, read by the stream meters.
    pub(super) peer_levels: Arc<PeerLevels>,
    /// Each link's last standing-feed report.
    pub(super) standing: BTreeMap<RigId, StandingReport>,
    /// The clocks between this rig and each paired rig from the standing feed.
    pub(super) standing_watches: BTreeMap<RigId, StandingWatch>,
    /// The standing relation as last shown, for its time of change.
    pub(super) standing_shown: BTreeMap<RigId, PeerClock>,
    /// Each standing relation's minutes over the running hour, for the log.
    pub(super) standing_hours: BTreeMap<RigId, super::standing::HourRow>,
    /// The resampling kernel the joiners share, built at the first one: the fan-out thread
    /// only ever drops a clone of it.
    kernel: Option<Arc<ac2_resampler::Kernel>>,
    /// Per remote rig, the joiner's stream `FanoutMsg::Track` was sent for; cleared with
    /// the joiner, which counts streams from 0.
    pub(super) track_sent: BTreeMap<RigId, u32>,
    /// Per engaged rig whose cross-rig transfer functions stopped, the stop's cutoff as
    /// frozen: one `JobCmd::Clocks` per distinct cutoff, not one a tick.
    pub(super) unvouched_frozen: BTreeMap<RigId, super::cross_rig::FrozenReach>,
}

impl RemoteCtl {
    /// The joiner's reports are gone with it, and what was decided from them.
    fn forget_joined(&mut self) {
        self.joined = None;
        self.track_sent.clear();
        self.unvouched_frozen.clear();
    }

    /// The clock servo of remote `rig` in the joined feed of stream `epoch`.
    pub(super) fn servo_of(&self, rig: RigId, epoch: Option<StreamEpoch>) -> Option<&ServoReport> {
        let j = self.joined.as_ref().filter(|j| Some(j.epoch) == epoch)?;
        j.rigs
            .iter()
            .find(|r| r.rig == rig)?
            .tracking
            .servo
            .as_ref()
    }

    pub(super) fn new() -> Self {
        Self {
            links: BTreeMap::new(),
            link_state: BTreeMap::new(),
            sources: BTreeMap::new(),
            joined: None,
            watches: BTreeMap::new(),
            cross: BTreeMap::new(),
            fed: BTreeSet::new(),
            adverts: BTreeMap::new(),
            followed: BTreeMap::new(),
            system_synced: Arc::new(AtomicBool::new(false)),
            started: Instant::now(),
            local_clock: Arc::new(LocalClock::default()),
            peer_levels: Arc::new(PeerLevels::default()),
            standing: BTreeMap::new(),
            standing_watches: BTreeMap::new(),
            standing_shown: BTreeMap::new(),
            standing_hours: BTreeMap::new(),
            kernel: None,
            track_sent: BTreeMap::new(),
            unvouched_frozen: BTreeMap::new(),
        }
    }
}

/// Whether a link to `a` serves `b`: the stated shared clock is this rig's judgement of the
/// pair, nothing the link carries.
fn same_link(a: &RigPeer, b: &RigPeer) -> bool {
    a.rig == b.rig && a.name == b.name && a.ctrl == b.ctrl && a.key == b.key
}

/// Checks a list of paired rigs: each rig once, with a name, endpoints and a server key.
pub(crate) fn check_peers(peers: &[RigPeer]) -> Result<(), String> {
    if peers.len() > MAX_PEERS {
        return Err(format!("{} paired rigs; at most {MAX_PEERS}", peers.len()));
    }
    for (i, p) in peers.iter().enumerate() {
        if p.name.trim().is_empty() || p.name.chars().count() > 64 {
            return Err("a paired rig's name is 1 … 64 characters".into());
        }
        if peers[..i].iter().any(|o| o.rig == p.rig) {
            return Err(format!("{} listed twice", p.name));
        }
        if p.data_endpoint().is_none() {
            return Err(format!(
                "{}: {} is not a tcp://host:port endpoint with a port from 1 to 65534",
                p.name, p.ctrl
            ));
        }
        if PublicKey::from_z85(&p.key).is_err() {
            return Err(format!(
                "{}: not a server key (40 Z85 characters expected)",
                p.name
            ));
        }
    }
    Ok(())
}

/// The stream channels a job of `kind` reads.
pub(super) fn kind_inputs(kind: &MeasKind) -> Vec<u16> {
    match kind {
        MeasKind::Spectrum { config } => vec![config.input],
        MeasKind::Rta { config } => vec![config.input],
        MeasKind::Spl { config } => vec![config.input],
        MeasKind::Transfer { config } => vec![config.reference_input, config.measurement_input],
        MeasKind::Math { .. }
        | MeasKind::Sweep { .. }
        | MeasKind::Dynamics { .. }
        | MeasKind::LevelSteps { .. } => Vec::new(),
    }
}

/// Whether blocks of `backend` carry the time their samples were captured.
pub(super) fn capture_stamps(backend: BackendKind) -> bool {
    match backend {
        BackendKind::Jack | BackendKind::CoreAudio | BackendKind::Fake | BackendKind::Replay => {
            true
        }
        BackendKind::Asio => false,
    }
}

/// Why `src` cannot give `channel` to a stream at `rate` Hz, as refused at open; `None`
/// when it can, or while its state is not known.
fn source_refusal(src: &SourceState, channel: u16, rate: Option<u32>) -> Option<String> {
    let s = src.stream.as_ref()?;
    if s.replaying {
        return Some(format!("{} is replaying a recording", src.name));
    }
    if let Some(ours) = rate
        && ours != s.sample_rate_hz
    {
        return Some(format!(
            "{} runs {} kHz, this rig {} kHz",
            src.name,
            khz(s.sample_rate_hz),
            khz(ours)
        ));
    }
    if !s.inputs.iter().any(|i| i.channel == channel) {
        return Some(format!(
            "{} does not capture {} (open it there)",
            src.name,
            source_row(channel, None, None)
        ));
    }
    None
}

fn khz(hz: u32) -> String {
    let k = f64::from(hz) / 1000.0;
    if k.fract() == 0.0 {
        format!("{k:.0}")
    } else {
        format!("{k:.1}")
    }
}

impl Control {
    /// Starts the links to the paired rigs: at start (the state has held them since it was
    /// made from the rig settings), and when the server key was just created.
    pub(super) fn start_links(&mut self) {
        let peers = self.store.state().remote.peers.clone();
        self.respawn_links(&peers);
        self.remote_publish();
    }

    /// Starts a link to every peer of `peers` that has none or whose pairing changed, and
    /// ends the others.
    fn respawn_links(&mut self, peers: &[RigPeer]) {
        // Links authenticate with the server key whether or not this rig listens itself.
        let keys = self.s.server.network.keys.clone();
        self.s.server.network.sync_browse(!peers.is_empty());
        self.remote
            .links
            .retain(|rig, l| peers.iter().any(|p| p.rig == *rig && same_link(p, &l.peer)));
        self.remote
            .link_state
            .retain(|rig, _| peers.iter().any(|p| p.rig == *rig));
        self.remote
            .sources
            .retain(|rig, _| peers.iter().any(|p| p.rig == *rig));
        self.remote
            .standing
            .retain(|rig, _| peers.iter().any(|p| p.rig == *rig));
        self.remote
            .followed
            .retain(|rig, _| peers.iter().any(|p| p.rig == *rig));
        self.remote
            .fed
            .retain(|rig| self.remote.links.contains_key(rig));
        let Some(keys) = keys else {
            return;
        };
        for p in peers {
            if self.remote.links.contains_key(&p.rig) {
                continue;
            }
            match link::spawn(
                p.clone(),
                keys.clone(),
                self.s.ctx.clone(),
                self.s.to_self.clone(),
                Arc::clone(&self.remote.local_clock),
                Arc::clone(&self.remote.peer_levels),
            ) {
                Ok(h) => {
                    // A new link's feed counts its minutes from scratch; the hold over the
                    // old one's must not carry over.
                    self.remote.standing_watches.remove(&p.rig);
                    self.remote
                        .link_state
                        .insert(p.rig, (RemoteLink::Connecting, 0.0, 0));
                    self.remote.links.insert(p.rig, h);
                }
                Err(e) => tracing::error!("link to {}: {e}", p.name),
            }
        }
    }

    /// `rig.pair`: `peer` in place of an entry for the same rig; refused under a name another
    /// paired rig holds.
    pub(super) fn rig_pair(&mut self, peer: RigPeer) -> Result<ReplyBody, ProtoError> {
        if peer.rig == self.s.rig_id {
            return Err(invalid("a rig is not paired with itself"));
        }
        let mut peers = self.store.state().remote.peers.clone();
        // A paired rig is named by the operator's tools and found by that name: another rig
        // under it would take that rig's place, and its running feed with it.
        if let Some(holder) = peers
            .iter()
            .find(|p| p.name == peer.name && p.rig != peer.rig)
        {
            return Err(invalid(format!(
                "name {} is rig {}'s: unpair it first",
                peer.name, holder.rig
            )));
        }
        peers.retain(|p| p.rig != peer.rig);
        // An address the operator pairs at is theirs to keep, whatever adverts said before.
        self.remote.followed.remove(&peer.rig);
        peers.push(peer);
        self.set_rig_peers(peers)
    }

    /// `rig.unpair`.
    pub(super) fn rig_unpair(&mut self, rig: RigId) -> Result<ReplyBody, ProtoError> {
        let mut peers = self.store.state().remote.peers.clone();
        let before = peers.len();
        peers.retain(|p| p.rig != rig);
        if peers.len() == before {
            return Err(missing(format!("not paired with rig {rig}")));
        }
        self.set_rig_peers(peers)
    }

    /// `rig.shared_clock`: whether the operator states that paired `rig`'s interface runs on
    /// this rig's sample clock. A change starts the joined feed over, so a clock servo that
    /// engaged on the measured relation leaves with it and the inputs are placed by count.
    pub(super) fn rig_shared_clock(
        &mut self,
        rig: RigId,
        shared: bool,
    ) -> Result<ReplyBody, ProtoError> {
        let mut peers = self.store.state().remote.peers.clone();
        let Some(p) = peers.iter_mut().find(|p| p.rig == rig) else {
            return Err(missing(format!("not paired with rig {rig}")));
        };
        p.shared_clock = shared;
        self.set_rig_peers(peers)
    }

    /// The paired rigs become `peers`: kept, linked, published. A running stream's joined
    /// feed starts over only when an entry it takes inputs from changed or went: a link
    /// started again feeds nothing until attached anew, while the links to the other rigs
    /// never fed it.
    pub(super) fn set_rig_peers(&mut self, peers: Vec<RigPeer>) -> Result<ReplyBody, ProtoError> {
        check_peers(&peers).map_err(invalid)?;
        let before = self.store.state().remote.peers.clone();
        if peers != before {
            self.persist_rig(&RigSettings {
                peers: peers.clone(),
                ..self.rig_settings_now()
            })?;
            self.respawn_links(&peers);
            let mut r = self.store.state().remote.clone();
            r.peers = peers.clone();
            self.commit(Change::Remote(r));
            if let Some(rt) = &mut self.stream {
                let fed_changed = rt.open.config.remote_inputs.iter().any(|i| {
                    before.iter().find(|p| p.rig == i.rig) != peers.iter().find(|p| p.rig == i.rig)
                });
                if fed_changed {
                    rt.remote = None;
                }
            }
            self.remote_attach();
            self.remote_publish();
        }
        Ok(ReplyBody::Ack {
            rev: self.store.rev(),
        })
    }

    /// `source.state`: what a rig taking this rig's inputs may know.
    pub(super) fn source_state(&self) -> SourceState {
        let st = self.store.state();
        let stream = self.stream.as_ref().map(|rt| SourceStream {
            incarnation: StreamIncarnation {
                daemon: self.s.incarnation,
                epoch: rt.epoch,
            },
            sample_rate_hz: rt.sample_rate,
            buffer_frames: rt.open.buffer_frames,
            replaying: rt.open.replay.is_some(),
            capture_stamps: capture_stamps(rt.open.backend),
            inputs: rt
                .input_map
                .iter()
                .map(|&channel| {
                    let cal = self.input_cal(rt, channel);
                    let setup = st.inputs.iter().find(|i| i.channel == channel).cloned();
                    let curve = cal.curve.as_ref().and_then(|r| {
                        let mic = setup.as_ref()?.mic()?;
                        let c = self.cal.curve(mic, &r.label)?;
                        Some(SourceCurve {
                            reference: r.clone(),
                            freq: c.freqs().to_vec(),
                            gain_db: c.gains().to_vec(),
                        })
                    });
                    SourceInput {
                        channel,
                        setup,
                        cal_status: cal.status,
                        calibration: cal.spl_entry,
                        curve,
                    }
                })
                .collect(),
        });
        SourceState {
            rig: self.s.rig_id,
            name: self.s.name.clone(),
            clocks: st.clocks.clone(),
            stream,
        }
    }

    /// Refuses a stream the operator opens whose remote inputs cannot be: an input of this
    /// rig, or one its rig is known not to give.
    pub(super) fn check_remote_inputs(&self, cfg: &StreamConfig) -> Result<(), ProtoError> {
        for r in &cfg.remote_inputs {
            if r.rig == self.s.rig_id {
                return Err(invalid("that input is on this rig"));
            }
            if let Some(src) = self.remote.sources.get(&r.rig)
                && let Some(why) = source_refusal(src, r.channel, cfg.sample_rate_hz)
            {
                return Err(refused(why));
            }
        }
        Ok(())
    }

    /// Sets the source tap and the joined feed up on the open stream, once per stream.
    pub(super) fn remote_attach(&mut self) {
        let Some(rt) = self.stream.as_ref() else {
            return;
        };
        if rt.remote.is_some() {
            return;
        }
        // The tap, at every stream start: whether another rig can take these inputs depends
        // on the network pair, which comes and goes during the stream.
        {
            // A message per channel per device period; past this much audio queued the I/O
            // thread has stalled, and the newest frames are dropped rather than memory
            // spent on audio the other rig would take as late anyway.
            let periods = (TAP_QUEUE_S * f64::from(rt.sample_rate)
                / f64::from(rt.open.buffer_frames.max(1)))
            .ceil() as u32;
            let hwm = periods
                .saturating_mul(u32::try_from(rt.input_map.len()).unwrap_or(u32::MAX))
                .max(1);
            match Outbox::connect(&self.s.ctx, &self.s.endpoint, hwm) {
                Ok(o) => rt.fanout.tap(Some(SourceTap::new(
                    o,
                    Arc::clone(&self.s.interest),
                    &rt.input_map,
                    StreamIncarnation {
                        daemon: self.s.incarnation,
                        epoch: rt.epoch,
                    },
                    rt.sample_rate,
                    capture_stamps(rt.open.backend),
                ))),
                Err(e) => tracing::error!("audio for other rigs: no pipe: {e}"),
            }
        }
        let cfg = &rt.open.config;
        let inputs: Vec<RemoteInput> = cfg.remote_inputs.clone();
        let mut joined_map = Vec::new();
        if !inputs.is_empty() {
            joined_map = rt.input_map.clone();
            joined_map.extend(inputs.iter().map(RemoteInput::stream_channel));
            let mut rigs = Vec::new();
            let mut feeds = Vec::new();
            for r in &inputs {
                if rigs.iter().any(|(rig, _, _)| *rig == r.rig) {
                    continue;
                }
                let (tx, rx) = std::sync::mpsc::sync_channel(LINK_QUEUE);
                if let Some(src) = self.remote.sources.get(&r.rig) {
                    let _ = tx.try_send(LinkFrame::Source(src.clone()));
                }
                let name = self
                    .remote
                    .sources
                    .get(&r.rig)
                    .map_or_else(|| r.rig_name.clone(), |s| s.name.clone());
                rigs.push((r.rig, name, rx));
                let channels: Vec<u16> = inputs
                    .iter()
                    .filter(|o| o.rig == r.rig)
                    .map(|o| o.channel)
                    .collect();
                feeds.push((r.rig, channels, tx));
            }
            let joiner = Joiner::new(JoinSetup {
                inputs: inputs
                    .iter()
                    .map(|r| JoinInput {
                        slot: r.slot,
                        rig: r.rig,
                        channel: r.channel,
                    })
                    .collect(),
                rigs,
                local_columns: rt.input_map.len(),
                rate: rt.sample_rate,
                period: rt.open.buffer_frames.max(1),
                link_offset: cfg.link_offset.map(|s| s.0),
                system_synced: Arc::clone(&self.remote.system_synced),
                to_control: self.s.to_self.clone(),
                epoch: rt.epoch,
                own: self.s.rig_id,
                kernel: Arc::clone(
                    self.remote
                        .kernel
                        .get_or_insert_with(|| Arc::new(ac2_resampler::Kernel::measurement())),
                ),
            });
            rt.fanout.join(Some(joiner));
            for (rig, channels, tx) in feeds {
                if let Some(l) = self.remote.links.get(&rig) {
                    l.feed(channels, Some(tx));
                    self.remote.fed.insert(rig);
                }
            }
        }
        self.remote.forget_joined();
        if let Some(rt) = &mut self.stream {
            rt.remote = Some(RemoteRun { joined_map });
        }
        self.remote_publish();
    }

    /// Stops the links feeding a stream that is gone or has no remote inputs from them.
    pub(super) fn remote_sync(&mut self) {
        if self.remote.fed.is_empty() {
            return;
        }
        let wanted: BTreeSet<RigId> = self
            .stream
            .as_ref()
            .filter(|rt| rt.remote.is_some())
            .map(|rt| rt.open.config.remote_inputs.iter().map(|r| r.rig).collect())
            .unwrap_or_default();
        let stale: Vec<RigId> = self.remote.fed.difference(&wanted).copied().collect();
        for rig in stale {
            if let Some(l) = self.remote.links.get(&rig) {
                l.feed(Vec::new(), None);
            }
            self.remote.fed.remove(&rig);
        }
        if wanted.is_empty() && self.remote.joined.is_some() {
            self.remote.forget_joined();
            self.remote_publish();
        }
    }

    /// A rig's advert, kept by its key; the paired rig with that key follows it.
    fn peer_advert(&mut self, advert: ac2_discovery::Rig) {
        let key = advert.advert.server_key.clone();
        // A network has a handful of rigs; a flood of adverts is not kept.
        if self.remote.adverts.len() >= MAX_ADVERTS && !self.remote.adverts.contains_key(&key) {
            return;
        }
        self.remote.adverts.insert(key.clone(), advert);
        if let Some(rig) = self
            .store
            .state()
            .remote
            .peers
            .iter()
            .find(|p| p.key == key)
            .map(|p| p.rig)
        {
            self.follow_peer(rig);
        }
    }

    /// Pairs `rig` at the address its last advert names, when its link is not up and the
    /// advert carries its pinned key but not a working address it is paired at (saved, its
    /// link started over).
    fn follow_peer(&mut self, rig: RigId) {
        let mut peers = self.store.state().remote.peers.clone();
        let Some(p) = peers.iter_mut().find(|p| p.rig == rig) else {
            return;
        };
        let Some(advert) = self.remote.adverts.get(&p.key) else {
            return;
        };
        let link = self.remote.link_state.get(&rig).map(|s| &s.0);
        let Some(ctrl) =
            self.remote
                .followed
                .entry(rig)
                .or_default()
                .follow(p, advert, link, WallNs(wall_ns()))
        else {
            return;
        };
        tracing::info!(
            "{} answers at {ctrl} now (its advert carries the paired key), was {}",
            p.name,
            p.ctrl
        );
        p.ctrl = ctrl;
        if let Err(e) = self.set_rig_peers(peers) {
            tracing::warn!("the new address of a paired rig is not saved: {}", e.msg);
        }
    }

    pub(super) fn remote_msg(&mut self, m: RemoteMsg) {
        match m {
            RemoteMsg::Advert(advert) => self.peer_advert(*advert),
            RemoteMsg::Link {
                rig,
                link,
                bytes_per_s,
                window,
            } => {
                if self.remote.links.contains_key(&rig) {
                    let up = link == RemoteLink::Up;
                    self.remote
                        .link_state
                        .insert(rig, (link, bytes_per_s, window));
                    if up {
                        self.remote.followed.remove(&rig);
                    } else {
                        self.follow_peer(rig);
                    }
                }
            }
            RemoteMsg::Source { rig, state } => {
                if !self.remote.links.contains_key(&rig) {
                    return;
                }
                let inputs_changed = self
                    .remote
                    .sources
                    .get(&rig)
                    .map(|s| s.stream.as_ref().map(|s| &s.inputs))
                    != Some(state.stream.as_ref().map(|s| &s.inputs));
                self.remote.sources.insert(rig, state);
                if inputs_changed {
                    // Jobs on its inputs apply its calibration and curve as it does.
                    self.refresh_cal();
                }
            }
            RemoteMsg::Standing { rig, report } => {
                if !self.remote.links.contains_key(&rig) {
                    return;
                }
                self.remote.standing.insert(rig, *report);
            }
            RemoteMsg::Joined {
                epoch,
                inputs,
                rigs,
                link_offset,
            } => {
                if self.stream.as_ref().is_some_and(|rt| rt.epoch == epoch) {
                    self.remote.joined = Some(Joined {
                        epoch,
                        inputs,
                        rigs,
                        link_offset,
                    });
                }
            }
        }
        self.remote_publish();
    }

    /// The `remote` entity from what the links and the joined feed reported; committed when
    /// it changed.
    pub(super) fn remote_publish(&mut self) {
        let st = self.store.state();
        let ours = st.clocks.clone();
        // This rig's half of the joiner's judgement of the system times: each change of it
        // resets the phase of every tracked relation and is a spell the standing judge
        // cannot tell from (the plain rule for a slow window after it).
        self.remote.system_synced.store(
            ours.system.correction() == TimeCorrection::Corrected,
            Ordering::Relaxed,
        );
        // Without a server key there is nothing to link with.
        let network = self.s.server.network.keys.is_some();
        let peers = st.remote.peers.clone();
        let stream_inputs: Vec<RemoteInput> = self
            .stream
            .as_ref()
            .map(|rt| rt.open.config.remote_inputs.clone())
            .unwrap_or_default();
        let epoch = self.stream.as_ref().map(|rt| rt.epoch);
        let joined = self
            .remote
            .joined
            .as_ref()
            .filter(|j| Some(j.epoch) == epoch);
        let now = self.remote.started.elapsed();
        let wall = WallNs(wall_ns());
        let mut rigs: Vec<RemoteRig> = Vec::new();
        for r in &stream_inputs {
            if rigs.iter().any(|x| x.rig == r.rig) {
                continue;
            }
            let paired = peers.iter().find(|p| p.rig == r.rig);
            let (link, bytes_per_s, window) = match (network, paired) {
                (false, _) => (RemoteLink::NoServerKey, 0.0, 0),
                (true, None) => (RemoteLink::NotPaired, 0.0, 0),
                (true, Some(_)) => self.remote.link_state.get(&r.rig).cloned().unwrap_or((
                    RemoteLink::Connecting,
                    0.0,
                    0,
                )),
            };
            let up = link == RemoteLink::Up;
            let src = self.remote.sources.get(&r.rig);
            let report = joined.and_then(|j| j.rigs.iter().find(|x| x.rig == r.rig));
            let mut evidence = Evidence {
                ours: (self.s.rig_id, &ours),
                theirs: (r.rig, src.map(|s| &s.clocks)),
                capture_stamps: src
                    .and_then(|s| s.stream.as_ref())
                    .is_some_and(|s| s.capture_stamps)
                    && self
                        .stream
                        .as_ref()
                        .is_some_and(|rt| capture_stamps(rt.open.backend)),
                long: report.filter(|_| up).and_then(|x| x.long),
                short: report.filter(|_| up).and_then(|x| x.short),
                // The joined feed's windows keep the rule unwidened: the tracked relation's
                // spread widens its servo's re-acquire bounds, not this judge's.
                feed: Feed::Joined,
                // With no link the windows and the other rig's clocks are from before it went.
                streaming_for: report.filter(|_| up).and_then(|x| x.streaming_for),
                disagree: report.and_then(|x| match x.disagree {
                    Some(crate::remote::Disagree::By(by)) => Some(by),
                    Some(crate::remote::Disagree::AgreeAgain) | None => None,
                }),
                agree_again: report
                    .is_some_and(|x| x.disagree == Some(crate::remote::Disagree::AgreeAgain)),
                late: None,
                absent: if up {
                    CantTellReason::NoAudio
                } else {
                    CantTellReason::LinkDown
                },
                stated: paired.is_some_and(|p| p.shared_clock),
                other_rate: None,
                track: None,
                sent: false,
            };
            let watch = self.remote.watches.entry(r.rig).or_default();
            let held = watch.hold(&evidence, now);
            let track = report.map(|x| &x.tracking);
            // Tracking starts where the clocks are not locked by rate (not by nominal rate,
            // which the resampler cannot cover) and every input of the rig the source
            // captures is placed by system time, so no Can't tell is ever tracked.
            let placed: Vec<_> = stream_inputs
                .iter()
                .filter(|x| x.rig == r.rig)
                .map(|x| joined.and_then(|j| j.inputs.iter().find(|i| i.slot == x.slot)))
                .filter(|i| i.is_none_or(|i| i.audio != RemoteAudio::NotCaptured))
                .collect();
            let on_system_time = !placed.is_empty()
                && placed
                    .iter()
                    .all(|i| i.is_some_and(|i| i.anchor == Some(Anchor::SystemTime)));
            if let (Some(t), Some(rt)) = (track, &self.stream)
                && matches!(
                    held,
                    PeerRelation::NotLocked {
                        reason: NotLockedReason::CrossRate { .. }
                            | NotLockedReason::OwnClock { .. }
                    }
                )
                && on_system_time
                && self.remote.track_sent.get(&r.rig) != Some(&t.stream)
            {
                tracing::info!(
                    "clocks of {} not locked: tracking its stream {}",
                    r.rig,
                    t.stream
                );
                rt.fanout.track(r.rig, t.stream);
                self.remote.track_sent.insert(r.rig, t.stream);
            }
            evidence.track = track;
            evidence.sent =
                track.is_some_and(|t| self.remote.track_sent.get(&r.rig) == Some(&t.stream));
            watch.publish(&evidence, wall);
            rigs.push(RemoteRig {
                rig: r.rig,
                name: src.map_or_else(|| r.rig_name.clone(), |s| s.name.clone()),
                link,
                clock: watch.clock.clone(),
                bytes_per_s,
                window,
            });
        }
        let in_stream: BTreeSet<RigId> = rigs.iter().map(|r| r.rig).collect();
        self.remote.watches.retain(|rig, _| in_stream.contains(rig));
        let inputs: Vec<RemoteInputStatus> = stream_inputs
            .iter()
            .map(|r| {
                let rep = joined.and_then(|j| j.inputs.iter().find(|i| i.slot == r.slot));
                let src_input = self
                    .remote
                    .sources
                    .get(&r.rig)
                    .and_then(|s| s.stream.as_ref())
                    .and_then(|s| s.inputs.iter().find(|i| i.channel == r.channel));
                let audio = if r.rig == self.s.rig_id {
                    RemoteAudio::OnThisRig
                } else {
                    rep.map_or(RemoteAudio::Waiting, |x| x.audio)
                };
                let anchor = rep.and_then(|x| x.anchor);
                let rel = self.remote.watches.get(&r.rig).map(|w| w.clock.relation);
                RemoteInputStatus {
                    slot: r.slot,
                    audio,
                    anchor,
                    averages: rel.is_some_and(|rel| super::cross_rig::runs(&rel, anchor)),
                    late_frames: rep.map_or(0, |x| x.late_frames),
                    late_frames_hour: rep.map_or(0, |x| x.late_frames_hour),
                    slips: rep.map_or(0, |x| x.slips),
                    last_slip: rep.and_then(|x| x.last_slip),
                    arrival_margin: rep.and_then(|x| x.arrival_margin),
                    setup: src_input.and_then(|i| i.setup.clone()),
                    cal_status: src_input.map_or(CalStatus::Uncalibrated, |i| i.cal_status),
                    calibration: src_input.and_then(|i| i.calibration.clone()),
                    curve: src_input.and_then(|i| i.curve.as_ref().map(|c| c.reference.clone())),
                }
            })
            .collect();
        let link_offset = joined.map(|j| j.link_offset);
        self.runs_sync(&inputs);
        self.cross_sync(&inputs, link_offset);
        let transfers = self.cross_entries();
        let standing = self.standing_entries(network);
        let next = RemoteState {
            peers,
            rigs,
            inputs,
            link_offset: if stream_inputs.is_empty() {
                None
            } else {
                link_offset
            },
            transfers,
            standing,
        };
        if next != self.store.state().remote {
            self.commit(Change::Remote(next));
        }
    }

    /// The remote input of stream channel `ch`, if it is one.
    pub(super) fn remote_input(&self, ch: u16) -> Option<&RemoteInput> {
        let slot = remote_slot(ch)?;
        self.stream
            .as_ref()?
            .open
            .config
            .remote_inputs
            .iter()
            .find(|r| r.slot == slot)
    }

    /// The calibration and curve a job on remote channel `ch` applies: its own rig's.
    pub(super) fn remote_input_cal(&self, ch: u16) -> InputCal {
        let Some(r) = self.remote_input(ch) else {
            return InputCal::unknown();
        };
        let Some(i) = self
            .remote
            .sources
            .get(&r.rig)
            .and_then(|s| s.stream.as_ref())
            .and_then(|s| s.inputs.iter().find(|i| i.channel == r.channel))
        else {
            return InputCal::unknown();
        };
        let correction = i.curve.as_ref().and_then(|c| {
            let points: Vec<(f64, f64)> = c
                .freq
                .iter()
                .copied()
                .zip(c.gain_db.iter().copied())
                .collect();
            let curve = MicCurve::from_points(&points).ok()?;
            Some(Arc::new(
                curve.normalised(calstore::f_norm(i.calibration.as_ref())),
            ))
        });
        InputCal {
            status: i.cal_status,
            sensitivity: i.calibration.as_ref().map(|e| e.spl.sensitivity.0),
            correction,
            spl_entry: i.calibration.clone(),
            curve: i.curve.as_ref().map(|c| c.reference.clone()),
            known: true,
        }
    }

    /// What is on remote channel `ch`, as its rig declares it.
    pub(super) fn remote_input_kind(&self, ch: u16) -> Option<InputKind> {
        let r = self.remote_input(ch)?;
        let setup = self
            .remote
            .sources
            .get(&r.rig)?
            .stream
            .as_ref()?
            .inputs
            .iter()
            .find(|i| i.channel == r.channel)?
            .setup
            .as_ref()?;
        Some(setup.kind.clone())
    }

    /// Refuses a change on remote channel `ch` that belongs to its own rig.
    pub(super) fn not_remote(&self, ch: u16) -> Result<(), ProtoError> {
        if remote_slot(ch).is_none() {
            return Ok(());
        }
        let name = self
            .remote_input(ch)
            .map_or_else(|| "its rig".to_owned(), |r| r.rig_name.clone());
        Err(refused(format!("set on {name}")))
    }

    /// The block map a job on `inputs` reads: this rig's own, or the joined feed's when any
    /// of them is remote. `Err` for a transfer function on two different remote rigs: its
    /// clocks would have to agree with each other through this rig's, not measured yet.
    pub(super) fn job_map(
        &self,
        rt: &Runtime,
        inputs: &[u16],
        transfer: bool,
    ) -> Result<Option<Vec<u16>>, ProtoError> {
        let mut remote: Vec<&RemoteInput> = Vec::new();
        for &c in inputs {
            if remote_slot(c).is_some() {
                remote.push(
                    self.remote_input(c).ok_or_else(|| {
                        invalid(format!("{} is not in the stream", input_words(c)))
                    })?,
                );
            }
        }
        if remote.is_empty() {
            return Ok(None);
        }
        if transfer
            && remote
                .iter()
                .map(|r| r.rig)
                .collect::<BTreeSet<RigId>>()
                .len()
                > 1
        {
            return Err(refused("both inputs remote on different rigs: not yet"));
        }
        Ok(Some(
            rt.remote
                .as_ref()
                .map(|r| r.joined_map.clone())
                .unwrap_or_default(),
        ))
    }
}

#[cfg(test)]
#[path = "remote_ctl_tests.rs"]
mod ctl_tests;
