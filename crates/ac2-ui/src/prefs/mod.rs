//! UI preferences kept between runs (`ui.toml` in the ac2 config directory): the stimulus
//! outputs last used on each output device (decision K4), the stimulus bar's level and
//! signal per rig, what a new measurement starts from (`[stimulus_defaults."<rig id>"]`,
//! `[default_outputs]`, `[default_inputs]`), the settings each kind of measurement was last made with per rig
//! (`[[dialogs."<rig id>"]]`), the stream dialog's choices
//! per device — which inputs and outputs were in the stream, their roles and the mic
//! names — the Leq view's layout, whether the panes show their key hints, how long the SPL
//! meter's number holds a reading, the theme, the record toggle's time limit, the layout
//! and window as last left: the pane tree, the
//! focused pane, maximised or full screen, what each pane shows (its kind, measurement,
//! modes and how much of its plot: grid, labels, cursor, its own level axis range: a fit
//! made for one show is a fair start for the next, and where its plates were dropped and
//! their text size), the window's size and position, the impulse-response views' dB axes,
//! whether the transfer pane's legend is hidden, and the session files
//! this app opened or exported (the Sessions dialog's recents).
//!
//! ```toml
//! key_hints = false
//! spl_hold_ms = 250
//! theme = "light"
//! record_limit_min = 90
//! record_max_bytes = 2000000000
//! electrical_uncertainty_db = 0.5
//!
//! [simulation]
//! rays = 50000
//! map_band_hz = 1000.0
//!
//! [stimulus_outputs]
//! "000000000000fa4e/hw:UMC1820" = [1, 2]
//!
//! [default_outputs]
//! "000000000000fa4e/hw:UMC1820" = [1]
//!
//! [default_inputs]
//! "000000000000fa4e/hw:UMC1820" = [2, 3]
//!
//! [sessions."000000000000fa4e/coreaudio/hw:UMC1820"]
//! inputs = [1, 2, 3]
//! outputs = 2
//! reference = 1
//! mics = [2, 3]
//! stimulus = [1]
//! mic_names = { 2 = "M30 FOH", 3 = "ECM8000" }
//!
//! [layout]
//! focus = 2
//! maximized = true
//! fullscreen = true
//! compared = ["Main R"]
//!
//! [layout.tree]
//! split = "row"
//! ratio = 0.5
//! a = { pane = 1 }
//! b = { pane = 2 }
//!
//! [[layout.panes]]
//! id = 1
//! kind = "transfer"
//! measurement = "Main L"
//!
//! [layout.panes.levels]
//! transfer = [-24.0, 12.0]
//!
//! [layout.panes.plates.readout]
//! at = [0.0, 1.0]
//! scale = 2.0
//!
//! [[layout.panes]]
//! id = 2
//! kind = "spl"
//! measurement = "FOH SPL"
//! spl_view = "meter_leq"
//! chrome = "no_grid"
//!
//! [window]
//! width = 1600
//! height = 900
//! x = 80
//! y = 40
//!
//! [[recent_sessions]]
//! path = "/run/media/foh/STICK/friday.ac2session"
//! opened_at = 1789500000000000000
//! ```
//!
//! Channels are one-based in the file, as everywhere the operator reads or types them.
//! Measurements are remembered by name: ids do not outlive the daemon's state. The file is
//! UI state, not configuration: one that cannot be read is reported once and replaced by
//! the next save, and a write is atomic (`ac2_paths::write_private_atomic`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ac2_proto::units::RigId;

use ac2_proto::model::layout::{LayoutLevels, LevelRange};
use ac2_scene::axis::Range;
use ac2_scene::plate::{PlateKind, PlatePlace, Plates};
use ac2_scene::view::{IrMode, PlotChrome, SpectrumMode, SplMode, SweepMode, level};
use serde::{Deserialize, Serialize};

use crate::state::{Axis, PaneId, PaneKind, PaneModes, PaneNode, TransferView};

mod dialog_file;
mod file;
mod layout;
mod rig_file;
mod roles_file;
mod sim_file;
mod stim_file;
mod view_name;
pub use dialog_file::{Devices, LastUsed, Remembered};
pub use stim_file::StimPrefs;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod view_tests;

/// An input's remembered kind: `InputKind` without the mic's name and curve (the name is in
/// [`DeviceRoles::mic_names`], the curve is the daemon's).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KindPref {
    Mic,
    Line,
    Digital,
}

