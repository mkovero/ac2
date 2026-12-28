//! The Recording page: the record toggle's limits (this app's) and where the rig records.

use ac2_proto::model::{Recordings, ServerInfo};
use ac2_scene::recording::{SIZE_LIMIT_HINT, size_limit_row, typed_size_limit};

/// A line of the Recording page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingRow {
    Limit,
    Size,
    Folder,
}

impl RecordingRow {
    /// Top to bottom.
    pub const ALL: [RecordingRow; 3] = [
        RecordingRow::Limit,
        RecordingRow::Size,
        RecordingRow::Folder,
    ];

    pub fn title(self) -> &'static str {
        match self {
            RecordingRow::Limit => "Record limit",
            RecordingRow::Size => "Size limit",
            RecordingRow::Folder => "Folder",
        }
    }

    /// The hint line under the row, where it has one.
    pub fn hint(self) -> Option<&'static str> {
        (self == RecordingRow::Size).then_some(SIZE_LIMIT_HINT)
    }

    /// The row takes typed text.
    pub fn typed(self) -> bool {
        self != RecordingRow::Folder
    }
}

/// A limit typed on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingSet {
    Minutes(u32),
    /// `None`: no size limit.
    Bytes(Option<u64>),
}

/// The Recording page.
#[derive(Clone, Debug, PartialEq)]
pub struct RecordingPage {
    pub focus: RecordingRow,
    /// The limit being typed; empty shows the one in force.
    pub text: String,
    pub error: Option<String>,
}

impl Default for RecordingPage {
    fn default() -> Self {
        Self {
            focus: RecordingRow::Limit,
            text: String::new(),
            error: None,
        }
    }
}

impl RecordingPage {
    /// Enter on a limit: the new limit, or why not.
    pub fn enter(&mut self) -> Option<RecordingSet> {
        self.error = None;
        let read = match self.focus {
            RecordingRow::Limit => minutes(&self.text).map(RecordingSet::Minutes),
            RecordingRow::Size => typed_size_limit(&self.text).map(RecordingSet::Bytes),
            RecordingRow::Folder => return None,
        };
        match read {
            Ok(set) => {
                self.text.clear();
                Some(set)
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    /// What the focused row shows while a limit is typed.
    pub fn typing_text(&self) -> Option<String> {
        if self.text.is_empty() {
            return None;
        }
        match self.focus {
            RecordingRow::Limit => Some(format!("{}▏ min", self.text)),
            RecordingRow::Size => Some(format!("{}▏", self.text)),
            RecordingRow::Folder => None,
        }
    }

    /// ↑/↓, wrapping.
    pub fn move_focus(&mut self, d: i32) {
        let rows = RecordingRow::ALL;
        let i = rows.iter().position(|r| *r == self.focus).unwrap_or(0) as i32;
        *self = Self {
            focus: rows[(i + d).rem_euclid(rows.len() as i32) as usize],
            ..Self::default()
        };
    }
}

fn minutes(text: &str) -> Result<u32, String> {
    let t = text.trim().to_ascii_lowercase();
    let range = crate::prefs::RECORD_LIMIT_MIN;
    t.strip_suffix("min")
        .unwrap_or(&t)
        .trim()
        .parse()
        .ok()
        .filter(|m| range.contains(m))
        .ok_or_else(|| format!("type whole minutes, {} … {}", range.start(), range.end()))
}

/// The Recording page's lines and their values.
pub fn recording_rows(
    limit_min: u32,
    max_bytes: Option<u64>,
    server: Option<&ServerInfo>,
) -> Vec<(RecordingRow, String)> {
    let folder = match server {
        None => "asking the daemon…".to_owned(),
        Some(s) => match &s.recordings {
            Recordings::Dir { dir } => format!("{dir} (ac2d --recordings)"),
            Recordings::Kept => "on the rig's host".to_owned(),
            Recordings::Off => "this daemon does not record".to_owned(),
        },
    };
    vec![
        (
            RecordingRow::Limit,
            format!("the record toggle stops by itself after {limit_min} min"),
        ),
        (RecordingRow::Size, size_limit_row(max_bytes)),
        (RecordingRow::Folder, folder),
    ]
}
