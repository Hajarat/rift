//! Which windows float without being told to, and who may decide otherwise.
use test_log::test;

use super::*;
use crate::common::config::{AppWorkspaceRule, VirtualWorkspaceSettings};
use crate::model::server::PlacementReason;
use crate::sys::app::AutomaticFloat;
use crate::sys::finder_installer::{Check, FINDER};

const SCREEN: CGRect = CGRect::new(CGPoint::ZERO, CGSize::new(1000., 1000.));
const SIZE: CGSize = CGSize::new(320., 240.);

fn space() -> SpaceId { SpaceId::new(1) }

fn editor() -> WindowId { WindowId::new(1, 1) }

fn rules(app_rules: Vec<AppWorkspaceRule>) -> VirtualWorkspaceSettings {
    VirtualWorkspaceSettings {
        app_rules,
        ..Default::default()
    }
}

fn rule(floating: Option<bool>) -> AppWorkspaceRule {
    AppWorkspaceRule {
        app_id: Some("com.testapp2".into()),
        floating,
        ..Default::default()
    }
}

fn utility(evidence: Option<AutomaticFloat>) -> WindowInfo {
    let frame = CGRect::new(CGPoint::new(300., 200.), SIZE);
    let mut info = make_window_info(frame, None, "Utility", None);
    info.automatic_float = evidence;
    info
}

/// App 1 tiles one window; app 2 opens `info` beside it.
fn opened(settings: &VirtualWorkspaceSettings, info: WindowInfo) -> (Apps, Reactor, WindowId) {
    opened_on(test_reactor_with_workspace_settings(settings), settings, info)
}

fn opened_on(
    mut reactor: Reactor,
    settings: &VirtualWorkspaceSettings,
    info: WindowInfo,
) -> (Apps, Reactor, WindowId) {
    let mut apps = Apps::new();
    reactor.config.virtual_workspaces = settings.clone();
    reactor.handle_event(space_state_event(vec![SCREEN], vec![Some(space())]));
    make_active_app(&mut apps, &mut reactor, 1, make_windows(1), Some(editor()));
    let window = WindowId::new(2, 1);
    make_active_app(&mut apps, &mut reactor, 2, vec![info], Some(window));
    (apps, reactor, window)
}

fn tiles(reactor: &mut Reactor, window: WindowId) -> bool {
    let tiled = has_window_in_layout(reactor, space(), SCREEN, window);
    assert_eq!(
        tiled,
        !reactor.layout_manager.layout_engine.is_window_floating(window),
        "a window either floats or has a tile"
    );
    tiled
}

fn reload(reactor: &mut Reactor, app_rules: Vec<AppWorkspaceRule>) {
    let mut config = reactor.config.clone();
    config.virtual_workspaces.app_rules = app_rules;
    reactor.handle_event(Event::ConfigUpdated(Box::new(config)));
}

#[test]
fn a_window_with_evidence_floats_at_its_own_size_and_any_other_tiles() {
    for evidence in [
        AutomaticFloat::FixedSize,
        AutomaticFloat::Settings,
        AutomaticFloat::Progress,
    ] {
        let (apps, mut reactor, window) = opened(&rules(vec![]), utility(Some(evidence)));
        assert!(!tiles(&mut reactor, window), "{evidence:?}");
        assert_eq!(apps.windows[&window].frame.size, SIZE, "{evidence:?}");
        assert!(tiles(&mut reactor, editor()));
    }
    let (_, mut reactor, window) = opened(&rules(vec![]), utility(None));
    assert!(tiles(&mut reactor, window));
}

