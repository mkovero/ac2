//! The band transfer step of the Leq dialog (`docs/design/band-leq.md`, *The transfer*):
//! the place the limits are for, named by the operator (`receiving room` unless named), and
//! three spans of band logs named while the meters run — the test signal at FOH, the same
//! signal with the mic at the place, the place with the system silent — each by a start
//! and a stop key or as the last minutes, read back with `spl.band_log_get`, then
//! `spl.band_transfer` from them into the dialog's meter. Where the place cannot be measured
//! the attenuations are typed instead, stored as an estimate. Times are the meter's clock (its
//! newest frame), so a span lines up with its log on a daemon elsewhere. Pure data: the
//! reducer gives it the times and the answers.

use ac2_proto::model::{
    BAND_COUNT, BAND_NOMINAL_HZ, BandLevelSource, BandLogAverage, BandTransferBand,
    BandTransferSet, SplBandLog, TransferOrigin,
};
use ac2_proto::units::{MeasId, WallNs};
use ac2_scene::band_transfer::{Phase, SpanRole, SpanState};

use super::number_text;

const NS: u64 = 1_000_000_000;

/// One span being named.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// The SPL meter whose band log it reads.
    pub meas: MeasId,
    pub meter: String,
    pub state: SpanState,
    /// Its average, once read back.
    pub average: Option<BandLogAverage>,
    /// Why it could not be read back.
    pub error: Option<String>,
}

impl Span {
    fn new((meas, meter): &(MeasId, String)) -> Self {
        Self {
            meas: *meas,
            meter: meter.clone(),
            state: SpanState::Unmarked,
            average: None,
            error: None,
        }
    }

    fn source(&self) -> Option<BandLevelSource> {
        match self.state {
            SpanState::Marked { from, until } => Some(BandLevelSource::Log {
                meas: self.meas,
                from,
                until,
            }),
            _ => None,
        }
    }
}

/// A span marked: its log to read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask {
    pub meas: MeasId,
    pub from: WallNs,
    pub until: WallNs,
}

/// The transfer to compute: FOH, the place, background.
pub type Sources = (BandLevelSource, BandLevelSource, Option<BandLevelSource>);

/// A row of the step, top to bottom: how the attenuation is had, the place's name, then the
/// spans it is measured with or the bands it is typed for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepRow {
    /// Measured with spans, or estimated.
    Method,
    Place,
    Span(SpanRole),
    /// The typed attenuation of a band (index into [`BAND_NOMINAL_HZ`]).
    Band(usize),
}

/// What the mouse does on the step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepMsg {
    Focus(StepRow),
    /// ‹/› on the method.
    Method(i32),
}

/// Bands of a column of the typed attenuations: the 28 in four columns.
pub const BANDS_DOWN: usize = 7;

/// The open step.
#[derive(Clone, Debug, PartialEq)]
pub struct TransferStep {
    /// The meter that takes the transfer (the dialog's).
    pub meas: MeasId,
    pub meter: String,
    /// SPL meters with a band meter, the dialog's first: what a span can read.
    pub meters: Vec<(MeasId, String)>,
    /// The place the limits are for, typed.
    pub place: String,
    /// The attenuations are typed, not measured.
    pub estimated: bool,
    /// The attenuation typed per band, dB; empty: none.
    pub typed: [String; BAND_COUNT],
    /// The focused band's text is selected: typing replaces it.
    pub selected: bool,
    /// The bands the meter shows (indices into [`BAND_NOMINAL_HZ`]): the result lists them.
    pub shown: Vec<usize>,
    pub at: StepRow,
    /// In [`SpanRole::ALL`] order.
    pub spans: [Span; 3],
    /// Why the last key did nothing.
    pub error: Option<String>,
    /// The transfer sent, not answered.
    pub storing: bool,
    /// The transfer this step stored.
    pub stored: Option<BandTransferSet>,
}

