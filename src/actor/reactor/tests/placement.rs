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
    attach_pid(APP, Some(bundle), apps, reactor, windows);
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
                        attach_pid(pid, Some(target_bundle), &mut apps, &mut reactor, initial);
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
                        attach_pid(pid, Some(target_bundle), &mut apps, &mut reactor, vec![]);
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

        attach_pid(
            other_pid,
            Some("org.example.other"),
            &mut apps,
            &mut reactor,
            vec![],
        );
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
        if matches!(variant, Variant::Announced) {
            announce(&mut reactor);
        }
        if matches!(
            variant,
            Variant::PendingActivation | Variant::MereActivationUnattached
        ) {
            reactor.handle_event(Event::ApplicationGloballyActivated(next));
        }
        if !matches!(
            variant,
            Variant::MereActivationAttached | Variant::MereActivationUnattached
        ) {
            let bundle_id = (!matches!(variant, Variant::PidOnly)).then(|| next_bundle.into());
            reactor.handle_event(Event::ApplicationStarted { pid: next, bundle_id });
        }
        attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
        if matches!(variant, Variant::MereActivationAttached) {
            reactor.handle_event(Event::ApplicationGloballyActivated(next));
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
                // An unrelated start forces pruning before the earlier process attaches.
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
fn old_unattached_process_retried_on_activation_does_not_steal_new_launch() {
    let next: pid_t = 99;
    // 1. An unattached Carbon-reported process retried on activation must never claim
    // a later bundle-only announcement, even past the 120 s abandoned-announcement bound.
    for wait in [16, 119, 121, 300] {
        for known in [true, false] {
            let (mut apps, mut reactor, a, b) = displays();
            reactor.space_state.command_space = Some(b);
            reactor.handle_event(Event::ApplicationStarted {
                pid: APP,
                bundle_id: known.then(|| BUNDLE.into()),
            });
            reactor.launches.age(Duration::from_secs(wait));
            reactor.space_state.command_space = Some(a);
            announce(&mut reactor);
            reactor.space_state.command_space = Some(b);
            reactor.handle_event(Event::ApplicationGloballyActivated(APP));
            attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
            let first = open(&mut reactor, 1, window(1200.));
            assert_eq!(
                shown_on(&reactor, first),
                Some(b),
                "old pid must stay on B: wait={wait} known={known}"
            );
            assert_eq!(
                reactor.raw_command_space(),
                Some(b),
                "focus must stay on B: wait={wait} known={known}"
            );

            reactor.space_state.command_space = Some(b);
            reactor.handle_event(Event::ApplicationStarted {
                pid: next,
                bundle_id: Some(BUNDLE.into()),
            });
            attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
            let second = WindowId::new(next, 1);
            reactor.handle_event(Event::WindowCreated(second, window(1200.), None, None));
            assert_eq!(
                shown_on(&reactor, second),
                Some(a),
                "new pid must claim A: wait={wait} known={known}"
            );
            assert_eq!(
                reactor.raw_command_space(),
                Some(b),
                "background new pid must not steal focus: wait={wait} known={known}"
            );
            assert!(
                reactor.focus.pending().is_none(),
                "background new pid must not follow: wait={wait} known={known}"
            );
        }
    }

    // 2. Paired control: if the old unattached process activates on A itself at 300 s, its own
    // activation moves its window to A while leaving the newer bundle-only announcement intact
    // for the new instance.
    {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        reactor.launches.age(Duration::from_secs(300));
        reactor.space_state.command_space = Some(a);
        announce(&mut reactor);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let first = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, first), Some(a));

        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let second = WindowId::new(next, 1);
        reactor.handle_event(Event::WindowCreated(second, window(1200.), None, None));
        assert_eq!(shown_on(&reactor, second), Some(a));
    }

    // 3. Paired control: after process exit (ApplicationThreadTerminated), the same PID can
    // legitimately claim a new announcement.
    {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        start(&mut reactor);
        reactor.launches.age(Duration::from_secs(300));
        reactor.handle_event(Event::ApplicationThreadTerminated(APP));
        reactor.space_state.command_space = Some(a);
        announce(&mut reactor);
        reactor.space_state.command_space = Some(b);
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let reused = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, reused), Some(a));
    }
}

#[test]
fn activation_after_overlapping_start_matches_same_and_different_bundle_rules() {
    let next: pid_t = 99;
    let other_pid: pid_t = 55;
    // Covers overlapping starts across age, bundle-known, attach order, foreground, and open delay,
    // plus paired different-bundle controls proving the original 15 s deadline holds for unrelated apps.
    for same_bundle in [true, false] {
        let next_bundle = if same_bundle {
            BUNDLE
        } else {
            "org.example.other"
        };
        for age in [3, 14, 16] {
            for (known, early) in [(true, true), (true, false), (false, true), (false, false)] {
                for front in [false, true] {
                    for delay in [2, 16] {
                        let (mut apps, mut reactor, a, b) = displays();
                        reactor.space_state.command_space = Some(b);
                        start(&mut reactor);
                        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                        reactor.launches.age(Duration::from_secs(age));
                        reactor.handle_event(Event::ApplicationStarted {
                            pid: next,
                            bundle_id: known.then(|| next_bundle.into()),
                        });
                        if early {
                            attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
                        }
                        reactor.launches.age(Duration::from_millis(300));
                        reactor.space_state.command_space = Some(a);
                        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                        if !early {
                            attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
                        }
                        if !front {
                            reactor.space_state.command_space = Some(b);
                            reactor.handle_event(Event::ApplicationGloballyActivated(other_pid));
                        }
                        reactor.launches.age(Duration::from_secs(delay));
                        let w1 = open(&mut reactor, 1, window(1200.));

                        let activation_took_effect = same_bundle || age > 15;
                        let moves_to_a = activation_took_effect && delay < 15;
                        let expected_space = if moves_to_a { a } else { b };
                        assert_eq!(
                            shown_on(&reactor, w1),
                            Some(expected_space),
                            "same={same_bundle} age={age} known={known} early={early} front={front} delay={delay}"
                        );
                        if moves_to_a && front {
                            assert_eq!(
                                reactor.raw_command_space(),
                                Some(a),
                                "follow space: same={same_bundle} age={age} known={known} early={early} delay={delay}"
                            );
                            assert_eq!(
                                reactor.focus.pending().map(|intent| (intent.window, intent.space)),
                                Some((w1, Some(a))),
                                "follow window: same={same_bundle} age={age} known={known} early={early} delay={delay}"
                            );
                        } else {
                            assert!(
                                reactor.focus.pending().is_none(),
                                "no follow: same={same_bundle} age={age} known={known} early={early} front={front} delay={delay}"
                            );
                        }
                    }
                }
            }
        }
    }

    // Paired fast-exit control: if the superseding process identifies and exits before the older
    // process opens its window, the superseded launch must still preserve the later activation.
    {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        start(&mut reactor);
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        reactor.launches.age(Duration::from_secs(3));
        reactor.handle_event(Event::ApplicationStarted { pid: next, bundle_id: None });
        reactor.launches.age(Duration::from_millis(300));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        reactor.handle_event(Event::ApplicationThreadTerminated(next));
        reactor.launches.age(Duration::from_secs(1));
        let w1 = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w1), Some(a));
    }
}