#[test]
fn a_rule_that_mentions_floating_outranks_the_evidence() {
    let fixed = || utility(Some(AutomaticFloat::FixedSize));
    for (floating, info, expected) in [
        (Some(false), fixed(), true),
        (Some(true), utility(None), false),
        // A rule about something else leaves the decision alone.
        (None, fixed(), false),
        (None, utility(None), true),
    ] {
        let mut rule = rule(floating);
        rule.workspace = Some(WorkspaceSelector::Index(0));
        let (_, mut reactor, window) = opened(&rules(vec![rule]), info);
        assert_eq!(tiles(&mut reactor, window), expected, "{floating:?}");
    }
    let ignored = AppWorkspaceRule {
        manage: Some(false),
        ..rule(None)
    };
    let (_, mut reactor, window) = opened(&rules(vec![ignored]), fixed());
    assert!(!reactor.layout_manager.layout_engine.is_window_floating(window));
    assert!(!has_window_in_layout(&mut reactor, space(), SCREEN, window));
    reload(&mut reactor, vec![]);
    assert!(!tiles(&mut reactor, window));
}

#[test]
fn a_reloaded_rule_moves_a_window_between_floating_and_tiling() {
    let (_, mut reactor, window) = opened(&rules(vec![]), utility(Some(AutomaticFloat::FixedSize)));
    for (app_rules, expected) in [
        (vec![rule(Some(false))], true),
        (vec![rule(Some(true))], false),
        (vec![rule(Some(false))], true),
        (vec![], false),
    ] {
        reload(&mut reactor, app_rules);
        assert_eq!(tiles(&mut reactor, window), expected);
    }
}

#[test]
fn a_choice_made_by_hand_outlasts_rules_and_evidence() {
    for (evidence, tiled_first) in [(Some(AutomaticFloat::FixedSize), false), (None, true)] {
        let (mut apps, mut reactor, window) = opened(&rules(vec![]), utility(evidence));
        assert_eq!(tiles(&mut reactor, window), tiled_first);
        reactor.handle_test_layout_command(LayoutCommand::ToggleWindowFloating);
        apps.simulate_until_quiet(&mut reactor);
        assert_eq!(tiles(&mut reactor, window), !tiled_first);
        for floating in [Some(true), Some(false), None] {
            reload(&mut reactor, vec![rule(floating)]);
            assert_eq!(tiles(&mut reactor, window), !tiled_first, "{floating:?}");
        }
        // The choice is this window's alone.
        let second = WindowId::new(2, 2);
        let mut info = utility(evidence);
        info.sys_id = Some(WindowServerId::new(20_002));
        reactor.handle_event(Event::WindowCreated(second, info, None, None));
        assert_eq!(tiles(&mut reactor, second), tiled_first);
    }
}

#[test]
fn a_floating_workspace_does_not_change_the_choice_made_by_hand() {
    let (mut apps, mut reactor, window) =
        opened(&rules(vec![]), utility(Some(AutomaticFloat::FixedSize)));
    reactor.handle_test_layout_command(LayoutCommand::ToggleWindowFloating);
    apps.simulate_until_quiet(&mut reactor);
    assert!(tiles(&mut reactor, window));
    let floats = |reactor: &Reactor| {
        [window, editor()].map(|w| reactor.layout_manager.layout_engine.is_window_floating(w))
    };
    reactor.handle_test_layout_command(LayoutCommand::ToggleWorkspaceFloating);
    reload(&mut reactor, vec![rule(Some(true))]);
    assert_eq!(floats(&reactor), [true, true]);
    reactor.handle_test_layout_command(LayoutCommand::ToggleWorkspaceFloating);
    assert_eq!(floats(&reactor), [false, false]);
}

#[test]
fn late_evidence_floats_a_tile_at_the_size_it_opened_with() {
    let (mut apps, mut reactor, window) = opened(&rules(vec![]), utility(None));
    assert_ne!(apps.windows[&window].frame.size, SIZE);
    let mut info = utility(Some(AutomaticFloat::Settings));
    info.sys_id = reactor.windows.window(window).unwrap().info.sys_id;
    info.frame = apps.windows[&window].frame;
    reactor.commit_test(|reactor, changes| {
        reactor.observe_ax_window(changes, window, info);
    });
    apps.simulate_until_quiet(&mut reactor);
    assert!(!tiles(&mut reactor, window));
    assert_eq!(apps.windows[&window].frame.size, SIZE);
}

