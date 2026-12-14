//! How a foreground run (`sweep run`, `ir capture`, `dynamics run`) is started: by Enter,
//! or at once with `--now`.

use tokio::sync::mpsc;

use super::gen_::{Input, input};
use crate::CliError;
use crate::watch::RawTerm;

/// What starts the run and what may end it before it starts.
pub(crate) enum Fire {
    /// Enter plays; Esc, `q` or end of input cancels.
    Keys(Option<RawTerm>, mpsc::UnboundedReceiver<Input>),
    /// Plays right after arming; no keys are read and end of input stops nothing, so only
    /// Ctrl-C, SIGTERM, a stop from another client or a lost lease end it.
    Now,
}

impl Fire {
    /// `--now` or the keys of [`input`].
    pub(crate) fn new(now: bool) -> Result<Self, CliError> {
        if now {
            return Ok(Self::Now);
        }
        let (term, rx) = input()?;
        Ok(Self::Keys(term, rx))
    }

    /// Lines are redrawn for a raw terminal.
    pub(crate) fn raw(&self) -> bool {
        matches!(self, Self::Keys(Some(_), _))
    }

    /// Plays at once, with no Enter.
    pub(crate) fn now(&self) -> bool {
        matches!(self, Self::Now)
    }

    /// The next key; with [`Fire::Now`] never, so a `select!` arm on it never fires.
    pub(crate) async fn next(&mut self) -> Option<Input> {
        match self {
            Self::Keys(_, rx) => rx.recv().await,
            Self::Now => std::future::pending().await,
        }
    }

    /// The armed line's second line, saying which keys play and cancel; none with `--now`.
    pub(crate) fn armed_keys(&self, what: &str) -> String {
        match self {
            Self::Keys(..) => format!("\nEnter: play {what}   Esc, q, Ctrl-C: cancel"),
            Self::Now => String::new(),
        }
    }

    /// What stops a playing run, for the playing line.
    pub(crate) fn stops(&self) -> &'static str {
        match self {
            Self::Keys(..) => "Esc stops",
            Self::Now => "Ctrl-C or `ac2 gen stop` stops",
        }
    }
}
