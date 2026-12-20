//! `ac2 stream …`: open, close, replay and the input setup (kinds, mics, curves, pairs).

use std::str::FromStr;

use clap::{Args, Subcommand};

use super::BackendArg;
use ac2_proto::model::{InputKind, Pair};
use ac2_scene::unit_text::{
    Channel, Channels, Freq, SampleCount, Time, this_rig_input, this_rig_inputs,
};

/// `stream …`.
#[derive(Debug, Subcommand)]
pub enum StreamCmd {
    /// Open the audio I/O on one device of an explicitly named backend.
    Open(StreamOpen),
    /// Change any setting of the open stream that `stream open` sets, except the backend
    /// (another backend is another stream: `stream open`). Every change given in one reopen,
    /// the rest of the stream as it is, checked as `stream open` checks it; nothing reopens
    /// when the result is the open stream. A reopen stops every generator, so it is refused
    /// while one is armed or playing (`ac2 gen stop`).
    Edit(StreamEdit),
    /// Close the audio I/O.
    Close,
    /// The audio I/O: device, rate, channels, what a driver change did, and the recording.
    Status,
    /// How long audio that meets a remote input waits for it (`20ms`), or `default`: the
    /// least that works, two of the source's periods, one of this rig's and 2 ms. At most
    /// 500 ms. Reopens the audio I/O with it: the remote inputs anchor again and every
    /// average on them restarts.
    LinkOffset {
        /// A time, or `default`.
        offset: LinkOffsetArg,
    },
    /// Open a stream that plays a recording (`ac2 rec list`) instead of a device: the
    /// running measurements analyse it as they did the live inputs.
    Replay {
        /// Recording name (in the daemon's recording directory) or the path of its .wav or
        /// .ac2rec.json file.
        recording: String,
        /// As fast as the measurements take it, instead of in real time.
        #[arg(long)]
        fast: bool,
    },
    /// Input setup: what each input carries (mic, line or digital), the mic's name and
    /// active curve, and the stereo pairs (shown without options).
    Inputs(StreamInputs),
    /// Open the device's driver settings on the daemon's host: an ASIO driver's own control
    /// panel (rate, buffer size, clock source, routing), or Audio MIDI Setup for a Core
    /// Audio device (rate, format, clock source). A rate change there resets the driver:
    /// the open stream reopens at the new settings by itself (`stream status` says what
    /// changed).
    Panel {
        /// Backend (default: the open stream's).
        #[arg(long, value_enum)]
        backend: Option<BackendArg>,
        /// Device id or name (default: the open stream's device, else the backend's
        /// only or default device).
        #[arg(long)]
        device: Option<String>,
    },
}

/// `IN=NAME`: the mic on a 1-based input; `IN=` clears the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicAssign {
    /// Input.
    pub input: Channel,
    /// Mic name; `None` clears it.
    pub mic: Option<String>,
}

impl FromStr for MicAssign {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (ch, name) = s
            .split_once('=')
            .ok_or_else(|| format!("{s:?}: expected IN=NAME, e.g. 3=M30"))?;
        let input = this_rig_input(ch).map_err(|e| e.0)?;
        let name = name.trim();
        Ok(Self {
            input,
            mic: (!name.is_empty()).then(|| name.to_owned()),
        })
    }
}

/// A curve choice: a label of the mic's curves, or `off` / `none`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurveArg(pub ac2_proto::model::CurveChoice);

impl FromStr for CurveArg {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        use ac2_proto::model::CurveChoice;
        let v = s.trim();
        if v.is_empty() {
            return Err("expected a curve label (e.g. 90°) or off".into());
        }
        Ok(Self(
            if v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("none") {
                CurveChoice::Off
            } else {
                CurveChoice::Curve {
                    label: v.to_owned(),
                }
            },
        ))
    }
}

/// `IN=LABEL|off`: the active mic curve of a 1-based input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurveAssign {
    /// Input.
    pub input: Channel,
    /// The curve.
    pub curve: CurveArg,
}

impl FromStr for CurveAssign {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("{s:?}: expected IN=LABEL or IN=off, e.g. 3=90°");
        let (ch, v) = s.split_once('=').ok_or_else(bad)?;
        let input = this_rig_input(ch).map_err(|e| e.0)?;
        Ok(Self {
            input,
            curve: v.parse()?,
        })
    }
}

/// What an input carries, as the operator declares it: `mic`, `line` or `digital`. The
/// words are the ones the app's rows use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindArg {
    /// A measurement microphone (dB SPL through its calibration).
    Mic,
    /// Analogue line level (dBFS, dBu once line-calibrated).
    Line,
    /// A digital feed (dBFS, never calibrated).
    Digital,
}

