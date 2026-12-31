//! The reducer's value types: panes, smoothing, connection, stimulus, delay finder.

use super::*;

/// The panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PaneKind {
    /// Live transfer curves; one of its views (G) is the impulse response.
    Transfer,
    Spectrum,
    Spl,
    /// Sweep results: response, harmonic distortion, the sweep's IR. Hidden until a sweep
    /// is stored (or the operator shows it).
    Distortion,
    /// Programme meters of inputs or a stereo pair: PPM bars, correlation, goniometer. It
    /// shows no measurement: what it meters is its view's [`crate::state::Metered`].
    Programme,
    /// A spatial walk: its plan, its points and where the mic goes next. It shows no
    /// measurement: its walk is its view's [`crate::state::View::walk`].
    Walk,
    /// Dynamics runs: the step grid, envelopes, release against length, the step table.
    Dynamics,
}

impl PaneKind {
    pub const ALL: [PaneKind; 7] = [
        PaneKind::Transfer,
        PaneKind::Spectrum,
        PaneKind::Spl,
        PaneKind::Distortion,
        PaneKind::Programme,
        PaneKind::Walk,
        PaneKind::Dynamics,
    ];

    pub fn scope(self) -> Scope {
        match self {
            PaneKind::Transfer => Scope::Transfer,
            PaneKind::Spectrum => Scope::Spectrum,
            PaneKind::Spl => Scope::Spl,
            PaneKind::Distortion => Scope::Distortion,
            PaneKind::Programme => Scope::Programme,
            PaneKind::Walk => Scope::Walk,
            PaneKind::Dynamics => Scope::Dynamics,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PaneKind::Transfer => "Transfer",
            PaneKind::Spectrum => "Spectrum / RTA",
            PaneKind::Spl => "SPL",
            PaneKind::Distortion => "Sweep / distortion",
            PaneKind::Programme => "Programme",
            PaneKind::Walk => ac2_scene::walk::PANE_TITLE,
            PaneKind::Dynamics => "Dynamics",
        }
    }

    /// A graph pane: it draws curves, a lead and what is ticked behind it (C); the other
    /// kinds show one source.
    pub fn draws_curves(self) -> bool {
        matches!(
            self,
            PaneKind::Transfer | PaneKind::Spectrum | PaneKind::Distortion | PaneKind::Dynamics
        )
    }

    /// Whether the pane shows measurements of kind `k`.
    pub fn shows(self, k: &MeasKind) -> bool {
        match self {
            // A sweep measurement has no live curve, but its runs are transfer curves: the
            // pane draws them when the sweep is its measurement.
            PaneKind::Transfer => k.publishes_tf() || matches!(k, MeasKind::Sweep { .. }),
            PaneKind::Spectrum => k.publishes_levels(),
            PaneKind::Spl => matches!(k, MeasKind::Spl { .. }),
            // Sweep and level-steps measurements: the pane shows their runs.
            PaneKind::Distortion => {
                matches!(k, MeasKind::Sweep { .. } | MeasKind::LevelSteps { .. })
            }
            PaneKind::Dynamics => matches!(k, MeasKind::Dynamics { .. }),
            PaneKind::Programme | PaneKind::Walk => false,
        }
    }

    /// The pane that shows measurements of kind `k`.
    pub fn for_kind(k: &MeasKind) -> PaneKind {
        if matches!(k, MeasKind::Dynamics { .. }) {
            return PaneKind::Dynamics;
        }
        match k.stream() {
            Some(Stream::Spec | Stream::Rta) => PaneKind::Spectrum,
            Some(Stream::Spl) => PaneKind::Spl,
            None => PaneKind::Distortion,
            _ => PaneKind::Transfer,
        }
    }

    /// What the pane's measurements are, for messages.
    pub fn what(self) -> &'static str {
        match self {
            PaneKind::Transfer => "transfer",
            PaneKind::Spectrum => "spectrum or RTA",
            PaneKind::Spl => "SPL",
            PaneKind::Distortion => "sweep",
            PaneKind::Programme => "programme",
            PaneKind::Walk => "walk",
            PaneKind::Dynamics => "dynamics",
        }
    }
}