#[test]
fn superseding_process_exit_or_retirement_before_first_identity_still_replaces_claim() {
    let next: pid_t = 99;
    let third: pid_t = 100;
    let other_pid: pid_t = 55;
    for with_announce in [false, true] {
        for known in [true, false] {
            for mode in ["exit", "keep", "retire"] {
                let (mut apps, mut reactor, a, b) = displays();
                reactor.space_state.command_space = Some(b);
                if with_announce {
                    announce(&mut reactor);
                }
                reactor.space_state.command_space = Some(a);
                reactor.handle_event(Event::ApplicationStarted {
                    pid: APP,
                    bundle_id: known.then(|| BUNDLE.into()),
                });
                reactor.space_state.command_space = Some(b);
                reactor.handle_event(Event::ApplicationStarted {
                    pid: next,
                    bundle_id: Some(BUNDLE.into()),
                });
                attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                if mode == "exit" {
                    reactor.handle_event(Event::ApplicationThreadTerminated(next));
                } else if mode == "retire" {
                    let w_next = WindowId::new(next, 1);
                    reactor.handle_event(Event::WindowCreated(w_next, window(1200.), None, None));
                    reactor.launches.age(Duration::from_secs(2));
                    // Force cleanup while the older process is still unidentified.
                    reactor.handle_event(Event::ApplicationStarted {
                        pid: other_pid,
                        bundle_id: Some("org.example.unrelated".into()),
                    });
                }
                attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                let w1 = open(&mut reactor, 1, window(1200.));
                assert_eq!(
                    shown_on(&reactor, w1),
                    Some(b),
                    "announce={with_announce} known={known} mode={mode}"
                );
            }
        }
    }

    // Paired control: if the older unidentified process turns out to be a different bundle after
    // the superseding process exits, the older process keeps its own display A and a third
    // same-bundle process cannot re-claim the exited process's announcement on B.
    {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        announce(&mut reactor);
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        reactor.handle_event(Event::ApplicationThreadTerminated(next));
        attach_pid(APP, Some("org.example.other"), &mut apps, &mut reactor, vec![]);
        let w1 = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w1), Some(a));

        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationStarted {
            pid: third,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(third, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let w3 = WindowId::new(third, 1);
        reactor.handle_event(Event::WindowCreated(w3, window(1200.), None, None));
        assert_eq!(shown_on(&reactor, w3), Some(a));
    }

    // Paired control: an activation of the older process AFTER the superseding process exits still
    // takes effect once the older process identifies as the same bundle.
    {
        let (mut apps, mut reactor, a, b) = displays();
        reactor.space_state.command_space = Some(b);
        announce(&mut reactor);
        reactor.handle_event(Event::ApplicationStarted { pid: APP, bundle_id: None });
        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        reactor.handle_event(Event::ApplicationThreadTerminated(next));
        reactor.launches.age(Duration::from_millis(300));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let w1 = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w1), Some(a));
    }
}

