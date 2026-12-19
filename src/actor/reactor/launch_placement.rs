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
/// How long a bundle-only announcement can wait for a process.
const UNBOUND_ANNOUNCEMENT: Duration = Duration::from_secs(120);
/// Finder comes to the front whenever the desktop does, so that alone is not a start of it.
const FINDER: &str = "com.apple.finder";
/// Login items open in this time after a restart, and stay where macOS puts them.
const LOGIN_ITEMS: f64 = 180.0;

/// A bundle-only `WillLaunch` announcement waiting for its process to be identified.
#[derive(Debug)]
struct Announcement {
    bundle_id: String,
    display: String,
    since: Instant,
}

/// One resolved placement window: 15 s until the first standard window, then 1.5 s after it.
#[derive(Debug)]
struct Window {
    display: String,
    since: Instant,
    first_window: Option<Instant>,
    /// True when this window came from a windowless activation rather than a launch start.
    from_activation: bool,
}

impl Window {
    fn new(display: String, since: Instant, from_activation: bool) -> Self {
        Self {
            display,
            since,
            first_window: None,
            from_activation,
        }
    }

    fn is_current(&self, now: Instant) -> bool {
        match self.first_window {
            Some(first) => now.saturating_duration_since(first) <= MORE_WINDOWS,
            None => now.saturating_duration_since(self.since) <= FIRST_WINDOW,
        }
    }
}

/// Signal observed for a process before its bundle is known.
#[derive(Debug)]
struct PendingSignal {
    is_start: bool,
    display: String,
    at: Instant,
}

#[derive(Debug)]
enum State {
    Resolved {
        window: Option<Window>,
    },
    Pending {
        signals: Vec<PendingSignal>,
        first_window: Option<Instant>,
    },
}

#[derive(Debug)]
struct Process {
    pid: pid_t,
    bundle_id: Option<String>,
    carbon_reported: bool,
    state: State,
}

/// Single authoritative timeline evaluator: replays a correlated announcement (if any) and
/// chronological per-PID signals so late bundle identification matches knowing the bundle upfront.
fn resolve_timeline(
    announcement: Option<Announcement>,
    signals: &[PendingSignal],
    first_window: Option<Instant>,
    is_finder: bool,
) -> Option<Window> {
    let mut window = announcement.map(|a| Window::new(a.display, a.since, false));
    for signal in signals {
        if signal.is_start {
            if window.is_none() {
                window = Some(Window::new(signal.display.clone(), signal.at, false));
            }
        } else if !is_finder && window.as_ref().is_none_or(|w| !w.is_current(signal.at)) {
            window = Some(Window::new(signal.display.clone(), signal.at, true));
        }
    }
    if let (Some(window), Some(first)) = (&mut window, first_window)
        && first >= window.since
    {
        window.first_window = Some(first);
    }
    window
}

#[derive(Debug, Default)]
pub(super) struct Launches {
    unbound: Vec<Announcement>,
    processes: Vec<Process>,
}

impl Launches {
    /// Remembers `display` for an announced start, in place of what an earlier start of it left.
    fn announced(
        &mut self,
        pid: Option<pid_t>,
        bundle_id: Option<String>,
        display: String,
        now: Instant,
    ) {
        self.drop_old(now);
        if let Some(bundle) = bundle_id.as_deref() {
            self.unbound.retain(|announcement| announcement.bundle_id != bundle);
            self.processes.retain(|process| process.bundle_id.as_deref() != Some(bundle));
        }
        if let Some(pid) = pid {
            self.forget(pid);
            self.processes.push(Process {
                pid,
                bundle_id,
                carbon_reported: false,
                state: State::Resolved {
                    window: Some(Window::new(display, now, false)),
                },
            });
        } else if let Some(bundle_id) = bundle_id {
            self.unbound.push(Announcement { bundle_id, display, since: now });
        }
    }

    /// Keep a known process until its Carbon report or exit, even after it can no longer move
    /// windows. An unbound announcement stays past 120 s only while a live pending process has an
    /// earliest signal within 120 s of it.
    fn drop_old(&mut self, now: Instant) {
        self.processes.retain(|process| {
            !process.carbon_reported
                || match &process.state {
                    State::Resolved { window } => {
                        window.as_ref().is_some_and(|w| w.is_current(now))
                    }
                    State::Pending { signals, first_window } => match first_window {
                        Some(first) => now.saturating_duration_since(*first) <= MORE_WINDOWS,
                        None => signals
                            .last()
                            .is_some_and(|s| now.saturating_duration_since(s.at) <= FIRST_WINDOW),
                    },
                }
        });
        self.unbound.retain(|announcement| {
            now.saturating_duration_since(announcement.since) <= UNBOUND_ANNOUNCEMENT
                || self.processes.iter().any(|process| {
                    matches!(
                        &process.state,
                        State::Pending { signals, .. }
                            if signals.first().is_some_and(|s| {
                                s.at.saturating_duration_since(announcement.since)
                                    <= UNBOUND_ANNOUNCEMENT
                            })
                    )
                })
        });
    }

