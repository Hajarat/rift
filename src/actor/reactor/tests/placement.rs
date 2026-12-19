//! New apps on the focused display, the next display, and following a moved window.
use std::time::Duration;

use test_log::test;

use super::super::launch_placement::TEST_UPTIME;
use super::*;

const APP: pid_t = 2;
const BUNDLE: &str = "com.testapp2";

fn frame(x: f64) -> CGRect { CGRect::new(CGPoint::new(x, 200.), CGSize::new(400., 400.)) }

fn window(x: f64) -> WindowInfo { make_window_info(frame(x), None, "New", None) }

/// App 1 is in use on the left display; `APP` reopens on the right one.
fn displays() -> (Apps, Reactor, SpaceId, SpaceId) {
    crate::sys::screen::TEST_ACTIVE_DISPLAY.with(|display| display.take());
    let context = two_displays(Default::default());
    assert_eq!(context.1.raw_command_space(), Some(context.2));
    context
}

fn announce(reactor: &mut Reactor) {
    reactor.handle_event(Event::ApplicationStarting {
        pid: None,
        bundle_id: Some(BUNDLE.into()),
    });
}

fn start(reactor: &mut Reactor) {
    reactor.handle_event(Event::ApplicationStarted {
        pid: APP,
        bundle_id: Some(BUNDLE.into()),
    });
}

/// `APP`'s accessibility thread attaches and reports the windows it already has.
fn attach(apps: &mut Apps, reactor: &mut Reactor, windows: Vec<WindowInfo>) {
    let main = (!windows.is_empty()).then(|| WindowId::new(APP, 1));
    let events = apps.make_app_with_opts(APP, windows, main, false, true);
    reactor.handle_events(events);
}

/// `APP` opens another window, at `x`.
fn open(reactor: &mut Reactor, idx: u32, info: WindowInfo) -> WindowId {
    let window = WindowId::new(APP, idx);
    reactor.handle_event(Event::WindowCreated(window, info, None, None));
    window
}

fn shown_on(reactor: &Reactor, window: WindowId) -> Option<SpaceId> {
    reactor.assigned_space_for_window_id(window)
}

#[test]
fn an_app_opens_on_the_display_in_use_when_it_was_started() {
    for announced in [true, false] {
        let (mut apps, mut reactor, a, b) = displays();
        if announced {
            announce(&mut reactor);
            // A fast app has already changed the active display by the later signal.
            reactor.space_state.command_space = Some(b);
        }
        start(&mut reactor);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        attach(&mut apps, &mut reactor, vec![window(1200.)]);
        let first = WindowId::new(APP, 1);
        assert_eq!(shown_on(&reactor, first), Some(a), "announced: {announced}");
        assert_eq!(reactor.raw_command_space(), Some(a));
        assert_eq!(
            reactor.focus.pending().map(|intent| (intent.window, intent.space)),
            Some((first, Some(a)))
        );
        apps.simulate_until_quiet(&mut reactor);
        assert!(shared_left().contains(apps.windows[&first].frame.mid()));
    }
}

#[test]
fn windows_soon_after_the_first_follow_it_and_later_ones_stay() {
    let (mut apps, mut reactor, a, b) = displays();
    start(&mut reactor);
    attach(&mut apps, &mut reactor, vec![]);
    for (idx, wait, expected) in [(1, 14_900, a), (2, 1_400, a), (3, 200, b)] {
        reactor.launches.age(Duration::from_millis(wait));
        let window = open(&mut reactor, idx, window(1200.));
        assert_eq!(shown_on(&reactor, window), Some(expected), "window {idx}");
    }
}

#[test]
fn a_start_is_forgotten_after_15_seconds_without_a_window_or_when_the_app_quits() {
    for quits in [false, true] {
        let (mut apps, mut reactor, _, b) = displays();
        start(&mut reactor);
        attach(&mut apps, &mut reactor, vec![]);
        if quits {
            reactor.handle_event(Event::ApplicationThreadTerminated(APP));
            attach(&mut apps, &mut reactor, vec![]);
        } else {
            reactor.launches.age(Duration::from_millis(15_100));
        }
        let window = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, window), Some(b), "quits: {quits}");
    }
}