#[test]
fn a_window_that_could_be_resized_must_say_twice_that_it_cannot() {
    let (mut apps, mut reactor, window) = opened(&rules(vec![]), utility(None));
    for expected in [true, false] {
        let mut info = utility(Some(AutomaticFloat::FixedSize));
        info.is_resizable = false;
        info.sys_id = reactor.windows.window(window).unwrap().info.sys_id;
        info.frame = apps.windows[&window].frame;
        reactor.commit_test(|reactor, changes| {
            reactor.observe_ax_window(changes, window, info);
        });
        apps.simulate_until_quiet(&mut reactor);
        assert_eq!(tiles(&mut reactor, window), expected);
    }
}

fn finder(evidence: Option<AutomaticFloat>) -> WindowInfo {
    WindowInfo {
        bundle_id: Some(FINDER.into()),
        ..utility(evidence)
    }
}

fn opened_in_finder(
    evidence: Option<AutomaticFloat>,
) -> (Apps, Reactor, WindowId, std::sync::mpsc::Receiver<Check>) {
    let settings = rules(vec![]);
    let mut reactor = test_reactor_with_workspace_settings(&settings);
    let (tx, rx) = std::sync::mpsc::channel();
    reactor.channels.installer_tx = Some(tx);
    let (apps, reactor, window) = opened_on(reactor, &settings, finder(evidence));
    (apps, reactor, window, rx)
}

#[test]
fn a_finder_window_floats_only_while_it_shows_an_installer() {
    let (mut apps, mut reactor, window, checks) =
        opened_in_finder(Some(AutomaticFloat::CheckingInstaller));
    let mut check = checks.try_iter().last().unwrap();
    assert_eq!(check.window, window);
    assert!(!tiles(&mut reactor, window));
    assert_eq!(apps.windows[&window].frame.size, SIZE);

    // The window goes to other folders and back; each time it is looked at anew.
    let names = ["Nested", "Tool", "Documents"];
    for (installer, name) in [true, false, true].into_iter().zip(names) {
        reactor.handle_event(Event::InstallerChecked(check, installer));
        apps.simulate_until_quiet(&mut reactor);
        assert_eq!(tiles(&mut reactor, window), !installer);
        if installer {
            assert_eq!(apps.windows[&window].frame.size, SIZE);
        }
        assert_eq!(checks.try_iter().count(), 0);
        // Another folder of the same name changes the view and not the title.
        reactor.handle_event(if installer {
            Event::FinderViewChanged(window)
        } else {
            Event::WindowTitleChanged(window, name.into())
        });
        let [asked] = checks.try_iter().collect::<Vec<_>>().try_into().unwrap();
        // A late answer is about the folder before.
        reactor.handle_event(Event::InstallerChecked(check, !installer));
        check = asked;
        assert_eq!(tiles(&mut reactor, window), !installer, "until the answer");
    }
}

#[test]
fn an_ordinary_finder_window_tiles_and_stays_so_while_it_is_looked_at() {
    let (mut apps, mut reactor, window, checks) = opened_in_finder(None);
    assert!(tiles(&mut reactor, window));
    // An image was mounted since, so a new look at the window says that it might be one.
    let mut info = finder(Some(AutomaticFloat::CheckingInstaller));
    info.sys_id = reactor.windows.window(window).unwrap().info.sys_id;
    let server = info.sys_id.unwrap();
    reactor.commit_test(|reactor, changes| {
        reactor.observe_ax_window(changes, window, info);
    });
    apps.simulate_until_quiet(&mut reactor);
    assert!(tiles(&mut reactor, window));

    reactor.handle_event(Event::FinderViewChanged(window));
    let asked = checks.try_iter().last().unwrap();
    assert_eq!(asked.server, server);
    // Answers about a window that is gone, or whose id names another one now.
    let gone = Check {
        window: WindowId::new(2, 9),
        server: WindowServerId::new(9),
        question: 1,
    };
    let reused = Check {
        window,
        server: WindowServerId::new(9),
        ..asked
    };
    for stale in [gone, reused] {
        reactor.handle_event(Event::InstallerChecked(stale, true));
        assert!(tiles(&mut reactor, window));
    }
    reactor.handle_event(Event::InstallerChecked(asked, true));
    assert!(!tiles(&mut reactor, window));
}

