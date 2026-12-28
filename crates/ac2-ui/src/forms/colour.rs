//! The colour row of a measurement's edit dialog: the colours no other measurement has, as
//! Shift+C steps through them. The colour is the measurement's beside its configuration, so
//! it goes to the daemon as a command of its own.

use ac2_proto::model::{ColourFamily, Measurement};
use ac2_proto::units::MeasId;

use super::{Field, FieldId, Form};

/// What the colour row chooses from.
#[derive(Clone, Debug, PartialEq)]
pub struct ColourRow {
    meas: MeasId,
    options: Vec<ColourFamily>,
    /// The option it had when the dialog opened.
    was: usize,
}

impl Form {
    /// Adds the colour row for `meas`, one of `all`; none for a math trace, which takes its
    /// measurement's colours.
    pub(crate) fn with_colour(mut self, meas: MeasId, all: &[&Measurement]) -> Self {
        let Some((options, was)) = ac2_scene::families::free_colours(all, meas) else {
            return self;
        };
        let names: Vec<String> = options
            .iter()
            .map(|c| ac2_scene::format::colour_family(*c))
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        self.fields
            .push(Field::choice(FieldId::Colour, "Colour", &names, was));
        self.colour = Some(ColourRow { meas, options, was });
        self
    }

    /// The colour the row shows now.
    pub fn colour_now(&self) -> Option<ColourFamily> {
        let row = self.colour.as_ref()?;
        row.options
            .get(self.choice_index(FieldId::Colour)?)
            .copied()
    }

    /// The measurement and its new colour, when the row was changed.
    pub(crate) fn new_colour(&self) -> Option<(MeasId, ColourFamily)> {
        let row = self.colour.as_ref()?;
        let c = self.colour_now()?;
        (row.options.get(row.was) != Some(&c)).then_some((row.meas, c))
    }
}
