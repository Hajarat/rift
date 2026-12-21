// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
use std::io::Write;
use std::path::Path;

use serde::Serialize;
use toml_edit::{DocumentMut, Item, Table, TableLike};

use super::parse::parse_config_file;
use super::{Config, ConfigSource};

/// Editable source. Runtime normalization never changes this document.
#[derive(Clone)]
pub struct ConfigDocument {
    document: DocumentMut,
}

impl Default for ConfigDocument {
    fn default() -> Self {
        Self {
            document: include_str!("../../../rift.default.toml").parse().unwrap(),
        }
    }
}

impl std::fmt::Display for ConfigDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.document.fmt(f) }
}

/// A validated edit that has not been committed yet.
pub struct Edited {
    pub document: ConfigDocument,
    pub config: Config,
    pub source: ConfigSource,
}

impl ConfigDocument {
    pub fn parse(text: &str) -> anyhow::Result<Self> { Ok(Self::load(text)?.0) }

    /// Parse and validate once, returning the runtime config alongside the document.
    pub fn load(text: &str) -> anyhow::Result<(Self, Config)> {
        let config = Config::parse_validated(text)?;
        Ok((Self { document: text.parse()? }, config))
    }

    pub fn read(path: &Path) -> anyhow::Result<Self> {
        Self::parse(&std::fs::read_to_string(path)?)
    }

    pub fn source(&self) -> anyhow::Result<ConfigSource> {
        Ok(parse_config_file(&self.to_string())?)
    }

    pub fn runtime(&self) -> anyhow::Result<Config> { Config::parse_validated(&self.to_string()) }

    /// Transactional typed edits, including map insertion/removal and ordered rule lists.
    /// Only semantic differences are patched; omitted defaults remain omitted.
    pub fn update(&mut self, edit: impl FnOnce(&mut ConfigSource)) -> anyhow::Result<Config> {
        let edited = self.edited(|source| {
            edit(source);
            Ok(())
        })?;
        *self = edited.document;
        Ok(edited.config)
    }

    /// Apply and validate `edit` against a copy, leaving `self` untouched.
    pub fn edited(
        &self,
        edit: impl FnOnce(&mut ConfigSource) -> anyhow::Result<()>,
    ) -> anyhow::Result<Edited> {
        self.edited_from(self.source()?, edit)
    }

    /// Reuse a source just read from this document, avoiding another TOML parse.
    pub(crate) fn edited_from(
        &self,
        mut source: ConfigSource,
        edit: impl FnOnce(&mut ConfigSource) -> anyhow::Result<()>,
    ) -> anyhow::Result<Edited> {
        let before = toml::Value::try_from(&source)?;
        edit(&mut source)?;
        let after = toml::Value::try_from(&source)?;
        let mut document = self.clone();
        let written = super::parse::written(&self.to_string());
        patch(
            document.document.as_table_mut(),
            (before.as_table().unwrap(), after.as_table().unwrap()),
            "",
            None,
            &written,
        )?;
        // Omitted defaults and legacy aliases are resolved from the patched document.
        let config = document.runtime()?;
        Ok(Edited { document, config, source })
    }

    /// Adapter for the existing CLI's dotted setting keys. UI callers use `update`.
    pub(crate) fn set(&mut self, key: &str, value: &serde_json::Value) -> anyhow::Result<Config> {
        let mut candidate = self.clone();
        let mut parts = key.split('.').peekable();
        let mut table: &mut dyn TableLike = candidate.document.as_table_mut();
        while let Some(part) = parts.next() {
            anyhow::ensure!(!part.is_empty(), "Empty config path component");
            if parts.peek().is_none() {
                if value.is_null() {
                    remove_value(table, part);
                } else {
                    let mut new = value.serialize(toml_edit::ser::ValueSerializer::new())?;
                    if let Some(old) = table.get(part).and_then(Item::as_value) {
                        *new.decor_mut() = old.decor().clone();
                    }
                    insert_value(table, part, new);
                }
                break;
            }
            if !table.contains_key(part) {
                table.insert(part, Item::Table(Table::new()));
            }
            table = table
                .get_mut(part)
                .and_then(Item::as_table_like_mut)
                .ok_or_else(|| anyhow::anyhow!("Invalid config path: {key}"))?;
        }
        if let Some(refusal) = super::parse::removed_layout_set_at(
            &self.document.to_string(),
            &candidate.document.to_string(),
            key,
        ) {
            anyhow::bail!(refusal);
        }
        let runtime = candidate.runtime()?;
        *self = candidate;
        Ok(runtime)
    }

    /// Atomic replacement in the target directory, including symlink targets.
    /// Documents are validated when created or edited, so saving does not reparse.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let parent =
            target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        if let Ok(metadata) = std::fs::metadata(&target) {
            file.as_file().set_permissions(metadata.permissions())?;
        }
        file.write_all(self.to_string().as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(target)?;
        Ok(())
    }
}