impl KindArg {
    /// The protocol's kind: a mic starts unnamed with no curve chosen (the mic name and
    /// curve are set separately, and a line or digital input carries neither).
    pub fn to_kind(self) -> InputKind {
        match self {
            Self::Mic => InputKind::Mic {
                mic: None,
                curve: ac2_proto::model::CurveChoice::NotChosen,
            },
            Self::Line => InputKind::Line,
            Self::Digital => InputKind::Digital,
        }
    }
}

impl FromStr for KindArg {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mic" => Ok(Self::Mic),
            "line" => Ok(Self::Line),
            "digital" => Ok(Self::Digital),
            _ => Err(format!("{s:?}: expected mic, line or digital")),
        }
    }
}

/// `IN=mic|line|digital`: what a 1-based input carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindAssign {
    /// Input.
    pub input: Channel,
    /// Its kind.
    pub kind: KindArg,
}

impl FromStr for KindAssign {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (ch, k) = s
            .split_once('=')
            .ok_or_else(|| format!("{s:?}: expected IN=mic|line|digital, e.g. 3=line"))?;
        let input = this_rig_input(ch).map_err(|e| e.0)?;
        Ok(Self {
            input,
            kind: k.parse()?,
        })
    }
}

/// `L,R[=NAME]`: a stereo pair of two 1-based inputs, left first, optionally named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairArg {
    /// Left input.
    pub left: Channel,
    /// Right input.
    pub right: Channel,
    /// Operator's name; `None` = named by its inputs.
    pub name: Option<String>,
}

impl FromStr for PairArg {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("{s:?}: expected L,R or L,R=NAME, e.g. 3,4=Main");
        let (chs, name) = match s.split_once('=') {
            Some((c, n)) => (c, Some(n.trim())),
            None => (s, None),
        };
        let (l, r) = chs.split_once(',').ok_or_else(bad)?;
        let parse = |t: &str| this_rig_input(t).map_err(|e| e.0);
        Ok(Self {
            left: parse(l)?,
            right: parse(r)?,
            name: name.filter(|n| !n.is_empty()).map(str::to_owned),
        })
    }
}

impl PairArg {
    /// The protocol's pair.
    pub fn to_pair(&self) -> Pair {
        Pair {
            left: self.left.0,
            right: self.right.0,
            name: self.name.clone(),
        }
    }
}

/// `stream inputs`. Kinds apply before mic names and curves, so `--kind 3=mic --mic 3=M30`
/// is one command; the pair list given replaces the daemon's. Only this rig's inputs: another
/// rig's input is set up on that rig.
#[derive(Debug, Default, Args)]
pub struct StreamInputs {
    /// What an input carries, e.g. `3=line`, `1=mic`, `5=digital` (repeatable). A new
    /// mic is unnamed; a line or digital input drops its mic name and curve.
    #[arg(long = "kind", value_name = "IN=mic|line|digital")]
    pub kinds: Vec<KindAssign>,
    /// Mic on an input, e.g. `3=M30` (repeatable; `3=` clears the name). Mic inputs only.
    #[arg(long = "mic", value_name = "IN=NAME")]
    pub mics: Vec<MicAssign>,
    /// Active mic curve of an input, e.g. `3=90°` or `3=off` (repeatable). Mic inputs only.
    #[arg(long = "curve", value_name = "IN=LABEL|off")]
    pub curves: Vec<CurveAssign>,
    /// A stereo pair, left input first, e.g. `3,4` or `3,4=Main` (repeatable): the pairs
    /// given replace the current ones. Two inputs of one kind: mics, line or digital.
    #[arg(long = "pair", value_name = "L,R[=NAME]", conflicts_with = "no_pairs")]
    pub pairs: Vec<PairArg>,
    /// Remove every pair.
    #[arg(long)]
    pub no_pairs: bool,
}

impl StreamInputs {
    /// Nothing to change: the command only lists the setup.
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
            && self.mics.is_empty()
            && self.curves.is_empty()
            && self.pairs.is_empty()
            && !self.no_pairs
    }
}

