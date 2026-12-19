// Modified in the Hajarat/rift fork, December 2026: new file.
//! Opens an app's first windows on the display in use when the app was started.
//!
//! Many apps reopen where they were last closed, and a fast one can already have changed the
//! active display by the time its window is known. So the display is remembered at the earliest
//! signal of the start, and the windows that follow are moved there.

use std::collections::HashMap;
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
/// Cap on retired unattached PID summaries so long-lived sessions stay bounded in memory
/// while never expiring process-existence evidence on the 120 s announcement timer.
const MAX_PRIOR_PROCS: usize = 4096;

/// One placement window: 15 s until the first standard window, then 1.5 s after it.
#[derive(Debug, Clone)]
struct Window {
    display: String,
    since: Instant,
    /// Arrival sequence of the event that opened this placement window.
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

/// Chronological event recorded by `Launches`.
#[derive(Debug)]
enum LaunchEvent {
    Announced {
        seq: u64,
        at: Instant,
        pid: Option<pid_t>,
        bundle_id: Option<String>,
        display: String,
    },
    Reported {
        seq: u64,
        at: Instant,
        pid: pid_t,
        bundle_id: Option<String>,
        display: Option<String>,
    },
    Activated {
        seq: u64,
        at: Instant,
        pid: pid_t,
        display: String,
    },
    Registered {
        seq: u64,
        at: Instant,
        pid: pid_t,
    },
    WindowOpened {
        seq: u64,
        at: Instant,
        pid: pid_t,
    },
    /// Preserves the chronological superseding point of a retired/exited launch while an older
    /// unidentified process still exists in `events`.
    Superseded {
        seq: u64,
        at: Instant,
        bundle_id: String,
    },
}

impl LaunchEvent {
    fn seq(&self) -> u64 {
        match *self {
            Self::Announced { seq, .. }
            | Self::Reported { seq, .. }
            | Self::Activated { seq, .. }
            | Self::Registered { seq, .. }
            | Self::WindowOpened { seq, .. }
            | Self::Superseded { seq, .. } => seq,
        }
    }

    fn at(&self) -> Instant {
        match *self {
            Self::Announced { at, .. }
            | Self::Reported { at, .. }
            | Self::Activated { at, .. }
            | Self::Registered { at, .. }
            | Self::WindowOpened { at, .. }
            | Self::Superseded { at, .. } => at,
        }
    }

    fn pid(&self) -> Option<pid_t> {
        match *self {
            Self::Announced { pid, .. } => pid,
            Self::Reported { pid, .. }
            | Self::Activated { pid, .. }
            | Self::Registered { pid, .. }
            | Self::WindowOpened { pid, .. } => Some(pid),
            Self::Superseded { .. } => None,
        }
    }

    #[cfg(test)]
    fn age(&mut self, by: Duration) {
        match self {
            Self::Announced { at, .. }
            | Self::Reported { at, .. }
            | Self::Activated { at, .. }
            | Self::Registered { at, .. }
            | Self::WindowOpened { at, .. }
            | Self::Superseded { at, .. } => *at -= by,
        }
    }
}

/// Summary of a previously observed process whose expired events were pruned from `events`.
#[derive(Debug, Clone, Copy)]
struct PriorProc {
    first_seq: u64,
    last_report_seq: Option<u64>,
    started: bool,
    carbon_reported: bool,
    had_claim: bool,
}

#[derive(Debug, Clone)]
struct EvalProc {
    first_seq: u64,
    last_report_seq: Option<u64>,
    started: bool,
    carbon_reported: bool,
    had_claim: bool,
    window: Option<Window>,
}

struct Evaluated {
    /// Bundle-only `Announced` event `seq` -> the `pid` that claimed it in Pass 1.
    bound_announcements: HashMap<u64, pid_t>,
    /// Event `seq` -> `bundle_id` for every event that superseded older windows in Pass 2.
    supersedes: HashMap<u64, String>,
    procs: HashMap<pid_t, EvalProc>,
}

/// Executable event-order launch tracker.
///
/// Rather than eagerly folding signals into mutable per-PID records before bundle identities are
/// known, `Launches` keeps the chronological event log (`events`) together with known per-PID
/// bundle IDs (`bundles`) and count-bounded retired summaries (`prior_procs`), and evaluates the
/// placement state in two pure passes:
/// 1. Correlate each bundle-only `WillLaunch` announcement to the first eligible post-announcement
///    `Reported` or `Registered` process of that bundle within `UNBOUND_ANNOUNCEMENT` (120 s).
/// 2. Replay all events in arrival order with final known bundles and bound announcements.
#[derive(Debug, Default)]
pub(super) struct Launches {
    next_seq: u64,
    bundles: HashMap<pid_t, String>,
    prior_procs: HashMap<pid_t, PriorProc>,
    events: Vec<LaunchEvent>,
}

impl Launches {
    fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    fn record_bundle(&mut self, pid: pid_t, bundle_id: &str) {
        self.bundles.entry(pid).or_insert_with(|| bundle_id.to_owned());
    }

