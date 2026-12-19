//! New apps on the focused display, the next display, and following a moved window.
use std::time::{Duration, Instant};

use test_log::test;

use super::super::launch_placement::TEST_UPTIME;
use super::*;

const APP: pid_t = 2;
const BUNDLE: &str = "com.testapp2";

fn frame(x: f64) -> CGRect { CGRect::new(CGPoint::new(x, 200.), CGSize::new(400., 400.)) }

fn window(x: f64) -> WindowInfo { make_window_info(frame(x), None, "New", None) }

/// App 1 is in use on the left display; `APP` reopens on the right one.
fn displays() -> (Apps, Reactor, SpaceId, SpaceId) { displays_with(Default::default()) }

fn displays_with(
    settings: crate::common::config::VirtualWorkspaceSettings,
) -> (Apps, Reactor, SpaceId, SpaceId) {
    crate::sys::screen::TEST_ACTIVE_DISPLAY.with(|display| display.take());
    TEST_UPTIME.with(|uptime| uptime.set(181.));
    let context = two_displays(settings);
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
    attach_as(BUNDLE, apps, reactor, windows);
}

fn attach_as(bundle: &str, apps: &mut Apps, reactor: &mut Reactor, windows: Vec<WindowInfo>) {
    let main = (!windows.is_empty()).then(|| WindowId::new(APP, 1));
    let front = reactor.main_window_tracker.is_globally_frontmost(APP);
    let mut events = apps.make_app_with_opts(APP, windows, main, front, true);
    if let Event::ApplicationLaunched { info, .. } = &mut events[0] {
        info.bundle_id = Some(bundle.into());
    }
    reactor.handle_events(events);
}

/// `APP`, known as `bundle`, attaches with its first window, or opens it just after.
fn first_window(
    bundle: &str,
    with_it: bool,
    apps: &mut Apps,
    reactor: &mut Reactor,
) -> Option<SpaceId> {
    if with_it {
        attach_as(bundle, apps, reactor, vec![window(1200.)]);
    } else {
        attach_as(bundle, apps, reactor, vec![]);
        open(reactor, 1, window(1200.));
    }
    shown_on(reactor, WindowId::new(APP, 1))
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
    let (mut apps, mut reactor, _, b) = displays();
    reactor.handle_event(Event::ApplicationStarted {
        pid: 99,
        bundle_id: Some(BUNDLE.into()),
    });
    reactor.space_state.command_space = Some(b);
    announce(&mut reactor);
    start(&mut reactor);
    attach(&mut apps, &mut reactor, vec![window(200.)]);
    assert_eq!(shown_on(&reactor, WindowId::new(APP, 1)), Some(b));
}

#[test]
fn an_app_in_front_before_it_is_identified_keeps_its_earliest_start() {
    const FINDER: &str = "com.apple.finder";
    for with_it in [true, false] {
        let (mut apps, mut reactor, a, b) = displays();
        announce(&mut reactor);
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        start(&mut reactor);
        let shown = first_window(BUNDLE, with_it, &mut apps, &mut reactor);
        assert_eq!(shown, Some(a), "the display of the announcement");

        // Coming to the front is enough for any app but Finder, which has to start.
        for (bundle, starts, follows) in [
            (BUNDLE, false, true),
            (FINDER, false, false),
            (FINDER, true, true),
        ] {
            let (mut apps, mut reactor, a, b) = displays();
            reactor.handle_event(Event::ApplicationGloballyActivated(APP));
            if starts {
                let bundle_id = Some(bundle.into());
                reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id });
            }
            let shown = first_window(bundle, with_it, &mut apps, &mut reactor);
            let expected = if follows { a } else { b };
            assert_eq!(shown, Some(expected), "{bundle}, starts: {starts}");
        }
    }
}

#[test]
fn first_inventory_can_identify_a_start_before_activation_or_carbon() {
    for with_it in [true, false] {
        for pid in [None, Some(APP)] {
            let (mut apps, mut reactor, a, b) = displays();
            reactor.handle_event(Event::ApplicationStarting {
                pid,
                bundle_id: Some(BUNDLE.into()),
            });
            reactor.space_state.command_space = Some(b);
            let first = first_window(BUNDLE, with_it, &mut apps, &mut reactor);
            assert_eq!(first, Some(a));
            assert!(reactor.focus.pending().is_none());
            start(&mut reactor);
            reactor.launches.age(Duration::from_millis(1600));
            let second = open(&mut reactor, 2, window(1200.));
            assert_eq!(shown_on(&reactor, second), Some(b));
        }
    }
}

#[test]
fn a_bundle_announcement_belongs_only_to_a_new_matching_process() {
    for attached_before in [true, false] {
        let (mut apps, mut reactor, _, b) = displays();
        if attached_before {
            attach(&mut apps, &mut reactor, vec![]);
        }
        announce(&mut reactor);
        if !attached_before {
            attach_as("org.example.other", &mut apps, &mut reactor, vec![]);
        }
        let first = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, first), Some(b));
    }
    let (mut apps, mut reactor, _, b) = displays();
    announce(&mut reactor);
    attach(&mut apps, &mut reactor, vec![]);
    reactor.handle_event(Event::ApplicationThreadTerminated(APP));
    assert_eq!(first_window(BUNDLE, true, &mut apps, &mut reactor), Some(b));
}

