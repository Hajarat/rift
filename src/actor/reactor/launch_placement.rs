// Modified in the Hajarat/rift fork, December 2026: new file.
//! Opens an app's first windows on the display in use when the app was started.
//!
//! Many apps reopen where they were last closed, and a fast one can already have changed the
//! active display by the time its window is known. So the display is remembered at the earliest
//! signal of the start, and the windows that follow are moved there.

use std::time::{Duration, Instant};

use super::{Changes, Reactor};
use crate::actor::app::{WindowId, pid_t};
use crate::common::config::WorkspaceMode;
use crate::model::app_rules::AppRuleEffects;
use crate::sys::window_server;

/// How long an app may take to show its first window.
const FIRST_WINDOW: Duration = Duration::from_secs(15);
/// How long after its first window an app may open others that belong to the same start.
const MORE_WINDOWS: Duration = Duration::from_millis(1500);
/// Only a bundle without a process can be mistaken for an abandoned announcement.
const UNBOUND_ANNOUNCEMENT: Duration = Duration::from_secs(120);
/// Finder comes to the front whenever the desktop does, so that alone is not a start of it.
const FINDER: &str = "com.apple.finder";
/// Login items open in this time after a restart, and stay where macOS puts them.
const LOGIN_ITEMS: f64 = 180.0;

/// What a launch is known from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signal {
    Announced,
    /// The app came to the front without a window. It can have been running for long.
    Activated,
    Started,
    /// Carbon confirmed a start, but the display and deadline came from an activation.
    ActivatedThenStarted,
}

#[derive(Debug)]
struct Launch {
    signal: Signal,
    /// Not known yet when macOS announces a start.
    pid: Option<pid_t>,
    bundle_id: Option<String>,
    display: String,
    since: Instant,
    first_window: Option<Instant>,
}