/// Smoothing steps K / Shift+K walk through, finest first.
pub const SMOOTHING_STEPS: [Option<SmoothingFraction>; 6] = [
    None,
    Some(SmoothingFraction::FortyEighth),
    Some(SmoothingFraction::TwentyFourth),
    Some(SmoothingFraction::Twelfth),
    Some(SmoothingFraction::Sixth),
    Some(SmoothingFraction::Third),
];

/// A spectrum's smoothing as a trace edit: power only (a spectrum has no phase).
pub fn spectrum_smoothing(fraction: SmoothingFraction) -> Smoothing {
    Smoothing {
        fraction,
        mode: SmoothingMode::Magnitude,
    }
}

/// What the smoothing keys change: the selected stored trace when the focused pane draws
/// it, else the focused pane's measurement.
// Made per key press and dropped at once: boxing the larger variant buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum SmoothTarget {
    Trace(TraceMeta),
    Meas(Measurement),
}

/// What smoothing does to a curve of some kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Smoothable {
    /// A transfer function: magnitude, and phase unless the mode keeps it.
    Transfer,
    /// A narrowband spectrum: power over a fractional-octave kernel.
    Spectrum,
    /// RTA bands: already fractional-octave.
    Rta,
    /// Not smoothed (a target curve, a meter).
    No,
}

impl SmoothTarget {
    pub fn kind(&self) -> Smoothable {
        match self {
            SmoothTarget::Trace(t) => match t.kind {
                TraceKind::Transfer | TraceKind::Sweep => Smoothable::Transfer,
                TraceKind::Spectrum { .. } => Smoothable::Spectrum,
                TraceKind::Rta { .. } => Smoothable::Rta,
                TraceKind::Target | TraceKind::Dynamics | TraceKind::LevelSteps => Smoothable::No,
            },
            SmoothTarget::Meas(m) => match &m.config.kind {
                MeasKind::Transfer { .. } => Smoothable::Transfer,
                MeasKind::Spectrum { .. } => Smoothable::Spectrum,
                MeasKind::Rta { .. } => Smoothable::Rta,
                MeasKind::Spl { .. }
                | MeasKind::Sweep { .. }
                | MeasKind::Dynamics { .. }
                | MeasKind::LevelSteps { .. } => Smoothable::No,
                MeasKind::Math { config } => match config.domain {
                    MathDomain::Transfer => Smoothable::Transfer,
                    MathDomain::Spectrum => Smoothable::Spectrum,
                    MathDomain::Rta => Smoothable::Rta,
                },
            },
        }
    }

    /// The pane its curve is drawn in.
    pub fn pane(&self) -> PaneKind {
        match self.kind() {
            Smoothable::Spectrum | Smoothable::Rta => PaneKind::Spectrum,
            Smoothable::Transfer | Smoothable::No => PaneKind::Transfer,
        }
    }

    pub fn smoothing(&self) -> Option<Smoothing> {
        match self {
            SmoothTarget::Trace(t) => t.edit.smoothing,
            SmoothTarget::Meas(m) => match &m.config.kind {
                MeasKind::Transfer { config } => config.smoothing,
                MeasKind::Math { config } => config.smoothing,
                MeasKind::Spectrum { config } => config.smoothing.map(spectrum_smoothing),
                _ => None,
            },
        }
    }

    /// `smoothing 1/6 oct`, `smoothing off`; a transfer function kept at measured phase
    /// says `mag only`, a spectrum (no phase) never does.
    pub fn caption(&self) -> String {
        let s = self.smoothing();
        match (self.kind(), s) {
            (Smoothable::Spectrum, Some(s)) => {
                format!("smoothing {}", format::octave_fraction(s.fraction))
            }
            _ => ac2_scene::tf::smoothing_caption(s),
        }
    }

    /// `slot 3 (Main L S3)`, the trace's name, or the measurement name.
    pub fn label(&self) -> String {
        match self {
            SmoothTarget::Trace(t) => trace_label(t),
            SmoothTarget::Meas(m) => m.config.name.clone(),
        }
    }
}

/// The rigs drop-down of the top bar: each rig this app holds, then Connect… and closing
/// the rig shown (Up/Down move, Enter takes the row, Esc closes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RigMenu {
    pub index: usize,
}

/// A row of the rigs drop-down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigRow {
    /// Show this rig.
    Rig(RigId),
    /// Add a rig: the connect dialog.
    Connect,
    /// Close the rig shown (only with another to show).
    Close(RigId),
}