impl TransferStep {
    /// `meters` lists the SPL meters with a band meter; the dialog's meter is first and
    /// every span starts on it (one mic moved). `place` is the place's name as last given,
    /// `current` the transfer in force: an estimate opens to be edited.
    pub fn new(
        meters: Vec<(MeasId, String)>,
        place: &str,
        shown: Vec<usize>,
        current: Option<&BandTransferSet>,
    ) -> Option<Self> {
        let first = meters.first()?.clone();
        let span = Span::new(&first);
        let estimate = current.filter(|t| t.origin == TransferOrigin::Estimated);
        Some(Self {
            meas: first.0,
            meter: first.1,
            meters,
            place: place.to_owned(),
            estimated: estimate.is_some(),
            typed: std::array::from_fn(|b| match estimate.map(|t| t.bands[b]) {
                Some(BandTransferBand::Unchecked { attenuation }) => number_text(attenuation.0),
                _ => String::new(),
            }),
            selected: false,
            shown,
            // Not on a text row: the key that opened the step would be typed there.
            at: match estimate {
                Some(_) => StepRow::Method,
                None => StepRow::Span(SpanRole::Foh),
            },
            spans: [span.clone(), span.clone(), span],
            error: None,
            storing: false,
            stored: None,
        })
    }

    pub fn span(&self, r: SpanRole) -> &Span {
        &self.spans[r.index()]
    }

    fn marking(&self) -> Option<SpanRole> {
        SpanRole::ALL
            .into_iter()
            .find(|r| matches!(self.span(*r).state, SpanState::Marking { .. }))
    }

    /// The rows, top to bottom.
    pub fn rows(&self) -> Vec<StepRow> {
        let mut v = vec![StepRow::Method, StepRow::Place];
        if self.estimated {
            v.extend((0..BAND_COUNT).map(StepRow::Band));
        } else {
            v.extend(SpanRole::ALL.map(StepRow::Span));
        }
        v
    }

    /// The focused span.
    fn role(&self) -> Option<SpanRole> {
        match self.at {
            StepRow::Span(r) => Some(r),
            _ => None,
        }
    }

    /// The meter whose clock a key of the focused row reads.
    pub fn focused_meter(&self) -> (MeasId, &str) {
        self.role().map_or((self.meas, self.meter.as_str()), |r| {
            let s = self.span(r);
            (s.meas, s.meter.as_str())
        })
    }

    /// The focus on `row`, a band's text selected.
    pub fn focus_on(&mut self, row: StepRow) {
        self.at = row;
        self.selected = matches!(row, StepRow::Band(_));
        self.error = None;
    }

    /// ↑/↓: a row up or down.
    pub fn move_focus(&mut self, d: i32) {
        let rows = self.rows();
        let i = rows.iter().position(|r| *r == self.at).unwrap_or(0) as i32;
        let next = (i + d).clamp(0, rows.len() as i32 - 1) as usize;
        self.focus_on(rows[next]);
    }

    /// ←/→: the method, the focused span's meter, or the band a column over.
    pub fn step(&mut self, d: i32) {
        match self.at {
            StepRow::Method => self.set_method(d),
            StepRow::Place => {}
            StepRow::Span(r) => self.cycle_meter(r, d),
            StepRow::Band(b) => {
                let to = b as i32 + d * BANDS_DOWN as i32;
                if (0..BAND_COUNT as i32).contains(&to) {
                    self.focus_on(StepRow::Band(to as usize));
                }
            }
        }
    }

    /// The method: → estimated, ← measured. The other's spans or numbers stay.
    pub fn set_method(&mut self, d: i32) {
        self.focus_on(StepRow::Method);
        if self.estimated != (d > 0) {
            self.estimated = d > 0;
            self.stored = None;
        }
    }

    /// The place's name as typed, trimmed; [`BandTransferSet::DEFAULT_PLACE`] when empty.
    pub fn place_name(&self) -> &str {
        match self.place.trim() {
            "" => BandTransferSet::DEFAULT_PLACE,
            p => p,
        }
    }

    /// The focused row takes text: digits, space and Backspace are its.
    pub fn typing(&self) -> bool {
        matches!(self.at, StepRow::Place | StepRow::Band(_))
    }