#[test]
fn a_finder_window_tiles_when_nobody_can_look_at_it() {
    let (_, mut reactor, window) =
        opened(&rules(vec![]), finder(Some(AutomaticFloat::CheckingInstaller)));
    assert!(tiles(&mut reactor, window));
}

#[test]
fn a_choice_made_by_hand_outlasts_what_a_finder_window_shows() {
    let (mut apps, mut reactor, window, checks) =
        opened_in_finder(Some(AutomaticFloat::CheckingInstaller));
    let check = checks.try_iter().last().unwrap();
    reactor.handle_test_layout_command(LayoutCommand::ToggleWindowFloating);
    apps.simulate_until_quiet(&mut reactor);
    for installer in [true, false, true] {
        reactor.handle_event(Event::InstallerChecked(check, installer));
        assert!(tiles(&mut reactor, window));
    }
}

fn choose(reactor: &mut Reactor, window: WindowId, floating: bool) {
    let frame = CGRect::new(CGPoint::new(50., 60.), CGSize::new(400., 300.));
    reactor.handle_event(Event::OverviewFloat { window, floating, frame });
}

fn reason(reactor: &Reactor, window: WindowId) -> PlacementReason {
    reactor.window_data(window).unwrap().reason
}

#[test]
fn the_overview_floats_and_tiles_one_window_and_says_why() {
    let evidence = AutomaticFloat::FixedSize;
    let (mut apps, mut reactor, window) = opened(&rules(vec![]), utility(Some(evidence)));
    assert_eq!(reason(&reactor, window), PlacementReason::Evidence(evidence));
    assert_eq!(reason(&reactor, editor()), PlacementReason::Other);
    for floating in [false, true, false] {
        // Another window has focus; the choice is about the window it names.
        choose(&mut reactor, window, floating);
        apps.simulate_until_quiet(&mut reactor);
        assert_eq!(tiles(&mut reactor, window), !floating);
        assert_eq!(reason(&reactor, window), PlacementReason::ByHand);
        assert!(tiles(&mut reactor, editor()));
    }
    // A saved rule, saved again unchanged and then removed, leaves this window as chosen and
    // decides for the app's other windows.
    let other = WindowId::new(2, 2);
    for (app_rules, other_tiles) in [
        (vec![rule(Some(true))], false),
        (vec![rule(Some(true))], false),
        (vec![], true),
    ] {
        reload(&mut reactor, app_rules);
        if reactor.window_data(other).is_none() {
            let mut info = utility(None);
            info.sys_id = Some(WindowServerId::new(20_002));
            reactor.handle_event(Event::WindowCreated(other, info, None, None));
            apps.simulate_until_quiet(&mut reactor);
        }
        assert!(tiles(&mut reactor, window));
        assert_eq!(reason(&reactor, window), PlacementReason::ByHand);
        assert_eq!(tiles(&mut reactor, other), other_tiles);
    }
    assert_eq!(reason(&reactor, other), PlacementReason::Other);

    // Choosing what is already so still protects the window from a later rule.
    choose(&mut reactor, window, true);
    reload(&mut reactor, vec![rule(Some(false))]);
    assert!(!tiles(&mut reactor, window));
    assert_eq!(reason(&reactor, window), PlacementReason::ByHand);

    reactor.handle_test_layout_command(LayoutCommand::ToggleWorkspaceFloating);
    choose(&mut reactor, window, false);
    assert!(reactor.layout_manager.layout_engine.is_window_floating(window));
    assert_eq!(reason(&reactor, window), PlacementReason::Workspace);
    // A window that closed in the meantime changes nothing.
    choose(&mut reactor, WindowId::new(2, 9), true);
    assert!(reactor.window_data(WindowId::new(2, 9)).is_none());
}

