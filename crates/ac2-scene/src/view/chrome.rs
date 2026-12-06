//! T: how much of a plot's furniture a pane draws.

/// How much of a plot's furniture a pane draws around its traces. Fewer lines let a
/// screenshot or a crowded overlay read as curves alone; in a window the axes stay as they
/// are, so nothing about the picture's scale changes between the steps. On the stage
/// ([`super::ViewState::stage`]) the last step is the measured data alone on the pane's
/// ground, grown into the room its furniture took ([`super::ViewState::naked`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PlotChrome {
    /// Grid, axis labels, the cursor, the legend and the caption.
    #[default]
    Full,
    /// Axis labels, the cursor, the legend and the caption; no grid lines, resolution
    /// marker or window changes.
    NoGrid,
    /// The picture alone: no grid, axis labels, cursor, peak marks, legend, caption, plates
    /// or in-plot notes. Values that are the measurement itself (a meter's number, a Leq
    /// tile's value) are the picture and stay.
    Bare,
}

impl PlotChrome {
    /// T: full → no grid → traces only → full.
    pub fn next(self) -> Self {
        match self {
            Self::Full => Self::NoGrid,
            Self::NoGrid => Self::Bare,
            Self::Bare => Self::Full,
        }
    }

    /// What the operator reads when stepping (toast, help).
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "grid, labels and cursor",
            // "Marks" alone would read as covering the peak marks, which stay at this step.
            Self::NoGrid => "no grid or resolution marks",
            Self::Bare => "traces only",
        }
    }

    pub fn grid(self) -> bool {
        self == Self::Full
    }

    /// Tick labels and the axis title.
    pub fn labels(self) -> bool {
        self != Self::Bare
    }

    /// The cursor line and its readout.
    pub fn cursor(self) -> bool {
        self != Self::Bare
    }

    /// Every peak mark: the tracked peaks' list, boxes and ranks (spectrum, both
    /// spectrographs), and the transfer pane's peak and dip marks and list. They go together at *traces
    /// only*, so the same key does the same thing to the same kind of mark; *no grid*
    /// keeps them, since they are values like the axis labels.
    pub fn peak_marks(self) -> bool {
        self != Self::Bare
    }

    /// Every plate floating over a picture: the cursor values, the mark, the peak and
    /// harmonics lists, the programme meter's loudness. A plate is read, not looked at;
    /// the picture alone has none. Where a plate goes with its own marks (the cursor's
    /// line, the peak boxes) [`Self::cursor`] and [`Self::peak_marks`] already take it.
    pub fn plates(self) -> bool {
        self != Self::Bare
    }

    /// The legend plate and its rows. Only drawing follows the step: the legend's own
    /// shown-or-hidden state is the operator's and comes back as it was past *traces only*.
    pub fn legend(self) -> bool {
        self != Self::Bare
    }

    /// The caption line over the plot and every word drawn inside it that is not a value
    /// of the measurement: notes, hints, tags and the plates that carry them.
    pub fn caption(self) -> bool {
        self != Self::Bare
    }

    /// Whether the measured data is drawn alone filling the pane: on the `stage` (full
    /// screen, the pane's picture alone) at this step the pane is its ground and its data,
    /// nothing else: no banner, word, axis, grid, mark, hint or frame, and a meter's
    /// reading is its number without name or unit. An empty pane is empty. In a window
    /// the plot keeps its place at every step.
    pub fn naked(self, stage: bool) -> bool {
        stage && self == Self::Bare
    }

    /// The SPL views' state words (`OK`, `NEAR`, `OVER`) and limit texts (`stay ≤ … dB`,
    /// `limit … dB`). Read across a room, a bar's colour and its limit line already say
    /// the state, so the words go with the grid; every other word (on course, cooling
    /// down, not calibrated, the values and window names) stays.
    pub fn limit_text(self) -> bool {
        self == Self::Full
    }

    /// [`Self::name`] on an SPL pane: the grid is the bars' 10 dB lines, the labels their
    /// scale's numbers, and the step past full takes the limit text too; the last step
    /// leaves the bars and their values.
    pub fn spl_name(self) -> &'static str {
        match self {
            Self::Full => "grid, scale and limit text",
            Self::NoGrid => "no grid or limit text",
            // The bars and their values are what is left.
            Self::Bare => "values only",
        }
    }

    /// [`Self::name`] on a Programme pane: the grid is the bars' lines, the labels their
    /// scales' numbers with the target's word, and the step past full takes the loudness
    /// plate too (as graphs take their cursor values there).
    pub fn programme_name(self) -> &'static str {
        match self {
            Self::Full => "grid, target label, scale and loudness plate",
            Self::NoGrid => "no grid or target label",
            Self::Bare => "no grid, target label, scale or loudness plate",
        }
    }
}