/// `stream open`.
#[derive(Debug, Args)]
pub struct StreamOpen {
    /// Backend (no default: `fake` only when asked for).
    #[arg(long, value_enum)]
    pub backend: BackendArg,
    /// Capture device id or name (default: the backend's only device).
    #[arg(long)]
    pub device: Option<String>,
    /// Playback device id or name, when it is another device than the capture one (a USB
    /// mic, an output-only device). Default: the capture device when it has outputs,
    /// else the system's default output.
    #[arg(long, value_name = "ID|NAME")]
    pub out_device: Option<String>,
    /// Input channels to capture, e.g. `1-4`.
    #[arg(long = "in", value_name = "CHANNELS", value_parser = this_rig_inputs)]
    pub inputs: Channels,
    /// Spare inputs to open (JACK): ports tied to no physical input that you route into
    /// with your own JACK tools, numbered after the physical inputs and always captured.
    #[arg(long, value_name = "N", default_value_t = 0)]
    pub spare_inputs: u16,
    /// Output channels of the stream.
    #[arg(long = "outputs", value_name = "N", default_value_t = 2)]
    pub outputs: u16,
    /// Sample rate, e.g. `48khz` (default: the device's rate).
    #[arg(long)]
    pub rate: Option<Freq>,
    /// Buffer size, e.g. `256samples` (default: the JACK server's or ASIO driver's own;
    /// Core Audio 1024 frames at 48 kHz, about 21 ms, scaled with the rate).
    #[arg(long)]
    pub buffer: Option<SampleCount>,
    /// Loopback output channel carrying the reference copy.
    #[arg(long, requires = "loopback_in")]
    pub loopback_out: Option<Channel>,
    /// Input channel the loopback returns on.
    #[arg(long, requires = "loopback_out", value_parser = this_rig_input)]
    pub loopback_in: Option<Channel>,
    /// Output channels carrying the stimulus, e.g. `1,2`: on JACK these and the loopback
    /// output are connected to the physical playback ports when the stream opens, and at no
    /// other moment (default: none).
    #[arg(long = "stimulus", value_name = "CHANNELS")]
    pub stimulus: Option<Channels>,
    /// Outputs opened as sources, e.g. `5,6`: each is captured as an input carrying exactly
    /// the samples the stream writes to that output.
    #[arg(long = "out-source", value_name = "CHANNELS")]
    pub out_source: Option<Channels>,
    /// Mic on an input, e.g. `3=M30` (repeatable): the input setup calibrations match on.
    #[arg(long = "mic", value_name = "IN=NAME")]
    pub mics: Vec<MicAssign>,
    /// Another rig's input, e.g. `ketunkolo:2` (repeatable): a paired rig (`ac2 auth
    /// peer-add`) by name, and its 1-based input. Its stream channel stays the same
    /// whatever this rig's device has. Over an open stream an input keeps its place
    /// whatever the order given; across a close, inputs are matched by their order, so
    /// give them in the same order to keep what the measurements name.
    #[arg(long = "remote-in", value_name = "RIG:IN")]
    pub remote_in: Vec<RemoteIn>,
    /// How long audio that meets a remote input waits for it, e.g. `20ms` (default: the
    /// least that works, two of the source's periods, one of this rig's and 2 ms; at most
    /// 500 ms).
    #[arg(long, value_name = "TIME")]
    pub link_offset: Option<Time>,
}