impl KindPref {
    /// The kind of a declared input.
    pub fn of(kind: &ac2_proto::model::InputKind) -> Self {
        use ac2_proto::model::InputKind as K;
        match kind {
            K::Mic { .. } => Self::Mic,
            K::Line => Self::Line,
            K::Digital => Self::Digital,
        }
    }
}

/// The stream dialog's choices for one device (zero-based channels).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceRoles {
    /// Inputs in the stream.
    pub inputs: Vec<u16>,
    /// Output channels of the stream (a count: outputs `0 .. outputs`).
    pub outputs: u16,
    /// Spare inputs the stream opens (JACK); listed in `inputs` like any other.
    pub spare_inputs: u16,
    /// The loopback return.
    pub reference: Option<u16>,
    /// Measurement mics.
    pub mics: Vec<u16>,
    /// Stimulus outputs.
    pub stimulus: Vec<u16>,
    /// Mic name per input.
    pub mic_names: BTreeMap<u16, String>,
    /// The kind declared per input. An input absent here is a mic when it is in `mics`
    /// (a file from before kinds names its mics there), else line.
    pub kinds: BTreeMap<u16, KindPref>,
    /// Left/right pairs among the inputs.
    pub pairs: Vec<ac2_proto::model::Pair>,
    /// The device the stream plays on when it is not the input device (its id); `None`:
    /// the input device's own outputs, or the system default where it has none.
    pub output_device: Option<String>,
}

impl DeviceRoles {
    /// The kind remembered for `channel`: declared, else a mic when listed among the mics
    /// (an unnamed mic keeps its SPL meters), else line.
    pub fn kind_of(&self, channel: u16) -> KindPref {
        self.kinds
            .get(&channel)
            .copied()
            .unwrap_or(if self.mics.contains(&channel) {
                KindPref::Mic
            } else {
                KindPref::Line
            })
    }
}

/// The layout as the operator left it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutPrefs {
    /// The pane tree and what each pane shows; `None`: none remembered, the app starts with
    /// one pane.
    pub panes: Option<PanesPrefs>,
    /// Only the focused pane (W).
    pub maximized: bool,
    /// The window fills the screen (F or F11; with `maximized`, the full-screen pane).
    pub fullscreen: bool,
    /// With `fullscreen`: the panes alone, no top bar or lists (F's second step).
    pub panes_only: bool,
}

/// The pane tree as left.
#[derive(Clone, Debug, PartialEq)]
pub struct PanesPrefs {
    pub root: PaneNode,
    pub focus: PaneId,
    /// One per leaf.
    pub views: Vec<PanePrefs>,
}

/// What one pane showed.
#[derive(Clone, Debug, PartialEq)]
pub struct PanePrefs {
    pub id: PaneId,
    pub kind: PaneKind,
    /// The measurement it showed, by name.
    pub measurement: Option<String>,
    /// What a graph pane drew behind its lead, nearest first.
    pub curves: Vec<CurvePrefs>,
    /// What a Programme pane metered.
    pub meters: Option<crate::state::Metered>,
    /// The rig the pane was pinned to, by id (its name for the operator while it is not
    /// connected); `None`: the pane follows the rig shown.
    pub rig: Option<(RigId, String)>,
    pub modes: PaneModes,
    /// The level axis ranges the operator set on it (one not set is framed when the pane
    /// first shows a curve).
    pub levels: LayoutLevels,
    /// Where its plates were dropped and their text size.
    pub plates: ac2_scene::plate::Plates,
}

/// An entry behind a graph pane's lead: what it names by its rig's id, with the name it had
/// (a measurement's, a trace's) to find it by when the rig numbers afresh; `rig`: another
/// rig's, by id and name, `None` the pane's own.
#[derive(Clone, Debug, PartialEq)]
pub struct CurvePrefs {
    pub what: ac2_proto::model::layout::EntryRef,
    pub name: Option<String>,
    pub rig: Option<(RigId, String)>,
}

/// The window's size and position, logical points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPrefs {
    pub width: u32,
    pub height: u32,
    /// Where its outer top-left was, when the system said (Wayland does not).
    pub pos: Option<(i32, i32)>,
}

impl WindowPrefs {
    /// Smallest window the app lays out.
    pub const MIN: (u32, u32) = (720, 480);
    /// Size of a window with nothing remembered.
    pub const DEFAULT: (u32, u32) = (1280, 800);