#[test]
fn the_overview_floats_a_window_of_a_hidden_workspace_where_it_was_drawn() {
    let mut there = rule(None);
    there.workspace = Some(WorkspaceSelector::Index(1));
    let (mut apps, mut reactor, window) = opened(&rules(vec![there]), utility(None));
    reactor.handle_test_layout_command(LayoutCommand::SwitchToWorkspace(0));
    apps.simulate_until_quiet(&mut reactor);
    let store = &reactor.windows;
    let workspace = store.workspace_for_window(window).unwrap();
    assert_ne!(store.workspace_for_window(editor()), Some(workspace));
    let engine = &reactor.layout_manager.layout_engine;
    assert_ne!(engine.workspaces().active_workspace(space()), Some(workspace));
    choose(&mut reactor, window, true);
    apps.simulate_until_quiet(&mut reactor);
    let engine = &reactor.layout_manager.layout_engine;
    assert!(engine.is_window_floating(window));
    assert_ne!(engine.workspaces().active_workspace(space()), Some(workspace));
    assert_eq!(
        engine.get_floating_position(workspace, window),
        Some(CGRect::new(CGPoint::new(50., 60.), CGSize::new(400., 300.)))
    );
    choose(&mut reactor, window, false);
    reactor.handle_test_layout_command(LayoutCommand::SwitchToWorkspace(1));
    apps.simulate_until_quiet(&mut reactor);
    assert!(tiles(&mut reactor, window));
}

#[test]
fn an_answer_about_the_folder_before_never_floats_a_finder_window() {
    let (mut apps, mut reactor, window, checks) =
        opened_in_finder(Some(AutomaticFloat::CheckingInstaller));
    let last = || checks.try_iter().last().unwrap();
    reactor.handle_event(Event::InstallerChecked(last(), false));
    apps.simulate_until_quiet(&mut reactor);
    assert!(tiles(&mut reactor, window));
    // To an installer and on to an ordinary folder, before the first answer is in.
    reactor.handle_event(Event::FinderViewChanged(window));
    let installer = last();
    reactor.handle_event(Event::FinderViewChanged(window));
    let ordinary = last();
    for (check, shown) in [(installer, true), (ordinary, false), (installer, true)] {
        reactor.handle_event(Event::InstallerChecked(check, shown));
        apps.simulate_until_quiet(&mut reactor);
        assert!(tiles(&mut reactor, window));
    }
}

#[test]
fn an_overview_drag_within_a_workspace_moves_the_floating_window_itself() {
    let evidence = Some(AutomaticFloat::FixedSize);
    let (mut apps, mut reactor, window) = opened(&rules(vec![]), utility(evidence));
    let workspace = reactor.windows.workspace_for_window(window).unwrap();
    let frame = CGRect::new(CGPoint::new(610., 420.), SIZE);
    for moved in [true, false] {
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        let intent = OverviewDrop {
            window,
            workspace,
            target: None,
            frame: Some(frame),
        };
        reactor.handle_event(Event::OverviewDrop { intent, reply });
        // The same place again is no change.
        assert_eq!(answer.recv(), Ok(moved));
        apps.simulate_until_quiet(&mut reactor);
        assert_eq!(apps.windows[&window].frame, frame);
        assert!(!tiles(&mut reactor, window) && tiles(&mut reactor, editor()));
    }
}

#[test]
fn a_finder_window_that_is_no_installer_keeps_its_other_evidence() {
    for evidence in [AutomaticFloat::FixedSize, AutomaticFloat::Progress] {
        let (mut apps, mut reactor, window, checks) = opened_in_finder(Some(evidence));
        assert!(!tiles(&mut reactor, window));
        reactor.handle_event(Event::WindowTitleChanged(window, "Copy".into()));
        let check = checks.try_iter().last().unwrap();
        reactor.handle_event(Event::InstallerChecked(check, false));
        apps.simulate_until_quiet(&mut reactor);
        assert!(!tiles(&mut reactor, window), "{evidence:?}");
        assert_eq!(reason(&reactor, window), PlacementReason::Evidence(evidence));
    }
}

