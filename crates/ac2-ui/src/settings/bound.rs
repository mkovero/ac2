//! The rig's bound row of the Audio I/O page: the hard top of the system max level, moved
//! for this run of the daemon (`gen.ceiling_bound`). The level is typed, then typed again in
//! the confirmation, as the daemon takes it twice; whether the change may happen now (a
//! raise reopens audio I/O, refused while a stimulus plays) is the daemon's to say.

use ac2_proto::model::Generator;
use ac2_proto::units::Dbfs;

/// A change of the bound waiting for its typed confirmation.
#[derive(Clone, Debug, PartialEq)]
pub struct BoundConfirm {
    pub from: Dbfs,
    pub to: Dbfs,
    /// The level typed again so far.
    pub typed: String,
}

/// The bound row: what is typed, the confirmation it waits for, and why the last Enter did
/// nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoundEdit {
    /// The level being typed; empty shows the bound in force (nothing is filled in).
    pub text: String,
    pub confirm: Option<BoundConfirm>,
    pub error: Option<String>,
}

/// A typed level in dBFS, or why it is none: to the 0.1 dB the row and its confirmation
/// show, so the bound sent is the one the operator read and confirmed.
fn level(text: &str) -> Result<Dbfs, String> {
    ac2_scene::unit_text::in_field::<ac2_scene::unit_text::LevelDbfs>(text.trim(), "dbfs")
        .map(|v| Dbfs((v.0.0 * 10.0).round() / 10.0))
        .map_err(|e| e.0)
}

impl BoundEdit {
    /// Enter on the row: the bound and its confirmation to send, or nothing yet (the first
    /// Enter asks for the level again; a typing slip says why).
    pub fn enter(&mut self, g: Option<&Generator>) -> Option<(Dbfs, Dbfs)> {
        self.error = None;
        let Some(g) = g else {
            self.error = Some("not connected to a daemon".into());
            return None;
        };
        if let Some(c) = &self.confirm {
            if c.typed.trim().is_empty() {
                self.error = Some(format!(
                    "type the new bound again, or Esc to keep {}",
                    ac2_scene::format::dbfs(g.ceiling_bound.0)
                ));
                return None;
            }
            let again = match level(&c.typed) {
                Ok(v) => v,
                Err(e) => {
                    self.error = Some(e);
                    return None;
                }
            };
            let to = c.to;
            *self = Self::default();
            return Some((to, again));
        }
        if self.text.trim().is_empty() {
            self.error = Some("type the new bound in dBFS (e.g. -6), then Enter".into());
            return None;
        }
        match level(&self.text) {
            Ok(to) if to == g.ceiling_bound => {
                self.error = Some(format!("already {}", ac2_scene::format::dbfs(to.0)));
            }
            Ok(to) => {
                self.confirm = Some(BoundConfirm {
                    from: g.ceiling_bound,
                    to,
                    typed: String::new(),
                });
            }
            Err(e) => self.error = Some(e),
        }
        None
    }

    pub fn type_text(&mut self, s: &str) {
        self.error = None;
        match &mut self.confirm {
            Some(c) => c.typed.push_str(s),
            None => self.text.push_str(s),
        }
    }

    pub fn backspace(&mut self) {
        match &mut self.confirm {
            Some(c) => {
                c.typed.pop();
            }
            None => {
                self.text.pop();
            }
        }
    }
}
