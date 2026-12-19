// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling),
// a workspace floating flag, press_keys validation and [mouse_buttons].
use std::path::Path;
use std::str::FromStr;

use anyhow::bail;
use serde::Deserialize;

use super::legacy::{self, Translated};
use super::*;
use crate::actor::wm_controller::{WmCmd, WmCommand};
use crate::common::collections::HashSet;
use crate::sys::hotkey::Hotkey;

impl Config {
    pub fn read(path: &Path) -> anyhow::Result<Config> {
        let buf = std::fs::read_to_string(path)?;
        let config = Self::parse(&buf)?;
        for warning in removed_layout_warnings(&buf) {
            tracing::warn!("{}: {warning}", path.display());
        }
        Ok(config)
    }

    pub fn default() -> Config { Self::parse(include_str!("../../../rift.default.toml")).unwrap() }

    pub(crate) fn parse_validated(text: &str) -> anyhow::Result<Self> {
        let config = Self::parse(text)?;
        // Parsing already checks each binding against the complete set of modes.
        let issues = config.settings_issues();
        anyhow::ensure!(issues.is_empty(), "{}", issues.join("; "));
        Ok(config)
    }

    fn settings_issues(&self) -> Vec<String> {
        let mut issues = self.settings.validate();
        issues.extend(self.virtual_workspaces.validate());
        issues
    }

    /// Validates the entire configuration and returns a list of issues found.
    pub fn validate(&self) -> Vec<String> {
        let mut issues = self.settings_issues();
        let mode_names: HashSet<_> =
            self.binding_mode_specs.iter().map(|(name, _)| name.as_str()).collect();
        if mode_names.len() != self.binding_mode_specs.len() {
            issues.push("Binding mode names must be unique".to_string());
        }
        if self.binding_mode_specs.first().map(|(name, _)| name.as_str()) != Some("default") {
            issues.push("The default binding mode must be the first mode".to_string());
        }
        for (mode, bindings) in &self.binding_mode_specs {
            for (key, command) in bindings {
                if let Err(error) = validate_binding_command(command, key, mode, &mode_names) {
                    issues.push(error.to_string());
                }
            }
        }
        for (button, binding) in &self.mouse_buttons {
            if let Err(error) = validate_mouse_button(button, binding, &mode_names) {
                issues.push(error.to_string());
            }
        }

        issues
    }

