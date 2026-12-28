//! Where a stored trace or a math trace is listed, as a row of its edit dialog, and the
//! stored trace's own dialog: its name and that row.

use ac2_proto::model::{Measurement, TraceMeta, TraceOwner};
use ac2_proto::units::TraceId;

use super::{Field, FieldId, Form, FormKind};

/// The places a trace can be listed under, in the row's order.
#[derive(Clone, Debug, PartialEq)]
pub struct Filing {
    labels: Vec<String>,
    owners: Vec<TraceOwner>,
}

impl Filing {
    /// Every measurement of `all`, and Imported.
    pub(crate) fn of(all: &[&Measurement]) -> Self {
        let q = ac2_scene::meas_list::move_choices("", TraceOwner::Imported, all);
        Self {
            labels: q.choices.into_iter().map(|c| c.label).collect(),
            owners: q.owners,
        }
    }

    /// The row, on `owner`.
    pub(crate) fn field(&self, owner: TraceOwner) -> Field {
        let labels: Vec<&str> = self.labels.iter().map(String::as_str).collect();
        let at = self.owners.iter().position(|o| *o == owner).unwrap_or(0);
        Field::choice(FieldId::ListedUnder, "Listed under", &labels, at)
    }
}

impl Form {
    /// The dialog editing stored trace `t`.
    pub(crate) fn trace(t: &TraceMeta, all: &[&Measurement]) -> Self {
        let filing = Filing::of(all);
        let name = Field::text(FieldId::Name, "Name", t.edit.name.clone(), "");
        let mut f = Self::new(FormKind::Trace, vec![name, filing.field(t.edit.owner)]);
        f.filing = Some(filing);
        f.trace_edit = Some(t.id);
        // Typing replaces the name.
        f.selected = true;
        f
    }

    /// Where the row lists it; `None` without the row.
    pub(crate) fn listed_under(&self) -> Option<TraceOwner> {
        let i = self.choice_index(FieldId::ListedUnder)?;
        self.filing.as_ref()?.owners.get(i).copied()
    }

    /// The stored trace this dialog edits.
    pub fn trace_edit(&self) -> Option<TraceId> {
        self.trace_edit
    }
}