/// Writes the edit from `before` to `after` into `table`; `written` is what reading the config
/// met, for parts an edit leaves alone.
fn patch(
    table: &mut dyn TableLike,
    (before, after): (
        &toml::map::Map<String, toml::Value>,
        &toml::map::Map<String, toml::Value>,
    ),
    path: &str,
    position: Option<isize>,
    written: &super::legacy::Written,
) -> anyhow::Result<()> {
    // A renamed keymap keeps its text, inline or not, and is edited like any other: commands read
    // as another name (stack as bsp) stay as written. It is the one removed keymap whose bindings
    // read as the added one's, its references to renamed keymaps aside; with two such, which went
    // where is not in the values, and both are written anew.
    let mut renamed: std::collections::HashMap<&str, (Item, &toml::Value)> =
        std::collections::HashMap::new();
    if path == "binding_modes" {
        let removed: Vec<_> = before.iter().filter(|(key, _)| !after.contains_key(*key)).collect();
        let added: Vec<_> = after.iter().filter(|(key, _)| !before.contains_key(*key)).collect();
        let alike = |old: &toml::Value, new: &toml::Value| without_modes(old) == without_modes(new);
        for (key, new) in &added {
            let mut olds = removed.iter().filter(|(_, old)| alike(old, new));
            if let (Some((old, old_value)), None) = (olds.next(), olds.next())
                && added.iter().filter(|(_, other)| alike(old_value, other)).count() == 1
                && let Some(item) = table.get(old)
            {
                renamed.insert(key.as_str(), (item.clone(), *old_value));
            }
        }
    }
    for key in before.keys().chain(after.keys().filter(|key| !before.contains_key(*key))) {
        // A rule's name selects another workspace once the names change.
        let names_changed = key == "workspace_rules"
            && before.get("workspace_names") != after.get("workspace_names");
        if before.get(key) == after.get(key) && !names_changed {
            continue;
        }
        // A renamed keymap's text goes under its new name, and is edited from its old bindings.
        let prior = renamed.remove(key.as_str()).map(|(item, old)| {
            table.insert(key, item);
            old
        });
        let prior = prior.or(before.get(key));
        // Supported legacy spelling must not leave two competing values behind.
        let actual = if key == "prevent_wrapping" && table.contains_key("prevent_wrapping_around") {
            "prevent_wrapping_around"
        } else {
            key
        };
        let Some(new) = after.get(key) else {
            remove_value(table, actual);
            continue;
        };
        if (path == "settings" && key == "default_disable" && new.as_bool() == Some(true))
            || (path == "virtual_workspaces"
                && key == "default_workspace"
                && new.as_integer() == Some(0))
        {
            remove_value(table, actual);
            continue;
        }
        if let toml::Value::Table(new_table) = new
            && path != "keys"
            && !(path.starts_with("binding_modes."))
            && !(path.starts_with("mouse_buttons."))
        {
            if table.get(actual).is_none() {
                let mut child = Table::new();
                if let Some(position) = table
                    .iter()
                    .filter_map(|(_, item)| item.as_table()?.position())
                    .max()
                    .or(position)
                {
                    child.set_position(position);
                }
                table.insert(actual, Item::Table(child));
            }
            let child_position = table
                .get(actual)
                .and_then(Item::as_table)
                .and_then(Table::position)
                .or(position);
            if let Some(child) = table.get_mut(actual).and_then(Item::as_table_like_mut) {
                let empty = toml::map::Map::new();
                patch(
                    child,
                    (
                        prior.and_then(toml::Value::as_table).unwrap_or(&empty),
                        new_table,
                    ),
                    &if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    },
                    child_position,
                    written,
                )?;
                continue;
            }
        }
        // A changed command keeps the text of the parts the edit leaves alone (a removed layout
        // name in another step of its sequence), as an array of tables too.
        if (path == "keys"
            || path.starts_with("binding_modes.")
            || path.starts_with("mouse_buttons."))
            && let Some(old) = before.get(key)
        {
            if let Some(tables) = table.get_mut(actual).and_then(Item::as_array_of_tables_mut)
                && let (Some(olds), Some(news)) = (old.as_array(), new.as_array())
                && tables.len() == olds.len()
                && olds.len() == news.len()
            {
                let pairs: Option<Vec<_>> =
                    olds.iter().zip(news).map(|(o, n)| o.as_table().zip(n.as_table())).collect();
                if let Some(pairs) = pairs {
                    for (text, (old, new)) in tables.iter_mut().zip(pairs) {
                        edit_table(text, old, new)?;
                    }
                    continue;
                }
            }
            if let Some(text) = table.get(actual).and_then(Item::as_value) {
                let value = edit_value(text, old, new)?;
                insert_value(table, actual, value);
                continue;
            }
        }
        // App rules keep their comments, formatting and spelling across edits, insertions,
        // removals and reorders in both inline arrays and arrays of tables.
        if key == "app_rules"
            && let Some(news) = new.as_array()
        {
            if let Some(tables) = table.get_mut(actual).and_then(Item::as_array_of_tables_mut)
                && let Some(olds) = before.get(key).and_then(toml::Value::as_array)
                && tables.len() == olds.len()
            {
                patch_app_rules_tables(tables, olds, news)?;
                continue;
            }
            let olds = before
                .get(key)
                .and_then(toml::Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let old_array = table.get(actual).and_then(Item::as_array);
            let mut value = toml_edit::Value::Array(patch_app_rules_array(old_array, olds, news)?);
            if let Some(old) = table.get(actual).and_then(Item::as_value) {
                *value.decor_mut() = old.decor().clone();
            } else {
                value.decor_mut().set_prefix(" ");
            }
            insert_value(table, actual, value);
            continue;
        }
        let mut value = new.serialize(toml_edit::ser::ValueSerializer::new())?;
        if new.is_table()
            && table.get(actual).and_then(Item::as_value).is_some_and(|old| old.is_array())
        {
            super::legacy::keep_removed_names(written, before.get(key), new, &mut value);
        }
        if let Some(array) = value.as_array_mut() {
            // Rules written as an array of tables are matched against their own text too, so
            // the ones an edit leaves alone keep their spelling when the array is flattened.
            let flattened: Option<toml_edit::Array> = table
                .get(actual)
                .and_then(Item::as_array_of_tables)
                .filter(|_| key == "workspace_rules")
                .map(|rules| {
                    rules
                        .iter()
                        .map(|rule| {
                            let mut rule =
                                toml_edit::Value::InlineTable(rule.clone().into_inline_table());
                            rule.decor_mut().set_prefix("\n\t");
                            rule
                        })
                        .collect()
                });
            let old_array = table.get(actual).and_then(Item::as_array).or(flattened.as_ref());
            let old_values = before.get(key).and_then(toml::Value::as_array);
            let new_values = new.as_array().unwrap();
            let matched = match old_values {
                Some(values) if key == "workspace_rules" => {
                    let names = |table: &toml::map::Map<String, toml::Value>| {
                        table.get("workspace_names").and_then(toml::Value::as_array).cloned()
                    };
                    pair_rules(values, new_values, [names(before), names(after)])
                }
                _ => Vec::new(),
            };
            let mut used = vec![false; old_values.map_or(0, Vec::len)];
            for (index, element) in array.iter_mut().enumerate() {
                let source = if key == "workspace_rules" {
                    matched.get(index).copied().flatten()
                } else {
                    // An element unchanged in its place keeps its own text. An equal value
                    // elsewhere lends its text only once, and only spelled as it reads (stack
                    // and bsp both read as bsp).
                    old_values.and_then(|values| {
                        (values.get(index) == Some(&new_values[index])).then_some(index).or_else(
                            || {
                                values.iter().enumerate().position(|(old_index, old)| {
                                    old == &new_values[index]
                                        && !used[old_index]
                                        && old_array
                                            .and_then(|array| array.get(old_index))
                                            .is_some_and(|text| reads_as_written(text, old))
                                })
                            },
                        )
                    })
                };
                if let Some(old_index) = source {
                    used[old_index] = true;
                }
                if let Some(old_index) =
                    source.filter(|&old| old_values.unwrap()[old] == new_values[index])
                    && let Some(old) = old_array.and_then(|array| array.get(old_index))
                {
                    *element = old.clone();
                } else if key == "workspace_rules"
                    && let Some(old_index) = source
                    && let Some(old) = old_array.and_then(|array| array.get(old_index))
                    && let Some(old_table) = old.as_inline_table()
                {
                    // Edit the same rule in place: retain its indentation, comments,
                    // selector spelling and field order instead of reserializing it.
                    let mut updated = old_table.clone();
                    let mut before = old_values.unwrap()[old_index].as_table().unwrap().clone();
                    let new_rule = new_values[index].as_table().unwrap();
                    // An edited rule still spelled `layout = "floating"` is written the new way:
                    // the spelling goes, and floating is written from the edited values unless
                    // the rule names it itself.
                    if old_table.get("layout").is_some_and(|layout| {
                        super::parse::layout_name(&Item::Value(layout.clone())) == Some("floating")
                    }) {
                        updated.remove("layout");
                        if !old_table.contains_key("floating") {
                            before.remove("floating");
                        }
                    }
                    patch(
                        &mut updated,
                        (&before, new_rule),
                        "workspace_rules",
                        None,
                        written,
                    )?;
                    *element = toml_edit::Value::InlineTable(updated);
                } else if matches!(key.as_str(), "workspace_names" | "workspace_rules") {
                    element.decor_mut().set_prefix("\n\t");
                }
            }
            if matches!(key.as_str(), "workspace_names" | "workspace_rules") && !array.is_empty() {
                if let Some(old) =
                    old_array.filter(|old| !old.is_empty() && key == "workspace_rules")
                {
                    array.set_trailing(old.trailing().clone());
                    array.set_trailing_comma(old.trailing_comma());
                } else {
                    array.set_trailing("\n");
                }
                // Without a trailing comma the newline before `]` is stored as the last
                // element's suffix. Once that element is cloned into a non-final slot,
                // the separator would land on its own line, and if it stays final it
                // would duplicate the array's own trailing newline.
                let last = array.len() - 1;
                let trailing_newline = array.trailing().as_str().is_some_and(|t| t.contains('\n'));
                for (index, element) in array.iter_mut().enumerate() {
                    let blank_line_suffix =
                        element.decor().suffix().and_then(|suffix| suffix.as_str()).is_some_and(
                            |suffix| {
                                suffix.contains('\n') && suffix.chars().all(char::is_whitespace)
                            },
                        );
                    if blank_line_suffix && (index < last || trailing_newline) {
                        element.decor_mut().set_suffix("");
                    }
                }
            }
        }
        if let Some(old) = table.get(actual).and_then(Item::as_value) {
            *value.decor_mut() = old.decor().clone();
        } else {
            value.decor_mut().set_prefix(" ");
        }
        insert_value(table, actual, value);
    }
    Ok(())
}

