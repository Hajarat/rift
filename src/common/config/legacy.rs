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

/// What reading a config file met: the removed names it translated, and the parts an edit must
/// write back as the file had them.
#[derive(Default, Debug)]
pub(super) struct Written {
    /// Each removed name or setting translated, in reading order.
    pub(super) translated: Vec<Translated>,
    /// Each workspace rule, in order.
    pub(super) rules: Vec<toml::Value>,
    /// `settings.layout.mode`.
    pub(super) mode: Option<toml::Value>,
    /// `[settings.layout.traditional]`, which the source does not hold.
    pub(super) traditional: Option<toml::Value>,
}

thread_local! {
    static LOG: RefCell<Option<Written>> = const { RefCell::new(None) };
}

/// Notes what reading a config file met; elsewhere nothing is kept.
fn record(note: impl FnOnce(&mut Written)) { LOG.with(|log| log.borrow_mut().as_mut().map(note)); }

/// Whether a config file is being read: its values are TOML, and are noted as written.
fn reading_file() -> bool { LOG.with(|log| log.borrow().is_some()) }

/// Reads `T`, noting what a config file wrote for it.
fn from_written<'de, T: serde::de::DeserializeOwned, D: Deserializer<'de>>(
    deserializer: D,
    note: impl FnOnce(&mut Written, toml::Value),
) -> Result<T, D::Error> {
    if !reading_file() {
        return T::deserialize(deserializer);
    }
    let written = toml::Value::deserialize(deserializer)?;
    let value = T::deserialize(written.clone()).map_err(serde::de::Error::custom)?;
    record(|log| note(log, written));
    Ok(value)
}

/// Records a translation while a config file is read. Anywhere else (Settings' source over IPC,
/// a replayed runtime config) a removed name the source would not write back is refused, so
/// it never reaches a config as something else.
fn note<E: serde::de::Error>(translated: Translated) -> Result<(), E> {
    LOG.with(|log| match log.borrow_mut().as_mut() {
        Some(log) => {
            log.translated.push(translated);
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

/// Runs `read` and returns what it met.
pub(super) fn recording<T>(read: impl FnOnce() -> T) -> (T, Written) {
    let outer = LOG.with(|log| log.replace(Some(Written::default())));
    let value = read();
    let written = LOG.with(|log| log.replace(outer)).unwrap_or_default();
    (value, written)
}

/// The removed layout a written layout value names (`"stack"`, `{ stack = {} }`, …).
pub(super) fn removed_name(written: &toml::Value) -> Option<String> {
    let layout = ConfigLayout::deserialize(written.clone())
        .ok()
        .filter(|layout| layout.removed())?;
    toml::Value::try_from(layout).ok()?.as_str().map(str::to_owned)
}

/// A written rule's workspace and layout, either spelling.
pub(super) fn rule_parts(rule: &toml::Value) -> (Option<&toml::Value>, Option<&toml::Value>) {
    match rule {
        toml::Value::Array(fields) => (fields.first(), fields.get(1)),
        rule => (rule.get("workspace"), rule.get("layout")),
    }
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
    /// A name the cut removed: traditional, stack, or floating as a layout.
    fn removed(self) -> bool {
        matches!(
            self,
            ConfigLayout::Traditional | ConfigLayout::Stack | ConfigLayout::Floating
        )
    }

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
/// RON. A `floating` key of its own is not a setting. The removed traditional layout's table
/// keeps its old checks (its own keys and the shared ones), then is ignored.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LayoutWire {
    #[serde(flatten)]
    base: BaseLayoutSettings,
    #[serde(default, deserialize_with = "written_mode")]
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

/// `settings.layout.mode`, noted as written.
fn written_mode<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ConfigLayout, D::Error> {
    from_written(deserializer, |log, written| log.mode = Some(written))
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
    let _: TraditionalLayoutSettings =
        from_written(deserializer, |log, written| log.traditional = Some(written))?;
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
struct RuleFields {
    workspace: WorkspaceSelector,
    #[serde(default)]
    layout: Option<ConfigLayout>,
    #[serde(default)]
    #[serde_as(as = "Option<serde_with::OneOrMany<_>>")]
    display: Option<Vec<String>>,
    #[serde(default)]
    floating: Option<bool>,
}

/// A workspace rule, noted as written.
pub(super) struct ConfigRule(RuleFields);

impl<'de> Deserialize<'de> for ConfigRule {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        from_written(deserializer, |log, written| log.rules.push(written)).map(ConfigRule)
    }
}

impl TryFrom<ConfigRule> for WorkspaceLayoutRule {
    type Error = serde::de::value::Error;

    fn try_from(ConfigRule(rule): ConfigRule) -> Result<Self, Self::Error> {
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
/// `after`) keeps the removed layout names of the parts the edit leaves alone, as `written` (the
/// config before the edit) has them: each rule the edit pairs with itself unchanged,
/// `settings.layout.mode` while the mode is unchanged, and the traditional table.
pub(super) fn keep_removed_names(
    written: &Written,
    before: Option<&toml::Value>,
    after: &toml::Value,
    value: &mut toml_edit::Value,
) {
    let Some(value) = value.as_inline_table_mut() else {
        return;
    };
    let as_value =
        |written: &toml::Value| written.serialize(toml_edit::ser::ValueSerializer::new()).ok();
    let list = |table: Option<&toml::Value>, key: &str| {
        table?.get(key).and_then(toml::Value::as_array).cloned()
    };
    if let (Some(old), Some(new), Some(slots)) = (
        list(before, "workspace_rules"),
        list(Some(after), "workspace_rules"),
        value.get_mut("workspace_rules").and_then(toml_edit::Value::as_array_mut),
    ) {
        let names = [
            list(before, "workspace_names"),
            list(Some(after), "workspace_names"),
        ];
        let paired = super::document::pair_rules(&old, &new, names);
        for (index, paired) in paired.into_iter().enumerate() {
            if let Some(old_index) = paired.filter(|&old_index| old[old_index] == new[index])
                && let Some(rule) = written.rules.get(old_index)
                && rule_parts(rule).1.and_then(removed_name).is_some()
                && let Some(table) = as_value(&rule_table(rule))
                && let Some(slot) = slots.get_mut(index)
            {
                let decor = slot.decor().clone();
                *slot = table;
                *slot.decor_mut() = decor;
            }
        }
    }
    let mode = |table: Option<&toml::Value>| table?.get("layout")?.get("mode").cloned();
    if let Some(written_mode) = written.mode.as_ref().filter(|mode| removed_name(mode).is_some())
        && before.is_some()
        && mode(before) == mode(Some(after))
        && let Some(layout) =
            value.get_mut("layout").and_then(toml_edit::Value::as_inline_table_mut)
        && let Some(written_mode) = as_value(written_mode)
    {
        layout.insert("mode", written_mode);
    }
    // The ignored traditional table is not in the source: it stays as the file had it.
    if let Some(traditional) = written.traditional.as_ref().and_then(as_value)
        && let Some(layout) =
            value.get_mut("layout").and_then(toml_edit::Value::as_inline_table_mut)
    {
        layout.insert("traditional", traditional);
    }
}

/// A written rule as a table: a positional rule's fields by name.
fn rule_table(rule: &toml::Value) -> toml::Value {
    match rule {
        toml::Value::Array(fields) => toml::Value::Table(
            ["workspace", "layout", "display", "floating"]
                .into_iter()
                .zip(fields)
                .map(|(name, field)| (name.to_owned(), field.clone()))
                .collect(),
        ),
        rule => rule.clone(),
    }
}