#[test]
fn identification_does_not_restart_the_launch_clock() {
    for pid in [None, Some(APP)] {
        for activated in [true, false] {
            for bundle in [None, Some(BUNDLE)] {
                for (report, admission) in [
                    (14, 14),
                    (14, 16),
                    (16, 16),
                    (119, 119),
                    (119, 121),
                    (121, 121),
                ] {
                    let (mut apps, mut reactor, a, b) = displays();
                    reactor.handle_event(Event::ApplicationStarting {
                        pid,
                        bundle_id: Some(BUNDLE.into()),
                    });
                    reactor.launches.age(Duration::from_secs(10));
                    if activated {
                        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                    }
                    reactor.launches.age(Duration::from_secs(report - 10));
                    reactor.handle_event(Event::ApplicationStarted {
                        pid: APP,
                        bundle_id: bundle.map(str::to_owned),
                    });
                    reactor.launches.age(Duration::from_secs(admission - report));
                    let shown = first_window(BUNDLE, true, &mut apps, &mut reactor);
                    // Only an unbound, abandoned announcement can precede a fresh Carbon start.
                    let new_start = pid.is_none() && !activated && report > 120;
                    let moves = admission < 15 || new_start;
                    assert_eq!(
                        shown,
                        Some(if moves { a } else { b }),
                        "pid={pid:?} activation={activated} bundle={bundle:?} report={report} admission={admission}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_new_activation_after_expiry_keeps_its_own_display() {
    for bundle in [None, Some(BUNDLE)] {
        let (mut apps, mut reactor, _, b) = displays();
        announce(&mut reactor);
        reactor.launches.age(Duration::from_secs(16));
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.handle_event(Event::ApplicationStarted {
            pid: APP,
            bundle_id: bundle.map(str::to_owned),
        });
        attach(&mut apps, &mut reactor, vec![window(200.)]);
        assert_eq!(shown_on(&reactor, WindowId::new(APP, 1)), Some(b));
    }
}

#[test]
fn post_expiry_activation_is_not_suppressed_by_provisional_carbon() {
    const FINDER: &str = "com.apple.finder";
    // WillLaunch announces only a bundle on B; Carbon arrives at 10 or 16 s with or without a
    // bundle; at 17 s focus is on A. Covers post-expiry windowless activation, no activation,
    // pre-expiry activation, Finder (both Carbon-first and activation-first), and a known window.
    for report in [10, 16] {
        for carbon_bundle in [Some(BUNDLE), None] {
            for attached_before in [true, false] {
                for mode in [
                    "post_expiry",
                    "no_activation",
                    "pre_expiry",
                    "pre_expiry_in_window",
                    "finder",
                    "known_window",
                ] {
                    if matches!(mode, "pre_expiry" | "pre_expiry_in_window") && report > 12 {
                        continue;
                    }
                    let target_bundle = if mode == "finder" { FINDER } else { BUNDLE };
                    let report_bundle = carbon_bundle.map(|_| target_bundle.to_owned());
                    let (mut apps, mut reactor, a, b) = displays();
                    let pid = if mode == "known_window" && !attached_before {
                        // The pid the test window server assigns to off-desktop windows.
                        1234
                    } else {
                        APP
                    };
                    reactor.space_state.command_space = Some(b);
                    reactor.handle_event(Event::ApplicationStarting {
                        pid: None,
                        bundle_id: Some(target_bundle.into()),
                    });
                    reactor.launches.age(Duration::from_secs(report));
                    reactor
                        .handle_event(Event::ApplicationStarted { pid, bundle_id: report_bundle });
                    if attached_before {
                        let initial = if mode == "known_window" {
                            vec![window(1200.)]
                        } else {
                            vec![]
                        };
                        let main = (!initial.is_empty()).then(|| WindowId::new(pid, 1));
                        let mut events = apps.make_app_with_opts(pid, initial, main, false, true);
                        if let Event::ApplicationLaunched { info, .. } = &mut events[0] {
                            info.bundle_id = Some(target_bundle.into());
                        }
                        reactor.handle_events(events);
                    }
                    if matches!(mode, "pre_expiry" | "pre_expiry_in_window") {
                        reactor.launches.age(Duration::from_secs(12 - report));
                        reactor.space_state.command_space = Some(a);
                        reactor.handle_event(Event::ApplicationGloballyActivated(pid));
                        let wait = if mode == "pre_expiry_in_window" { 2 } else { 5 };
                        reactor.launches.age(Duration::from_secs(wait));
                    } else {
                        reactor.launches.age(Duration::from_secs(17 - report));
                        reactor.space_state.command_space = Some(a);
                        if mode != "no_activation" {
                            if mode == "known_window" && !attached_before {
                                crate::sys::window_server::set_space_window_list_for_connection_override(
                                    Some(vec![77]),
                                );
                            }
                            reactor.handle_event(Event::ApplicationGloballyActivated(pid));
                            crate::sys::window_server::set_space_window_list_for_connection_override(
                                None,
                            );
                        }
                    }
                    if !attached_before {
                        let front = reactor.main_window_tracker.is_globally_frontmost(pid);
                        let mut events = apps.make_app_with_opts(pid, vec![], None, front, true);
                        if let Event::ApplicationLaunched { info, .. } = &mut events[0] {
                            info.bundle_id = Some(target_bundle.into());
                        }
                        reactor.handle_events(events);
                    }
                    let next_idx = if mode == "known_window" && attached_before {
                        2
                    } else {
                        1
                    };
                    let opened = WindowId::new(pid, next_idx);
                    // Open on A when verifying that an in-window activation on A still places on B.
                    let win_x = if mode == "pre_expiry_in_window" {
                        200.
                    } else {
                        1200.
                    };
                    reactor.handle_event(Event::WindowCreated(opened, window(win_x), None, None));
                    let expect_a = mode == "post_expiry";
                    assert_eq!(
                        shown_on(&reactor, opened),
                        Some(if expect_a { a } else { b }),
                        "report={report} carbon={carbon_bundle:?} before={attached_before} mode={mode}"
                    );
                    if expect_a {
                        assert_eq!(reactor.raw_command_space(), Some(a));
                        assert_eq!(
                            reactor.focus.pending().map(|intent| (intent.window, intent.space)),
                            Some((opened, Some(a))),
                            "follow on A: report={report} carbon={carbon_bundle:?} before={attached_before}"
                        );
                    }
                }
            }
        }
    }

    // Finder activated after expiry followed by PID-only Carbon must also stay put.
    let (mut apps, mut reactor, a, b) = displays();
    reactor.space_state.command_space = Some(b);
    reactor.handle_event(Event::ApplicationStarting {
        pid: None,
        bundle_id: Some(FINDER.into()),
    });
    reactor.launches.age(Duration::from_secs(16));
    reactor.space_state.command_space = Some(a);
    reactor.handle_event(Event::ApplicationGloballyActivated(APP));
    reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
    assert_eq!(first_window(FINDER, true, &mut apps, &mut reactor), Some(b));
}

#[test]
fn late_identification_matches_known_bundle_across_signal_combinations() {
    // 1. Pre-expiry activation at 10 s must not suppress a post-expiry activation at 17 s before
    // identification, and the post-expiry activation keeps the 1.5 s follow-up window.
    {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        announce(&mut reactor);
        reactor.launches.age(Duration::from_secs(10));
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.launches.age(Duration::from_secs(7));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        assert_eq!(first_window(BUNDLE, false, &mut apps, &mut reactor), Some(a));
        assert_eq!(
            reactor.focus.pending().map(|intent| (intent.window, intent.space)),
            Some((WindowId::new(APP, 1), Some(a)))
        );
        reactor.launches.age(Duration::from_millis(1400));
        let second = open(&mut reactor, 2, window(1200.));
        assert_eq!(shown_on(&reactor, second), Some(a));
        reactor.launches.age(Duration::from_millis(200));
        let third = open(&mut reactor, 3, window(1200.));
        assert_eq!(shown_on(&reactor, third), Some(b));
    }

    // 2. Identical Carbon-at-10s + activation-at-17s events diverge at identification: an
    // unannounced bundle started at Carbon (10 s, still active at 17 s -> stays on B and does not
    // renew at 26 s), while the announced bundle started at 0 s (expired -> moves to A).
    for (bundle, opens_at, expected_a) in [
        (BUNDLE, 17, true),
        ("org.example.other", 17, false),
        ("org.example.other", 26, false),
    ] {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        announce(&mut reactor);
        reactor.launches.age(Duration::from_secs(10));
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        reactor.launches.age(Duration::from_secs(7));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.launches.age(Duration::from_secs(opens_at - 17));
        // Open on A when testing an unannounced app expected on B, so moving to B is observable.
        let win_x = if bundle == "org.example.other" && opens_at == 17 {
            200.
        } else {
            1200.
        };
        attach_as(bundle, &mut apps, &mut reactor, vec![]);
        let opened = open(&mut reactor, 1, window(win_x));
        let expected = if expected_a { a } else { b };
        assert_eq!(
            shown_on(&reactor, opened),
            Some(expected),
            "bundle={bundle} opens_at={opens_at}"
        );
    }

    // 3. Two pending PIDs at once: an unannounced PID identifies first without disturbing the
    // unbound announcement for the second PID.
    {
        let (mut apps, mut reactor, a, b) = displays();
        let other_pid: pid_t = 99;
        reactor.space_state.command_space = Some(b);
        announce(&mut reactor);
        reactor.launches.age(Duration::from_secs(5));
        reactor.handle_event(Event::ApplicationStarted {
            pid: other_pid,
            bundle_id: None,
        });
        reactor.launches.age(Duration::from_secs(5));
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        reactor.launches.age(Duration::from_secs(7));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(other_pid));
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));

        let mut other_events = apps.make_app_with_opts(other_pid, vec![], None, false, true);
        if let Event::ApplicationLaunched { info, .. } = &mut other_events[0] {
            info.bundle_id = Some("org.example.other".into());
        }
        reactor.handle_events(other_events);
        let other_win = WindowId::new(other_pid, 1);
        reactor.handle_event(Event::WindowCreated(other_win, window(200.), None, None));
        assert_eq!(shown_on(&reactor, other_win), Some(b));

        assert_eq!(first_window(BUNDLE, false, &mut apps, &mut reactor), Some(a));
    }

    // 4. Delayed identification past 120 s: Carbon at 119 s correlates with 0 s (so activation at
    // 130 s is post-expiry and still live at 138 s -> moves to A); an unannounced bundle started
    // at 119 s (so activation at 130 s was in-window and expired by 138 s -> stays on B).
    for (bundle, expect_a) in [(BUNDLE, true), ("org.example.other", false)] {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        announce(&mut reactor);
        reactor.launches.age(Duration::from_secs(119));
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        reactor.launches.age(Duration::from_secs(11));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.launches.age(Duration::from_secs(8));
        assert_eq!(
            first_window(bundle, true, &mut apps, &mut reactor),
            Some(if expect_a { a } else { b }),
            "delayed 119s/130s/138s bundle={bundle}"
        );
    }
}

fn attach_pid(
    pid: pid_t,
    bundle: Option<&str>,
    apps: &mut Apps,
    reactor: &mut Reactor,
    windows: Vec<WindowInfo>,
) {
    let main = (!windows.is_empty()).then(|| WindowId::new(pid, 1));
    let front = reactor.main_window_tracker.is_globally_frontmost(pid);
    let mut events = apps.make_app_with_opts(pid, windows, main, front, true);
    if let Event::ApplicationLaunched { info, .. } = &mut events[0] {
        info.bundle_id = bundle.map(str::to_owned);
    }
    reactor.handle_events(events);
}

#[test]
fn reactivated_bundleless_app_honors_both_first_window_and_expiry_clocks() {
    for known in [true, false] {
        for wait in [4, 30] {
            let (mut apps, mut reactor, a, b) = displays();
            attach_pid(APP, known.then_some(BUNDLE), &mut apps, &mut reactor, vec![]);
            reactor.handle_event(Event::ApplicationGloballyActivated(APP));
            let w1 = open(&mut reactor, 1, window(1200.));
            assert_eq!(shown_on(&reactor, w1), Some(a), "w1 known={known} wait={wait}");
            reactor.handle_event(Event::WindowDestroyed(w1));
            reactor.handle_event(Event::ApplicationGloballyActivated(1));
            reactor.launches.age(Duration::from_secs(wait));
            reactor.space_state.command_space = Some(a);
            reactor.handle_event(Event::ApplicationGloballyActivated(APP));
            let w2 = open(&mut reactor, 2, window(1200.));
            assert_eq!(shown_on(&reactor, w2), Some(a), "w2 known={known} wait={wait}");
            reactor.launches.age(Duration::from_secs(4));
            let w3 = open(&mut reactor, 3, window(1200.));
            assert_eq!(shown_on(&reactor, w3), Some(b), "w3 known={known} wait={wait}");
        }

        // Reactivating on B within the 1.5 s follow-up window must not replace A or extend 1.5 s.
        let (mut apps, mut reactor, a, b) = displays();
        attach_pid(APP, known.then_some(BUNDLE), &mut apps, &mut reactor, vec![]);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        let w1 = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w1), Some(a));
        reactor.handle_event(Event::WindowDestroyed(w1));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.launches.age(Duration::from_secs(1));
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.launches.age(Duration::from_millis(200));
        let w2 = open(&mut reactor, 2, window(1200.));
        assert_eq!(shown_on(&reactor, w2), Some(a), "in-window known={known}");
        reactor.launches.age(Duration::from_millis(800));
        let w3 = open(&mut reactor, 3, window(1200.));
        assert_eq!(shown_on(&reactor, w3), Some(b), "post-1.5s known={known}");
    }

    // Same reactivation cycle when a bundle-less app starts via PID-only Carbon first.
    for wait in [4, 30] {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        attach_pid(APP, None, &mut apps, &mut reactor, vec![]);
        let w1 = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w1), Some(a));
        reactor.handle_event(Event::WindowDestroyed(w1));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.launches.age(Duration::from_secs(wait));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        let w2 = open(&mut reactor, 2, window(1200.));
        assert_eq!(shown_on(&reactor, w2), Some(a), "carbon-first w2 wait={wait}");
        reactor.launches.age(Duration::from_secs(4));
        let w3 = open(&mut reactor, 3, window(1200.));
        assert_eq!(shown_on(&reactor, w3), Some(b), "carbon-first w3 wait={wait}");
    }
}

