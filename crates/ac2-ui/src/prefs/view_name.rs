//! A pane's view as `ui.toml` names it.
//!
//! `ui.toml` is the operator's own file and may be edited by hand: a view name this build
//! has no view of (misspelt, or one no longer offered) costs that one pane its view, which
//! falls back to its kind's default with a logged note, and never the rest of the layout.
//! This is robustness to a hand-edited file, not a reader of an older format: the name is
//! not mapped to anything, only dropped.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A view name: one of `T`'s, or the text of one that is none of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ViewName<T> {
    Known(T),
    Unknown(String),
}

impl<T: Copy> ViewName<T> {
    /// The view, or `default` (the pane kind's) with a note naming the pane and the field.
    pub(super) fn view(&self, default: T, pane: u32, field: &str) -> T {
        match self {
            Self::Known(v) => *v,
            Self::Unknown(name) => {
                tracing::warn!(
                    "ui.toml: pane {pane}: {field} {name} is no view of this build: the default view"
                );
                default
            }
        }
    }
}

impl<T: Default> Default for ViewName<T> {
    fn default() -> Self {
        Self::Known(T::default())
    }
}

impl<T: Serialize> Serialize for ViewName<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Known(v) => v.serialize(s),
            // Never written: a pane's file entry is made from a view the app holds.
            Self::Unknown(name) => name.serialize(s),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ViewName<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = toml::Value::deserialize(d)?;
        Ok(match T::deserialize(v.clone()) {
            Ok(t) => Self::Known(t),
            Err(_) => Self::Unknown(v.to_string()),
        })
    }
}