    fn take_announcement(&mut self, bundle_id: &str, earliest: Instant) -> Option<Announcement> {
        let at = self.unbound.iter().position(|a| a.bundle_id == bundle_id)?;
        let announced = self.unbound.swap_remove(at);
        (earliest.saturating_duration_since(announced.since) <= UNBOUND_ANNOUNCEMENT)
            .then_some(announced)
    }

    /// Only a new attachment or a process report can claim an unbound announcement.
    /// A process that was already attached may have the same bundle.
    pub(super) fn identify(&mut self, pid: pid_t, bundle_id: Option<&str>, now: Instant) {
        self.drop_old(now);
        if let Some(at) = self.processes.iter().position(|process| process.pid == pid) {
            if matches!(self.processes[at].state, State::Resolved { .. }) {
                if self.processes[at].bundle_id.is_none() {
                    self.processes[at].bundle_id = bundle_id.map(str::to_owned);
                }
                return;
            }
            let mut process = self.processes.swap_remove(at);
            if let State::Pending { signals, first_window } = process.state {
                let earliest = signals.first().map_or(now, |s| s.at);
                let announced = bundle_id.and_then(|b| self.take_announcement(b, earliest));
                let window =
                    resolve_timeline(announced, &signals, first_window, bundle_id == Some(FINDER));
                process.bundle_id = bundle_id.map(str::to_owned);
                process.state = State::Resolved { window };
            }
            self.processes.push(process);
            return;
        }

        if let Some(bundle) = bundle_id
            && let Some(announced) = self.take_announcement(bundle, now)
        {
            self.processes.push(Process {
                pid,
                bundle_id: Some(bundle.to_owned()),
                carbon_reported: false,
                state: State::Resolved {
                    window: Some(Window::new(announced.display, announced.since, false)),
                },
            });
        }
    }

    /// True only when `pid` is already settled as Finder or inside a current resolved window.
    /// Pending processes cannot skip activation because an unbound announcement may have expired.
    fn ignores_activation(&self, pid: pid_t, now: Instant) -> bool {
        self.processes.iter().any(|process| {
            process.pid == pid
                && (process.bundle_id.as_deref() == Some(FINDER)
                    || matches!(
                        &process.state,
                        State::Resolved { window: Some(window) } if window.is_current(now)
                    ))
        })
    }

    /// macOS reports that `pid` started. Correlates with an earlier announcement or records a
    /// Carbon fallback without renewing an already known start.
    fn reported(
        &mut self,
        pid: pid_t,
        bundle_id: Option<String>,
        display: Option<String>,
        now: Instant,
    ) {
        self.drop_old(now);
        if let Some(process) = self.processes.iter_mut().find(|p| p.pid == pid) {
            let first_report = !process.carbon_reported;
            process.carbon_reported = true;
            match &mut process.state {
                State::Resolved { window } => {
                    if process.bundle_id.is_none() && bundle_id.is_some() {
                        process.bundle_id = bundle_id;
                    }
                    if window.is_none()
                        && let Some(display) = display
                    {
                        *window = Some(Window::new(display, now, false));
                    }
                }
                State::Pending { signals, .. } => {
                    if first_report && let Some(display) = display {
                        signals.push(PendingSignal {
                            is_start: true,
                            display,
                            at: now,
                        });
                    }
                    if let Some(bundle) = bundle_id.as_deref() {
                        self.identify(pid, Some(bundle), now);
                    }
                }
            }
            return;
        }

        if let Some(bundle) = bundle_id {
            let window = if let Some(announced) = self.take_announcement(&bundle, now) {
                Window::new(announced.display, announced.since, false)
            } else if let Some(display) = display {
                self.processes.retain(|process| process.bundle_id.as_deref() != Some(&bundle));
                Window::new(display, now, false)
            } else {
                return;
            };
            self.processes.push(Process {
                pid,
                bundle_id: Some(bundle),
                carbon_reported: true,
                state: State::Resolved { window: Some(window) },
            });
        } else if let Some(display) = display {
            self.processes.push(Process {
                pid,
                bundle_id: None,
                carbon_reported: true,
                state: State::Pending {
                    signals: vec![PendingSignal {
                        is_start: true,
                        display,
                        at: now,
                    }],
                    first_window: None,
                },
            });
        }
    }