/// Link status as shown in the top bar.
#[derive(Clone, Debug, PartialEq)]
pub enum ConnState {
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
    },
}

impl ConnState {
    /// Why the link is down: `None` while connected. Connecting is not yet an answer.
    pub fn down(&self) -> Option<ac2_scene::chrome::RigDown> {
        match self {
            Self::Connected { .. } => None,
            Self::Connecting { .. } => Some(ac2_scene::chrome::RigDown::Unreachable),
            Self::Failed { down, .. } => Some(*down),
        }
    }
}

/// What a measurement stop's or delete's toast adds when the stimulus stopped with it.
pub(crate) const STIMULUS_STOPPED_TOO: &str =
    " · stimulus stopped (no transfer measurement left running)";

/// Where a generator stands: this app's own word only while a request of its for it is on
/// its way, else what the daemon's newest state says ([`super::AppState::follow_daemon`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StimPhase {
    #[default]
    Idle,
    /// Lease + arm requested.
    Arming,
    /// Lease held, armed, silent.
    Armed,
    /// Fire requested.
    FireRequested,
    Firing,
    /// Stop requested.
    Stopping,
}

/// Stimulus settings chosen by the operator: the generator's own, which a run set up
/// ([`super::ArmedRun`]) neither shows nor changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Stimulus {
    /// Never empty: a rig starts at [`ac2_scene::stim_bar::DEFAULT_LEVEL`], or at its max
    /// level when that is lower, so the bar always says what Space would play.
    pub level: Dbfs,
    /// The generator's choice as last sent or to be sent.
    pub signal: Signal,
    /// What the operator chose for the live views.
    pub generator: SignalKind,
    /// The sine as set (typed frequency, bin lock), kept while a noise is chosen.
    pub sine: SineSetting,
    /// The periodic noise's period in samples, kept while another signal is chosen.
    pub period: u32,
    /// The noise's band limit (`None`: full band), kept while a sine is chosen.
    pub band: Option<ac2_proto::model::BandLimit>,
    /// Zero-based output channels.
    pub outputs: Vec<u16>,
    pub phase: StimPhase,
    /// The stop in flight went out with a measurement stop whose reply already says the
    /// stimulus stopped: its own "stimulus stopped" would say it twice.
    pub stop_announced: bool,
    /// The stop in flight is this app's own, sent while the stimulus played, with the
    /// preference on: once it lands, the transfers measuring against the loopback stop.
    pub stop_transfers: bool,
    /// This app's stop has landed but the mirror still shows the generator under this
    /// client's name: the bar says it stops, and the keys wait, until the mirror agrees.
    pub stopped_unmirrored: bool,
    /// The generator revision this app's stop's replies carried: a mirror below it is from
    /// before the stop, whatever order the two arrived in.
    pub stop_rev: Option<Rev>,
    /// The rig whose remembered level and signal (`ui.toml`) these settings were taken
    /// from: taken once per rig, once its id is known.
    pub remembered_for: Option<RigId>,
    /// When it started sounding ([`super::AppState::now_s`]), for the bar's running time.
    pub sounding_since: Option<f64>,
    /// The operator set the level (typed, stepped, or remembered from a run before): the
    /// loopback detection offers it, never the default.
    pub level_set: bool,
    /// The sample rate the sine and the band were last checked against: a value typed with
    /// no stream open, or remembered from another rate, may not fit under this one's half.
    pub checked_rate: Option<u32>,
    /// The rate a misfit was said at while armed or playing: said once, applied at idle.
    pub rate_warned: Option<u32>,
    /// When the wheel last raised the level (`now_s`): raising is rate-limited in time, so
    /// a trackpad's momentum cannot sweep a sounding level up.
    pub wheel_raised_at: Option<f64>,
    /// Arms sent and not answered since the last stop: only the last one's answer decides
    /// (a take-over sent behind a plain arm), and it means the lease is armed whatever made
    /// the app idle meanwhile.
    pub arms_due: u32,
    /// This app replaced the session (new, open, recover, salvage), which ends every lease:
    /// the loss of the lease it kept idle between runs is that, not a fault. Until the
    /// loss is seen or a new arm lands.
    pub lease_ended_by_session: bool,
    /// The measurement whose stimulus the bar shows: the focused or selected one.
    pub bound: Option<StimSource>,
    /// The rig's own settings while a measurement's are shown: back once none is.
    pub stash: Option<OwnStimulus>,
    /// An edit to store with the bound measurement once the message is handled.
    pub write_due: bool,
    /// The stores of the bar's settings sent and not answered, by what each is called: the
    /// bar already shows what was stored, so a store that is done says nothing.
    pub stores_sent: Vec<String>,
    /// Space on this measurement while its first stimulus is still on its way: its generator
    /// arms once the daemon has it, as there is nothing to arm before.
    pub arm_waits: Option<MeasId>,
}

