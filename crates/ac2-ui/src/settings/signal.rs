//! The stimulus rows of the Audio I/O page (the signal's, then this app's stop and level):
//! which row has the focus and the value being typed.

use ac2_scene::stim_rows::StimRow;
use ac2_scene::stimulus::{SignalKind, SignalRow};

use super::{Page, Settings};

/// The stimulus signal rows of the Audio I/O page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignalRows {
    /// The focused signal row; `None`: the focus is elsewhere on the page.
    pub focus: Option<SignalRow>,
    /// The focused row of this app's stimulus settings after the signal rows.
    pub app: Option<StimRow>,
    /// The value being typed; empty shows the one set.
    pub text: String,
    pub error: Option<String>,
}

/// A stimulus row of the page, in page order: [`StimFocus::rows`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StimFocus {
    Signal(SignalRow),
    App(StimRow),
}

impl StimFocus {
    /// The rows with `kind` the default signal, top to bottom.
    pub fn rows(kind: SignalKind) -> Vec<StimFocus> {
        SignalRow::shown(kind)
            .into_iter()
            .map(StimFocus::Signal)
            .chain(StimRow::ALL.map(StimFocus::App))
            .collect()
    }
}

impl SignalRows {
    pub(super) fn leave(&mut self) {
        *self = Self::default();
    }

    /// The focused stimulus row, if one is.
    pub fn at(&self) -> Option<StimFocus> {
        self.focus
            .map(StimFocus::Signal)
            .or(self.app.map(StimFocus::App))
    }

    /// Focuses `row`, dropping what was typed on another.
    pub fn set(&mut self, row: StimFocus) {
        self.leave();
        match row {
            StimFocus::Signal(r) => self.focus = Some(r),
            StimFocus::App(r) => self.app = Some(r),
        }
    }

    /// The focused row takes typed text.
    pub fn typed(&self) -> bool {
        self.focus.is_some_and(SignalRow::typed) || self.app == Some(StimRow::Level)
    }

    /// Enter on a typed signal row: the value `read` takes from the text typed, or the
    /// reason it is refused.
    pub fn enter<T>(&mut self, read: impl FnOnce(&str) -> Result<T, String>) -> Option<T> {
        match read(&self.text) {
            Ok(v) => {
                *self = Self {
                    focus: self.focus,
                    app: self.app,
                    ..Self::default()
                };
                Some(v)
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }
}

impl Settings {
    /// Shows the Audio I/O page focused on a stimulus signal row.
    pub fn focus_signal(&mut self, row: SignalRow) {
        self.show(Page::AudioIo);
        self.focus_want = None;
        self.leave_max();
        self.stream.finish_edit();
        self.stream.detect_cancel();
        self.signal.set(StimFocus::Signal(row));
    }

    /// Shows the Audio I/O page focused on a row of this app's stimulus settings.
    pub fn focus_stim(&mut self, row: StimRow) {
        self.focus_signal(SignalRow::Signal);
        self.signal.set(StimFocus::App(row));
    }
}
