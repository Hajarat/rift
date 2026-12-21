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
        // App rules written as an array of tables stay so when rules are only edited in place or
        // added, each table keeping its comments.
        if key == "app_rules"
            && let Some(tables) = table.get_mut(actual).and_then(Item::as_array_of_tables_mut)
            && let (Some(olds), Some(news)) =
                (before.get(key).and_then(toml::Value::as_array), new.as_array())
            && let Some(sources) = edited_or_added(olds, news)
            && tables.len() == olds.len()
        {
            let mut texts: Vec<_> = std::mem::take(tables).into_iter().map(Some).collect();
            for (source, new) in sources {
                match source.and_then(|old| Some((olds[old].as_table()?, texts[old].take()?))) {
                    Some((old, mut text)) => {
                        edit_table(&mut text, old, new)?;
                        tables.push(text);
                    }
                    None => {
                        let rule = toml::Value::Table(new.clone());
                        let value = rule.serialize(toml_edit::ser::ValueSerializer::new())?;
                        let toml_edit::Value::InlineTable(rule) = value else {
                            anyhow::bail!("An app rule is not a table");
                        };
                        tables.push(rule.into_table());
                    }
                }
            }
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
            // An app rule edited in its place keeps its text, comments included, unless it
            // still stands unchanged elsewhere.
            let edits = (key == "app_rules")
                .then(|| old_values.and_then(|olds| edited_or_added(olds, new_values)))
                .flatten();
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
                } else if let Some(&(Some(old_index), _)) =
                    edits.as_ref().and_then(|e| e.get(index))
                    && let Some(text) = old_array.and_then(|array| array.get(old_index))
                    && let Some(old) = old_values.and_then(|values| values.get(old_index))
                {
                    *element = edit_value(text, old, &new_values[index])?;
                } else if matches!(
                    key.as_str(),
                    "workspace_names" | "app_rules" | "workspace_rules"
                ) {
                    element.decor_mut().set_prefix("\n\t");
                }
            }
            if matches!(key.as_str(), "workspace_names" | "app_rules" | "workspace_rules")
                && !array.is_empty()
            {
                if key == "app_rules"
                    && let (Some(old), Some(edits)) = (old_array, edits)
                {
                    keep_rule_comments(array, old, edits.iter().map(|(index, _)| index.is_none()));
                } else if let Some(old) =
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

/// toml_edit stores a comment after a comma on the *next* element (or closing bracket).
/// Split that first line from the following rule's leading comments at each insertion.
fn keep_rule_comments(
    array: &mut toml_edit::Array,
    old: &toml_edit::Array,
    added: impl Iterator<Item = bool>,
) {
    array.set_trailing_comma(old.trailing_comma());
    array.set_trailing(old.trailing().clone());
    let mut first = None;
    for (index, inserted) in added.chain([false]).enumerate() {
        if inserted {
            first.get_or_insert(index);
            continue;
        }
        let Some(start) = first.take() else { continue };
        let prefix = |v: &toml_edit::Value| {
            v.decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_string()
        };
        let text = if let Some(next) = array.get(index) {
            prefix(next)
        } else if !old.trailing_comma()
            && let Some(last) = start.checked_sub(1).and_then(|i| array.get_mut(i))
        {
            // With no final comma the same comment belongs to the old last value.
            let decor = last.decor_mut();
            let suffix = decor.suffix().and_then(|s| s.as_str()).unwrap_or("").to_string();
            let (line, rest) = suffix.split_once('\n').unwrap_or((&suffix, ""));
            if line.contains('#') {
                decor.set_suffix(format!("{line}\n"));
            } else {
                decor.set_suffix("");
            }
            format!("\n{rest}")
        } else {
            old.trailing().as_str().unwrap_or("").to_string()
        };
        let (line, rest) = text.split_once('\n').unwrap_or((&text, ""));
        if line.contains('#')
            && let Some(new) = array.get_mut(start)
        {
            new.decor_mut().set_prefix(format!("{line}\n\t"));
        }
        if let Some(next) = array.get_mut(index) {
            if line.contains('#') {
                next.decor_mut().set_prefix(format!("\n{rest}"));
            }
        } else {
            array.set_trailing(format!("\n{rest}"));
        }
    }
}

/// `news` as `olds` edited in place, with rules added among them: for each new rule, the old one
/// in its place, if any. The old rules keep their order, as many as can stay unchanged do, and an
/// edited rule pairs with the new rule that shares most of its parts. None where a rule went, or
/// where one changed but still stands elsewhere (it moved).
fn edited_or_added<'a>(
    olds: &[toml::Value],
    news: &'a [toml::Value],
) -> Option<Vec<(Option<usize>, &'a toml::map::Map<String, toml::Value>)>> {
    let tables: Vec<_> = news.iter().map(toml::Value::as_table).collect::<Option<_>>()?;
    if news.len() < olds.len() {
        return None;
    }
    let likeness = |old: &toml::Value, new: &toml::Value| {
        let shared = old.as_table().map_or(0, |old| {
            old.iter().filter(|(key, value)| new.get(key.as_str()) == Some(value)).count()
        });
        (usize::from(old == new), shared)
    };
    let sum = |(a, b): (usize, usize), (c, d): (usize, usize)| (a + c, b + d);
    // best[i][j]: the old rules from i on paired with the new ones from j on, as (rules left
    // unchanged, parts shared), most first.
    let mut best = vec![vec![(0, 0); news.len() + 1]; olds.len() + 1];
    for i in (0..olds.len()).rev() {
        for j in (0..news.len()).rev() {
            let paired = sum(likeness(&olds[i], &news[j]), best[i + 1][j + 1]);
            let added = if news.len() - j > olds.len() - i {
                best[i][j + 1]
            } else {
                (0, 0)
            };
            best[i][j] = paired.max(added);
        }
    }
    let mut sources = Vec::with_capacity(news.len());
    let mut i = 0;
    for j in 0..news.len() {
        // An old rule takes this place unless leaving it for a later one pairs better.
        let room = news.len() - j > olds.len() - i;
        let paired = i < olds.len()
            && (!room || sum(likeness(&olds[i], &news[j]), best[i + 1][j + 1]) >= best[i][j + 1]);
        if paired {
            // A rule that changed but still stands elsewhere has moved.
            if olds[i] != news[j] && news.contains(&olds[i]) {
                return None;
            }
            sources.push((Some(i), tables[j]));
            i += 1;
        } else {
            sources.push((None, tables[j]));
        }
    }
    Some(sources)
}

