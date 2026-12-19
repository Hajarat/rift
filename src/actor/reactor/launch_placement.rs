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
/// Login items open in this time after a restart, and stay where macOS puts them.
const LOGIN_ITEMS: f64 = 180.0;

#[derive(Debug)]
struct Launch {
    /// Not known yet when macOS announces a start.
    pid: Option<pid_t>,
    bundle_id: Option<String>,
    display: String,
    started: Instant,
    first_window: Option<Instant>,
}

impl Launch {
    fn is_current(&self, now: Instant) -> bool {
        match self.first_window {
            Some(first) => now.saturating_duration_since(first) <= MORE_WINDOWS,
            None => now.saturating_duration_since(self.started) <= FIRST_WINDOW,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Launches(Vec<Launch>);

impl Launches {
    /// Remembers `display` for an app, in place of what an earlier start of it left.
    fn remember(
        &mut self,
        pid: Option<pid_t>,
        bundle_id: Option<String>,
        display: String,
        now: Instant,
    ) {
        self.0.retain(|launch| {
            !(pid.is_some() && launch.pid == pid)
                && !(bundle_id.is_some() && launch.bundle_id == bundle_id)
        });
        self.0.push(Launch {
            pid,
            bundle_id,
            display,
            started: now,
            first_window: None,
        });
    }

    /// Whether `pid` already has a display. A start announced before its process existed
    /// takes the process here.
    fn knows(&mut self, pid: pid_t, bundle_id: Option<&str>, now: Instant) -> bool {
        self.0.retain(|launch| launch.is_current(now));
        if self.0.iter().any(|launch| launch.pid == Some(pid)) {
            return true;
        }
        let announced = self.0.iter_mut().find(|launch| {
            launch.pid.is_none() && bundle_id.is_some() && launch.bundle_id.as_deref() == bundle_id
        });
        match announced {
            Some(launch) => {
                launch.pid = Some(pid);
                true
            }
            None => false,
        }
    }

    /// The display for a window `pid` just opened. The first one starts the time for the rest.
    fn window_opened(&mut self, pid: pid_t, now: Instant) -> Option<String> {
        let launch = self
            .0
            .iter_mut()
            .find(|launch| launch.pid == Some(pid) && launch.is_current(now))?;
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
            launch.started -= by;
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
        if let Some(display) = self.display_for_new_windows() {
            self.launches.remember(pid, bundle_id, display, Instant::now());
        }
    }

    /// An app has started. Not every app is announced first.
    pub(super) fn app_started(&mut self, pid: pid_t, bundle_id: Option<String>) {
        let now = Instant::now();
        if !self.launches.knows(pid, bundle_id.as_deref(), now)
            && let Some(display) = self.display_for_new_windows()
        {
            self.launches.remember(Some(pid), bundle_id, display, now);
        }
    }

    /// An app came to the front. Without a window it is about to open one, except Finder, which
    /// comes to the front whenever the desktop does.
    pub(super) fn app_brought_to_front(&mut self, pid: pid_t) {
        let now = Instant::now();
        let bundle_id = self.apps.get(&pid).and_then(|app| app.info.bundle_id.clone());
        if bundle_id.as_deref() == Some("com.apple.finder")
            || self.launches.knows(pid, bundle_id.as_deref(), now)
            || self.windows.window_ids_for_pid(pid).next().is_some()
        {
            return;
        }
        if let Some(display) = self.display_for_new_windows()
            && !self.has_window_on_any_desktop(pid)
        {
            self.launches.remember(Some(pid), bundle_id, display, now);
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
        let Some(display) = self.launches.window_opened(window.pid, Instant::now()) else {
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
            let in_front = self.main_window_tracker.is_globally_frontmost(window.pid);
            self.move_window_to_display(changes, window, source, target, in_front);
            if in_front {
                self.follow_moved_window(changes, window, target);
            }
        }
    }
}
