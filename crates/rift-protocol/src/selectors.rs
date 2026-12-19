// Modified in the Hajarat/rift fork, December 2026: the next display.
use serde::{Deserialize, Serialize};

use crate::Direction;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkspaceSelector {
    Index(usize),
    Name(String),
}

#[derive(
    Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, rift_config_derive::ConfigEnum,
)]
#[serde(rename_all = "snake_case")]
pub enum RestoreScope {
    Workspace,
    Space,
    /// The current Space of every connected display.
    Displays,
}

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    PartialEq,
    Serialize,
    Deserialize,
    rift_config_derive::ConfigEnum,
)]
#[serde(rename_all = "snake_case")]
pub enum RestoreSource {
    #[default]
    SavedActiveSpace,
    CurrentSpace,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DisplaySelector {
    Direction(Direction),
    Index(usize),
    /// The display after the current one in physical order, wrapping. Tried before
    /// `Uuid`, which would otherwise take the word as an identifier.
    #[serde(with = "next_display")]
    Next,
    Uuid(String),
}

/// An untagged unit variant is written as null, which TOML cannot hold.
mod next_display {
    use serde::{Deserialize, Deserializer, Serializer};

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Word {
        Next,
    }

    pub(super) fn serialize<S: Serializer>(serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str("next")
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
        Word::deserialize(deserializer).map(|Word::Next| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_is_a_word_and_anything_else_is_still_a_uuid() {
        let uuid = "37D8832A-2D66-02CA-B9F7-8F30A301B230";
        for (text, selector) in [
            ("\"next\"", DisplaySelector::Next),
            ("\"left\"", DisplaySelector::Direction(Direction::Left)),
            ("1", DisplaySelector::Index(1)),
            (&format!("\"{uuid}\""), DisplaySelector::Uuid(uuid.into())),
            ("\"next-door\"", DisplaySelector::Uuid("next-door".into())),
        ] {
            assert_eq!(serde_json::from_str::<DisplaySelector>(text).unwrap(), selector);
            assert_eq!(serde_json::to_string(&selector).unwrap(), text);
        }
    }
}