impl Default for Stimulus {
    fn default() -> Self {
        Self {
            level: ac2_scene::stim_bar::DEFAULT_LEVEL,
            signal: Signal::Pink,
            generator: SignalKind::Pink,
            sine: ac2_scene::stimulus::DEFAULT_SINE,
            period: ac2_scene::stimulus::DEFAULT_PERIOD,
            band: None,
            outputs: vec![0],
            phase: StimPhase::Idle,
            stop_announced: false,
            stop_transfers: false,
            lease_ended_by_session: false,
            stopped_unmirrored: false,
            stop_rev: None,
            remembered_for: None,
            sounding_since: None,
            level_set: false,
            checked_rate: None,
            rate_warned: None,
            wheel_raised_at: None,
            arms_due: 0,
            bound: None,
            stash: None,
            write_due: false,
            stores_sent: Vec::new(),
            arm_waits: None,
        }
    }
}

impl Stimulus {
    /// The generator's signal as chosen, a sine with its settings.
    pub fn choice(&self) -> SignalChoice {
        SignalChoice::of(self.generator, self.sine, self.period)
    }

    /// What is sent: the band goes with a noise only, since a sine has no band to shape.
    pub fn settings(&self) -> GeneratorSettings {
        let noise = matches!(
            self.signal,
            Signal::Pink | Signal::White | Signal::PeriodicPink { .. }
        );
        GeneratorSettings {
            signal: self.signal,
            level: self.level,
            band: self.band.filter(|_| noise),
            outputs: self.outputs.clone(),
        }
    }
}

/// What X / Shift+X ask the delay finder for: the band and the observation (block length).
/// Auto band and automatic observation by default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FinderChoice {
    pub band: FinderBand,
    /// `None`: the band's default (decision D2: sub 4 s).
    pub observation: Option<Seconds>,
}

impl Default for FinderChoice {
    fn default() -> Self {
        Self {
            band: FinderBand::Auto,
            observation: None,
        }
    }
}

/// Sub-band observations the finder accepts (decision D2).
pub const SUB_OBSERVATIONS_S: [f64; 3] = [2.0, 4.0, 8.0];
/// Longest observation the finder accepts.
pub const MAX_OBSERVATION_S: f64 = 8.0;

impl FinderChoice {
    /// The band analysed needs a sub-band observation (2, 4 or 8 s): the sub preset, or a
    /// custom band starting below 150 Hz.
    pub(super) fn sub_like(&self) -> bool {
        match self.band {
            FinderBand::Sub => true,
            FinderBand::Custom { lo_hz, .. } => lo_hz.0 < 150.0,
            _ => false,
        }
    }

    /// `auto band · auto observation`, `sub band · 8 s`, `80 Hz – 800 Hz · auto observation`.
    pub fn describe(&self) -> String {
        let band = match self.band {
            FinderBand::Auto => "auto band".to_string(),
            FinderBand::Full => "full band".to_string(),
            FinderBand::Mid => "mid band".to_string(),
            FinderBand::Sub => "sub band".to_string(),
            FinderBand::Custom { lo_hz, hi_hz } => format!(
                "{} – {}",
                format::freq_readout(lo_hz.0),
                format::freq_readout(hi_hz.0)
            ),
        };
        let obs = self.observation.map_or_else(
            || "auto observation".to_string(),
            |o| format!("{} s", format::fixed(o.0, 1).trim_end_matches(".0")),
        );
        format!("{band} · {obs}")
    }
}

