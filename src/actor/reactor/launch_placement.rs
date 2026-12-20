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
/// Cap on remembered processes without live events.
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
struct LaunchEvent {
    seq: u64,
    at: Instant,
    kind: EventKind,
}

#[derive(Debug)]
enum EventKind {
    Announced {
        pid: Option<pid_t>,
        bundle_id: Option<String>,
        display: String,
    },
    Reported {
        pid: pid_t,
        bundle_id: Option<String>,
        display: Option<String>,
    },
    Activated {
        pid: pid_t,
        display: String,
    },
    Registered {
        pid: pid_t,
    },
    WindowOpened {
        pid: pid_t,
    },
    /// Preserves the superseding point of a retired/exited launch while an earlier event remains.
    Superseded {
        bundle_id: String,
        clears_unbound: bool,
    },
}

impl LaunchEvent {
    fn pid(&self) -> Option<pid_t> {
        match self.kind {
            EventKind::Announced { pid, .. } => pid,
            EventKind::Reported { pid, .. }
            | EventKind::Activated { pid, .. }
            | EventKind::Registered { pid }
            | EventKind::WindowOpened { pid } => Some(pid),
            EventKind::Superseded { .. } => None,
        }
    }

    fn remap_pid(&mut self, from: pid_t, to: pid_t) {
        match &mut self.kind {
            EventKind::Announced { pid: Some(p), .. }
            | EventKind::Reported { pid: p, .. }
            | EventKind::Activated { pid: p, .. }
            | EventKind::Registered { pid: p }
            | EventKind::WindowOpened { pid: p }
                if *p == from =>
            {
                *p = to;
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
struct EvalProc {
    first_seq: u64,
    last_report_seq: Option<u64>,
    started: bool,
    seen_only: bool,
    claim_seq: Option<u64>,
    window: Option<Window>,
}

struct Evaluated {
    /// Bundle-only `Announced` event `seq` -> the `pid` that claimed it in Pass 1.
    bound_announcements: HashMap<u64, pid_t>,
    /// Unbound bundle-only announcements still waiting (`bundle_id` -> `(seq, at)`).
    pending_unbound: HashMap<String, (u64, Instant)>,
    /// Event `seq` -> `(bundle_id, clears_unbound)` for every event that superseded older windows in Pass 2.
    supersedes: HashMap<u64, (String, bool)>,
    procs: HashMap<pid_t, EvalProc>,
}

/// Executable event-order launch tracker.
///
/// Keeps the chronological event log (`events`) together with known per-PID bundle IDs (`bundles`)
/// and count-bounded retired summaries (`prior_procs`), and evaluates placement state in two pure
/// passes:
/// 1. Correlate each bundle-only `WillLaunch` announcement to the first eligible post-announcement
///    `Reported` or `Registered` process of that bundle within `UNBOUND_ANNOUNCEMENT` (120 s).
/// 2. Replay all events in arrival order with final known bundles and bound announcements.
#[derive(Debug, Default)]
pub(super) struct Launches {
    next_seq: u64,
    next_tombstone: pid_t,
    bundles: HashMap<pid_t, String>,
    prior_procs: HashMap<pid_t, EvalProc>,
    events: Vec<LaunchEvent>,
}

impl Launches {
    fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    fn next_tombstone(&mut self) -> pid_t {
        self.next_tombstone = self.next_tombstone.wrapping_sub(1);
        if self.next_tombstone >= 0 {
            self.next_tombstone = -1;
        }
        self.next_tombstone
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
        at_seq: u64,
    ) {
        for (&pid, proc_state) in procs.iter_mut() {
            if Some(pid) != exclude_pid && bundles.get(&pid).map(String::as_str) == Some(bundle) {
                if proc_state.window.as_ref().is_some_and(|w| w.seq < at_seq) {
                    proc_state.window = None;
                }
                if proc_state.claim_seq.is_some_and(|c| c < at_seq) {
                    proc_state.claim_seq = None;
                }
            }
        }
    }

    fn evaluate(&self) -> Evaluated { self.evaluate_until(self.events.len()) }

    fn evaluate_until(&self, limit: usize) -> Evaluated {
        // Pass 1: correlate bundle-only `Announced` events to their owning PIDs.
        let mut pending_unbound: HashMap<&str, (u64, Instant)> = HashMap::new();
        let mut bound_announcements: HashMap<u64, pid_t> = HashMap::new();
        let mut cleared_unbound_reports: std::collections::HashSet<u64> =
            std::collections::HashSet::new();
        let mut seen_seq: HashMap<pid_t, u64> =
            self.prior_procs.iter().map(|(&pid, p)| (pid, p.first_seq)).collect();
        let mut first_at_in_events: HashMap<pid_t, Instant> = HashMap::new();
        let mut last_report_seq: HashMap<pid_t, u64> = self
            .prior_procs
            .iter()
            .filter_map(|(&pid, p)| p.last_report_seq.map(|s| (pid, s)))
            .collect();
        let mut has_started: std::collections::HashSet<pid_t> = self
            .prior_procs
            .iter()
            .filter(|(_, p)| p.started)
            .map(|(&pid, _)| pid)
            .collect();

        for event in &self.events {
            let (seq, at) = (event.seq, event.at);
            match &event.kind {
                EventKind::Announced { pid, bundle_id, .. } => {
                    let bundle = self.resolved_bundle(*pid, bundle_id.as_deref());
                    if let Some(b) = bundle {
                        pending_unbound.remove(b);
                    }
                    if let Some(p) = *pid {
                        has_started.insert(p);
                        last_report_seq.remove(&p);
                    } else if let Some(b) = bundle {
                        pending_unbound.insert(b, (seq, at));
                    }
                }
                EventKind::Reported { pid, .. } | EventKind::Registered { pid } => {
                    let is_report = matches!(event.kind, EventKind::Reported { .. });
                    let has_report_display =
                        matches!(event.kind, EventKind::Reported { display: Some(_), .. });
                    let event_bundle = match &event.kind {
                        EventKind::Reported { bundle_id, .. } => bundle_id.as_deref(),
                        _ => None,
                    };
                    let prior_seen = seen_seq.get(pid).copied();
                    let prior_report =
                        is_report.then(|| last_report_seq.get(pid).copied()).flatten();
                    let earliest_at = *first_at_in_events.entry(*pid).or_insert(at);
                    seen_seq.entry(*pid).or_insert(seq);
                    if is_report {
                        last_report_seq.insert(*pid, seq);
                    }

                    if let Some(b) = self.resolved_bundle(Some(*pid), event_bundle)
                        && let Some(&(a_seq, a_at)) = pending_unbound.get(b)
                    {
                        let brand_new =
                            prior_seen.is_none_or(|s| s > a_seq) && !has_started.contains(pid);
                        let reused = prior_report.is_some_and(|r| r < a_seq);
                        if brand_new || reused {
                            let ref_at = if brand_new { earliest_at } else { at };
                            pending_unbound.remove(b);
                            if is_report {
                                cleared_unbound_reports.insert(seq);
                            }
                            if ref_at.saturating_duration_since(a_at) <= UNBOUND_ANNOUNCEMENT {
                                bound_announcements.insert(a_seq, *pid);
                                has_started.insert(*pid);
                            }
                        } else if has_report_display && b == FINDER && !has_started.contains(pid) {
                            // Finder's prior activation was ignored, so this Carbon report is a
                            // fresh Finder start that supersedes the older unbound announcement.
                            pending_unbound.remove(b);
                            cleared_unbound_reports.insert(seq);
                            has_started.insert(*pid);
                        }
                    }
                    if is_report {
                        has_started.insert(*pid);
                    }
                }
                EventKind::Activated { pid, .. } => {
                    seen_seq.entry(*pid).or_insert(seq);
                    if self.bundles.get(pid).map(String::as_str) != Some(FINDER) {
                        first_at_in_events.entry(*pid).or_insert(at);
                    }
                }
                EventKind::WindowOpened { .. } => {}
                EventKind::Superseded { bundle_id, clears_unbound } => {
                    if *clears_unbound {
                        pending_unbound.remove(bundle_id.as_str());
                    }
                }
            }
        }

        // Pass 2: replay events in arrival order with final known bundles and bound announcements.
        let mut procs: HashMap<pid_t, EvalProc> = self
            .prior_procs
            .iter()
            .filter(|(pid, p)| {
                !p.seen_only
                    && (p.started || self.bundles.get(pid).map(String::as_str) != Some(FINDER))
            })
            .map(|(&pid, p)| (pid, p.clone()))
            .collect();
        let mut supersedes: HashMap<u64, (String, bool)> = HashMap::new();
        for event in &self.events[..limit] {
            let (seq, at) = (event.seq, event.at);
            match &event.kind {
                EventKind::Superseded { bundle_id, clears_unbound } => {
                    supersedes.insert(seq, (bundle_id.clone(), *clears_unbound));
                    Self::supersede(&mut procs, &self.bundles, None, bundle_id, seq);
                }
                EventKind::Announced { pid, bundle_id, display } => {
                    let owner = pid.or_else(|| bound_announcements.get(&seq).copied());
                    let bundle = self.resolved_bundle(owner, bundle_id.as_deref());
                    if let Some(b) = bundle {
                        supersedes.insert(seq, (b.to_owned(), true));
                        Self::supersede(&mut procs, &self.bundles, owner, b, seq);
                    }
                    if let Some(p) = owner {
                        let entry = procs.entry(p).or_insert(EvalProc {
                            first_seq: seq,
                            last_report_seq: None,
                            started: true,
                            seen_only: false,
                            claim_seq: None,
                            window: None,
                        });
                        entry.started = true;
                        entry.claim_seq = None;
                        entry.last_report_seq = None;
                        entry.window = Some(Window::new(display.clone(), at, seq, false));
                    }
                }
                EventKind::Reported { pid, bundle_id, display } => {
                    let bundle = self.resolved_bundle(Some(*pid), bundle_id.as_deref());
                    if let Some(proc_state) = procs.get_mut(pid) {
                        let was_started = proc_state.started;
                        let had_claim = proc_state.claim_seq.is_some();
                        proc_state.started = true;
                        proc_state.claim_seq = None;
                        proc_state.last_report_seq = Some(seq);
                        if !was_started
                            && had_claim
                            && let Some(b) = bundle
                        {
                            supersedes.insert(
                                seq,
                                (b.to_owned(), cleared_unbound_reports.contains(&seq)),
                            );
                            Self::supersede(&mut procs, &self.bundles, Some(*pid), b, seq);
                        }
                    } else if let Some(d) = display {
                        if let Some(b) = bundle {
                            supersedes.insert(
                                seq,
                                (b.to_owned(), cleared_unbound_reports.contains(&seq)),
                            );
                            Self::supersede(&mut procs, &self.bundles, Some(*pid), b, seq);
                        }
                        procs.insert(*pid, EvalProc {
                            first_seq: seq,
                            last_report_seq: Some(seq),
                            started: true,
                            seen_only: false,
                            claim_seq: None,
                            window: Some(Window::new(d.clone(), at, seq, false)),
                        });
                    } else {
                        procs.insert(*pid, EvalProc {
                            first_seq: seq,
                            last_report_seq: Some(seq),
                            started: true,
                            seen_only: false,
                            claim_seq: None,
                            window: None,
                        });
                    }
                }
                EventKind::Activated { pid, display } => {
                    if self.bundles.get(pid).map(String::as_str) == Some(FINDER) {
                        continue;
                    }
                    let entry = procs.entry(*pid).or_insert(EvalProc {
                        first_seq: seq,
                        last_report_seq: None,
                        started: false,
                        seen_only: false,
                        claim_seq: None,
                        window: None,
                    });
                    if entry.window.as_ref().is_none_or(|w| !w.is_current(at)) {
                        entry.window = Some(Window::new(display.clone(), at, seq, true));
                    }
                    if !entry.started {
                        entry.claim_seq = Some(seq);
                    }
                }
                EventKind::Registered { .. } => {}
                EventKind::WindowOpened { pid } => {
                    if let Some(proc_state) = procs.get_mut(pid)
                        && let Some(w) = proc_state.window.as_mut().filter(|w| w.is_current(at))
                    {
                        w.first_window.get_or_insert(at);
                    }
                }
            }
        }

        Evaluated {
            bound_announcements,
            pending_unbound: pending_unbound.into_iter().map(|(b, v)| (b.to_owned(), v)).collect(),
            supersedes,
            procs,
        }
    }

    fn has_unidentified_start_after(&self, after_seq: u64) -> bool {
        self.events.iter().any(|event| match event.kind {
            EventKind::Announced {
                pid: Some(p), bundle_id: None, ..
            }
            | EventKind::Reported { pid: p, bundle_id: None, .. } => {
                event.seq > after_seq && !self.bundles.contains_key(&p)
            }
            _ => false,
        })
    }

    /// Removes events owned by `retired` PIDs, replacing any that superseded older windows with a
    /// `Superseded` mark, and drops any leading run of marks that have no earlier event left.
    fn strip_retired(&mut self, eval: &Evaluated, retired: impl Fn(pid_t) -> bool) {
        let events = std::mem::take(&mut self.events);
        self.events.reserve(events.len());
        for event in events {
            let owner = match event.kind {
                EventKind::Announced { pid, .. } => {
                    pid.or_else(|| eval.bound_announcements.get(&event.seq).copied())
                }
                _ => event.pid(),
            };
            if owner.is_some_and(&retired) {
                if let Some((bundle_id, clears_unbound)) = eval.supersedes.get(&event.seq) {
                    self.events.push(LaunchEvent {
                        seq: event.seq,
                        at: event.at,
                        kind: EventKind::Superseded {
                            bundle_id: bundle_id.clone(),
                            clears_unbound: *clears_unbound,
                        },
                    });
                }
            } else {
                self.events.push(event);
            }
        }
        self.drop_leading_superseded();
    }

    fn drop_leading_superseded(&mut self) {
        let leading = self
            .events
            .iter()
            .take_while(|e| matches!(e.kind, EventKind::Superseded { .. }))
            .count();
        for event in self.events.drain(..leading) {
            if let EventKind::Superseded { bundle_id, .. } = event.kind {
                Self::supersede(&mut self.prior_procs, &self.bundles, None, &bundle_id, event.seq);
            }
        }
    }

    /// Folds the prefix of `events` strictly older than `UNBOUND_ANNOUNCEMENT` into `prior_procs`,
    /// preserving each process's active window at the checkpoint boundary so continuous activation
    /// cadences stay bounded without losing suppression parity.
    fn checkpoint_expired_prefix(&mut self, now: Instant) {
        let mut split = 0;
        while split < self.events.len() {
            let event = &self.events[split];
            if now.saturating_duration_since(event.at) <= UNBOUND_ANNOUNCEMENT {
                break;
            }
            if matches!(event.kind, EventKind::Announced {
                pid: None,
                bundle_id: Some(_),
                ..
            }) && self.events[split + 1..].iter().any(|later| {
                later.pid().is_some()
                    && later.at.saturating_duration_since(event.at) <= UNBOUND_ANNOUNCEMENT
                    && now.saturating_duration_since(later.at) <= UNBOUND_ANNOUNCEMENT
            }) {
                break;
            }
            split += 1;
        }
        if split == 0 {
            return;
        }
        let prefix = self.evaluate_until(split);
        let next_at = self.events.get(split).map(|e| e.at);
        for (pid, mut proc_state) in prefix.procs {
            if proc_state
                .window
                .as_ref()
                .is_some_and(|w| !next_at.is_some_and(|t| w.is_current(t)))
            {
                proc_state.window = None;
            }
            self.prior_procs.insert(pid, proc_state);
        }
        for event in &self.events[..split] {
            if let Some(pid) = event.pid() {
                self.prior_procs.entry(pid).or_insert(EvalProc {
                    first_seq: event.seq,
                    last_report_seq: None,
                    started: false,
                    seen_only: true,
                    claim_seq: None,
                    window: None,
                });
            }
        }
        self.events.drain(..split);
        self.drop_leading_superseded();
    }

    /// Prunes settled, expired events into count-bounded `prior_procs` summaries while preserving
    /// every event whose interpretation still depends on a live unidentified process.
    fn gc(&mut self, now: Instant) {
        if self.events.is_empty() {
            return;
        }
        let eval = self.evaluate();

        let mut pid_bounds: HashMap<pid_t, (u64, u64, Instant)> = HashMap::new();
        for event in &self.events {
            if let Some(p) = event.pid() {
                pid_bounds
                    .entry(p)
                    .and_modify(|(_, last_seq, last_at)| {
                        *last_seq = event.seq;
                        *last_at = event.at;
                    })
                    .or_insert((event.seq, event.seq, event.at));
            }
        }

        let mut retire_pids: std::collections::HashSet<pid_t> = std::collections::HashSet::new();
        // First settle live unidentified processes that have aged past the correlation window.
        for (&pid, &(first_seq, _, last_at)) in &pid_bounds {
            if pid <= 0 || self.bundles.contains_key(&pid) {
                continue;
            }
            let Some(proc_state) = eval.procs.get(&pid) else {
                if now.saturating_duration_since(last_at) > UNBOUND_ANNOUNCEMENT {
                    retire_pids.insert(pid);
                    self.prior_procs.entry(pid).or_insert(EvalProc {
                        first_seq,
                        last_report_seq: None,
                        started: false,
                        seen_only: true,
                        claim_seq: None,
                        window: None,
                    });
                }
                continue;
            };
            if proc_state.window.as_ref().is_some_and(|w| w.is_current(now))
                || now.saturating_duration_since(last_at) <= UNBOUND_ANNOUNCEMENT
            {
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
            retire_pids.insert(pid);
            let mut summary = proc_state.clone();
            summary.window = None;
            self.prior_procs.insert(pid, summary);
        }

        let earliest_unidentified_seq = pid_bounds
            .iter()
            .filter(|&(&p, _)| p > 0 && !self.bundles.contains_key(&p) && !retire_pids.contains(&p))
            .map(|(_, &(first_seq, _, _))| first_seq)
            .min();

        // Now settle identified processes and exited tombstones whose fate is independent of any
        // remaining live unidentified process.
        for (&pid, &(first_seq, last_seq, last_at)) in &pid_bounds {
            if pid > 0 && !self.bundles.contains_key(&pid) {
                continue;
            }
            if pid < 0 {
                if earliest_unidentified_seq.is_none_or(|unid_seq| last_seq < unid_seq)
                    || now.saturating_duration_since(last_at) > UNBOUND_ANNOUNCEMENT
                {
                    retire_pids.insert(pid);
                    self.prior_procs.remove(&pid);
                }
                continue;
            }
            let Some(proc_state) = eval.procs.get(&pid) else {
                if earliest_unidentified_seq.is_none()
                    && now.saturating_duration_since(last_at) > UNBOUND_ANNOUNCEMENT
                {
                    retire_pids.insert(pid);
                    self.prior_procs.entry(pid).or_insert(EvalProc {
                        first_seq,
                        last_report_seq: None,
                        started: false,
                        seen_only: true,
                        claim_seq: None,
                        window: None,
                    });
                }
                continue;
            };
            if proc_state.window.as_ref().is_some_and(|w| w.is_current(now)) {
                continue;
            }
            if let Some(b) = self.bundles.get(&pid)
                && eval.pending_unbound.get(b).is_some_and(|&(a_seq, a_at)| {
                    a_seq < last_seq && now.saturating_duration_since(a_at) <= UNBOUND_ANNOUNCEMENT
                })
            {
                continue;
            }
            if let Some(unid_seq) = earliest_unidentified_seq
                && (now.saturating_duration_since(last_at) <= FIRST_WINDOW
                    || (last_seq > unid_seq
                        && now.saturating_duration_since(last_at) <= UNBOUND_ANNOUNCEMENT))
            {
                continue;
            }
            retire_pids.insert(pid);
            let mut summary = proc_state.clone();
            summary.window = None;
            self.prior_procs.insert(pid, summary);
        }

        self.strip_retired(&eval, |pid| retire_pids.contains(&pid));

        for idx in 0..self.events.len() {
            let should_convert = match &self.events[idx].kind {
                EventKind::Announced {
                    pid: None, bundle_id: Some(_), ..
                } => {
                    let (seq, at) = (self.events[idx].seq, self.events[idx].at);
                    !eval.bound_announcements.contains_key(&seq)
                        && now.saturating_duration_since(at) > UNBOUND_ANNOUNCEMENT
                        && !self.events[idx + 1..].iter().any(|later| {
                            later.pid().is_some()
                                && later.at.saturating_duration_since(at) <= UNBOUND_ANNOUNCEMENT
                        })
                }
                _ => false,
            };
            if should_convert
                && let EventKind::Announced { bundle_id: Some(bundle_id), .. } =
                    &mut self.events[idx].kind
            {
                let bundle_id = std::mem::take(bundle_id);
                self.events[idx].kind = EventKind::Superseded {
                    bundle_id,
                    clears_unbound: true,
                };
            }
        }
        self.drop_leading_superseded();

        // Drop expired non-first `Activated` events that cannot affect any later event of their
        // process, so a permanently-activating bundleless helper cannot grow `events` linearly.
        let mut seen_proc_event: std::collections::HashSet<pid_t> = self
            .prior_procs
            .iter()
            .filter(|(_, p)| !p.seen_only)
            .map(|(&pid, _)| pid)
            .collect();
        let mut keep = vec![true; self.events.len()];
        for idx in 0..self.events.len() {
            let event = &self.events[idx];
            match event.kind {
                EventKind::Activated { pid, .. } => {
                    let already_seen = !seen_proc_event.insert(pid);
                    if already_seen && now.saturating_duration_since(event.at) > FIRST_WINDOW {
                        let affects_later = self.events[idx + 1..].iter().any(|later| {
                            later.pid() == Some(pid)
                                && later.at.saturating_duration_since(event.at) <= FIRST_WINDOW
                        });
                        if !affects_later {
                            keep[idx] = false;
                        }
                    }
                }
                EventKind::Announced { pid: Some(pid), .. } | EventKind::Reported { pid, .. } => {
                    seen_proc_event.insert(pid);
                }
                _ => {}
            }
        }
        let mut keep_idx = 0;
        self.events.retain(|_| {
            let retained = keep[keep_idx];
            keep_idx += 1;
            retained
        });

        // Coalesce or drop redundant/aged `Superseded` marks that no longer affect any live event.
        let mut keep_sup = vec![true; self.events.len()];
        for idx in 0..self.events.len() {
            let EventKind::Superseded { ref bundle_id, clears_unbound } = self.events[idx].kind
            else {
                continue;
            };
            let at = self.events[idx].at;
            let bundle_id = bundle_id.clone();

            // 1. Coalesce into a later `Superseded` for the same bundle when no intervening event
            //    could be affected by this earlier mark.
            let mut coalesced = false;
            for later_idx in idx + 1..self.events.len() {
                match &self.events[later_idx].kind {
                    EventKind::Superseded { bundle_id: b2, .. } if b2 == &bundle_id => {
                        if clears_unbound
                            && let EventKind::Superseded { clears_unbound: c2, .. } =
                                &mut self.events[later_idx].kind
                        {
                            *c2 = true;
                        }
                        coalesced = true;
                        break;
                    }
                    EventKind::Announced {
                        pid: None, bundle_id: Some(b), ..
                    } if b == &bundle_id => {
                        break;
                    }
                    _ => {
                        if let Some(p) = self.events[later_idx].pid()
                            && self
                                .bundles
                                .get(&p)
                                .map(String::as_str)
                                .is_none_or(|b| b == bundle_id)
                        {
                            break;
                        }
                    }
                }
            }
            if coalesced {
                keep_sup[idx] = false;
                continue;
            }

            // 2. Drop aged `Superseded` marks past `UNBOUND_ANNOUNCEMENT` when no earlier unbound
            //    announcement and no nearby potentially-matching event depend on them.
            if now.saturating_duration_since(at) > UNBOUND_ANNOUNCEMENT {
                let has_earlier_unbound = clears_unbound
                    && self.events[..idx].iter().any(|e| {
                        matches!(
                            &e.kind,
                            EventKind::Announced { pid: None, bundle_id: Some(b), .. }
                                if b == &bundle_id
                        )
                    });
                let has_nearby_later = self.events[idx + 1..].iter().any(|e| {
                    e.at.saturating_duration_since(at) <= FIRST_WINDOW
                        && e.pid().is_some_and(|p| {
                            self.bundles.get(&p).map(String::as_str).is_none_or(|b| b == bundle_id)
                        })
                });
                if !has_earlier_unbound && !has_nearby_later {
                    keep_sup[idx] = false;
                }
            }
        }
        let mut sup_idx = 0;
        self.events.retain(|_| {
            let retained = keep_sup[sup_idx];
            sup_idx += 1;
            retained
        });
        self.drop_leading_superseded();
        self.checkpoint_expired_prefix(now);

        let next_at = self.events.first().map(|e| e.at);
        for proc_state in self.prior_procs.values_mut() {
            if proc_state
                .window
                .as_ref()
                .is_some_and(|w| !next_at.is_some_and(|t| w.is_current(t)))
            {
                proc_state.window = None;
            }
        }

        self.prior_procs
            .retain(|&p, _| p > 0 || self.events.iter().any(|e| e.pid() == Some(p)));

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
        self.events.push(LaunchEvent {
            seq,
            at: now,
            kind: EventKind::Announced { pid, bundle_id, display },
        });
    }

    /// Only a new attachment or a process report with a known bundle can claim an unbound
    /// announcement. Missing bundles leave the process unidentified until a bundle is supplied.
    pub(super) fn identify(&mut self, pid: pid_t, bundle_id: Option<&str>, now: Instant) {
        if let Some(bundle) = bundle_id
            && (self.prior_procs.contains_key(&pid)
                || self.events.iter().any(|e| e.pid() == Some(pid)))
        {
            self.record_bundle(pid, bundle);
        }
        self.gc(now);
        let Some(bundle) = bundle_id else {
            return;
        };
        let has_event_or_prior =
            self.prior_procs.contains_key(&pid) || self.events.iter().any(|e| e.pid() == Some(pid));
        let has_pending_announcement = self
            .evaluate()
            .pending_unbound
            .get(bundle)
            .is_some_and(|&(_, at)| now.saturating_duration_since(at) <= UNBOUND_ANNOUNCEMENT);
        if has_event_or_prior || has_pending_announcement {
            self.record_bundle(pid, bundle);
            let seq = self.next_seq();
            self.events.push(LaunchEvent {
                seq,
                at: now,
                kind: EventKind::Registered { pid },
            });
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
        let has_unbound = self.evaluate().pending_unbound.iter().any(|(b, &(_, at))| {
            now.saturating_duration_since(at) <= UNBOUND_ANNOUNCEMENT
                && bundle_id.as_deref().is_none_or(|target| target == b)
        });
        if display.is_none() && !known_pid && !has_unbound {
            return;
        }
        if let Some(b) = bundle_id.as_deref() {
            self.record_bundle(pid, b);
        }
        let seq = self.next_seq();
        self.events.push(LaunchEvent {
            seq,
            at: now,
            kind: EventKind::Reported { pid, bundle_id, display },
        });
    }

    /// A windowless process came to the front on `display`.
    fn activated(&mut self, pid: pid_t, bundle_id: Option<String>, display: String, now: Instant) {
        self.gc(now);
        if let Some(b) = bundle_id.as_deref() {
            self.record_bundle(pid, b);
        }
        let seq = self.next_seq();
        self.events.push(LaunchEvent {
            seq,
            at: now,
            kind: EventKind::Activated { pid, display },
        });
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
        self.events.push(LaunchEvent {
            seq,
            at: now,
            kind: EventKind::WindowOpened { pid },
        });
        Some(display)
    }

    pub(super) fn forget(&mut self, pid: pid_t) {
        let pid_last_seq = self.events.iter().filter(|e| e.pid() == Some(pid)).map(|e| e.seq).max();
        let has_earlier_unidentified = pid_last_seq.is_some_and(|last_seq| {
            self.events.iter().any(|e| {
                e.seq < last_seq
                    && e.pid().is_some_and(|p| p > 0 && p != pid && !self.bundles.contains_key(&p))
            })
        });
        if has_earlier_unidentified && let Some(bundle) = self.bundles.remove(&pid) {
            let dead = self.next_tombstone();
            for event in &mut self.events {
                event.remap_pid(pid, dead);
            }
            if let Some(prior) = self.prior_procs.remove(&pid) {
                self.prior_procs.insert(dead, prior);
            }
            self.bundles.insert(dead, bundle);
            return;
        }
        let eval = self.evaluate();
        self.strip_retired(&eval, |owner| owner == pid);
        self.prior_procs.remove(&pid);
        self.bundles.remove(&pid);
    }

    #[cfg(test)]
    pub(super) fn history_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.events.len(),
            self.bundles.len(),
            self.prior_procs.len(),
            self.events.iter().filter(|e| e.pid().is_some_and(|p| p < 0)).count(),
        )
    }

    #[cfg(test)]
    pub(super) fn superseded_mark_count(&self) -> usize {
        self.events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::Superseded { .. }))
            .count()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.events.is_empty() && self.prior_procs.is_empty() && self.bundles.is_empty()
    }

    /// Lets `by` pass for every remembered start.
    #[cfg(test)]
    pub(super) fn age(&mut self, by: Duration) {
        for event in &mut self.events {
            event.at -= by;
        }
        for proc_state in self.prior_procs.values_mut() {
            if let Some(window) = &mut proc_state.window {
                window.since -= by;
                if let Some(first) = &mut window.first_window {
                    *first -= by;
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