    fn normalize_hotkey_string(key: &str) -> String {
        key.split('+')
            .map(|word| {
                let word = word.trim();
                match word.to_ascii_lowercase().as_str() {
                    "up" => "ArrowUp".to_string(),
                    "down" => "ArrowDown".to_string(),
                    "left" => "ArrowLeft".to_string(),
                    "right" => "ArrowRight".to_string(),
                    _ if word.len() == 1 => word.to_ascii_uppercase(),
                    _ => word.to_string(),
                }
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }

    fn expand_modifier_combinations(
        key: &str,
        combinations: &std::collections::BTreeMap<String, String>,
    ) -> String {
        if let Some(plus_pos) = key.find(" + ") {
            let potential_combo = &key[..plus_pos];
            if let Some(combo_value) = combinations.get(potential_combo) {
                let rest = &key[plus_pos + 3..];
                return format!("{} + {}", combo_value, rest);
            }
        }
        key.to_string()
    }

    /// A binding key as the runtime reads it, after modifier combinations expand.
    pub(crate) fn binding_hotkey(
        key: &str,
        combinations: &std::collections::BTreeMap<String, String>,
    ) -> Option<(String, Hotkey)> {
        let key =
            Self::normalize_hotkey_string(&Self::expand_modifier_combinations(key, combinations));
        let hotkey = Hotkey::from_str(&key).ok()?;
        Some((key, hotkey))
    }

    fn levenshtein(a: &str, b: &str) -> usize {
        let b: Vec<_> = b.chars().collect();
        let mut row: Vec<_> = (0..=b.len()).collect();
        for (i, left) in a.chars().enumerate() {
            let mut diagonal = row[0];
            row[0] = i + 1;
            for (j, right) in b.iter().enumerate() {
                let above = row[j + 1];
                row[j + 1] =
                    (above + 1).min(row[j] + 1).min(diagonal + usize::from(left != *right));
                diagonal = above;
            }
        }
        row[b.len()]
    }

    fn suggest_similar_command(error: &str) -> Option<(&str, Option<&'static str>)> {
        let rest = error.split_once("unknown variant `")?.1;
        let (unknown, expected) = rest.split_once('`')?;
        let unknown = unknown.to_lowercase();
        let rank = |name: &str| Self::levenshtein(&unknown, &name.to_lowercase());
        let best =
            expected
                .split('`')
                .skip(1)
                .step_by(2)
                .min_by_key(|name| rank(name))
                .or_else(|| {
                    WmCmd::snake_case_variants()
                        .iter()
                        .map(String::as_str)
                        .min_by_key(|name| rank(name))
                })?;
        let distance = rank(best);
        if distance > std::cmp::max(3, best.len() / 2) {
            return None;
        }
        let replacement = DEPRECATED_MAP
            .iter()
            .find(|(name, _)| *name == best)
            .map(|&(_, replacement)| replacement);
        Some((best, replacement))
    }

    pub(crate) fn parse(buf: &str) -> anyhow::Result<Config> {
        // Attempt to deserialize. If it fails, and the error indicates an unknown enum
        // variant, attempt to provide a helpful suggestion.
        match parse_source(buf) {
            Ok((mut c, _)) => {
                if c.binding_modes.contains_key("default") {
                    bail!("`default` is reserved and cannot be defined in [binding_modes]");
                }

                let overview = &mut c.settings.ui.mission_control;
                if let Some(keys) = &overview.keys {
                    let mut assigned = HashSet::default();
                    let mut normalized = std::collections::BTreeMap::new();
                    for (key, action) in keys {
                        let Some((spec, hotkey)) =
                            Self::binding_hotkey(key, &c.modifier_combinations)
                        else {
                            bail!("Could not parse Overview shortcut `{key}`");
                        };
                        for modifiers in hotkey.modifiers.expand_to_specific() {
                            if !assigned.insert(Hotkey::new(modifiers, hotkey.key_code)) {
                                bail!("Shortcut `{key}` conflicts with another Overview binding");
                            }
                        }
                        normalized.insert(spec, *action);
                    }
                    overview.keys = Some(normalized);
                }

                let mut binding_sets: Vec<_> = c.binding_modes.into_iter().collect();
                binding_sets.sort_by(|a, b| a.0.cmp(&b.0));
                binding_sets.insert(0, ("default".to_string(), c.keys));

                let mut binding_mode_specs = Vec::with_capacity(binding_sets.len());
                let mut keys = Vec::new();
                let mode_names: HashSet<String> =
                    binding_sets.iter().map(|(name, _)| name.clone()).collect();
                let mode_names = mode_names.iter().map(String::as_str).collect();
                for (mode, bindings) in binding_sets {
                    let mut specs = Vec::with_capacity(bindings.len());
                    let mut assigned = HashSet::default();
                    for (key, mut cmd) in bindings {
                        let Some((normalized_key, hotkey)) =
                            Self::binding_hotkey(&key, &c.modifier_combinations)
                        else {
                            bail!("Could not parse hotkey `{key}` in binding mode `{mode}`");
                        };
                        for modifiers in hotkey.modifiers.expand_to_specific() {
                            if !assigned.insert(Hotkey::new(modifiers, hotkey.key_code)) {
                                bail!(
                                    "Shortcut `{key}` conflicts with another binding in keymap `{mode}`"
                                );
                            }
                        }
                        resolve_press_keys(&mut cmd, &c.modifier_combinations)?;
                        validate_binding_command(&cmd, &key, &mode, &mode_names)?;
                        if mode == "default" {
                            keys.push((hotkey, cmd.clone()));
                        }
                        specs.push((normalized_key, cmd));
                    }
                    binding_mode_specs.push((mode, specs));
                }
                let mut mouse_buttons = c.mouse_buttons;
                for (button, binding) in &mut mouse_buttons {
                    for cmd in binding.commands_mut() {
                        resolve_press_keys(cmd, &c.modifier_combinations)?;
                    }
                    validate_mouse_button(button, binding, &mode_names)?;
                }
                Ok(Config {
                    settings: c.settings,
                    keys,
                    binding_mode_specs,
                    mouse_buttons,
                    virtual_workspaces: c.virtual_workspaces,
                })
            }
            Err(error) => {
                let message = error.to_string();
                if let Some((suggestion, replacement)) = Self::suggest_similar_command(&message) {
                    let note = replacement
                        .map(|replacement| {
                            format!(
                                " Note: `{suggestion}` is deprecated; use `{replacement}` instead."
                            )
                        })
                        .unwrap_or_default();
                    bail!("{message}\nDid you mean `{suggestion}`?{note}");
                }
                bail!("{message}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_suggestion_from_serde_error() {
        let error =
            Config::parse("[keys]\n[settings.ui.mission_control.keys]\nF = \"fit_workspce\"")
                .unwrap_err();
        assert!(
            error.to_string().contains("Did you mean `fit_workspace`?"),
            "{error}"
        );
    }
}

// Historical runtime snapshots are used by reactor recording/replay, never TOML writes.
impl<'de> Deserialize<'de> for Config {
    fn deserialize<D>(deserializer: D) -> Result<Config, D::Error>
    where D: serde::Deserializer<'de> {
        #[derive(Deserialize)]
        struct ConfigSerde {
            settings: Settings,
            keys: Vec<(Hotkey, WmCommand)>,
            #[serde(default)]
            key_specs: Vec<(String, WmCommand)>,
            #[serde(default)]
            binding_mode_specs: BindingModeSpecs,
            #[serde(default)]
            mouse_buttons: std::collections::BTreeMap<String, MouseButtonBinding>,
            virtual_workspaces: VirtualWorkspaceSettings,
        }

        let config = ConfigSerde::deserialize(deserializer)?;
        let binding_mode_specs = if config.binding_mode_specs.is_empty() {
            let default_specs = if config.key_specs.is_empty() {
                config
                    .keys
                    .iter()
                    .map(|(hotkey, command)| (hotkey.to_string(), command.clone()))
                    .collect()
            } else {
                config.key_specs
            };
            vec![("default".to_string(), default_specs)]
        } else {
            config.binding_mode_specs
        };

        Ok(Config {
            settings: config.settings,
            keys: config.keys,
            binding_mode_specs,
            mouse_buttons: config.mouse_buttons,
            virtual_workspaces: config.virtual_workspaces,
        })
    }
}

fn resolve_press_keys(
    command: &mut WmCommand,
    combinations: &std::collections::BTreeMap<String, String>,
) -> anyhow::Result<()> {
    match command {
        WmCommand::Wm(WmCmd::PressKeys(spec)) => {
            let Some((normalized, hotkey)) = Config::binding_hotkey(spec, combinations) else {
                bail!("Invalid press_keys shortcut `{spec}`");
            };
            if crate::sys::hotkey::is_modifier_key(hotkey.key_code) {
                bail!("press_keys `{spec}` must include a non-modifier key");
            }
            *spec = normalized;
        }
        WmCommand::Sequence(steps) => {
            for step in steps {
                resolve_press_keys(step, combinations)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_mouse_button(
    button: &str,
    binding: &MouseButtonBinding,
    mode_names: &HashSet<&str>,
) -> anyhow::Result<()> {
    if mouse_button_number(button).is_none() {
        bail!("mouse_buttons.{button} is not a button. Use middle or button4 to button32");
    }
    if binding.is_empty() {
        bail!(
            "mouse_buttons.{button} has no actions; specify at least one of click, drag_left, or drag_right"
        );
    }
    for (slot, cmd) in binding.commands() {
        validate_binding_command(cmd, slot, &format!("mouse_buttons.{button}"), mode_names)?;
    }
    Ok(())
}

fn validate_binding_command(
    command: &WmCommand,
    key: &str,
    mode: &str,
    mode_names: &HashSet<&str>,
) -> anyhow::Result<()> {
    let mut steps = command.steps().peekable();
    if steps.peek().is_none() {
        bail!("Shortcut `{key}` in keymap `{mode}` has an empty command list");
    }
    for step in steps {
        match step {
            WmCommand::Wm(WmCmd::BindingMode(target)) if !mode_names.contains(target.as_str()) => {
                bail!("Binding mode `{mode}` references nonexistent mode `{target}`");
            }
            WmCommand::Wm(WmCmd::PressKeys(spec)) => {
                let Ok(hotkey) = Hotkey::from_str(spec) else {
                    bail!("Invalid press_keys shortcut `{spec}`");
                };
                if crate::sys::hotkey::is_modifier_key(hotkey.key_code) {
                    bail!("press_keys `{spec}` must include a non-modifier key");
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn migrate_legacy_resize_bindings(document: &mut toml::Value) -> bool {
    let Some(keys) = document.get_mut("keys").and_then(toml::Value::as_table_mut) else {
        return false;
    };

    let mut migrated = false;
    for (_, command) in keys.iter_mut() {
        migrated |= migrate_legacy_resize_command(command);
    }
    migrated
}

fn migrate_legacy_resize_command(command: &mut toml::Value) -> bool {
    if let Some(commands) = command.as_array_mut() {
        let mut migrated = false;
        for command in commands {
            migrated |= migrate_legacy_resize_command(command);
        }
        return migrated;
    }
    let legacy_name = match command.as_str() {
        Some("resize_window_grow") => "resize_window_grow",
        Some("resize_window_shrink") => "resize_window_shrink",
        _ => return false,
    };
    *command = toml::Value::Table(toml::map::Map::from_iter([(
        legacy_name.to_string(),
        toml::Value::String("horizontal".to_string()),
    )]));
    true
}

fn migrate_legacy_window_snapping(document: &mut toml::Value) -> bool {
    let Some(settings) = document.get_mut("settings").and_then(toml::Value::as_table_mut) else {
        return false;
    };
    settings.remove("window_snapping").is_some()
}

/// The stack line became native tabs: drop the old indicator colors and raise thin
/// indicator thicknesses to the smallest usable tab bar.
fn migrate_legacy_stack_line(document: &mut toml::Value) -> bool {
    let Some(stack_line) = ["settings", "ui", "stack_line"]
        .into_iter()
        .try_fold(document, |table, key| table.get_mut(key))
        .and_then(toml::Value::as_table_mut)
    else {
        return false;
    };
    let mut migrated = false;
    for key in ["selected_color", "unselected_color", "border_color"] {
        migrated |= stack_line.remove(key).is_some();
    }
    let min = StackLineSettings::MIN_THICKNESS;
    if let Some(thickness) = stack_line.get_mut("thickness") {
        let value = thickness.as_float().or_else(|| thickness.as_integer().map(|v| v as f64));
        if value.is_some_and(|value| value.is_finite() && value < min) {
            *thickness = toml::Value::Float(min);
            migrated = true;
        }
    }
    migrated
}

/// The layouts this fork removed. Each place a config names one falls back to bsp; `floating`
/// became a workspace flag.
const REMOVED_LAYOUTS: [&str; 2] = ["traditional", "stack"];

#[derive(Clone, Debug, PartialEq)]
enum Segment {
    Key(String),
    Index(usize),
}

/// Who translates a removed layout the text names.
#[derive(Debug)]
enum Found {
    /// Reading the config (legacy.rs); the text only places the warning on its line.
    Read(Translated),
    /// A key binding, rewritten in the text before reading: `set_workspace_layout` to a removed
    /// layout uses bsp, and to floating becomes `set_workspace_floating`. `path` is where the
    /// rewrite goes, and `name` the removed name.
    Binding {
        floating: bool,
        path: Vec<Segment>,
        name: String,
    },
}

/// One place the config names a removed layout: who translates it, and the warning.
#[derive(Debug)]
struct RemovedLayout {
    found: Found,
    warning: String,
}

/// The warnings a config's removed layouts raise, one per place, each naming its line where the
/// text shows one: a positional container hides where its parts are.
pub fn removed_layout_warnings(text: &str) -> Vec<String> {
    let mut unplaced = written(text).translated;
    let mut warnings = Vec::new();
    for found in find_removed_layouts(text) {
        if let Found::Read(kind) = found.found
            && let Some(at) = unplaced.iter().position(|&read| read == kind)
        {
            unplaced.remove(at);
        }
        warnings.push(found.warning);
    }
    warnings.extend(unplaced.into_iter().map(|kind| format!("config: {}", kind.warning())));
    warnings
}

/// The layout a value names: `"bsp"`, or the enum-table spellings `{ bsp = {} }` and
/// `{ bsp = [] }`.
pub(super) fn layout_name(item: &toml_edit::Item) -> Option<&str> {
    if let Some(name) = item.as_str() {
        return Some(name);
    }
    let mut entries = item.as_table_like()?.iter();
    let (name, value) = entries.next()?;
    let empty = value.as_table_like().is_some_and(|table| table.is_empty())
        || value.as_array().is_some_and(|array| array.is_empty());
    (entries.next().is_none() && empty).then_some(name)
}

/// What `config set` says when its edit of `key`, from `before` to `after`, sets a layout the cut
/// removed: a removed name written for something that had none, or another one, before.
pub(super) fn removed_layout_set_at(before: &str, after: &str, key: &str) -> Option<String> {
    let mut held = removed_names_written(before);
    let set = removed_names_written(after).into_iter().any(|name| {
        match held.iter().position(|held| *held == name) {
            Some(index) => {
                held.swap_remove(index);
                false
            }
            None => true,
        }
    });
    set.then(|| super::legacy::refusal(key))
}

/// Each removed layout name a config writes, with what it is written for: a workspace rule's
/// workspace as written, `settings.layout.mode`, or a key binding's place. Reading the config
/// says which rule or mode it is, whatever container or spelling holds it; so a name moved to
/// another workspace, or written in place of another, is not one the config held, and the
/// rest of an edited container is.
pub(super) fn removed_names_written(text: &str) -> Vec<String> {
    let written = written(text);
    let rules = written.rules.iter().filter_map(|rule| {
        let (workspace, layout) = legacy::rule_parts(rule);
        let name = legacy::removed_name(layout?)?;
        Some(format!(
            "workspace rule for {} names {name}",
            workspace.map_or_else(String::new, ToString::to_string)
        ))
    });
    let mode = (written.mode.as_ref().and_then(legacy::removed_name))
        .map(|name| format!("settings.layout.mode names {name}"));
    let bindings = find_removed_layouts(text).into_iter().filter_map(|found| match found.found {
        // A binding's place is its command's; positional or named arguments spell the same one.
        Found::Binding { path, name, floating } => {
            let place = if floating {
                &path[..]
            } else {
                &path[..path.len().saturating_sub(1)]
            };
            Some(format!("{place:?} names {name}"))
        }
        Found::Read(_) => None,
    });
    rules.chain(mode).chain(bindings).collect()
}

/// Where a string's first character is in its text `raw`: after the opening delimiter, the
/// newline that can follow a multi-line one's, and a basic string's line-ending backslashes.
fn content_start(raw: &str) -> usize {
    let (mut at, basic) = if raw.starts_with("\"\"\"") || raw.starts_with("'''") {
        let after = &raw[3..];
        let newline = ["\r\n", "\n"].into_iter().find(|newline| after.starts_with(newline));
        (3 + newline.map_or(0, str::len), raw.starts_with('"'))
    } else {
        (1, raw.starts_with('"'))
    };
    while basic && let Some(escaped) = raw[at..].strip_prefix('\\') {
        let blank = escaped.trim_start_matches([' ', '\t']);
        if !blank.starts_with(['\n', '\r']) {
            break;
        }
        at = raw.len() - blank.trim_start_matches([' ', '\t', '\n', '\r']).len();
    }
    at
}

fn find_removed_layouts(text: &str) -> Vec<RemovedLayout> {
    let Ok(document) = toml_edit::Document::parse(text) else {
        return Vec::new();
    };
    let root = document.as_item();
    // A table's own span can be missing; its key in the header always has one. A name written
    // as an enum table (`mode = { stack = {} }`, or `stack = {}` under `[settings.layout.mode]`)
    // is its key, on that key's line.
    let line = |item: &toml_edit::Item, key: Option<&toml_edit::Key>| {
        let name_key = layout_name(item)
            .zip(item.as_table_like())
            .and_then(|(name, table)| table.key(name))
            .and_then(toml_edit::Key::span);
        // A multi-line string's name can start lines below its opening delimiter.
        let name_at = |span: std::ops::Range<usize>| {
            item.as_str()
                .and_then(|_| text.get(span.clone()))
                .map_or(span.start, |raw| span.start + content_start(raw))
        };
        name_key
            .map(|span| span.start)
            .or_else(|| item.span().map(name_at))
            .or_else(|| key.and_then(toml_edit::Key::span).map(|span| span.start))
            .map(|start| format!("line {}", text[..start].matches('\n').count() + 1))
            .unwrap_or_else(|| "config".into())
    };
    let key = |name: &str| Segment::Key(name.into());
    let mut found = Vec::new();
    let mut push =
        |kind, (item, key): (&toml_edit::Item, Option<&toml_edit::Key>), message: String| {
            found.push(RemovedLayout {
                found: kind,
                warning: format!("{}: {message}", line(item, key)),
            });
        };

    let layout = root.get("settings").and_then(|settings| settings.get("layout"));
    if let Some(mode) = layout.and_then(|layout| layout.get("mode"))
        && let Some(name) = layout_name(mode)
    {
        if name == "floating" {
            push(
                Found::Read(Translated::FloatingDefault),
                (mode, None),
                Translated::FloatingDefault.warning().into(),
            );
        } else if REMOVED_LAYOUTS.contains(&name) {
            push(
                Found::Read(Translated::Mode),
                (mode, None),
                format!("the {name} layout was removed; settings.layout.mode uses \"bsp\""),
            );
        }
    }
    // [settings.layout.stack] stays: stacked groups inside bsp read it.
    if let Some((name, table)) = layout
        .and_then(toml_edit::Item::as_table_like)
        .and_then(|layout| layout.get_key_value("traditional"))
    {
        push(Found::Read(Translated::Traditional), (table, Some(name)), "[settings.layout.traditional] belongs to the removed traditional layout and is ignored".into());
    }
    if let Some(point) = layout
        .and_then(|layout| layout.get("stack"))
        .and_then(|stack| stack.get("window_insertion_point"))
    {
        push(
            Found::Read(Translated::InsertionPoint),
            (point, None),
            Translated::InsertionPoint.warning().into(),
        );
    }

    if let Some(rules) = root
        .get("virtual_workspaces")
        .and_then(|workspaces| workspaces.get("workspace_rules"))
    {
        for index in 0.. {
            let Some(rule) = rules.get(index) else { break };
            // A rule can also be written positionally: [workspace, layout, display, floating].
            let (layout, floating) = if rule.is_array() {
                (rule.get(1), rule.get(3))
            } else {
                (rule.get("layout"), rule.get("floating"))
            };
            let Some(layout) = layout else { continue };
            let Some(name) = layout_name(layout) else { continue };
            if name == "floating" {
                let message = if floating.is_some() {
                    "workspace rule layout = \"floating\" was removed; the rule's floating setting applies"
                } else {
                    "workspace rule layout = \"floating\" is now floating = true, which a later layout rule no longer turns off"
                };
                push(
                    Found::Read(Translated::FloatingRule),
                    (layout, None),
                    message.into(),
                );
            } else if REMOVED_LAYOUTS.contains(&name) {
                push(
                    Found::Read(Translated::Rule),
                    (layout, None),
                    format!("the {name} layout was removed; this workspace rule uses \"bsp\""),
                );
            }
        }
    }

    let mut keymaps: Vec<(Vec<Segment>, &toml_edit::Item)> = Vec::new();
    if let Some(keys) = root.get("keys") {
        keymaps.push((vec![key("keys")], keys));
    }
    if let Some(modes) = root.get("binding_modes").and_then(toml_edit::Item::as_table_like) {
        for (mode, keys) in modes.iter() {
            keymaps.push((vec![key("binding_modes"), key(mode)], keys));
        }
    }
    for (prefix, keys) in keymaps {
        let Some(keys) = keys.as_table_like() else { continue };
        for (hotkey, command) in keys.iter() {
            let mut path = prefix.clone();
            path.push(key(hotkey));
            let mut steps = vec![(path, command)];
            while let Some((path, command)) = steps.pop() {
                // A sequence is an inline array or an array of tables (`[[keys."…"]]`).
                if command.is_array() || command.is_array_of_tables() {
                    for index in 0.. {
                        let Some(step) = command.get(index) else { break };
                        let mut path = path.clone();
                        path.push(Segment::Index(index));
                        steps.push((path, step));
                    }
                    continue;
                }
                let Some(args) = command.get("set_workspace_layout") else {
                    continue;
                };
                // Its arguments can also be written positionally: [workspace, mode].
                let (mode_at, mode) = if args.is_array() {
                    (Segment::Index(1), args.get(1))
                } else {
                    (key("mode"), args.get("mode"))
                };
                let Some(mode) = mode else { continue };
                let Some(name) = layout_name(mode) else { continue };
                if name == "floating" {
                    push(
                        Found::Binding {
                            floating: true,
                            path,
                            name: name.to_owned(),
                        },
                        (mode, None),
                        format!(
                            "\"{hotkey}\": set_workspace_layout to floating is now set_workspace_floating"
                        ),
                    );
                } else if REMOVED_LAYOUTS.contains(&name) {
                    let mut path = path;
                    path.extend([key("set_workspace_layout"), mode_at]);
                    push(
                        Found::Binding {
                            floating: false,
                            path,
                            name: name.to_owned(),
                        },
                        (mode, None),
                        format!(
                            "\"{hotkey}\": the {name} layout was removed; set_workspace_layout uses \"bsp\""
                        ),
                    );
                }
            }
        }
    }
    found
}

/// Rewrite every key binding that sets a removed layout: reading the config translates the
/// rest. A binding with arguments `set_workspace_layout` never took is left to fail to load.
fn migrate_removed_layout_bindings(text: &str, document: &mut toml::Value) {
    for RemovedLayout { found, .. } in find_removed_layouts(text) {
        let Found::Binding { floating, path, .. } = found else {
            continue;
        };
        let Some((last, parent)) = path.split_last() else {
            continue;
        };
        let Some(parent) = parent.iter().try_fold(&mut *document, |value, segment| match segment {
            Segment::Key(key) => value.get_mut(key.as_str()),
            Segment::Index(index) => value.get_mut(*index),
        }) else {
            continue;
        };
        let target = match last {
            Segment::Key(key) => parent.get_mut(key.as_str()),
            Segment::Index(index) => parent.get_mut(*index),
        };
        if !floating {
            if let Some(target) = target {
                *target = toml::Value::String("bsp".into());
            }
            continue;
        }
        // A command table that names a second command, or has extra positional arguments, stays
        // as written and fails to parse; other named arguments are ignored.
        let Some(command) =
            target.filter(|command| command.as_table().is_some_and(|c| c.len() == 1))
        else {
            continue;
        };
        let workspace = match command.get("set_workspace_layout") {
            Some(toml::Value::Array(values)) if values.len() <= 2 => values.first(),
            Some(toml::Value::Table(table)) => table.get("workspace"),
            _ => continue,
        };
        let mut args = toml::map::Map::new();
        if let Some(workspace) = workspace {
            args.insert("workspace".into(), workspace.clone());
        }
        args.insert("floating".into(), toml::Value::Boolean(true));
        *command = toml::Value::Table(toml::map::Map::from_iter([(
            "set_workspace_floating".to_string(),
            toml::Value::Table(args),
        )]));
    }
}

pub(super) fn parse_config_file(buf: &str) -> Result<ConfigSource, toml::de::Error> {
    parse_source(buf).map(|(source, _)| source)
}

/// The editable source, and the removed names reading it translated.
fn parse_source(buf: &str) -> Result<(ConfigSource, legacy::Written), toml::de::Error> {
    let mut document = toml::from_str::<toml::Value>(buf)?;
    migrate_legacy_resize_bindings(&mut document);
    migrate_legacy_window_snapping(&mut document);
    migrate_legacy_stack_line(&mut document);
    migrate_removed_layout_bindings(buf, &mut document);
    let explicit_workspace_names = document
        .get("virtual_workspaces")
        .and_then(|workspaces| workspaces.get("workspace_names"))
        .is_some();
    let (source, written) = legacy::recording(|| document.try_into::<ConfigSource>());
    let mut source = source?;
    // Built-in names follow the configured count. Explicit lists must still be
    // validated as written, including lists identical to the built-in defaults.
    if !explicit_workspace_names {
        source
            .virtual_workspaces
            .workspace_names
            .truncate(source.virtual_workspaces.default_workspace_count);
    }
    Ok((source, written))
}

/// What reading the config met, for an edit to keep as written.
pub(super) fn written(buf: &str) -> legacy::Written {
    parse_source(buf).map(|(_, written)| written).unwrap_or_default()
}
