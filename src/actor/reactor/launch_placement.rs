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
    seq: u64,
}

/// One resolved placement window: 15 s until the first standard window, then 1.5 s after it.
#[derive(Debug)]
struct Window {
    display: String,
    since: Instant,
    /// Arrival sequence of the signal that created this window, for cross-process ordering.
    seq: u64,
    first_window: Option<Instant>,
    /// True when this window came from a windowless activation rather than a launch start.
    from_activation: bool,
}

impl Window {
    fn new(display: String, since: Instant, seq: u64, from_activation: bool) -> Self {
        Self {
            display,
            since,
            seq,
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

/// Chronological event observed for a process whose bundle is not yet known.
#[derive(Debug)]
enum PendingEvent {
    Started {
        display: String,
        at: Instant,
        seq: u64,
    },
    Activated {
        display: String,
        at: Instant,
        seq: u64,
    },
    WindowOpened {
        at: Instant,
    },
}

impl PendingEvent {
    fn at(&self) -> Instant {
        match *self {
            Self::Started { at, .. } | Self::Activated { at, .. } | Self::WindowOpened { at } => at,
        }
    }

    fn seq(&self) -> Option<u64> {
        match *self {
            Self::Started { seq, .. } | Self::Activated { seq, .. } => Some(seq),
            Self::WindowOpened { .. } => None,
        }
    }

    #[cfg(test)]
    fn age(&mut self, by: Duration) {
        match self {
            Self::Started { at, .. } | Self::Activated { at, .. } | Self::WindowOpened { at } => {
                *at -= by;
            }
        }
    }
}

#[derive(Debug)]
enum State {
    Resolved { window: Option<Window> },
    Pending { events: Vec<PendingEvent> },
}

#[derive(Debug)]
struct Process {
    pid: pid_t,
    bundle_id: Option<String>,
    /// Sequence of this process's actual start (`WillLaunch` or `Carbon`), or `None` for a
    /// running process known only from a windowless activation.
    start_seq: Option<u64>,
    /// Timestamp of that actual start, used to bound retention of past-start evidence.
    start_at: Option<Instant>,
    carbon_reported: bool,
    state: State,
}

impl Process {
    fn earliest_seq(&self) -> Option<u64> {
        let pending_seq = match &self.state {
            State::Pending { events } => events.first().and_then(PendingEvent::seq),
            State::Resolved { window } => window.as_ref().map(|w| w.seq),
        };
        match (self.start_seq, pending_seq) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

#[derive(Debug)]
struct BundleStart {
    bundle_id: String,
    seq: u64,
}

/// Single authoritative timeline evaluator: replays a correlated announcement (if any) and
/// chronological per-PID events (including first-window admission) so late bundle identification
/// matches knowing the bundle upfront.
fn resolve_timeline(
    announcement: Option<Announcement>,
    events: &[PendingEvent],
    is_finder: bool,
) -> Option<Window> {
    let mut window = announcement.map(|a| Window::new(a.display, a.since, a.seq, false));
    for event in events {
        match event {
            PendingEvent::Started { display, at, seq } => {
                if window.is_none() {
                    window = Some(Window::new(display.clone(), *at, *seq, false));
                }
            }
            PendingEvent::Activated { display, at, seq } => {
                if !is_finder && window.as_ref().is_none_or(|w| !w.is_current(*at)) {
                    window = Some(Window::new(display.clone(), *at, *seq, true));
                }
            }
            PendingEvent::WindowOpened { at } => {
                if let Some(w) = window.as_mut().filter(|w| w.is_current(*at)) {
                    w.first_window.get_or_insert(*at);
                }
            }
        }
    }
    window
}

#[derive(Debug, Default)]
pub(super) struct Launches {
    next_seq: u64,
    unbound: Vec<Announcement>,
    processes: Vec<Process>,
    /// Latest start sequence per bundle, retained only while an older unidentified process exists.
    latest_bundle_starts: Vec<BundleStart>,
}

impl Launches {
    fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    fn latest_bundle_start(&self, bundle_id: &str) -> Option<u64> {
        self.latest_bundle_starts
            .iter()
            .find(|entry| entry.bundle_id == bundle_id)
            .map(|entry| entry.seq)
    }

    /// Retires placement windows for `bundle_id` created strictly before `seq`, keeping process
    /// records so an earlier-started PID cannot later claim a newer unbound announcement.
    fn supersede_bundle(&mut self, exclude_pid: Option<pid_t>, bundle_id: &str, seq: u64) {
        if let Some(entry) =
            self.latest_bundle_starts.iter_mut().find(|entry| entry.bundle_id == bundle_id)
        {
            entry.seq = entry.seq.max(seq);
        } else {
            self.latest_bundle_starts.push(BundleStart {
                bundle_id: bundle_id.to_owned(),
                seq,
            });
        }
        for process in &mut self.processes {
            if Some(process.pid) == exclude_pid || process.bundle_id.as_deref() != Some(bundle_id) {
                continue;
            }
            if let State::Resolved { window } = &mut process.state
                && window.as_ref().is_some_and(|w| w.seq < seq)
            {
                *window = None;
            }
        }
    }

    /// Enforces that a newer start of `bundle_id` replaces strictly older placement claims.
    /// Returns `None` if `seq` stays newest, or `Some(latest_seq)` if a newer start supersedes it.
    fn reconcile_bundle_start(&mut self, pid: pid_t, bundle_id: &str, seq: u64) -> Option<u64> {
        if let Some(latest_seq) = self.latest_bundle_start(bundle_id)
            && latest_seq > seq
        {
            return Some(latest_seq);
        }
        self.supersede_bundle(Some(pid), bundle_id, seq);
        None
    }

    /// Remembers `display` for an announced start, in place of what an earlier start of it left.
    fn announced(
        &mut self,
        pid: Option<pid_t>,
        bundle_id: Option<String>,
        display: String,
        now: Instant,
    ) {
        self.drop_old(now);
        let seq = self.next_seq();
        if let Some(bundle) = bundle_id.as_deref() {
            self.unbound.retain(|announcement| announcement.bundle_id != bundle);
            self.supersede_bundle(pid, bundle, seq);
        }
        if let Some(pid) = pid {
            self.forget(pid);
            self.processes.push(Process {
                pid,
                bundle_id,
                start_seq: Some(seq),
                start_at: Some(now),
                carbon_reported: false,
                state: State::Resolved {
                    window: Some(Window::new(display, now, seq, false)),
                },
            });
        } else if let Some(bundle_id) = bundle_id {
            self.unbound.push(Announcement {
                bundle_id,
                display,
                since: now,
                seq,
            });
        }
    }

    /// Keep a known process until its Carbon report or exit, and retain past-start evidence while
    /// it could still register against a newer unbound announcement.
    fn drop_old(&mut self, now: Instant) {
        self.processes.retain(|process| {
            !process.carbon_reported
                || match &process.state {
                    State::Resolved { window } => {
                        window.as_ref().is_some_and(|w| w.is_current(now))
                    }
                    State::Pending { events } => events
                        .last()
                        .is_some_and(|e| now.saturating_duration_since(e.at()) <= FIRST_WINDOW),
                }
                || process.start_seq.is_some_and(|seq| {
                    process
                        .start_at
                        .is_some_and(|at| now.saturating_duration_since(at) <= UNBOUND_ANNOUNCEMENT)
                        || self.unbound.iter().any(|announcement| announcement.seq > seq)
                })
        });
        self.unbound.retain(|announcement| {
            now.saturating_duration_since(announcement.since) <= UNBOUND_ANNOUNCEMENT
                || self.processes.iter().any(|process| {
                    matches!(
                        &process.state,
                        State::Pending { events }
                            if events.first().is_some_and(|e| {
                                e.seq().is_some_and(|seq| seq > announcement.seq)
                                    && e.at().saturating_duration_since(announcement.since)
                                        <= UNBOUND_ANNOUNCEMENT
                            })
                    )
                })
        });
        self.latest_bundle_starts.retain(|entry| {
            self.processes.iter().any(|process| {
                process.bundle_id.is_none()
                    && process.earliest_seq().is_some_and(|seq| seq < entry.seq)
            })
        });
    }

    fn take_announcement(
        &mut self,
        bundle_id: &str,
        earliest_seq: u64,
        earliest_at: Instant,
    ) -> Option<Announcement> {
        let at = self.unbound.iter().position(|a| a.bundle_id == bundle_id)?;
        // An announcement posted after this process's earliest event belongs to a later launch.
        if earliest_seq < self.unbound[at].seq {
            return None;
        }
        let announced = self.unbound.swap_remove(at);
        (earliest_at.saturating_duration_since(announced.since) <= UNBOUND_ANNOUNCEMENT)
            .then_some(announced)
    }

    /// Only a new attachment or a process report with a known bundle can claim an unbound
    /// announcement. Missing bundles leave pending state unresolved until a bundle is supplied.
    pub(super) fn identify(&mut self, pid: pid_t, bundle_id: Option<&str>, now: Instant) {
        self.drop_old(now);
        let Some(bundle) = bundle_id else {
            return;
        };
        if let Some(at) = self.processes.iter().position(|process| process.pid == pid) {
            if matches!(self.processes[at].state, State::Resolved { .. }) {
                if self.processes[at].bundle_id.is_none() {
                    self.processes[at].bundle_id = Some(bundle.to_owned());
                    if let Some(seq) = self.processes[at].start_seq
                        && let Some(latest) = self.reconcile_bundle_start(pid, bundle, seq)
                        && let Some(process) = self.processes.iter_mut().find(|p| p.pid == pid)
                        && let State::Resolved { window } = &mut process.state
                        && window.as_ref().is_some_and(|w| w.seq < latest)
                    {
                        *window = None;
                    }
                }
                return;
            }
            let mut process = self.processes.swap_remove(at);
            if let State::Pending { events } = process.state {
                let earliest_at = events.first().map_or(now, PendingEvent::at);
                let earliest_seq =
                    events.first().and_then(PendingEvent::seq).unwrap_or_else(|| self.next_seq());
                let announced = self.take_announcement(bundle, earliest_seq, earliest_at);
                if let Some(ref announcement) = announced {
                    process.start_seq = Some(announcement.seq);
                    process.start_at = Some(announcement.since);
                }
                let mut window = resolve_timeline(announced, &events, bundle == FINDER);
                let superseded_by = match process.start_seq {
                    Some(seq) => self.reconcile_bundle_start(pid, bundle, seq),
                    None => self.latest_bundle_start(bundle),
                };
                if let Some(latest) = superseded_by
                    && window.as_ref().is_some_and(|w| w.seq < latest)
                {
                    window = None;
                }
                process.bundle_id = Some(bundle.to_owned());
                process.state = State::Resolved { window };
            }
            self.processes.push(process);
            return;
        }

        let claim_seq = self.next_seq();
        if let Some(announced) = self.take_announcement(bundle, claim_seq, now) {
            let seq = announced.seq;
            let window = self
                .reconcile_bundle_start(pid, bundle, seq)
                .is_none()
                .then(|| Window::new(announced.display, announced.since, seq, false));
            self.processes.push(Process {
                pid,
                bundle_id: Some(bundle.to_owned()),
                start_seq: Some(seq),
                start_at: Some(announced.since),
                carbon_reported: false,
                state: State::Resolved { window },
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
        if let Some(at) = self.processes.iter().position(|p| p.pid == pid) {
            let first_report = !self.processes[at].carbon_reported;
            if !first_report {
                if let Some(bundle) = bundle_id.as_deref() {
                    let existing_start = self.processes[at].start_seq;
                    let newer_unbound = self
                        .unbound
                        .iter()
                        .any(|a| a.bundle_id == bundle && existing_start.is_none_or(|s| a.seq > s));
                    if newer_unbound {
                        let claim_seq = self.next_seq();
                        if let Some(announced) = self.take_announcement(bundle, claim_seq, now) {
                            let seq = announced.seq;
                            let window =
                                self.reconcile_bundle_start(pid, bundle, seq).is_none().then(
                                    || Window::new(announced.display, announced.since, seq, false),
                                );
                            if let Some(process) = self.processes.iter_mut().find(|p| p.pid == pid)
                            {
                                process.bundle_id = Some(bundle.to_owned());
                                process.start_seq = Some(seq);
                                process.start_at = Some(announced.since);
                                process.state = State::Resolved { window };
                            }
                        }
                    }
                }
                return;
            }
            let had_start = self.processes[at].start_seq.is_some();
            let event_seq = self.next_seq();
            let new_seq = (!had_start).then_some(event_seq);
            let process = &mut self.processes[at];
            process.carbon_reported = true;
            if let Some(seq) = new_seq {
                process.start_seq = Some(seq);
                process.start_at = Some(now);
            }
            match &mut process.state {
                State::Resolved { window } => {
                    let newly_bundled = process.bundle_id.is_none() && bundle_id.is_some();
                    if newly_bundled {
                        process.bundle_id = bundle_id;
                    }
                    if !had_start
                        && window.is_none()
                        && let Some(display) = display
                    {
                        *window = Some(Window::new(display, now, event_seq, false));
                    }
                    let resolved_bundle = process.bundle_id.clone();
                    let resolved_seq = process.start_seq;
                    if (new_seq.is_some() || newly_bundled)
                        && let (Some(bundle), Some(seq)) =
                            (resolved_bundle.as_deref(), resolved_seq)
                        && let Some(latest) = self.reconcile_bundle_start(pid, bundle, seq)
                        && let Some(process) = self.processes.iter_mut().find(|p| p.pid == pid)
                        && let State::Resolved { window } = &mut process.state
                        && window.as_ref().is_some_and(|w| w.seq < latest)
                    {
                        *window = None;
                    }
                }
                State::Pending { events } => {
                    if let Some(display) = display {
                        events.push(PendingEvent::Started {
                            display,
                            at: now,
                            seq: event_seq,
                        });
                    }
                    if let Some(bundle) = bundle_id.as_deref() {
                        self.identify(pid, Some(bundle), now);
                    }
                }
            }
            return;
        }

        let event_seq = self.next_seq();
        if let Some(bundle) = bundle_id {
            let (window, seq, start_at) =
                if let Some(announced) = self.take_announcement(&bundle, event_seq, now) {
                    (
                        Window::new(announced.display, announced.since, announced.seq, false),
                        announced.seq,
                        announced.since,
                    )
                } else if let Some(display) = display {
                    (Window::new(display, now, event_seq, false), event_seq, now)
                } else {
                    return;
                };
            let window = self.reconcile_bundle_start(pid, &bundle, seq).is_none().then_some(window);
            self.processes.push(Process {
                pid,
                bundle_id: Some(bundle),
                start_seq: Some(seq),
                start_at: Some(start_at),
                carbon_reported: true,
                state: State::Resolved { window },
            });
        } else if let Some(display) = display {
            self.processes.push(Process {
                pid,
                bundle_id: None,
                start_seq: Some(event_seq),
                start_at: Some(now),
                carbon_reported: true,
                state: State::Pending {
                    events: vec![PendingEvent::Started {
                        display,
                        at: now,
                        seq: event_seq,
                    }],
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
        let event_seq = self.next_seq();
        if let Some(process) = self.processes.iter_mut().find(|p| p.pid == pid) {
            if process.bundle_id.as_deref() == Some(FINDER) {
                return;
            }
            match &mut process.state {
                State::Resolved { window } => {
                    if window.as_ref().is_none_or(|w| !w.is_current(now)) {
                        *window = Some(Window::new(display, now, event_seq, true));
                    }
                    if process.bundle_id.is_none() && bundle_id.is_some() {
                        process.bundle_id = bundle_id;
                    }
                }
                State::Pending { events } => {
                    events.push(PendingEvent::Activated {
                        display,
                        at: now,
                        seq: event_seq,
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
                window: Some(Window::new(display, now, event_seq, true)),
            }
        } else {
            State::Pending {
                events: vec![PendingEvent::Activated {
                    display,
                    at: now,
                    seq: event_seq,
                }],
            }
        };
        self.processes.push(Process {
            pid,
            bundle_id,
            start_seq: None,
            start_at: None,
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
        let process = self.processes.iter_mut().find(|process| process.pid == pid)?;
        let is_finder = bundle_id.or(process.bundle_id.as_deref()) == Some(FINDER);
        match &mut process.state {
            State::Resolved { window } => {
                let window = window
                    .as_mut()
                    .filter(|w| w.is_current(now) && (!w.from_activation || !is_finder))?;
                window.first_window.get_or_insert(now);
                Some(window.display.clone())
            }
            State::Pending { events } => {
                let window =
                    resolve_timeline(None, events, is_finder).filter(|w| w.is_current(now))?;
                events.push(PendingEvent::WindowOpened { at: now });
                Some(window.display)
            }
        }
    }

    pub(super) fn forget(&mut self, pid: pid_t) {
        self.processes.retain(|process| process.pid != pid);
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.unbound.is_empty() && self.processes.is_empty() && self.latest_bundle_starts.is_empty()
    }

    /// Lets `by` pass for every remembered start.
    #[cfg(test)]
    pub(super) fn age(&mut self, by: Duration) {
        for announcement in &mut self.unbound {
            announcement.since -= by;
        }
        for process in &mut self.processes {
            process.start_at = process.start_at.map(|at| at - by);
            match &mut process.state {
                State::Resolved { window } => {
                    if let Some(window) = window {
                        window.since -= by;
                        window.first_window = window.first_window.map(|first| first - by);
                    }
                }
                State::Pending { events } => {
                    for event in events {
                        event.age(by);
                    }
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