#[test]
fn registration_without_bundle_preserves_unbound_announcement_for_carbon() {
    for early in [false, true] {
        for has_bundle in [true, false] {
            let (mut apps, mut reactor, a, b) = displays();
            announce(&mut reactor);
            reactor.space_state.command_space = Some(b);
            reactor.handle_event(Event::ApplicationGloballyActivated(APP));
            if early {
                attach_pid(
                    APP,
                    has_bundle.then_some(BUNDLE),
                    &mut apps,
                    &mut reactor,
                    vec![],
                );
            }
            start(&mut reactor);
            if !early {
                attach_pid(
                    APP,
                    has_bundle.then_some(BUNDLE),
                    &mut apps,
                    &mut reactor,
                    vec![],
                );
            }
            let w1 = open(&mut reactor, 1, window(1200.));
            assert_eq!(
                shown_on(&reactor, w1),
                Some(a),
                "early={early} has_bundle={has_bundle}"
            );
            assert_eq!(reactor.raw_command_space(), Some(a));
            assert_eq!(
                reactor.focus.pending().map(|intent| (intent.window, intent.space)),
                Some((w1, Some(a))),
                "follow early={early} has_bundle={has_bundle}"
            );
        }
    }

    // Delayed Carbon at 16 s or 121 s after early bundle-less registration must not renew expiry.
    for delay in [16, 121] {
        let (mut apps, mut reactor, _, b) = displays();
        announce(&mut reactor);
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        attach_pid(APP, None, &mut apps, &mut reactor, vec![]);
        reactor.launches.age(Duration::from_secs(delay));
        start(&mut reactor);
        let w1 = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w1), Some(b), "delayed carbon {delay}s");
    }
}

