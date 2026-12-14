// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.

//! Layout names and settings the three-layout cut removed, read wherever a config holds them,
//! positional containers included: traditional and stack read as bsp, floating becomes the
//! workspace flag, and the removed layouts' settings are ignored.
use std::cell::RefCell;

use serde::{Deserialize, Deserializer};

use super::{LayoutMode, WorkspaceLayoutRule, WorkspaceSelector};

/// One removed name or setting that reading a config translated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Translated {
    /// `settings.layout.mode` named traditional or stack.
    Mode,
    /// `settings.layout.mode = "floating"`: every workspace floats unless its rule says not.
    FloatingDefault,
    /// A workspace rule named traditional or stack.
    Rule,
    /// A workspace rule's `layout = "floating"`.
    FloatingRule,
    /// `[settings.layout.traditional]`.
    Traditional,
    /// `settings.layout.stack.window_insertion_point`.
    InsertionPoint,
}

impl Translated {
    pub(super) const ALL: [Translated; 6] = [
        Translated::Mode,
        Translated::FloatingDefault,
        Translated::Rule,
        Translated::FloatingRule,
        Translated::Traditional,
        Translated::InsertionPoint,
    ];

    /// The warning for a translation the config text cannot place on a line.
    pub(super) fn warning(self) -> &'static str {
        match self {
            Translated::Mode => "settings.layout.mode names a removed layout; it uses \"bsp\"",
            Translated::FloatingDefault => {
                "settings.layout.mode = \"floating\" is now a workspace flag; using \"bsp\" with every workspace floating unless its rule sets floating = false"
            }
            Translated::Rule => "a workspace rule names a removed layout; it uses \"bsp\"",
            Translated::FloatingRule => {
                "a workspace rule's layout = \"floating\" is now floating = true, unless the rule sets floating"
            }
            Translated::Traditional => {
                "settings.layout.traditional belongs to the removed traditional layout and is ignored"
            }
            Translated::InsertionPoint => {
                "settings.layout.stack.window_insertion_point belonged to the removed stack layout and is ignored"
            }
        }
    }
}

thread_local! {
    static LOG: RefCell<Option<Vec<Translated>>> = const { RefCell::new(None) };
}

fn note(translated: Translated) {
    LOG.with(|log| {
        if let Some(log) = log.borrow_mut().as_mut() {
            log.push(translated);
        }
    });
}

/// Runs `read` and returns what it translated, in reading order.
pub(super) fn recording<T>(read: impl FnOnce() -> T) -> (T, Vec<Translated>) {
    let outer = LOG.with(|log| log.replace(Some(Vec::new())));
    let value = read();
    let translated = LOG.with(|log| log.replace(outer)).unwrap_or_default();
    (value, translated)
}

/// A layout name as a config may write it.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ConfigLayout {
    Bsp,
    MasterStack,
    Scrolling,
    Traditional,
    Stack,
    Floating,
}

impl ConfigLayout {
    /// The layout it reads as, or None for floating.
    fn layout(self, removed: Translated) -> Option<LayoutMode> {
        Some(match self {
            ConfigLayout::Bsp => LayoutMode::Bsp,
            ConfigLayout::MasterStack => LayoutMode::MasterStack,
            ConfigLayout::Scrolling => LayoutMode::Scrolling,
            ConfigLayout::Traditional | ConfigLayout::Stack => {
                note(removed);
                LayoutMode::Bsp
            }
            ConfigLayout::Floating => return None,
        })
    }
}

/// `settings.layout.mode`.
pub(super) fn mode<'de, D: Deserializer<'de>>(deserializer: D) -> Result<LayoutMode, D::Error> {
    Ok(ConfigLayout::deserialize(deserializer)?
        .layout(Translated::Mode)
        .unwrap_or_else(|| {
            note(Translated::FloatingDefault);
            LayoutMode::Bsp
        }))
}

/// A setting only a removed layout read: any value is accepted and ignored.
fn ignored<'de, D: Deserializer<'de>>(
    deserializer: D,
    setting: Translated,
) -> Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer)?;
    note(setting);
    Ok(())
}

pub(super) fn traditional<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    ignored(deserializer, Translated::Traditional)
}

pub(super) fn insertion_point<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    ignored(deserializer, Translated::InsertionPoint)
}

/// A workspace rule as a config writes it, in the order a positional rule uses.
#[serde_with::serde_as]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ConfigRule {
    workspace: WorkspaceSelector,
    #[serde(default)]
    layout: Option<ConfigLayout>,
    #[serde(default)]
    #[serde_as(as = "Option<serde_with::OneOrMany<_>>")]
    display: Option<Vec<String>>,
    #[serde(default)]
    floating: Option<bool>,
}

impl From<ConfigRule> for WorkspaceLayoutRule {
    fn from(rule: ConfigRule) -> Self {
        let (layout, floating) = match rule.layout {
            Some(written) => match written.layout(Translated::Rule) {
                Some(layout) => (Some(layout), rule.floating),
                None => {
                    note(Translated::FloatingRule);
                    (None, rule.floating.or(Some(true)))
                }
            },
            None => (None, rule.floating),
        };
        WorkspaceLayoutRule {
            workspace: rule.workspace,
            layout,
            display: rule.display,
            floating,
        }
    }
}