/// `text`, which read as `before`, edited to read as `after`: the parts the edit leaves alone keep
/// their text, so a removed layout name written there stays. A part of another shape is written
/// anew, in `text`'s place (its decor).
fn edit_value(
    text: &toml_edit::Value,
    before: &toml::Value,
    after: &toml::Value,
) -> anyhow::Result<toml_edit::Value> {
    if before == after {
        return Ok(text.clone());
    }
    let mut edited = text.clone();
    match (&mut edited, before, after) {
        (toml_edit::Value::Array(items), toml::Value::Array(olds), toml::Value::Array(news))
            if items.len() == olds.len() && olds.len() == news.len() =>
        {
            for ((item, old), new) in items.iter_mut().zip(olds).zip(news) {
                *item = edit_value(item, old, new)?;
            }
        }
        (
            toml_edit::Value::InlineTable(items),
            toml::Value::Table(old),
            toml::Value::Table(new),
        ) => edit_table(items, old, new)?,
        _ => {
            edited = after.serialize(toml_edit::ser::ValueSerializer::new())?;
            *edited.decor_mut() = text.decor().clone();
        }
    }
    Ok(edited)
}

/// Patches `[[virtual_workspaces.app_rules]]` in place across edits, insertions, removals and
/// reorders, keeping each surviving table's comments and preserving monotonic section positions.
fn patch_app_rules_tables(
    tables: &mut toml_edit::ArrayOfTables,
    olds: &[toml::Value],
    news: &[toml::Value],
) -> anyhow::Result<()> {
    if news.is_empty() {
        tables.clear();
        return Ok(());
    }
    let Some(new_tables): Option<Vec<_>> = news.iter().map(toml::Value::as_table).collect() else {
        anyhow::bail!("An app rule is not a table");
    };
    let sources = pair_app_rules(olds, news);
    let orig_positions: Vec<_> = tables.iter().map(Table::position).collect();
    let mut texts: Vec<_> = std::mem::take(tables).into_iter().map(Some).collect();
    let mut prev_old = None;
    let mut reordered = false;
    for old_idx in sources.iter().flatten().copied() {
        if prev_old.is_some_and(|prev| old_idx < prev) {
            reordered = true;
            break;
        }
        prev_old = Some(old_idx);
    }
    let mut built: Vec<(Option<usize>, Table)> = Vec::with_capacity(news.len());
    for (source, new_rule) in sources.into_iter().zip(new_tables) {
        match source.and_then(|old| Some((olds[old].as_table()?, texts[old].take()?))) {
            Some((old, mut text)) => {
                edit_table(&mut text, old, new_rule)?;
                built.push((source, text));
            }
            None => {
                let rule = toml::Value::Table(new_rule.clone());
                let value = rule.serialize(toml_edit::ser::ValueSerializer::new())?;
                let toml_edit::Value::InlineTable(rule) = value else {
                    anyhow::bail!("An app rule is not a table");
                };
                built.push((None, rule.into_table()));
            }
        }
    }
    if reordered {
        let last_pos = orig_positions.iter().rev().flatten().copied().next();
        for (idx, (_, tbl)) in built.iter_mut().enumerate() {
            if let Some(pos) = orig_positions.get(idx).copied().flatten().or(last_pos) {
                set_table_tree_position(tbl, pos);
            }
        }
    } else {
        let mut next_pos: Option<isize> = None;
        for (source, tbl) in built.iter_mut().rev() {
            if source.is_some() {
                next_pos = tbl.position();
                if let Some(pos) = next_pos {
                    set_table_tree_position(tbl, pos);
                }
            } else if let Some(pos) = next_pos {
                set_table_tree_position(tbl, pos);
            }
        }
        let mut prev_pos: Option<isize> = None;
        for (_, tbl) in &mut built {
            if let Some(pos) = tbl.position() {
                prev_pos = Some(pos);
            } else if let Some(pos) = prev_pos {
                set_table_tree_position(tbl, pos);
            }
        }
    }
    for (_, tbl) in built {
        tables.push(tbl);
    }
    Ok(())
}

