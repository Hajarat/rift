// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.

//! Layout names and settings the three-layout cut removed, read wherever a config holds them,
//! positional containers included: traditional and stack read as bsp, floating becomes the
//! workspace flag, and the removed layouts' settings are ignored.
use std::cell::RefCell;

use serde::{Deserialize, Deserializer, Serialize};

use super::{
    BaseLayoutSettings, BspLayoutSettings, GapSettings, LayoutMode, LayoutSettings,
    MasterStackSettings, ScrollingLayoutSettings, StackSettings, WorkspaceLayoutRule,
    WorkspaceSelector,
};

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
    /// Whether the name is a layout's, not a removed layout's own setting.
    pub(super) fn names_layout(self) -> bool {
        !matches!(self, Translated::Traditional | Translated::InsertionPoint)
    }

    /// Whether the editable source writes the name back as it was read: the floating default
    /// and the removed layouts' own settings.
    fn kept(self) -> bool { self == Translated::FloatingDefault || !self.names_layout() }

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

/// Records a translation while a config file is read. Anywhere else (Settings' source over IPC,
/// a replayed runtime config) a removed name the source would not write back is refused, so
/// it never reaches a config as something else.
fn note<E: serde::de::Error>(translated: Translated) -> Result<(), E> {
    LOG.with(|log| match log.borrow_mut().as_mut() {
        Some(log) => {
            log.push(translated);
            Ok(())
        }
        None if translated.kept() => Ok(()),
        None => Err(E::custom(refusal(if translated == Translated::Mode {
            "settings.layout.mode"
        } else {
            "a workspace rule's layout"
        }))),
    })
}

/// What reading or setting a removed layout name says: `what` is the key that names it.
pub(super) fn refusal(what: &str) -> String {
    format!(
        "{what} names a removed layout. The layouts are bsp, master_stack and scrolling; \
         floating is a workspace flag (floating = true)"
    )
}

/// Runs `read` and returns what it translated, in reading order.
pub(super) fn recording<T>(read: impl FnOnce() -> T) -> (T, Vec<Translated>) {
    let outer = LOG.with(|log| log.replace(Some(Vec::new())));
    let value = read();
    let translated = LOG.with(|log| log.replace(outer)).unwrap_or_default();
    (value, translated)
}

/// A layout name as a config may write it.
#[derive(Clone, Copy, Serialize, Deserialize)]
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
    fn layout<E: serde::de::Error>(self, removed: Translated) -> Result<Option<LayoutMode>, E> {
        Ok(Some(match self {
            ConfigLayout::Bsp => LayoutMode::Bsp,
            ConfigLayout::MasterStack => LayoutMode::MasterStack,
            ConfigLayout::Scrolling => LayoutMode::Scrolling,
            ConfigLayout::Traditional | ConfigLayout::Stack => {
                note(removed)?;
                LayoutMode::Bsp
            }
            ConfigLayout::Floating => return Ok(None),
        }))
    }
}

impl Default for ConfigLayout {
    fn default() -> Self { LayoutMode::default().into() }
}

impl From<LayoutMode> for ConfigLayout {
    fn from(layout: LayoutMode) -> Self {
        match layout {
            LayoutMode::Bsp => ConfigLayout::Bsp,
            LayoutMode::MasterStack => ConfigLayout::MasterStack,
            LayoutMode::Scrolling => ConfigLayout::Scrolling,
        }
    }
}

/// `[settings.layout]` as a config writes it. An old `mode = "floating"` reads as bsp with
/// every workspace floating, and writes back as `mode = "floating"` while the layout stays bsp,
/// so a config that holds it keeps it through any edit and through the runtime config's JSON and
/// RON. A `floating` key of its own is not a setting. The removed traditional layout's table is
/// keeps its old checks (its own keys and the shared ones), then is ignored.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LayoutWire {
    #[serde(flatten)]
    base: BaseLayoutSettings,
    #[serde(default)]
    mode: ConfigLayout,
    #[serde(default)]
    exit_fullscreen_on_move_focus: bool,
    #[serde(default, deserialize_with = "traditional", skip_serializing)]
    traditional: (),
    #[serde(default)]
    bsp: BspLayoutSettings,
    #[serde(default)]
    stack: StackSettings,
    #[serde(default)]
    master_stack: MasterStackSettings,
    #[serde(default)]
    gaps: GapSettings,
    #[serde(default)]
    scrolling: ScrollingLayoutSettings,
}

impl TryFrom<LayoutWire> for LayoutSettings {
    type Error = serde::de::value::Error;

    fn try_from(wire: LayoutWire) -> Result<Self, Self::Error> {
        let mode = wire.mode.layout(Translated::Mode)?;
        if mode.is_none() {
            note(Translated::FloatingDefault)?;
        }
        Ok(LayoutSettings {
            base: wire.base,
            mode: mode.unwrap_or(LayoutMode::Bsp),
            exit_fullscreen_on_move_focus: wire.exit_fullscreen_on_move_focus,
            floating: mode.is_none(),
            bsp: wire.bsp,
            stack: wire.stack,
            master_stack: wire.master_stack,
            gaps: wire.gaps,
            scrolling: wire.scrolling,
        })
    }
}

impl From<LayoutSettings> for LayoutWire {
    fn from(settings: LayoutSettings) -> Self {
        LayoutWire {
            base: settings.base,
            mode: if settings.floating && settings.mode == LayoutMode::Bsp {
                ConfigLayout::Floating
            } else {
                settings.mode.into()
            },
            exit_fullscreen_on_move_focus: settings.exit_fullscreen_on_move_focus,
            traditional: (),
            bsp: settings.bsp,
            stack: settings.stack,
            master_stack: settings.master_stack,
            gaps: settings.gaps,
            scrolling: settings.scrolling,
        }
    }
}