#[test]
fn a_second_start_of_the_same_app_replaces_the_first() {
    let (mut apps, mut reactor, a, b) = displays();
    reactor.handle_event(Event::ApplicationStarted {
        pid: 99,
        bundle_id: Some(BUNDLE.into()),
    });
    reactor.space_state.command_space = Some(b);
    announce(&mut reactor);
    start(&mut reactor);
    attach(&mut apps, &mut reactor, vec![window(200.)]);
    assert_eq!(shown_on(&reactor, WindowId::new(APP, 1)), Some(b));
    assert_ne!(a, b);
}

#[test]
fn an_app_without_windows_opens_on_the_display_in_use_when_it_comes_to_the_front() {
    // What the app has beforehand, and whether its next window follows.
    for (case, follows) in [
        ("nothing", true),
        ("a window", false),
        ("a minimized window", false),
        ("a window on another desktop", false),
        ("Finder", false),
    ] {
        let (mut apps, mut reactor, a, b) = displays();
        let mut windows = match case {
            "a window" | "a minimized window" => vec![window(200.)],
            _ => vec![],
        };
        if case == "a minimized window" {
            windows[0].is_minimized = true;
        }
        let next = windows.len() as u32 + 1;
        attach(&mut apps, &mut reactor, windows);
        let mut pid = APP;
        match case {
            "a window on another desktop" => {
                // The pid the test window server gives every window.
                pid = 1234;
                reactor.add_test_app(pid);
                crate::sys::window_server::set_space_window_list_for_connection_override(Some(
                    vec![77],
                ));
            }
            "Finder" => {
                reactor.apps.get_mut(&APP).unwrap().info.bundle_id =
                    Some("com.apple.finder".into());
            }
            _ => {}
        }
        reactor.handle_event(Event::ApplicationGloballyActivated(pid));
        crate::sys::window_server::set_space_window_list_for_connection_override(None);
        let opened = WindowId::new(pid, next);
        reactor.handle_event(Event::WindowCreated(opened, window(1200.), None, None));
        let expected = if follows { a } else { b };
        assert_eq!(shown_on(&reactor, opened), Some(expected), "{case}");
    }
}

#[test]
fn finder_counts_when_it_starts() {
    let (mut apps, mut reactor, a, _) = displays();
    let finder = Some("com.apple.finder".to_string());
    reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: finder });
    attach(&mut apps, &mut reactor, vec![window(1200.)]);
    assert_eq!(shown_on(&reactor, WindowId::new(APP, 1)), Some(a));
}

#[test]
fn a_rule_a_drag_or_an_unusual_window_keeps_a_new_window_where_it_opened() {
    for case in ["rule", "drag", "not a standard window"] {
        let mut settings = crate::common::config::VirtualWorkspaceSettings::default();
        if case == "rule" {
            settings.app_rules = vec![crate::common::config::AppWorkspaceRule {
                app_id: Some(BUNDLE.into()),
                workspace: Some(WorkspaceSelector::Index(0)),
                ..Default::default()
            }];
        }
        let (mut apps, mut reactor, _, b) = two_displays(settings);
        start(&mut reactor);
        attach(&mut apps, &mut reactor, vec![]);
        let mut info = window(1200.);
        info.is_standard = case != "not a standard window";
        if case == "drag" {
            let source = crate::actor::drag::DragSource {
                window: WindowId::new(APP, 1),
                origin_frame: info.frame,
                last_frame: info.frame,
                origin_space: Some(b),
                current_space: Some(b),
                tiled: false,
            };
            reactor.drag_manager.actor.begin_native(source, Default::default());
        }
        let window = open(&mut reactor, 1, info);
        assert_ne!(
            shown_on(&reactor, window),
            Some(SpaceId::new(1)),
            "{case} must not bring the window to the display in use"
        );
    }
}

