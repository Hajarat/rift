//! The overview lists every window of a floating workspace, also those a window the size of
//! the display covers, from the reactor's membership to the preview a click opens.
use test_log::test;

use super::*;
use crate::common::config::{VirtualWorkspaceSettings, WorkspaceLayoutRule, WorkspaceSelector};
use crate::model::VirtualWorkspaceId;
use crate::model::server::RuntimeWorkspaceData;
use crate::ui::mission_control::tests::reached;

/// The main display of the overview tests.
const SCREEN: CGRect = CGRect::new(CGPoint::ZERO, CGSize::new(1440., 900.));
const BEHIND: CGRect = CGRect::new(CGPoint::new(100., 100.), CGSize::new(800., 600.));

fn space() -> SpaceId { SpaceId::new(1) }

fn front() -> WindowId { WindowId::new(3, 1) }

fn info(server: u32, frame: CGRect) -> WindowInfo {
    make_window_info(
        frame,
        Some(WindowServerId::new(server)),
        &format!("Window {server}"),
        None,
    )
}

#[derive(Clone, Copy, Debug)]
enum Setup {
    /// The config makes the first workspace float.
    FloatingByConfig,
    /// A tiled workspace with windows is switched to floating.
    SwitchedToFloating,
    /// The workspace tiles, and only the front window floats.
    FloatingOverTiles,
}

/// Two windows of app 1 and one of app 2, then a window of app 3 that fills the display in
/// front of them, all on the first workspace.
fn covered(setup: Setup) -> (Apps, Reactor, VirtualWorkspaceId) {
    let mut settings = VirtualWorkspaceSettings::default();
    if let Setup::FloatingByConfig = setup {
        settings.workspace_rules = vec![WorkspaceLayoutRule {
            workspace: WorkspaceSelector::Index(0),
            layout: None,
            display: None,
            floating: Some(true),
        }];
    }
    let mut reactor = test_reactor_with_workspace_settings(&settings);
    reactor.config.virtual_workspaces = settings;
    let mut apps = Apps::new();
    reactor.handle_event(space_state_event(vec![SCREEN], vec![Some(space())]));
    let behind = vec![info(11, BEHIND), info(12, BEHIND)];
    make_active_app(&mut apps, &mut reactor, 1, behind, Some(WindowId::new(1, 1)));
    make_active_app(
        &mut apps,
        &mut reactor,
        2,
        vec![info(21, BEHIND)],
        Some(WindowId::new(2, 1)),
    );
    if let Setup::SwitchedToFloating = setup {
        reactor.handle_test_layout_command(LayoutCommand::ToggleWorkspaceFloating);
        apps.simulate_until_quiet(&mut reactor);
    }
    make_active_app(&mut apps, &mut reactor, 3, vec![info(31, BEHIND)], Some(front()));
    if let Setup::FloatingOverTiles = setup {
        reactor.handle_test_layout_command(LayoutCommand::ToggleWindowFloating);
        apps.simulate_until_quiet(&mut reactor);
    }
    // Rift's own full-display mode for a floating window.
    reactor.handle_test_layout_command(LayoutCommand::ToggleFullscreen);
    apps.simulate_until_quiet(&mut reactor);
    let workspace = reactor.test_workspace_ids(space())[0];
    (apps, reactor, workspace)
}

fn members() -> Vec<WindowId> {
    vec![
        WindowId::new(1, 1),
        WindowId::new(1, 2),
        WindowId::new(2, 1),
        front(),
    ]
}

fn listed(workspaces: &[RuntimeWorkspaceData], workspace: VirtualWorkspaceId) -> Vec<WindowId> {
    let ws = workspaces.iter().find(|ws| ws.workspace_id == workspace).unwrap();
    let mut ids: Vec<_> = ws.windows.iter().map(|w| w.id).collect();
    ids.sort_unstable_by_key(|id| (id.pid, id.idx.get()));
    ids
}

fn frames(apps: &Apps) -> Vec<(WindowId, CGRect)> {
    apps.windows.iter().map(|(id, window)| (*id, window.frame)).collect()
}

#[test]
fn the_overview_reaches_every_window_a_full_display_window_covers() {
    for setup in [
        Setup::FloatingByConfig,
        Setup::SwitchedToFloating,
        Setup::FloatingOverTiles,
    ] {
        let (mut apps, mut reactor, workspace) = covered(setup);
        let engine = &reactor.layout_manager.layout_engine;
        assert!(engine.is_window_floating(front()), "{setup:?}");
        assert_eq!(apps.windows[&front()].frame.size, SCREEN.size, "{setup:?}");
        let mut held = reactor.windows.workspace_windows(workspace);
        held.sort_unstable_by_key(|id| (id.pid, id.idx.get()));
        assert_eq!(held, members(), "{setup:?}");

        for active in [true, false] {
            if !active {
                reactor.handle_test_layout_command(LayoutCommand::SwitchToWorkspace(1));
                apps.simulate_until_quiet(&mut reactor);
            }
            let before = frames(&apps);
            let catalog = reactor.query_overview_workspaces(Some(space()));
            assert_eq!(
                listed(&catalog, workspace),
                members(),
                "{setup:?} active {active}"
            );
            let (clicked, selected, opened) = reached(&catalog, workspace);
            let wanted: Vec<_> = catalog
                .iter()
                .find(|ws| ws.workspace_id == workspace)
                .unwrap()
                .windows
                .iter()
                .map(|w| Some(w.id))
                .collect();
            assert_eq!(clicked, wanted, "{setup:?} active {active}");
            let mut selected = selected;
            selected.sort_unstable_by_key(|id| (id.pid, id.idx.get()));
            assert_eq!(selected, members(), "{setup:?} active {active}");
            assert!(opened.is_some());
            // Opening and leaving the overview moves nothing.
            apps.simulate_until_quiet(&mut reactor);
            assert_eq!(frames(&apps), before, "{setup:?} active {active}");
        }
    }
}
