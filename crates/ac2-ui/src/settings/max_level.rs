//! The max level row of the Audio I/O page: the one limit every sound the daemon makes stays
//! under. A lower level applies on Enter; a higher one is typed again in the confirmation,
//! as the daemon takes it twice.

use ac2_proto::GenMaxLevelArgs;
use ac2_proto::model::Generator;
use ac2_proto::units::Dbfs;
use ac2_scene::format::dbfs;
use ac2_scene::rig::RAISE_WHILE_LIVE;

/// A raise waiting for the level typed again.
#[derive(Clone, Debug, PartialEq)]
pub struct RaiseConfirm {
    pub from: Dbfs,
    pub to: Dbfs,
    /// The level typed again so far.
    pub typed: String,
}

/// The row: what is typed, the confirmation it waits for, and why the last Enter did
/// nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaxLevelEdit {
    /// The level being typed; empty shows the level in force (nothing is filled in).
    pub text: String,
    pub confirm: Option<RaiseConfirm>,
    pub error: Option<String>,
}

/// A typed level in dBFS, or why it is none: to the 0.1 dB the row and its confirmation
/// show, so the level sent is the one the operator read and confirmed. Above full scale
/// there is none.
fn level(text: &str) -> Result<Dbfs, String> {
    ac2_scene::unit_text::in_field::<ac2_scene::unit_text::LevelDbfs>(text.trim(), "dbfs")
        .map(|v| Dbfs((v.0.0 * 10.0).round() / 10.0))
        .map_err(|e| e.0)
}

impl MaxLevelEdit {
    /// Enter on the row: the change to send, or nothing yet (a raise asks for the level
    /// again first; a refusal says why). `live`: a stimulus is armed or playing, which no
    /// raise may happen under.
    pub fn enter(&mut self, g: Option<&Generator>, live: bool) -> Option<GenMaxLevelArgs> {
        self.error = None;
        match self.next(g, live) {
            Ok(Next::Send(args)) => {
                *self = Self::default();
                Some(args)
            }
            Ok(Next::Ask(c)) => {
                self.confirm = Some(c);
                None
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    fn next(&self, g: Option<&Generator>, live: bool) -> Result<Next, String> {
        let g = g.ok_or("not connected to a daemon")?;
        let now = g.max_level;
        if let Some(c) = &self.confirm {
            if c.typed.trim().is_empty() {
                return Err(format!(
                    "type the new level again, or Esc to keep {}",
                    dbfs(now.0)
                ));
            }
            let again = level(&c.typed)?;
            if again != c.to {
                return Err(format!(
                    "{} is not {}: type the new level again, or Esc to keep {}",
                    dbfs(again.0),
                    dbfs(c.to.0),
                    dbfs(now.0)
                ));
            }
            if live {
                return Err(RAISE_WHILE_LIVE.into());
            }
            return Ok(Next::Send(GenMaxLevelArgs {
                max_level: c.to,
                confirm: Some(again),
            }));
        }
        if self.text.trim().is_empty() {
            return Err("type the new max level in dBFS (e.g. -40), then Enter".into());
        }
        let to = level(&self.text)?;
        if to == now {
            return Err(format!("already {}", dbfs(to.0)));
        }
        if to.0 < now.0 {
            return Ok(Next::Send(GenMaxLevelArgs {
                max_level: to,
                confirm: None,
            }));
        }
        if live {
            return Err(RAISE_WHILE_LIVE.into());
        }
        Ok(Next::Ask(RaiseConfirm {
            from: now,
            to,
            typed: String::new(),
        }))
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
            Some(c) => c.typed.pop(),
            None => self.text.pop(),
        };
    }
}

/// What an Enter leads to.
enum Next {
    Send(GenMaxLevelArgs),
    Ask(RaiseConfirm),
}