#[test]
fn the_overview_hears_when_a_checked_window_turns_out_an_installer() {
    let (mut apps, mut reactor, window, checks) =
        opened_in_finder(Some(AutomaticFloat::CheckingInstaller));
    reactor.config.settings.ui.mission_control.enabled = true;
    let (wm_tx, mut wm_rx) = actor::channel();
    reactor.channels.wm_sender = Some(wm_tx);
    let mut told = || {
        std::iter::from_fn(|| wm_rx.try_recv().ok())
            .filter(|(_, event)| matches!(event, WmEvent::OverviewChanged))
            .count()
    };
    let first = checks.try_iter().last().unwrap();
    // Asked again meanwhile: the answer about the first look changes nothing.
    reactor.handle_event(Event::FinderViewChanged(window));
    apps.simulate_until_quiet(&mut reactor);
    let second = checks.try_iter().last().unwrap();
    told();
    reactor.handle_event(Event::InstallerChecked(first, true));
    assert_eq!(told(), 0);
    assert_eq!(
        reason(&reactor, window),
        PlacementReason::Evidence(AutomaticFloat::CheckingInstaller)
    );

    // It floats either way, so only the reason changes, and the overview is told.
    reactor.handle_event(Event::InstallerChecked(second, true));
    assert_eq!(told(), 1);
    assert!(!tiles(&mut reactor, window));
    assert_eq!(
        reason(&reactor, window),
        PlacementReason::Evidence(AutomaticFloat::Installer)
    );
}

