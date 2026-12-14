// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.

//! Settings edits over a corpus of 9,000-odd configs: every spelling of the removed layouts, in
//! tables, dotted keys, enum tables and positional containers, with rules and key bindings. A
//! no-op edit, Settings' JSON and an unrelated edit leave each config's text and meaning alone.
use super::{Config, ConfigDocument, ConfigSource};
use crate::model::virtual_workspace::WorkspaceStore;
use crate::sys::screen::SpaceId;

mod corpus {
    pub fn generate_corpus(setup_toml: &str, default_toml: &str) -> Vec<(String, String)> {
        let mut corpus = Vec::new();
        corpus.push((
            "origin/main:setup/rift/config.toml".into(),
            setup_toml.to_string(),
        ));
        corpus.push(("origin/main:rift.default.toml".into(), default_toml.to_string()));

        let all_modes: &[Option<&str>] = &[
            None,
            Some("traditional"),
            Some("stack"),
            Some("bsp"),
            Some("master_stack"),
            Some("scrolling"),
            Some("floating"),
        ];

        let selectors_full = ["0", "\"one\"", "1", "\"two\"", "2", "\"three\""];
        let layouts_full = [
            "traditional",
            "stack",
            "bsp",
            "master_stack",
            "scrolling",
            "floating",
        ];

        // 0 rules across all modes (inline & dotted & inline-table forms)
        for &mode in all_modes {
            let mode_line = mode.map_or(String::new(), |m| format!("mode = \"{m}\"\n"));
            corpus.push((
                format!("0rules_mode={mode:?}"),
                format!(
                    "[settings.layout]\n{mode_line}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\n[keys]\n"
                ),
            ));
            if let Some(m) = mode {
                corpus.push((
                    format!("0rules_dotted_mode={m}"),
                    format!(
                        "settings.layout.mode = \"{m}\"\n[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\n[keys]\n"
                    ),
                ));
                corpus.push((
                    format!("0rules_inlinetable_mode={m}"),
                    format!(
                        "settings = {{ layout = {{ mode = \"{m}\" }} }}\n[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\n[keys]\n"
                    ),
                ));
            }
        }

        // Build rule atoms: (label, inline_fields, table_lines)
        let make_rule = |sel: &str,
                         layout: Option<&str>,
                         display: Option<&str>,
                         display_first: bool|
         -> (String, String, String) {
            let mut parts = vec![format!("workspace = {sel}")];
            let mut lines = vec![format!("workspace = {sel}")];
            if display_first {
                if let Some(d) = display {
                    parts.push(format!("display = {d}"));
                    lines.push(format!("display = {d}"));
                }
                if let Some(l) = layout {
                    parts.push(format!("layout = \"{l}\""));
                    lines.push(format!("layout = \"{l}\""));
                }
            } else {
                if let Some(l) = layout {
                    parts.push(format!("layout = \"{l}\""));
                    lines.push(format!("layout = \"{l}\""));
                }
                if let Some(d) = display {
                    parts.push(format!("display = {d}"));
                    lines.push(format!("display = {d}"));
                }
            }
            let label = format!("({sel},l={layout:?},d={display:?},df={display_first})");
            (label, format!("{{ {} }}", parts.join(", ")), lines.join("\n"))
        };

        // 1 rule: cross all modes x all selectors x all payloads (inline & AOT)
        let mut rules_1 = Vec::new();
        for &sel in &selectors_full {
            rules_1.push(make_rule(sel, None, Some("\"builtin\""), false));
            for &l in &layouts_full {
                rules_1.push(make_rule(sel, Some(l), None, false));
                rules_1.push(make_rule(sel, Some(l), Some("\"builtin\""), false));
                rules_1.push(make_rule(sel, Some(l), Some("[\"builtin\", \"right\"]"), true));
            }
        }
        for &mode in all_modes {
            let mode_line = mode.map_or(String::new(), |m| format!("mode = \"{m}\"\n"));
            for (idx, (rlabel, inline, aot)) in rules_1.iter().enumerate() {
                corpus.push((
                    format!("1rule_inline_m={mode:?}_{rlabel}"),
                    format!(
                        "[settings.layout]\n{mode_line}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\nworkspace_rules = [\n  {inline},\n]\n[keys]\n"
                    ),
                ));
                if idx % 3 == 0 {
                    corpus.push((
                        format!("1rule_aot_m={mode:?}_{rlabel}"),
                        format!(
                            "[settings.layout]\n{mode_line}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\n[[virtual_workspaces.workspace_rules]]\n{aot}\n[keys]\n"
                        ),
                    ));
                }
            }
        }

        // 2 rules: cross all modes x focused rules (index 0, name "one", index 1, name "two") x payloads
        let mut rules_2 = Vec::new();
        for &sel in &["0", "\"one\"", "1", "\"two\""] {
            rules_2.push(make_rule(sel, None, Some("\"builtin\""), false));
            for &l in &[
                "traditional",
                "stack",
                "bsp",
                "master_stack",
                "scrolling",
                "floating",
            ] {
                rules_2.push(make_rule(sel, Some(l), None, false));
            }
            rules_2.push(make_rule(sel, Some("floating"), Some("\"builtin\""), true));
            rules_2.push(make_rule(sel, Some("bsp"), Some("\"builtin\""), false));
        }
        // Subset for 2-rule cross product to keep total runtime fast (~10k configs)
        let rules_2_compact: Vec<_> = rules_2
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                // Keep all payloads for 0 and "one", and representative ones for 1 and "two"
                *i < 18 || *i % 2 == 0
            })
            .map(|(_, r)| r)
            .collect();

        for &mode in &[
            None,
            Some("traditional"),
            Some("stack"),
            Some("bsp"),
            Some("master_stack"),
            Some("scrolling"),
            Some("floating"),
        ] {
            let mode_line = mode.map_or(String::new(), |m| format!("mode = \"{m}\"\n"));
            for (i, r1) in rules_2_compact.iter().enumerate() {
                for (j, r2) in rules_2_compact.iter().enumerate() {
                    // Keep all pairs when mode is floating or either rule has floating, plus a stride sample of non-floating pairs
                    let involves_floating = mode == Some("floating")
                        || r1.0.contains("floating")
                        || r2.0.contains("floating");
                    if !involves_floating && (i + j) % 7 != 0 {
                        continue;
                    }
                    corpus.push((
                        format!("2rules_m={mode:?}_{}_{}", r1.0, r2.0),
                        format!(
                            "[settings.layout]\n{mode_line}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\nworkspace_rules = [\n  {},\n  {},\n]\n[keys]\n",
                            r1.1, r2.1
                        ),
                    ));
                }
            }
        }

        // 3 rules: cross key modes (bsp, traditional, scrolling, floating) x 3 rules targeting ws 0 ("one") & ws 1 ("two")
        let rules_3 = vec![
            make_rule("0", Some("floating"), None, false),
            make_rule("\"one\"", Some("floating"), Some("\"builtin\""), true),
            make_rule("0", Some("bsp"), None, false),
            make_rule("\"one\"", Some("scrolling"), None, false),
            make_rule("0", Some("traditional"), None, false),
            make_rule("\"one\"", Some("stack"), Some("\"builtin\""), false),
            make_rule("0", None, Some("\"builtin\""), false),
            make_rule("\"one\"", None, Some("[\"builtin\"]"), false),
            make_rule("1", Some("floating"), None, false),
            make_rule("\"two\"", Some("master_stack"), None, false),
        ];
        for &mode in &[None, Some("traditional"), Some("bsp"), Some("floating")] {
            let mode_line = mode.map_or(String::new(), |m| format!("mode = \"{m}\"\n"));
            for r1 in &rules_3 {
                for r2 in &rules_3 {
                    for (k, r3) in rules_3.iter().enumerate() {
                        let involves_floating = mode == Some("floating")
                            || r1.0.contains("floating")
                            || r2.0.contains("floating")
                            || r3.0.contains("floating");
                        if !involves_floating && k % 3 != 0 {
                            continue;
                        }
                        let use_aot = k == 0 && r1.0.contains("floating");
                        if use_aot {
                            corpus.push((
                                format!("3rules_aot_m={mode:?}_{}_{}_{}", r1.0, r2.0, r3.0),
                                format!(
                                    "[settings.layout]\n{mode_line}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\n[[virtual_workspaces.workspace_rules]]\n{}\n[[virtual_workspaces.workspace_rules]]\n{}\n[[virtual_workspaces.workspace_rules]]\n{}\n[keys]\n",
                                    r1.2, r2.2, r3.2
                                ),
                            ));
                        } else {
                            corpus.push((
                                format!("3rules_m={mode:?}_{}_{}_{}", r1.0, r2.0, r3.0),
                                format!(
                                    "[settings.layout]\n{mode_line}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\nworkspace_rules = [\n  {},\n  {},\n  {},\n]\n[keys]\n",
                                    r1.1, r2.1, r3.1
                                ),
                            ));
                        }
                    }
                }
            }
        }

        // Special edge cases: omitted workspace_names (default "Workspace 1"..), rule matching default name,
        // rule targeting out-of-range workspace index/name, mixed with mode = "floating"
        for &mode in &[Some("bsp"), Some("floating")] {
            let mode_line = mode.map_or(String::new(), |m| format!("mode = \"{m}\"\n"));
            corpus.push((
                format!("edge_default_names_m={mode:?}"),
                format!(
                    "[settings.layout]\n{mode_line}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_rules = [\n  {{ workspace = \"Workspace 1\", layout = \"scrolling\" }},\n  {{ workspace = 1, layout = \"floating\" }},\n  {{ workspace = \"Workspace 2\", display = \"builtin\" }},\n]\n[keys]\n"
                ),
            ));
            corpus.push((
                format!("edge_unmatched_floating_rule_m={mode:?}"),
                format!(
                    "[settings.layout]\n{mode_line}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = [\"one\", \"two\", \"three\"]\nworkspace_rules = [\n  {{ workspace = \"nonexistent\", layout = \"floating\" }},\n  {{ workspace = \"one\", layout = \"bsp\" }},\n  {{ workspace = 1, display = \"builtin\" }},\n]\n[keys]\n"
                ),
            ));
        }

        // Positional rule, with/without display, string and enum, next to a named rule.
        // Include a positional command in a sequence and another in a dotted mode.
        for &mode in all_modes {
            let global = mode.map_or(String::new(), |m| format!("mode = '{m}'\n"));
            for name in layouts_full {
                for layout in [
                    format!("'{name}'"),
                    format!("{{{name}={{}}}}"),
                    format!("{{{name}=[]}}"),
                ] {
                    for selector in ["0", "'one'", "1", "'two'"] {
                        for display in ["", ", 'builtin'", ", ['right', 'top']"] {
                            let rules = format!(
                                "  [{selector}, {layout}{display}], # positional\n  {{workspace='two', layout='floating'}}, # keep two\n  {{workspace=2, layout='stack', display='left'}}, # keep three"
                            );
                            corpus.push((
                                format!("pos:{mode:?}:{layout}:{selector}:{display}"),
                                format!("[settings.layout]\n{global}[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = ['one','two','three']\nworkspace_rules = [\n{rules}\n]\n[keys]\n'Alt + 1' = ['next_window', {{set_workspace_layout = [1, '{name}']}}]\n[binding_modes.'nav.edit']\n'Alt + 2' = {{set_workspace_layout = [2, '{name}']}}\n"),
                            ));
                        }
                    }
                }
            }
        }
        // Round 8: positional containers independently and together, mixed rule forms,
        // dotted enums, and key sequences as arrays of tables in a named mode.
        for default in layouts_full {
            for name in layouts_full {
                for (i, layout) in [
                    format!("'{name}'"),
                    format!("{{{name}={{}}}}"),
                    format!("{{{name}=[]}}"),
                ]
                .iter()
                .enumerate()
                {
                    for ps in [true, false] {
                        for pv in [true, false] {
                            let settings = if ps {
                                format!(
                                    "settings=[true,0.3,60.0,'linear',false,false,false,false,'top-to-bottom','Fn',true,[],{{mode='{default}'}}]\n"
                                )
                            } else {
                                format!("settings.layout.mode.{default} = {{}}\n")
                            };
                            let rows = format!(
                                "[\n  [0, {layout}],\n  {{workspace='two', layout={layout}}},\n  ['three', '{default}', 'builtin'],\n]"
                            );
                            let vw = if pv {
                                format!(
                                    "virtual_workspaces = ['global',true,3,true,true,false,false,false,false,['one','two','three'],0,false,[],{rows}]\n"
                                )
                            } else {
                                format!(
                                    "[virtual_workspaces]\ndefault_workspace_count = 3\nworkspace_names = ['one','two','three']\nworkspace_rules = {rows}\n"
                                )
                            };
                            corpus.push((format!("r8:{ps}:{pv}:{default}:{name}:{i}"),format!("{settings}{vw}[keys]\n[[binding_modes.'nav.edit'.'Alt + 1']]\nset_workspace_layout = {{workspace=2, mode='{name}'}}\n")));
                        }
                    }
                }
            }
        }
        corpus
    }
}