    /// Whether this is the smallest window: a window manager places a window there, the
    /// operator hardly ever does, so it is not a size to remember.
    pub fn is_min(&self) -> bool {
        (self.width, self.height) == Self::MIN
    }

    /// The window's size at start: the one remembered, unless none or the smallest.
    pub fn start_size(saved: Option<Self>) -> [f32; 2] {
        let (w, h) = saved
            .filter(|w| !w.is_min())
            .map_or(Self::DEFAULT, |w| (w.width, w.height));
        [w as f32, h as f32]
    }
}

/// Bounds of the SPL meter's display hold, ms.
pub const SPL_HOLD_MS: std::ops::RangeInclusive<u32> = 100..=10_000;

/// What the UI remembers for one rig's devices: the stream dialog reads it for the rig
/// it opened on.
#[derive(Clone, Copy, Debug)]
pub struct RigPrefs<'a> {
    pub prefs: &'a UiPrefs,
    pub rig: RigId,
}

impl RigPrefs<'_> {
    /// The outputs a new measurement plays on, chosen for `device`.
    pub fn default_outputs_for(&self, device: &str) -> Option<&[u16]> {
        self.prefs.default_outputs_for(self.rig, device)
    }

    /// The inputs a new measurement measures, marked for input `device`.
    pub fn default_inputs_for(&self, device: &str) -> Option<&[u16]> {
        self.prefs.default_inputs_for(self.rig, device)
    }

    /// The stream dialog choices remembered for `key` ([`UiPrefs::device_key`]).
    pub fn roles_for(&self, key: &str) -> Option<&DeviceRoles> {
        self.prefs.roles_for(self.rig, key)
    }
}

/// Where a remembered rig was reached: how the app reaches it again at its next start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RigAddr {
    /// This computer's `ac2d` for this user: reached on its default endpoints, started by
    /// the app when none serves (Settings › Connection).
    Local,
    /// A daemon at `host:port` over the network; `fingerprint` the server key this app
    /// pinned for it, so a reconnect at start never talks to another key. `mdns_host`: the
    /// host name of the rig's mDNS advert once one was seen for it (`pupu.local`); the rig
    /// is shown by it, `host` being an address the operator never typed when the rig was
    /// picked from the list.
    Network {
        host: String,
        port: u16,
        fingerprint: Option<String>,
        mdns_host: Option<String>,
    },
    /// A daemon at given endpoints (`--ctrl`/`--data`), unencrypted.
    Endpoints { ctrl: String, data: String },
}

impl RigAddr {
    /// Whether both reach the same daemon: one address is one daemon, whatever key was
    /// pinned for it.
    pub fn same_place(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local, Self::Local) => true,
            (
                Self::Network { host, port, .. },
                Self::Network {
                    host: h, port: p, ..
                },
            ) => host.eq_ignore_ascii_case(h) && port == p,
            (Self::Endpoints { ctrl, data }, Self::Endpoints { ctrl: c, data: d }) => {
                ctrl == c && data == d
            }
            _ => false,
        }
    }
}

/// A rig the app held when it last ran: connected again at start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RememberedRig {
    /// The daemon's id: a rig answering under another is another rig.
    pub id: RigId,
    /// Its name as it last said, for the drop-down until it answers.
    pub name: String,
    pub addr: RigAddr,
}

/// The unfolded parts of one rig's branch of the measurement list.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Unfolded {
    /// The rig's own heading.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rig: bool,
    /// Its Imported group.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    /// Its measurements, by name: a daemon restarted numbers them afresh.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub measurements: BTreeSet<String>,
}