/// `stream edit`: what changes on the open stream; an option not given keeps what the open
/// stream has. The backend is not among them: another backend is another stream.
#[derive(Debug, Default, Args)]
#[command(group = clap::ArgGroup::new("edit").required(true).multiple(true))]
pub struct StreamEdit {
    /// Capture device id or name.
    #[arg(long, group = "edit")]
    pub device: Option<String>,
    /// Playback device id or name, when it is another device than the capture one (a USB
    /// mic, an output-only device).
    #[arg(long, value_name = "ID|NAME", group = "edit")]
    pub out_device: Option<String>,
    /// Input channels to capture, e.g. `1-4`.
    #[arg(long = "in", value_name = "CHANNELS", value_parser = this_rig_inputs, group = "edit")]
    pub inputs: Option<Channels>,
    /// Spare inputs to open (JACK): ports tied to no physical input that you route into
    /// with your own JACK tools, numbered after the physical inputs and always captured.
    #[arg(
        long,
        value_name = "N",
        group = "edit",
        conflicts_with_all = ["add_spare", "remove_spare"]
    )]
    pub spare_inputs: Option<u16>,
    /// Open N more spare inputs (JACK), numbered after the ones open.
    #[arg(
        long,
        value_name = "N",
        group = "edit",
        conflicts_with = "remove_spare"
    )]
    pub add_spare: Option<u16>,
    /// Close the last N spare inputs. A measurement on one then reads as on any missing
    /// input.
    #[arg(long, value_name = "N", group = "edit")]
    pub remove_spare: Option<u16>,
    /// Output channels of the stream.
    #[arg(long = "outputs", value_name = "N", group = "edit")]
    pub outputs: Option<u16>,
    /// Sample rate, e.g. `48khz`.
    #[arg(long, group = "edit")]
    pub rate: Option<Freq>,
    /// Buffer size, e.g. `256samples`.
    #[arg(long, group = "edit")]
    pub buffer: Option<SampleCount>,
    /// Loopback output channel carrying the reference copy.
    #[arg(long, requires = "loopback_in", group = "edit")]
    pub loopback_out: Option<Channel>,
    /// Input channel the loopback returns on.
    #[arg(long, requires = "loopback_out", value_parser = this_rig_input, group = "edit")]
    pub loopback_in: Option<Channel>,
    /// No loopback.
    #[arg(long, group = "edit", conflicts_with_all = ["loopback_out", "loopback_in"])]
    pub no_loopback: bool,
    /// Output channels carrying the stimulus, e.g. `1,2`: on JACK these and the loopback
    /// output are connected to the physical playback ports when the stream opens, and at no
    /// other moment. Replaces the stimulus outputs.
    #[arg(
        long = "stimulus",
        value_name = "CHANNELS",
        group = "edit",
        conflicts_with_all = ["add_stimulus", "remove_stimulus"]
    )]
    pub stimulus: Option<Channels>,
    /// Outputs to carry the stimulus too, e.g. `5,6` (repeatable): on JACK connected to
    /// the physical playback ports by this reopen.
    #[arg(long, value_name = "CHANNELS", group = "edit")]
    pub add_stimulus: Vec<Channels>,
    /// Outputs to carry the stimulus no more, e.g. `6` (repeatable).
    #[arg(long, value_name = "CHANNELS", group = "edit")]
    pub remove_stimulus: Vec<Channels>,
    /// Outputs opened as sources, e.g. `5,6`: each is captured as an input carrying exactly
    /// the samples the stream writes to that output. Replaces the output sources.
    #[arg(
        long = "out-source",
        value_name = "CHANNELS",
        group = "edit",
        conflicts_with_all = ["add_out_source", "remove_out_source"]
    )]
    pub out_source: Option<Channels>,
    /// Outputs to open as sources too, e.g. `6` (repeatable).
    #[arg(long, value_name = "CHANNELS", group = "edit")]
    pub add_out_source: Vec<Channels>,
    /// Output sources to close, e.g. `6` (repeatable).
    #[arg(long, value_name = "CHANNELS", group = "edit")]
    pub remove_out_source: Vec<Channels>,
    /// Mic on an input, e.g. `3=M30` (repeatable): the input setup calibrations match on.
    /// The other inputs keep their mics.
    #[arg(long = "mic", value_name = "IN=NAME", group = "edit")]
    pub mics: Vec<MicAssign>,
    /// Another rig's input, e.g. `ketunkolo:2` (repeatable): a paired rig (`ac2 auth
    /// peer-add`) by name, and its 1-based input. Replaces the remote inputs; one kept
    /// keeps its place.
    #[arg(
        long = "remote-in",
        value_name = "RIG:IN",
        group = "edit",
        conflicts_with_all = ["add_remote_in", "remove_remote_in"]
    )]
    pub remote_in: Vec<RemoteIn>,
    /// Another rig's input to add, e.g. `pupu:5` (repeatable).
    #[arg(long, value_name = "RIG:IN", group = "edit")]
    pub add_remote_in: Vec<RemoteIn>,
    /// A remote input to remove, e.g. `pupu:1` (repeatable).
    #[arg(long, value_name = "RIG:IN", group = "edit")]
    pub remove_remote_in: Vec<RemoteIn>,
    /// How long audio that meets a remote input waits for it, e.g. `20ms` (at most
    /// 500 ms).
    #[arg(long, value_name = "TIME", group = "edit")]
    pub link_offset: Option<Time>,
}

/// `TIME` or `default`: a link offset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LinkOffsetArg {
    /// The least that works.
    Default,
    /// This long.
    Set(Time),
}

impl FromStr for LinkOffsetArg {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        if s.trim().eq_ignore_ascii_case("default") {
            return Ok(Self::Default);
        }
        s.parse::<Time>().map(Self::Set).map_err(|e| e.0)
    }
}

/// `RIG:IN`: a paired rig's input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteIn {
    /// The rig's name as paired.
    pub rig: String,
    /// Its input.
    pub input: Channel,
}

impl FromStr for RemoteIn {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (rig, ch) = s
            .rsplit_once(':')
            .ok_or_else(|| format!("{s:?}: expected RIG:IN, e.g. ketunkolo:2"))?;
        let input: Channel = ch
            .parse()
            .map_err(|e: ac2_scene::unit_text::UnitError| e.0)?;
        let rig = rig.trim();
        if rig.is_empty() {
            return Err(format!("{s:?}: name the rig, e.g. ketunkolo:2"));
        }
        Ok(Self {
            rig: rig.to_owned(),
            input,
        })
    }
}