fn resolve_all(cfg: &Config) -> Vec<(String, String, bool)> {
    let mut store = WorkspaceStore::new_with_config(&cfg.virtual_workspaces, &cfg.settings.layout);
    let space = SpaceId::new(1);
    store
        .list_workspaces(space)
        .into_iter()
        .map(|(ws_id, name)| {
            (
                name,
                format!("{:?}", store[ws_id].layout_mode),
                store[ws_id].floating,
            )
        })
        .collect()
}

/// Check that `after` equals `before` byte-for-byte outside `settings.animate`
/// (allowing `animate = ...`, `settings.animate = ...`, `, animate = ...` inside an inline
/// `settings = { ... }` table, and an optional `[settings]` header if none existed).
fn diff_outside_animate(before: &str, after: &str) -> Option<String> {
    fn strip_animate(s: &str) -> Vec<String> {
        s.lines()
            .filter_map(|line| {
                let t = line.trim();
                if t.starts_with("animate =")
                    || t.starts_with("animate=")
                    || t.starts_with("settings.animate =")
                    || t.starts_with("settings.animate=")
                {
                    return None;
                }
                let cleaned = line
                    .replace(" , animate = true", "")
                    .replace(" , animate = false", "")
                    .replace(", animate = true", "")
                    .replace(", animate = false", "");
                Some(cleaned)
            })
            .collect()
    }
    let b_lines = strip_animate(before);
    let a_lines = strip_animate(after);
    if b_lines == a_lines {
        return None;
    }
    let had_settings_header = before.lines().any(|l| l.trim() == "[settings]");
    if !had_settings_header {
        let a_without_header: Vec<String> =
            a_lines.iter().filter(|l| l.trim() != "[settings]").cloned().collect();
        if b_lines == a_without_header {
            return None;
        }
    }
    Some(format!(
        "before_lines={} after_lines={}\nfirst diff:\n{:?}\nvs\n{:?}",
        b_lines.len(),
        a_lines.len(),
        b_lines,
        a_lines
    ))
}