/// Keeps nested subtables (e.g. `[virtual_workspaces.app_rules.position]`) attached to their
/// owning table when tables are reordered or shifted across interleaved sections.
fn set_table_tree_position(table: &mut Table, pos: isize) {
    table.set_position(pos);
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(sub) => set_table_tree_position(sub, pos),
            Item::ArrayOfTables(subs) => {
                for sub in subs.iter_mut() {
                    set_table_tree_position(sub, pos);
                }
            }
            _ => {}
        }
    }
}

/// Patches an inline `app_rules = [ ... ]` array by decomposing `toml_edit`'s boundary trivia into
/// opening, per-element (leading / pre-comma / post-comma), and closing slots before reassembly.
fn patch_app_rules_array(
    old_array: Option<&toml_edit::Array>,
    olds: &[toml::Value],
    news: &[toml::Value],
) -> anyhow::Result<toml_edit::Array> {
    let mut trivia = match old_array {
        Some(old) => InlineArrayTrivia::from_array(old),
        None => InlineArrayTrivia::empty(),
    };
    let sources = if trivia.elements.len() == olds.len() {
        pair_app_rules(olds, news)
    } else {
        vec![None; news.len()]
    };
    let mut old_slots: Vec<_> =
        std::mem::take(&mut trivia.elements).into_iter().map(Some).collect();
    let mut new_slots = Vec::with_capacity(news.len());
    for (source, new_val) in sources.into_iter().zip(news) {
        if let Some(old_idx) = source
            && let Some(mut slot) = old_slots.get_mut(old_idx).and_then(Option::take)
        {
            slot.value = edit_value(&slot.value, &olds[old_idx], new_val)?;
            new_slots.push(slot);
        } else {
            let value = new_val.serialize(toml_edit::ser::ValueSerializer::new())?;
            let (on_new_line, leading) = if trivia.multiline {
                (true, "\t".to_string())
            } else {
                (false, " ".to_string())
            };
            new_slots.push(ElementSlot {
                on_new_line,
                leading,
                value,
                pre_comma_suffix: String::new(),
                after_comma: String::new(),
            });
        }
    }
    Ok(trivia.into_array(new_slots))
}