/// One-based channel list: `1, 2`.
pub fn outputs_text(o: &[u16]) -> String {
    o.iter()
        .map(|c| (u32::from(*c) + 1).to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The curve `text` names in the mic library: `MM1 34804 90°` (a mic name, then one of its
/// labels), or just the mic name when it has one curve.
pub fn parse_curve(mics: &[ac2_proto::model::Mic], text: &str) -> Result<MicCurveId, String> {
    let t = text.trim();
    // The longest mic name the text starts with: names may contain spaces, and one name may
    // begin another.
    let m = mics
        .iter()
        .filter(|m| t.starts_with(m.name.as_str()))
        .max_by_key(|m| m.name.len())
        .ok_or_else(|| {
            let names: Vec<&str> = mics.iter().map(|m| m.name.as_str()).collect();
            if names.is_empty() {
                "the mic library is empty: import a curve first (palette: Calibrations…)".into()
            } else {
                format!(
                    "no mic of the library starts {t:?} (mics: {})",
                    names.join(", ")
                )
            }
        })?;
    let rest = t[m.name.len()..].trim();
    let label = match (rest, m.curves.as_slice()) {
        ("", [only]) => only.label.clone(),
        ("", _) => {
            return Err(format!(
                "{} has several curves: add the label ({})",
                m.name,
                ac2_scene::cal::labels(&m.curves)
            ));
        }
        (l, curves) if curves.iter().any(|c| c.label == l) => l.to_owned(),
        (l, _) => {
            return Err(format!(
                "{} has no curve {l:?} (stored: {})",
                m.name,
                ac2_scene::cal::labels(&m.curves)
            ));
        }
    };
    Ok(MicCurveId {
        mic: m.name.clone(),
        label,
    })
}

/// The `trace.mic_curve` request of the trace mic-curve prompt: a curve of the mic library
/// (`MM1 34804 90°`), or `none`; on a crosstalk input of the sweep `data` when one is named
/// first (`6=MM1 34804 90°`, `pupu in 6=none`).
pub(super) fn trace_mic_request(
    mics: &[ac2_proto::model::Mic],
    id: TraceId,
    data: Option<&TraceData>,
    text: &str,
) -> Result<Request, String> {
    let t = text.trim();
    // A mic's own name may hold a `=`.
    let named = mics.iter().any(|m| t.starts_with(m.name.as_str()));
    let (input, t) = match t.split_once('=') {
        Some((i, curve)) if !named => {
            let data = data.ok_or("the trace's curves are still loading: try again")?;
            let xt = data.sweep.as_ref().map_or(&[][..], |s| &s.crosstalk);
            let i = ac2_scene::trace::crosstalk_input(xt, i)?;
            (Some(i), curve.trim())
        }
        _ => (None, t),
    };
    if t.is_empty() {
        return Err("type the mic and curve, e.g. MM1 34804 90° (none removes the curve)".into());
    }
    let curve = if t.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(parse_curve(mics, t)?)
    };
    Ok(Request::Call {
        what: {
            let on = input.map_or_else(String::new, |i| {
                format!(", crosstalk {}", ac2_proto::model::input_words(i))
            });
            match &curve {
                Some(c) => format!(
                    "trace {id}{on}: mic curve {} applied",
                    ac2_scene::cal::curve_name(&c.mic, &c.label)
                ),
                None => format!("trace {id}{on}: mic curve removed"),
            }
        },
        cmd: Command::TraceMicCurve {
            trace: id,
            input,
            curve,
        },
    })
}

/// `2=90°`, `2=off` (1-based input): an input and the curve it applies.
pub fn parse_input_curve(text: &str) -> Result<(u16, CurveChoice), String> {
    let (ch, label) = text.split_once('=').ok_or_else(|| {
        format!(
            "{:?}: expected input=curve, e.g. 2=90° or 2=off",
            text.trim()
        )
    })?;
    let n: u16 = ch
        .trim()
        .parse()
        .map_err(|_| format!("not an input number: {:?}", ch.trim()))?;
    if n == 0 {
        return Err("inputs count from 1".into());
    }
    let l = label.trim();
    let choice = if l.eq_ignore_ascii_case("off") || l.eq_ignore_ascii_case("none") {
        CurveChoice::Off
    } else if l.is_empty() {
        return Err("type the curve label after = (or off)".into());
    } else {
        CurveChoice::Curve {
            label: l.to_owned(),
        }
    };
    Ok((n - 1, choice))
}
