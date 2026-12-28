//! What the stepped fields offer: the usual values in order, and any other one a measurement
//! has, in its place among them. A dialog so shows a measurement as it is, and an edit
//! changes only what the operator steps.

use super::*;
use ac2_proto::model::{LevelStepsConfig, TfAveraging};

/// The values behind the stepped fields, one per option.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Steps {
    pub averaging: Vec<SpecAveraging>,
    pub tf_averaging: Vec<TfAveraging>,
    pub durations: Vec<Seconds>,
    pub repeats: Vec<u8>,
    /// `None`: the shortest silence the analysis needs.
    pub tails: Vec<Option<Seconds>>,
    pub dwells: Vec<Seconds>,
}

impl Default for Steps {
    fn default() -> Self {
        Self {
            averaging: AVERAGING.to_vec(),
            tf_averaging: TF_BLOCKS
                .iter()
                .map(|&blocks| TfAveraging::Fifo { blocks })
                .collect(),
            durations: DURATIONS.map(|d| Seconds(d.1)).to_vec(),
            repeats: REPEATS.to_vec(),
            tails: TAILS.map(|t| Some(Seconds(t.1))).to_vec(),
            dwells: [1.0, 2.0, 4.0, 8.0].map(Seconds).to_vec(),
        }
    }
}

/// The field stepping over `all`, showing `current`: put before the first value it comes
/// `before` when it is none of them.
fn field<T: Copy + PartialEq>(
    (id, label): (FieldId, &str),
    all: &mut Vec<T>,
    current: T,
    before: impl Fn(T, T) -> bool,
    text: impl Fn(T) -> String,
) -> Field {
    let index = all.iter().position(|x| *x == current).unwrap_or_else(|| {
        let at = all.iter().position(|x| before(current, *x));
        let at = at.unwrap_or(all.len());
        all.insert(at, current);
        at
    });
    Field {
        id,
        label: label.into(),
        value: Value::Choice {
            options: all.iter().map(|x| text(*x)).collect(),
            index,
        },
        hint: String::new(),
    }
}

/// A time as its table notes it, else in seconds.
fn noted(table: &[(&str, f64)], t: Seconds) -> String {
    table
        .iter()
        .find(|n| n.1 == t.0)
        .map_or_else(|| format!("{} s", t.0), |n| n.0.to_owned())
}

impl Steps {
    /// A spectrum's or RTA's averaging. Another value goes last: a FIFO's frames and a time
    /// constant have no common order.
    pub fn averaging(&mut self, current: SpecAveraging) -> Field {
        Field {
            hint: "on power".into(),
            ..field(
                (FieldId::Averaging, "Averaging"),
                &mut self.averaging,
                current,
                |_, _| false,
                ac2_scene::format::spec_averaging,
            )
        }
    }

    /// A transfer's averaging: more blocks are to the right, a time constant (which the
    /// dialog does not offer) after them.
    pub fn tf_averaging(&mut self, current: TfAveraging) -> Field {
        let before = |a, b| match (a, b) {
            (TfAveraging::Fifo { blocks: a }, TfAveraging::Fifo { blocks: b }) => a < b,
            _ => false,
        };
        Field {
            hint: TF_AVERAGING_HINT.into(),
            ..field(
                (FieldId::Averaging, "Averaging"),
                &mut self.tf_averaging,
                current,
                before,
                ac2_scene::format::tf_averaging,
            )
        }
    }

    pub fn duration(&mut self, current: Seconds) -> Field {
        field(
            (FieldId::Duration, "Duration"),
            &mut self.durations,
            current,
            |a, b| a.0 < b.0,
            |t| noted(&DURATIONS, t),
        )
    }

    pub fn repeats(&mut self, current: u8) -> Field {
        field(
            (FieldId::Repeats, "Repeats"),
            &mut self.repeats,
            current,
            |a, b| a < b,
            |r| r.to_string(),
        )
    }

    pub fn tail(&mut self, current: Option<Seconds>) -> Field {
        field(
            (FieldId::Tail, "Silence after"),
            &mut self.tails,
            current,
            |a, b| a.map(|t| t.0) < b.map(|t| t.0),
            |t| t.map_or_else(|| SHORTEST_TAIL.to_owned(), |t| noted(&TAILS, t)),
        )
    }

    pub fn dwell(&mut self, current: Seconds) -> Field {
        field(
            (FieldId::Dwell, "Dwell"),
            &mut self.dwells,
            current,
            |a, b| a.0 < b.0,
            |t| format!("{} s", t.0),
        )
    }
}

impl Form {
    /// The value field `id` is on, of its values `all`.
    fn step<T: Copy>(&self, id: FieldId, all: &[T]) -> Option<T> {
        self.choice_index(id).and_then(|i| all.get(i)).copied()
    }

    pub(super) fn spec_averaging(&self) -> SpecAveraging {
        self.step(FieldId::Averaging, &self.steps.averaging)
            .unwrap_or(SpecAveraging::Off)
    }

    pub(super) fn tf_averaging(&self) -> Option<TfAveraging> {
        self.step(FieldId::Averaging, &self.steps.tf_averaging)
    }

    pub(super) fn duration(&self) -> Seconds {
        self.step(FieldId::Duration, &self.steps.durations)
            .unwrap_or(Seconds(EssSpec::DEFAULT_DURATION_S))
    }

    pub(super) fn repeats(&self) -> u8 {
        self.step(FieldId::Repeats, &self.steps.repeats)
            .unwrap_or(1)
    }

    pub(super) fn tail(&self) -> Option<Seconds> {
        self.step(FieldId::Tail, &self.steps.tails).flatten()
    }

    pub(super) fn dwell(&self) -> Seconds {
        self.step(FieldId::Dwell, &self.steps.dwells)
            .unwrap_or(Seconds(LevelStepsConfig::DEFAULT_DWELL))
    }
}