    /// The focused text, emptied first when `replace` and it is selected.
    fn text_mut(&mut self, replace: bool) -> Option<&mut String> {
        let selected = std::mem::take(&mut self.selected) && replace;
        let t = match self.at {
            StepRow::Place => &mut self.place,
            StepRow::Band(b) => &mut self.typed[b],
            StepRow::Method | StepRow::Span(_) => return None,
        };
        if selected {
            t.clear();
        }
        self.stored = None;
        self.error = None;
        Some(t)
    }

    /// Typed text on the place's name or a band's attenuation.
    pub fn type_text(&mut self, t: &str) {
        if let Some(x) = self.text_mut(true) {
            x.push_str(t);
        }
    }

    /// Backspace on the place's name or a band's attenuation (a selected one goes whole).
    pub fn backspace(&mut self) {
        if let Some(x) = self.text_mut(true) {
            x.pop();
        }
    }

    /// ←/→ on a span: the meter whose log it reads (another mic, another rig). The FOH span
    /// is always the dialog's meter: the transfer is from its mic.
    fn cycle_meter(&mut self, role: SpanRole, d: i32) {
        self.error = None;
        if role == SpanRole::Foh {
            if self.meters.len() > 1 {
                self.error = Some(format!(
                    "the FOH span is {}'s, the meter that takes the transfer",
                    self.meter
                ));
            }
            return;
        }
        let n = self.meters.len() as i32;
        let s = &mut self.spans[role.index()];
        let i = self
            .meters
            .iter()
            .position(|(m, _)| *m == s.meas)
            .unwrap_or(0) as i32;
        let next = (i + d).clamp(0, n - 1) as usize;
        if next as i32 != i {
            *s = Span::new(&self.meters[next]);
        }
    }

    fn marked(&mut self, role: SpanRole, from: WallNs, until: WallNs) -> Ask {
        let s = &mut self.spans[role.index()];
        s.state = SpanState::Marked { from, until };
        s.average = None;
        s.error = None;
        let ask = Ask {
            meas: s.meas,
            from,
            until,
        };
        // On to the next span still to measure.
        if let Some(r) = SpanRole::ALL
            .into_iter()
            .find(|r| self.span(*r).state == SpanState::Unmarked)
        {
            self.at = StepRow::Span(r);
        }
        self.stored = None;
        ask
    }

    /// Space at `now` (the meter's clock): starts the focused span, or stops it — then its
    /// log is to be read back.
    pub fn toggle(&mut self, now: WallNs) -> Result<Option<Ask>, String> {
        self.error = None;
        let Some(role) = self.role() else {
            return Ok(None);
        };
        match self.span(role).state {
            SpanState::Marking { from } => {
                if now.0 < from.0 + NS {
                    return Err("a span takes at least a second: Space again a little later".into());
                }
                Ok(Some(self.marked(role, from, now)))
            }
            SpanState::Unmarked | SpanState::Marked { .. } => {
                if let Some(r) = self.marking() {
                    return Err(format!(
                        "the {} is still running: stop it first",
                        r.title(self.place_name()).to_lowercase()
                    ));
                }
                let s = &mut self.spans[role.index()];
                s.state = SpanState::Marking { from: now };
                s.average = None;
                s.error = None;
                self.stored = None;
                Ok(None)
            }
        }
    }

    /// 1–9: the focused span is the last `minutes` before `now`.
    pub fn last_minutes(&mut self, minutes: u32, now: WallNs) -> Result<Option<Ask>, String> {
        self.error = None;
        let Some(role) = self.role() else {
            return Ok(None);
        };
        if let Some(r) = self.marking()
            && r != role
        {
            return Err(format!(
                "the {} is still running: stop it first",
                r.title(self.place_name()).to_lowercase()
            ));
        }
        let from = WallNs(now.0.saturating_sub(u64::from(minutes) * 60 * NS));
        Ok(Some(self.marked(role, from, now)))
    }