/// The removed traditional layout's table, so a config that names it still has its values
/// checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TraditionalLayoutSettings {
    #[serde(flatten)]
    _base: BaseLayoutSettings,
    #[serde(default, rename = "equalize_nodes")]
    _equalize_nodes: bool,
}

fn traditional<'de, D: Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    TraditionalLayoutSettings::deserialize(deserializer)?;
    note(Translated::Traditional)
}

/// `settings.layout.stack`'s shared settings, which only the removed stack layout read.
pub(super) fn stack_base<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BaseLayoutSettings, D::Error> {
    let base = BaseLayoutSettings::deserialize(deserializer)?;
    if base.window_insertion_point.is_some() {
        note(Translated::InsertionPoint)?;
    }
    Ok(base)
}

/// A workspace rule as a config writes it, in the order a positional rule uses. Its errors
/// name the type it reads into.
#[serde_with::serde_as]
#[derive(Deserialize)]
#[serde(deny_unknown_fields, expecting = "struct WorkspaceLayoutRule")]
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

impl TryFrom<ConfigRule> for WorkspaceLayoutRule {
    type Error = serde::de::value::Error;

    fn try_from(rule: ConfigRule) -> Result<Self, Self::Error> {
        let (layout, floating) = match rule.layout {
            Some(written) => match written.layout(Translated::Rule)? {
                Some(layout) => (Some(layout), rule.floating),
                None => {
                    note(Translated::FloatingRule)?;
                    (None, rule.floating.or(Some(true)))
                }
            },
            None => (None, rule.floating),
        };
        Ok(WorkspaceLayoutRule {
            workspace: rule.workspace,
            layout,
            display: rule.display,
            floating,
        })
    }
}

/// A positional container that an edit writes again as a table (`value`, from the edited
/// `after`) keeps the removed layout names of the parts the edit leaves alone: each rule read
/// the same as before, and `settings.layout.mode` when the layout settings are unchanged.
pub(super) fn keep_removed_names(
    old: &toml_edit::Value,
    before: Option<&toml::Value>,
    after: &toml::Value,
    value: &mut toml_edit::Value,
) {
    let Some(raw) = toml::from_str::<toml::Table>(&format!("v = {old}"))
        .ok()
        .and_then(|mut table| table.remove("v"))
    else {
        return;
    };
    let Some(value) = value.as_inline_table_mut() else {
        return;
    };
    // Rules written with a removed name: what each reads as, and the rule as written, as a table.
    let mut written: Vec<(toml::Value, toml::Value)> = Vec::new();
    let mut layout_mode = None;
    let mut walk = vec![&raw];
    while let Some(node) = walk.pop() {
        match node {
            toml::Value::Array(items) => {
                for item in items {
                    if let Some(rule) = written_rule(item) {
                        written.push(rule);
                    } else {
                        walk.push(item);
                    }
                }
            }
            toml::Value::Table(table) => {
                if let Some(mode) = table.get("mode").filter(|mode| {
                    ConfigLayout::deserialize((*mode).clone()).is_ok_and(|mode| {
                        !matches!(
                            mode,
                            ConfigLayout::Bsp | ConfigLayout::MasterStack | ConfigLayout::Scrolling
                        )
                    })
                }) {
                    layout_mode = Some(mode.clone());
                }
                walk.extend(table.values());
            }
            _ => {}
        }
    }
    let as_value =
        |value: &toml::Value| value.serialize(toml_edit::ser::ValueSerializer::new()).ok();
    if let (Some(rules), Some(new_rules)) = (
        after.get("workspace_rules").and_then(toml::Value::as_array),
        value.get_mut("workspace_rules").and_then(toml_edit::Value::as_array_mut),
    ) {
        for (index, rule) in rules.iter().enumerate() {
            if let Some(at) = written.iter().position(|(read, _)| read == rule)
                && let Some(table) = as_value(&written.remove(at).1)
                && let Some(slot) = new_rules.get_mut(index)
            {
                let decor = slot.decor().clone();
                *slot = table;
                *slot.decor_mut() = decor;
            }
        }
    }
    if let Some(mode) = layout_mode
        && before.and_then(|before| before.get("layout")) == after.get("layout")
        && let Some(layout) =
            value.get_mut("layout").and_then(toml_edit::Value::as_inline_table_mut)
        && let Some(mode) = as_value(&mode)
    {
        layout.insert("mode", mode);
    }
}

/// A rule written with a removed layout name: what it reads as, and the rule as a table.
fn written_rule(item: &toml::Value) -> Option<(toml::Value, toml::Value)> {
    let (rule, _) = recording(|| ConfigRule::deserialize(item.clone()));
    let rule = rule.ok()?;
    if !matches!(
        rule.layout,
        Some(ConfigLayout::Traditional | ConfigLayout::Stack | ConfigLayout::Floating)
    ) {
        return None;
    }
    let (read, _) = recording(|| WorkspaceLayoutRule::try_from(rule));
    let read = toml::Value::try_from(read.ok()?).ok()?;
    let table = match item {
        toml::Value::Array(fields) => toml::Value::Table(
            ["workspace", "layout", "display", "floating"]
                .into_iter()
                .zip(fields)
                .map(|(name, field)| (name.to_owned(), field.clone()))
                .collect(),
        ),
        table => table.clone(),
    };
    Some((read, table))
}