/// What the UI remembers.
#[derive(Clone, Debug, PartialEq)]
pub struct UiPrefs {
    /// The rigs held when the app last ran, in the order they were added.
    pub rigs: Vec<RememberedRig>,
    /// What is unfolded of each rig's branch of the measurement list. Everything not in it
    /// is folded: only its heading is listed.
    pub unfolded: BTreeMap<RigId, Unfolded>,
    /// The sidebar's Inputs list is folded (it starts so): only its title line is listed.
    pub inputs_folded: bool,
    /// The rig's own (ad-hoc) generator's zero-based outputs per rig and output device id:
    /// two rigs both have a `jack:system`, wired to different speakers.
    pub outputs: BTreeMap<(RigId, String), Vec<u16>>,
    /// The rig's own generator's level and signal per rig.
    pub stimulus: BTreeMap<RigId, StimPrefs>,
    /// The outputs a new measurement plays on, keyed as `outputs`: the S marks of Settings ›
    /// Audio I/O.
    pub default_outputs: BTreeMap<(RigId, String), Vec<u16>>,
    /// The inputs a new measurement measures, ascending, per rig and input device id: the I
    /// marks of Settings › Audio I/O. A device with none has no entry.
    pub default_inputs: BTreeMap<(RigId, String), Vec<u16>>,
    /// The level and signal a new measurement starts from, per rig: set in Settings › Audio
    /// I/O alone.
    pub stimulus_defaults: BTreeMap<RigId, StimPrefs>,
    /// The settings each kind of measurement was last made with in its dialog, per rig; no
    /// level among them.
    pub dialogs: BTreeMap<RigId, LastUsed>,
    /// Stream dialog choices per rig and `backend/device id` ([`UiPrefs::device_key`]).
    pub sessions: BTreeMap<(RigId, String), DeviceRoles>,
    /// The focused pane's line of its most used keys (on until the operator turns it off).
    pub key_hints: bool,
    /// Warnings and Leq limit alarms pop up in the corner (on until the operator turns it
    /// off); off, they go only to the notification log.
    pub warning_toasts: bool,
    /// This app's stimulus stop, while it plays, stops the transfer measurements measuring
    /// against the stimulus loopback: their reference just went silent, and what they
    /// would average from then on is noise (on until the operator turns it off).
    pub stop_transfers_with_stimulus: bool,
    /// The transfer and sweep panes shade the ranges a curve's analysis does not resolve
    /// at its grid (on until the operator turns it off).
    pub resolution_marker: bool,
    /// The transfer pane shades an average's range across positions (on until the
    /// operator turns it off).
    pub range_band: bool,
    /// Simulation results drawn over measured panes: reflections on an IR, a coverage map
    /// under a walk's plan (on until the operator turns them off).
    pub sim_hints: bool,
    /// What shows through a plate the pointer is not on (see-through until the operator
    /// sets it solid).
    pub plate_background: ac2_scene::plate::PlateBackground,
    /// The Leq and band Leq bars glide to each new reading (on until the operator turns it
    /// off); off, they jump to it as received.
    pub bar_ease: bool,
    /// The SPL panes on screen draw their Leq columns on one scale, the union of each one's
    /// own, and same-unit spectrum panes whose level axis follows their content follow on
    /// one range (on until the operator turns it off); off, each pane keeps its own.
    pub shared_scale: bool,
    /// A spectrum pane's automatic level axis follows its content (on until the operator
    /// turns it off); off, it stays where it was framed.
    pub level_follow: bool,
    /// The live spectrum and RTA curves glide to each new frame (on until the operator
    /// turns it off); off, they jump to it as received.
    pub spec_ease: bool,
    /// A vertical drag over the 3D spectrograph tilts the other way: a drag down looks from
    /// higher, as if pulling the picture (on until the operator turns it off); off, a drag
    /// up looks from higher.
    pub invert_drag_3d: bool,
    /// How the 3D spectrograph is drawn on this machine: by the GPU (auto) or as set.
    pub quality_3d: ac2_scene::spectrograph_3d::Quality,
    /// The 3D spike count on this machine, against normal (both halves of a mirrored view
    /// alike).
    pub spike_count: ac2_scene::spectrograph_3d::SpikeCount,
    /// How far a peak or notch must stand out for the cursor to jump to it, dB
    /// (`ac2_scene::cursor_jump`).
    pub jump_prominence_db: f64,
    /// How long the SPL meter's number holds a reading; `None`: by its time weighting
    /// (`ac2_scene::spl::display_period_s`).
    pub spl_hold_ms: Option<u32>,
    /// The goniometer embers' cooling time constant, seconds
    /// (`ac2_scene::gonio::EMBER_DECAY_RANGE_S`).
    pub ember_decay_s: f32,
    /// The goniometer embers' glow, a gain on landing intensity
    /// (`ac2_scene::gonio::EMBER_GLOW_RANGE`).
    pub ember_glow: f32,
    /// The transfer panes' headroom advice: on or off and its thresholds.
    pub advice: ac2_scene::advice::AdviceSettings,
    /// The layout as last left.
    pub layout: LayoutPrefs,
    /// The window as last left (`None`: never saved).
    pub window: Option<WindowPrefs>,
    /// The theme last chosen (`None`: never chosen; `ac2-ui --theme` overrides it for a run).
    pub theme: Option<ac2_scene::theme::ThemeName>,
    /// How long the record toggle records before it stops by itself, minutes (`None`: an
    /// hour, [`crate::state::RECORD_MAX_S`]).
    pub record_limit_min: Option<u32>,
    /// The file size the record toggle stops at, bytes (`None`: no limit but the time).
    pub record_max_bytes: Option<u64>,
    /// The uncertainty stated with this app's electrical calibrations (`None`: the daemon's
    /// default, [`ac2_proto::cal::DEFAULT_ELECTRICAL_UNCERTAINTY`]).
    pub electrical_uncertainty: Option<ac2_proto::units::Db>,
    /// How the simulations started from this app run (Settings › Display).
    pub simulation: ac2_scene::sim_rows::SimSetup,
    /// Session files and folders on this machine the app opened or exported, most recent
    /// first, at most [`MAX_RECENT_SESSIONS`].
    pub recent_sessions: Vec<RecentSession>,
    /// Starting and stopping this computer's `ac2d` (Settings › Connection).
    pub daemon: DaemonPrefs,
    /// The file remembered a rig hosted inside the app, which the app no longer has: read,
    /// never written (the next save leaves it out).
    pub app_daemon_dropped: bool,
}