/// `table`, which read as `before`, edited to read as `after`, part by part (`edit_value`).
fn edit_table(
    table: &mut dyn TableLike,
    before: &toml::map::Map<String, toml::Value>,
    after: &toml::map::Map<String, toml::Value>,
) -> anyhow::Result<()> {
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        if key == "position" && after.contains_key("floating") {
            keep_position_notes(table);
            continue;
        }
        remove_value(table, key);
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
    Ok(())
}

/// A tile cannot keep its floating position. Keep the notes on that action with
/// the rule's floating key, including those on a separate position table.
fn keep_position_notes(table: &mut dyn TableLike) {
    fn collect(notes: &mut String, decor: &toml_edit::Decor) {
        for text in [decor.prefix(), decor.suffix()].into_iter().flatten() {
            for line in text.as_str().unwrap_or("").lines() {
                if line.trim_start().starts_with('#') {
                    notes.push_str(line);
                    notes.push('\n');
                }
            }
        }
    }
    let mut notes = String::new();
    if let Some(key) = table.key("position") {
        collect(&mut notes, key.leaf_decor());
    }
    match table.remove("position") {
        Some(Item::Value(value)) => collect(&mut notes, value.decor()),
        Some(Item::Table(position)) => {
            collect(&mut notes, position.decor());
            for (name, value) in &position {
                if let Some(key) = position.key(name) {
                    collect(&mut notes, key.leaf_decor());
                }
                if let Some(value) = value.as_value() {
                    collect(&mut notes, value.decor());
                }
            }
        }
        _ => {}
    }
    if !notes.is_empty()
        && let Some(mut key) = table.key_mut("floating")
    {
        let decor = key.leaf_decor_mut();
        let prefix = decor.prefix().and_then(|p| p.as_str()).unwrap_or("");
        decor.set_prefix(format!("{notes}{prefix}"));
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