#[test]
fn a_slow_apps_window_goes_to_its_display_without_taking_the_focus() {
    let (mut apps, mut reactor, a, b) = displays();
    start(&mut reactor);
    attach(&mut apps, &mut reactor, vec![]);
    reactor.handle_event(Event::ApplicationGloballyActivated(APP));
    reactor.handle_event(Event::ApplicationGloballyActivated(1));
    apps.simulate_until_quiet(&mut reactor);
    let focused = reactor.layout_manager.layout_engine.focused_window();
    // Moved on to another display since.
    reactor.space_state.command_space = Some(b);
    let window = open(&mut reactor, 1, window(1200.));
    assert_eq!(shown_on(&reactor, window), Some(a));
    assert_eq!(reactor.raw_command_space(), Some(b));
    assert!(reactor.focus.pending().is_none());
    assert_eq!(reactor.layout_manager.layout_engine.focused_window(), focused);
}

#[test]
fn nothing_moves_when_the_remembered_display_is_gone_or_not_tiled() {
    for gone in [true, false] {
        let (mut apps, mut reactor, a, b) = displays();
        start(&mut reactor);
        attach(&mut apps, &mut reactor, vec![]);
        if gone {
            let mut screens =
                make_screen_snapshots(vec![shared_left(), shared_right()], vec![Some(a), Some(b)]);
            screens.remove(0);
            reactor.handle_event(space_state_event_from_screens(screens));
        } else {
            reactor.active_spaces.remove(&a);
        }
        let window = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, window), Some(b), "gone: {gone}");
    }
}

#[test]
fn no_display_is_remembered_when_the_rule_does_not_apply() {
    for case in [
        "setting off",
        "global workspaces",
        "login items",
        "one display",
    ] {
        let (_apps, mut reactor, a, _) = displays();
        match case {
            "setting off" => reactor.config.settings.open_apps_on_focused_display = false,
            "global workspaces" => {
                reactor.config.virtual_workspaces.mode =
                    crate::common::config::WorkspaceMode::Global;
            }
            "login items" => TEST_UPTIME.with(|uptime| uptime.set(179.)),
            _ => reactor.handle_event(space_state_event(vec![shared_left()], vec![Some(a)])),
        }
        announce(&mut reactor);
        start(&mut reactor);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        TEST_UPTIME.with(|uptime| uptime.set(181.));
        assert!(reactor.launches.is_empty(), "{case}");
    }
}

#[test]
fn turning_the_setting_off_lets_a_start_under_way_finish() {
    let (mut apps, mut reactor, a, _) = displays();
    start(&mut reactor);
    reactor.config.settings.open_apps_on_focused_display = false;
    attach(&mut apps, &mut reactor, vec![window(1200.)]);
    assert_eq!(shown_on(&reactor, WindowId::new(APP, 1)), Some(a));
}

#[test]
fn a_display_with_a_full_screen_app_is_the_one_in_use_and_takes_no_window() {
    let (mut apps, mut reactor, a, b) = displays();
    // The snapshot has no Space for it, and names the other display's instead.
    reactor.space_state.screens[0].space = None;
    reactor.space_state.command_space = Some(b);
    crate::sys::screen::TEST_ACTIVE_DISPLAY
        .with(|display| display.replace(Some("test-display-0".into())));
    start(&mut reactor);
    attach(&mut apps, &mut reactor, vec![window(1200.)]);
    crate::sys::screen::TEST_ACTIVE_DISPLAY.with(|display| display.take());
    assert_eq!(shown_on(&reactor, WindowId::new(APP, 1)), Some(b));
    assert_ne!(a, b);
}

/// `count` displays from left to right, listed in another order.
fn row(count: usize) -> Reactor {
    crate::sys::screen::TEST_ACTIVE_DISPLAY.with(|display| display.take());
    let mut reactor = test_reactor();
    let order = &[1, 0, 2][3 - count.max(2)..];
    let spaces: Vec<_> = (1..=count as u64).map(SpaceId::new).collect();
    let frames = spaces.iter().map(|space| {
        let x = 1000. * (space.get() - 1) as f64;
        CGRect::new(CGPoint::new(x, 0.), CGSize::new(1000., 900.))
    });
    reactor.handle_event(space_state_event(
        frames.collect(),
        spaces.iter().copied().map(Some).collect(),
    ));
    if order.len() == count {
        reactor.space_state.screens.reverse();
    }
    reactor.space_state.command_space = Some(spaces[0]);
    reactor
}