struct ElementSlot {
    on_new_line: bool,
    leading: String,
    value: toml_edit::Value,
    pre_comma_suffix: String,
    after_comma: String,
}

struct InlineArrayTrivia {
    nl: &'static str,
    multiline: bool,
    trailing_comma: bool,
    opening: String,
    closing: String,
    closing_on_new_line: bool,
    elements: Vec<ElementSlot>,
}

fn split_first_line(s: &str) -> (&str, Option<&str>) {
    match s.split_once('\n') {
        Some((line, rest)) => (line.strip_suffix('\r').unwrap_or(line), Some(rest)),
        None => (s, None),
    }
}

impl InlineArrayTrivia {
    fn empty() -> Self {
        Self {
            nl: "\n",
            multiline: true,
            trailing_comma: false,
            opening: String::new(),
            closing: String::new(),
            closing_on_new_line: false,
            elements: Vec::new(),
        }
    }

    fn from_array(old: &toml_edit::Array) -> Self {
        let trailing = old.trailing().as_str().unwrap_or("");
        let any_trivia = |needle: &str| {
            trailing.contains(needle)
                || old.iter().any(|v| {
                    [v.decor().prefix(), v.decor().suffix()]
                        .into_iter()
                        .flatten()
                        .any(|s| s.as_str().is_some_and(|s| s.contains(needle)))
                })
        };
        let nl = if any_trivia("\r\n") { "\r\n" } else { "\n" };
        let trailing_comma = old.trailing_comma();
        let multiline = old.is_empty() || any_trivia("\n");

        if old.is_empty() {
            let (opening, closing, closing_on_new_line) = match split_first_line(trailing) {
                (line, Some(rest)) => (line.to_string(), rest.to_string(), true),
                (line, None) => (String::new(), line.to_string(), false),
            };
            return Self {
                nl,
                multiline,
                trailing_comma: false,
                opening,
                closing,
                closing_on_new_line,
                elements: Vec::new(),
            };
        }

        let raw: Vec<_> = old
            .iter()
            .map(|v| {
                let prefix = v.decor().prefix().and_then(|s| s.as_str()).unwrap_or("").to_string();
                let suffix = v.decor().suffix().and_then(|s| s.as_str()).unwrap_or("").to_string();
                let mut clean = v.clone();
                clean.decor_mut().clear();
                (prefix, suffix, clean)
            })
            .collect();
        let n = raw.len();
        let mut elements = Vec::with_capacity(n);
        let (opening, first_on_new_line, first_leading) = match split_first_line(&raw[0].0) {
            (line, Some(rest)) => (line.to_string(), true, rest.to_string()),
            (line, None) => (String::new(), false, line.to_string()),
        };

        let mut next_on_new_line = first_on_new_line;
        let mut next_leading = first_leading;
        let mut closing = String::new();
        let mut closing_on_new_line = false;

        for (i, (_, suffix, value)) in raw.iter().enumerate() {
            let on_new_line = next_on_new_line;
            let leading = std::mem::take(&mut next_leading);
            let (pre_comma_suffix, after_comma) = if i + 1 < n {
                let (after, next_nl, next_lead) = match split_first_line(&raw[i + 1].0) {
                    (line, Some(rest)) => (line.to_string(), true, rest.to_string()),
                    (line, None) => (String::new(), false, line.to_string()),
                };
                next_on_new_line = next_nl;
                next_leading = next_lead;
                (suffix.clone(), after)
            } else if trailing_comma {
                let after = match split_first_line(trailing) {
                    (line, Some(rest)) => {
                        closing = rest.to_string();
                        closing_on_new_line = true;
                        line.to_string()
                    }
                    (line, None) => {
                        closing = line.to_string();
                        closing_on_new_line = false;
                        String::new()
                    }
                };
                (suffix.clone(), after)
            } else {
                let tail = format!("{suffix}{trailing}");
                let pre = match split_first_line(&tail) {
                    (line, Some(rest)) => {
                        closing = rest.to_string();
                        closing_on_new_line = true;
                        if line.contains('#') {
                            format!("{line}{nl}")
                        } else {
                            String::new()
                        }
                    }
                    (line, None) => {
                        closing = String::new();
                        closing_on_new_line = false;
                        line.to_string()
                    }
                };
                (pre, String::new())
            };
            elements.push(ElementSlot {
                on_new_line,
                leading,
                value: value.clone(),
                pre_comma_suffix,
                after_comma,
            });
        }

        Self {
            nl,
            multiline,
            trailing_comma,
            opening,
            closing,
            closing_on_new_line,
            elements,
        }
    }