/// What saving "always float windows like this" for a Settings window leaves of the app's other
/// rules: a window they exclude stays out, through the save, a reload and a restart, and one
/// they send to another workspace stays there.
#[test]
fn a_rule_saved_for_one_window_leaves_the_others_to_their_rules() {
    use crate::common::config::{ConfigDocument, WorkspaceSelector};
    use crate::model::app_rule_offer::{RuleFacts, RuleScope};
    let app = "com.testapp2";
    let by_title = |title: &str| AppWorkspaceRule {
        app_id: Some(app.into()),
        title_substring: Some(title.into()),
        ..Default::default()
    };
    let before = vec![
        AppWorkspaceRule {
            manage: Some(false),
            ..by_title("Private")
        },
        AppWorkspaceRule {
            workspace: Some(WorkspaceSelector::Index(1)),
            ..by_title("Journal")
        },
        AppWorkspaceRule {
            title_regex: Some("(?-i:^SETTINGS$)".into()),
            manage: Some(false),
            ..Default::default()
        },
    ];
    let size = CGSize::new(500., 400.);
    let facts = RuleFacts {
        app_id: app.into(),
        app_name: "testapp2".into(),
        title: "Settings".into(),
        ax_role: None,
        ax_subrole: None,
        window_tags: None,
        opened_size: size,
        has_fixed_size: false,
    };
    let offer = facts.offer(&before, RuleScope::Similar, true).unwrap();
    // Saved as the overview saves it, and read back from the file.
    let mut document = ConfigDocument::parse("[settings]\n[keys]\n[virtual_workspaces]\n").unwrap();
    document
        .update(|source| source.virtual_workspaces.app_rules = offer.rules)
        .unwrap();
    let saved = ConfigDocument::parse(&document.to_string()).unwrap();
    let after = saved.source().unwrap().virtual_workspaces.app_rules;
    assert_eq!(after[..3], before[..]);
    // The new rule takes no other rule's workspace or focus.
    assert_eq!((after[3].workspace.as_ref(), after[3].focus), (None, false));

    let (settings, private, journal) =
        (WindowId::new(2, 1), WindowId::new(2, 2), WindowId::new(2, 3));
    let excluded = WindowId::new(2, 4);
    let open = |app_rules: Vec<AppWorkspaceRule>| {
        let settings = rules(app_rules);
        let mut reactor = test_reactor_with_workspace_settings(&settings);
        reactor.config.virtual_workspaces = settings;
        let mut apps = Apps::new();
        reactor.handle_event(space_state_event(vec![SCREEN], vec![Some(space())]));
        make_active_app(&mut apps, &mut reactor, 1, make_windows(1), Some(editor()));
        let window = |n: u32, title: &str| {
            let frame = CGRect::new(CGPoint::new(100. * f64::from(n), 100.), size);
            make_window_info(frame, Some(WindowServerId::new(20_000 + n)), title, None)
        };
        let windows = vec![
            window(1, "Settings"),
            window(2, "Private Notes"),
            window(3, "Journal"),
            window(4, "SETTINGS"),
        ];
        make_active_app(&mut apps, &mut reactor, 2, windows, Some(WindowId::new(2, 1)));
        (apps, reactor)
    };
    let check = |reactor: &mut Reactor, saved: bool, when: &str| {
        let workspaces = reactor.test_workspace_ids(space());
        let listed = reactor.query_overview_workspaces(Some(space()));
        for private in [private, excluded] {
            assert!(
                listed.iter().all(|ws| ws.windows.iter().all(|w| w.id != private)),
                "{when}: an excluded window is in the overview"
            );
            assert_eq!(reactor.windows.workspace_for_window(private), None, "{when}");
        }
        assert!(
            !reactor.layout_manager.layout_engine.is_window_floating(journal),
            "{when}"
        );
        assert_eq!(
            reactor.windows.workspace_for_window(journal),
            Some(workspaces[1]),
            "{when}"
        );
        let floats = reactor.layout_manager.layout_engine.is_window_floating(settings);
        assert_eq!(floats, saved, "{when}");
        // Focus stays where it was.
        assert_eq!(reactor.main_window(), Some(settings), "{when}");
    };
    let (mut apps, mut reactor) = open(before);
    check(&mut reactor, false, "before saving");
    reload(&mut reactor, after.clone());
    apps.simulate_until_quiet(&mut reactor);
    check(&mut reactor, true, "after saving");
    reload(&mut reactor, after.clone());
    apps.simulate_until_quiet(&mut reactor);
    check(&mut reactor, true, "after reloading");
    let (_apps, mut reactor) = open(after);
    check(&mut reactor, true, "after a restart");
}

#[test]
fn replacing_a_finder_identity_rechecks_it_or_settles_without_a_server() {
    for shown in [false, true] {
        let (_, mut reactor, window, checks) =
            opened_in_finder(Some(AutomaticFloat::CheckingInstaller));
        let old = checks.try_iter().last().unwrap();
        reactor.handle_event(Event::InstallerChecked(old, shown));
        let mut info = finder(Some(AutomaticFloat::CheckingInstaller));
        info.sys_id = Some(WindowServerId::new(30_001));
        reactor.commit_test(|reactor, changes| {
            reactor.observe_ax_window(changes, window, info.clone());
        });
        let current = checks.try_iter().last().unwrap();
        assert_eq!(Some(current.server), info.sys_id);
        reactor.handle_event(Event::InstallerChecked(old, true));
        assert_ne!(
            reactor.windows.window(window).unwrap().automatic_float(),
            Some(AutomaticFloat::Installer)
        );
        reactor.handle_event(Event::InstallerChecked(current, false));
        assert_eq!(reactor.windows.window(window).unwrap().automatic_float(), None);
        info.sys_id = None;
        reactor.commit_test(|reactor, changes| {
            reactor.observe_ax_window(changes, window, info);
        });
        assert!(checks.try_recv().is_err());
        assert_eq!(reactor.windows.window(window).unwrap().automatic_float(), None);
    }
}