#[test]
fn second_start_replaces_earlier_claim_across_all_identification_orders() {
    #[derive(Clone, Copy, Debug)]
    enum Variant {
        Direct,
        PendingActivation,
        PidOnly,
        Announced,
        DifferentBundle,
        MereActivationAttached,
        MereActivationUnattached,
    }

    let next: pid_t = 99;
    for variant in [
        Variant::Direct,
        Variant::PendingActivation,
        Variant::PidOnly,
        Variant::Announced,
        Variant::DifferentBundle,
        Variant::MereActivationAttached,
        Variant::MereActivationUnattached,
    ] {
        let (mut apps, mut reactor, a, b) = displays();
        start(&mut reactor);
        attach(&mut apps, &mut reactor, vec![]);
        reactor.space_state.command_space = Some(b);
        let next_bundle = if matches!(variant, Variant::DifferentBundle) {
            "org.other"
        } else {
            BUNDLE
        };
        match variant {
            Variant::Announced => {
                announce(&mut reactor);
                reactor.handle_event(Event::ApplicationStarted {
                    pid: next,
                    bundle_id: Some(next_bundle.into()),
                });
                attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
            }
            Variant::PendingActivation => {
                reactor.handle_event(Event::ApplicationGloballyActivated(next));
                reactor.handle_event(Event::ApplicationStarted {
                    pid: next,
                    bundle_id: Some(next_bundle.into()),
                });
                attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
            }
            Variant::PidOnly => {
                reactor.handle_event(Event::ApplicationStarted { pid: next, bundle_id: None });
                attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
            }
            Variant::Direct | Variant::DifferentBundle => {
                reactor.handle_event(Event::ApplicationStarted {
                    pid: next,
                    bundle_id: Some(next_bundle.into()),
                });
                attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
            }
            Variant::MereActivationAttached => {
                attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
                reactor.handle_event(Event::ApplicationGloballyActivated(next));
            }
            Variant::MereActivationUnattached => {
                reactor.handle_event(Event::ApplicationGloballyActivated(next));
                attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
            }
        }
        let w1 = open(&mut reactor, 1, window(1200.));
        let keeps_a = matches!(
            variant,
            Variant::DifferentBundle
                | Variant::MereActivationAttached
                | Variant::MereActivationUnattached
        );
        assert_eq!(
            shown_on(&reactor, w1),
            Some(if keeps_a { a } else { b }),
            "variant={variant:?}"
        );
    }

    // An older unidentified start identifying after a newer start must not kill the newer start.
    {
        let (mut apps, mut reactor, _, b) = displays();
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let w_old = open(&mut reactor, 1, window(1200.));
        assert_eq!(
            shown_on(&reactor, w_old),
            Some(b),
            "superseded older pid stays put"
        );
        let w_new = WindowId::new(next, 1);
        reactor.handle_event(Event::WindowCreated(w_new, window(200.), None, None));
        assert_eq!(
            shown_on(&reactor, w_new),
            Some(b),
            "newer pid keeps its display B"
        );
    }

    // A stale Carbon report for a superseded unreported PID must not renew or kill the newer start.
    {
        let (mut apps, mut reactor, _, b) = displays();
        reactor.handle_event(Event::ApplicationStarting {
            pid: Some(APP),
            bundle_id: Some(BUNDLE.into()),
        });
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        start(&mut reactor);
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let w_old = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w_old), Some(b));
        let w_new = WindowId::new(next, 1);
        reactor.handle_event(Event::WindowCreated(w_new, window(200.), None, None));
        assert_eq!(shown_on(&reactor, w_new), Some(b));
    }

    // Independent post-expiry activation of an older unidentified PID after a newer start still
    // keeps its own post-expiry activation display once identified.
    {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        reactor.launches.age(Duration::from_secs(1));
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        reactor.launches.age(Duration::from_secs(16));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let w_old = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w_old), Some(a));
    }
}