    fn resolved_bundle<'a>(
        &'a self,
        pid: Option<pid_t>,
        event_bundle: Option<&'a str>,
    ) -> Option<&'a str> {
        event_bundle.or_else(|| pid.and_then(|p| self.bundles.get(&p).map(String::as_str)))
    }

    fn supersede(
        procs: &mut HashMap<pid_t, EvalProc>,
        bundles: &HashMap<pid_t, String>,
        exclude_pid: Option<pid_t>,
        bundle: &str,
    ) {
        for (&pid, proc_state) in procs.iter_mut() {
            if Some(pid) != exclude_pid && bundles.get(&pid).map(String::as_str) == Some(bundle) {
                proc_state.window = None;
            }
        }
    }

    /// Pure two-pass evaluator over the chronological event log and known bundles.
    fn evaluate(&self) -> Evaluated {
        // Pass 1: correlate bundle-only `Announced` events to their owning PIDs.
        let mut pending_unbound: HashMap<&str, (u64, Instant)> = HashMap::new();
        let mut bound_announcements: HashMap<u64, pid_t> = HashMap::new();
        let mut seen_seq: HashMap<pid_t, u64> =
            self.prior_procs.iter().map(|(&pid, p)| (pid, p.first_seq)).collect();
        let mut first_at_in_events: HashMap<pid_t, Instant> = HashMap::new();
        let mut last_report_seq: HashMap<pid_t, u64> = self
            .prior_procs
            .iter()
            .filter_map(|(&pid, p)| p.last_report_seq.map(|s| (pid, s)))
            .collect();
        let mut has_started: HashMap<pid_t, bool> = self
            .prior_procs
            .iter()
            .filter(|(_, p)| p.started)
            .map(|(&pid, _)| (pid, true))
            .collect();

        for event in &self.events {
            match event {
                LaunchEvent::Announced { seq, at, pid, bundle_id, .. } => {
                    let bundle = self.resolved_bundle(*pid, bundle_id.as_deref());
                    if let Some(b) = bundle {
                        pending_unbound.remove(b);
                    }
                    if let Some(p) = *pid {
                        seen_seq.entry(p).or_insert(*seq);
                        first_at_in_events.entry(p).or_insert(*at);
                        has_started.insert(p, true);
                        last_report_seq.remove(&p);
                    } else if let Some(b) = bundle {
                        pending_unbound.insert(b, (*seq, *at));
                    }
                }
                LaunchEvent::Reported { seq, at, pid, bundle_id, .. } => {
                    let prior_seen = seen_seq.get(pid).copied();
                    let prior_report = last_report_seq.get(pid).copied();
                    let earliest_at = *first_at_in_events.entry(*pid).or_insert(*at);
                    seen_seq.entry(*pid).or_insert(*seq);
                    last_report_seq.insert(*pid, *seq);

                    let Some(b) = self.resolved_bundle(Some(*pid), bundle_id.as_deref()) else {
                        continue;
                    };
                    let Some(&(a_seq, a_at)) = pending_unbound.get(b) else {
                        continue;
                    };
                    let brand_new =
                        prior_seen.is_none_or(|s| s > a_seq) && !has_started.contains_key(pid);
                    let reused_after_announce = prior_report.is_some_and(|r| r < a_seq);
                    if brand_new || reused_after_announce {
                        let ref_at = if brand_new { earliest_at } else { *at };
                        pending_unbound.remove(b);
                        if ref_at.saturating_duration_since(a_at) <= UNBOUND_ANNOUNCEMENT {
                            bound_announcements.insert(a_seq, *pid);
                            has_started.insert(*pid, true);
                        }
                    }
                }
                LaunchEvent::Activated { seq, at, pid, .. } => {
                    seen_seq.entry(*pid).or_insert(*seq);
                    first_at_in_events.entry(*pid).or_insert(*at);
                }
                LaunchEvent::Registered { seq, at, pid } => {
                    let prior_seen = seen_seq.get(pid).copied();
                    let earliest_at = *first_at_in_events.entry(*pid).or_insert(*at);
                    seen_seq.entry(*pid).or_insert(*seq);

                    let Some(b) = self.bundles.get(pid).map(String::as_str) else {
                        continue;
                    };
                    let Some(&(a_seq, a_at)) = pending_unbound.get(b) else {
                        continue;
                    };
                    if prior_seen.is_none_or(|s| s > a_seq) && !has_started.contains_key(pid) {
                        pending_unbound.remove(b);
                        if earliest_at.saturating_duration_since(a_at) <= UNBOUND_ANNOUNCEMENT {
                            bound_announcements.insert(a_seq, *pid);
                            has_started.insert(*pid, true);
                        }
                    }
                }
                LaunchEvent::WindowOpened { .. } => {}
                LaunchEvent::Superseded { bundle_id, .. } => {
                    pending_unbound.remove(bundle_id.as_str());
                }
            }
        }

        // Pass 2: replay events in arrival order with final known bundles and bound announcements.
        let mut procs: HashMap<pid_t, EvalProc> = self
            .prior_procs
            .iter()
            .map(|(&pid, p)| {
                (pid, EvalProc {
                    first_seq: p.first_seq,
                    last_report_seq: p.last_report_seq,
                    started: p.started,
                    carbon_reported: p.carbon_reported,
                    had_claim: p.had_claim,
                    window: None,
                })
            })
            .collect();

        let mut supersedes: HashMap<u64, String> = HashMap::new();
        for event in &self.events {
            match event {
                LaunchEvent::Superseded { seq, bundle_id, .. } => {
                    supersedes.insert(*seq, bundle_id.clone());
                    Self::supersede(&mut procs, &self.bundles, None, bundle_id);
                }
                LaunchEvent::Announced {
                    seq,
                    at,
                    pid,
                    bundle_id,
                    display,
                } => {
                    let owner = pid.or_else(|| bound_announcements.get(seq).copied());
                    let bundle = self.resolved_bundle(owner, bundle_id.as_deref());
                    if let Some(b) = bundle {
                        supersedes.insert(*seq, b.to_owned());
                        Self::supersede(&mut procs, &self.bundles, owner, b);
                    }
                    if let Some(p) = owner {
                        let entry = procs.entry(p).or_insert(EvalProc {
                            first_seq: *seq,
                            last_report_seq: None,
                            started: true,
                            carbon_reported: false,
                            had_claim: true,
                            window: None,
                        });
                        entry.started = true;
                        entry.carbon_reported = false;
                        entry.had_claim = true;
                        entry.window = Some(Window::new(display.clone(), *at, *seq, false));
                    }
                }
                LaunchEvent::Reported {
                    seq,
                    at,
                    pid,
                    bundle_id,
                    display,
                } => {
                    let bundle = self.resolved_bundle(Some(*pid), bundle_id.as_deref());
                    if let Some(proc_state) = procs.get_mut(pid) {
                        let was_started = proc_state.started;
                        let had_claim = proc_state.had_claim;
                        let first_report = !proc_state.carbon_reported;
                        proc_state.carbon_reported = true;
                        proc_state.last_report_seq = Some(*seq);
                        if !first_report {
                            continue;
                        }
                        if !was_started && !had_claim {
                            proc_state.started = true;
                            if let Some(d) = display {
                                proc_state.had_claim = true;
                                proc_state.window = Some(Window::new(d.clone(), *at, *seq, false));
                            }
                            if let Some(b) = bundle {
                                supersedes.insert(*seq, b.to_owned());
                                Self::supersede(&mut procs, &self.bundles, Some(*pid), b);
                            }
                        } else {
                            let still_has_window = proc_state.window.is_some();
                            proc_state.started = true;
                            if !was_started
                                && still_has_window
                                && let Some(b) = bundle
                            {
                                supersedes.insert(*seq, b.to_owned());
                                Self::supersede(&mut procs, &self.bundles, Some(*pid), b);
                            }
                        }
                    } else if let Some(d) = display {
                        if let Some(b) = bundle {
                            supersedes.insert(*seq, b.to_owned());
                            Self::supersede(&mut procs, &self.bundles, Some(*pid), b);
                        }
                        procs.insert(*pid, EvalProc {
                            first_seq: *seq,
                            last_report_seq: Some(*seq),
                            started: true,
                            carbon_reported: true,
                            had_claim: true,
                            window: Some(Window::new(d.clone(), *at, *seq, false)),
                        });
                    }
                }
                LaunchEvent::Activated { seq, at, pid, display } => {
                    if self.bundles.get(pid).map(String::as_str) == Some(FINDER) {
                        continue;
                    }
                    let entry = procs.entry(*pid).or_insert(EvalProc {
                        first_seq: *seq,
                        last_report_seq: None,
                        started: false,
                        carbon_reported: false,
                        had_claim: false,
                        window: None,
                    });
                    if entry.window.as_ref().is_none_or(|w| !w.is_current(*at)) {
                        entry.had_claim = true;
                        entry.window = Some(Window::new(display.clone(), *at, *seq, true));
                    }
                }
                LaunchEvent::Registered { .. } => {}
                LaunchEvent::WindowOpened { at, pid, .. } => {
                    if let Some(proc_state) = procs.get_mut(pid)
                        && let Some(w) = proc_state.window.as_mut().filter(|w| w.is_current(*at))
                    {
                        w.first_window.get_or_insert(*at);
                    }
                }
            }
        }

        Evaluated {
            bound_announcements,
            supersedes,
            procs,
        }
    }

    fn has_unidentified_start_after(&self, after_seq: u64) -> bool {
        self.events.iter().any(|event| match event {
            LaunchEvent::Announced {
                seq,
                pid: Some(p),
                bundle_id: None,
                ..
            }
            | LaunchEvent::Reported {
                seq, pid: p, bundle_id: None, ..
            } => *seq > after_seq && !self.bundles.contains_key(p),
            _ => false,
        })
    }

    /// Prunes quiescent events into count-bounded `prior_procs` summaries while preserving every
    /// fact that could still affect a future identification, activation, or announcement match.
    fn gc(&mut self, now: Instant) {
        if self.events.is_empty() {
            return;
        }
        let eval = self.evaluate();

        let mut pid_last_at: HashMap<pid_t, Instant> = HashMap::new();
        for event in &self.events {
            if let Some(p) = event.pid() {
                let at = event.at();
                pid_last_at.entry(p).and_modify(|last| *last = (*last).max(at)).or_insert(at);
            }
        }

        let mut retire_pids: HashMap<pid_t, bool> = HashMap::new();
        for (&pid, &last_at) in &pid_last_at {
            let Some(proc_state) = eval.procs.get(&pid) else {
                if now.saturating_duration_since(last_at) > UNBOUND_ANNOUNCEMENT {
                    retire_pids.insert(pid, true);
                }
                continue;
            };
            if proc_state.window.as_ref().is_some_and(|w| w.is_current(now)) {
                continue;
            }
            if !self.bundles.contains_key(&pid) {
                if now.saturating_duration_since(last_at) <= UNBOUND_ANNOUNCEMENT {
                    continue;
                }
                let could_supersede_active = eval.procs.iter().any(|(&other, other_state)| {
                    other != pid
                        && other_state
                            .window
                            .as_ref()
                            .is_some_and(|w| w.is_current(now) && w.seq < proc_state.first_seq)
                });
                if could_supersede_active {
                    continue;
                }
            }
            retire_pids.insert(pid, true);
            self.prior_procs.insert(pid, PriorProc {
                first_seq: proc_state.first_seq,
                last_report_seq: proc_state.last_report_seq,
                started: proc_state.started,
                carbon_reported: proc_state.carbon_reported,
                had_claim: proc_state.had_claim,
            });
        }

        let mut kept = Vec::with_capacity(self.events.len());
        let events = std::mem::take(&mut self.events);
        for event in events {
            let owner = match &event {
                LaunchEvent::Announced { seq, pid, .. } => {
                    pid.or_else(|| eval.bound_announcements.get(seq).copied())
                }
                _ => event.pid(),
            };
            if let Some(pid) = owner
                && retire_pids.contains_key(&pid)
            {
                if let Some(bundle_id) = eval.supersedes.get(&event.seq()) {
                    kept.push(LaunchEvent::Superseded {
                        seq: event.seq(),
                        at: event.at(),
                        bundle_id: bundle_id.clone(),
                    });
                }
                continue;
            }
            kept.push(event);
        }

        let mut drop_unbound = vec![false; kept.len()];
        for (idx, event) in kept.iter().enumerate() {
            if let LaunchEvent::Announced {
                seq,
                at,
                pid: None,
                bundle_id: Some(_),
                ..
            } = event
                && !eval.bound_announcements.contains_key(seq)
                && now.saturating_duration_since(*at) > UNBOUND_ANNOUNCEMENT
            {
                let has_matching_candidate = kept[idx + 1..].iter().any(|later| {
                    later.pid().is_some()
                        && later.at().saturating_duration_since(*at) <= UNBOUND_ANNOUNCEMENT
                });
                if !has_matching_candidate {
                    drop_unbound[idx] = true;
                }
            }
        }

        // Convert expired unbound announcements to Superseded, then keep Superseded markers only
        // while at least one earlier non-Superseded event remains in `events`.
        let mut compacted = Vec::with_capacity(kept.len());
        for (idx, event) in kept.into_iter().enumerate() {
            if drop_unbound[idx] {
                if let LaunchEvent::Announced {
                    seq,
                    at,
                    bundle_id: Some(bundle_id),
                    ..
                } = event
                {
                    compacted.push(LaunchEvent::Superseded { seq, at, bundle_id });
                }
            } else {
                compacted.push(event);
            }
        }
        let earliest_live_seq = compacted
            .iter()
            .filter(|e| !matches!(e, LaunchEvent::Superseded { .. }))
            .map(LaunchEvent::seq)
            .min();
        for event in compacted {
            if let LaunchEvent::Superseded { seq, .. } = event
                && !earliest_live_seq.is_some_and(|first| first < seq)
            {
                continue;
            }
            self.events.push(event);
        }

        while self.prior_procs.len() > MAX_PRIOR_PROCS {
            let oldest = self
                .prior_procs
                .iter()
                .filter(|(pid, _)| !self.events.iter().any(|e| e.pid() == Some(**pid)))
                .min_by_key(|(_, p)| p.first_seq)
                .map(|(&pid, _)| pid);
            let Some(pid) = oldest else {
                break;
            };
            self.prior_procs.remove(&pid);
        }

        self.bundles.retain(|pid, _| {
            self.prior_procs.contains_key(pid) || self.events.iter().any(|e| e.pid() == Some(*pid))
        });
    }

    /// Remembers `display` for an announced start, in place of what an earlier start of it left.
    fn announced(
        &mut self,
        pid: Option<pid_t>,
        bundle_id: Option<String>,
        display: String,
        now: Instant,
    ) {
        self.gc(now);
        if let (Some(p), Some(b)) = (pid, bundle_id.as_deref()) {
            self.record_bundle(p, b);
        }
        let seq = self.next_seq();
        self.events.push(LaunchEvent::Announced {
            seq,
            at: now,
            pid,
            bundle_id,
            display,
        });
    }

    /// Only a new attachment or a process report with a known bundle can claim an unbound
    /// announcement. Missing bundles leave pending state unresolved until a bundle is supplied.
    pub(super) fn identify(&mut self, pid: pid_t, bundle_id: Option<&str>, now: Instant) {
        self.gc(now);
        let Some(bundle) = bundle_id else {
            return;
        };
        self.record_bundle(pid, bundle);
        let has_event_or_prior =
            self.prior_procs.contains_key(&pid) || self.events.iter().any(|e| e.pid() == Some(pid));
        let has_pending_announcement = self.events.iter().any(|e| {
            matches!(
                e,
                LaunchEvent::Announced { pid: None, bundle_id: Some(b), .. } if b == bundle
            )
        });
        if has_event_or_prior || has_pending_announcement {
            let seq = self.next_seq();
            self.events.push(LaunchEvent::Registered { seq, at: now, pid });
        } else {
            // An ordinary attach with no launch events or announcements keeps `bundles` clean.
            self.bundles.remove(&pid);
        }
    }

    /// True only when `pid` is settled as Finder or inside a current window that no later
    /// unidentified start can retroactively supersede.
    fn ignores_activation(&self, pid: pid_t, now: Instant) -> bool {
        let Some(bundle) = self.bundles.get(&pid).map(String::as_str) else {
            return false;
        };
        if bundle == FINDER {
            return true;
        }
        let eval = self.evaluate();
        let Some(window) = eval.procs.get(&pid).and_then(|p| p.window.as_ref()) else {
            return false;
        };
        window.is_current(now) && !self.has_unidentified_start_after(window.seq)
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
        self.gc(now);
        let known_pid =
            self.prior_procs.contains_key(&pid) || self.events.iter().any(|e| e.pid() == Some(pid));
        let has_unbound = self.events.iter().any(|e| match e {
            LaunchEvent::Announced {
                pid: None, bundle_id: Some(b), ..
            } => bundle_id.as_deref().is_none_or(|target| target == b),
            _ => false,
        });
        if display.is_none() && !known_pid && !has_unbound {
            return;
        }
        if let Some(b) = bundle_id.as_deref() {
            self.record_bundle(pid, b);
        }
        let seq = self.next_seq();
        self.events.push(LaunchEvent::Reported {
            seq,
            at: now,
            pid,
            bundle_id,
            display,
        });
    }

    /// A windowless process came to the front on `display`.
    fn activated(&mut self, pid: pid_t, bundle_id: Option<String>, display: String, now: Instant) {
        self.gc(now);
        if bundle_id.as_deref() == Some(FINDER)
            || self.bundles.get(&pid).map(String::as_str) == Some(FINDER)
        {
            return;
        }
        if let Some(b) = bundle_id.as_deref() {
            self.record_bundle(pid, b);
        }
        let seq = self.next_seq();
        self.events.push(LaunchEvent::Activated { seq, at: now, pid, display });
    }

    /// The display for a window `pid` just opened. The first one starts the time for the rest.
    fn window_opened(
        &mut self,
        pid: pid_t,
        bundle_id: Option<&str>,
        now: Instant,
    ) -> Option<String> {
        let eval = self.evaluate();
        let window = eval.procs.get(&pid)?.window.as_ref().filter(|w| w.is_current(now))?;
        let is_finder =
            bundle_id.or_else(|| self.bundles.get(&pid).map(String::as_str)) == Some(FINDER);
        if window.from_activation && is_finder {
            return None;
        }
        let display = window.display.clone();
        let seq = self.next_seq();
        self.events.push(LaunchEvent::WindowOpened { seq, at: now, pid });
        Some(display)
    }

    pub(super) fn forget(&mut self, pid: pid_t) {
        let eval = self.evaluate();
        let events = std::mem::take(&mut self.events);
        let mut compacted = Vec::with_capacity(events.len());
        for event in events {
            let owner = match &event {
                LaunchEvent::Announced { seq, pid: ev_pid, .. } => {
                    ev_pid.or_else(|| eval.bound_announcements.get(seq).copied())
                }
                _ => event.pid(),
            };
            if owner == Some(pid) {
                if let Some(bundle_id) = eval.supersedes.get(&event.seq()) {
                    compacted.push(LaunchEvent::Superseded {
                        seq: event.seq(),
                        at: event.at(),
                        bundle_id: bundle_id.clone(),
                    });
                }
                continue;
            }
            compacted.push(event);
        }
        let earliest_live_seq = compacted
            .iter()
            .filter(|e| !matches!(e, LaunchEvent::Superseded { .. }))
            .map(LaunchEvent::seq)
            .min();
        for event in compacted {
            if let LaunchEvent::Superseded { seq, .. } = event
                && !earliest_live_seq.is_some_and(|first| first < seq)
            {
                continue;
            }
            self.events.push(event);
        }
        self.prior_procs.remove(&pid);
        self.bundles.remove(&pid);
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.events.is_empty() && self.prior_procs.is_empty() && self.bundles.is_empty()
    }

    /// Lets `by` pass for every remembered start.
    #[cfg(test)]
    pub(super) fn age(&mut self, by: Duration) {
        for event in &mut self.events {
            event.age(by);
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
