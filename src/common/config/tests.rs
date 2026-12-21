// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
use std::path::PathBuf;

use serde::Deserialize;

use super::parse::migrate_legacy_resize_bindings;
use super::*;
use crate::actor::reactor;
use crate::actor::wm_controller::WmCommand;
use crate::common::collections::HashMap;
use crate::layout_engine::{LayoutCommand, ResizeOrientation};
use crate::sys::hotkey::Modifiers;

#[test]
fn overview_shortcuts_validate_within_their_own_scope() {
    use OverviewCommand::*;
    let defaults = Config::parse("[settings]\n[keys]").unwrap();
    let settings = &defaults.settings.ui.mission_control;
    assert!(settings.keys.is_none());
    assert_eq!(settings.keymap().get("Meta + Equal"), Some(&ZoomIn));
    assert_eq!(settings.keymap().get("Shift + F"), Some(&FitAllWorkspaces));

    let section = "[keys]\n[settings.ui.mission_control.keys]\n";
    for (bindings, expected) in [
        (r#""F" = "unknown""#, "unknown variant"),
        (r#""F + G" = "zoom_in""#, "Could not parse Overview shortcut"),
        (r#""Alt ++ F" = "zoom_in""#, "Could not parse Overview shortcut"),
        (
            "\"Alt + F\" = \"fit_workspace\"\n\"AltLeft + F\" = \"fit_workspace\"",
            "conflicts with another Overview binding",
        ),
    ] {
        let error = Config::parse(&format!("{section}{bindings}")).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
    assert!(Config::parse(
        "[keys]\nF = \"show_mission_control_all\"\n[settings.ui.mission_control.keys]\nF = \"fit_workspace\""
    ).is_ok());
}

#[test]
fn overview_shortcut_edits_persist_and_keep_an_explicit_empty_map() {
    use OverviewCommand::*;
    let mut document = ConfigDocument::parse(
        "# Overview preferences\n[settings.ui.mission_control]\nenabled = true # keep this\n[keys]\n",
    )
    .unwrap();
    let edit = |document: &mut ConfigDocument, action, old, new: Option<&str>| {
        let change = document.edited(|s| {
            s.edit_overview_shortcut(action, old, new.map(str::to_owned))
                .map_err(anyhow::Error::msg)
        })?;
        *document = change.document;
        Ok::<_, anyhow::Error>(())
    };

    edit(&mut document, FitWorkspace, None, Some("Alt + G")).unwrap();
    edit(&mut document, FitWorkspace, Some("F"), Some("H")).unwrap();
    let before = document.to_string();
    assert!(edit(&mut document, FitWorkspace, Some("H"), Some("AltLeft + G")).is_err());
    assert_eq!(document.to_string(), before);
    let settings = document.source().unwrap().settings.ui.mission_control;
    assert_eq!(settings.keymap().get("Alt + G"), Some(&FitWorkspace));
    assert_eq!(settings.keymap().get("H"), Some(&FitWorkspace));
    assert_eq!(settings.keymap().get("F"), None);
    assert_eq!(settings.keymap().get("Shift + F"), Some(&FitAllWorkspaces));
    for (key, action) in settings.keymap() {
        edit(&mut document, *action, Some(key), None).unwrap();
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    document.save(&path).unwrap();
    let reloaded = ConfigDocument::read(&path).unwrap();
    assert!(reloaded.to_string().contains("# Overview preferences"));
    assert!(reloaded.to_string().contains("enabled = true # keep this"));
    assert_eq!(
        reloaded.source().unwrap().settings.ui.mission_control.keys,
        Some(Default::default())
    );
    assert!(reloaded.runtime().unwrap().settings.ui.mission_control.keymap().is_empty());
}

#[test]
fn scrolling_display_widths_merge_and_validate() {
    let settings: ScrollingLayoutSettings = toml::from_str(
        r#"
            column_width_ratio = 0.7
            min_column_width_ratio = 0.3
            max_column_width_ratio = 0.9
            [per_display."display-a"]
            column_width_ratio = 0.5
            "#,
    )
    .unwrap();
    assert_eq!(settings.preset_column_widths, vec![1.0 / 3.0, 0.5, 2.0 / 3.0]);
    assert_eq!(settings.widths_for_display(Some("display-a")), (0.5, 0.3, 0.9));
    assert_eq!(settings.widths_for_display(Some("other")), (0.7, 0.3, 0.9));
    assert_eq!(settings.widths_for_display(None), (0.7, 0.3, 0.9));
    assert!(settings.validate().is_empty());
    assert!(settings.effective_for_display(Some("display-a")).per_display.is_empty());

    let mut invalid = settings;
    invalid.per_display.get_mut("display-a").unwrap().max_column_width_ratio = Some(0.4);
    assert!(
        invalid
            .validate()
            .iter()
            .any(|issue| issue.contains("per_display[display-a].column_width_ratio"))
    );
}

#[test]
fn layout_insertion_point_supports_global_default_and_per_mode_override() {
    let settings: LayoutSettings = toml::from_str(
        r#"
                window_insertion_point = "end_of_tree"

                [bsp]
                window_insertion_point = "next_to_selection"

                [scrolling]
                animate = false
            "#,
    )
    .unwrap();

    assert_eq!(
        settings.window_insertion_point_for(LayoutMode::Bsp),
        WindowInsertionPoint::NextToSelection
    );
    assert_eq!(
        settings.window_insertion_point_for(LayoutMode::Scrolling),
        WindowInsertionPoint::EndOfTree
    );
    assert_eq!(settings.scrolling.animate, Some(false));
}

#[test]
fn virtual_workspace_prevent_wrapping_defaults_to_false_and_accepts_suggested_alias() {
    let defaults: VirtualWorkspaceSettings = toml::from_str("").unwrap();
    assert!(!defaults.prevent_wrapping);

    let settings: VirtualWorkspaceSettings =
        toml::from_str("prevent_wrapping_around = true").unwrap();
    assert!(settings.prevent_wrapping);
}

#[test]
fn app_rules_parse_placement_size_and_focus() {
    let settings: VirtualWorkspaceSettings = toml::from_str(
        r#"
                app_rules = [{
                    app_id = "com.example.Tool",
                    floating = true,
                    position = { x = 0.4, y = 0.7 },
                    size = { w = 640, h = 480 },
                    focus = true
                }]
            "#,
    )
    .unwrap();

    let rule = &settings.app_rules[0];
    assert_eq!(rule.position, Some(AppRulePosition { x: 0.4, y: 0.7 }));
    assert_eq!(
        rule.size.unwrap().resize(),
        Some(AppRuleSize { w: Some(640.0), h: Some(480.0) })
    );
    assert!(rule.focus);
    assert!(settings.validate().is_empty());

    let height_only: VirtualWorkspaceSettings = toml::from_str(
        r#"
                app_rules = [{
                    app_id = "com.example.Panel",
                    size = { h = 320 }
                }]
            "#,
    )
    .unwrap();
    assert_eq!(
        height_only.app_rules[0].size.unwrap().resize(),
        Some(AppRuleSize { w: None, h: Some(320.0) })
    );
    assert!(height_only.validate().is_empty());
}

#[test]
fn app_rule_geometry_validation_rejects_invalid_values() {
    let mut settings = VirtualWorkspaceSettings::default();
    settings.app_rules.push(AppWorkspaceRule {
        app_id: Some("com.example.Tool".into()),
        workspace: None,
        floating: Some(false),
        position: Some(AppRulePosition { x: -0.1, y: 1.1 }),
        size: Some(AppRuleDimensions {
            w: Some(RuleDimension::Resize(0.0)),
            h: Some(RuleDimension::Resize(f64::NAN)),
        }),
        focus: false,
        manage: Some(true),
        app_name: None,
        title_regex: None,
        title_substring: None,
        ax_role: None,
        ax_subrole: None,
        window_tags: None,
    });

    let issues = settings.validate();
    assert!(issues.iter().any(|issue| issue.contains("between 0 and 1")));
    assert!(issues.iter().any(|issue| issue.contains("only applies")));
    assert!(issues.iter().any(|issue| issue.contains("finite positive")));
}

#[test]
fn app_rule_dimension_configuration_validates_and_round_trips() {
    let mut settings: VirtualWorkspaceSettings = toml::from_str(
        r#"
        app_rules = [
            { size = { w = " <= 50 ", h = 500 }, floating = true },
            { size = { w = "<50", h = ">=20" }, manage = false },
        ]
    "#,
    )
    .unwrap();
    let mut document = ConfigDocument::parse(
        "[settings]\n# Keep this setting\nanimate = false\n[keys]\n[virtual_workspaces]\n",
    )
    .unwrap();
    let rules = &settings.app_rules;
    document
        .update(|source| source.virtual_workspaces.app_rules.clone_from(rules))
        .unwrap();
    let saved = document.to_string();
    assert!(saved.contains("# Keep this setting\nanimate = false"));
    assert!(saved.contains("w = \"<=50\""));
    assert_eq!(
        Config::parse(&saved).unwrap().virtual_workspaces.app_rules,
        settings.app_rules
    );

    settings
        .app_rules
        .push(toml::from_str("size = { w = '<=50.0', h = 300 }").unwrap());
    assert!(
        settings
            .validate()
            .iter()
            .any(|issue| issue.contains("matches the same windows"))
    );

    for invalid in [
        "50", "<", "!=30", "==9", "< -2", ">0", ">=NaN", "<1e400", ">20pt",
    ] {
        let error = toml::from_str::<AppWorkspaceRule>(&format!("size = {{ h = '{invalid}' }}"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("finite positive threshold"), "{error}");
    }
}

#[test]
fn app_rule_validation_reports_invalid_regex_and_ignored_effects() {
    let mut settings = VirtualWorkspaceSettings::default();
    settings.app_rules.push(AppWorkspaceRule {
        app_id: Some("com.example.Tool".into()),
        workspace: Some(WorkspaceSelector::Index(1)),
        floating: Some(true),
        focus: true,
        manage: Some(false),
        title_regex: Some("[".into()),
        ..Default::default()
    });

    let issues = settings.validate();
    assert!(issues.iter().any(|issue| issue.contains("invalid title_regex")));
    assert!(issues.iter().any(|issue| issue.contains("effects are ignored")));
}

#[test]
fn horizontal_mouse_warp_config_parsing() {
    let missing: Settings = toml::from_str("").unwrap();
    assert_eq!(missing.horizontal_mouse_warp, None);
    for (value, expected) in [
        ("top-to-bottom", HorizontalMouseWarp::TopToBottom),
        ("bottom-to-top", HorizontalMouseWarp::BottomToTop),
    ] {
        let settings: Settings =
            toml::from_str(&format!("horizontal_mouse_warp = \"{value}\" ")).unwrap();
        assert_eq!(settings.horizontal_mouse_warp, Some(expected));
    }
    assert!(toml::from_str::<Settings>("horizontal_mouse_warp = \"sideways\"").is_err());
}

#[test]
fn resize_command_config_supports_legacy_and_oriented_forms() {
    #[derive(Deserialize)]
    struct TestConfig {
        keys: HashMap<String, WmCommand>,
    }

    let mut document: toml::Value = toml::from_str(
        r#"
            [keys]
            legacy = "resize_window_grow"
            vertical = { resize_window_shrink = "vertical" }
            smart = { resize_window_grow = "smart" }
            sequence = ["resize_window_shrink", { resize_window_grow = "vertical" }]
            "#,
    )
    .unwrap();
    assert!(migrate_legacy_resize_bindings(&mut document));
    let config: TestConfig = document.try_into().unwrap();

    assert_eq!(
        config.keys["legacy"],
        WmCommand::ReactorCommand(reactor::Command::Layout(LayoutCommand::ResizeWindowGrow(
            ResizeOrientation::Horizontal
        )))
    );
    assert_eq!(
        config.keys["vertical"],
        WmCommand::ReactorCommand(reactor::Command::Layout(LayoutCommand::ResizeWindowShrink(
            ResizeOrientation::Vertical
        )))
    );
    assert_eq!(
        config.keys["smart"],
        WmCommand::ReactorCommand(reactor::Command::Layout(LayoutCommand::ResizeWindowGrow(
            ResizeOrientation::Smart
        )))
    );
    assert_eq!(
        config.keys["sequence"],
        WmCommand::Sequence(vec![
            WmCommand::ReactorCommand(reactor::Command::Layout(LayoutCommand::ResizeWindowShrink(
                ResizeOrientation::Horizontal
            ))),
            WmCommand::ReactorCommand(reactor::Command::Layout(LayoutCommand::ResizeWindowGrow(
                ResizeOrientation::Vertical
            ))),
        ])
    );
}

#[test]
fn menu_bar_indicators_have_distinct_defaults_and_persist_overrides() {
    let (mut document, config) = ConfigDocument::load("[settings]\n[keys]\n").unwrap();
    let settings = config.settings.ui.menu_bar;
    assert!(settings.show_binding_mode);
    assert!(!settings.show_fullscreen_indicator);

    document
        .update(|source| {
            source.settings.ui.menu_bar.show_binding_mode = false;
            source.settings.ui.menu_bar.show_fullscreen_indicator = true;
        })
        .unwrap();
    let (_, config) = ConfigDocument::load(&document.to_string()).unwrap();
    assert!(!config.settings.ui.menu_bar.show_binding_mode);
    assert!(config.settings.ui.menu_bar.show_fullscreen_indicator);
}

#[test]
fn menu_bar_layout_folder_defaults_and_expands_home() {
    let settings: MenuBarSettings = toml::from_str("").unwrap();

    assert_eq!(settings.layout_folder, PathBuf::from("~/.config/rift/layouts"));
    assert_eq!(
        settings.resolved_layout_folder(),
        dirs::home_dir().unwrap().join(".config/rift/layouts")
    );
}

#[test]
fn menu_bar_layout_folder_preserves_absolute_paths() {
    let settings: MenuBarSettings =
        toml::from_str("layout_folder = \"/tmp/rift-layouts\"").unwrap();

    assert_eq!(
        settings.resolved_layout_folder(),
        PathBuf::from("/tmp/rift-layouts")
    );
}

#[test]
fn test_modifier_combinations_in_config() {
    let toml = r#"
            [settings]
            animate = false

            [modifier_combinations]
            comb1 = "Alt + Shift"
            leader = "Ctrl + Alt"

            [keys]
            "comb1 + C" = "toggle_space_activated"
            "leader + Tab" = "next_workspace"
            "Alt + H" = { move_focus = "left" }
        "#;

    let cfg = Config::parse(toml).unwrap();
    // We expect keys to be parsed into hotkeys
    assert!(!cfg.keys.is_empty());
}

#[test]
fn mouse_settings_defaults_and_variants_parse() {
    let defaults: DragDropSettings = toml::from_str("").unwrap();
    assert_eq!(defaults, DragDropSettings::default());
    assert_eq!(defaults.action2, MouseAction::Resize);

    let settings: DragDropSettings = toml::from_str(
        r#"
                enabled = false
                modifier = "ctrl"
                action1 = "none"
                action2 = "move"
                drop_action = "stack"
                drop_zone_fraction = 0.45
                preview = false
            "#,
    )
    .unwrap();
    assert_eq!(settings.modifier, MouseModifier::Keys(Modifiers::CONTROL));
    assert_eq!(settings.action1, MouseAction::None);
    assert_eq!(settings.action2, MouseAction::Move);
    assert_eq!(settings.drop_action, MouseDropAction::Stack);

    let settings: DragDropSettings =
        toml::from_str("action1 = \"resize\"\naction2 = \"none\"").unwrap();
    assert_eq!(settings.action1, MouseAction::Resize);
    assert_eq!(settings.action2, MouseAction::None);

    for (alias, expected) in [
        ("command", MouseModifier::Keys(Modifiers::META)),
        ("option", MouseModifier::Keys(Modifiers::ALT)),
        ("control", MouseModifier::Keys(Modifiers::CONTROL)),
    ] {
        let parsed: DragDropSettings = toml::from_str(&format!("modifier = \"{alias}\"")).unwrap();
        assert_eq!(parsed.modifier, expected);
    }
}

#[test]
fn legacy_window_snapping_is_removed_before_deserialization() {
    let cfg = Config::parse(
        r#"
                [settings.window_snapping]
                drag_swap_fraction = 0.3
                [keys]
            "#,
    )
    .unwrap();
    assert_eq!(cfg.settings.drag_drop, DragDropSettings::default());
}

#[test]
fn drag_drop_settings_take_precedence_over_legacy_window_snapping() {
    let cfg = Config::parse(
        r#"
                [settings.window_snapping]
                drag_swap_fraction = 0.3
                [settings.drag_drop]
                modifier = "alt"
                drop_action = "stack"
                [keys]
            "#,
    )
    .unwrap();
    assert_eq!(
        cfg.settings.drag_drop.modifier,
        MouseModifier::Keys(Modifiers::ALT)
    );
    assert_eq!(cfg.settings.drag_drop.drop_action, MouseDropAction::Stack);
}

#[test]
fn invalid_drop_zone_fraction_has_clear_validation_error() {
    let mut cfg = Config::default();
    cfg.settings.drag_drop.drop_zone_fraction = 0.09;
    assert!(
        cfg.validate()
            .iter()
            .any(|issue| issue.contains("drag_drop.drop_zone_fraction"))
    );
    cfg.settings.drag_drop.drop_zone_fraction = 0.46;
    assert!(
        cfg.validate()
            .iter()
            .any(|issue| issue.contains("drag_drop.drop_zone_fraction"))
    );
}

#[test]
fn serde_round_trip_preserves_binding_mode_specs() {
    let cfg = Config::default();
    assert!(!cfg.binding_mode_specs[0].1.is_empty());

    let json = serde_json::to_string(&cfg).unwrap();
    let round_tripped: Config = serde_json::from_str(&json).unwrap();

    assert_eq!(round_tripped.binding_mode_specs, cfg.binding_mode_specs);
}

#[test]
fn keys_only_config_still_has_only_the_default_binding_set() {
    let config = Config::parse(
        r#"
                [settings]
                [keys]
                "A" = "reload_config"
            "#,
    )
    .unwrap();
    assert_eq!(config.binding_mode_specs.len(), 1);
    assert_eq!(config.binding_mode_specs[0].0, "default");
    assert!(config.binding_mode_specs[0].1.iter().any(|(spec, _)| spec == "A"));
}

#[test]
fn custom_binding_modes_parse_and_expand_modifier_combinations() {
    let config = Config::parse(
        r#"
                [settings]
                [modifier_combinations]
                nav = "Alt + Shift"
                [keys]
                "Alt + R" = { binding_mode = "resize" }
                [binding_modes.resize]
                "nav + N" = { binding_mode = "default" }
            "#,
    )
    .unwrap();
    assert_eq!(config.binding_mode_specs[0].0, "default");
    assert_eq!(config.binding_mode_specs[1].0, "resize");
    assert!(config.binding_mode_specs[1]
            .1
            .iter()
            .any(|(spec, command)| spec == "Alt + Shift + N"
                && matches!(command, WmCommand::Wm(crate::actor::wm_controller::WmCmd::BindingMode(target)) if target == "default")));
}

#[test]
fn binding_mode_config_rejects_bad_targets_reserved_default_and_bad_hotkeys() {
    let missing = r#"
            [settings]
            [keys]
            "Alt + R" = { binding_mode = "does-not-exist" }
            [binding_modes.resize]
            "Escape" = { binding_mode = "default" }
        "#;
    assert!(Config::parse(&missing).unwrap_err().to_string().contains("does-not-exist"));

    let reserved = r#"
            [settings]
            [keys]
            [binding_modes.default]
        "#;
    assert!(Config::parse(&reserved).unwrap_err().to_string().contains("reserved"));

    let malformed = r#"
            [settings]
            [keys]
            "NotARealHotkey" = { binding_mode = "default" }
        "#;
    assert!(Config::parse(&malformed).unwrap_err().to_string().contains("hotkey"));
}

#[test]
fn command_arrays_parse_save_and_follow_keymap_renames() {
    use crate::actor::wm_controller::WmCmd;

    let text = r#"
            [settings]
            [keys]
            "Alt + 1" = [{ move_window_to_workspace = 0 }, { binding_mode = "move" }]
            [binding_modes.move]
            "1" = [{ move_window_to_workspace = 0 }, { binding_mode = "default" }]
        "#;
    let sequence = |mode: &str| {
        WmCommand::Sequence(vec![
            WmCommand::Wm(WmCmd::MoveWindowToWorkspace(WorkspaceSelector::Index(0))),
            WmCommand::Wm(WmCmd::BindingMode(mode.into())),
        ])
    };
    let config = Config::parse(text).unwrap();
    assert_eq!(config.binding_mode_specs[0].1, [(
        "Alt + 1".to_string(),
        sequence("move")
    )]);
    assert_eq!(config.binding_mode_specs[1].1, [(
        "1".to_string(),
        sequence("default")
    )]);

    let missing = text.replace("\"default\" }]", "\"missing\" }]");
    assert!(Config::parse(&missing).unwrap_err().to_string().contains("missing"));
    for empty in ["[]", "[[]]"] {
        let config = format!("[settings]\n[keys]\n\"A\" = {empty}");
        assert!(Config::parse(&config).unwrap_err().to_string().contains("empty"));
    }

    let mut document = ConfigDocument::parse(text).unwrap();
    document
        .update(|source| source.rename_keymap("move", "go".into()).unwrap())
        .unwrap();
    let saved = document.to_string();
    assert!(
        saved
            .contains(r#""Alt + 1" = [{ move_window_to_workspace = 0 }, { binding_mode = "go" }]"#),
        "{saved}"
    );
    let source = document.source().unwrap();
    assert_eq!(source.keys["Alt + 1"], sequence("go"));
    assert_eq!(source.binding_modes["go"]["1"], sequence("default"));
}

#[test]
fn config_validation_rejects_duplicate_binding_mode_names() {
    let mut json = serde_json::to_value(Config::default()).unwrap();
    json["binding_mode_specs"] = serde_json::json!([["default", []], ["default", []]]);
    let config: Config = serde_json::from_value(json).unwrap();
    assert!(config.validate().iter().any(|issue| issue.contains("unique")));
}

#[test]
fn config_validation_rejects_empty_command_arrays() {
    let mut json = serde_json::to_value(Config::default()).unwrap();
    json["binding_mode_specs"] = serde_json::json!([["default", [["A", []]]]]);
    let config: Config = serde_json::from_value(json).unwrap();
    assert!(config.validate().iter().any(|issue| issue.contains("empty")));
}

#[test]
fn overview_hotkey_release_setting_defaults_to_sticky_and_can_be_edited() {
    let mut document =
        ConfigDocument::parse("[keys]\n[settings.ui.mission_control]\nenabled = true\n").unwrap();
    assert!(
        !document
            .runtime()
            .unwrap()
            .settings
            .ui
            .mission_control
            .activate_on_hotkey_release
    );
    let runtime = document
        .update(|source| source.settings.ui.mission_control.activate_on_hotkey_release = true)
        .unwrap();
    assert!(runtime.settings.ui.mission_control.activate_on_hotkey_release);
    assert!(
        ConfigDocument::parse(&document.to_string())
            .unwrap()
            .runtime()
            .unwrap()
            .settings
            .ui
            .mission_control
            .activate_on_hotkey_release
    );
    let runtime = document
        .update(|source| source.settings.ui.mission_control.activate_on_hotkey_release = false)
        .unwrap();
    assert!(!runtime.settings.ui.mission_control.activate_on_hotkey_release);
}

#[test]
fn noop_config_edit_preserves_canonical_template() {
    let mut document = ConfigDocument::default();
    document.update(|_| {}).unwrap();
    assert_eq!(document.to_string(), include_str!("../../../rift.default.toml"));
}

#[test]
fn scalar_edit_preserves_all_other_source_bytes_and_rolls_back_invalid_edits() {
    let original = include_str!("../../../rift.default.toml")
        .replace(
            "animation_duration = 0.3",
            "animation_duration = 0.3 # my timing",
        )
        .replace("\n[keys]\n", "\n# custom key documentation\n[keys]\n");
    let mut document = ConfigDocument::parse(&original).unwrap();
    let runtime = document.update(|source| source.settings.animation_duration = 0.2).unwrap();
    assert_eq!(runtime.settings.animation_duration, 0.2);
    assert_eq!(
        document.to_string(),
        original.replace("animation_duration = 0.3", "animation_duration = 0.2")
    );
    let saved = document.to_string();
    assert!(document.update(|source| source.settings.animation_duration = -1.0).is_err());
    assert_eq!(document.to_string(), saved);
    let invalid = saved.replace("animation_duration = 0.2", "animation_duration = -1.0");
    let error = ConfigDocument::load(&invalid).err().expect("invalid timing must fail on load");
    assert!(error.to_string().contains("animation_duration"));
}

#[test]
fn typed_collections_keep_source_aliases_and_inline_commands() {
    let mut document = ConfigDocument::default();
    document
        .update(|source| {
            source.virtual_workspaces.workspace_names = vec!["coding".into(), "mail".into()];
            source.settings.layout.gaps.per_display.insert("display-a".into(), GapOverride {
                inner: Some(InnerGaps { horizontal: 8.0, vertical: 8.0 }),
                outer: None,
            });
            source.virtual_workspaces.app_rules.push(AppWorkspaceRule {
                app_id: Some("com.example.Tool".into()),
                floating: Some(true),
                position: Some(AppRulePosition { x: 0.4, y: 0.7 }),
                ..Default::default()
            });
            source.virtual_workspaces.workspace_rules.push(WorkspaceLayoutRule {
                floating: None,
                workspace: WorkspaceSelector::Index(1),
                layout: Some(LayoutMode::Scrolling),
                display: None,
            });
            source.keys.insert("comb1 + Q".into(), source.keys["Alt + H"].clone());
            source.binding_modes.insert(
                "nav".into(),
                std::collections::BTreeMap::from([("H".into(), source.keys["Alt + H"].clone())]),
            );
        })
        .unwrap();
    let text = document.to_string();
    assert!(text.contains("workspace_names = [\n\t\"coding\",\n\t\"mail\"\n]"));
    assert!(
        text.contains("\"comb1 + Q\" = { move_focus = \"left\" }"),
        "{text}"
    );
    assert!(text.contains("\"Alt + H\" = { move_focus = \"left\" }"));
    assert!(text.find("[keys]").unwrap() < text.find("[binding_modes.nav]").unwrap());
    assert!(
        text.find("[settings.layout.gaps.per_display.display-a.inner]").unwrap()
            < text.find("[settings.ui.mission_control]").unwrap()
    );
    let runtime = Config::parse(&text).unwrap();
    assert_eq!(runtime.virtual_workspaces.app_rules.len(), 1);
    assert_eq!(runtime.virtual_workspaces.workspace_rules.len(), 1);
    assert!(runtime.binding_mode_specs[0].1.iter().any(|(key, _)| key == "Alt + Shift + Q"));
    document
        .update(|source| {
            source.keys.remove("comb1 + Q");
            source.binding_modes.remove("nav");
            source.virtual_workspaces.app_rules.clear();
        })
        .unwrap();
    assert!(!document.to_string().contains("\"comb1 + Q\" ="));
}

#[test]
fn document_save_preserves_symlink_and_reloadable_source() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("nested/config.toml");
    let mut document = ConfigDocument::default();
    document.save(&target).unwrap();
    let link = dir.path().join("config.toml");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    document.update(|source| source.settings.animate = true).unwrap();
    document.save(&link).unwrap();
    assert!(link.is_symlink());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), document.to_string());
    assert!(Config::read(&link).unwrap().settings.animate);
}

#[test]
fn commented_optional_setting_uses_example_anchor_and_resets_to_omission() {
    let mut document = ConfigDocument::default();
    document.update(|source| source.settings.default_disable = false).unwrap();
    let text = document.to_string();
    assert!(text.contains("#default_disable = false\ndefault_disable = false\n"));
    assert!(
        text.find("default_disable = false\n").unwrap()
            < text.find("focus_follows_mouse = true").unwrap()
    );
    document.update(|source| source.settings.default_disable = true).unwrap();
    assert_eq!(document.to_string(), include_str!("../../../rift.default.toml"));
}

#[test]
fn serde_without_binding_mode_specs_reconstructs_from_keys() {
    let cfg = Config::default();
    let mut json = serde_json::to_value(&cfg).unwrap();
    json.as_object_mut().unwrap().remove("binding_mode_specs");

    let round_tripped: Config = serde_json::from_value(json).unwrap();

    assert_eq!(
        round_tripped.binding_mode_specs[0].1.len(),
        round_tripped.keys.len()
    );
    assert!(!round_tripped.binding_mode_specs[0].1.is_empty());
}

#[test]
fn workspace_resize_cleans_removed_assignments_and_preserves_valid_rules() {
    let mut settings = VirtualWorkspaceSettings::default();
    settings.workspace_names = vec!["one".into(), "two".into(), "three".into()];
    settings.default_workspace = 2;
    settings.workspace_rules = vec![
        WorkspaceLayoutRule {
            floating: None,
            workspace: WorkspaceSelector::Name("three".into()),
            layout: Some(LayoutMode::MasterStack),
            display: None,
        },
        WorkspaceLayoutRule {
            floating: None,
            workspace: WorkspaceSelector::Index(0),
            layout: Some(LayoutMode::Bsp),
            display: None,
        },
    ];
    settings.app_rules = vec![AppWorkspaceRule {
        workspace: Some(WorkspaceSelector::Index(2)),
        ..Default::default()
    }];
    settings.resize(2);
    assert_eq!(settings.workspace_names, ["one", "two"]);
    assert_eq!(settings.default_workspace, 1);
    assert_eq!(settings.workspace_rules.len(), 1);
    assert_eq!(
        settings.workspace_rules[0].workspace,
        WorkspaceSelector::Index(0)
    );
    assert_eq!(settings.app_rules[0].workspace, None);
    settings.resize(MAX_WORKSPACES + 1);
    assert_eq!(settings.workspace_names, ["one", "two"]);
    assert!(!settings.validate().is_empty());
}

#[test]
fn keymap_rename_and_delete_update_both_command_encodings_and_self_references() {
    use rift_protocol::ReactorCommand;

    use crate::actor::wm_controller::WmCmd;
    let mut source = ConfigSource {
        settings: Config::default().settings,
        keys: Default::default(),
        binding_modes: Default::default(),
        mouse_buttons: Default::default(),
        virtual_workspaces: Default::default(),
        modifier_combinations: Default::default(),
    };
    source.create_keymap("edit".into()).unwrap();
    source.keys.insert("A".into(), WmCommand::Wm(WmCmd::BindingMode("edit".into())));
    source.keymap_mut("edit").unwrap().insert(
        "B".into(),
        WmCommand::ReactorCommand(reactor::Command::Reactor(ReactorCommand::BindingMode(
            "edit".into(),
        ))),
    );
    source.rename_keymap("edit", "renamed".into()).unwrap();
    assert!(source.keymap("edit").is_none());
    assert!(
        matches!(source.keys.get("A"), Some(WmCommand::Wm(WmCmd::BindingMode(name))) if name == "renamed")
    );
    assert!(
        matches!(source.keymap("renamed").unwrap().get("B"), Some(WmCommand::ReactorCommand(reactor::Command::Reactor(ReactorCommand::BindingMode(name)))) if name == "renamed")
    );
    source.keys.insert("C".into(), source.keymap("renamed").unwrap()["B"].clone());
    source.delete_keymap("renamed").unwrap();
    assert!(source.keymap("renamed").is_none());
    assert!(
        matches!(source.keys.get("A"), Some(WmCommand::Wm(WmCmd::BindingMode(name))) if name == "default")
    );
    assert!(
        matches!(source.keys.get("C"), Some(WmCommand::ReactorCommand(reactor::Command::Reactor(ReactorCommand::BindingMode(name)))) if name == "default")
    );
}

#[test]
fn stack_tabs_default_on_and_release_the_reservation_when_disabled() {
    let mut tabs = Config::parse("[keys]\n[settings]").unwrap().settings.ui.stack_line;
    assert!(tabs.enabled && tabs.validate().is_empty());
    assert_eq!(tabs.reserve().total(), 28.0);
    tabs.enabled = false;
    assert_eq!(tabs.reserve().total(), 0.0);
}

/// The stack line section of main's `rift.default.toml`, verbatim.
const MAIN_DEFAULT_STACK_LINE: &str = r#"
[keys]

[settings.ui.stack_line]
# experimental stack line indicator (defaults to off)
enabled = false
# action on hover: "click" or "hover" (defaults to "hover" which is just a visual indicator)
hover = "hover"
# in a horizontal stack where the line will be (top/bottom)
horiz_placement = "top"
# in a vertical stack where the line will be (left/right)
vert_placement = "left"
# how thick the indicator will be (in px)
thickness = 20.0
# spacing between the stack line and window edges (in px)
spacing = 1.0
# RGBA components range from 0.0 to 1.0. Each color can be customized
# selected_color = { r = 0.0, g = 0.5, b = 1.0, a = 1.0 }
# unselected_color = { r = 0.8, g = 0.8, b = 0.8, a = 1.0 }
# border_color = { r = 0.6, g = 0.6, b = 0.6, a = 1.0 }
"#;

#[test]
fn main_stack_line_configs_keep_their_meaning() {
    let uncommented = MAIN_DEFAULT_STACK_LINE
        .replace("# selected", "selected")
        .replace("# unselected", "unselected")
        .replace("# border", "border");
    let thin = uncommented.replace("20.0", "4").replace("false", "true");
    for (text, enabled) in [
        (MAIN_DEFAULT_STACK_LINE.into(), false),
        (uncommented, false),
        (thin, true),
    ] {
        let config = Config::parse(&text).unwrap();
        assert!(config.validate().is_empty(), "{:?}", config.validate());
        let tabs = &config.settings.ui.stack_line;
        assert_eq!(
            tabs.enabled, enabled,
            "an explicit setting beats the new default"
        );
        assert!(!tabs.hover.selects_on_hover(), "\"hover\" only highlights");
        assert_eq!((tabs.horiz_placement, tabs.vert_placement), Default::default());
        // Removed colors are dropped; indicator thicknesses rise to the 20 point minimum.
        assert_eq!((tabs.thickness, tabs.spacing), (20.0, 1.0));
        assert_eq!(tabs.reserve().total(), if enabled { 21.0 } else { 0.0 });
        let mut document = ConfigDocument::parse(&text).unwrap();
        document.update(|source| source.settings.ui.stack_line.spacing = 2.0).unwrap();
        assert_eq!(
            Config::parse(&document.to_string()).unwrap().settings.ui.stack_line.spacing,
            2.0
        );
    }
    assert!(Config::parse(&MAIN_DEFAULT_STACK_LINE.replace("hover =", "hover_color =")).is_err());
    let click: StackLineSettings = toml::from_str(r#"hover = "click""#).unwrap();
    assert!(click.hover.selects_on_hover());
}

#[test]
fn stack_tab_geometry_rejects_unusable_values() {
    for text in [
        "thickness = 19.5",
        "thickness = nan",
        "spacing = -1.0",
        "spacing = inf",
    ] {
        let tabs: StackLineSettings = toml::from_str(text).unwrap();
        assert_eq!(tabs.validate().len(), 1, "{text}");
    }
}

#[test]
fn workspace_mode_defaults_to_global_and_round_trips() {
    assert_eq!(
        toml::from_str::<VirtualWorkspaceSettings>("").unwrap().mode,
        WorkspaceMode::Global
    );
    for (text, mode) in [
        ("per_display", WorkspaceMode::PerDisplay),
        ("global", WorkspaceMode::Global),
    ] {
        let settings =
            toml::from_str::<VirtualWorkspaceSettings>(&format!("mode = '{text}'")).unwrap();
        assert_eq!(settings.mode, mode);
        assert_eq!(serde_json::to_value(&settings).unwrap()["mode"], text);
    }
    for text in [
        "mode = 'shared'",
        "mode = 'independent'",
        "display_mode = 'shared'",
    ] {
        assert!(
            toml::from_str::<VirtualWorkspaceSettings>(text).is_err(),
            "{text}"
        );
    }
}

#[test]
fn ordered_display_preferences_round_trip_and_validate() {
    let mut document = ConfigDocument::default();
    for display in [r#""builtin""#, r#"["builtin", "right"]"#] {
        let rule: WorkspaceLayoutRule =
            toml::from_str(&format!("workspace = 0\ndisplay = {display}")).unwrap();
        let expected: toml::Table = toml::from_str(&format!("display = {display}")).unwrap();
        assert_eq!(
            toml::Value::try_from(&rule).unwrap()["display"],
            expected["display"]
        );
        document
            .update(|s| s.virtual_workspaces.workspace_rules = vec![rule.clone()])
            .unwrap();
        assert_eq!(document.runtime().unwrap().virtual_workspaces.workspace_rules, [
            rule
        ]);
    }
    for values in [vec![], vec![""], vec!["builtin", " "]] {
        let error = document
            .update(|s| {
                s.virtual_workspaces.workspace_rules[0].display =
                    Some(values.into_iter().map(String::from).collect());
            })
            .unwrap_err();
        assert!(error.to_string().contains("Workspace rule 0 display preferences"));
    }
}

#[test]
fn workspace_names_reject_explicit_and_generated_collisions() {
    for names in [vec!["Main", "Dev", "Main"], vec!["Workspace 3"], vec![
        "",
        "Workspace 1",
    ]] {
        let settings = VirtualWorkspaceSettings {
            default_workspace_count: 3,
            workspace_names: names.into_iter().map(String::from).collect(),
            ..Default::default()
        };
        assert!(
            settings
                .validate()
                .iter()
                .any(|issue| issue.contains("Duplicate workspace name"))
        );
    }
}

#[test]
fn app_rule_commas_stay_on_the_preceding_line() {
    let mut base = ConfigDocument::default();
    base.update(|source| {
        for id in ["a", "b", "c"] {
            source.virtual_workspaces.app_rules.push(AppWorkspaceRule {
                app_id: Some(format!("com.example.{id}")),
                workspace: Some(WorkspaceSelector::Index(1)),
                ..Default::default()
            });
        }
    })
    .unwrap();
    let mut document = ConfigDocument::parse(&base.to_string().replace("\n\t{", "\n  {")).unwrap();
    let check = |document: &ConfigDocument, expected: usize| {
        let text = document.to_string();
        assert!(
            !text.lines().any(|line| line.trim_start().starts_with(',')),
            "{text}"
        );
        let start = text.rfind("\napp_rules = [").unwrap();
        let end = start + text[start..].find("\n]").unwrap();
        assert!(!text[start..end].contains("\n\n"), "{text}");
        assert_eq!(
            Config::parse(&text).unwrap().virtual_workspaces.app_rules.len(),
            expected
        );
    };
    document
        .update(|source| {
            source.virtual_workspaces.app_rules.push(AppWorkspaceRule {
                app_id: Some("com.example.d".into()),
                ..Default::default()
            })
        })
        .unwrap();
    check(&document, 4);
    document
        .update(|source| source.virtual_workspaces.app_rules[1].floating = Some(true))
        .unwrap();
    check(&document, 4);
    document
        .update(|source| drop(source.virtual_workspaces.app_rules.remove(0)))
        .unwrap();
    check(&document, 3);
    document
        .update(|source| drop(source.virtual_workspaces.app_rules.pop()))
        .unwrap();
    check(&document, 2);
}

#[test]
fn binding_edits_never_overwrite_overlapping_shortcuts() {
    let mut source = ConfigDocument::default().source().unwrap();
    let focus_left = source.keys["Alt + H"].clone();
    let toggle = source.keys["Alt + Z"].clone();
    // `comb1` expands to the same keys as an explicit binding.
    let combination = source.modifier_combinations["comb1"].clone();
    let (key, command) = source
        .conflicting_binding("default", &format!("{combination} + H"), None)
        .unwrap();
    assert_eq!((key.as_str(), command), ("comb1 + H", &source.keys["comb1 + H"]));
    // Left/right-specific modifiers overlap their family.
    assert!(source.conflicting_binding("default", "AltLeft + H", None).is_some());
    assert!(source.conflicting_binding("default", "Alt + H", Some("Alt + H")).is_none());

    let before = source.keys.clone();
    let taken = source.bind("default", None, "AltLeft + h".into(), toggle.clone());
    assert!(taken.unwrap_err().contains("Alt + H"));
    assert!(source.bind("default", None, "Alt + Nope".into(), toggle.clone()).is_err());
    // A rebinding whose original changed elsewhere fails instead of clobbering it.
    let stale = source.bind(
        "default",
        Some(("Alt + H", &toggle)),
        "Alt + B".into(),
        toggle.clone(),
    );
    assert!(stale.is_err());
    assert_eq!(source.keys, before);

    source
        .bind(
            "default",
            Some(("Alt + H", &focus_left)),
            "Alt + B".into(),
            focus_left.clone(),
        )
        .unwrap();
    assert!(!source.keys.contains_key("Alt + H"));
    assert_eq!(source.keys["Alt + B"], focus_left);
    // Keeping the key while changing parameters replaces the command in place.
    source
        .bind(
            "default",
            Some(("Alt + B", &focus_left)),
            "Alt + B".into(),
            toggle.clone(),
        )
        .unwrap();
    assert_eq!(source.keys["Alt + B"], toggle);

    // Edits through the document keep the rest of the file untouched.
    let document = ConfigDocument::default();
    let text = document.to_string();
    let edited = document
        .edited_from(document.source().unwrap(), |s| {
            s.bind(
                "default",
                Some(("Alt + H", &focus_left)),
                "Alt + B".into(),
                focus_left.clone(),
            )
            .map_err(anyhow::Error::msg)
        })
        .unwrap()
        .document
        .to_string();
    let removed: Vec<_> = text.lines().filter(|line| !edited.contains(line)).collect();
    assert_eq!(removed, [r#""Alt + H" = { move_focus = "left" }"#]);
}

#[test]
fn replacing_shortcuts_is_atomic_and_scoped_to_the_reviewed_mode() {
    use std::collections::BTreeMap;
    let document = ConfigDocument::default();
    let defaults = document.source().unwrap();
    let first = defaults.keys["Alt + H"].clone();
    let second = defaults.keys["Alt + L"].clone();
    let replacement = defaults.keys["Alt + Z"].clone();
    let mut source = defaults.clone();
    source.keys = BTreeMap::from([
        ("AltLeft + H".into(), first.clone()),
        ("AltRight + H".into(), second.clone()),
        ("Ctrl + Q".into(), first.clone()),
        ("Alt + K".into(), replacement.clone()),
    ]);
    source.binding_modes.insert(
        "edit".into(),
        BTreeMap::from([("Alt + H".into(), second.clone())]),
    );
    let reviewed = vec![
        ("AltLeft + H".into(), first.clone()),
        ("AltRight + H".into(), second.clone()),
    ];
    let before = source.clone();
    // Neither a missing conflict nor a stale original may partially remove anything.
    assert!(
        source
            .bind_replacing(
                "default",
                Some(("Alt + K", &replacement)),
                "Alt + H".into(),
                replacement.clone(),
                &reviewed[..1]
            )
            .is_err()
    );
    assert!(source == before);
    assert!(
        source
            .bind_replacing(
                "default",
                Some(("Alt + K", &first)),
                "Alt + H".into(),
                replacement.clone(),
                &reviewed
            )
            .is_err()
    );
    assert!(source == before);
    source.keys.insert("AltRight + H".into(), first.clone());
    let changed = source.clone();
    assert!(
        source
            .bind_replacing(
                "default",
                Some(("Alt + K", &replacement)),
                "Alt + H".into(),
                replacement.clone(),
                &reviewed
            )
            .is_err()
    );
    assert!(source == changed);
    source = before;
    source
        .bind_replacing(
            "default",
            Some(("Alt + K", &replacement)),
            "Alt + H".into(),
            replacement.clone(),
            &reviewed,
        )
        .unwrap();
    assert_eq!(
        source.keys,
        BTreeMap::from([
            ("Alt + H".into(), replacement.clone()),
            ("Ctrl + Q".into(), first)
        ])
    );
    assert_eq!(source.binding_modes["edit"]["Alt + H"], second);
    // The successful transaction survives the actual TOML document and parser boundary.
    let edited = document
        .edited(|current| {
            *current = source.clone();
            Ok(())
        })
        .unwrap();
    let reopened = ConfigDocument::parse(&edited.document.to_string()).unwrap().source().unwrap();
    assert_eq!(reopened.keys, source.keys);
    assert_eq!(reopened.binding_modes, source.binding_modes);
}

/// A config's runtime parts that removed layouts can reach, to compare a migrated config with
/// one written the new way.
fn layout_parts(text: &str) -> (Config, Vec<String>) {
    (parse_with_keys(text), removed_layout_warnings(text))
}

/// Parses a fragment, adding the `[settings]` and `[keys]` tables every config file needs.
fn parse_with_keys(text: &str) -> Config {
    let mut text = text.to_string();
    for table in ["settings", "keys"] {
        if !text.contains(&format!("[{table}")) {
            text.push_str(&format!("\n[{table}]\n"));
        }
    }
    Config::parse(&text).unwrap()
}

fn assert_same_bindings(old: &Config, new: &str) {
    let new = parse_with_keys(new);
    assert_eq!(old.keys, new.keys);
    assert_eq!(old.binding_mode_specs, new.binding_mode_specs);
}

#[test]
fn removed_layouts_fall_back_to_bsp_with_one_warning_each() {
    for removed in ["traditional", "stack"] {
        let (config, warnings) =
            layout_parts(&format!("[settings]\n[settings.layout]\nmode = \"{removed}\"\n"));
        assert_eq!(config.settings.layout.mode, LayoutMode::Bsp);
        assert!(!config.settings.layout.floating);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("line 3: ") && warnings[0].contains(removed));

        let (config, warnings) = layout_parts(&format!(
            "[virtual_workspaces]\nworkspace_rules = [\n  {{ workspace = 1 }},\n  {{ workspace = 2, layout = \"{removed}\" }},\n]\n"
        ));
        let rules = &config.virtual_workspaces.workspace_rules;
        assert_eq!(
            (rules[1].layout, rules[1].floating),
            (Some(LayoutMode::Bsp), None)
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("line 4: ") && warnings[0].contains(removed));

        let (config, warnings) = layout_parts(&format!(
            "[[virtual_workspaces.workspace_rules]]\nworkspace = 0\nlayout = \"{removed}\"\n"
        ));
        assert_eq!(
            config.virtual_workspaces.workspace_rules[0].layout,
            Some(LayoutMode::Bsp)
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("line 3: "));

        let bindings = |mode: &str| {
            format!(
                "[keys]\n\"Alt + 1\" = {{ set_workspace_layout = {{ mode = \"{mode}\" }} }}\n\
                 \"Alt + 2\" = [\"next_window\", {{ set_workspace_layout = {{ workspace = 2, mode = \"{mode}\" }} }}]\n\
                 [binding_modes.resize]\n\"Alt + 3\" = {{ set_workspace_layout = {{ mode = \"{mode}\" }} }}\n"
            )
        };
        let (config, warnings) = layout_parts(&bindings(removed));
        assert_same_bindings(&config, &bindings("bsp"));
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        for (warning, line) in warnings.iter().zip(["line 2: ", "line 3: ", "line 5: "]) {
            assert!(
                warning.starts_with(line) && warning.contains(removed),
                "{warning}"
            );
        }
    }
}

#[test]
fn floating_layout_becomes_the_workspace_flag() {
    let (config, warnings) = layout_parts("[settings.layout]\nmode = \"floating\"\n");
    assert_eq!(config.settings.layout.mode, LayoutMode::Bsp);
    assert!(config.settings.layout.floating);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("line 2: "));

    let (config, warnings) = layout_parts(
        "[virtual_workspaces]\nworkspace_rules = [{ workspace = \"three\", layout = \"floating\" }]\n",
    );
    let rule = &config.virtual_workspaces.workspace_rules[0];
    assert_eq!((rule.layout, rule.floating), (None, Some(true)));
    assert!(!config.settings.layout.floating);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("line 2: "));

    let (config, warnings) = layout_parts(
        "[keys]\n\"Alt + 1\" = { set_workspace_layout = { mode = \"floating\" } }\n\
         \"Alt + 2\" = { set_workspace_layout = { workspace = 2, mode = \"floating\" } }\n",
    );
    assert_same_bindings(
        &config,
        "[keys]\n\"Alt + 1\" = { set_workspace_floating = { floating = true } }\n\
         \"Alt + 2\" = { set_workspace_floating = { workspace = 2, floating = true } }\n",
    );
    assert_eq!(warnings.len(), 2, "{warnings:?}");

    // Current layouts and the flag written the new way raise nothing.
    let (config, warnings) = layout_parts(
        "[settings.layout]\nmode = \"master_stack\"\n[virtual_workspaces]\n\
         workspace_rules = [{ workspace = 1, layout = \"scrolling\", floating = true }]\n\
         [keys]\n\"Alt + 1\" = \"toggle_workspace_floating\"\n",
    );
    assert_eq!(config.settings.layout.mode, LayoutMode::MasterStack);
    assert_eq!(config.virtual_workspaces.workspace_rules[0].floating, Some(true));
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[test]
fn removed_layout_settings_are_ignored_with_a_warning() {
    let text = "[settings.layout]\nmode = \"bsp\"\n\n[settings.layout.traditional]\n\
                equalize_nodes = true\nwindow_insertion_point = \"end_of_tree\"\n\n\
                [settings.layout.stack]\nstack_offset = 30.0\nwindow_insertion_point = \"end_of_tree\"\n";
    let (config, warnings) = layout_parts(text);
    assert_eq!(config.settings.layout.stack.stack_offset, 30.0);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].starts_with("line 4: ") && warnings[0].contains("traditional"));
    assert!(warnings[1].starts_with("line 10: ") && warnings[1].contains("stack"));
}

#[test]
fn a_hand_written_layout_floating_key_is_rejected() {
    let error = Config::parse("[settings.layout]\nmode = \"bsp\"\nfloating = true\n[keys]\n")
        .err()
        .expect("settings.layout.floating is not a setting");
    assert!(error.to_string().contains("floating"), "{error}");
}

#[test]
fn hassans_setup_config_loads_unchanged() {
    const SETUP: &str = include_str!("../../../setup/rift/config.toml");
    let (config, warnings) = layout_parts(SETUP);
    assert!(config.validate().is_empty(), "{:?}", config.validate());
    assert!(warnings.is_empty(), "{warnings:?}");

    // The file as it was before the layout cut, which a symlinked install still reads until
    // this change lands.
    const RULE: &str = r#"{ floating = true, workspace = "three" }"#;
    const TOGGLE: &str = r#""Ctrl + Alt + Space" = "toggle_workspace_floating""#;
    assert!(SETUP.contains(RULE) && SETUP.contains(TOGGLE));
    let before = SETUP.replace(RULE, r#"{ layout = "floating", workspace = "three" }"#)
        + "\n[settings.layout.traditional]\nequalize_nodes = true\n";
    let (old, warnings) = layout_parts(&before);
    assert!(old.validate().is_empty(), "{:?}", old.validate());
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert_eq!(
        old.virtual_workspaces.workspace_rules,
        config.virtual_workspaces.workspace_rules
    );
    assert_eq!(old.settings.layout, config.settings.layout);
}

#[test]
fn array_of_tables_key_bindings_with_removed_layouts_migrate() {
    // Control: TOML [[keys."..."]] array-of-tables syntax is valid for WmCommand::Sequence.
    let control = "[settings]\n[[keys.\"Alt + 1\"]]\nset_workspace_layout = { mode = \"bsp\" }\n";
    assert!(Config::parse(control).is_ok());

    for removed in ["traditional", "stack", "floating"] {
        let keys_toml = format!(
            "[settings]\n[[keys.\"Alt + 1\"]]\nset_workspace_layout = {{ mode = \"{removed}\" }}\n"
        );
        Config::parse(&keys_toml).unwrap_or_else(|e| {
            panic!("[[keys.\"Alt + 1\"]] with mode = {removed} must fall back, not fail: {e}")
        });
        let warnings = removed_layout_warnings(&keys_toml);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("line 3: "), "{}", warnings[0]);

        let mode_toml = format!(
            "[settings]\n[keys]\n[[binding_modes.resize.\"Alt + 1\"]]\nset_workspace_layout = {{ mode = \"{removed}\" }}\n"
        );
        Config::parse(&mode_toml).unwrap_or_else(|e| {
            panic!(
                "[[binding_modes.resize.\"Alt + 1\"]] with mode = {removed} must fall back, not fail: {e}"
            )
        });
        let mode_warnings = removed_layout_warnings(&mode_toml);
        assert_eq!(mode_warnings.len(), 1, "{mode_warnings:?}");
    }
}

#[test]
fn editing_a_migrated_floating_rule_keeps_it_floating() {
    let old_toml = "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules = [\n  { workspace = \"three\", layout = \"floating\" },\n]\n";
    let (mut doc, initial) = ConfigDocument::load(old_toml).unwrap();
    assert_eq!(
        initial.virtual_workspaces.workspace_rules[0].floating,
        Some(true)
    );

    let updated = doc
        .update(|source| {
            source.virtual_workspaces.workspace_rules[0].layout = Some(LayoutMode::Scrolling);
        })
        .unwrap();

    assert_eq!(
        updated.virtual_workspaces.workspace_rules[0].floating,
        Some(true),
        "floating = true was silently dropped; saved TOML:\n{doc}"
    );
}

#[test]
fn editing_a_tiled_rule_beside_a_migrated_floating_rule_writes_no_floating_flag() {
    let old_toml = r#"[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
workspace_names = ["one", "two", "three"]
workspace_rules = [
  { workspace = "three", layout = "floating" },
  { workspace = "one", layout = "scrolling" },
]
"#;
    let (mut doc, _) = ConfigDocument::load(old_toml).unwrap();
    doc.update(|source| {
        source.virtual_workspaces.workspace_rules[1].display = Some(vec!["builtin".into()]);
    })
    .unwrap();
    let saved = doc.to_string();
    assert!(
        !saved.contains("floating = false"),
        "editing display on workspace \"one\" leaked synthetic floating = false into the saved file:\n{saved}"
    );
}

#[test]
fn editing_a_rule_keeps_its_single_display_array() {
    let toml = r#"[settings]
[keys]
[virtual_workspaces]
workspace_rules = [
  { workspace = "one", layout = "bsp", display = ["builtin"] },
]
"#;
    let (mut doc, _) = ConfigDocument::load(toml).unwrap();
    doc.update(|source| {
        source.virtual_workspaces.workspace_rules[0].layout = Some(LayoutMode::Scrolling);
    })
    .unwrap();
    let saved = doc.to_string();
    assert!(
        saved.contains("display = [\"builtin\"]"),
        "untouched display = [\"builtin\"] was rewritten to a scalar string:\n{saved}"
    );
}

#[test]
fn renaming_a_workspace_keeps_its_old_floating_rule() {
    use crate::model::virtual_workspace::WorkspaceStore;
    use crate::sys::screen::SpaceId;

    let toml = r#"[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 3
workspace_names = ["one", "two", "three"]
workspace_rules = [
  { workspace = "three", layout = "floating" },
  { workspace = "three", layout = "bsp" },
]
"#;
    let (mut doc, initial) = ConfigDocument::load(toml).unwrap();
    let mut store =
        WorkspaceStore::new_with_config(&initial.virtual_workspaces, &initial.settings.layout);
    let ws = store.list_workspaces(SpaceId::new(1));
    assert!(store[ws[2].0].floating, "workspace \"three\" starts floating");

    // Mirrors src/ui/settings/editors.rs::workspace_detail Name editor: rename "three" -> "scratch"
    // and rewrite matching Name("three") selectors to Index(2).
    let updated = doc
        .update(|source| {
            source.virtual_workspaces.workspace_names[2] = "scratch".into();
            for rule in &mut source.virtual_workspaces.workspace_rules {
                if rule.workspace == WorkspaceSelector::Name("three".into()) {
                    rule.workspace = WorkspaceSelector::Index(2);
                }
            }
        })
        .unwrap();
    let mut after_store =
        WorkspaceStore::new_with_config(&updated.virtual_workspaces, &updated.settings.layout);
    let after_ws = after_store.list_workspaces(SpaceId::new(1));
    assert!(
        after_store[after_ws[2].0].floating,
        "renaming workspace \"three\" to \"scratch\" changed its floating:\n{doc}"
    );
}

#[test]
fn editing_array_of_tables_rules_keeps_an_old_floating_rule() {
    use crate::model::virtual_workspace::WorkspaceStore;
    use crate::sys::screen::SpaceId;

    let toml = r#"[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 3
workspace_names = ["one", "two", "three"]

[[virtual_workspaces.workspace_rules]]
workspace = "three"
layout = "floating"

[[virtual_workspaces.workspace_rules]]
workspace = "three"
layout = "bsp"
"#;
    let (mut doc, initial) = ConfigDocument::load(toml).unwrap();
    let mut store =
        WorkspaceStore::new_with_config(&initial.virtual_workspaces, &initial.settings.layout);
    let ws = store.list_workspaces(SpaceId::new(1));
    assert!(store[ws[2].0].floating, "workspace \"three\" starts floating");

    let updated = doc
        .update(|source| {
            source.virtual_workspaces.workspace_rules.push(WorkspaceLayoutRule {
                workspace: WorkspaceSelector::Name("one".into()),
                layout: Some(LayoutMode::Scrolling),
                floating: None,
                display: None,
            });
        })
        .unwrap();
    let mut after_store =
        WorkspaceStore::new_with_config(&updated.virtual_workspaces, &updated.settings.layout);
    let after_ws = after_store.list_workspaces(SpaceId::new(1));
    assert!(
        after_store[after_ws[2].0].floating,
        "editing workspace \"one\" changed the floating of workspace \"three\":\n{doc}"
    );
}

#[test]
fn clearing_floating_drops_the_old_layout_floating_key() {
    let toml = r#"[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 3
workspace_names = ["one", "two", "three"]
workspace_rules = [
  { workspace = "three", layout = "floating", floating = false, display = "builtin" },
]
"#;
    let (mut doc, initial) = ConfigDocument::load(toml).unwrap();
    assert_eq!(
        initial.virtual_workspaces.workspace_rules[0].floating,
        Some(false)
    );

    let updated = doc
        .update(|s| {
            s.virtual_workspaces.workspace_rules[0].floating = None;
        })
        .unwrap();
    assert_eq!(
        updated.virtual_workspaces.workspace_rules[0].floating, None,
        "clearing floating left layout = \"floating\" behind and flipped the workspace to floating = true:\n{doc}"
    );
}

#[test]
fn a_non_table_workspace_rule_error_names_the_rule_type() {
    let toml = "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules = [123]\n";
    let err = Config::parse_validated(toml).unwrap_err().to_string();
    assert!(err.contains("WorkspaceLayoutRule"), "{err}");
}

#[test]
fn config_set_refuses_removed_layout_modes() {
    for removed in ["traditional", "stack", "floating"] {
        let (mut doc, _) =
            ConfigDocument::load("[settings.layout]\nmode = \"bsp\"\n[keys]\n").unwrap();
        let result = doc.set("settings.layout.mode", &serde_json::json!(removed));
        assert!(
            result.is_err(),
            "config set accepted the removed layout mode {removed:?} and wrote it:\n{doc}"
        );
        assert!(!doc.to_string().contains(removed), "{doc}");
    }
}

/// A layout written as a TOML enum table (`{ floating = {} }`, or `= []`) loads like its string,
/// removed layouts included: those fall back with a warning instead of failing to load.
#[test]
fn old_enum_spellings_of_layouts_still_load() {
    use crate::model::virtual_workspace::WorkspaceStore;
    use crate::sys::screen::SpaceId;

    let mut errors = vec![];
    for name in ["floating", "traditional", "stack", "scrolling"] {
        for empty in ["{}", "[]"] {
            for input in [
                format!("settings.layout.mode.{name} = {empty}\n[keys]\n"),
                format!("[settings.layout]\nmode = {{ {name} = {empty} }}\n[keys]\n"),
                format!(
                    "[settings]\n[keys]\n[virtual_workspaces]\nworkspace_rules = [{{ workspace = 0, layout = {{ {name} = {empty} }} }}]\n"
                ),
                format!(
                    "[settings]\n[keys]\n[[virtual_workspaces.workspace_rules]]\nworkspace = 0\nlayout.{name} = {empty}\n"
                ),
            ] {
                match Config::parse_validated(&input) {
                    Ok(config) => {
                        let mut store = WorkspaceStore::new_with_config(
                            &config.virtual_workspaces,
                            &config.settings.layout,
                        );
                        let id = store.list_workspaces(SpaceId::new(1))[0].0;
                        let expected = if name == "scrolling" {
                            LayoutMode::Scrolling
                        } else {
                            LayoutMode::Bsp
                        };
                        assert_eq!(store[id].layout_mode, expected, "{input:?}");
                        assert_eq!(store[id].floating, name == "floating", "{input:?}");
                    }
                    Err(error) => errors.push(format!("{input:?}: {error}")),
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

/// Old configs that name a removed layout by position, and `config set` next to old bindings.
mod positional_layouts {
    use serde_json::json;

    use super::*;

    const PREFIX: &str =
        "[settings]\n[keys]\n[virtual_workspaces]\nmode='global'\nworkspace_names=['one','two']\n";

    #[test]
    fn positional_key_commands_load() {
        let mut inputs = vec![];
        for mode in ["bsp", "traditional", "stack", "floating"] {
            for path in ["[keys]", "[keys]\n[binding_modes.resize]"] {
                for sequence in [false, true] {
                    let cmd = format!("{{set_workspace_layout = [1, '{mode}']}}");
                    let cmd = if sequence {
                        format!("['next_window', {cmd}]")
                    } else {
                        cmd
                    };
                    inputs.push(format!("[settings]\n{path}\n'Alt + 1' = {cmd}\n"));
                }
            }
        }
        must_load(inputs);
    }

    #[test]
    fn positional_workspace_modes_load() {
        let mut inputs = vec![];
        for mode in ["bsp", "traditional", "stack", "floating"] {
            for value in [
                format!("'{mode}'"),
                format!("{{{mode}=[]}}"),
                format!("{{{mode}={{}}}}"),
            ] {
                inputs.push(format!("{PREFIX}workspace_rules = [[0, {value}]]\n"));
            }
        }
        must_load(inputs);
    }

    #[test]
    fn positional_display_still_means_display() {
        let text = format!("{PREFIX}workspace_rules = [[0, 'scrolling', 'builtin']]\n");
        let cfg = Config::parse_validated(&text).unwrap();
        let rule = &cfg.virtual_workspaces.workspace_rules[0];
        assert_eq!(rule.layout, Some(LayoutMode::Scrolling));
        assert_eq!(rule.display.as_ref().unwrap(), &["builtin"]);
    }
    #[test]
    fn set_binding_workspace_not_mode() {
        for mode in ["bsp", "traditional", "stack", "floating"] {
            let text = format!(
                "[settings]\n[keys]\n'Alt + 1' = {{set_workspace_layout = {{workspace=1, mode='{mode}'}}}}\n"
            );
            let mut doc = ConfigDocument::parse(&text).unwrap();
            doc.set("keys.Alt + 1.set_workspace_layout.workspace", &json!(2))
                .unwrap_or_else(|e| panic!("mode={mode}, changing only workspace 1 to 2: {e}"));
            assert_eq!(doc.to_string(), text.replace("workspace=1", "workspace=2"));
        }
    }

    #[test]
    fn set_sibling_of_dotted_map() {
        let text = "[settings]\n[keys]\n[binding_modes.'nav.edit']\n'Alt + 1' = {set_workspace_layout = {mode='stack'}}\n";
        let mut doc = ConfigDocument::parse(text).unwrap();
        doc.set("binding_modes.nav", &json!({"Alt + 2":"next_window"})).unwrap();
        let source = doc.source().unwrap();
        assert!(source.binding_modes.contains_key("nav.edit"));
        assert!(source.binding_modes.contains_key("nav"));
    }
    fn must_load(examples: Vec<String>) {
        let rejected: Vec<_> = examples
            .iter()
            .filter_map(|input| Config::parse_validated(input).err().map(|e| format!("{input}{e}")))
            .collect();
        assert!(rejected.is_empty(), "{}", rejected.join("\n"));
    }

    #[test]
    fn rules_in_a_positional_virtual_workspaces_table_load() {
        let mut inputs = vec![];
        for mode in ["bsp", "stack", "traditional", "floating"] {
            for rule in [
                format!("[0,'{mode}']"),
                format!("{{workspace='one',layout='{mode}'}}"),
            ] {
                inputs.push(format!(
                    "virtual_workspaces = ['global',true,2,true,true,false,false,false,false,['one','two'],0,false,[],[{rule}]]\n[settings]\n[keys]\n"
                ));
            }
        }
        must_load(inputs);
    }

    #[test]
    fn layout_settings_in_a_positional_settings_table_load() {
        let mut inputs = vec![];
        for layout in [
            "mode='bsp'",
            "mode='stack'",
            "mode='traditional'",
            "mode='floating'",
            "traditional={equalize_nodes=true}",
            "stack={window_insertion_point='end_of_tree'}",
        ] {
            inputs.push(format!(
                "settings=[true,0.3,60.0,'linear',false,false,false,false,'top-to-bottom','Fn',true,[],{{{layout}}}]\n[keys]\n"
            ));
        }
        must_load(inputs);
    }

    #[test]
    fn a_positional_floating_mode_warns_and_floats_workspaces() {
        let text = "settings=[true,0.3,60.0,'linear',false,false,false,false,'top-to-bottom','Fn',true,[],{mode='floating'}]\n[keys]\n";
        assert!(Config::parse(text).unwrap().settings.layout.floating);
        let warnings = removed_layout_warnings(text);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("config: settings.layout.mode = \"floating\""));
    }

    #[test]
    fn an_extra_positional_rule_argument_is_rejected() {
        for name in ["bsp", "stack", "floating"] {
            let input = format!("{PREFIX}workspace_rules = [[0,'{name}','left',true,false]]\n");
            assert!(
                Config::parse_validated(&input).is_err(),
                "accepted extra position: {input}"
            );
        }
    }

    #[test]
    fn an_extra_positional_command_argument_is_rejected() {
        for name in ["bsp", "stack", "floating"] {
            let input = format!(
                "[settings]\n[keys]\n'Alt + 1'={{set_workspace_layout=[1,'{name}',false]}}\n"
            );
            assert!(
                Config::parse_validated(&input).is_err(),
                "accepted extra position: {input}"
            );
        }
    }

    #[test]
    fn setting_null_removes_an_obsolete_setting() {
        let mut doc =
            ConfigDocument::parse("[settings.layout.traditional]\nequalize_nodes=true\n[keys]\n")
                .unwrap();
        doc.set(
            "settings.layout.traditional.equalize_nodes",
            &serde_json::Value::Null,
        )
        .unwrap();
        assert!(!doc.to_string().contains("equalize_nodes"));
    }

    /// Every layout name, in each spelling, in each way a rule can be written, through each
    /// kind of edit and a reload. Rules the edit leaves alone keep their text, their order, what
    /// they read as and their warnings; the edited rule is the only one that changes.
    #[test]
    fn untouched_rules_survive_every_edit_and_reload_in_every_representation() {
        let names = ["traditional", "stack", "floating", "bsp", "master_stack"];
        let spellings = |name: &str| {
            [
                format!("'{name}'"),
                format!("{{{name}={{}}}}"),
                format!("{{{name}=[]}}"),
            ]
        };
        // Each rule is (workspace index, workspace name, layout spelling), written inline or
        // positionally.
        let rule_text = |form: &str, (index, name, layout): &(usize, &str, String)| match form {
            "inline" => format!("{{workspace='{name}',layout={layout}}}"),
            _ => format!("[{index},{layout}]"),
        };
        let list = |form: &str, rules: &[(usize, &str, String)]| {
            let rules: String =
                rules.iter().map(|rule| format!("  {},\n", rule_text(form, rule))).collect();
            format!("workspace_rules = [\n{rules}]\n")
        };
        let tables = |rules: &[(usize, &str, String)]| {
            rules
                .iter()
                .map(|(_, name, layout)| {
                    format!(
                        "[[virtual_workspaces.workspace_rules]]\nworkspace='{name}'\nlayout={layout}\n"
                    )
                })
                .collect::<String>()
        };
        fn added() -> WorkspaceLayoutRule {
            WorkspaceLayoutRule {
                workspace: WorkspaceSelector::Name("two".into()),
                layout: Some(LayoutMode::Bsp),
                display: None,
                floating: None,
            }
        }
        // Each edit, and where the two untouched rules sit after it.
        type Edit = fn(&mut ConfigSource);
        let edits: [(&str, Edit, usize); 5] = [
            (
                "change the first rule",
                |s| s.virtual_workspaces.workspace_rules[0].layout = Some(LayoutMode::MasterStack),
                1,
            ),
            (
                "delete the first rule",
                |s| {
                    s.virtual_workspaces.workspace_rules.remove(0);
                },
                0,
            ),
            (
                "add a rule in front",
                |s| s.virtual_workspaces.workspace_rules.insert(0, added()),
                2,
            ),
            (
                "add a rule at the end",
                |s| s.virtual_workspaces.workspace_rules.push(added()),
                1,
            ),
            (
                "change an unrelated setting",
                |s| s.settings.animate = !s.settings.animate,
                1,
            ),
        ];
        let mut failures = vec![];
        let mut cases = 0;
        for first in names {
            for second in names {
                for (a, b) in spellings(first).into_iter().zip(spellings(second)) {
                    // The rule the edits touch, then two rules for one workspace: the
                    // duplicate-pairing case, which shifts when the first rule goes or one
                    // comes in front.
                    let rules = [
                        (2, "three", "'scrolling'".to_string()),
                        (0, "one", a.clone()),
                        (0, "one", b.clone()),
                    ];
                    for (form, written, keeps_text) in [
                        ("inline", list("inline", &rules), true),
                        ("positional", list("positional", &rules), true),
                        // An array of tables is flattened by any rules edit.
                        ("array of tables", tables(&rules), false),
                    ] {
                        let text = format!(
                            "[settings]\nanimate=false\n[keys]\n[virtual_workspaces]\nworkspace_names=['one','two','three']\n{written}"
                        );
                        let before = ConfigDocument::parse(&text)
                            .unwrap_or_else(|e| panic!("{form} does not load: {e}\n{text}"))
                            .source()
                            .unwrap()
                            .virtual_workspaces
                            .workspace_rules;
                        let warnings = removed_layout_warnings(&text).len();
                        for (edit_name, edit, at) in edits {
                            cases += 1;
                            let case = format!("{form}, {edit_name}, rules {a} then {b}");
                            let mut document = ConfigDocument::parse(&text).unwrap();
                            if let Err(e) = document.update(edit) {
                                failures.push(format!("{case}: edit refused: {e}"));
                                continue;
                            }
                            let written = document.to_string();
                            let after = match ConfigDocument::parse(&written) {
                                Ok(reloaded) => {
                                    reloaded.source().unwrap().virtual_workspaces.workspace_rules
                                }
                                Err(e) => {
                                    failures
                                        .push(format!("{case}: does not reload: {e}\n{written}"));
                                    continue;
                                }
                            };
                            if after.get(at..at + 2) != before.get(1..3) {
                                failures.push(format!(
                                    "{case}: the untouched rules read back as {:?}, were {:?}\n{written}",
                                    after.get(at..at + 2),
                                    before.get(1..3)
                                ));
                            }
                            if edit_name == "change the first rule"
                                && after[0].layout != Some(LayoutMode::MasterStack)
                            {
                                failures.push(format!("{case}: the edit was lost\n{written}"));
                            }
                            let warnings_after = removed_layout_warnings(&written).len();
                            if warnings_after != warnings {
                                failures.push(format!(
                                    "{case}: {warnings_after} warnings after the edit, {warnings} before\n{written}"
                                ));
                            }
                            if keeps_text {
                                let (first_at, second_at) = (
                                    written.find(&rule_text(form, &rules[1])),
                                    written.rfind(&rule_text(form, &rules[2])),
                                );
                                let untouched_in_order = match (first_at, second_at) {
                                    (Some(first_at), Some(second_at)) => {
                                        a == b || first_at < second_at
                                    }
                                    _ => false,
                                };
                                if !untouched_in_order {
                                    failures.push(format!(
                                        "{case}: an untouched rule lost its text or its place\n{written}"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {cases} cases failed; first:\n{}",
            failures.len(),
            failures[..failures.len().min(3)].join("\n---\n")
        );
    }
}

/// Keeping one unchanged rule outweighs pairing any number of edited ones.
#[test]
fn rule_pairing_keeps_an_unchanged_rule_over_many_edited_ones() {
    let rule = |workspace: i64, layout: &str| {
        toml::Value::Table(toml::map::Map::from_iter([
            ("workspace".to_string(), toml::Value::Integer(workspace)),
            ("layout".to_string(), toml::Value::String(layout.into())),
        ]))
    };
    let unchanged = rule(99, "bsp");
    let old: Vec<_> = (0..12).map(|w| rule(w, "bsp")).chain([unchanged.clone()]).collect();
    let new: Vec<_> =
        [unchanged].into_iter().chain((0..12).map(|w| rule(w, "scrolling"))).collect();
    let paired = super::document::pair_rules(&old, &new, [None, None]);
    assert_eq!(paired[0], Some(12), "{paired:?}");
}

/// Over random rule lists and random edits (each rule kept, changed in one property or removed,
/// and new rules put in anywhere), Settings pairs every rule the edit kept with an equal old rule,
/// never reorders rules, and keeps as many unchanged rules as the edit did.
#[test]
fn rule_pairing_keeps_every_untouched_rule_in_order_over_random_edits() {
    use toml::Value;

    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut below = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let rule = |below: &mut dyn FnMut(usize) -> usize| {
        let mut table = toml::map::Map::new();
        table.insert("workspace".into(), Value::Integer(below(2) as i64));
        match below(3) {
            0 => {}
            1 => drop(table.insert("layout".into(), Value::String("bsp".into()))),
            _ => drop(table.insert("layout".into(), Value::String("scrolling".into()))),
        }
        if below(2) == 0 {
            table.insert("display".into(), Value::String("left".into()));
        }
        if below(2) == 0 {
            table.insert("floating".into(), Value::Boolean(true));
        }
        Value::Table(table)
    };
    for case in 0..20_000 {
        let old: Vec<Value> = (0..below(6)).map(|_| rule(&mut below)).collect();
        // The edit, with the old rule each new rule came from and whether it changed.
        let mut new = Vec::new();
        let mut truth = Vec::new();
        for (index, value) in old.iter().enumerate() {
            match below(5) {
                0 => continue,
                1 => {
                    let mut changed = value.as_table().unwrap().clone();
                    let property = ["layout", "display", "floating"][below(3)];
                    if changed.remove(property).is_none() {
                        changed.insert(property.into(), Value::Boolean(true));
                    }
                    new.push(Value::Table(changed));
                    truth.push(None);
                }
                _ => {
                    new.push(value.clone());
                    truth.push(Some(index));
                }
            }
        }
        if below(3) == 0 {
            let at = below(new.len() + 1);
            new.insert(at, rule(&mut below));
            truth.insert(at, None);
        }
        let paired = super::document::pair_rules(&old, &new, [None, None]);
        let order: Vec<usize> = paired.iter().flatten().copied().collect();
        assert!(
            order.windows(2).all(|pair| pair[0] < pair[1]),
            "case {case}: rules reordered {paired:?}\nold {old:?}\nnew {new:?}"
        );
        // A changed or new rule can come out equal to some old rule; the edit is then ambiguous
        // and only the count of unchanged rules below holds.
        let ambiguous =
            (truth.iter().zip(&new)).any(|(kept, value)| kept.is_none() && old.contains(value));
        for (index, kept) in truth.iter().enumerate() {
            if let Some(kept) = kept
                && !ambiguous
            {
                assert!(
                    paired[index].is_some_and(|from| old[from] == old[*kept]),
                    "case {case}: kept rule {index} (old {kept}) paired with {:?}\nold {old:?}\nnew {new:?}",
                    paired[index]
                );
            }
        }
        let unchanged = (paired.iter().enumerate())
            .filter(|(index, from)| from.is_some_and(|from| old[from] == new[*index]))
            .count();
        assert!(unchanged >= truth.iter().flatten().count(), "case {case}");
    }
}

/// Removed layouts in bindings, positional containers and applied sources, and the floating
/// default through every representation.
mod removed_layouts_everywhere {
    use serde_json::json;

    use crate::common::config::*;

    #[test]
    fn a_floating_binding_ignores_an_unknown_named_argument() {
        let text = "[settings]\n[keys]\n'Alt + 1'={set_workspace_layout={workspace=2,mode='floating',extra=1}}\n";
        Config::parse_validated(text).unwrap();
    }

    #[test]
    fn a_binding_naming_two_commands_is_rejected() {
        let text =
            "[settings]\n[keys]\n'Alt + 1'={exec='hello',set_workspace_layout={mode='floating'}}\n";
        assert!(
            Config::parse_validated(text).is_err(),
            "accepted two commands as one: {:?}",
            Config::parse_validated(text).unwrap().binding_mode_specs
        );
    }

    #[test]
    fn a_positional_stack_table_is_rejected() {
        let text = "[settings.layout]\nstack=[4,35]\n[keys]\n";
        assert!(
            Config::parse_validated(text).is_err(),
            "accepted positional stack: {:?}",
            Config::parse_validated(text).unwrap().settings.layout.stack
        );
    }

    #[test]
    fn the_runtime_config_keeps_the_floating_default_through_json() {
        let cfg = Config::parse_validated("[settings.layout]\nmode='floating'\n[keys]\n").unwrap();
        let rt: Config = serde_json::from_value(serde_json::to_value(&cfg).unwrap()).unwrap();
        assert!(cfg.settings.layout == rt.settings.layout, "JSON default changed");
    }

    #[test]
    fn the_runtime_config_keeps_the_floating_default_through_ron() {
        let cfg = Config::parse_validated("[settings.layout]\nmode='floating'\n[keys]\n").unwrap();
        let rt: Config = ron::de::from_str(&ron::ser::to_string(&cfg).unwrap()).unwrap();
        assert!(
            cfg.settings.layout == rt.settings.layout,
            "replay default changed"
        );
    }

    #[test]
    fn an_unrelated_edit_keeps_a_positional_floating_default() {
        let text = "settings=[true,0.3,60.0,'linear',false,false,false,false,'top-to-bottom','Fn',true,[],{mode='floating'}]\n[keys]\n";
        let (mut doc, cfg) = ConfigDocument::load(text).unwrap();
        doc.update(|s| s.settings.animate = false).unwrap();
        let reloaded = Config::parse_validated(&doc.to_string()).unwrap();
        assert!(
            cfg.settings.layout == reloaded.settings.layout,
            "animate edit changed default"
        );
    }

    #[test]
    fn config_set_refuses_removed_layouts_in_positional_containers() {
        let mut bad = vec![];
        for name in [
            "traditional",
            "stack",
            "floating",
            "bsp",
            "master_stack",
            "scrolling",
        ] {
            for mode in [json!(name), json!({(name):{}}), json!({(name):[]})] {
                let removed = matches!(name, "traditional" | "stack" | "floating");
                for (key, value) in [
                    (
                        "virtual_workspaces",
                        json!([
                            "global",
                            true,
                            2,
                            true,
                            true,
                            false,
                            false,
                            false,
                            false,
                            ["one", "two"],
                            0,
                            false,
                            [],
                            [[0, mode]]
                        ]),
                    ),
                    (
                        "settings",
                        json!([true,0.3,60.0,"linear",false,false,false,false,"top-to-bottom","Fn",true,[],{"mode":mode}]),
                    ),
                    ("virtual_workspaces.workspace_rules", json!([[0, mode]])),
                    (
                        "virtual_workspaces.workspace_rules",
                        json!([{"workspace":0,"layout":mode}]),
                    ),
                    ("settings.layout.mode", mode.clone()),
                    ("settings.layout", json!({"mode":mode})),
                ] {
                    let mut doc = ConfigDocument::parse("[settings]\n[keys]\n").unwrap();
                    let result = doc.set(key, &value);
                    if result.is_err() != removed {
                        bad.push(format!("{key} {mode} -> {:?}", result.err()));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}/108 decisions wrong: {bad:?}", bad.len());
    }

    #[test]
    fn warnings_name_the_line_of_an_enum_tables_key() {
        for (text, lines) in [
            (
                "settings.layout.mode.stack={}\n[keys]\n[[virtual_workspaces.workspace_rules]]\nworkspace=0\nlayout.floating=[]\n",
                [1, 5],
            ),
            (
                "[settings.layout.mode.stack]\n[keys]\n[[virtual_workspaces.workspace_rules]]\nworkspace=0\n[virtual_workspaces.workspace_rules.layout.floating]\n",
                [1, 5],
            ),
            (
                "[settings.layout.mode]\n# layout name below\nstack={}\n[keys]\n[[virtual_workspaces.workspace_rules]]\nworkspace=0\n[virtual_workspaces.workspace_rules.layout]\n# dormant for future overrides\nfloating=[]\n",
                [3, 9],
            ),
            (
                "[settings.layout]\nmode={\n  stack={}\n}\n[keys]\n[[virtual_workspaces.workspace_rules]]\nworkspace=0\nlayout={\n  floating=[]\n}\n",
                [3, 9],
            ),
        ] {
            Config::parse_validated(text).unwrap();
            let warnings = removed_layout_warnings(text);
            assert!(
                warnings.len() == 2
                    && warnings
                        .iter()
                        .zip(lines)
                        .all(|(w, n)| w.starts_with(&format!("line {n}:"))),
                "{text} => {warnings:?}"
            );
        }
    }

    #[test]
    fn applying_a_source_keeps_the_floating_default() {
        let doc = ConfigDocument::parse("[settings.layout]\nmode='scrolling'\n[keys]\n").unwrap();
        let mut v = serde_json::to_value(doc.source().unwrap()).unwrap();
        v["settings"]["layout"]["mode"] = json!("floating");
        // Same decode and edit as RiftRequest::ApplySettingsSource. Refusal is OK;
        // accepting the request as an instruction to tile every workspace isn't.
        if let Ok(request) = serde_json::from_value::<ConfigSource>(v) {
            let edited = doc
                .edited(|s| {
                    *s = request;
                    Ok(())
                })
                .unwrap();
            assert!(
                edited.config.settings.layout.floating,
                "accepted floating but wrote {}",
                edited.document
            );
        }
    }

    #[test]
    fn applying_a_source_that_names_traditional_is_refused() {
        let doc = ConfigDocument::parse("[settings.layout]\nmode='scrolling'\n[keys]\n").unwrap();
        let mut v = serde_json::to_value(doc.source().unwrap()).unwrap();
        v["settings"]["layout"]["mode"] = json!("traditional");
        let request = rift_protocol::RiftRequest::ApplySettingsSource {
            expected_revision: 0,
            source: v,
        };
        let bytes = serde_json::to_vec(&request).unwrap();
        let Ok(rift_protocol::RiftRequest::ApplySettingsSource { source, .. }) =
            serde_json::from_slice(&bytes)
        else {
            return;
        };
        let Ok(incoming) = serde_json::from_value::<ConfigSource>(source) else {
            return;
        };
        let edited = doc.edited(|s| {
            *s = incoming;
            Ok(())
        });
        if let Ok(edited) = edited {
            panic!("traditional accepted over IPC: {}", edited.document);
        }
    }
}

#[test]
fn border_defaults_match_shipped_default_toml() {
    let shipped = Config::default();
    assert_eq!(shipped.settings.ui.border, BorderSettings::default());
    assert!(shipped.validate().is_empty(), "{:?}", shipped.validate());
    // Shipped default gaps are 8; struct defaults for omitted keys stay 0.
    assert_eq!(shipped.settings.layout.gaps.outer.top, 8.0);
    assert_eq!(shipped.settings.layout.gaps.outer.left, 8.0);
    assert_eq!(shipped.settings.layout.gaps.outer.bottom, 8.0);
    assert_eq!(shipped.settings.layout.gaps.outer.right, 8.0);
    assert_eq!(shipped.settings.layout.gaps.inner.horizontal, 8.0);
    assert_eq!(shipped.settings.layout.gaps.inner.vertical, 8.0);

    let minimal = Config::parse("[keys]\n[settings]").unwrap();
    assert_eq!(minimal.settings.ui.border, BorderSettings::default());
    assert!(minimal.settings.ui.border.enabled);
    assert_eq!(minimal.settings.layout.gaps, GapSettings::default());
    assert_eq!(minimal.settings.layout.gaps.outer.top, 0.0);
    assert_eq!(minimal.settings.layout.gaps.inner.horizontal, 0.0);
}

#[test]
fn border_color_parsing_and_validation() {
    assert_eq!(
        parse_hex_color("#14a9de"),
        Some(RgbaColor {
            r: 0x14 as f64 / 255.0,
            g: 0xa9 as f64 / 255.0,
            b: 0xde as f64 / 255.0,
            a: 1.0,
        })
    );
    assert_eq!(
        parse_hex_color("#7D889473"),
        Some(RgbaColor {
            r: 0x7d as f64 / 255.0,
            g: 0x88 as f64 / 255.0,
            b: 0x94 as f64 / 255.0,
            a: 0x73 as f64 / 255.0,
        })
    );
    for invalid in [
        "blue",
        "14a9de",
        "#123",
        "#12345",
        "#1234567",
        "#123456789",
        "#gggggg",
        "",
    ] {
        assert!(parse_hex_color(invalid).is_none(), "{invalid}");
    }

    let mut border = BorderSettings::default();
    border.start_color = "blue".to_string();
    border.end_color = "#123".to_string();
    border.unfocused_color = "not-a-color".to_string();
    let issues = border.validate();
    assert_eq!(issues.len(), 3, "{issues:?}");
    assert!(issues[0].contains("ui.border.start_color") && issues[0].contains("blue"));
    assert!(issues[1].contains("ui.border.end_color") && issues[1].contains("#123"));
    assert!(issues[2].contains("ui.border.unfocused_color") && issues[2].contains("not-a-color"));
}

#[test]
fn border_width_validation_and_unfocused_width() {
    for invalid in [0.0, 0.5, -1.0, 20.5, f64::NAN, f64::INFINITY] {
        let mut border = BorderSettings::default();
        border.width = invalid;
        let issues = border.validate();
        assert_eq!(issues.len(), 1, "width={invalid}: {issues:?}");
        assert!(issues[0].contains("ui.border.width"), "{issues:?}");
    }
    for valid in [1.0, 6.0, 20.0] {
        let mut border = BorderSettings::default();
        border.width = valid;
        assert!(border.validate().is_empty(), "width={valid}");
    }

    let mut border = BorderSettings {
        enabled: true,
        width: 6.0,
        unfocused: true,
        ..BorderSettings::default()
    };
    let gaps = |g| InnerGaps { horizontal: g, vertical: g };
    assert_eq!(border.unfocused_width(&gaps(0.0)), None);
    assert_eq!(border.unfocused_width(&gaps(8.0)), Some(2.0));
    assert_eq!(border.unfocused_width(&gaps(20.0)), Some(6.0));
    assert_eq!(
        border.unfocused_width(&InnerGaps {
            horizontal: 6.5,
            vertical: 10.0
        }),
        None
    );

    border.width = 4.0;
    assert_eq!(border.unfocused_width(&gaps(8.0)), Some(4.0));

    border.unfocused = false;
    assert_eq!(border.unfocused_width(&gaps(20.0)), None);
}

#[test]
fn border_config_round_trip() {
    let mut doc = ConfigDocument::default();
    doc.update(|source| {
        source.settings.ui.border.width = 4.0;
        source.settings.ui.border.start_color = "#112233".to_string();
        source.settings.ui.border.end_color = "#44556677".to_string();
        source.settings.ui.border.unfocused = true;
        source.settings.ui.border.unfocused_color = "#8899aa80".to_string();
    })
    .unwrap();
    let parsed = Config::parse_validated(&doc.to_string()).unwrap();
    assert_eq!(parsed.settings.ui.border.width, 4.0);
    assert_eq!(parsed.settings.ui.border.start_color, "#112233");
    assert_eq!(parsed.settings.ui.border.end_color, "#44556677");
    assert!(parsed.settings.ui.border.unfocused);
    assert_eq!(parsed.settings.ui.border.unfocused_color, "#8899aa80");
}

#[test]
fn glow_defaults_match_shipped_default_toml_and_stay_off() {
    let shipped = Config::default();
    assert_eq!(shipped.settings.ui.glow, GlowSettings::default());
    assert!(!shipped.settings.ui.glow.enabled);
    assert!(shipped.settings.ui.glow.tools.is_empty());
    let minimal = Config::parse("[keys]\n[settings]").unwrap();
    assert_eq!(minimal.settings.ui.glow, GlowSettings::default());
    assert!(!minimal.settings.ui.glow.is_active());
}

#[test]
fn glow_table_round_trips_and_its_tools_are_trimmed_and_deduplicated() {
    let config = Config::parse(
        "[keys]\n[settings.ui.glow]\nenabled = true\ntools = [\" com.superduper.superwhisper \", \"com.superduper.superwhisper\", \"dev.example.notinstalled\"]\n",
    )
    .unwrap();
    let glow = &config.settings.ui.glow;
    assert!(glow.enabled);
    assert_eq!(glow.normalized_tools(), [
        "com.superduper.superwhisper",
        "dev.example.notinstalled"
    ]);
    assert!(glow.is_active());
    assert!(config.validate().is_empty(), "{:?}", config.validate());
    let text = toml::to_string(glow).unwrap();
    let back: GlowSettings = toml::from_str(&text).unwrap();
    assert_eq!(&back, glow);

    let empty = GlowSettings {
        enabled: true,
        tools: vec!["  ".into()],
    };
    let issues = empty.validate();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert!(issues[0].contains("ui.glow.tools"), "{issues:?}");
    assert!(
        !GlowSettings {
            enabled: false,
            tools: vec!["a.b".into()]
        }
        .is_active()
    );

    assert!(Config::parse("[keys]\n[settings.ui.glow]\nmystery = 1\n").is_err());
}

#[test]
fn placement_settings_and_next_display_commands_round_trip() {
    use reactor::{Command, ReactorCommand};
    use rift_protocol::DisplaySelector;

    let shipped = Config::parse("[keys]\n[settings]").unwrap().settings;
    assert!(shipped.open_apps_on_focused_display && shipped.merge_desktops_on_unplug);

    let text = r#"
[settings]
open_apps_on_focused_display = false
merge_desktops_on_unplug = false
[keys]
"Alt + N" = { move_window_to_display = { selector = "next", follow = true } }
"Alt + M" = { move_window_to_display = { selector = "next" } }
"Alt + F" = { focus_display = "next" }
"#;
    let source = ConfigDocument::load(text).unwrap().0.source().unwrap();
    assert!(!source.settings.open_apps_on_focused_display);
    assert!(!source.settings.merge_desktops_on_unplug);
    let command = |command| WmCommand::ReactorCommand(Command::Reactor(command));
    for (key, follow) in [("Alt + N", true), ("Alt + M", false)] {
        assert_eq!(
            source.keys[key],
            command(ReactorCommand::MoveWindowToDisplay {
                selector: DisplaySelector::Next,
                window_id: None,
                follow,
            })
        );
    }
    assert_eq!(
        source.keys["Alt + F"],
        command(ReactorCommand::FocusDisplay(DisplaySelector::Next))
    );

    let mut document = ConfigDocument::default();
    document.update(|saved| *saved = source.clone()).unwrap();
    let saved = ConfigDocument::load(&document.to_string()).unwrap().0.source().unwrap();
    assert!(saved == source, "as a config file");
    let json = serde_json::to_value(&source).unwrap();
    let sent = serde_json::from_value::<ConfigSource>(json).unwrap();
    assert!(sent == source, "as Settings sends it");
}

#[test]
fn overview_swipe_and_mouse_buttons_defaults_match_shipped_config() {
    let shipped = Config::default();
    assert!(!shipped.settings.gestures.overview_swipe);
    assert!(!GestureSettings::default().overview_swipe);
    assert!(shipped.mouse_buttons.is_empty());
    let minimal = Config::parse("[settings]\n[keys]\n").unwrap();
    assert!(!minimal.settings.gestures.overview_swipe);
    assert!(minimal.mouse_buttons.is_empty());
}

#[test]
fn mouse_button_names_validation_press_keys_and_round_trip() {
    use crate::actor::wm_controller::WmCmd;

    assert_eq!(mouse_button_number("middle"), Some(2));
    assert_eq!(mouse_button_number("button4"), Some(3));
    assert_eq!(mouse_button_number("button32"), Some(31));
    for bad in [
        "left", "right", "side", "button0", "button3", "button33", "button04", "Middle",
    ] {
        assert_eq!(mouse_button_number(bad), None, "{bad}");
    }

    let err =
        Config::parse("[settings]\n[mouse_buttons.side]\nclick = \"reload_config\"\n[keys]\n")
            .unwrap_err();
    assert!(
        err.to_string()
            .contains("mouse_buttons.side is not a button. Use middle or button4 to button32"),
        "{err}"
    );

    // Empty button table is an error.
    assert!(Config::parse("[settings]\n[mouse_buttons.middle]\n[keys]\n").is_err());

    // Modifier-only press_keys is rejected in both [keys] and [mouse_buttons].
    for bad in [
        "[settings]\n[keys]\n\"Alt + A\" = { press_keys = \"Ctrl + Shift\" }\n",
        "[settings]\n[keys]\n\"Alt + A\" = { press_keys = \"Fn\" }\n",
        "[settings]\n[mouse_buttons.button4]\nclick = { press_keys = \"Meta\" }\n[keys]\n",
    ] {
        assert!(Config::parse(bad).is_err(), "expected error for: {bad}");
    }

    // Unknown command in [mouse_buttons] uses the same validation error as [keys].
    let key_err =
        Config::parse("[settings]\n[keys]\n\"Alt + A\" = \"reload_confg\"\n").unwrap_err();
    let btn_err =
        Config::parse("[settings]\n[mouse_buttons.middle]\nclick = \"reload_confg\"\n[keys]\n")
            .unwrap_err();
    assert!(
        key_err.to_string().contains("WmCommand") && btn_err.to_string().contains("WmCommand"),
        "keys={key_err}\nmouse_buttons={btn_err}"
    );

    // Valid buttons, sequences, press_keys and modifier combinations round-trip cleanly.
    let text = r#"
[settings]
[settings.gestures]
overview_swipe = true

[modifier_combinations]
comb1 = "Meta"

[mouse_buttons.middle]
click = "show_mission_control_all"

[mouse_buttons.button4]
click = { press_keys = "comb1 + BracketLeft" }
drag_left = "prev_workspace"
drag_right = ["next_workspace", "reload_config"]

[keys]
"Alt + B" = { press_keys = "Meta + BracketLeft" }
"#;
    let config = Config::parse(text).unwrap();
    assert!(config.settings.gestures.overview_swipe);
    assert!(config.validate().is_empty(), "{:?}", config.validate());
    assert_eq!(
        config.mouse_buttons["button4"].click,
        Some(WmCommand::Wm(WmCmd::PressKeys("Meta + BracketLeft".into())))
    );

    // Document edits preserve mouse_buttons and remove empty button tables.
    let mut doc = ConfigDocument::parse(text).unwrap();
    doc.update(|s| {
        s.mouse_buttons.insert("button5".into(), MouseButtonBinding {
            click: Some(WmCommand::Wm(WmCmd::PressKeys("Meta + Space".into()))),
            drag_left: None,
            drag_right: None,
        });
    })
    .unwrap();
    assert_eq!(
        doc.runtime().unwrap().mouse_buttons["button5"].click,
        Some(WmCommand::Wm(WmCmd::PressKeys("Meta + Space".into())))
    );
    doc.update(|s| {
        s.mouse_buttons.remove("button5");
    })
    .unwrap();
    assert!(!doc.runtime().unwrap().mouse_buttons.contains_key("button5"));
}

#[test]
fn maximize_on_title_bar_double_click_defaults_off_and_round_trips() {
    let default = Config::default();
    assert!(!default.settings.maximize_on_title_bar_double_click);

    let default_toml = Config::parse(include_str!("../../../rift.default.toml")).unwrap();
    assert!(!default_toml.settings.maximize_on_title_bar_double_click);

    let mut doc = ConfigDocument::parse("[settings]\n[keys]\n").unwrap();
    assert!(!doc.runtime().unwrap().settings.maximize_on_title_bar_double_click);
    doc.update(|s| {
        s.settings.maximize_on_title_bar_double_click = true;
    })
    .unwrap();
    let reparsed = Config::parse(&doc.to_string()).unwrap();
    assert!(reparsed.settings.maximize_on_title_bar_double_click);
    assert!(reparsed.validate().is_empty(), "{:?}", reparsed.validate());
}

#[test]
fn non_finite_gaps_are_rejected_including_per_display_overrides() {
    for bad in [
        "[settings.layout.gaps.outer]\nleft = nan\n[keys]\n",
        "[settings.layout.gaps.outer]\ntop = inf\n[keys]\n",
        "[settings.layout.gaps.inner]\nhorizontal = nan\n[keys]\n",
        "[settings.layout.gaps.per_display.\"disp-1\".outer]\nleft = nan\n[keys]\n",
        "[settings.layout.gaps.per_display.\"disp-1\".inner]\nvertical = inf\n[keys]\n",
    ] {
        let cfg = Config::parse(bad).unwrap();
        let issues = cfg.validate();
        assert!(
            !issues.is_empty(),
            "expected validation error for non-finite gap config: {bad}"
        );
    }
}

#[test]
fn app_rules_edited_or_added_keep_their_comments_in_both_spellings() {
    let edit = |text: &str| {
        let mut document = ConfigDocument::parse(text).unwrap();
        document
            .update(|source| {
                let rules = &mut source.virtual_workspaces.app_rules;
                rules[0].floating = Some(true);
                rules.push(AppWorkspaceRule {
                    app_id: Some("org.example.Notes".into()),
                    floating: Some(false),
                    ..Default::default()
                });
            })
            .unwrap();
        let saved = document.to_string();
        let rules = ConfigDocument::parse(&saved).unwrap().source().unwrap();
        let rules = rules.virtual_workspaces.app_rules;
        assert_eq!(rules.len(), 2, "{saved}");
        assert_eq!(
            (rules[0].floating, rules[0].workspace.is_some()),
            (Some(true), true)
        );
        assert_eq!(rules[1].floating, Some(false));
        saved
    };
    let inline = edit(
        "[settings]\n[keys]\n[virtual_workspaces]\napp_rules = [\n  # keep the editor here\n  \
         { app_id = \"org.example.Editor\", workspace = 1 },\n  # end of rules\n]\n",
    );
    for kept in ["# keep the editor here", "# end of rules"] {
        assert!(inline.contains(kept), "{inline}");
    }
    let tables = edit(
        "[settings]\n[keys]\n[virtual_workspaces]\n[[virtual_workspaces.app_rules]]\n\
         app_id = 'org.example.Editor' # the editor\nworkspace = 1\n",
    );
    assert!(tables.contains("# the editor"), "{tables}");
    assert_eq!(
        tables.matches("[[virtual_workspaces.app_rules]]").count(),
        2,
        "{tables}"
    );
    // A narrower rule goes before the one it narrows, and both spellings keep every comment.
    let insert = |text: &str| {
        let mut document = ConfigDocument::parse(text).unwrap();
        document
            .update(|source| {
                let rules = &mut source.virtual_workspaces.app_rules;
                rules[1].floating = Some(true);
                rules.insert(1, AppWorkspaceRule {
                    app_id: Some("org.example.Editor".into()),
                    title_regex: Some("^Settings$".into()),
                    floating: Some(true),
                    ..Default::default()
                });
            })
            .unwrap();
        let saved = document.to_string();
        let rules = ConfigDocument::parse(&saved).unwrap().source().unwrap();
        let rules = rules.virtual_workspaces.app_rules;
        let read: Vec<_> = rules
            .iter()
            .map(|rule| {
                (
                    rule.app_id.as_deref(),
                    rule.title_regex.as_deref(),
                    rule.floating,
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                (Some("org.example.Notes"), None, None),
                (Some("org.example.Editor"), Some("^Settings$"), Some(true)),
                (Some("org.example.Editor"), Some(".*"), Some(true)),
            ],
            "{saved}"
        );
        saved
    };
    let inline = insert(
        "[settings]\n[keys]\n[virtual_workspaces]\napp_rules = [\n  # notes first\n  \
         { app_id = \"org.example.Notes\", workspace = 2 },\n  # every editor window\n  \
         { app_id = \"org.example.Editor\", title_regex = \".*\", workspace = 1 },\n  \
         # end of rules\n]\n",
    );
    for kept in ["# notes first", "# every editor window", "# end of rules"] {
        assert!(inline.contains(kept), "{inline}");
    }
    let tables = insert(
        "[settings]\n[keys]\n[virtual_workspaces]\n[[virtual_workspaces.app_rules]]\n\
         app_id = 'org.example.Notes' # notes first\nworkspace = 2\n\n\
         [[virtual_workspaces.app_rules]]\n# every editor window\n\
         app_id = 'org.example.Editor'\ntitle_regex = '.*'\nworkspace = 1\n",
    );
    for kept in [
        "# notes first",
        "# every editor window",
        "app_id = 'org.example.Editor'",
    ] {
        assert!(tables.contains(kept), "{tables}");
    }
    assert_eq!(
        tables.matches("[[virtual_workspaces.app_rules]]").count(),
        3,
        "{tables}"
    );
}

#[test]
fn inserting_app_rules_keeps_line_comments_on_their_original_rules() {
    for (body, index, keep) in [
        ("\n # example only\n", 0, "# example only"),
        (
            "\n {app_id='com.test.Mail'}, # mail\n # end\n",
            1,
            "{app_id='com.test.Mail'}, # mail",
        ),
        (
            "\n {app_id='com.test.Mail'} # mail\n # end\n",
            1,
            "{app_id='com.test.Mail'} # mail",
        ),
        (
            "\n {app_id='com.test.Mail'}, # mail\n # notes\n {app_id='com.test.Notes'},\n",
            1,
            "{app_id='com.test.Mail'}, # mail",
        ),
        (
            " # opening\n {app_id='com.test.Mail'},\n",
            0,
            "app_rules = [ # opening",
        ),
    ] {
        let mut doc = ConfigDocument::parse(&format!(
            "[settings]\n[keys]\n[virtual_workspaces]\napp_rules = [{body}] # closing\n"
        ))
        .unwrap();
        doc.update(|source| {
            source.virtual_workspaces.app_rules.insert(index, AppWorkspaceRule {
                app_id: Some("com.test.New".into()),
                floating: Some(true),
                ..Default::default()
            })
        })
        .unwrap();
        let text = doc.to_string();
        assert!(text.contains(keep) && text.contains("] # closing"), "{text}");
        for note in ["# end", "# notes"] {
            if body.contains(note) {
                assert!(
                    text.find("com.test.New").unwrap() < text.find(note).unwrap(),
                    "{text}"
                );
            }
        }
        let mut again = ConfigDocument::parse(&text).unwrap();
        again
            .update(|source| source.virtual_workspaces.app_rules[index].floating = Some(true))
            .unwrap();
        assert_eq!(again.to_string(), text);
    }
}

#[test]
fn tiling_preserves_the_removed_positions_notes() {
    for position in [
        "position = { x=0.5, y=0.5 } # center",
        "[virtual_workspaces.app_rules.position] # center\nx=0.5 # across\ny=0.5 # down",
    ] {
        let mut doc = ConfigDocument::parse(&format!("[settings]\n[keys]\n[virtual_workspaces]\n[[virtual_workspaces.app_rules]]\napp_id='org.example.Editor'\ntitle_regex='(?-i:^Settings$)'\nfloating = true # floats\n# placement\n{position}\n")).unwrap();
        doc.update(|source| {
            let rule = &mut source.virtual_workspaces.app_rules[0];
            rule.floating = Some(false);
            rule.position = None;
        })
        .unwrap();
        let text = doc.to_string();
        for note in [
            "# placement",
            "# center",
            "# across",
            "# down",
            "floating = false # floats",
        ] {
            if position.contains(note)
                || matches!(note, "# placement" | "floating = false # floats")
            {
                assert_eq!(text.matches(note).count(), 1, "{text}");
            }
        }
        let rules = ConfigDocument::parse(&text)
            .unwrap()
            .source()
            .unwrap()
            .virtual_workspaces
            .app_rules;
        assert_eq!((rules[0].floating, rules[0].position), (Some(false), None));
    }
}

#[test]
fn tiling_preserves_multiline_and_dotted_position_notes_in_both_spellings() {
    for (name, input, expected_floating) in [
        (
            "table_multiline_inline_position",
            "[settings]\n[keys]\n[virtual_workspaces]\n\
             [[virtual_workspaces.app_rules]]\n\
             app_id = \"com.example.Mail\" # mail id\n\
             workspace = 1\n\n\
             # editor floats in the middle\n\
             [[virtual_workspaces.app_rules]]\n\
             app_id = \"org.example.Editor\" # editor id\n\
             title_regex = \"(?-i:^Settings$)\"\n\
             floating = true # editor floats\n\
             # where it goes\n\
             position = {\n\
               x = 0.5, # horizontal\n\
               y = 0.5  # vertical\n\
             } # editor position\n\
             # which workspace\n\
             workspace = 1 # editor workspace\n\
             focus = true # editor focus\n",
            Some(false),
        ),
        (
            "table_multiline_trailing_comma_position",
            "[settings]\n[keys]\n[virtual_workspaces]\n\
             [[virtual_workspaces.app_rules]]\n\
             app_id = \"org.example.Editor\"\n\
             floating = true # floats\n\
             # where\n\
             position = { # pos open\n\
               # before x\n\
               x = 0.5, # horizontal\n\
               # before y\n\
               y = 0.5, # vertical\n\
               # pos close\n\
             } # pos end\n",
            Some(false),
        ),
        (
            "table_dotted_position",
            "[settings]\n[keys]\n[virtual_workspaces]\n\
             [[virtual_workspaces.app_rules]]\n\
             app_id = \"org.example.Editor\"\n\
             floating = true # floats\n\
             # pos x\n\
             position.x = 0.5 # horizontal\n\
             # pos y\n\
             position.y = 0.5 # vertical\n",
            Some(false),
        ),
        (
            "table_subtable_and_size_kept",
            "[settings]\n[keys]\n[virtual_workspaces]\n\
             [[virtual_workspaces.app_rules]]\n\
             app_id = \"org.example.Editor\"\n\
             floating = true # floats\n\
             # where\n\
             [virtual_workspaces.app_rules.position] # pos header\n\
             x = 0.5 # horizontal\n\
             y = 0.5 # vertical\n\
             [virtual_workspaces.app_rules.size] # size header\n\
             w = 640 # wide\n\
             h = 480 # high\n",
            Some(false),
        ),
        (
            "table_cleared_floating_and_position",
            "[settings]\n[keys]\n[virtual_workspaces]\n\
             [[virtual_workspaces.app_rules]]\n\
             app_id = \"org.example.Editor\"\n\
             floating = true # floats\n\
             # where\n\
             position = {\n\
               x = 0.5, # horizontal\n\
               y = 0.5  # vertical\n\
             }\n",
            None,
        ),
        (
            "inline_rule_multiline_position",
            "[settings]\n[keys]\n[virtual_workspaces]\n\
             app_rules = [\n\
               { app_id = \"org.example.Editor\", floating = true, position = {\n\
                 x = 0.5, # horizontal\n\
                 y = 0.5  # vertical\n\
               } }, # editor trailing\n\
             ]\n",
            Some(false),
        ),
        (
            "inline_rule_floating_first_trailing_comma_position",
            "[settings]\n[keys]\n[virtual_workspaces]\n\
             app_rules = [\n\
               { floating = true, app_id = \"org.example.Editor\", position = { # pos open\n\
                 x = 0.5, # horizontal\n\
                 y = 0.5, # vertical\n\
                 # pos close\n\
               } },\n\
             ]\n",
            Some(false),
        ),
    ] {
        let mut doc = ConfigDocument::parse(input).unwrap();
        let target_idx = doc
            .source()
            .unwrap()
            .virtual_workspaces
            .app_rules
            .iter()
            .position(|rule| rule.app_id.as_deref() == Some("org.example.Editor"))
            .unwrap();
        doc.update(|source| {
            let rule = &mut source.virtual_workspaces.app_rules[target_idx];
            rule.floating = expected_floating;
            rule.position = None;
        })
        .unwrap();
        fn comments(text: &str) -> Vec<&str> {
            let mut list: Vec<_> = text
                .lines()
                .filter_map(|line| line.find('#').map(|at| line[at..].trim_end()))
                .collect();
            list.sort_unstable();
            list
        }
        let expected_comments = comments(input);
        let saved = doc.to_string();
        assert_eq!(
            comments(&saved),
            expected_comments,
            "{name}: comments changed:\n{saved}"
        );
        let mut reloaded = ConfigDocument::parse(&saved).unwrap();
        let rules = reloaded.source().unwrap().virtual_workspaces.app_rules;
        assert_eq!(
            (rules[target_idx].floating, rules[target_idx].position),
            (expected_floating, None),
            "{name}:\n{saved}"
        );
        // Repeat no-op save is identical, and toggling floating back keeps every comment.
        reloaded
            .update(|source| {
                let rule = &mut source.virtual_workspaces.app_rules[target_idx];
                rule.floating = expected_floating;
                rule.position = None;
            })
            .unwrap();
        assert_eq!(reloaded.to_string(), saved, "{name}: repeat save changed text");
        reloaded
            .update(|source| {
                source.virtual_workspaces.app_rules[target_idx].floating = Some(true);
            })
            .unwrap();
        let refload = reloaded.to_string();
        assert_eq!(
            comments(&refload),
            expected_comments,
            "{name} after re-float: comments changed:\n{refload}"
        );
    }
}

#[test]
fn app_rules_removal_reorder_and_transitions_preserve_comments_in_both_spellings() {
    let apply = |text: &str, edit: &dyn Fn(&mut Vec<AppWorkspaceRule>)| -> String {
        let mut doc = ConfigDocument::parse(text).unwrap();
        let mut expected = doc.source().unwrap().virtual_workspaces.app_rules;
        edit(&mut expected);
        doc.update(|source| edit(&mut source.virtual_workspaces.app_rules)).unwrap();
        let saved = doc.to_string();
        let mut reloaded = ConfigDocument::parse(&saved).unwrap();
        assert_eq!(
            reloaded.source().unwrap().virtual_workspaces.app_rules,
            expected,
            "typed round-trip mismatch:\n{saved}"
        );
        reloaded.update(|_| {}).unwrap();
        assert_eq!(reloaded.to_string(), saved, "no-op repeat save changed text");
        saved
    };
    let rule = |app_id: &str| AppWorkspaceRule {
        app_id: Some(app_id.into()),
        ..Default::default()
    };

    // Settings remove and reorder keep untouched rules verbatim (no injected focus = false)
    // and retain both inline and closing comments.
    let settings_input = "[settings]\n[keys]\n[virtual_workspaces]\n\
                          app_rules = [\n\
                            {app_id=\"com.example.Mail\"},\n\
                            {app_id=\"org.example.Editor\"}, # editor note\n\
                            # end of list\n\
                          ]\n";
    let removed = apply(settings_input, &|rules| {
        rules.remove(0);
    });
    assert!(
        removed.contains("{app_id=\"org.example.Editor\"}, # editor note")
            && removed.contains("# end of list")
            && !removed.contains("focus = false"),
        "{removed}"
    );
    let moved = apply(settings_input, &|rules| {
        rules.swap(0, 1);
    });
    assert!(
        moved.contains("{app_id=\"org.example.Editor\"}, # editor note")
            && moved.contains("{app_id=\"com.example.Mail\"},")
            && moved.contains("# end of list")
            && !moved.contains("focus = false")
            && moved.find("# editor note").unwrap() < moved.find("com.example.Mail").unwrap(),
        "{moved}"
    );

    // Full inline transition lifecycle: insert -> reorder -> edit -> deletes -> empty -> re-insert.
    let mut cur = "[settings]\n[keys]\n[virtual_workspaces]\n\
                   app_rules = [ # opening\n\
                     # mail lead\n\
                     { app_id = \"com.example.Mail\" }, # mail trail\n\
                     # editor lead\n\
                     { app_id = \"org.example.Editor\" }, # editor trail\n\
                     # end of list\n\
                   ] # outer\n"
        .to_string();
    cur = apply(&cur, &|rules| rules.insert(0, rule("org.example.Notes")));
    cur = apply(&cur, &|rules| {
        let editor = rules.remove(2);
        rules.insert(0, editor);
    });
    assert!(
        cur.find("# editor lead").unwrap() < cur.find("# mail lead").unwrap()
            && cur.find("# editor trail").unwrap() < cur.find("# mail lead").unwrap(),
        "{cur}"
    );
    cur = apply(&cur, &|rules| rules[0].floating = Some(true));
    cur = apply(&cur, &|rules| {
        rules.remove(1);
    });
    cur = apply(&cur, &|rules| {
        rules.remove(1);
    });
    for note in [
        "# opening",
        "# editor lead",
        "# editor trail",
        "# end of list",
        "] # outer",
    ] {
        assert!(cur.contains(note), "missing {note}:\n{cur}");
    }
    cur = apply(&cur, &|rules| rules.clear());
    for note in ["# opening", "# end of list", "] # outer"] {
        assert!(cur.contains(note), "empty array lost {note}:\n{cur}");
    }
    cur = apply(&cur, &|rules| rules.push(rule("com.example.Mail")));
    assert!(
        cur.find("# opening").unwrap() < cur.find("com.example.Mail").unwrap()
            && cur.find("com.example.Mail").unwrap() < cur.find("# end of list").unwrap()
            && cur.contains("] # outer"),
        "{cur}"
    );

    // No-trailing-comma inline delete last, delete first and swap.
    let no_tc = "[settings]\n[keys]\n[virtual_workspaces]\n\
                 app_rules = [\n\
                   # mail lead\n\
                   { app_id = \"com.example.Mail\" }, # mail trail\n\
                   # editor lead\n\
                   { app_id = \"org.example.Editor\" } # editor trail\n\
                   # end of list\n\
                 ]\n";
    let del_last = apply(no_tc, &|rules| {
        rules.remove(1);
    });
    for note in ["# mail lead", "# mail trail", "# end of list"] {
        assert!(del_last.contains(note), "{del_last}");
    }
    let del_first = apply(no_tc, &|rules| {
        rules.remove(0);
    });
    for note in ["# editor lead", "# editor trail", "# end of list"] {
        assert!(del_first.contains(note), "{del_first}");
    }
    let swapped = apply(no_tc, &|rules| rules.swap(0, 1));
    for note in [
        "# mail lead",
        "# mail trail",
        "# editor lead",
        "# editor trail",
        "# end of list",
    ] {
        assert!(swapped.contains(note), "{swapped}");
    }

    // One-line and CRLF inline arrays preserve formatting and comments across swap/delete.
    let one_line = "[settings]\n[keys]\n[virtual_workspaces]\n\
                    app_rules = [{ app_id = \"com.example.Mail\" }, \
                    { app_id = \"org.example.Editor\" }] # one line\n";
    let ol_swap = apply(one_line, &|rules| rules.swap(0, 1));
    assert!(
        ol_swap.contains("# one line") && !ol_swap.contains("focus = false"),
        "{ol_swap}"
    );
    let crlf = "[settings]\r\n[keys]\r\n[virtual_workspaces]\r\napp_rules = [\r\n\
                \x20 # mail\r\n  { app_id = \"com.example.Mail\" }, # mail trail\r\n\
                \x20 # editor\r\n  { app_id = \"org.example.Editor\" }, # editor trail\r\n\
                \x20 # end\r\n]\r\n";
    let crlf_swap = apply(crlf, &|rules| rules.swap(0, 1));
    for note in [
        "# mail",
        "# mail trail",
        "# editor",
        "# editor trail",
        "# end",
    ] {
        assert!(crlf_swap.contains(note), "{crlf_swap}");
    }

    // Array of tables with subtables and interleaved sections keeps table spelling, subtable
    // ownership and comments across reorder and removal.
    let tables_sub = "[settings]\nanimate = true # keep\n[virtual_workspaces]\n\
                      # editor lead\n\
                      [[virtual_workspaces.app_rules]] # editor hdr\n\
                      app_id = \"org.example.Editor\" # editor id\n\
                      floating = true\n\
                      [virtual_workspaces.app_rules.position] # pos hdr\n\
                      x = 0.5 # across\n\
                      y = 0.5 # down\n\n\
                      # mail lead\n\
                      [[virtual_workspaces.app_rules]] # mail hdr\n\
                      app_id = \"com.example.Mail\" # mail id\n\
                      workspace = 1\n\
                      [virtual_workspaces.app_rules.size] # size hdr\n\
                      w = 640 # wide\n\
                      h = 480 # high\n\n\
                      [keys]\n\"Alt + H\" = \"close_window\" # key\n";
    let swapped_sub = apply(tables_sub, &|rules| rules.swap(0, 1));
    assert_eq!(
        swapped_sub.matches("[[virtual_workspaces.app_rules]]").count(),
        2,
        "{swapped_sub}"
    );
    for note in [
        "# editor lead",
        "# editor hdr",
        "# editor id",
        "# pos hdr",
        "# across",
        "# down",
        "# mail lead",
        "# mail hdr",
        "# mail id",
        "# size hdr",
        "# wide",
        "# high",
        "# keep",
        "# key",
    ] {
        assert!(swapped_sub.contains(note), "missing {note}:\n{swapped_sub}");
    }
    let del_sub = apply(tables_sub, &|rules| {
        rules.remove(0);
    });
    assert_eq!(
        del_sub.matches("[[virtual_workspaces.app_rules]]").count(),
        1,
        "{del_sub}"
    );
    for note in [
        "# mail lead",
        "# mail hdr",
        "# mail id",
        "# size hdr",
        "# wide",
        "# high",
        "# keep",
        "# key",
    ] {
        assert!(del_sub.contains(note), "missing {note}:\n{del_sub}");
    }
    let del_all = apply(tables_sub, &|rules| rules.clear());
    assert!(
        del_all.contains("# keep") && del_all.contains("# key"),
        "{del_all}"
    );

    let interleaved = "# mail lead\n[[virtual_workspaces.app_rules]]\n\
                       app_id = \"com.example.Mail\" # mail id\nworkspace = 1\n\n\
                       [settings]\nanimate = true # keep\n\n\
                       # editor lead\n[[virtual_workspaces.app_rules]]\n\
                       app_id = \"org.example.Editor\" # editor id\nworkspace = 2\n\n\
                       [keys]\n\"Alt + H\" = \"close_window\" # key\n";
    let inter_swap = apply(interleaved, &|rules| rules.swap(0, 1));
    assert_eq!(
        inter_swap.matches("[[virtual_workspaces.app_rules]]").count(),
        2,
        "{inter_swap}"
    );
    for note in [
        "# mail lead",
        "# mail id",
        "# keep",
        "# editor lead",
        "# editor id",
        "# key",
    ] {
        assert!(inter_swap.contains(note), "missing {note}:\n{inter_swap}");
    }
}

#[test]
fn resetting_commented_settings_before_subtables_and_rule_tables_preserves_notes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");

    // Sibling `remove_value` before explicit `[settings.layout]` and implicit `[settings.layout.gaps.outer]`.
    for (name, section) in [
        (
            "explicit_subtable",
            "[settings.layout]\nmode = \"bsp\" # layout note\n",
        ),
        (
            "implicit_subtable",
            "[settings.layout.gaps.outer]\nleft = 8 # gap note\n",
        ),
    ] {
        let input =
            format!("[settings]\n# disable note\ndefault_disable = false\n{section}[keys]\n");
        let mut doc = ConfigDocument::parse(&input).unwrap();
        doc.save(&path).unwrap();

        // Invalid edit leaves document and disk intact before valid retry.
        assert!(doc.update(|s| s.settings.animation_duration = -1.0).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), input);

        doc.update(|s| s.settings.default_disable = true).unwrap();
        let saved = doc.to_string();
        assert!(saved.contains("# disable note\n"), "{name}:\n{saved}");
        assert!(!saved.contains("[# disable note"), "{name}:\n{saved}");
        doc.save(&path).unwrap();
        let mut reloaded = ConfigDocument::read(&path).unwrap();
        assert!(reloaded.source().unwrap().settings.default_disable);
        reloaded.update(|_| {}).unwrap();
        assert_eq!(reloaded.to_string(), saved);
    }

    // Sibling `remove_value` before `[[virtual_workspaces.app_rules]]` array of tables.
    let ws_input = "[settings]\nanimate = false # keep\n[keys]\n[virtual_workspaces]\n\
                    # ws default note\ndefault_workspace = 1\n\
                    [[virtual_workspaces.app_rules]]\napp_id = \"org.example.Editor\"\n\
                    floating = true\n";
    let mut doc = ConfigDocument::parse(ws_input).unwrap();
    doc.update(|s| s.virtual_workspaces.default_workspace = 0).unwrap();
    let saved = doc.to_string();
    assert!(
        saved.contains("# ws default note\n[[virtual_workspaces.app_rules]]"),
        "{saved}"
    );
    assert!(saved.contains("# keep"), "{saved}");
    doc.save(&path).unwrap();
    let reloaded = ConfigDocument::read(&path).unwrap();
    assert_eq!(
        reloaded.source().unwrap().virtual_workspaces.default_workspace,
        0
    );
    assert_eq!(reloaded.source().unwrap().virtual_workspaces.app_rules.len(), 1);

    // Invalid rule edits (regex, out-of-range position, non-positive size) roll back cleanly
    // before a valid retry succeeds on disk.
    let rule_input = "[settings]\n[keys]\n[virtual_workspaces]\n\
                      [[virtual_workspaces.app_rules]]\n\
                      app_id = \"org.example.Editor\"\n\
                      floating = true\n\
                      # title note\n\
                      title_substring = \"Notes\"\n\
                      [virtual_workspaces.app_rules.position] # pos hdr\n\
                      x = 0.5 # horiz\n\
                      y = 0.4 # vert\n";
    let mut doc = ConfigDocument::parse(rule_input).unwrap();
    doc.save(&path).unwrap();
    assert!(
        doc.update(|s| s.virtual_workspaces.app_rules[0].title_regex = Some("[".into()))
            .is_err()
    );
    assert!(
        doc.update(|s| s.virtual_workspaces.app_rules[0].position.as_mut().unwrap().x = 1.5)
            .is_err()
    );
    assert_eq!(doc.to_string(), rule_input);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), rule_input);
    doc.update(|s| {
        s.virtual_workspaces.app_rules[0].title_substring = None;
        s.virtual_workspaces.app_rules[0].position.as_mut().unwrap().x = 0.25;
    })
    .unwrap();
    doc.save(&path).unwrap();
    let reloaded = ConfigDocument::read(&path).unwrap();
    let saved = reloaded.to_string();
    for note in ["# title note", "# pos hdr", "# horiz", "# vert"] {
        assert_eq!(saved.matches(note).count(), 1, "missing {note}:\n{saved}");
    }
    assert_eq!(
        reloaded.source().unwrap().virtual_workspaces.app_rules[0].title_substring,
        None
    );
    assert_eq!(
        reloaded.source().unwrap().virtual_workspaces.app_rules[0].position,
        Some(AppRulePosition { x: 0.25, y: 0.4 })
    );
}

#[test]
fn removing_the_only_app_rule_keeps_the_opening_comment_terminated_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("config.toml");
    let link = dir.path().join("link.toml");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    for nl in ["\n", "\r\n"] {
        for end in ["]", ",]", "  ]", ",  ]", "  ,  ]"] {
            let input = format!(
                "[settings]\n[keys]\n[virtual_workspaces]\napp_rules = [ # placement defaults\n  \
                 {{app_id=\"com.example.Mail\"}}{end} # outside\n"
            )
            .replace('\n', nl);
            std::fs::write(&target, &input).unwrap();
            let mut doc = ConfigDocument::read(&link).unwrap();
            let mut expected = doc.source().unwrap();
            expected.virtual_workspaces.app_rules.clear();
            doc.update(|source| source.virtual_workspaces.app_rules.clear()).unwrap();

            // A regular file cannot act as the parent directory for a save.
            assert!(doc.save(&target.join("child")).is_err());
            assert_eq!(std::fs::read_to_string(&target).unwrap(), input);
            doc.save(&link).unwrap();
            assert!(link.is_symlink());
            let saved = std::fs::read_to_string(&target).unwrap();
            assert_eq!(saved.matches("# placement defaults").count(), 1);
            assert!(saved.lines().any(|line| line == "app_rules = [ # placement defaults"));
            assert!(saved.lines().any(|line| line.trim() == "] # outside"));
            let again = ConfigDocument::read(&link).unwrap();
            assert!(again.source().unwrap() == expected, "{saved}");
            again.save(&link).unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), saved);
        }
    }
}

#[test]
fn app_rule_edits_round_trip_across_changing_neighbors() {
    // Replay the same operations across reparses, including transitions through no rules.
    fn trace(input: String, seed: &mut u64, remove_first: bool) {
        let mut doc = ConfigDocument::parse(&input).unwrap();
        let mut expected = doc.source().unwrap();
        for step in 0..32 {
            *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let rules = &mut expected.virtual_workspaces.app_rules;
            let index = step % rules.len().max(1);
            let action = if remove_first && step == 0 {
                1
            } else {
                (*seed >> 32) % 4
            };
            match action {
                _ if rules.is_empty() || action == 0 => rules.insert(index, AppWorkspaceRule {
                    app_id: Some(format!("test.app{step}")),
                    ..Default::default()
                }),
                1 => {
                    rules.remove(index);
                }
                2 => rules.rotate_left(index),
                _ => rules[index].floating = Some(!rules[index].floating.unwrap_or(false)),
            }
            doc.update(|source| source.virtual_workspaces.app_rules.clone_from(rules))
                .unwrap_or_else(|e| panic!("step {step} of {input:?}: {e}"));
            let text = doc.to_string();
            doc = ConfigDocument::parse(&text).unwrap();
            assert!(doc.source().unwrap() == expected, "step {step}:\n{text}");
            doc.update(|_| {}).unwrap();
            assert_eq!(doc.to_string(), text);
            assert!(text.contains("default_workspace = 1 # anchor"), "{text}");
            for note in ["# opening", "# closing", "# outside", "# anchor"] {
                assert_eq!(text.matches(note).count(), input.matches(note).count(), "{text}");
            }
            if input.contains("# opening") {
                assert!(text.contains("app_rules = [ # opening\n"), "{text}");
            }
            if let Some(end) = text.find("# closing") {
                assert!(!text[end..].contains("app_id"), "{text}");
            }
            if input.contains("# outside") {
                assert!(text.contains("] # outside"), "{text}");
            }
            let mail_note = input.contains("# first") && text.contains("com.test.Mail");
            assert_eq!(text.matches("# first").count(), usize::from(mail_note), "{text}");
            if mail_note {
                assert!(
                    text.lines().any(|l| l.contains("com.test.Mail") && l.ends_with("# first")),
                    "{text}"
                );
            }
        }
    }

    for separators in [&[""][..], &[",", ", # first\n", ",\n", " # first\n,\n"][..]] {
        let mut seed = 120426;
        for start in ["", " # opening\n", "\n"] {
            for end in [
                "]",
                ",]",
                "\n]",
                ",\n]",
                "\n # closing\n]",
                ",\n # closing\n]",
            ] {
                for &sep in separators {
                    let second = if sep.is_empty() {
                        ""
                    } else {
                        "{app_id='org.example.Editor'}"
                    };
                    for nl in ["\n", "\r\n"] {
                        let input = format!(
                            "[settings]\n[keys]\n[virtual_workspaces]\napp_rules = [{start}\
                             {{app_id='com.test.Mail'}}{sep}{second}{end} # outside\n\
                             default_workspace = 1 # anchor\n"
                        );
                        trace(input.replace('\n', nl), &mut seed, sep.is_empty());
                    }
                }
            }
        }
    }

    for second in [
        "",
        "[[virtual_workspaces.app_rules]]\napp_id='org.example.Editor'\n",
    ] {
        let input = format!(
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\napp_id='com.test.Mail' # first\n{second}"
        );
        trace(input, &mut 120426, second.is_empty());
    }
}

#[test]
fn clearing_commented_fields_before_subtables_and_dotted_keys_saves_and_keeps_notes() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("config.toml");
    let link = dir.path().join("link.toml");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    // 1. Clearing commented title_substring (leading or inline) before [position] subtable.
    for (title_line, expected_note) in [
        ("title_substring = 'Notes'", None),
        ("# title note\ntitle_substring = 'Notes'", Some("# title note")),
        ("title_substring = 'Notes' # title note", Some("# title note")),
    ] {
        let input = format!(
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\napp_id = 'org.example.Editor'\n\
             floating = true\n{title_line}\n\
             [virtual_workspaces.app_rules.position] # pos hdr\nx = 0.2 # horiz\ny = 0.4 # vert\n"
        );
        std::fs::write(&target, &input).unwrap();
        let mut doc = ConfigDocument::read(&link).unwrap();
        let mut expected = doc.source().unwrap();
        expected.virtual_workspaces.app_rules[0].title_substring = None;
        assert!(
            AppWorkspaceRule::validate_list(&expected.virtual_workspaces.app_rules, Some(3))
                .is_empty()
        );
        doc.update(|s| s.virtual_workspaces.app_rules[0].title_substring = None)
            .unwrap();

        // Failed write leaves symlink target unchanged; retry succeeds.
        assert!(doc.save(&target.join("child")).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), input);
        doc.save(&link).unwrap();
        assert!(link.is_symlink());
        let saved = std::fs::read_to_string(&target).unwrap();
        let mut reloaded = ConfigDocument::read(&link).unwrap();
        assert!(reloaded.source().unwrap() == expected, "{saved}");
        for note in ["# anchor", "# pos hdr", "# horiz", "# vert"] {
            assert_eq!(saved.matches(note).count(), 1, "missing {note}:\n{saved}");
        }
        if let Some(note) = expected_note {
            assert_eq!(saved.matches(note).count(), 1, "missing {note}:\n{saved}");
            assert!(
                saved.find(note).unwrap()
                    < saved.find("[virtual_workspaces.app_rules.position]").unwrap(),
                "{saved}"
            );
        }
        reloaded.update(|_| {}).unwrap();
        assert_eq!(reloaded.to_string(), saved);
    }

    // 2. Clearing commented workspace before [size] subtable, and commented size before [position].
    for (label, input, edit, expected_notes, header) in [
        (
            "workspace_before_size",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\napp_id = 'org.example.Editor'\n\
             # workspace note\nworkspace = 1\n\
             [virtual_workspaces.app_rules.size] # size hdr\nw = 800\nh = 600\n",
            (|r: &mut AppWorkspaceRule| r.workspace = None) as fn(&mut AppWorkspaceRule),
            &["# anchor", "# workspace note", "# size hdr"][..],
            "[virtual_workspaces.app_rules.size]",
        ),
        (
            "size_before_position",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\napp_id = 'org.example.Editor'\nfloating = true\n\
             # size note\nsize = { w = 800, h = 600 }\n\
             [virtual_workspaces.app_rules.position] # pos hdr\nx = 0.2\ny = 0.4\n",
            (|r: &mut AppWorkspaceRule| r.size = None) as fn(&mut AppWorkspaceRule),
            &["# anchor", "# size note", "# pos hdr"][..],
            "[virtual_workspaces.app_rules.position]",
        ),
        (
            "two_fields_before_position_keep_order",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\napp_id = 'org.example.Editor'\nfloating = true\n\
             # title note\ntitle_substring = 'Notes'\n# workspace note\nworkspace = 1\n\
             [virtual_workspaces.app_rules.position] # pos hdr\nx = 0.2\ny = 0.4\n",
            (|r: &mut AppWorkspaceRule| {
                r.title_substring = None;
                r.workspace = None;
            }) as fn(&mut AppWorkspaceRule),
            &["# anchor", "# title note", "# workspace note", "# pos hdr"][..],
            "[virtual_workspaces.app_rules.position]",
        ),
    ] {
        let mut doc = ConfigDocument::parse(input).unwrap();
        let mut expected = doc.source().unwrap();
        edit(&mut expected.virtual_workspaces.app_rules[0]);
        assert!(
            AppWorkspaceRule::validate_list(&expected.virtual_workspaces.app_rules, Some(3))
                .is_empty()
        );
        doc.update(|s| edit(&mut s.virtual_workspaces.app_rules[0])).unwrap();
        doc.save(&target).unwrap();
        let mut reloaded = ConfigDocument::read(&target).unwrap();
        let saved = reloaded.to_string();
        assert!(reloaded.source().unwrap() == expected, "{label}:\n{saved}");
        assert!(saved.contains(header), "{label}:\n{saved}");
        for note in expected_notes {
            assert_eq!(
                saved.matches(note).count(),
                1,
                "{label} missing {note}:\n{saved}"
            );
        }
        if label == "two_fields_before_position_keep_order" {
            assert!(
                saved.find("# title note").unwrap() < saved.find("# workspace note").unwrap()
                    && saved.find("# workspace note").unwrap() < saved.find(header).unwrap(),
                "{saved}"
            );
        }
        reloaded.update(|_| {}).unwrap();
        assert_eq!(reloaded.to_string(), saved);
    }

    // 3. Clearing or replacing a commented field before dotted position.x/y in both spellings.
    for (label, input) in [
        (
            "table_dotted_position",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\nfloating = true\n\
             # app note\napp_id = 'org.example.Editor'\n\
             position.x = 0.2 # horiz\nposition.y = 0.4 # vert\n",
        ),
        (
            "inline_dotted_position",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             app_rules = [\n  {\n    floating = true,\n    # app note\n    \
             app_id = 'org.example.Editor',\n    position.x = 0.2, # horiz\n    \
             position.y = 0.4, # vert\n  }\n]\n",
        ),
    ] {
        let mut doc = ConfigDocument::parse(input).unwrap();
        let mut expected = doc.source().unwrap();
        expected.virtual_workspaces.app_rules[0].app_id = None;
        expected.virtual_workspaces.app_rules[0].app_name = Some("Editor".into());
        assert!(
            AppWorkspaceRule::validate_list(&expected.virtual_workspaces.app_rules, Some(3))
                .is_empty()
        );
        doc.update(|s| {
            s.virtual_workspaces.app_rules[0].app_id = None;
            s.virtual_workspaces.app_rules[0].app_name = Some("Editor".into());
        })
        .unwrap();
        doc.save(&target).unwrap();
        let mut reloaded = ConfigDocument::read(&target).unwrap();
        let saved = reloaded.to_string();
        assert!(reloaded.source().unwrap() == expected, "{label}:\n{saved}");
        for note in ["# anchor", "# app note", "# horiz", "# vert"] {
            assert_eq!(
                saved.matches(note).count(),
                1,
                "{label} missing {note}:\n{saved}"
            );
        }
        assert!(saved.contains("position.x = 0.2"), "{label}:\n{saved}");
        reloaded.update(|_| {}).unwrap();
        assert_eq!(reloaded.to_string(), saved);
    }
}

#[test]
fn nested_and_dotted_position_and_size_edits_keep_untouched_notes_and_syntax() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");

    // Position edits across subtable, dotted keys, inline table and inline-array dotted table.
    for (label, input, must_keep) in [
        (
            "position_subtable",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]] # rule\napp_id = 'org.example.Editor'\n\
             floating = true\n# pos section\n[virtual_workspaces.app_rules.position] # pos hdr\n\
             # x lead\nx = 0.5 # horizontal\n# y lead\ny = 0.4 # vertical\n",
            &[
                "[virtual_workspaces.app_rules.position] # pos hdr",
                "# pos section",
                "# x lead",
                "# horizontal",
                "# y lead",
                "# vertical",
                "# anchor",
            ][..],
        ),
        (
            "position_dotted",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]] # rule\napp_id = 'org.example.Editor'\n\
             floating = true\n# x lead\nposition.x = 0.5 # horizontal\n\
             # y lead\nposition.y = 0.4 # vertical\n",
            &[
                "position.x = 0.25 # horizontal",
                "position.y = 0.4 # vertical",
                "# x lead",
                "# y lead",
                "# anchor",
            ][..],
        ),
        (
            "position_inline_in_table",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]] # rule\napp_id = 'org.example.Editor'\n\
             floating = true\nposition = {\n  x = 0.5, # horizontal\n  y = 0.4 # vertical\n}\n",
            &["# horizontal", "# vertical", "# anchor"][..],
        ),
        (
            "position_dotted_in_inline_array",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             app_rules = [\n  {\n    app_id = 'org.example.Editor',\n    floating = true,\n    \
             # x lead\n    position.x = 0.5, # horizontal\n    \
             # y lead\n    position.y = 0.4,\n  } # rule\n]\n",
            &[
                "position.x = 0.25",
                "position.y = 0.4",
                "# x lead",
                "# horizontal",
                "# y lead",
                "# rule",
                "# anchor",
            ][..],
        ),
    ] {
        let mut doc = ConfigDocument::parse(input).unwrap();
        let mut expected = doc.source().unwrap();
        expected.virtual_workspaces.app_rules[0].position.as_mut().unwrap().x = 0.25;
        assert!(
            AppWorkspaceRule::validate_list(&expected.virtual_workspaces.app_rules, Some(3))
                .is_empty()
        );
        doc.update(|s| s.virtual_workspaces.app_rules[0].position.as_mut().unwrap().x = 0.25)
            .unwrap();
        doc.save(&path).unwrap();
        let mut reloaded = ConfigDocument::read(&path).unwrap();
        let saved = reloaded.to_string();
        assert!(reloaded.source().unwrap() == expected, "{label}:\n{saved}");
        for token in must_keep {
            assert!(saved.contains(token), "{label} missing {token:?}:\n{saved}");
        }
        // Repeat edit on the reloaded document keeps every note.
        reloaded
            .update(|s| s.virtual_workspaces.app_rules[0].position.as_mut().unwrap().y = 0.75)
            .unwrap();
        reloaded.save(&path).unwrap();
        let second = ConfigDocument::read(&path).unwrap();
        assert_eq!(
            second.source().unwrap().virtual_workspaces.app_rules[0].position.unwrap().y,
            0.75
        );
        for note in ["# anchor", "# horizontal", "# vertical"] {
            if input.contains(note) {
                assert_eq!(second.to_string().matches(note).count(), 1, "{label}:\n{second}");
            }
        }
    }

    // Size edits (modify w, clear w keeping h) across explicit subtable and dotted keys.
    let edited_size =
        toml::from_str::<AppWorkspaceRule>("size = { w = 900, h = 600 }").unwrap().size;
    let height_only = toml::from_str::<AppWorkspaceRule>("size = { h = 600 }").unwrap().size;
    for (label, input, header_token) in [
        (
            "size_subtable",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\napp_id = 'org.example.Editor'\nfloating = true\n\
             # size section\n[virtual_workspaces.app_rules.size] # size hdr\n\
             # w note\nw = 800 # wide\n# h note\nh = 600 # high\n",
            "[virtual_workspaces.app_rules.size] # size hdr",
        ),
        (
            "size_dotted",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\napp_id = 'org.example.Editor'\nfloating = true\n\
             # w note\nsize.w = 800 # wide\n# h note\nsize.h = 600 # high\n",
            "size.h = 600 # high",
        ),
    ] {
        let mut doc = ConfigDocument::parse(input).unwrap();
        doc.update(|s| s.virtual_workspaces.app_rules[0].size = edited_size).unwrap();
        doc.save(&path).unwrap();
        let mut reloaded = ConfigDocument::read(&path).unwrap();
        let saved = reloaded.to_string();
        assert_eq!(
            reloaded.source().unwrap().virtual_workspaces.app_rules[0].size,
            edited_size
        );
        assert!(saved.contains(header_token), "{label}:\n{saved}");
        for note in ["# anchor", "# w note", "# wide", "# h note", "# high"] {
            assert_eq!(
                saved.matches(note).count(),
                1,
                "{label} missing {note}:\n{saved}"
            );
        }
        // Clearing w retains its notes and untouched h.
        reloaded
            .update(|s| s.virtual_workspaces.app_rules[0].size = height_only)
            .unwrap();
        reloaded.save(&path).unwrap();
        let after_clear = ConfigDocument::read(&path).unwrap();
        let cleared = after_clear.to_string();
        assert_eq!(
            after_clear.source().unwrap().virtual_workspaces.app_rules[0].size,
            height_only
        );
        for note in ["# anchor", "# w note", "# wide", "# h note", "# high"] {
            assert_eq!(
                cleared.matches(note).count(),
                1,
                "{label} after clear missing {note}:\n{cleared}"
            );
        }
    }
}

#[test]
fn moving_rules_with_continued_pre_comma_notes_preserves_ownership_and_seeded_combinations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("owner.toml");

    // Repeated move to last, back to first, then delete Mail across comma, reload, newline,
    // continuation and closing-comment variants.
    for nl in ["\n", "\r\n"] {
        for comma in ["", ","] {
            for reload in [false, true] {
                for (mail_suffix, has_same_line, has_after) in [
                    (" # mail\n  # mail continued\n  ,", true, false),
                    ("\n  # mail continued\n  ,", false, false),
                    (" # mail\n  # mail continued\n  , # after mail\n ", true, true),
                ] {
                    for closing in ["\n  # end\n]", "]"] {
                        let input = format!(
                            "[settings]\n[keys]\n[virtual_workspaces]\n\
                             default_workspace = 1 # anchor\n\
                             app_rules = [ # open\n  \
                             {{app_id='com.example.Mail'}}{mail_suffix} \
                             {{app_id='com.example.Editor'}}{comma}{closing} # outer\n"
                        )
                        .replace('\n', nl);
                        let mut doc = ConfigDocument::parse(&input).unwrap();
                        let original = doc.source().unwrap();
                        for step in 0..3 {
                            doc.update(|s| {
                                let rules = &mut s.virtual_workspaces.app_rules;
                                let moved = rules.remove(0);
                                if step < 2 {
                                    rules.insert(1, moved);
                                }
                            })
                            .unwrap();
                            doc.save(&path).unwrap();
                            let disk = ConfigDocument::read(&path).unwrap();
                            assert!(disk.source().unwrap() == doc.source().unwrap());
                            if reload {
                                doc = disk;
                            }
                            let text = doc.to_string();
                            let mut noop = ConfigDocument::parse(&text).unwrap();
                            noop.update(|_| {}).unwrap();
                            assert_eq!(noop.to_string(), text);

                            assert_eq!(text.matches("# open").count(), 1, "{text}");
                            assert_eq!(text.matches("# outer").count(), 1, "{text}");
                            assert_eq!(text.matches("# anchor").count(), 1, "{text}");
                            if closing.contains("# end") {
                                assert_eq!(text.matches("# end").count(), 1, "{text}");
                                let end_at = text.find("# end").unwrap();
                                assert!(!text[end_at..].contains("app_id"), "{text}");
                            }
                            if step == 1 {
                                assert!(doc.source().unwrap() == original);
                                let editor_at = text.find("com.example.Editor").unwrap();
                                let mail_at = text.find("com.example.Mail").unwrap();
                                assert!(mail_at < editor_at, "{text}");
                                let cont_at = text.find("# mail continued").unwrap();
                                assert!(mail_at < cont_at && cont_at < editor_at, "{text}");
                                if has_same_line {
                                    let same_at = text
                                        .find("# mail\n")
                                        .or_else(|| text.find("# mail\r\n"))
                                        .unwrap();
                                    assert!(mail_at < same_at && same_at < cont_at, "{text}");
                                }
                                if has_after {
                                    let after_at = text.find("# after mail").unwrap();
                                    assert!(cont_at < after_at && after_at < editor_at, "{text}");
                                }
                            }
                            if step == 2 {
                                assert!(!text.contains("# mail continued"), "{text}");
                                assert!(!text.contains("# after mail"), "{text}");
                                assert!(!text.contains("# mail"), "{text}");
                                assert!(text.contains("com.example.Editor"), "{text}");
                            }
                        }
                    }
                }
            }
        }
    }

    // Seeded randomized combinations across inline continued-pre-comma lists and table arrays
    // with explicit subtables and dotted position/size fields.
    let pos_a = toml::from_str::<AppWorkspaceRule>("position = { x = 0.25, y = 0.4 }")
        .unwrap()
        .position;
    let pos_b = toml::from_str::<AppWorkspaceRule>("position = { x = 0.75, y = 0.6 }")
        .unwrap()
        .position;
    let size_a = toml::from_str::<AppWorkspaceRule>("size = { w = 800, h = 600 }").unwrap().size;
    let size_b = toml::from_str::<AppWorkspaceRule>("size = { w = 960, h = 600 }").unwrap().size;
    let mut seed = 20261221u64;
    for (label, input, keep_end) in [
        (
            "seeded_inline_continued_and_nested",
            "[settings]\n[keys]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             app_rules = [ # open\n  \
             { app_id = 'com.ex.Mail', floating = true, title_substring = 'Inbox', \
             position.x = 0.2, position.y = 0.4 } # mail\n  # mail continued\n  , \
             { app_id = 'com.ex.Editor', manage = false }\n  # end\n] # outer\n",
            true,
        ),
        (
            "seeded_table_subtable_and_dotted",
            "[settings]\n[virtual_workspaces]\ndefault_workspace = 1 # anchor\n\
             [[virtual_workspaces.app_rules]]\napp_id = 'com.ex.Mail'\nfloating = true\n\
             # title note\ntitle_substring = 'Inbox'\n\
             [virtual_workspaces.app_rules.position] # pos hdr\nx = 0.2 # horiz\ny = 0.4 # vert\n\n\
             [keys]\n\"Alt + H\" = \"close_window\" # keys note\n\n\
             [[virtual_workspaces.app_rules]]\napp_id = 'com.ex.Editor'\nfloating = true\n\
             # w note\nsize.w = 800 # wide\n# h note\nsize.h = 600 # high\n",
            false,
        ),
    ] {
        let mut doc = ConfigDocument::parse(input).unwrap();
        let mut expected = doc.source().unwrap();
        for step in 0..48usize {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let rules = &mut expected.virtual_workspaces.app_rules;
            let idx = step % rules.len().max(1);
            let act = (seed >> 32) % 7;
            match act {
                _ if rules.is_empty() || act == 0 => rules.insert(idx, AppWorkspaceRule {
                    app_id: Some(format!("com.gen.App{step}")),
                    floating: Some(step % 2 == 0),
                    position: (step % 2 == 0).then_some(pos_a.unwrap()),
                    size: (step % 3 == 0).then_some(size_a.unwrap()),
                    ..Default::default()
                }),
                1 => {
                    rules.remove(idx);
                }
                2 => rules.rotate_left(idx),
                3 => {
                    rules[idx].title_substring = if rules[idx].title_substring.is_some() {
                        None
                    } else {
                        Some(format!("Title{step}"))
                    };
                }
                4 => {
                    if rules[idx].manage != Some(false) && rules[idx].floating == Some(true) {
                        rules[idx].position = if step % 2 == 0 { pos_a } else { pos_b };
                    }
                }
                5 => {
                    if rules[idx].manage != Some(false) {
                        rules[idx].size = if step % 2 == 0 { size_b } else { size_a };
                    }
                }
                _ => {
                    if rules[idx].manage != Some(false) {
                        let next = !rules[idx].floating.unwrap_or(false);
                        rules[idx].floating = Some(next);
                        if !next {
                            rules[idx].position = None;
                        }
                    }
                }
            }
            assert!(
                AppWorkspaceRule::validate_list(rules, Some(3)).is_empty(),
                "{label} step {step} generated invalid rules"
            );
            doc.update(|s| s.virtual_workspaces.app_rules.clone_from(rules))
                .unwrap_or_else(|e| panic!("{label} step {step} update failed: {e}"));
            doc.save(&path).unwrap();
            let disk = ConfigDocument::read(&path).unwrap();
            let text = disk.to_string();
            assert!(
                disk.source().unwrap() == expected,
                "{label} step {step}:\n{text}"
            );
            assert!(
                text.contains("default_workspace = 1 # anchor"),
                "{label} step {step}:\n{text}"
            );
            if keep_end {
                assert_eq!(text.matches("# open").count(), 1, "{text}");
                assert_eq!(text.matches("# end").count(), 1, "{text}");
                assert_eq!(text.matches("# outer").count(), 1, "{text}");
                let has_mail = expected
                    .virtual_workspaces
                    .app_rules
                    .iter()
                    .any(|r| r.app_id.as_deref() == Some("com.ex.Mail"));
                assert_eq!(
                    text.matches("# mail continued").count(),
                    usize::from(has_mail),
                    "{label} step {step}:\n{text}"
                );
            } else {
                assert_eq!(text.matches("# keys note").count(), 1, "{text}");
            }
            if step % 2 == 1 {
                doc = disk;
            }
        }
    }
}

/// Saves `edit` from `doc` as Settings does (`ConfigActor::edit_source`) and returns what the
/// file holds, checking it reads as `expected`; a save into a missing directory fails first
/// without touching the file. The next edit starts from the kept document, or from the file.
fn save_step(
    doc: &mut ConfigDocument,
    path: &std::path::Path,
    expected: &ConfigSource,
    reread: bool,
) -> String {
    let before = std::fs::read_to_string(path).unwrap();
    let edited = doc
        .edited_from(doc.source().unwrap(), |source| {
            *source = expected.clone();
            Ok(())
        })
        .unwrap();
    assert!(edited.document.save(&path.join("child")).is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), before);
    edited.document.save(path).unwrap();
    let saved = std::fs::read_to_string(path).unwrap();
    let disk = ConfigDocument::read(path).unwrap();
    assert!(disk.source().unwrap() == *expected, "{saved}");
    assert_eq!(edited.document.to_string(), saved);
    *doc = if reread { disk } else { edited.document };
    saved
}

#[test]
fn consecutive_settings_saves_keep_notes_whether_or_not_the_file_is_reread() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let note = "# default for windows with no rule";
    // The rule written as a table or inline, an empty list, and no list at all.
    for rules in [
        "[[virtual_workspaces.app_rules]]\napp_id = 'org.example.Editor'\nfloating = true\n",
        "app_rules = [{ app_id = 'org.example.Editor', floating = true }]\n",
        "app_rules = []\n",
        "",
    ] {
        for nl in ["\n", "\r\n"] {
            let input = format!(
                "[settings]\n[keys]\n[virtual_workspaces]\n{note}\ndefault_workspace = 1\n\
                 {rules}[[virtual_workspaces.workspace_rules]]\nworkspace = 1\n\
                 layout = 'bsp' # keep layout\n"
            )
            .replace('\n', nl);
            let start = ConfigDocument::parse(&input).unwrap().source().unwrap();
            let mut deleted = start.clone();
            deleted.virtual_workspaces.app_rules.clear();
            let mut reset = deleted.clone();
            reset.virtual_workspaces.default_workspace = 0;
            let mut reset_first = start.clone();
            reset_first.virtual_workspaces.default_workspace = 0;
            // Removing the rule and resetting the default in two saves, in one, and resetting
            // first: the note then sits above the rule's header, which the removal must keep.
            for steps in [vec![deleted, reset.clone()], vec![reset.clone()], vec![
                reset_first,
                reset.clone(),
            ]] {
                let mut texts = Vec::new();
                for reread in [false, true] {
                    std::fs::write(&path, &input).unwrap();
                    let mut doc = ConfigDocument::read(&path).unwrap();
                    let saved: Vec<_> = (steps.iter())
                        .map(|expected| save_step(&mut doc, &path, expected, reread))
                        .collect();
                    let last = saved.last().unwrap();
                    for text in &saved {
                        assert_eq!(text.matches(note).count(), 1, "{text}");
                        assert_eq!(text.matches("# keep layout").count(), 1, "{text}");
                        assert!(text.lines().any(|line| line == "layout = 'bsp' # keep layout"));
                    }
                    let (section, workspaces) = (
                        last.find("[virtual_workspaces]").unwrap(),
                        last.find("[[virtual_workspaces.workspace_rules]]").unwrap(),
                    );
                    let at = last.find(note).unwrap();
                    assert!(section < at && at < workspaces, "{last}");
                    assert!(!last.contains("org.example.Editor"), "{last}");
                    // Saving again changes nothing.
                    save_step(&mut doc, &path, &reset, reread);
                    assert_eq!(std::fs::read_to_string(&path).unwrap(), *last);
                    texts.push(saved);
                }
                assert_eq!(texts[0], texts[1], "kept and reread documents differ");
            }
        }
    }
}

#[test]
fn resetting_a_commented_key_keeps_its_line_note_and_a_final_keys_note_in_its_section() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // (input, the edit, notes in order, the line they follow, the line they precede)
    type Reset = fn(&mut ConfigSource);
    let disable: Reset = |source| source.settings.default_disable = true;
    let workspace: Reset = |source| source.virtual_workspaces.default_workspace = 0;
    let cases: [(&str, Reset, &[&str], &str, &str); 6] = [
        (
            "[settings]\n# disable lead\ndefault_disable = false # disable inline\n\
             [settings.layout]\nmode = 'bsp'\n[keys]\n[virtual_workspaces]\n",
            disable,
            &["# disable lead", "# disable inline"],
            "[settings]",
            "[settings.layout]",
        ),
        (
            "[settings]\n[keys]\n[virtual_workspaces]\nenabled = true\n# dw last note\n\
             default_workspace = 1\n",
            workspace,
            &["# dw last note"],
            "enabled = true",
            "",
        ),
        (
            "[settings]\n[keys]\n[virtual_workspaces]\nenabled = true # on\n\n# dw lead\n\
             default_workspace = 1 # dw inline\n[settings.layout]\nmode = 'bsp'\n",
            workspace,
            &["# dw lead", "# dw inline"],
            "enabled = true # on",
            "[settings.layout]",
        ),
        (
            "[settings]\n[keys]\n[virtual_workspaces]\n# dw lead\ndefault_workspace = 2 # dw inline\n\
             enabled = true # on\n",
            workspace,
            &["# dw lead", "# dw inline"],
            "[virtual_workspaces]",
            "enabled = true # on",
        ),
        (
            "[settings]\n[virtual_workspaces]\n# sole lead\ndefault_workspace = 1 # sole inline\n\
             [keys]\n",
            workspace,
            &["# sole lead", "# sole inline"],
            "[virtual_workspaces]",
            "[keys]",
        ),
        (
            "[keys]\n[settings]\nanimate = false\n# disable lead\n\
             default_disable = false # disable inline",
            disable,
            &["# disable lead", "# disable inline"],
            "animate = false",
            "",
        ),
    ];
    for (input, reset, notes, after, before) in cases {
        for nl in ["\n", "\r\n"] {
            let input = input.replace('\n', nl);
            let mut expected = ConfigDocument::parse(&input).unwrap().source().unwrap();
            reset(&mut expected);
            std::fs::write(&path, &input).unwrap();
            let mut doc = ConfigDocument::read(&path).unwrap();
            let saved = save_step(&mut doc, &path, &expected, false);
            let mut at = saved.find(after).unwrap_or_else(|| panic!("{saved}"));
            for note in notes {
                assert_eq!(saved.matches(note).count(), 1, "{note}:\n{saved}");
                let found = saved.find(note).unwrap();
                assert!(at < found, "{note} out of place:\n{saved}");
                at = found;
            }
            if !before.is_empty() {
                assert!(at < saved.find(before).unwrap(), "{saved}");
            }
            // Saving again, kept or reread, changes nothing.
            save_step(&mut doc, &path, &expected, false);
            save_step(&mut doc, &path, &expected, true);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
        }
    }

    // The CLI's removal (`rift-cli config set <key> null`) keeps the same notes.
    let mut doc = ConfigDocument::parse(
        "[settings]\n[keys]\n[virtual_workspaces]\nenabled = true\n# dw last note\n\
         default_workspace = 1 # dw inline\n",
    )
    .unwrap();
    doc.set("virtual_workspaces.default_workspace", &serde_json::Value::Null)
        .unwrap();
    let text = doc.to_string();
    assert!(
        text.ends_with("enabled = true\n# dw last note\n# dw inline\n"),
        "{text}"
    );
    assert_eq!(doc.source().unwrap().virtual_workspaces.default_workspace, 0);
}

/// The mechanical check for the kept document: across seeded Settings sequences, each save writes
/// the same text whether the document was kept from the last save or read again from the file,
/// every note outside a removed rule stays exactly once, and the file reads as the edit.
#[test]
fn seeded_settings_saves_write_the_same_text_kept_or_reread() {
    let dir = tempfile::tempdir().unwrap();
    let (kept_path, reread_path) = (dir.path().join("kept.toml"), dir.path().join("reread.toml"));
    let notes = [
        "# disable lead",
        "# disable inline",
        "# layout",
        "# dw lead",
        "# dw inline",
        "# anchor",
        "# before workspace rules",
        "# keep layout",
    ];
    let mut seed = 2026_1221_u64;
    for rules in [
        "[[virtual_workspaces.app_rules]]\napp_id = 'com.example.Mail'\n\
         [[virtual_workspaces.app_rules]]\napp_id = 'org.example.Editor'\nfloating = true\n",
        "app_rules = [\n  { app_id = 'com.example.Mail' },\n  { app_id = 'org.example.Editor' },\n]\n",
        "app_rules = []\n",
        "",
    ] {
        for nl in ["\n", "\r\n"] {
            let input = format!(
                "[settings]\n# disable lead\ndefault_disable = false # disable inline\n\
                 [settings.layout]\nmode = 'bsp' # layout\n[keys]\n[virtual_workspaces]\n\
                 # dw lead\ndefault_workspace = 1 # dw inline\n\
                 reapply_app_rules_on_title_change = true # anchor\n{rules}\
                 # before workspace rules\n[[virtual_workspaces.workspace_rules]]\nworkspace = 1\n\
                 layout = 'bsp' # keep layout\n"
            )
            .replace('\n', nl);
            std::fs::write(&kept_path, &input).unwrap();
            std::fs::write(&reread_path, &input).unwrap();
            let mut kept = ConfigDocument::read(&kept_path).unwrap();
            let mut reread = ConfigDocument::read(&reread_path).unwrap();
            let mut expected = kept.source().unwrap();
            for step in 0..48 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let pick = (seed >> 33) as usize;
                let source = &mut expected.virtual_workspaces;
                let rules = &mut source.app_rules;
                match pick % 6 {
                    0 => expected.settings.default_disable = !expected.settings.default_disable,
                    1 => source.default_workspace = pick / 6 % 3,
                    2 if !rules.is_empty() => {
                        rules.remove(pick / 6 % rules.len());
                    }
                    3 if !rules.is_empty() => {
                        let at = pick / 6 % rules.len();
                        let rule = &mut rules[at];
                        rule.floating = Some(!rule.floating.unwrap_or(false));
                    }
                    4 => {
                        rules.clear();
                        source.default_workspace = 0;
                    }
                    _ => {
                        let at = pick / 6 % (rules.len() + 1);
                        rules.insert(at, AppWorkspaceRule {
                            app_id: Some(format!("test.app{step}")),
                            ..Default::default()
                        });
                    }
                }
                let text = save_step(&mut kept, &kept_path, &expected, false);
                let again = save_step(&mut reread, &reread_path, &expected, true);
                assert_eq!(text, again, "step {step} of {input:?}");
                for note in notes {
                    assert_eq!(text.matches(note).count(), 1, "step {step}, {note}:\n{text}");
                }
            }
        }
    }
}

#[test]
fn workspace_rules_written_inline_keep_the_notes_above_and_beside_their_headers() {
    // After the R6 sequence the default's note sits above the first workspace rule's header;
    // editing a rule writes the rules inline. The lines above the first header stay above the
    // array; each rule's own notes go on the lines before it.
    let input = "[settings]\n[keys]\n[virtual_workspaces]\n# default for windows with no rule\n\
                 default_workspace = 1\n[[virtual_workspaces.app_rules]]\n\
                 app_id = 'org.example.Editor'\nfloating = true\n# rules end\n\
                 [[virtual_workspaces.workspace_rules]] # first rule\nworkspace = 1\n\
                 layout = 'bsp' # keep layout\n\n# second lead\n\
                 [[virtual_workspaces.workspace_rules]]\nworkspace = 2\nlayout = 'scrolling' # wide\n";
    for nl in ["\n", "\r\n"] {
        let mut doc = ConfigDocument::parse(&input.replace('\n', nl)).unwrap();
        doc.update(|s| s.virtual_workspaces.app_rules.clear()).unwrap();
        doc.update(|s| s.virtual_workspaces.default_workspace = 0).unwrap();
        doc.update(|s| s.virtual_workspaces.workspace_rules[0].floating = Some(true))
            .unwrap();
        let text = doc.to_string();
        let at = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle}:\n{text}"));
        let notes = [
            "# default for windows with no rule",
            "# rules end",
            "# first rule",
            "# keep layout",
            "# second lead",
            "# wide",
        ];
        for note in notes {
            assert_eq!(text.matches(note).count(), 1, "{note}:\n{text}");
        }
        assert!(at("[virtual_workspaces]") < at(notes[0]) && at(notes[1]) < at("workspace_rules"));
        assert!(at("workspace_rules") < at(notes[2]) && at(notes[3]) < at("workspace = 1"));
        assert!(at("workspace = 1") < at(notes[4]) && at(notes[5]) < at("workspace = 2"));
        let source = ConfigDocument::parse(&text).unwrap().source().unwrap();
        assert_eq!(source.virtual_workspaces.workspace_rules[0].floating, Some(true));
        assert_eq!(source.virtual_workspaces.workspace_rules.len(), 2);
        assert_eq!(source.virtual_workspaces.default_workspace, 0);
        assert!(source.virtual_workspaces.app_rules.is_empty());
        // Edited again inline, every note stays with its rule.
        doc.update(|s| s.virtual_workspaces.workspace_rules[1].floating = Some(true))
            .unwrap();
        let again = doc.to_string();
        for note in notes {
            assert_eq!(again.matches(note).count(), 1, "{note}:\n{again}");
        }
        doc.update(|_| {}).unwrap();
        assert_eq!(doc.to_string(), again);
    }
}