#[test]
fn earlier_process_registration_does_not_consume_later_bundle_announcement() {
    let next: pid_t = 99;
    // Paired orders across both bundle variants and both registration orders, plus a 16 s delay
    // and PID-only Carbon for the second instance.
    for known in [true, false] {
        for first_attaches_early in [true, false] {
            for (delay_ms, next_carbon_known) in [(300, true), (300, false), (16_000, true)] {
                let (mut apps, mut reactor, a, b) = displays();
                reactor.space_state.command_space = Some(b);
                reactor.handle_event(Event::ApplicationStarted {
                    pid: APP,
                    bundle_id: known.then(|| BUNDLE.into()),
                });
                if first_attaches_early {
                    attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                }
                reactor.launches.age(Duration::from_millis(delay_ms));
                reactor.space_state.command_space = Some(a);
                announce(&mut reactor);
                // An unrelated start forces drop_old before the earlier process attaches.
                reactor.handle_event(Event::ApplicationStarted {
                    pid: 77,
                    bundle_id: Some("org.unrelated".into()),
                });
                reactor.space_state.command_space = Some(b);
                if !first_attaches_early {
                    attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                }
                let first = open(&mut reactor, 1, window(1200.));
                assert_eq!(
                    shown_on(&reactor, first),
                    Some(b),
                    "first pid must not steal later announcement: known={known} early={first_attaches_early} delay={delay_ms} next_known={next_carbon_known}"
                );

                reactor.handle_event(Event::ApplicationStarted {
                    pid: next,
                    bundle_id: next_carbon_known.then(|| BUNDLE.into()),
                });
                attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                let second = WindowId::new(next, 1);
                reactor.handle_event(Event::WindowCreated(second, window(1200.), None, None));
                assert_eq!(
                    shown_on(&reactor, second),
                    Some(a),
                    "second pid must receive A: known={known} early={first_attaches_early} delay={delay_ms} next_known={next_carbon_known}"
                );
            }
        }
    }

    // An earlier unattached activation must also not steal a later bundle-only announcement.
    {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.launches.age(Duration::from_millis(300));
        reactor.space_state.command_space = Some(a);
        announce(&mut reactor);
        reactor.space_state.command_space = Some(b);
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let first = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, first), Some(b));

        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let second = WindowId::new(next, 1);
        reactor.handle_event(Event::WindowCreated(second, window(1200.), None, None));
        assert_eq!(shown_on(&reactor, second), Some(a));
    }
}