#[test]
fn settings_edits_keep_every_config_s_meaning_and_text() {
    let setup_toml = include_str!("../../../setup/rift/config.toml");
    let default_toml = include_str!("../../../rift.default.toml");

    let items = corpus::generate_corpus(&setup_toml, &default_toml);
    let mut loaded = 0usize;
    let mut noop_file_diffs = Vec::new();
    let mut noop_resolve_diffs = Vec::new();
    let mut edit_errors = Vec::new();
    let mut edit_file_diffs = Vec::new();
    let mut edit_resolve_diffs = Vec::new();
    let mut json_roundtrip_diffs = Vec::new();
    let mut positional_rewrites = 0usize;

    for (id, toml_text) in &items {
        let (mut doc, cfg0) = match ConfigDocument::load(toml_text) {
            Ok(v) => {
                loaded += 1;
                v
            }
            Err(e) => {
                edit_errors.push(format!("LOAD_ERR id={id}: {e}"));
                continue;
            }
        };
        let res0 = resolve_all(&cfg0);

        // 0. JSON round-trip of loaded ConfigSource
        match doc.source() {
            Ok(source0) => match serde_json::to_value(&source0) {
                Ok(json) => match serde_json::from_value::<ConfigSource>(json.clone()) {
                    Ok(source_rt) => {
                        if source_rt == source0 {
                            let edited = doc.edited_from(source_rt.clone(), |_| Ok(())).unwrap();
                            assert_eq!(
                                edited.document.to_string(),
                                *toml_text,
                                "JSON changed text for {id}"
                            );
                            assert_eq!(
                                resolve_all(&edited.config),
                                res0,
                                "JSON changed meaning for {id}"
                            );
                        } else {
                            json_roundtrip_diffs.push(format!(
                                "JSON_RT_DIFF id={id}\norig_vw={:?}\nrt_vw={:?}\norig_layout={:?}\nrt_layout={:?}\njson={json}\ntoml:\n{toml_text}",
                                source0.virtual_workspaces,
                                source_rt.virtual_workspaces,
                                source0.settings.layout,
                                source_rt.settings.layout,
                            ));
                        }
                    }
                    Err(e) => json_roundtrip_diffs.push(format!(
                        "JSON_DESER_ERR id={id}: {e}\njson={json}\ntoml:\n{toml_text}"
                    )),
                },
                Err(e) => json_roundtrip_diffs
                    .push(format!("JSON_SER_ERR id={id}: {e}\ntoml:\n{toml_text}")),
            },
            Err(e) => edit_errors.push(format!("SOURCE_ERR id={id}: {e}\ntoml:\n{toml_text}")),
        }

        // 1. No-op update
        let cfg1 = match doc.update(|_| {}) {
            Ok(c) => c,
            Err(e) => {
                edit_errors.push(format!("NOOP_ERR id={id}: {e}\ntoml:\n{toml_text}"));
                continue;
            }
        };
        let saved1 = doc.to_string();
        if saved1 != *toml_text {
            noop_file_diffs.push(format!(
                "NOOP_FILE_DIFF id={id}\n--- before ---\n{toml_text}\n--- after ---\n{saved1}"
            ));
        }
        let res1 = resolve_all(&cfg1);
        let res1_reloaded = resolve_all(&Config::parse_validated(&saved1).unwrap());
        if res1 != res0 || res1_reloaded != res0 {
            noop_resolve_diffs.push(format!(
                "NOOP_RESOLVE_DIFF id={id} res0={res0:?} res1={res1:?} reloaded={res1_reloaded:?}"
            ));
        }

        // 2. Unrelated single-setting update: toggle settings.animate
        let cfg2 = match doc.update(|s| {
            s.settings.animate = !s.settings.animate;
        }) {
            Ok(c) => c,
            Err(e) => {
                edit_errors.push(format!("EDIT_ERR id={id}: {e}\ntoml:\n{toml_text}"));
                continue;
            }
        };
        assert_ne!(
            cfg2.settings.animate, cfg1.settings.animate,
            "animate not changed for {id}"
        );
        let saved2 = doc.to_string();
        if let Some(extra) = diff_outside_animate(toml_text, &saved2) {
            // A positional `settings` container has no keys to patch, so an edit writes it
            // again as a table, as origin/main does; its meaning is checked below.
            if toml_text.starts_with("settings=[") {
                positional_rewrites += 1;
            } else {
                edit_file_diffs.push(format!(
                "EDIT_FILE_DIFF id={id}\n{extra}\n--- before ---\n{toml_text}\n--- after ---\n{saved2}"
            ));
            }
        }
        let reloaded2 = match Config::parse_validated(&saved2) {
            Ok(c) => c,
            Err(e) => {
                edit_errors.push(format!("RELOAD_ERR id={id}: {e}\nsaved:\n{saved2}"));
                continue;
            }
        };
        let res2 = resolve_all(&cfg2);
        let res2_reloaded = resolve_all(&reloaded2);
        if res2 != res0 || res2_reloaded != res0 {
            edit_resolve_diffs.push(format!(
                "EDIT_RESOLVE_DIFF id={id} res0={res0:?} res2={res2:?} reloaded={res2_reloaded:?}\nsaved:\n{saved2}"
            ));
        }
    }

    println!(
        "ROUNDTRIP_BLAST_RADIUS: total={} loaded={} errors={} noop_file_diffs={} noop_resolve_diffs={} edit_file_diffs={} edit_resolve_diffs={} json_roundtrip_diffs={} positional_rewrites={}",
        items.len(),
        loaded,
        edit_errors.len(),
        noop_file_diffs.len(),
        noop_resolve_diffs.len(),
        edit_file_diffs.len(),
        edit_resolve_diffs.len(),
        json_roundtrip_diffs.len(),
        positional_rewrites,
    );
    for list in [
        &edit_errors,
        &noop_file_diffs,
        &noop_resolve_diffs,
        &edit_file_diffs,
        &edit_resolve_diffs,
        &json_roundtrip_diffs,
    ] {
        for item in list.iter().take(5) {
            eprintln!("=== FINDING ===\n{item}");
        }
    }
    assert!(
        edit_errors.is_empty()
            && noop_file_diffs.is_empty()
            && noop_resolve_diffs.is_empty()
            && edit_file_diffs.is_empty()
            && edit_resolve_diffs.is_empty()
            && json_roundtrip_diffs.is_empty(),
        "Round-trip blast-radius found failures"
    );
}