    fn into_array(self, new_slots: Vec<ElementSlot>) -> toml_edit::Array {
        let mut array = toml_edit::Array::new();
        let nl = self.nl;
        if new_slots.is_empty() {
            array.set_trailing_comma(false);
            if self.opening.contains('#') || self.closing.contains('#') {
                if self.closing_on_new_line {
                    array.set_trailing(format!("{}{nl}{}", self.opening, self.closing));
                } else {
                    array.set_trailing(format!("{}{}", self.opening, self.closing));
                }
            }
            return array;
        }

        let last = new_slots.len() - 1;
        let trailing_comma = self.trailing_comma || new_slots[last].after_comma.contains('#');
        array.set_trailing_comma(trailing_comma);

        let mut prev_after_comma = self.opening;
        let mut final_suffix_ends_nl = false;
        let mut final_after_comma = String::new();

        for (index, mut slot) in new_slots.into_iter().enumerate() {
            let prefix = if slot.on_new_line || !prev_after_comma.is_empty() {
                format!("{prev_after_comma}{nl}{}", slot.leading)
            } else if index > 0 && slot.leading.is_empty() {
                " ".to_string()
            } else {
                slot.leading
            };
            slot.value.decor_mut().set_prefix(prefix);

            let suffix = if index == last && !trailing_comma {
                if slot.pre_comma_suffix.contains('\n')
                    && slot.pre_comma_suffix.chars().all(char::is_whitespace)
                {
                    String::new()
                } else if slot.pre_comma_suffix.contains('\n') {
                    slot.pre_comma_suffix.trim_end_matches([' ', '\t']).to_string()
                } else {
                    slot.pre_comma_suffix
                }
            } else {
                slot.pre_comma_suffix
            };
            if index == last {
                final_suffix_ends_nl = suffix.ends_with('\n');
                final_after_comma = slot.after_comma;
            } else {
                prev_after_comma = slot.after_comma;
            }
            slot.value.decor_mut().set_suffix(suffix);
            array.push_formatted(slot.value);
        }

        let trailing = if trailing_comma {
            if self.closing_on_new_line || !final_after_comma.is_empty() || self.multiline {
                format!("{final_after_comma}{nl}{}", self.closing)
            } else {
                self.closing
            }
        } else if self.closing_on_new_line {
            if final_suffix_ends_nl {
                self.closing
            } else {
                format!("{nl}{}", self.closing)
            }
        } else if self.multiline && !final_suffix_ends_nl && self.closing.is_empty() {
            nl.to_string()
        } else {
            self.closing
        };
        array.set_trailing(trailing);
        array
    }
}