#[test]
fn late_second_start_preserves_newer_activation_and_retires_older_claim() {
    let next: pid_t = 99;
    // 1. Independent post-expiry activation 300 ms AFTER a second instance starts must survive
    // even when that second instance identifies later.
    for known in [true, false] {
        for early in [true, false] {
            let (mut apps, mut reactor, a, b) = displays();
            reactor.space_state.command_space = Some(b);
            start(&mut reactor);
            attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
            reactor.launches.age(Duration::from_secs(16));
            reactor.handle_event(Event::ApplicationStarted {
                pid: next,
                bundle_id: known.then(|| BUNDLE.into()),
            });
            if early {
                attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
            }
            reactor.launches.age(Duration::from_millis(300));
            reactor.space_state.command_space = Some(a);
            reactor.handle_event(Event::ApplicationGloballyActivated(APP));
            if !early {
                attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
            }
            let w1 = open(&mut reactor, 1, window(1200.));
            assert_eq!(
                shown_on(&reactor, w1),
                Some(a),
                "newer activation survives: known={known} early={early}"
            );
            assert_eq!(reactor.raw_command_space(), Some(a));
            assert_eq!(
                reactor.focus.pending().map(|intent| (intent.window, intent.space)),
                Some((w1, Some(a))),
                "follow on A: known={known} early={early}"
            );
        }
    }

    // 2. Paired control: a genuinely EARLIER activation (300 ms before the second instance starts)
    // must be retired once the newer start identifies, regardless of bundle/registration timing.
    for known in [true, false] {
        for early in [true, false] {
            for first_attached_early in [true, false] {
                let (mut apps, mut reactor, a, b) = displays();
                if first_attached_early {
                    attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                }
                reactor.space_state.command_space = Some(a);
                reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                reactor.launches.age(Duration::from_millis(300));
                reactor.space_state.command_space = Some(b);
                reactor.handle_event(Event::ApplicationStarted {
                    pid: next,
                    bundle_id: known.then(|| BUNDLE.into()),
                });
                if early {
                    attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                }
                if !first_attached_early {
                    attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                }
                if !early {
                    attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                }
                let w1 = open(&mut reactor, 1, window(1200.));
                assert_eq!(
                    shown_on(&reactor, w1),
                    Some(b),
                    "older activation retired: known={known} early={early} first_attached_early={first_attached_early}"
                );
            }
        }
    }
}

#[test]
fn a_late_report_gives_a_start_no_new_time() {
    for (case, placed) in [
        ("announced", false),
        ("announced with its process", false),
        ("in front first", false),
        ("a second start", true),
        ("not announced, long after one that failed", true),
    ] {
        let (mut apps, mut reactor, a, b) = displays();
        match case {
            "announced with its process" => reactor.handle_event(Event::ApplicationStarting {
                pid: Some(APP),
                bundle_id: Some(BUNDLE.into()),
            }),
            "in front first" => reactor.handle_event(Event::ApplicationGloballyActivated(APP)),
            _ => announce(&mut reactor),
        }
        let failed = case.starts_with("not announced");
        reactor.launches.age(Duration::from_secs(if failed { 121 } else { 16 }));
        if case == "a second start" {
            start(&mut reactor);
            announce(&mut reactor);
        }
        start(&mut reactor);
        let shown = first_window(BUNDLE, false, &mut apps, &mut reactor);
        assert_eq!(shown, Some(if placed { a } else { b }), "{case}");
    }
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
    for case in ["ordinary", "rule", "drag", "not a standard window"] {
        let mut settings = crate::common::config::VirtualWorkspaceSettings::default();
        if case == "rule" {
            settings.app_rules = vec![crate::common::config::AppWorkspaceRule {
                app_id: Some(BUNDLE.into()),
                workspace: Some(WorkspaceSelector::Index(0)),
                ..Default::default()
            }];
        }
        let (mut apps, mut reactor, a, b) = displays_with(settings);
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
        assert_eq!(
            shown_on(&reactor, window) == Some(a),
            case == "ordinary",
            "{case}"
        );
    }
}