/// Whether the app starts this computer's `ac2d` and stops the one it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DaemonPrefs {
    /// Start `ac2d` when none is running (on until the operator turns it off: hosts that
    /// run it as a service).
    pub start_local: bool,
    /// Stop the `ac2d` this app started when the app quits (on until the operator turns it
    /// off). Read at each start of one; the AppImage forces it on
    /// ([`crate::spawn::stop_forced`]).
    pub stop_on_quit: bool,
}

impl Default for DaemonPrefs {
    fn default() -> Self {
        Self {
            start_local: true,
            stop_on_quit: true,
        }
    }
}

/// How many session files the recents keep.
pub const MAX_RECENT_SESSIONS: usize = 12;

/// A session file or folder on this machine the app opened or exported.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentSession {
    pub path: String,
    /// When (this machine's wall clock, ns).
    pub opened_at: u64,
}

impl UiPrefs {
    /// `path` used now: first in the recents, once.
    pub fn note_recent_session(&mut self, path: &str, at: ac2_proto::units::WallNs) {
        self.recent_sessions.retain(|r| r.path != path);
        self.recent_sessions.insert(
            0,
            RecentSession {
                path: path.to_owned(),
                opened_at: at.0,
            },
        );
        self.recent_sessions.truncate(MAX_RECENT_SESSIONS);
    }
}

/// Bounds of the record toggle's limit, minutes: a whole day of every input of a large
/// interface would fill a disk unattended.
pub const RECORD_LIMIT_MIN: std::ops::RangeInclusive<u32> = 1..=480;

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            rigs: Vec::new(),
            unfolded: BTreeMap::new(),
            inputs_folded: true,
            outputs: BTreeMap::new(),
            stimulus: BTreeMap::new(),
            default_outputs: BTreeMap::new(),
            default_inputs: BTreeMap::new(),
            stimulus_defaults: BTreeMap::new(),
            dialogs: BTreeMap::new(),
            sessions: BTreeMap::new(),
            key_hints: true,
            warning_toasts: true,
            stop_transfers_with_stimulus: true,
            resolution_marker: true,
            range_band: true,
            sim_hints: true,
            plate_background: ac2_scene::plate::PlateBackground::SeeThrough,
            quality_3d: ac2_scene::spectrograph_3d::Quality::Auto,
            spike_count: ac2_scene::spectrograph_3d::SpikeCount::Normal,
            invert_drag_3d: true,
            bar_ease: true,
            shared_scale: true,
            level_follow: true,
            spec_ease: true,
            jump_prominence_db: ac2_scene::cursor_jump::DEFAULT_PROMINENCE_DB,
            spl_hold_ms: None,
            ember_decay_s: ac2_scene::gonio::EMBER_DECAY_DEFAULT_S,
            ember_glow: ac2_scene::gonio::EMBER_GLOW_DEFAULT,
            advice: ac2_scene::advice::AdviceSettings::default(),
            layout: LayoutPrefs::default(),
            window: None,
            theme: None,
            record_limit_min: None,
            record_max_bytes: None,
            electrical_uncertainty: None,
            simulation: ac2_scene::sim_rows::SimSetup::default(),
            recent_sessions: Vec::new(),
            daemon: DaemonPrefs::default(),
            app_daemon_dropped: false,
        }
    }
}