#[test]
fn delayed_identification_across_original_expiry_preserves_superseded_activation() {
    let next: pid_t = 99;
    let other_pid: pid_t = 55;
    let gc_pid: pid_t = 77;
    for known in [false, true] {
        for same in [false, true] {
            for wait_ms in [100, 2_000, 16_000] {
                for front in [true, false] {
                    for intervening_gc in [false, true] {
                        let (mut apps, mut reactor, a, b) = displays();
                        reactor.space_state.command_space = Some(b);
                        start(&mut reactor);
                        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                        reactor.launches.age(Duration::from_secs(14));
                        let next_bundle = if same { BUNDLE } else { "org.example.other" };
                        reactor.handle_event(Event::ApplicationStarted {
                            pid: next,
                            bundle_id: known.then(|| next_bundle.into()),
                        });
                        reactor.launches.age(Duration::from_millis(300));
                        reactor.space_state.command_space = Some(a);
                        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                        if intervening_gc {
                            reactor.launches.age(Duration::from_millis(wait_ms / 2));
                            // An unrelated start runs cleanup across the original 15 s boundary
                            // before the second instance identifies.
                            reactor.handle_event(Event::ApplicationStarted {
                                pid: gc_pid,
                                bundle_id: Some("org.example.unrelated".into()),
                            });
                            reactor.launches.age(Duration::from_millis(wait_ms - wait_ms / 2));
                        } else {
                            reactor.launches.age(Duration::from_millis(wait_ms));
                        }
                        attach_pid(next, Some(next_bundle), &mut apps, &mut reactor, vec![]);
                        if !front {
                            reactor.space_state.command_space = Some(b);
                            reactor.handle_event(Event::ApplicationGloballyActivated(other_pid));
                        }
                        let w1 = open(&mut reactor, 1, window(1200.));
                        let should_move = same && wait_ms < 15_000;
                        let expected_space = if should_move { a } else { b };
                        assert_eq!(
                            shown_on(&reactor, w1),
                            Some(expected_space),
                            "known={known} same={same} wait_ms={wait_ms} front={front} gc={intervening_gc}"
                        );
                        if should_move && front {
                            assert_eq!(
                                reactor.raw_command_space(),
                                Some(a),
                                "follow space: known={known} same={same} wait_ms={wait_ms} gc={intervening_gc}"
                            );
                            assert_eq!(
                                reactor.focus.pending().map(|intent| (intent.window, intent.space)),
                                Some((w1, Some(a))),
                                "follow window: known={known} same={same} wait_ms={wait_ms} gc={intervening_gc}"
                            );
                        } else {
                            assert!(
                                reactor.focus.pending().is_none(),
                                "no follow: known={known} same={same} wait_ms={wait_ms} front={front} gc={intervening_gc}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn launch_tracking_matches_executable_event_order_model() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Disp {
        A,
        B,
    }
    #[derive(Clone, Copy)]
    enum Step {
        AgeMs(u64),
        WillLaunchBundle(&'static str, Disp),
        WillLaunchPid(pid_t, Option<&'static str>, Disp),
        Carbon(pid_t, Option<&'static str>, Disp),
        Activate(pid_t, Disp),
        Identify(pid_t, &'static str),
        Exit(pid_t),
        OpenWindow(pid_t, u32),
        CloseWindow(pid_t, u32),
    }

    #[derive(Clone)]
    struct OracleWin {
        disp: Disp,
        since_ms: u64,
        first_ms: Option<u64>,
        from_activation: bool,
    }
    impl OracleWin {
        fn current(&self, now_ms: u64) -> bool {
            match self.first_ms {
                Some(first) => now_ms - first <= 1_500,
                None => now_ms - self.since_ms <= 15_000,
            }
        }
    }
    #[derive(Default, Clone)]
    struct OracleProc {
        first_seen: Option<usize>,
        last_report: Option<usize>,
        started: bool,
        window: Option<OracleWin>,
    }

    // Minimal upfront-bundle spec simulator: every PID's bundle is known from t = 0, so late
    // identification must match this single-pass chronological evaluation.
    fn run_oracle(
        steps: &[Step],
        true_bundles: &[(pid_t, &'static str)],
    ) -> Vec<(pid_t, u32, Disp, bool)> {
        let bundle_of = |pid: pid_t| -> Option<&'static str> {
            true_bundles.iter().find(|&&(p, _)| p == pid).map(|&(_, b)| b)
        };
        let mut now_ms = 0u64;
        let mut unbound: std::collections::HashMap<&'static str, (usize, u64, Disp)> =
            std::collections::HashMap::new();
        let mut procs: std::collections::HashMap<pid_t, OracleProc> =
            std::collections::HashMap::new();
        let mut windows_count: std::collections::HashMap<pid_t, usize> =
            std::collections::HashMap::new();
        let mut front_pid: Option<pid_t> = None;
        let mut out = Vec::new();
        let supersede = |procs: &mut std::collections::HashMap<pid_t, OracleProc>,
                         exclude: Option<pid_t>,
                         bundle: &'static str| {
            for (&p, st) in procs.iter_mut() {
                if Some(p) != exclude && bundle_of(p) == Some(bundle) {
                    st.window = None;
                }
            }
        };

        for (idx, &step) in steps.iter().enumerate() {
            match step {
                Step::AgeMs(ms) => now_ms += ms,
                Step::WillLaunchBundle(b, d) => {
                    unbound.insert(b, (idx, now_ms, d));
                    supersede(&mut procs, None, b);
                }
                Step::WillLaunchPid(pid, _, d) => {
                    if let Some(b) = bundle_of(pid) {
                        unbound.remove(b);
                        supersede(&mut procs, Some(pid), b);
                    }
                    let st = procs.entry(pid).or_default();
                    st.first_seen.get_or_insert(idx);
                    st.started = true;
                    st.last_report = None;
                    st.window = Some(OracleWin {
                        disp: d,
                        since_ms: now_ms,
                        first_ms: None,
                        from_activation: false,
                    });
                }
                Step::Carbon(pid, _, d) => {
                    let b = bundle_of(pid);
                    let prior = procs.get(&pid).cloned();
                    let bound = b.and_then(|b| {
                        let &(a_idx, a_ms, a_d) = unbound.get(b)?;
                        let brand_new = prior.as_ref().is_none_or(|st| {
                            st.first_seen.is_none_or(|s| s > a_idx) && !st.started
                        });
                        let reused = prior
                            .as_ref()
                            .is_some_and(|st| st.last_report.is_some_and(|r| r < a_idx));
                        if brand_new || reused {
                            unbound.remove(b);
                            (now_ms - a_ms <= 120_000).then_some((a_ms, a_d))
                        } else {
                            None
                        }
                    });
                    if let Some((a_ms, a_d)) = bound {
                        if let Some(b) = b {
                            supersede(&mut procs, Some(pid), b);
                        }
                        let st = procs.entry(pid).or_default();
                        st.first_seen.get_or_insert(idx);
                        st.last_report = Some(idx);
                        st.started = true;
                        st.window = Some(OracleWin {
                            disp: a_d,
                            since_ms: a_ms,
                            first_ms: None,
                            from_activation: false,
                        });
                    } else if let Some(st) = procs.get_mut(&pid) {
                        let was_started = st.started;
                        let had_win = st.window.is_some();
                        st.started = true;
                        st.last_report = Some(idx);
                        if !was_started
                            && had_win
                            && let Some(b) = b
                        {
                            supersede(&mut procs, Some(pid), b);
                        }
                    } else {
                        if let Some(b) = b {
                            supersede(&mut procs, Some(pid), b);
                        }
                        procs.insert(pid, OracleProc {
                            first_seen: Some(idx),
                            last_report: Some(idx),
                            started: true,
                            window: Some(OracleWin {
                                disp: d,
                                since_ms: now_ms,
                                first_ms: None,
                                from_activation: false,
                            }),
                        });
                    }
                }
                Step::Activate(pid, d) => {
                    front_pid = Some(pid);
                    if windows_count.get(&pid).copied().unwrap_or(0) > 0
                        || bundle_of(pid) == Some("com.apple.finder")
                    {
                        continue;
                    }
                    let st = procs.entry(pid).or_default();
                    st.first_seen.get_or_insert(idx);
                    if st.window.as_ref().is_none_or(|w| !w.current(now_ms)) {
                        st.window = Some(OracleWin {
                            disp: d,
                            since_ms: now_ms,
                            first_ms: None,
                            from_activation: true,
                        });
                    }
                }
                Step::Identify(pid, b) => {
                    let prior = procs.get(&pid).cloned();
                    if let Some(&(a_idx, a_ms, a_d)) = unbound.get(b)
                        && prior
                            .as_ref()
                            .is_none_or(|st| st.first_seen.is_none_or(|s| s > a_idx) && !st.started)
                    {
                        unbound.remove(b);
                        if now_ms - a_ms <= 120_000 {
                            supersede(&mut procs, Some(pid), b);
                            let st = procs.entry(pid).or_default();
                            st.first_seen.get_or_insert(idx);
                            st.started = true;
                            st.window = Some(OracleWin {
                                disp: a_d,
                                since_ms: a_ms,
                                first_ms: None,
                                from_activation: false,
                            });
                        }
                    }
                }
                Step::Exit(pid) => {
                    procs.remove(&pid);
                    windows_count.remove(&pid);
                }
                Step::OpenWindow(pid, win_idx) => {
                    *windows_count.entry(pid).or_insert(0) += 1;
                    let is_finder = bundle_of(pid) == Some("com.apple.finder");
                    let dest = procs
                        .get_mut(&pid)
                        .and_then(|st| st.window.as_mut())
                        .filter(|w| w.current(now_ms) && (!w.from_activation || !is_finder))
                        .map(|w| {
                            w.first_ms.get_or_insert(now_ms);
                            w.disp
                        })
                        .unwrap_or(Disp::B);
                    let followed = dest == Disp::A && front_pid == Some(pid);
                    out.push((pid, win_idx, dest, followed));
                }
                Step::CloseWindow(pid, _) => {
                    if let Some(c) = windows_count.get_mut(&pid) {
                        *c = c.saturating_sub(1);
                    }
                }
            }
        }
        out
    }

    fn run_reactor(steps: &[Step]) -> Vec<(pid_t, u32, Disp, bool)> {
        let (mut apps, mut reactor, a, b) = displays();
        let space_of = |d: Disp| match d {
            Disp::A => a,
            Disp::B => b,
        };
        let mut attached = std::collections::HashSet::new();
        let mut out = Vec::new();
        for &step in steps {
            match step {
                Step::AgeMs(ms) => reactor.launches.age(Duration::from_millis(ms)),
                Step::WillLaunchBundle(bundle, d) => {
                    reactor.space_state.command_space = Some(space_of(d));
                    reactor.handle_event(Event::ApplicationStarting {
                        pid: None,
                        bundle_id: Some(bundle.into()),
                    });
                }
                Step::WillLaunchPid(pid, bundle, d) => {
                    reactor.space_state.command_space = Some(space_of(d));
                    reactor.handle_event(Event::ApplicationStarting {
                        pid: Some(pid),
                        bundle_id: bundle.map(String::from),
                    });
                }
                Step::Carbon(pid, bundle, d) => {
                    reactor.space_state.command_space = Some(space_of(d));
                    reactor.handle_event(Event::ApplicationStarted {
                        pid,
                        bundle_id: bundle.map(String::from),
                    });
                }
                Step::Activate(pid, d) => {
                    reactor.space_state.command_space = Some(space_of(d));
                    reactor.handle_event(Event::ApplicationGloballyActivated(pid));
                }
                Step::Identify(pid, bundle) => {
                    if attached.insert(pid) {
                        attach_pid(pid, Some(bundle), &mut apps, &mut reactor, vec![]);
                    }
                }
                Step::Exit(pid) => {
                    attached.remove(&pid);
                    reactor.handle_event(Event::ApplicationThreadTerminated(pid));
                }
                Step::OpenWindow(pid, win_idx) => {
                    let wid = WindowId::new(pid, win_idx);
                    reactor.handle_event(Event::WindowCreated(wid, window(1200.), None, None));
                    let dest = if shown_on(&reactor, wid) == Some(a) {
                        Disp::A
                    } else {
                        Disp::B
                    };
                    let followed = reactor.focus.pending().is_some_and(|i| i.window == wid);
                    out.push((pid, win_idx, dest, followed));
                }
                Step::CloseWindow(pid, win_idx) => {
                    reactor.handle_event(Event::WindowDestroyed(WindowId::new(pid, win_idx)));
                }
            }
        }
        out
    }

    let p1: pid_t = 17;
    let p2: pid_t = 99;
    let p3: pid_t = 55;
    let other = "org.example.other";
    let finder = "com.apple.finder";

    // Compare real Reactor behavior with the executable event-order oracle across overlapping
    // process lifetimes, late vs early identification, same vs different vs Finder bundles,
    // process exits, and deadline boundaries (1.5 s, 15 s, 120 s, 300 s).
    let mut scenarios: Vec<(&str, Vec<(pid_t, &'static str)>, Vec<Step>)> = Vec::new();
    for second_bundle in [BUNDLE, other] {
        for age_ms in [3_000, 14_000, 16_000] {
            for delay_ms in [1_000, 2_000, 16_000] {
                for late_id in [true, false] {
                    let mut s = vec![
                        Step::Carbon(p1, Some(BUNDLE), Disp::B),
                        Step::Identify(p1, BUNDLE),
                        Step::AgeMs(age_ms),
                        Step::Carbon(p2, (!late_id).then_some(second_bundle), Disp::B),
                    ];
                    if !late_id {
                        s.push(Step::Identify(p2, second_bundle));
                    }
                    s.extend([Step::AgeMs(300), Step::Activate(p1, Disp::A)]);
                    if late_id {
                        s.push(Step::Identify(p2, second_bundle));
                    }
                    s.extend([Step::AgeMs(delay_ms), Step::OpenWindow(p1, 1)]);
                    scenarios.push((
                        "overlap-activation",
                        vec![(p1, BUNDLE), (p2, second_bundle)],
                        s,
                    ));
                }
            }
        }
    }
    for wait_ms in [16_000, 119_000, 121_000, 300_000] {
        for known in [true, false] {
            scenarios.push((
                "retried-unattached-old-process",
                vec![(p1, BUNDLE), (p2, BUNDLE)],
                vec![
                    Step::Carbon(p1, known.then_some(BUNDLE), Disp::B),
                    Step::AgeMs(wait_ms),
                    Step::WillLaunchBundle(BUNDLE, Disp::A),
                    Step::Activate(p1, Disp::B),
                    Step::Identify(p1, BUNDLE),
                    Step::OpenWindow(p1, 1),
                    Step::Carbon(p2, Some(BUNDLE), Disp::B),
                    Step::Identify(p2, BUNDLE),
                    Step::OpenWindow(p2, 1),
                ],
            ));
        }
    }
    for bundle in [BUNDLE, finder] {
        for late_id in [true, false] {
            scenarios.push((
                "finder-vs-ordinary-open-close-reactivate",
                vec![(p1, bundle)],
                vec![
                    Step::Carbon(p1, (!late_id).then_some(bundle), Disp::A),
                    Step::Identify(p1, bundle),
                    Step::OpenWindow(p1, 1),
                    Step::CloseWindow(p1, 1),
                    Step::AgeMs(4_000),
                    Step::Activate(p1, Disp::A),
                    Step::OpenWindow(p1, 2),
                ],
            ));
        }
    }
    scenarios.push((
        "pid-only-will-launch-supersede-and-exit",
        vec![(p1, BUNDLE), (p2, BUNDLE), (p3, other)],
        vec![
            Step::Carbon(p1, Some(BUNDLE), Disp::B),
            Step::Identify(p1, BUNDLE),
            Step::AgeMs(2_000),
            Step::WillLaunchPid(p2, None, Disp::B),
            Step::AgeMs(300),
            Step::Activate(p1, Disp::A),
            Step::Identify(p2, BUNDLE),
            Step::Exit(p2),
            Step::Activate(p3, Disp::B),
            Step::AgeMs(1_000),
            Step::OpenWindow(p1, 1),
        ],
    ));
    scenarios.push((
        "gc-retires-superseding-proc-preserving-activation",
        vec![(p1, BUNDLE), (p2, BUNDLE), (p3, other)],
        vec![
            Step::Carbon(p1, Some(BUNDLE), Disp::B),
            Step::Identify(p1, BUNDLE),
            Step::AgeMs(2_000),
            Step::Carbon(p2, None, Disp::B),
            Step::AgeMs(300),
            Step::Activate(p1, Disp::A),
            Step::Identify(p2, BUNDLE),
            Step::OpenWindow(p2, 1),
            Step::AgeMs(2_000),
            Step::Carbon(p3, Some(other), Disp::B),
            Step::OpenWindow(p1, 1),
        ],
    ));
    scenarios.push((
        "announced-by-pid-clears-last-report-across-pruning",
        vec![(p1, BUNDLE), (p2, BUNDLE)],
        vec![
            Step::Carbon(p1, Some(BUNDLE), Disp::B),
            Step::Identify(p1, BUNDLE),
            Step::WillLaunchPid(p1, Some(BUNDLE), Disp::B),
            Step::AgeMs(20_000),
            Step::WillLaunchBundle(BUNDLE, Disp::A),
            Step::Carbon(p1, Some(BUNDLE), Disp::B),
            Step::OpenWindow(p1, 1),
            Step::Carbon(p2, Some(BUNDLE), Disp::B),
            Step::Identify(p2, BUNDLE),
            Step::OpenWindow(p2, 1),
        ],
    ));
    // Delay BEFORE identification crossing original 15 s deadline, with and without intervening
    // unrelated events that run cleanup while the second process is still unidentified.
    let unrelated = "org.example.unrelated";
    for second_bundle in [BUNDLE, other] {
        for wait_ms in [100, 2_000, 16_000] {
            for intervening_gc in [false, true] {
                let mut s = vec![
                    Step::Carbon(p1, Some(BUNDLE), Disp::B),
                    Step::Identify(p1, BUNDLE),
                    Step::AgeMs(14_000),
                    Step::Carbon(p2, None, Disp::B),
                    Step::AgeMs(300),
                    Step::Activate(p1, Disp::A),
                ];
                if intervening_gc {
                    s.push(Step::AgeMs(wait_ms / 2));
                    s.push(Step::Carbon(p3, Some(unrelated), Disp::B));
                    s.push(Step::AgeMs(wait_ms - wait_ms / 2));
                } else {
                    s.push(Step::AgeMs(wait_ms));
                }
                s.push(Step::Identify(p2, second_bundle));
                s.push(Step::OpenWindow(p1, 1));
                scenarios.push((
                    "delay-before-identification-across-expiry",
                    vec![(p1, BUNDLE), (p2, second_bundle), (p3, unrelated)],
                    s,
                ));
            }
        }
    }
    // Superseding process exits or retires before an earlier unidentified process identifies.
    for with_announce in [false, true] {
        for first_bundle in [BUNDLE, other] {
            for mode in ["exit", "keep", "retire"] {
                let mut s = Vec::new();
                if with_announce {
                    s.push(Step::WillLaunchBundle(BUNDLE, Disp::B));
                }
                s.push(Step::Carbon(p1, None, Disp::A));
                s.push(Step::Carbon(p2, Some(BUNDLE), Disp::B));
                s.push(Step::Identify(p2, BUNDLE));
                if mode == "exit" {
                    s.push(Step::Exit(p2));
                } else if mode == "retire" {
                    s.push(Step::OpenWindow(p2, 1));
                    s.push(Step::AgeMs(2_000));
                    s.push(Step::Carbon(p3, Some(unrelated), Disp::B));
                }
                s.push(Step::Identify(p1, first_bundle));
                s.push(Step::OpenWindow(p1, 1));
                scenarios.push((
                    "superseding-exit-or-retire-before-first-identity",
                    vec![(p1, first_bundle), (p2, BUNDLE), (p3, unrelated)],
                    s,
                ));
            }
        }
    }
    // Interleaved windowless activations before a second instance's Carbon start (and confirming
    // Carbon after an earlier WillLaunch must not re-supersede a newer activation).
    for second_bundle in [BUNDLE, other] {
        for carbon in [true, false] {
            for early in [true, false] {
                let mut s = vec![Step::Identify(p1, BUNDLE)];
                if early {
                    s.push(Step::Activate(p2, Disp::B));
                }
                s.push(Step::Activate(p1, Disp::A));
                if carbon {
                    s.push(Step::Carbon(p2, Some(second_bundle), Disp::A));
                }
                s.push(Step::Identify(p2, second_bundle));
                s.push(Step::OpenWindow(p1, 1));
                scenarios.push((
                    "interleaved-activations-before-carbon",
                    vec![(p1, BUNDLE), (p2, second_bundle)],
                    s,
                ));
            }
        }
    }
    scenarios.push((
        "confirming-carbon-after-will-launch-preserves-newer-activation",
        vec![(p1, BUNDLE), (p2, BUNDLE)],
        vec![
            Step::Identify(p1, BUNDLE),
            Step::WillLaunchPid(p2, Some(BUNDLE), Disp::B),
            Step::Activate(p1, Disp::A),
            Step::Carbon(p2, Some(BUNDLE), Disp::A),
            Step::Identify(p2, BUNDLE),
            Step::OpenWindow(p1, 1),
        ],
    ));
    // Carbon start arriving after the second instance's own 15 s activation expired still
    // supersedes an earlier instance's activation without renewing the expired deadline.
    for second_bundle in [BUNDLE, other] {
        for delay_ms in [1_000, 3_000] {
            for known in [true, false] {
                scenarios.push((
                    "carbon-across-expiry",
                    vec![(p1, BUNDLE), (p2, second_bundle)],
                    vec![
                        Step::Identify(p1, BUNDLE),
                        Step::Activate(p2, Disp::B),
                        Step::AgeMs(13_000),
                        Step::Activate(p1, Disp::A),
                        Step::AgeMs(delay_ms),
                        Step::Carbon(p2, known.then_some(second_bundle), Disp::A),
                        Step::Identify(p2, second_bundle),
                        Step::OpenWindow(p1, 1),
                        Step::OpenWindow(p2, 1),
                    ],
                ));
            }
        }
    }
    // Superseded-PID control across expiry: once a third same-bundle start supersedes p2,
    // p2's later Carbon report must not wipe p1's newer activation.
    for known in [true, false] {
        for exit_middle in [true, false] {
            let mut s = vec![
                Step::Identify(p1, BUNDLE),
                Step::Activate(p2, Disp::B),
                Step::AgeMs(5_000),
                Step::Carbon(p3, Some(BUNDLE), Disp::B),
                Step::Identify(p3, BUNDLE),
            ];
            if exit_middle {
                s.push(Step::Exit(p3));
            }
            s.extend([
                Step::AgeMs(8_000),
                Step::Activate(p1, Disp::A),
                Step::AgeMs(3_000),
                Step::Carbon(p2, known.then_some(BUNDLE), Disp::A),
                Step::Identify(p2, BUNDLE),
                Step::OpenWindow(p1, 1),
                Step::OpenWindow(p2, 1),
            ]);
            scenarios.push((
                "superseded-pid-carbon-across-expiry",
                vec![(p1, BUNDLE), (p2, BUNDLE), (p3, BUNDLE)],
                s,
            ));
        }
    }
    // Confirming Carbon after an earlier WillLaunch across 16 s expiry preserves p1's newer claim.
    scenarios.push((
        "confirming-carbon-after-will-launch-across-expiry",
        vec![(p1, BUNDLE), (p2, BUNDLE)],
        vec![
            Step::Identify(p1, BUNDLE),
            Step::WillLaunchPid(p2, Some(BUNDLE), Disp::B),
            Step::AgeMs(13_000),
            Step::Activate(p1, Disp::A),
            Step::AgeMs(3_000),
            Step::Carbon(p2, Some(BUNDLE), Disp::A),
            Step::Identify(p2, BUNDLE),
            Step::OpenWindow(p1, 1),
            Step::OpenWindow(p2, 1),
        ],
    ));
    // Continuous 10 s activation across the 120 s checkpoint horizon preserves exact parity and
    // Finder exclusion on delayed identification (alternating with a windowed app so global
    // activations are not deduplicated by the reactor).
    for cycles in [29u64, 30, 31, 32] {
        for start_on_a in [true, false] {
            for bundle in [BUNDLE, finder] {
                let mut s = vec![Step::Identify(p3, other), Step::OpenWindow(p3, 1)];
                for i in 1..=cycles {
                    s.push(Step::AgeMs(10_000));
                    s.push(Step::Activate(p3, Disp::B));
                    let on_a = (i % 2 == 1) == start_on_a;
                    s.push(Step::Activate(p2, if on_a { Disp::A } else { Disp::B }));
                }
                s.push(Step::Identify(p2, bundle));
                s.push(Step::OpenWindow(p2, 1));
                scenarios.push((
                    "continuous-helper-cadence-delayed-id",
                    vec![(p2, bundle), (p3, other)],
                    s,
                ));
            }
        }
    }
    // Reactivation after an earlier same-bundle cancellation restores replacement eligibility for
    // a later Carbon start even past the 15 s move deadline, without renewing the expired deadline.
    for second_bundle in [BUNDLE, other] {
        for repeat in [true, false] {
            for delay_ms in [1_000u64, 4_000] {
                for known in [true, false] {
                    let mut s = vec![
                        Step::Activate(p2, Disp::B),
                        Step::AgeMs(2_000),
                        Step::Carbon(p1, Some(BUNDLE), Disp::B),
                        Step::Identify(p1, BUNDLE),
                    ];
                    if repeat {
                        s.push(Step::Activate(p1, Disp::B));
                    }
                    s.push(Step::AgeMs(4_000));
                    if repeat {
                        s.push(Step::Activate(p2, Disp::B));
                    }
                    s.extend([
                        Step::AgeMs(12_000),
                        Step::Activate(p1, Disp::A),
                        Step::AgeMs(delay_ms),
                        Step::Carbon(p2, known.then_some(second_bundle), Disp::A),
                        Step::Identify(p2, second_bundle),
                        Step::OpenWindow(p1, 1),
                        Step::OpenWindow(p2, 1),
                    ]);
                    scenarios.push((
                        "reactivation-before-carbon",
                        vec![(p1, BUNDLE), (p2, second_bundle)],
                        s,
                    ));
                }
            }
        }
    }
    // Prefix checkpointing at 120 s preserves a same-bundle start (live or exited, before or after
    // the first checkpoint trigger) that is still inside the 120 s replay horizon.
    let u1: pid_t = 301;
    let u2: pid_t = 302;
    for second_bundle in [BUNDLE, other] {
        for triggers in [0usize, 1, 2] {
            for exit_mode in ["keep", "exit-before", "exit-after-checkpoint"] {
                let mut s = vec![
                    Step::Identify(p3, "org.example.windowed"),
                    Step::OpenWindow(p3, 1),
                ];
                for i in 0..=12 {
                    if i == 1 {
                        s.extend([
                            Step::AgeMs(5_000),
                            Step::Carbon(p2, Some(second_bundle), Disp::B),
                            Step::Identify(p2, second_bundle),
                        ]);
                        if exit_mode == "exit-before" {
                            s.push(Step::Exit(p2));
                        }
                        s.push(Step::AgeMs(5_000));
                    } else if i > 0 {
                        let dt = if i == 12 { 9_000 } else { 10_000 };
                        s.push(Step::AgeMs(dt));
                    }
                    s.push(Step::Activate(p3, Disp::B));
                    s.push(Step::Activate(p1, if i % 2 == 1 { Disp::A } else { Disp::B }));
                }
                for t_idx in 1..=3usize {
                    s.push(Step::AgeMs(if t_idx == 1 { 2_000 } else { 1_000 }));
                    if t_idx <= triggers {
                        let upid = if t_idx == 1 { u1 } else { u2 };
                        s.push(Step::Carbon(upid, Some(unrelated), Disp::B));
                    }
                    if t_idx == 1 && exit_mode == "exit-after-checkpoint" {
                        s.push(Step::Exit(p2));
                    }
                }
                s.extend([Step::Identify(p1, BUNDLE), Step::OpenWindow(p1, 1)]);
                scenarios.push((
                    "checkpoint-with-start",
                    vec![
                        (p1, BUNDLE),
                        (p2, second_bundle),
                        (p3, "org.example.windowed"),
                        (u1, unrelated),
                        (u2, unrelated),
                    ],
                    s,
                ));
            }
        }
    }

    for (i, (label, bundles, steps)) in scenarios.iter().enumerate() {
        let expected = run_oracle(steps, bundles);
        let actual = run_reactor(steps);
        assert_eq!(actual, expected, "scenario #{i} ({label}) diverged from oracle");
    }
}

#[test]
fn reactivation_after_cancellation_restores_carbon_replacement_across_expiry() {
    let next: pid_t = 99;
    // Activate p2 on B at 0 s; at 2 s start and attach p1 of BUNDLE (cancelling p2's 0 s claim).
    // When `repeat`, reactivate p2 at 6 s; then activate p1 on A at 18 s and deliver p2's first
    // Carbon report at 19 s (`delay=1`) or 22 s (`delay=4`, past p2's 15 s deadline).
    // Cleanup before `reported` must preserve p2's 6 s reactivation so same-bundle Carbon replaces
    // p1 without renewing p2's expired 6 s deadline.
    for second_bundle in [BUNDLE, "org.example.other"] {
        for repeat in [true, false] {
            for delay_secs in [1u64, 4] {
                for known in [true, false] {
                    let (mut apps, mut reactor, a, b) = displays();
                    reactor.space_state.command_space = Some(b);
                    reactor.handle_event(Event::ApplicationGloballyActivated(next));
                    reactor.launches.age(Duration::from_secs(2));
                    reactor.handle_event(Event::ApplicationStarted {
                        pid: APP,
                        bundle_id: Some(BUNDLE.into()),
                    });
                    attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                    if repeat {
                        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                    }
                    reactor.launches.age(Duration::from_secs(4));
                    if repeat {
                        reactor.handle_event(Event::ApplicationGloballyActivated(next));
                    }
                    reactor.launches.age(Duration::from_secs(12));
                    reactor.space_state.command_space = Some(a);
                    reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                    reactor.launches.age(Duration::from_secs(delay_secs));
                    reactor.handle_event(Event::ApplicationStarted {
                        pid: next,
                        bundle_id: known.then(|| second_bundle.into()),
                    });
                    attach_pid(next, Some(second_bundle), &mut apps, &mut reactor, vec![]);

                    let w1 = open(&mut reactor, 1, window(1200.));
                    let superseded = second_bundle == BUNDLE && repeat;
                    assert_eq!(
                        shown_on(&reactor, w1),
                        Some(if superseded { b } else { a }),
                        "p1 move: second={second_bundle} repeat={repeat} delay={delay_secs} known={known}"
                    );
                    assert_eq!(
                        reactor.focus.pending().is_some_and(|intent| intent.window == w1),
                        !superseded,
                        "p1 follow: second={second_bundle} repeat={repeat} delay={delay_secs} known={known}"
                    );

                    // Even when p2 replaces p1 at 22 s, p2's own 6 s activation deadline expired
                    // at 21 s, so p2's own window stays on B without focus follow.
                    let w2 = WindowId::new(next, 1);
                    reactor.handle_event(Event::WindowCreated(w2, window(1200.), None, None));
                    assert_eq!(
                        shown_on(&reactor, w2),
                        Some(b),
                        "p2 stays on B: second={second_bundle} repeat={repeat} delay={delay_secs} known={known}"
                    );
                }
            }
        }
    }
}

#[test]
fn checkpoint_preserves_same_bundle_start_within_replay_horizon() {
    let next: pid_t = 99;
    let windowed: pid_t = 55;
    // Alternate a windowed app and unidentified PID 17 on B/A every 10 s through 110 s, then B at
    // 119 s, with a same-bundle (or different-bundle) start of PID 99 at 5 s. Unrelated starts at
    // 121 s and 122 s fold t = 0 into `prior_procs`, while PID 99 (at 117–118 s old, still inside
    // the 120 s horizon) must remain ordered against unidentified PID 17 — whether PID 99 stays
    // live, exits before checkpointing, or exits right after the first checkpoint trigger.
    for other_bundle in [BUNDLE, "org.example.other"] {
        for triggers in [0usize, 1, 2] {
            for exit_mode in ["keep", "exit-before", "exit-after-checkpoint"] {
                let (mut apps, mut reactor, a, b) = displays();
                attach_pid(
                    windowed,
                    Some("org.example.windowed"),
                    &mut apps,
                    &mut reactor,
                    vec![window(1200.)],
                );
                for i in 0..=12 {
                    if i == 1 {
                        reactor.launches.age(Duration::from_secs(5));
                        reactor.space_state.command_space = Some(b);
                        reactor.handle_event(Event::ApplicationStarted {
                            pid: next,
                            bundle_id: Some(other_bundle.into()),
                        });
                        reactor.launches.identify(next, Some(other_bundle), Instant::now());
                        if exit_mode == "exit-before" {
                            reactor.handle_event(Event::ApplicationThreadTerminated(next));
                        }
                        reactor.launches.age(Duration::from_secs(5));
                    } else if i > 0 {
                        let dt = if i == 12 { 9 } else { 10 };
                        reactor.launches.age(Duration::from_secs(dt));
                    }
                    reactor.space_state.command_space = Some(b);
                    reactor.handle_event(Event::ApplicationGloballyActivated(windowed));
                    reactor.space_state.command_space = Some(if i % 2 == 1 { a } else { b });
                    reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                }
                for t_idx in 1..=3usize {
                    reactor.launches.age(Duration::from_secs(if t_idx == 1 { 2 } else { 1 }));
                    if t_idx <= triggers {
                        reactor.space_state.command_space = Some(b);
                        reactor.handle_event(Event::ApplicationStarted {
                            pid: 300 + t_idx as pid_t,
                            bundle_id: Some("org.example.unrelated".into()),
                        });
                    }
                    if t_idx == 1 && exit_mode == "exit-after-checkpoint" {
                        reactor.handle_event(Event::ApplicationThreadTerminated(next));
                    }
                }
                attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                let w1 = open(&mut reactor, 1, window(1200.));
                let expected_moves_to_a = other_bundle == BUNDLE;
                assert_eq!(
                    shown_on(&reactor, w1),
                    Some(if expected_moves_to_a { a } else { b }),
                    "move: other={other_bundle} triggers={triggers} exit_mode={exit_mode}"
                );
                assert_eq!(
                    reactor.focus.pending().is_some_and(|intent| intent.window == w1),
                    expected_moves_to_a,
                    "follow: other={other_bundle} triggers={triggers} exit_mode={exit_mode}"
                );
            }
        }
    }
}

#[test]
fn carbon_start_across_expiry_replaces_earlier_claim_without_renewing_expired_deadline() {
    let next: pid_t = 99;
    let third: pid_t = 55;
    let gc_pid: pid_t = 77;
    // 1. Replacement separated from move eligibility across the 15 s deadline:
    //    p2 activates on B at 0 s, p1 activates on A at 13 s, p2 gets its first Carbon at 14 s or
    //    16 s (both immediate and delayed bundle identity). Same-bundle Carbon always replaces p1
    //    without renewing p2's expired 0 s deadline; different-bundle controls leave p1 on A.
    for other_bundle in [BUNDLE, "org.example.other"] {
        for delay_ms in [1_000, 3_000] {
            for known in [true, false] {
                let (mut apps, mut reactor, a, b) = displays();
                attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                reactor.space_state.command_space = Some(b);
                reactor.handle_event(Event::ApplicationGloballyActivated(next));
                reactor.launches.age(Duration::from_secs(13));
                reactor.space_state.command_space = Some(a);
                reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                reactor.launches.age(Duration::from_millis(delay_ms));
                reactor.handle_event(Event::ApplicationStarted {
                    pid: next,
                    bundle_id: known.then(|| other_bundle.into()),
                });
                attach_pid(next, Some(other_bundle), &mut apps, &mut reactor, vec![]);

                let w1 = open(&mut reactor, 1, window(1200.));
                let superseded = other_bundle == BUNDLE;
                assert_eq!(
                    shown_on(&reactor, w1),
                    Some(if superseded { b } else { a }),
                    "p1 move: other={other_bundle} delay={delay_ms} known={known}"
                );
                assert_eq!(
                    reactor.focus.pending().is_some_and(|intent| intent.window == w1),
                    !superseded,
                    "p1 follow: other={other_bundle} delay={delay_ms} known={known}"
                );

                // Verify p2's own original 0 s deadline was not renewed by the 16 s Carbon start.
                let w2 = WindowId::new(next, 1);
                reactor.handle_event(Event::WindowCreated(w2, window(1200.), None, None));
                assert_eq!(
                    shown_on(&reactor, w2),
                    Some(b),
                    "p2 stays on B: other={other_bundle} delay={delay_ms} known={known}"
                );
            }
        }
    }

    // 2. Superseded-PID control across expiry: if a third instance of the same bundle starts
    //    between p2's activation and p1's activation (with or without exiting, and with or without
    //    an intervening gc), p2's later Carbon report must not wipe p1's claim on A.
    for known in [true, false] {
        for exit_third in [true, false] {
            for intervening_gc in [true, false] {
                let (mut apps, mut reactor, a, b) = displays();
                attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                reactor.space_state.command_space = Some(b);
                reactor.handle_event(Event::ApplicationGloballyActivated(next));
                if known {
                    reactor.launches.identify(next, Some(BUNDLE), Instant::now());
                }
                reactor.launches.age(Duration::from_secs(5));
                reactor.handle_event(Event::ApplicationStarted {
                    pid: third,
                    bundle_id: Some(BUNDLE.into()),
                });
                attach_pid(third, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                if exit_third {
                    reactor.handle_event(Event::ApplicationThreadTerminated(third));
                }
                reactor.launches.age(Duration::from_secs(8));
                reactor.space_state.command_space = Some(a);
                reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                if intervening_gc {
                    reactor.launches.age(Duration::from_secs(2));
                    reactor.handle_event(Event::ApplicationStarted {
                        pid: gc_pid,
                        bundle_id: Some("org.example.unrelated".into()),
                    });
                    reactor.launches.age(Duration::from_secs(1));
                } else {
                    reactor.launches.age(Duration::from_secs(3));
                }
                reactor.handle_event(Event::ApplicationStarted {
                    pid: next,
                    bundle_id: known.then(|| BUNDLE.into()),
                });
                attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);

                let w1 = open(&mut reactor, 1, window(1200.));
                assert_eq!(
                    shown_on(&reactor, w1),
                    Some(a),
                    "superseded p2 must not wipe p1: known={known} exit={exit_third} gc={intervening_gc}"
                );
                assert_eq!(
                    reactor.focus.pending().map(|intent| (intent.window, intent.space)),
                    Some((w1, Some(a))),
                    "p1 follows: known={known} exit={exit_third} gc={intervening_gc}"
                );
            }
        }
    }

    // 3. Confirming-Carbon control across 16 s expiry: when p2 already started via WillLaunch
    //    before p1 activates on A, p2's late Carbon report must not wipe p1's newer activation.
    {
        let (mut apps, mut reactor, a, b) = displays();
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationStarting {
            pid: Some(next),
            bundle_id: Some(BUNDLE.into()),
        });
        reactor.launches.age(Duration::from_secs(13));
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.launches.age(Duration::from_secs(3));
        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);

        let w1 = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w1), Some(a));
        assert_eq!(
            reactor.focus.pending().map(|intent| (intent.window, intent.space)),
            Some((w1, Some(a)))
        );
    }
}

#[test]
fn retained_history_stays_bounded_under_continuous_helper_cadence() {
    // 1. ENG-07 contract check: continuous helper activation on both sides of FIRST_WINDOW
    //    (30 s, 10 s, and 5 s cadences), alternating with a windowed app, with and without
    //    minute-interval app churn, keeps retained events, bundles, summaries, tombstones, and
    //    Superseded marks flat past the 120 s horizon and collapses after an idle gap.
    let helper: pid_t = 9999;
    let windowed: pid_t = 55;
    for (seconds, warm_cycle, end_cycle) in [(30u64, 30, 90), (10, 30, 90), (5, 48, 120)] {
        for churn in [false, true] {
            let (mut apps, mut reactor, _a, b) = displays();
            reactor.space_state.command_space = Some(b);
            attach_pid(
                windowed,
                Some("org.example.windowed"),
                &mut apps,
                &mut reactor,
                vec![window(1200.)],
            );
            let mut warm = None;
            let mut warm_marks = None;
            for i in 1..=end_cycle {
                reactor.launches.age(Duration::from_secs(seconds));
                reactor.handle_event(Event::ApplicationGloballyActivated(windowed));
                reactor.handle_event(Event::ApplicationGloballyActivated(helper));
                if churn && (i * seconds).is_multiple_of(60) {
                    let p: pid_t = 3000 + i as pid_t;
                    reactor.handle_event(Event::ApplicationStarted {
                        pid: p,
                        bundle_id: Some(BUNDLE.into()),
                    });
                    reactor.launches.identify(p, Some(BUNDLE), Instant::now());
                    reactor.handle_event(Event::ApplicationThreadTerminated(p));
                }
                if i == warm_cycle {
                    warm = Some(reactor.launches.history_counts());
                    warm_marks = Some(reactor.launches.superseded_mark_count());
                }
            }
            let end = reactor.launches.history_counts();
            let end_marks = reactor.launches.superseded_mark_count();
            assert_eq!(
                Some(end),
                warm,
                "history grew under continuous cadence: seconds={seconds} churn={churn} warm={warm:?} end={end:?}"
            );
            assert_eq!(
                Some(end_marks),
                warm_marks,
                "Superseded marks grew: seconds={seconds} churn={churn} warm={warm_marks:?} end={end_marks:?}"
            );
            assert_eq!(
                end_marks, 0,
                "expired Superseded marks should fold past 120 s: seconds={seconds} churn={churn}"
            );

            // After a 130 s idle gap and a new report, only the new report and helper summary remain.
            reactor.launches.age(Duration::from_secs(130));
            reactor.handle_event(Event::ApplicationStarted { pid: 8888, bundle_id: None });
            assert_eq!(
                reactor.launches.history_counts(),
                (1, 0, 1, 0),
                "backlog must collapse after idle gap: seconds={seconds} churn={churn}"
            );
        }
    }

    // 2. Unbound bundle-only announcement at t = 0 cannot pin continuous 10 s helper history
    //    past the bounded horizon.
    {
        let (mut apps, mut reactor, a, b) = displays();
        attach_pid(
            windowed,
            Some("org.example.windowed"),
            &mut apps,
            &mut reactor,
            vec![window(1200.)],
        );
        reactor.space_state.command_space = Some(a);
        announce(&mut reactor);
        reactor.space_state.command_space = Some(b);
        let mut warm = None;
        for i in 1..=90 {
            reactor.launches.age(Duration::from_secs(10));
            reactor.handle_event(Event::ApplicationGloballyActivated(windowed));
            reactor.handle_event(Event::ApplicationGloballyActivated(helper));
            if i == 30 {
                warm = Some(reactor.launches.history_counts());
            }
        }
        assert_eq!(Some(reactor.launches.history_counts()), warm);
    }

    // 3. Delayed identification after continuous 10 s activation across the 120 s checkpoint
    //    horizon preserves move, focus-follow, suppression parity (both polarities), and Finder
    //    exclusion.
    for cycles in [29u64, 30, 31, 32] {
        for start_on_a in [true, false] {
            for bundle in [BUNDLE, "com.apple.finder"] {
                let (mut apps, mut reactor, a, b) = displays();
                attach_pid(
                    windowed,
                    Some("org.example.windowed"),
                    &mut apps,
                    &mut reactor,
                    vec![window(1200.)],
                );
                for i in 1..=cycles {
                    reactor.launches.age(Duration::from_secs(10));
                    reactor.space_state.command_space = Some(b);
                    reactor.handle_event(Event::ApplicationGloballyActivated(windowed));
                    let on_a = (i % 2 == 1) == start_on_a;
                    reactor.space_state.command_space = Some(if on_a { a } else { b });
                    reactor.handle_event(Event::ApplicationGloballyActivated(helper));
                }
                attach_pid(helper, Some(bundle), &mut apps, &mut reactor, vec![]);
                let w = WindowId::new(helper, 1);
                reactor.handle_event(Event::WindowCreated(w, window(1200.), None, None));
                let moves_to_a = bundle != "com.apple.finder" && start_on_a;
                assert_eq!(
                    shown_on(&reactor, w),
                    Some(if moves_to_a { a } else { b }),
                    "delayed-id move: cycles={cycles} start_on_a={start_on_a} bundle={bundle}"
                );
                assert_eq!(
                    reactor.focus.pending().is_some_and(|intent| intent.window == w),
                    moves_to_a,
                    "delayed-id follow: cycles={cycles} start_on_a={start_on_a} bundle={bundle}"
                );
            }
        }
    }
}

#[test]
fn interleaved_activations_before_carbon_replaces_earlier_claim() {
    let next: pid_t = 99;
    // 1. Interleaved windowless activations before a second instance's Carbon start:
    //    when the second instance activates first, the first activates on A, and the second then
    //    receives its Carbon start for the same bundle, that later start supersedes the first
    //    instance's activation on A (while different-bundle or no-Carbon controls stay on A).
    for other_bundle in [BUNDLE, "org.example.other"] {
        for carbon in [true, false] {
            for early in [true, false] {
                let (mut apps, mut reactor, a, b) = displays();
                attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
                reactor.space_state.command_space = Some(b);
                if early {
                    reactor.handle_event(Event::ApplicationGloballyActivated(next));
                }
                reactor.space_state.command_space = Some(a);
                reactor.handle_event(Event::ApplicationGloballyActivated(APP));
                if carbon {
                    reactor.handle_event(Event::ApplicationStarted {
                        pid: next,
                        bundle_id: Some(other_bundle.into()),
                    });
                }
                attach_pid(next, Some(other_bundle), &mut apps, &mut reactor, vec![]);
                let w1 = open(&mut reactor, 1, window(1200.));
                let superseded = other_bundle == BUNDLE && carbon;
                assert_eq!(
                    shown_on(&reactor, w1),
                    Some(if superseded { b } else { a }),
                    "other={other_bundle} carbon={carbon} early={early}"
                );
                assert_eq!(
                    reactor.focus.pending().is_some_and(|intent| intent.window == w1),
                    !superseded,
                    "follow: other={other_bundle} carbon={carbon} early={early}"
                );
            }
        }
    }

    // 2. Paired control: when the second instance already started via WillLaunch before the first
    //    instance activates on A, its later confirming Carbon report must not wipe the newer claim.
    {
        let (mut apps, mut reactor, a, b) = displays();
        attach_pid(APP, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        reactor.space_state.command_space = Some(b);
        reactor.handle_event(Event::ApplicationStarting {
            pid: Some(next),
            bundle_id: Some(BUNDLE.into()),
        });
        reactor.space_state.command_space = Some(a);
        reactor.handle_event(Event::ApplicationGloballyActivated(APP));
        reactor.handle_event(Event::ApplicationStarted {
            pid: next,
            bundle_id: Some(BUNDLE.into()),
        });
        attach_pid(next, Some(BUNDLE), &mut apps, &mut reactor, vec![]);
        let w1 = open(&mut reactor, 1, window(1200.));
        assert_eq!(shown_on(&reactor, w1), Some(a));
        assert_eq!(
            reactor.focus.pending().map(|intent| (intent.window, intent.space)),
            Some((w1, Some(a)))
        );
    }
}

#[test]
fn exited_history_stays_bounded_across_overlapping_unknown_helpers() {
    // 1. Overlapping vs non-overlapping bundleless helpers with steady app churn:
    //    tombstones are released as soon as the earlier unidentified helper exits, so retained
    //    history stays flat across cycles and clears completely across a gap.
    for overlap in [false, true] {
        let (_apps, mut reactor, _a, b) = displays();
        reactor.space_state.command_space = Some(b);
        let mut prev_helper: Option<pid_t> = None;
        let mut warm = None;
        for i in 1..=90 {
            reactor.launches.age(Duration::from_secs(60));
            let helper: pid_t = 1000 + i;
            if !overlap && let Some(p) = prev_helper {
                reactor.handle_event(Event::ApplicationThreadTerminated(p));
            }
            reactor.handle_event(Event::ApplicationStarted { pid: helper, bundle_id: None });
            reactor.launches.identify(helper, None, Instant::now());
            if overlap && let Some(p) = prev_helper {
                reactor.handle_event(Event::ApplicationThreadTerminated(p));
            }
            prev_helper = Some(helper);
            let pid: pid_t = 2000 + i;
            reactor.handle_event(Event::ApplicationStarted {
                pid,
                bundle_id: Some(BUNDLE.into()),
            });
            reactor.launches.identify(pid, Some(BUNDLE), Instant::now());
            reactor.handle_event(Event::ApplicationThreadTerminated(pid));
            if i == 10 {
                warm = Some(reactor.launches.history_counts());
            }
        }
        let end = reactor.launches.history_counts();
        assert_eq!(
            Some(end),
            warm,
            "retained history grew under steady churn: overlap={overlap} warm={warm:?} end={end:?}"
        );
        if let Some(p) = prev_helper {
            reactor.handle_event(Event::ApplicationThreadTerminated(p));
        }
        reactor.handle_event(Event::ApplicationStarted { pid: 8888, bundle_id: None });
        assert_eq!(
            reactor.launches.history_counts(),
            (1, 0, 0, 0),
            "backlog must clear after gap: overlap={overlap}"
        );
    }

    // 2. Sibling: a permanently-activating bundleless helper (never exiting or identifying) must
    //    not cause tombstones, superseded marks, or its own expired activations to grow linearly
    //    for either same-bundle or distinct-bundle churning apps.
    for distinct_bundles in [false, true] {
        let (_apps, mut reactor, _a, b) = displays();
        reactor.space_state.command_space = Some(b);
        let helper: pid_t = 9999;
        let mut warm = None;
        for i in 1..=90 {
            reactor.launches.age(Duration::from_secs(30));
            reactor.handle_event(Event::ApplicationGloballyActivated(helper));
            let pid: pid_t = 3000 + i;
            let bundle = if distinct_bundles {
                format!("org.example.app{i}")
            } else {
                BUNDLE.to_owned()
            };
            reactor.handle_event(Event::ApplicationStarted {
                pid,
                bundle_id: Some(bundle.clone()),
            });
            reactor.launches.identify(pid, Some(&bundle), Instant::now());
            reactor.handle_event(Event::ApplicationThreadTerminated(pid));
            if i == 30 {
                warm = Some(reactor.launches.history_counts());
            }
        }
        let end = reactor.launches.history_counts();
        assert_eq!(
            Some(end),
            warm,
            "permanent helper caused unbounded growth: distinct={distinct_bundles} warm={warm:?} end={end:?}"
        );
    }

    // 3. Sibling: a permanently-activating bundleless helper must also not prevent non-exited
    //    identified apps from retiring their event history past the 120 s correlation bound.
    {
        let (_apps, mut reactor, _a, b) = displays();
        reactor.space_state.command_space = Some(b);
        let helper: pid_t = 9998;
        let mut warm_events = None;
        for i in 1..=90 {
            reactor.launches.age(Duration::from_secs(30));
            reactor.handle_event(Event::ApplicationGloballyActivated(helper));
            let pid: pid_t = 4000 + i;
            reactor.handle_event(Event::ApplicationStarted {
                pid,
                bundle_id: Some(BUNDLE.into()),
            });
            reactor.launches.identify(pid, Some(BUNDLE), Instant::now());
            if i == 30 {
                warm_events = Some(reactor.launches.history_counts().0);
            }
        }
        let end_events = reactor.launches.history_counts().0;
        assert_eq!(
            Some(end_events),
            warm_events,
            "permanent helper prevented event retirement for non-exited apps"
        );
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