/// Pairs each new app rule with at most one old rule across edits, insertions, removals and
/// reorders: longest order-preserving exact matches first, then reordered exact matches, then
/// order-preserving best-likeness edits (ignoring serde's implicit `focus = false` default).
fn pair_app_rules(olds: &[toml::Value], news: &[toml::Value]) -> Vec<Option<usize>> {
    let mut best = vec![vec![0usize; news.len() + 1]; olds.len() + 1];
    for i in (0..olds.len()).rev() {
        for j in (0..news.len()).rev() {
            best[i][j] = if olds[i] == news[j] {
                best[i + 1][j + 1] + 1
            } else {
                best[i + 1][j].max(best[i][j + 1])
            };
        }
    }
    let mut matched = vec![None; news.len()];
    let mut used = vec![false; olds.len()];
    let (mut i, mut j) = (0, 0);
    while i < olds.len() && j < news.len() {
        if olds[i] == news[j] && best[i][j] == best[i + 1][j + 1] + 1 {
            matched[j] = Some(i);
            used[i] = true;
            i += 1;
            j += 1;
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    for (j, slot) in matched.iter_mut().enumerate() {
        if slot.is_none()
            && let Some(old_i) = (0..olds.len()).find(|&i| !used[i] && olds[i] == news[j])
        {
            *slot = Some(old_i);
            used[old_i] = true;
        }
    }
    let rem_old: Vec<usize> = (0..olds.len()).filter(|&i| !used[i]).collect();
    let rem_new: Vec<usize> = (0..news.len()).filter(|&j| matched[j].is_none()).collect();
    if !rem_old.is_empty() && !rem_new.is_empty() {
        type EditScore = (usize, usize, isize, usize);
        let add = |(a, b, c, d): EditScore, (w, x, y, z): EditScore| (a + w, b + x, c + y, d + z);
        let same_len = olds.len() == news.len();
        let is_default_focus =
            |k: &str, v: &toml::Value| k == "focus" && v.as_bool() == Some(false);
        let score = |oi: usize, nj: usize| -> Option<EditScore> {
            let (old, new) = (olds[oi].as_table()?, news[nj].as_table()?);
            let shared = old
                .iter()
                .filter(|(k, v)| !is_default_focus(k, v) && new.get(k.as_str()) == Some(*v))
                .count();
            if shared == 0 && !(same_len && oi == nj) {
                return None;
            }
            let changed = old
                .keys()
                .chain(new.keys().filter(|k| !old.contains_key(*k)))
                .filter(|k| old.get(*k) != new.get(*k))
                .count();
            Some((shared, 1, -(changed as isize), usize::from(oi == nj)))
        };
        let mut dp = vec![vec![(0, 0, 0, 0); rem_new.len() + 1]; rem_old.len() + 1];
        for i in (0..rem_old.len()).rev() {
            for j in (0..rem_new.len()).rev() {
                let skip = dp[i + 1][j].max(dp[i][j + 1]);
                dp[i][j] = match score(rem_old[i], rem_new[j]) {
                    Some(s) => skip.max(add(dp[i + 1][j + 1], s)),
                    None => skip,
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < rem_old.len() && j < rem_new.len() {
            if score(rem_old[i], rem_new[j]).is_some_and(|s| dp[i][j] == add(dp[i + 1][j + 1], s)) {
                matched[rem_new[j]] = Some(rem_old[i]);
                i += 1;
                j += 1;
            } else if dp[i][j] == dp[i + 1][j] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    matched
}

/// `table`, which read as `before`, edited to read as `after`, part by part (`edit_value`).
fn edit_table(
    table: &mut dyn TableLike,
    before: &toml::map::Map<String, toml::Value>,
    after: &toml::map::Map<String, toml::Value>,
) -> anyhow::Result<()> {
    let mut removed_notes: Vec<(Option<String>, String)> = Vec::new();
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        let next = table
            .iter()
            .skip_while(|(name, _)| *name != key.as_str())
            .nth(1)
            .map(|(name, _)| name.to_string());
        let mut notes = String::new();
        if let Some(existing_key) = table.key(key) {
            collect_decor_comments(&mut notes, existing_key.dotted_decor());
            collect_decor_comments(&mut notes, existing_key.leaf_decor());
        }
        if let Some(removed) = table.remove(key) {
            collect_item_comments(&mut notes, &removed);
        }
        if !notes.is_empty() {
            let anchor = if key == "position" && after.contains_key("floating") {
                Some("floating".to_string())
            } else {
                next
            };
            removed_notes.push((anchor, notes));
        }
    }
    for (key, new) in after {
        let old = before.get(key);
        if old == Some(new) {
            continue;
        }
        let value = match (old, table.get(key).and_then(Item::as_value)) {
            (Some(old), Some(text)) => edit_value(text, old, new)?,
            _ => new.serialize(toml_edit::ser::ValueSerializer::new())?,
        };
        insert_value(table, key, value);
    }
    for (anchor, notes) in removed_notes {
        let target = anchor
            .filter(|name| table.contains_key(name))
            .or_else(|| table.iter().next().map(|(name, _)| name.to_string()));
        if let Some(name) = target
            && let Some(mut key) = table.key_mut(&name)
        {
            let decor = key.leaf_decor_mut();
            let prefix = decor.prefix().and_then(|p| p.as_str()).unwrap_or("");
            decor.set_prefix(format!("{notes}{prefix}"));
        }
    }
    Ok(())
}

fn collect_raw_comments(notes: &mut String, text: &str) {
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            notes.push_str(trimmed.trim_end());
            notes.push('\n');
        }
    }
}

fn collect_decor_comments(notes: &mut String, decor: &toml_edit::Decor) {
    if let Some(prefix) = decor.prefix().and_then(toml_edit::RawString::as_str) {
        collect_raw_comments(notes, prefix);
    }
    if let Some(suffix) = decor.suffix().and_then(toml_edit::RawString::as_str) {
        collect_raw_comments(notes, suffix);
    }
}

fn collect_value_comments(notes: &mut String, value: &toml_edit::Value) {
    if let Some(prefix) = value.decor().prefix().and_then(toml_edit::RawString::as_str) {
        collect_raw_comments(notes, prefix);
    }
    match value {
        toml_edit::Value::InlineTable(inline) => {
            for (name, child) in inline.iter() {
                if let Some(key) = inline.key(name) {
                    collect_decor_comments(notes, key.dotted_decor());
                    collect_decor_comments(notes, key.leaf_decor());
                }
                collect_value_comments(notes, child);
            }
            if let Some(preamble) = inline.preamble().as_str() {
                collect_raw_comments(notes, preamble);
            }
        }
        toml_edit::Value::Array(array) => {
            for child in array.iter() {
                collect_value_comments(notes, child);
            }
            if let Some(trailing) = array.trailing().as_str() {
                collect_raw_comments(notes, trailing);
            }
        }
        _ => {}
    }
    if let Some(suffix) = value.decor().suffix().and_then(toml_edit::RawString::as_str) {
        collect_raw_comments(notes, suffix);
    }
}

fn collect_table_comments(notes: &mut String, sub: &Table) {
    collect_decor_comments(notes, sub.decor());
    for (name, child) in sub.iter() {
        if let Some(key) = sub.key(name) {
            collect_decor_comments(notes, key.dotted_decor());
            collect_decor_comments(notes, key.leaf_decor());
        }
        collect_item_comments(notes, child);
    }
}

fn collect_item_comments(notes: &mut String, item: &Item) {
    match item {
        Item::Value(value) => collect_value_comments(notes, value),
        Item::Table(sub) => collect_table_comments(notes, sub),
        Item::ArrayOfTables(tables) => {
            for sub in tables.iter() {
                collect_table_comments(notes, sub);
            }
        }
        Item::None => {}
    }
}

/// A value with every keymap a command switches to left out, so a keymap's bindings compare the
/// same across keymap renames.
fn without_modes(value: &toml::Value) -> toml::Value {
    match value {
        toml::Value::Table(table) => toml::Value::Table(
            (table.iter())
                .filter(|(key, _)| *key != "binding_mode")
                .map(|(key, value)| (key.clone(), without_modes(value)))
                .collect(),
        ),
        toml::Value::Array(items) => toml::Value::Array(items.iter().map(without_modes).collect()),
        value => value.clone(),
    }
}

/// Whether `text` is spelled as it reads (`value`): read raw, it is that value, so no removed
/// name in it reads as another.
fn reads_as_written(text: &toml_edit::Value, value: &toml::Value) -> bool {
    let mut text = text.clone();
    text.decor_mut().clear();
    toml::from_str::<toml::map::Map<String, toml::Value>>(&format!("v = {text}"))
        .is_ok_and(|read| read.get("v") == Some(value))
}

/// Pairs each new workspace rule with the old rule it keeps or edits, in order, so rules an edit
/// leaves alone keep their own text and place. An edit changes rules in place, removes them or
/// adds them; it never reorders them, nor moves a rule to another workspace (as on main, a rule
/// given another workspace is a new one). So the pairing is the order-keeping one with the most
/// unchanged rules, then the most edited rules, then the most properties the edited ones still
/// have, then the fewest changed properties. A rule keeps its workspace when its selector is the
/// same, or names the same workspace after that workspace's rename by the old and new `names`.
/// A selector naming the workspace by a name the edit's renames gave to another one names that one.
/// Among equal pairings a rule pairs with the first old rule it can, so of equal old rules the one
/// an edit moved or removed is the later one.
pub(super) fn pair_rules(
    old: &[toml::Value],
    new: &[toml::Value],
    names: [Option<Vec<toml::Value>>; 2],
) -> Vec<Option<usize>> {
    // (unchanged rules, edited rules, properties the edited ones still have, minus the properties
    // they change), compared in order.
    type Score = (usize, usize, usize, isize);
    let add = |(a, b, c, d): Score, (w, x, y, z): Score| (a + w, b + x, c + y, d + z);
    // The workspace a renamed name selected, by its old name and its new name or index.
    let renamed = |before: Option<&toml::Value>, after: Option<&toml::Value>| {
        let (Some(old_names), Some(new_names)) = (&names[0], &names[1]) else {
            return false;
        };
        let Some(index) = old_names.iter().position(|name| Some(name) == before) else {
            return false;
        };
        let new_name = new_names.get(index);
        new_name != old_names.get(index)
            && (after == new_name
                || after.and_then(toml::Value::as_integer) == i64::try_from(index).ok())
    };
    // The workspace a selector names, by index, under `names`.
    let index_of = |selector: Option<&toml::Value>, names: &Option<Vec<toml::Value>>| {
        let selector = selector?;
        selector
            .as_integer()
            .and_then(|index| usize::try_from(index).ok())
            .or_else(|| names.as_ref()?.iter().position(|name| name == selector))
    };
    let score = |old: &toml::Value, new: &toml::Value| -> Option<Score> {
        let (before, after) = (old.get("workspace"), new.get("workspace"));
        // A name the renames gave to another workspace selects that one now.
        if let (Some(was), Some(is)) = (index_of(before, &names[0]), index_of(after, &names[1]))
            && was != is
        {
            return None;
        }
        if old == new {
            return Some((1, 0, 0, 0));
        }
        let (old, new) = (old.as_table()?, new.as_table()?);
        if before != after && !renamed(before, after) {
            return None;
        }
        let changed = (old.keys().chain(new.keys().filter(|key| !old.contains_key(*key))))
            .filter(|key| *key != "workspace" && old.get(*key) != new.get(*key))
            .count();
        if changed == 0 {
            return Some((1, 0, 0, 0));
        }
        let kept = old.keys().filter(|key| new.contains_key(*key)).count();
        Some((0, 1, kept, -(changed as isize)))
    };
    // The best score for old[i..] against new[j..].
    let mut best = vec![vec![(0, 0, 0, 0); new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            let skip = best[i + 1][j].max(best[i][j + 1]);
            best[i][j] = match score(&old[i], &new[j]) {
                Some(s) => skip.max(add(best[i + 1][j + 1], s)),
                None => skip,
            };
        }
    }
    let mut matched = vec![None; new.len()];
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        if score(&old[i], &new[j]).is_some_and(|s| best[i][j] == add(best[i + 1][j + 1], s)) {
            matched[j] = Some(i);
            (i, j) = (i + 1, j + 1);
        } else if best[i][j] == best[i + 1][j] {
            i += 1;
        } else {
            j += 1;
        }
    }
    matched
}

// Commented examples provide insertion anchors, never semantic values.
fn insert_value(table: &mut dyn TableLike, key: &str, value: toml_edit::Value) {
    if let Some(existing) = table.get_mut(key) {
        *existing = Item::Value(value);
        return;
    }
    let anchor = table.iter().find_map(|(name, _)| {
        let prefix = table.key(name)?.leaf_decor().prefix()?.as_str()?;
        let mut end = 0;
        for line in prefix.split_inclusive('\n') {
            end += line.len();
            if line.trim_start().strip_prefix('#').is_some_and(|comment| {
                comment
                    .trim_start()
                    .strip_prefix(key)
                    .is_some_and(|rest| rest.trim_start().starts_with('='))
            }) {
                return Some((
                    name.to_string(),
                    prefix[..end].to_string(),
                    prefix[end..].to_string(),
                ));
            }
        }
        None
    });
    if let Some((anchor, leading, remaining)) = anchor {
        let tail: Vec<_> = table
            .iter()
            .skip_while(|(name, _)| *name != anchor)
            .map(|(name, item)| (table.key(name).unwrap().clone(), item.clone()))
            .collect();
        for (key, _) in &tail {
            table.remove(key.get());
        }
        table.insert(key, Item::Value(value));
        table.key_mut(key).unwrap().leaf_decor_mut().set_prefix(leading);
        for (mut old_key, item) in tail {
            if old_key.get() == anchor {
                old_key.leaf_decor_mut().set_prefix(remaining.clone());
            }
            table.entry_format(&old_key).or_insert(item);
        }
        return;
    }
    table.insert(key, Item::Value(value));
}

fn remove_value(table: &mut dyn TableLike, key: &str) {
    let prefix = table
        .key(key)
        .and_then(|key| key.leaf_decor().prefix())
        .and_then(|prefix| prefix.as_str())
        .unwrap_or("")
        .to_string();
    let next = table
        .iter()
        .skip_while(|(name, _)| *name != key)
        .nth(1)
        .map(|(name, _)| name.to_string());
    table.remove(key);
    if let Some(next) = next
        && !prefix.is_empty()
    {
        let mut key = table.key_mut(&next).unwrap();
        let suffix = key.leaf_decor().prefix().and_then(|prefix| prefix.as_str()).unwrap_or("");
        let combined = format!("{prefix}{suffix}");
        key.leaf_decor_mut().set_prefix(combined);
    }
}