    /// A windowless process came to the front on `display`.
    fn activated(&mut self, pid: pid_t, bundle_id: Option<String>, display: String, now: Instant) {
        self.drop_old(now);
        if bundle_id.as_deref() == Some(FINDER) {
            return;
        }
        if let Some(process) = self.processes.iter_mut().find(|p| p.pid == pid) {
            if process.bundle_id.as_deref() == Some(FINDER) {
                return;
            }
            match &mut process.state {
                State::Resolved { window } => {
                    if window.as_ref().is_none_or(|w| !w.is_current(now)) {
                        *window = Some(Window::new(display, now, true));
                    }
                    if process.bundle_id.is_none() && bundle_id.is_some() {
                        process.bundle_id = bundle_id;
                    }
                }
                State::Pending { signals, .. } => {
                    signals.push(PendingSignal {
                        is_start: false,
                        display,
                        at: now,
                    });
                    if let Some(bundle) = bundle_id.as_deref() {
                        self.identify(pid, Some(bundle), now);
                    }
                }
            }
            return;
        }

        let state = if bundle_id.is_some() {
            State::Resolved {
                window: Some(Window::new(display, now, true)),
            }
        } else {
            State::Pending {
                signals: vec![PendingSignal {
                    is_start: false,
                    display,
                    at: now,
                }],
                first_window: None,
            }
        };
        self.processes.push(Process {
            pid,
            bundle_id,
            carbon_reported: false,
            state,
        });
    }

    /// The display for a window `pid` just opened. The first one starts the time for the rest.
    fn window_opened(
        &mut self,
        pid: pid_t,
        bundle_id: Option<&str>,
        now: Instant,
    ) -> Option<String> {
        let is_finder = bundle_id == Some(FINDER);
        let process = self.processes.iter_mut().find(|process| process.pid == pid)?;
        match &mut process.state {
            State::Resolved { window } => {
                let window = window
                    .as_mut()
                    .filter(|w| w.is_current(now) && (!w.from_activation || !is_finder))?;
                window.first_window.get_or_insert(now);
                Some(window.display.clone())
            }
            State::Pending { signals, first_window } => {
                let window = resolve_timeline(None, signals, *first_window, is_finder)
                    .filter(|w| w.is_current(now))?;
                first_window.get_or_insert(now);
                Some(window.display)
            }
        }
    }

    pub(super) fn forget(&mut self, pid: pid_t) {
        self.processes.retain(|process| process.pid != pid);
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool { self.unbound.is_empty() && self.processes.is_empty() }

    /// Lets `by` pass for every remembered start.
    #[cfg(test)]
    pub(super) fn age(&mut self, by: Duration) {
        for announcement in &mut self.unbound {
            announcement.since -= by;
        }
        for process in &mut self.processes {
            match &mut process.state {
                State::Resolved { window } => {
                    if let Some(window) = window {
                        window.since -= by;
                        window.first_window = window.first_window.map(|first| first - by);
                    }
                }
                State::Pending { signals, first_window } => {
                    for signal in signals {
                        signal.at -= by;
                    }
                    *first_window = first_window.map(|first| first - by);
                }
            }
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
            self.launches.announced(pid, bundle_id, display, now);
        }
    }

    /// An app has started. Not every app is announced first.
    pub(super) fn app_started(&mut self, pid: pid_t, bundle_id: Option<String>) {
        let now = Instant::now();
        let display = self.display_for_new_windows();
        self.launches.reported(pid, bundle_id, display, now);
    }

    /// An app came to the front. Without a window it is about to open one, except Finder.
    pub(super) fn app_brought_to_front(&mut self, pid: pid_t) {
        let now = Instant::now();
        let bundle_id = self.apps.get(&pid).and_then(|app| app.info.bundle_id.clone());
        if bundle_id.as_deref() == Some(FINDER)
            || self.windows.window_ids_for_pid(pid).next().is_some()
            || self.launches.ignores_activation(pid, now)
        {
            return;
        }
        if let Some(display) = self.display_for_new_windows()
            && !self.has_window_on_any_desktop(pid)
        {
            self.launches.activated(pid, bundle_id, display, now);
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