#[test]
fn a_window_restored_from_a_saved_layout_stays_on_its_display() {
    for saved in [false, true] {
        let (mut apps, mut reactor, a, b) = displays();
        let mut info = window(1200.);
        info.bundle_id = Some(BUNDLE.into());
        attach(&mut apps, &mut reactor, vec![info.clone()]);
        apps.simulate_until_quiet(&mut reactor);
        let first = WindowId::new(APP, 1);
        assert_eq!(shown_on(&reactor, first), Some(b));
        info.frame = reactor.windows.window(first).unwrap().frame_monotonic;
        let layout = reactor.layout_manager.layout_engine.serialize_to_string(&reactor.windows);

        let mut reactor = if saved {
            let mut engine =
                crate::layout_engine::LayoutEngine::deserialize_from_str(&layout).unwrap();
            engine.finish_loading(&Default::default(), &Default::default()).unwrap();
            Reactor::new_for_test(engine)
        } else {
            test_reactor()
        };
        let screens = vec![shared_left(), shared_right()];
        reactor.handle_event(space_state_event(screens, vec![Some(a), Some(b)]));
        let mut apps = Apps::new();
        start(&mut reactor);
        attach(&mut apps, &mut reactor, vec![info]);
        let expected = if saved { b } else { a };
        assert_eq!(shown_on(&reactor, first), Some(expected), "saved: {saved}");
    }
}

#[test]
fn a_window_takes_the_focus_only_if_the_latest_evidence_has_its_app_in_front() {
    for (case, focused) in [
        ("nothing since", true),
        ("an older window server sample", true),
        ("the app's own word", false),
        ("a newer window server sample", false),
    ] {
        let (mut apps, mut reactor, a, _) = displays();
        start(&mut reactor);
        attach(&mut apps, &mut reactor, vec![]);
        let before = Instant::now();
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        // The notification that another app is in front comes last, and is still missing.
        let other = WindowId::new(1, 1);
        let sample = |at| Event::WindowServerFocusChanged(other, a, Some(at));
        match case {
            "an older window server sample" => reactor.handle_event(sample(before)),
            "the app's own word" => reactor.handle_event(Event::ApplicationDeactivated(APP)),
            "a newer window server sample" => reactor.handle_event(sample(Instant::now())),
            _ => {}
        }
        let window = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, window), Some(a), "{case}");
        let asked = reactor.focus.pending().is_some_and(|intent| intent.window == window);
        assert_eq!(asked, focused, "{case}");
    }
}

#[test]
fn attachment_checks_focus_again_before_moving_the_first_window() {
    for front in [true, false] {
        let (mut apps, mut reactor, a, b) = displays();
        start(&mut reactor);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.space_state.command_space = Some(b);
        reactor.handle_events(apps.make_app_with_opts(APP, vec![], None, front, true));
        let first = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, first), Some(a));
        assert_eq!(
            reactor.focus.pending().is_some_and(|intent| intent.window == first),
            front
        );
    }
}

#[test]
fn deactivation_outweighs_a_native_query_already_in_flight() {
    for other_key in [true, false] {
        for global in [true, false] {
            let (mut apps, mut reactor, a, b) = displays();
            start(&mut reactor);
            attach(&mut apps, &mut reactor, vec![]);
            reactor.handle_event(Event::ApplicationGloballyActivated(APP));
            let tracker = &mut reactor.main_window_tracker;
            if other_key {
                let _ = tracker.handle_event(&Event::WindowServerFocusChanged(
                    WindowId::new(1, 1),
                    a,
                    Some(Instant::now()),
                ));
            }
            let at = Instant::now();
            let first = WindowId::new(APP, 1);
            let _ = tracker.handle_event(&if global {
                Event::ApplicationGloballyDeactivated(APP)
            } else {
                Event::ApplicationDeactivated(APP)
            });
            let _ = tracker.handle_event(&Event::WindowServerFocusChanged(first, b, Some(at)));
            reactor.space_state.command_space = Some(b);
            open(&mut reactor, 1, window(1200.));
            assert_eq!(shown_on(&reactor, first), Some(a));
            assert!(!reactor.focus.pending().is_some_and(|intent| intent.window == first));
        }
    }
}