    /// Delete: the focused span is unmarked, the focused band's attenuation emptied.
    pub fn clear(&mut self) {
        let role = match self.at {
            StepRow::Span(r) => r,
            StepRow::Band(b) => {
                self.typed[b].clear();
                self.stored = None;
                self.error = None;
                return;
            }
            StepRow::Method | StepRow::Place => return,
        };
        let s = &mut self.spans[role.index()];
        *s = Span {
            state: SpanState::Unmarked,
            average: None,
            error: None,
            ..s.clone()
        };
        self.error = None;
        self.stored = None;
    }

    /// The answer to reading `ask` back: kept by the span it is still for.
    pub fn answered(&mut self, ask: Ask, result: Result<SplBandLog, String>) {
        for s in &mut self.spans {
            if s.meas == ask.meas
                && s.state
                    == (SpanState::Marked {
                        from: ask.from,
                        until: ask.until,
                    })
            {
                match &result {
                    Ok(l) => {
                        s.average = Some(l.average);
                        s.error = None;
                    }
                    Err(e) => s.error = Some(e.clone()),
                }
            }
        }
    }

    pub fn phases(&self) -> [Phase; 3] {
        SpanRole::ALL.map(|r| self.span(r).state.into())
    }

    /// Enter: the sources of the transfer, or what is missing.
    pub fn sources(&self) -> Result<Sources, String> {
        if let Some(r) = self.marking() {
            return Err(format!(
                "the {} is still running: Space stops it",
                r.title(self.place_name()).to_lowercase()
            ));
        }
        let place = self.place_name();
        BandTransferSet::check_place(place)?;
        let need = |r: SpanRole| {
            self.span(r).source().ok_or_else(|| {
                format!(
                    "mark the {} first ({})",
                    r.title(place).to_lowercase(),
                    r.what(place)
                )
            })
        };
        let (foh, at_place) = (need(SpanRole::Foh)?, need(SpanRole::Place)?);
        let background = self.span(SpanRole::Background).source();
        let name = |id: MeasId| {
            self.meters
                .iter()
                .find(|(m, _)| *m == id)
                .map_or_else(|| format!("SPL meter {id}"), |(_, n)| n.clone())
        };
        if let Some(e) =
            ac2_proto::model::overlapping_spans(&foh, &at_place, background.as_ref(), place, name)
        {
            return Err(e);
        }
        Ok((foh, at_place, background))
    }

    /// Enter while the attenuations are typed: the estimate made at `now`, or what is wrong
    /// with it.
    pub fn estimate(&self, now: WallNs) -> Result<BandTransferSet, String> {
        let mut typed = [None; BAND_COUNT];
        for (b, t) in self.typed.iter().enumerate() {
            if t.trim().is_empty() {
                continue;
            }
            let v = ac2_scene::unit_text::in_field::<ac2_scene::unit_text::Gain>(t, "db")
                .map_err(|e| format!("{} Hz: {e}", BAND_NOMINAL_HZ[b]))?;
            typed[b] = Some(v.0.0);
        }
        BandTransferSet::estimated(&typed, now, self.place_name())
    }

    /// What to do next.
    pub fn next_step(&self) -> String {
        let stored = self.stored.is_some();
        if self.estimated {
            return ac2_scene::band_transfer::estimate_step(stored, &self.meter, self.place_name());
        }
        ac2_scene::band_transfer::next_step(self.phases(), stored, &self.meter, self.place_name())
    }

    /// The shown bands with each span's averages and the stored attenuations.
    pub fn table(&self) -> Vec<ac2_scene::band_transfer::TransferRow> {
        ac2_scene::band_transfer::transfer_table(
            SpanRole::ALL.map(|r| self.span(r).average.as_ref()),
            self.stored.as_ref(),
            &self.shown,
        )
    }

    /// The stored transfer in a line.
    pub fn result(&self) -> Option<String> {
        self.stored
            .as_ref()
            .map(|t| ac2_scene::band_leq::transfer_summary(Some(t), &self.shown))
    }
}

#[cfg(test)]
mod tests;
