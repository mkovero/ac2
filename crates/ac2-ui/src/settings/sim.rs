//! The simulation rows at the end of the Display page: which one has the focus and the value
//! being typed.

use ac2_scene::sim_rows::{SimRow, SimSetup};

use super::{DisplayRow, Settings};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SimRows {
    /// The focused row; `None`: the focus is on the display rows.
    pub focus: Option<SimRow>,
    /// The value being typed; empty shows the one set.
    pub text: String,
    pub error: Option<String>,
}

impl SimRows {
    /// The focused row takes typed text.
    pub fn typed(&self) -> bool {
        self.focus.is_some_and(SimRow::typed)
    }

    pub fn type_text(&mut self, t: &str) {
        if self.typed() {
            self.text.push_str(t);
            self.error = None;
        }
    }

    /// Enter on a typed row: `setup` with the value typed, or why it is refused.
    pub fn enter(&mut self, mut setup: SimSetup) -> Option<SimSetup> {
        match setup.enter(self.focus?, &self.text) {
            Ok(()) => {
                self.text.clear();
                self.error = None;
                Some(setup)
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
}

impl Settings {
    /// Focuses simulation row `row`, keeping what is typed when it has the focus already.
    pub fn focus_sim(&mut self, row: SimRow) {
        if self.sim.focus != Some(row) {
            self.sim = SimRows {
                focus: Some(row),
                ..SimRows::default()
            };
        }
    }

    /// Focuses display row `row`.
    pub fn focus_display(&mut self, row: DisplayRow) {
        self.display = row;
        self.sim = SimRows::default();
    }

    /// ↑/↓ on the Display page: its rows, then the simulation's, wrapping.
    pub fn display_move(&mut self, d: i32) {
        let (rows, sims) = (DisplayRow::ALL, SimRow::ALL);
        let i = match self.sim.focus {
            Some(row) => rows.len() + sims.iter().position(|r| *r == row).unwrap_or(0),
            None => rows.iter().position(|r| *r == self.display).unwrap_or(0),
        };
        let n = (rows.len() + sims.len()) as i32;
        let to = (i as i32 + d).rem_euclid(n) as usize;
        match rows.get(to) {
            Some(row) => self.focus_display(*row),
            None => self.focus_sim(sims[to - rows.len()]),
        }
    }
}