impl Launch {
    fn is_current(&self, now: Instant) -> bool {
        match self.first_window {
            Some(first) => now.saturating_duration_since(first) <= MORE_WINDOWS,
            None => now.saturating_duration_since(self.since) <= FIRST_WINDOW,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Launches(Vec<Launch>);

impl Launches {
    /// Remembers `display` for an app, in place of what an earlier start of it left.
    fn remember(
        &mut self,
        signal: Signal,
        pid: Option<pid_t>,
        bundle_id: Option<String>,
        display: String,
        now: Instant,
    ) {
        self.drop_old(now);
        self.0.retain(|launch| {
            !(pid.is_some() && launch.pid == pid)
                && !(signal != Signal::Activated
                    && bundle_id.is_some()
                    && launch.bundle_id == bundle_id)
        });
        self.0.push(Launch {
            signal,
            pid,
            bundle_id,
            display,
            since: now,
            first_window: None,
        });
    }

    /// Keep a known process until its Carbon report or exit, even after it can no longer move
    /// windows. An announcement with no process may be abandoned without either signal.
    fn drop_old(&mut self, now: Instant) {
        self.0.retain(|launch| match (launch.pid, launch.signal) {
            // A PID-only report at the limit can still be waiting for its inventory.
            (None, _) => {
                now.saturating_duration_since(launch.since) <= UNBOUND_ANNOUNCEMENT + FIRST_WINDOW
            }
            (Some(_), Signal::Started | Signal::ActivatedThenStarted) => launch.is_current(now),
            (Some(_), _) => true,
        });
    }

    /// Only a new attachment or a process report can claim an unbound announcement.
    /// A process that was already attached may have the same bundle.
    pub(super) fn identify(&mut self, pid: pid_t, bundle_id: Option<&str>, now: Instant) {
        self.drop_old(now);
        let Some(at) = self.0.iter().position(|launch| {
            launch.pid.is_none() && bundle_id.is_some() && launch.bundle_id.as_deref() == bundle_id
        }) else {
            return;
        };
        let mut announced = self.0.swap_remove(at);
        let fallback = self.0.iter().find(|launch| launch.pid == Some(pid));
        let first_signal = fallback.map_or(now, |launch| launch.since);
        if first_signal.saturating_duration_since(announced.since) > UNBOUND_ANNOUNCEMENT {
            return;
        }
        if let Some(fallback) = fallback {
            // An activation of a windowless app after the launch expired is its own action.
            match fallback.signal {
                Signal::Activated | Signal::ActivatedThenStarted
                    if !announced.is_current(fallback.since) =>
                {
                    return;
                }
                Signal::Started | Signal::ActivatedThenStarted => {
                    announced.signal = Signal::Started
                }
                _ => {}
            }
            announced.first_window = fallback.first_window;
            self.forget(pid);
        }
        announced.pid = Some(pid);
        self.0.push(announced);
    }

    fn is_starting(&self, pid: pid_t, now: Instant) -> bool {
        self.0.iter().any(|launch| launch.pid == Some(pid) && launch.is_current(now))
    }

    /// macOS reports that `pid` started. Whether an earlier signal already told of this start,
    /// even if its time has run out.
    fn reported(&mut self, pid: pid_t, bundle_id: Option<&str>, now: Instant) -> bool {
        self.identify(pid, bundle_id, now);
        let Some(launch) = self.0.iter_mut().find(|launch| launch.pid == Some(pid)) else {
            return false;
        };
        launch.signal = match launch.signal {
            Signal::Activated | Signal::ActivatedThenStarted => Signal::ActivatedThenStarted,
            _ => Signal::Started,
        };
        if launch.bundle_id.is_none() {
            launch.bundle_id = bundle_id.map(str::to_owned);
        }
        true
    }

    /// The display for a window `pid` just opened. The first one starts the time for the rest.
    fn window_opened(
        &mut self,
        pid: pid_t,
        bundle_id: Option<&str>,
        now: Instant,
    ) -> Option<String> {
        let launch = (self.0.iter_mut())
            .find(|launch| launch.pid == Some(pid) && launch.is_current(now))
            .filter(|launch| launch.signal != Signal::Activated || bundle_id != Some(FINDER))?;
        launch.first_window.get_or_insert(now);
        Some(launch.display.clone())
    }

    pub(super) fn forget(&mut self, pid: pid_t) { self.0.retain(|launch| launch.pid != Some(pid)); }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool { self.0.is_empty() }

    /// Lets `by` pass for every remembered start.
    #[cfg(test)]
    pub(super) fn age(&mut self, by: Duration) {
        for launch in &mut self.0 {
            launch.since -= by;
            launch.first_window = launch.first_window.map(|first| first - by);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests begin as if the Mac had just started, so only those that raise this move windows.
    /// The others often activate an app before its windows, which the window server would list.
    pub(super) static TEST_UPTIME: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Seconds since the Mac started.
fn uptime() -> f64 {
    #[cfg(test)]
    return TEST_UPTIME.with(|uptime| uptime.get());
    #[cfg(not(test))]
    objc2_foundation::NSProcessInfo::processInfo().systemUptime()
}

impl Reactor {
    /// macOS announced that an app is about to start.
    pub(super) fn app_starting(&mut self, pid: Option<pid_t>, bundle_id: Option<String>) {
        if (pid.is_some() || bundle_id.is_some())
            && let Some(display) = self.display_for_new_windows()
        {
            let now = Instant::now();
            self.launches.remember(Signal::Announced, pid, bundle_id, display, now);
        }
    }

    /// An app has started. Not every app is announced first.
    pub(super) fn app_started(&mut self, pid: pid_t, bundle_id: Option<String>) {
        let now = Instant::now();
        if !self.launches.reported(pid, bundle_id.as_deref(), now)
            && let Some(display) = self.display_for_new_windows()
        {
            self.launches.remember(Signal::Started, Some(pid), bundle_id, display, now);
        }
    }

    /// An app came to the front. Without a window it is about to open one, except Finder.
    pub(super) fn app_brought_to_front(&mut self, pid: pid_t) {
        let now = Instant::now();
        let bundle_id = self.apps.get(&pid).and_then(|app| app.info.bundle_id.clone());
        if bundle_id.as_deref() == Some(FINDER)
            || self.windows.window_ids_for_pid(pid).next().is_some()
        {
            return;
        }
        if self.launches.is_starting(pid, now) {
            return;
        }
        if let Some(display) = self.display_for_new_windows()
            && !self.has_window_on_any_desktop(pid)
        {
            self.launches.remember(Signal::Activated, Some(pid), bundle_id, display, now);
        }
    }

    /// Accessibility lists only windows on the desktops on show, and nothing for an app that
    /// isn't attached yet. Going to an app's window on another desktop must not move it.
    fn has_window_on_any_desktop(&self, pid: pid_t) -> bool {
        let state = &self.space_state;
        let spaces: Vec<_> = (state.display_space_ids.values().flatten())
            .chain(&state.fullscreen_spaces)
            .map(|space| space.get())
            .collect();
        let windows: Vec<_> = window_server::space_window_list_for_connection(&spaces, 0, true)
            .into_iter()
            .map(window_server::WindowServerId::new)
            .collect();
        window_server::get_windows(&windows).iter().any(|window| window.pid == pid)
    }

    /// The display in use, when new apps open there. Global workspaces have their own rule:
    /// windows open on the pointer's display.
    fn display_for_new_windows(&self) -> Option<String> {
        (self.config.settings.open_apps_on_focused_display
            && self.space_state.screens.len() > 1
            && self.config.virtual_workspaces.mode != WorkspaceMode::Global
            && uptime() >= LOGIN_ITEMS)
            .then(|| self.focused_screen())
            .flatten()
            .map(|screen| screen.display_uuid.clone())
    }

    /// Notes a window that just got its first workspace, for `place_launched_windows`.
    pub(super) fn window_opened(
        &mut self,
        changes: &mut Changes,
        window: WindowId,
        effects: AppRuleEffects,
    ) {
        if effects.source_workspace.is_some()
            || !self.windows.window(window).is_some_and(|state| state.info.is_standard)
        {
            return;
        }
        let app = self.apps.get(&window.pid);
        let bundle_id = app.and_then(|app| app.info.bundle_id.as_deref());
        let now = Instant::now();
        let Some(display) = self.launches.window_opened(window.pid, bundle_id, now) else {
            return;
        };
        if !effects.names_workspace && !effects.restored && !self.is_dragging_window(window) {
            changes.launched.push((window, display));
        }
    }

    /// Runs once the event that showed the windows is reconciled, so that a move does not
    /// change the displays an inventory is still being matched against.
    pub(super) fn place_launched_windows(&mut self, changes: &mut Changes) {
        for (window, display) in std::mem::take(&mut changes.launched) {
            let source = self
                .assigned_space_for_window_id(window)
                .filter(|&space| self.is_space_active(space));
            let target = (self.space_state.screens.iter())
                .find(|screen| screen.display_uuid == display)
                .and_then(|screen| screen.space)
                .filter(|&space| self.is_space_active(space));
            let (Some(source), Some(target)) = (source, target) else {
                continue;
            };
            if source == target
                || !self.windows.can_move_assigned_window(window)
                || self.ensure_window_move_destination(changes, target).is_none()
            {
                continue;
            }
            self.cancel_window_presentations(vec![window]);
            // A slow app's window must not take the focus from an app used since.
            let in_front = self.main_window_tracker.is_in_front(window.pid);
            self.move_window_to_display(changes, window, source, target, in_front);
            if in_front {
                self.follow_moved_window(changes, window, target);
            }
        }
    }
}