#[test]
fn background_evidence_for_a_third_app_does_not_hide_a_focus_change() {
    let (mut apps, mut reactor, a, _) = displays();
    start(&mut reactor);
    attach(&mut apps, &mut reactor, vec![]);
    reactor.handle_event(Event::ApplicationGloballyActivated(APP));
    let at = Instant::now();
    reactor.handle_events(apps.make_app_with_opts(99, vec![], None, false, true));
    reactor.handle_event(Event::WindowServerFocusChanged(WindowId::new(1, 1), a, Some(at)));
    let first = open(&mut reactor, 1, window(1200.));
    assert_eq!(shown_on(&reactor, first), Some(a));
    assert!(!reactor.focus.pending().is_some_and(|intent| intent.window == first));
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
    let (mut apps, mut reactor, _, b) = displays();
    // The snapshot has no Space for it, and names the other display's instead.
    reactor.space_state.screens[0].space = None;
    reactor.space_state.command_space = Some(b);
    crate::sys::screen::TEST_ACTIVE_DISPLAY
        .with(|display| display.replace(Some("test-display-0".into())));
    start(&mut reactor);
    attach(&mut apps, &mut reactor, vec![window(1200.)]);
    crate::sys::screen::TEST_ACTIVE_DISPLAY.with(|display| display.take());
    assert_eq!(shown_on(&reactor, WindowId::new(APP, 1)), Some(b));
}

/// `count` displays from left to right, listed in another order.
fn row(count: usize) -> Reactor {
    crate::sys::screen::TEST_ACTIVE_DISPLAY.with(|display| display.take());
    let mut reactor = test_reactor();
    let spaces: Vec<_> = (1..=count as u64).map(SpaceId::new).collect();
    let frames = spaces.iter().map(|space| {
        let x = 1000. * (space.get() - 1) as f64;
        CGRect::new(CGPoint::new(x, 0.), CGSize::new(1000., 900.))
    });
    reactor.handle_event(space_state_event(
        frames.collect(),
        spaces.iter().copied().map(Some).collect(),
    ));
    reactor.space_state.screens.reverse();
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

/// The points the pointer was sent to since the last call.
fn warps(input_rx: &mut input::Receiver) -> Vec<CGPoint> {
    std::iter::from_fn(|| input_rx.try_recv().ok())
        .filter_map(|(_, request)| match request {
            input::Request::Warp(point, _) => Some(point),
            _ => None,
        })
        .collect()
}

#[test]
fn only_the_pointer_goes_to_a_next_display_without_tiling() {
    let mut reactor = row(3);
    reactor.active_spaces.remove(&SpaceId::new(2));
    let (input_tx, mut input_rx) = actor::channel();
    reactor.channels.input_tx = Some(input_tx);
    reactor.handle_event(Event::Command(Command::Reactor(
        ReactorCommand::MoveMouseToDisplay(DisplaySelector::Next),
    )));
    assert!(matches!(warps(&mut input_rx)[..], [point] if point.x == 1500.));
    assert_eq!(reactor.raw_command_space(), Some(SpaceId::new(1)));
    reactor.handle_event(focus_display_command(DisplaySelector::Next));
    assert!(matches!(warps(&mut input_rx)[..], [point] if point.x == 2500.));
    assert_eq!(reactor.raw_command_space(), Some(SpaceId::new(3)));
}

#[test]
fn next_moves_a_window_from_its_own_display_and_a_workspace_from_the_focused_one() {
    let (mut apps, mut reactor, a, b) = displays();
    let window = WindowId::new(1, 1);
    for expected in [b, a] {
        // The window's own display counts, not this one.
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::Command(Command::Reactor(
            ReactorCommand::MoveWindowToDisplay {
                selector: DisplaySelector::Next,
                window_id: None,
                follow: false,
            },
        )));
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
fn next_moves_no_workspace_from_behind_a_full_screen_app() {
    for wrap_around in [false, true] {
        for full_screen in [false, true] {
            let (mut apps, mut reactor, a, b) = displays();
            let right = shared_right();
            let third = CGRect::new(
                CGPoint::new(right.origin.x + right.size.width, right.origin.y),
                right.size,
            );
            reactor.handle_event(space_state_event(vec![shared_left(), right, third], vec![
                Some(a),
                Some(b),
                None,
            ]));
            apps.simulate_until_quiet(&mut reactor);
            reactor.space_state.command_space = Some(a);
            crate::sys::screen::TEST_ACTIVE_DISPLAY
                .with(|display| display.replace(full_screen.then(|| "test-display-2".into())));
            reactor.handle_event(Event::Command(Command::Reactor(
                ReactorCommand::MoveWorkspaceToDisplay {
                    selector: DisplaySelector::Next,
                    wrap_around,
                },
            )));
            crate::sys::screen::TEST_ACTIVE_DISPLAY.with(|display| display.take());
            let expected = if full_screen { a } else { b };
            assert_eq!(
                shown_on(&reactor, WindowId::new(1, 1)),
                Some(expected),
                "full screen: {full_screen}, wrap around: {wrap_around}"
            );
        }
    }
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
        let warps = warps(&mut input_rx);
        assert_eq!(warps.len(), usize::from(mouse_follows), "{warps:?}");
        assert!(warps.iter().all(|&point| shared_right().contains(point)));
        apps.simulate_until_quiet(&mut reactor);
        assert_eq!(reactor.main_window(), Some(window));
    }
}