#[test]
fn next_goes_through_the_displays_from_left_to_right_and_wraps() {
    for (count, expected) in [(1, vec![1, 1]), (2, vec![2, 1, 2]), (3, vec![2, 3, 1, 2])] {
        let mut reactor = row(count);
        for space in expected {
            reactor.handle_event(focus_display_command(DisplaySelector::Next));
            assert_eq!(
                reactor.raw_command_space(),
                Some(SpaceId::new(space)),
                "{count} displays"
            );
        }
    }
}

#[test]
fn only_the_pointer_goes_to_a_next_display_without_tiling() {
    let mut reactor = row(3);
    reactor.active_spaces.remove(&SpaceId::new(2));
    let (input_tx, mut input_rx) = actor::channel();
    reactor.channels.input_tx = Some(input_tx);
    let mut warps = || {
        std::iter::from_fn(|| input_rx.try_recv().ok())
            .filter_map(|(_, request)| match request {
                input::Request::Warp(point, _) => Some(point.x),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    reactor.handle_event(Event::Command(Command::Reactor(
        ReactorCommand::MoveMouseToDisplay(DisplaySelector::Next),
    )));
    assert_eq!(warps(), [1500.]);
    assert_eq!(reactor.raw_command_space(), Some(SpaceId::new(1)));
    reactor.handle_event(focus_display_command(DisplaySelector::Next));
    assert_eq!(warps(), [2500.]);
    assert_eq!(reactor.raw_command_space(), Some(SpaceId::new(3)));
}

#[test]
fn next_moves_a_window_from_its_own_display_and_a_workspace_from_the_focused_one() {
    let (mut apps, mut reactor, a, b) = displays();
    let window = WindowId::new(1, 1);
    let move_window = || {
        Event::Command(Command::Reactor(ReactorCommand::MoveWindowToDisplay {
            selector: DisplaySelector::Next,
            window_id: None,
            follow: false,
        }))
    };
    for expected in [b, a] {
        // The window's own display counts, not this one.
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(move_window());
        apps.simulate_until_quiet(&mut reactor);
        assert_eq!(shown_on(&reactor, window), Some(expected));
    }
    reactor.space_state.command_space = Some(a);
    reactor.handle_event(Event::Command(Command::Reactor(
        ReactorCommand::MoveWorkspaceToDisplay {
            selector: DisplaySelector::Next,
            wrap_around: false,
        },
    )));
    assert_eq!(shown_on(&reactor, window), Some(b));
}

#[test]
fn follow_makes_the_windows_new_display_the_active_one() {
    for (follow, mouse_follows) in [(false, false), (true, false), (true, true)] {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.config.settings.mouse_follows_focus = mouse_follows;
        let (input_tx, mut input_rx) = actor::channel();
        reactor.channels.input_tx = Some(input_tx);
        let window = WindowId::new(1, 1);
        reactor.handle_event(Event::Command(Command::Reactor(
            ReactorCommand::MoveWindowToDisplay {
                selector: DisplaySelector::Next,
                window_id: None,
                follow,
            },
        )));
        assert_eq!(shown_on(&reactor, window), Some(b));
        assert_eq!(
            reactor.raw_command_space(),
            Some(if follow { b } else { a }),
            "follow: {follow}"
        );
        if follow {
            assert_eq!(
                reactor.focus.pending().map(|intent| (intent.window, intent.space)),
                Some((window, Some(b)))
            );
        }
        let warps: Vec<_> = std::iter::from_fn(|| input_rx.try_recv().ok())
            .filter_map(|(_, request)| match request {
                input::Request::Warp(point, _) => Some(point),
                _ => None,
            })
            .collect();
        assert_eq!(warps.len(), usize::from(mouse_follows), "{warps:?}");
        assert!(warps.iter().all(|&point| shared_right().contains(point)));
        apps.simulate_until_quiet(&mut reactor);
        assert_eq!(reactor.main_window(), Some(window));
    }
}
