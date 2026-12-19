// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling),
// a workspace floating flag, and vertical trackpad swipes for the overview with scroll blocking.
//! One recognizer per physical device; semantic lifecycle and latest motion.
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use multitouch::{GestureEndReason, GestureEvent, GesturePhase, GestureRecognizer, GestureTypes};
use objc2_core_foundation::{CGPoint, CGRect};
use objc2_core_graphics::CGEvent;
use parking_lot::Mutex;

use crate::actor::reactor::{Event, Sender};
use crate::common::config::{Config, HapticPattern, LayoutMode};
use crate::sys::dispatch::{DispatchExt, gesture_deadline_queue};
use crate::sys::geometry::CGRectExt;
use crate::sys::gesture::{Owner, Ownership};
use crate::sys::screen::SpaceId;

#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub session: u64,
    /// Cumulative working-area widths (normalized touch travel times sensitivity).
    pub total_x: f64,
    pub timestamp: Duration,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActionConfig {
    fingers: usize,
    pub invert: bool,
    tolerance: f64,
    threshold: f64,
    pub scrolling: bool,
    pub propagate: bool,
    pub boundary_threshold: f64,
    pub animate: Option<bool>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    scroll: Option<ActionConfig>,
    workspace: Option<ActionConfig>,
    overview: Option<usize>,
    consume: bool,
    skip_empty: Option<bool>,
    haptic: Option<HapticPattern>,
}
impl Settings {
    pub fn new(config: &Config) -> Self {
        let g = &config.settings.gestures;
        let s = &config.settings.layout.scrolling.gestures;
        let tolerance = |x: f64| {
            let fraction = if x > 1.0 { x / 100.0 } else { x };
            fraction.clamp(0.0, 1.0)
        };
        Self {
            consume: g.consume_dock_swipe,
            skip_empty: Some(g.skip_empty),
            haptic: g.haptics_enabled.then_some(g.haptic_pattern),
            overview: (g.overview_swipe && config.settings.ui.mission_control.enabled)
                .then_some(g.fingers.max(1)),
            workspace: g.enabled.then_some(ActionConfig {
                fingers: g.fingers.max(1),
                invert: g.invert_horizontal_swipe,
                tolerance: tolerance(g.swipe_vertical_tolerance),
                threshold: g.distance_pct.clamp(0.01, 1.0),
                scrolling: false,
                propagate: false,
                boundary_threshold: 0.0,
                animate: None,
            }),
            scroll: s.enabled.then_some(ActionConfig {
                fingers: s.fingers.max(1),
                invert: s.invert_horizontal,
                tolerance: tolerance(s.vertical_tolerance),
                threshold: 0.0,
                scrolling: true,
                propagate: s.propagate_to_workspace_swipe,
                boundary_threshold: s.workspace_switch_threshold.max(0.0),
                animate: None,
            }),
        }
    }

    pub fn enabled(self) -> bool {
        self.scroll.is_some() || self.workspace.is_some() || self.overview.is_some()
    }

    fn accepts_horizontal_count(self, fingers: usize) -> bool {
        self.scroll.into_iter().chain(self.workspace).any(|a| a.fingers == fingers)
    }

    fn action_for(self, mode: LayoutMode, fingers: usize) -> Option<ActionConfig> {
        self.scroll
            .filter(|a| mode == LayoutMode::Scrolling && a.fingers == fingers)
            .or_else(|| self.workspace.filter(|a| a.fingers == fingers))
    }
}
#[derive(Clone, Debug)]
pub struct Context {
    pub session: u64,
    pub epoch: u64,
    pub space: SpaceId,
    pub action: ActionConfig,
    pub consume: bool,
    pub skip_empty: Option<bool>,
    pub haptic: Option<HapticPattern>,
    pub started: Duration,
}
#[derive(Clone, Debug)]
pub enum Lifecycle {
    Begin {
        context: Context,
        control: Control,
    },
    End {
        sample: Motion,
        cancelled: bool,
    },
    Workspace {
        context: Context,
        next: bool,
        control: Control,
    },
    Overview {
        open: bool,
    },
    Reset,
}
#[derive(Debug)]
struct Routing {
    epoch: u64,
    next_session: u64,
    ui_session: u64,
    settings: Settings,
    enabled: bool,
    overview_open: bool,
    screens: Vec<(CGRect, SpaceId, LayoutMode)>,
}

/// Drops trackpad scroll events during an undecided or vertical overview swipe,
/// through staggered finger lifts, for `OVERVIEW_SCROLL_SETTLE` after all fingers
/// lift, and for momentum scrolling up to `OVERVIEW_SCROLL_MOMENTUM_CAP`.
#[derive(Debug, Default)]
struct OverviewScrollBlock {
    blocking_devices: HashSet<u64>,
    lifted_at: Option<Instant>,
}

const OVERVIEW_TRIGGER: f64 = 0.07;
const OVERVIEW_VERTICAL_RATIO: f64 = 1.6;
const OVERVIEW_HORIZONTAL_LOCK: f64 = OVERVIEW_TRIGGER * 1.5;
const OVERVIEW_SCROLL_SETTLE: Duration = Duration::from_millis(250);
const OVERVIEW_SCROLL_MOMENTUM_CAP: Duration = Duration::from_millis(1500);

impl OverviewScrollBlock {
    fn begin(&mut self, device_id: u64) { self.blocking_devices.insert(device_id); }

    /// Sideways swipe took over: stop overview scroll blocking without starting the lift timer.
    fn cancel(&mut self, device_id: u64) { self.blocking_devices.remove(&device_id); }

    /// All fingers lifted (or device disconnected): record the lift time so a qualifying
    /// settle/momentum window survives even if another overlapping device later cancels sideways.
    fn end(&mut self, device_id: u64, now: Instant) {
        if self.blocking_devices.remove(&device_id) {
            self.lifted_at = Some(match self.lifted_at {
                Some(prev) => prev.max(now),
                None => now,
            });
        }
    }

    fn clear(&mut self) {
        self.blocking_devices.clear();
        self.lifted_at = None;
    }

    fn should_block(&self, now: Instant, momentum: bool) -> bool {
        if !self.blocking_devices.is_empty() {
            return true;
        }
        let Some(lifted_at) = self.lifted_at else {
            return false;
        };
        let elapsed = now.saturating_duration_since(lifted_at);
        elapsed < OVERVIEW_SCROLL_SETTLE || (momentum && elapsed < OVERVIEW_SCROLL_MOMENTUM_CAP)
    }
}

#[derive(Clone, Debug)]
pub struct Control {
    routing: Arc<Mutex<Routing>>,
    motion: Arc<Mutex<Option<Motion>>>,
    owner: Arc<Mutex<Ownership>>,
    scroll_block: Arc<Mutex<OverviewScrollBlock>>,
    stop: Arc<AtomicBool>,
    next_device_id: Arc<AtomicU64>,
}
impl Control {
    pub fn publish(&self, motion: Motion) { *self.motion.lock() = Some(motion); }

    pub fn latest(&self, session: u64) -> Option<Motion> {
        self.motion.lock().filter(|m| m.session == session)
    }

    pub fn new(config: &Config) -> Self {
        Self {
            routing: Arc::new(Mutex::new(Routing {
                epoch: 0,
                next_session: 0,
                ui_session: 0,
                settings: Settings::new(config),
                enabled: false,
                overview_open: false,
                screens: Vec::new(),
            })),
            motion: Arc::default(),
            owner: Arc::default(),
            scroll_block: Arc::default(),
            stop: Arc::default(),
            next_device_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn ownership_guard(&self) -> parking_lot::MutexGuard<'_, Ownership> { self.owner.lock() }

    pub fn should_block_scroll(&self, now: Instant, momentum: bool) -> bool {
        self.scroll_block.lock().should_block(now, momentum)
    }

    fn claim(&self, context: &Context) -> bool {
        let routing = self.routing.lock();
        if routing.epoch != context.epoch || !routing.enabled || routing.overview_open {
            return false;
        }
        let mut owner = self.owner.lock();
        if (owner.session == context.session && owner.owner == Owner::System)
            || (context.consume && owner.dock_owner == Some(Owner::System))
        {
            return false;
        }
        *owner = Ownership {
            session: context.session,
            owner: Owner::Rift,
            consume: context.consume,
            touching: true,
            dock_owner: owner.dock_owner,
        };
        true
    }

    pub fn valid(&self, epoch: u64) -> bool {
        let r = self.routing.lock();
        r.epoch == epoch && r.enabled && !r.overview_open
    }

    pub fn configure(
        &self,
        settings: Settings,
        enabled: bool,
        overview_open: bool,
        screens: Vec<(CGRect, SpaceId, LayoutMode)>,
    ) {
        let mut r = self.routing.lock();
        r.settings = settings;
        r.enabled = enabled;
        r.overview_open = overview_open;
        r.screens = screens;
    }

    pub fn retire_session(&self, epoch: u64, session: u64) {
        let mut r = self.routing.lock();
        let mut o = self.owner.lock();
        if r.epoch == epoch && o.session == session {
            r.epoch += 1;
            *o = Ownership::default();
            r.ui_session = 0;
        }
    }

    pub fn reset(&self, tx: &Sender) {
        let mut routing = self.routing.lock();
        routing.epoch += 1;
        *self.owner.lock() = Ownership::default();
        routing.ui_session = 0;
        drop(routing);
        tx.send(Event::Gesture(Lifecycle::Reset));
    }

    pub fn stop(&self, tx: &Sender) {
        self.stop.store(true, Ordering::Release);
        self.scroll_block.lock().clear();
        self.reset(tx);
    }

    fn begin(&self, time: Duration, fingers: usize) -> Option<DeviceSession> {
        let epoch = {
            let r = self.routing.lock();
            if !r.enabled
                || r.overview_open
                || r.ui_session != 0
                || !r.settings.accepts_horizontal_count(fingers)
            {
                return None;
            }
            r.epoch
        };
        // Exactly one cursor lookup per candidate count, outside the routing lock.
        let event = CGEvent::new(None)?;
        self.begin_at(time, fingers, CGEvent::location(Some(&event)), epoch)
    }

    fn begin_at(
        &self,
        time: Duration,
        fingers: usize,
        point: CGPoint,
        epoch: u64,
    ) -> Option<DeviceSession> {
        let mut r = self.routing.lock();
        if !r.enabled || r.overview_open || r.ui_session != 0 || r.epoch != epoch {
            return None;
        }
        // CGEvent locations and ScreenInfo frames both use Quartz coordinates.
        let &(_, space, mode) = r.screens.iter().find(|(frame, _, _)| frame.contains(point))?;
        let settings = r.settings;
        let action = settings.action_for(mode, fingers)?;
        r.next_session += 1;
        r.ui_session = r.next_session;
        Some(DeviceSession::new(
            Context {
                session: r.next_session,
                epoch,
                space,
                action,
                consume: settings.consume,
                skip_empty: settings.skip_empty,
                haptic: settings.haptic,
                started: time,
            },
            settings,
            mode,
        ))
    }

    pub fn start(&self, tx: Sender) -> multitouch::Monitor {
        let control = self.clone();
        let origin = Instant::now();
        let monitor = multitouch::Monitor::with_device_handler(move |_| {
            let device_id = control.next_device_id.fetch_add(1, Ordering::Relaxed);
            let state = Arc::new(Mutex::new(DeviceInput {
                device_id,
                session: None,
                overview: None,
                control: control.clone(),
                tx: tx.clone(),
                origin,
                last_count: 0,
            }));
            move |event| DeviceInput::deliver(&state, event)
        });
        if !monitor.start() {
            tracing::warn!("Multitouch monitor unavailable");
        }
        monitor
    }
}

/// A quarter-pad drag moves one working-area width, independent of column size.
const SCROLL_SENSITIVITY: f64 = 4.0;
const VERTICAL_INTENT_DISTANCE: f64 = 0.03;
fn swipe_recognizer(fingers: usize) -> GestureRecognizer {
    let mut recognizer = GestureRecognizer::new(fingers)
        .with_exact_finger_count(true)
        .with_gesture_types(GestureTypes::SWIPE);
    recognizer.minimum_swipe_translation = 0.003;
    recognizer
}
struct DeviceSession {
    context: Context,
    alternate: Option<ActionConfig>,
    max_fingers: usize,
    recognizer: GestureRecognizer,
    owner: Owner,
    blocked: bool,
    active: bool,
    claim_x: f64,
    sample: Motion,
    max_contacts: usize,
    lifting: Option<Duration>,
}
impl DeviceSession {
    fn new(context: Context, settings: Settings, mode: LayoutMode) -> Self {
        let max_fingers = settings
            .scroll
            .map_or(0, |a| a.fingers)
            .max(settings.workspace.map_or(0, |a| a.fingers));
        let alternate = if context.action.scrolling {
            settings.workspace
        } else {
            settings.scroll.filter(|_| mode == LayoutMode::Scrolling)
        }
        .filter(|a| a.fingers != context.action.fingers);
        Self {
            recognizer: swipe_recognizer(context.action.fingers),
            sample: Motion {
                session: context.session,
                total_x: 0.0,
                timestamp: context.started,
            },
            context,
            alternate,
            max_fingers,
            owner: Owner::Undecided,
            blocked: false,
            active: false,
            claim_x: 0.0,
            max_contacts: 0,
            lifting: None,
        }
    }

    fn end(&mut self, tx: &Sender, cancelled: bool, timestamp: Duration) {
        if self.active {
            self.sample.timestamp = timestamp;
            tx.send(Event::Gesture(Lifecycle::End { sample: self.sample, cancelled }));
            self.active = false;
        }
        // Ownership persists to suppress native delivery through its actual end.
        self.blocked = true;
        self.lifting = None;
    }

    /// Semantic end is idempotent, including after a recognizer topology end/timeout.
    fn frame(
        &mut self,
        contacts: &[multitouch::Contact],
        count: usize,
        time: Duration,
        tx: &Sender,
        control: &Control,
    ) {
        if !control.valid(self.context.epoch) {
            self.end(tx, true, time);
            self.owner = Owner::System;
        }
        if self.lifting.is_some_and(|deadline| time >= deadline) {
            self.end(tx, true, time);
        }
        if count == 0 {
            self.end(tx, false, time);
            return;
        }
        if self.lifting.is_some() {
            if count >= self.recognizer.required_finger_count {
                self.end(tx, true, time);
            }
            return;
        }
        if self.blocked || self.owner == Owner::System {
            return;
        }
        if self.active && count < self.recognizer.required_finger_count {
            // Real lifts are staggered. Freeze the last complete frame while
            // waiting briefly for full lift; persistent topology changes cancel.
            self.blocked = true;
            self.lifting = Some(time + Duration::from_millis(50));
            return;
        }
        if self.owner == Owner::Undecided {
            if count < self.max_contacts || count > self.max_fingers {
                self.end(tx, true, time);
                self.owner = Owner::System;
                return;
            }
            self.max_contacts = count;
            if let Some(action) = self.alternate.filter(|a| a.fingers == count) {
                self.alternate = None;
                self.context.action = action;
                self.recognizer = swipe_recognizer(action.fingers);
            }
        }
        // Below the configured count, only topology/lift bookkeeping matters.
        if count < self.recognizer.required_finger_count {
            return;
        }
        let Some(event) = self.recognizer.process(contacts) else {
            return;
        };
        let c = &self.context;
        if let GestureEvent::Swipe(swipe) = event {
            match swipe.phase {
                GesturePhase::Began | GesturePhase::Changed => {
                    let x = f64::from(swipe.translation.x);
                    let y = f64::from(swipe.translation.y).abs();
                    if self.owner == Owner::Undecided {
                        if y > c.action.tolerance || (y >= VERTICAL_INTENT_DISTANCE && y >= x.abs())
                        {
                            self.owner = Owner::System;
                        } else if y >= x.abs() {
                            // Like the old armed swipe handler, allow initial
                            // placement noise to resolve into horizontal intent.
                            return;
                        } else if control.claim(c) {
                            self.owner = Owner::Rift;
                            tracing::debug!(session = c.session, space = ?c.space, scrolling = c.action.scrolling, fingers = c.action.fingers, "gesture claimed");
                            if c.action.scrolling {
                                self.claim_x = x;
                                self.active = true;
                                let mut context = c.clone();
                                context.started = time;
                                tx.send(Event::Gesture(Lifecycle::Begin {
                                    context,
                                    control: control.clone(),
                                }));
                            }
                        } else {
                            self.owner = Owner::System;
                        }
                    }
                    if self.owner != Owner::Rift {
                        return;
                    }
                    let total_x = (x - if c.action.scrolling {
                        self.claim_x
                    } else {
                        0.0
                    }) * SCROLL_SENSITIVITY
                        * if c.action.invert { -1.0 } else { 1.0 };
                    // Compare cumulative travel to the last accepted position:
                    // sensor wobble stays still, but slow sub-point steps accumulate.
                    if !c.action.scrolling || (total_x - self.sample.total_x).abs() >= 0.001 {
                        self.sample.total_x = total_x;
                    }
                    self.sample.timestamp = time;
                    if c.action.scrolling {
                        control.publish(self.sample);
                    } else if x.abs() >= c.action.threshold {
                        self.blocked = true;
                        tx.send(Event::Gesture(Lifecycle::Workspace {
                            context: c.clone(),
                            next: (x < 0.0) != c.action.invert,
                            control: control.clone(),
                        }));
                    }
                }
                GesturePhase::Ended(reason) => self.end(
                    tx,
                    !matches!(reason, GestureEndReason::Lifted | GestureEndReason::TimedOut),
                    time,
                ),
                GesturePhase::Cancelled | GesturePhase::Failed => self.end(tx, true, time),
                _ => {}
            }
        } else if let GestureEvent::UnresolvedEnded(_) = event {
            self.end(tx, true, time);
            self.owner = Owner::System;
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum OverviewSwipeState {
    Undecided,
    LockedHorizontal,
    Vertical { last_up: bool, peak: f64 },
}

#[derive(Debug)]
struct OverviewSwipe {
    fingers: usize,
    x0: f64,
    y0: f64,
    state: OverviewSwipeState,
    /// Tracks the overview state we last requested during this physical stroke so an
    /// immediate mid-swipe reversal undoes it even before the async state update arrives.
    expected_open: Option<bool>,
}

impl OverviewSwipe {
    fn new(fingers: usize, x0: f64, y0: f64) -> Self {
        Self {
            fingers,
            x0,
            y0,
            state: OverviewSwipeState::Undecided,
            expected_open: None,
        }
    }

    fn is_vertical(&self) -> bool { matches!(self.state, OverviewSwipeState::Vertical { .. }) }

    /// Process an average contact position for `self.fingers` active contacts.
    /// Returns `Some(true)` to open the overview, `Some(false)` to close it, or `None`.
    fn update(
        &mut self,
        x: f64,
        y: f64,
        horizontal_claimed: bool,
        horizontal_enabled: bool,
        overview_open: bool,
    ) -> Option<bool> {
        match &mut self.state {
            OverviewSwipeState::LockedHorizontal => None,
            OverviewSwipeState::Undecided => {
                if horizontal_claimed {
                    self.state = OverviewSwipeState::LockedHorizontal;
                    return None;
                }
                let dx = x - self.x0;
                let dy = y - self.y0;
                if dy.abs() >= OVERVIEW_TRIGGER && dy.abs() >= OVERVIEW_VERTICAL_RATIO * dx.abs() {
                    let up = dy > 0.0;
                    self.state = OverviewSwipeState::Vertical { last_up: up, peak: y };
                    return self.emit_if_needed(up, overview_open);
                }
                if !horizontal_enabled
                    && dx.abs() >= OVERVIEW_HORIZONTAL_LOCK
                    && dx.abs() > dy.abs()
                {
                    self.state = OverviewSwipeState::LockedHorizontal;
                }
                None
            }
            OverviewSwipeState::Vertical { last_up, peak } => {
                let sign = if *last_up { 1.0 } else { -1.0 };
                if (y - *peak) * sign > 0.0 {
                    *peak = y;
                }
                if (*peak - y) * sign >= OVERVIEW_TRIGGER {
                    *last_up = !*last_up;
                    *peak = y;
                    let next_up = *last_up;
                    return self.emit_if_needed(next_up, overview_open);
                }
                None
            }
        }
    }

    fn emit_if_needed(&mut self, up: bool, overview_open: bool) -> Option<bool> {
        let open_now = self.expected_open.unwrap_or(overview_open);
        if up != open_now {
            self.expected_open = Some(up);
            Some(up)
        } else {
            None
        }
    }
}

/// One state per physical device. The native subscription serializes contact
/// deliveries; this lock also synchronizes the single delayed lift callback.
/// CGEventTap only reads `Control::owner` and `Control::scroll_block`, never this state.
struct DeviceInput {
    device_id: u64,
    session: Option<DeviceSession>,
    overview: Option<OverviewSwipe>,
    control: Control,
    tx: Sender,
    origin: Instant,
    last_count: usize,
}
impl DeviceInput {
    fn deliver(state: &Arc<Mutex<Self>>, event: multitouch::ContactEvent<'_>) {
        Self::deliver_at(state, event, Instant::now());
    }

    fn deliver_at(state: &Arc<Mutex<Self>>, event: multitouch::ContactEvent<'_>, now: Instant) {
        let mut input = state.lock();
        let time = now.saturating_duration_since(input.origin);
        let contacts = match event {
            multitouch::ContactEvent::Stopped => {
                input.finish(true, time, now);
                return;
            }
            multitouch::ContactEvent::Reset => {
                let device_id = input.device_id;
                let Self {
                    session, overview, control, tx, ..
                } = &mut *input;
                *overview = None;
                control.scroll_block.lock().end(device_id, now);
                if let Some(s) = session {
                    s.end(tx, true, time);
                    s.owner = Owner::System;
                    control.retire_session(s.context.epoch, s.sample.session);
                }
                return;
            }
            multitouch::ContactEvent::Frame(contacts) => contacts,
        };
        if input.control.stop.load(Ordering::Acquire) || input.tx.is_closed() {
            input.finish(true, time, now);
            return;
        }
        let mut count = 0usize;
        let mut sx = 0.0f64;
        let mut sy = 0.0f64;
        for contact in contacts {
            if !contact.is_palm() && contact.state().is_active() {
                count += 1;
                sx += f64::from(contact.normalized.position.x);
                sy += f64::from(contact.normalized.position.y);
            }
        }
        let count_changed = count != input.last_count;
        if count == 0 {
            input.finish(false, time, now);
            return;
        }
        let (routing_enabled, overview_open, overview_fingers, horizontal_enabled_for_count) = {
            let r = input.control.routing.lock();
            (
                r.enabled,
                r.overview_open,
                r.settings.overview,
                !r.overview_open && r.settings.accepts_horizontal_count(count),
            )
        };
        let needs_overview =
            input.overview.is_some() || (routing_enabled && overview_fingers == Some(count));
        if !needs_overview
            && !count_changed
            && input
                .session
                .as_ref()
                .is_some_and(|s| !s.active && count < s.recognizer.required_finger_count)
        {
            return;
        }
        input.last_count = count;

        let locked_vertical = input.overview.as_ref().is_some_and(OverviewSwipe::is_vertical);
        if !locked_vertical && input.session.is_none() && count_changed {
            input.session = input.control.begin(time, count);
        }
        if !locked_vertical {
            let Self { session, tx, control, .. } = &mut *input;
            if let Some(s) = session {
                let prior_lift = s.lifting;
                s.frame(contacts, count, time, tx, control);
                {
                    let routing = control.routing.lock();
                    if routing.ui_session == s.sample.session
                        && routing.epoch == s.context.epoch
                        && routing.enabled
                        && !routing.overview_open
                    {
                        let consume = s.context.consume
                            && (count == s.recognizer.required_finger_count
                                || s.owner == Owner::Rift);
                        let mut owner = control.owner.lock();
                        if owner.session == s.sample.session && owner.owner == Owner::System {
                            s.owner = Owner::System;
                        }
                        *owner = Ownership {
                            session: s.sample.session,
                            owner: s.owner,
                            consume,
                            touching: true,
                            dock_owner: owner.dock_owner,
                        };
                    }
                }
                if prior_lift != s.lifting
                    && let Some(deadline) = s.lifting
                {
                    let weak = Arc::downgrade(state);
                    let session = s.sample.session;
                    let delay = deadline.saturating_sub(time).as_nanos() as i64;
                    gesture_deadline_queue().after_f_s(
                        dispatchr::time::Time::new_after(dispatchr::time::Time::NOW, delay),
                        (weak, session, deadline),
                        |(state, session, deadline)| {
                            if let Some(state) = state.upgrade() {
                                state.lock().expire_lift(session, deadline);
                            }
                        },
                    );
                }
            }
        }

        let horizontal_claimed = input.session.as_ref().is_some_and(|s| s.owner == Owner::Rift);
        let device_id = input.device_id;
        if input.overview.is_none()
            && routing_enabled
            && overview_fingers == Some(count)
            && !horizontal_claimed
        {
            let avg_x = sx / count as f64;
            let avg_y = sy / count as f64;
            input.overview = Some(OverviewSwipe::new(count, avg_x, avg_y));
            input.control.scroll_block.lock().begin(device_id);
        } else if let Some(ov) = &mut input.overview {
            if count == ov.fingers {
                let avg_x = sx / count as f64;
                let avg_y = sy / count as f64;
                let emit = ov.update(
                    avg_x,
                    avg_y,
                    horizontal_claimed,
                    horizontal_enabled_for_count,
                    overview_open,
                );
                let state = ov.state;
                if let Some(open) = emit {
                    input.tx.send(Event::Gesture(Lifecycle::Overview { open }));
                }
                match state {
                    OverviewSwipeState::LockedHorizontal => {
                        input.control.scroll_block.lock().cancel(device_id);
                    }
                    OverviewSwipeState::Vertical { .. } => {
                        if let Some(s) = &mut input.session {
                            s.owner = Owner::System;
                            s.blocked = true;
                        }
                    }
                    OverviewSwipeState::Undecided => {}
                }
            } else if count > ov.fingers {
                input.overview = None;
                input.control.scroll_block.lock().cancel(device_id);
            }
        }
    }

    fn expire_lift(&mut self, session: u64, deadline: Duration) {
        let Some(s) = &mut self.session else { return };
        if s.sample.session != session || s.lifting != Some(deadline) {
            return;
        }
        let time = self.origin.elapsed();
        if !self.control.valid(s.context.epoch) || time >= deadline {
            s.end(&self.tx, true, time);
        }
    }

    fn finish(&mut self, cancelled: bool, time: Duration, now: Instant) {
        self.overview = None;
        self.control.scroll_block.lock().end(self.device_id, now);
        if let Some(mut s) = self.session.take() {
            let expired = s.lifting.is_some_and(|deadline| time >= deadline);
            s.end(&self.tx, cancelled || expired, time);
            let mut routing = self.control.routing.lock();
            if routing.ui_session == s.sample.session {
                routing.ui_session = 0;
                let mut owner = self.control.owner.lock();
                if cancelled {
                    *owner = Ownership::default();
                } else {
                    owner.touching = false;
                    owner.dock_owner = None;
                }
            }
        }
        self.last_count = 0;
    }
}

#[cfg(test)]
mod tests {
    use multitouch::{Contact, ContactState, Finger, Hand, Point, Vector};

    use super::*;

    impl Context {
        pub fn new(
            session: u64,
            epoch: u64,
            space: SpaceId,
            candidate: (LayoutMode, usize),
            settings: Settings,
            started: Duration,
        ) -> Option<Self> {
            Some(Self {
                session,
                epoch,
                space,
                action: settings.action_for(candidate.0, candidate.1)?,
                consume: settings.consume,
                skip_empty: settings.skip_empty,
                haptic: settings.haptic,
                started,
            })
        }
    }

    #[test]
    fn inline_delivery_keeps_devices_isolated_and_removal_cancels_only_the_owner() {
        let (session, control, tx, mut rx) = setup(true);
        control.routing.lock().ui_session = 1;
        let input = Arc::new(Mutex::new(DeviceInput {
            device_id: 1,
            session: Some(session),
            overview: None,
            control: control.clone(),

            tx: tx.clone(),
            origin: Instant::now(),
            last_count: 0,
        }));
        let other = Arc::new(Mutex::new(DeviceInput {
            device_id: 2,
            session: None,
            overview: None,
            control: control.clone(),

            tx: tx.clone(),
            origin: Instant::now(),
            last_count: 0,
        }));
        DeviceInput::deliver(&input, multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.5)));
        DeviceInput::deliver(&input, multitouch::ContactEvent::Frame(&frame(3, 0.6, 0.5)));
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Begin { .. })
        ));
        for _ in 0..100 {
            DeviceInput::deliver(&other, multitouch::ContactEvent::Frame(&frame(2, 0.1, 0.5)));
        }
        DeviceInput::deliver(&other, multitouch::ContactEvent::Stopped);
        assert_eq!(control.owner.lock().owner, Owner::Rift);
        assert!(control.owner.lock().touching);
        assert!(rx.try_recv().is_err());
        DeviceInput::deliver(&input, multitouch::ContactEvent::Stopped);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::End { cancelled: true, .. })
        ));
        assert!(!control.owner.lock().touching);
        assert_eq!(control.routing.lock().ui_session, 0);
        DeviceInput::deliver(&input, multitouch::ContactEvent::Stopped);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn gesture_routes_to_external_display_in_quartz_coordinates() {
        // The external display is above the built-in display in Quartz space.
        // Cocoa conversion would reject or misroute these cursor positions.
        for (point, expected_space) in [
            (CGPoint::new(400.0, -400.0), 20),
            (CGPoint::new(400.0, 400.0), 10),
        ] {
            let (_, control, _, _) = setup(true);
            let settings = control.routing.lock().settings;
            control.configure(settings, true, false, vec![
                (
                    CGRect::new(CGPoint::ZERO, objc2_core_foundation::CGSize::new(1440.0, 900.0)),
                    SpaceId::new(10),
                    LayoutMode::Scrolling,
                ),
                (
                    CGRect::new(
                        CGPoint::new(0.0, -1080.0),
                        objc2_core_foundation::CGSize::new(1920.0, 1080.0),
                    ),
                    SpaceId::new(20),
                    LayoutMode::Scrolling,
                ),
            ]);
            let session = control.begin_at(Duration::ZERO, 3, point, 0).unwrap();
            assert_eq!(session.context.space, SpaceId::new(expected_space));
            assert!(session.context.action.scrolling);
        }
    }

    #[test]
    fn ordinary_contacts_do_not_reserve_routing_before_a_gesture_candidate() {
        let (_, control, tx, mut rx) = setup_settings(true, 4, false);
        let settings = control.routing.lock().settings;
        control.configure(settings, true, false, vec![(
            CGRect::new(
                objc2_core_foundation::CGPoint::new(-1e9, -1e9),
                objc2_core_foundation::CGSize::new(2e9, 2e9),
            ),
            SpaceId::new(10),
            LayoutMode::Scrolling,
        )]);
        let next_id = AtomicU64::new(1);
        let device = || {
            Arc::new(Mutex::new(DeviceInput {
                device_id: next_id.fetch_add(1, Ordering::Relaxed),
                session: None,
                overview: None,
                control: control.clone(),
                tx: tx.clone(),
                origin: Instant::now(),
                last_count: 0,
            }))
        };
        let a = device();
        let b = device();
        DeviceInput::deliver(&a, multitouch::ContactEvent::Frame(&frame(1, 0.5, 0.5)));
        assert!(a.lock().session.is_none());
        {
            let routing = control.routing.lock();
            assert_eq!(routing.ui_session, 0);
            assert_eq!(routing.next_session, 0);
        }
        for x in [0.5, 0.4] {
            DeviceInput::deliver(&b, multitouch::ContactEvent::Frame(&frame(3, x, 0.5)));
        }
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Begin { .. })
        ));
        assert_eq!(control.owner.lock().owner, Owner::Rift);
        assert_eq!(
            control.latest(control.routing.lock().ui_session).unwrap().total_x,
            0.0
        );
        DeviceInput::deliver(&b, multitouch::ContactEvent::Frame(&[]));
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::End { cancelled: false, .. })
        ));
        DeviceInput::deliver(&a, multitouch::ContactEvent::Frame(&frame(2, 0.5, 0.5)));
        assert!(a.lock().session.is_none());
        assert_eq!(control.routing.lock().ui_session, 0);
        DeviceInput::deliver(&a, multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.5)));
        {
            let input = a.lock();
            let session = input.session.as_ref().unwrap();
            assert_eq!(control.routing.lock().ui_session, session.sample.session);
        }
        for x in [0.5, 0.4] {
            DeviceInput::deliver(&a, multitouch::ContactEvent::Frame(&frame(4, x, 0.5)));
        }
        let Event::Gesture(Lifecycle::Workspace { context, .. }) = rx.try_recv().unwrap().1 else {
            panic!("four-finger workspace action");
        };
        assert_eq!(context.action.fingers, 4);
        assert!(!context.action.scrolling);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn invalid_candidate_does_not_block_four_finger_workspace_gestures() {
        for same_device in [true, false] {
            let (_, control, tx, mut rx) = setup_settings(true, 4, false);
            control.routing.lock().screens = vec![(
                CGRect::new(
                    objc2_core_foundation::CGPoint::new(-1e9, -1e9),
                    objc2_core_foundation::CGSize::new(2e9, 2e9),
                ),
                SpaceId::new(10),
                LayoutMode::Bsp,
            )];
            let device = |device_id| {
                Arc::new(Mutex::new(DeviceInput {
                    device_id,
                    session: None,
                    overview: None,
                    control: control.clone(),
                    tx: tx.clone(),
                    origin: Instant::now(),
                    last_count: 0,
                }))
            };
            let a = device(1);
            let b = device(2);
            for count in [1, 2, 3, 3] {
                DeviceInput::deliver(&a, multitouch::ContactEvent::Frame(&frame(count, 0.5, 0.5)));
                assert_eq!(
                    control.routing.lock().ui_session,
                    0,
                    "invalid contacts must leave the UI session free"
                );
            }
            let target = if same_device { &a } else { &b };
            for x in [0.5, 0.4] {
                DeviceInput::deliver(target, multitouch::ContactEvent::Frame(&frame(4, x, 0.5)));
            }
            let Event::Gesture(Lifecycle::Workspace { context, .. }) = rx.try_recv().unwrap().1
            else {
                panic!("valid four-finger workspace action");
            };
            assert_eq!(context.action.fingers, 4);
            assert!(!context.action.scrolling);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn partial_lift_deadline_cancels_without_another_contact_frame() {
        let (session, control, tx, mut rx) = setup(true);
        control.routing.lock().ui_session = 1;
        let input = Arc::new(Mutex::new(DeviceInput {
            device_id: 1,
            session: Some(session),
            overview: None,
            control,
            tx,
            origin: Instant::now(),
            last_count: 0,
        }));
        for (count, x) in [(3, 0.5), (3, 0.6), (2, 0.6)] {
            DeviceInput::deliver(&input, multitouch::ContactEvent::Frame(&frame(count, x, 0.5)));
        }
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Begin { .. })
        ));
        let (ended_tx, ended_rx) = std::sync::mpsc::channel();
        let receiver = std::thread::spawn(move || {
            ended_tx.send(rx.blocking_recv().unwrap().1).unwrap();
            rx
        });
        let event = ended_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(
            event,
            Event::Gesture(Lifecycle::End { cancelled: true, .. })
        ));
        let mut rx = receiver.join().unwrap();
        DeviceInput::deliver(&input, multitouch::ContactEvent::Frame(&[]));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn delayed_lift_is_stale_safe_and_reset_requires_a_full_lift() {
        for full_lift in [false, true] {
            let (mut session, control, tx, mut rx) = setup(true);
            // A deadline from the prior stroke cannot cancel this active session.
            session.active = true;
            session.lifting = Some(Duration::from_millis(50));
            control.routing.lock().ui_session = 1;
            control.owner.lock().session = 1;
            let input = Arc::new(Mutex::new(DeviceInput {
                device_id: 1,
                session: Some(session),
                overview: None,
                control: control.clone(),

                tx,
                origin: Instant::now() - Duration::from_millis(60),
                last_count: 2,
            }));
            input.lock().expire_lift(99, Duration::from_millis(50));
            input.lock().expire_lift(1, Duration::from_millis(49));
            assert!(rx.try_recv().is_err());
            if full_lift {
                DeviceInput::deliver(&input, multitouch::ContactEvent::Frame(&[]));
            } else {
                input.lock().expire_lift(1, Duration::from_millis(50));
            }
            assert!(matches!(
                rx.try_recv().unwrap().1,
                Event::Gesture(Lifecycle::End { cancelled: true, .. })
            ));
            input.lock().expire_lift(1, Duration::from_millis(50));
            if full_lift {
                assert!(input.lock().session.is_none());
                assert!(rx.try_recv().is_err());
                continue;
            }
            DeviceInput::deliver(&input, multitouch::ContactEvent::Reset);
            for x in [0.5, 0.6, 0.7] {
                DeviceInput::deliver(&input, multitouch::ContactEvent::Frame(&frame(3, x, 0.5)));
            }
            assert!(rx.try_recv().is_err());
            assert_eq!(control.owner.lock().owner, Owner::System);
            DeviceInput::deliver(&input, multitouch::ContactEvent::Frame(&[]));
            assert!(input.lock().session.is_none());
        }
    }

    fn frame(count: usize, x: f32, y: f32) -> Vec<Contact> {
        (0..count)
            .map(|i| {
                Contact::new(
                    0,
                    0.0,
                    i as i32,
                    ContactState::Touching,
                    Some(Finger::Index),
                    Some(Hand::Right),
                    Vector::new(Point::new(x + i as f32 * 0.05, y), Point::ZERO),
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    Vector::new(Point::ZERO, Point::ZERO),
                    0.0,
                )
            })
            .collect()
    }
    type Fixture = (DeviceSession, Control, Sender, crate::actor::Receiver<Event>);

    fn setup(scrolling: bool) -> Fixture { setup_settings(scrolling, 3, false) }
    fn setup_settings(scrolling: bool, workspace_fingers: usize, invert: bool) -> Fixture {
        let mut config = Config::default();
        config.settings.gestures.enabled = true;
        config.settings.gestures.fingers = workspace_fingers;
        config.settings.gestures.invert_horizontal_swipe = invert;
        config.settings.gestures.distance_pct = 0.08;
        config.settings.gestures.haptics_enabled = false;
        config.settings.layout.scrolling.gestures.enabled = scrolling;
        config.settings.layout.scrolling.gestures.fingers = 3;
        let settings = Settings::new(&config);
        let control = Control::new(&config);
        let mode = if scrolling {
            LayoutMode::Scrolling
        } else {
            LayoutMode::Bsp
        };
        control.configure(settings, true, false, Vec::new());
        let c = Context::new(
            1,
            0,
            SpaceId::new(10),
            (mode, if scrolling { 3 } else { workspace_fingers }),
            settings,
            Duration::ZERO,
        )
        .unwrap();
        let (tx, rx) = crate::actor::channel();
        (DeviceSession::new(c, settings, mode), control, tx, rx)
    }
    #[test]
    fn continuous_motion_commits_once_and_topology_requires_full_lift() {
        let (mut s, c, tx, mut rx) = setup(true);
        s.frame(&frame(2, 0.4, 0.4), 2, Duration::ZERO, &tx, &c);
        assert!(rx.try_recv().is_err());
        s.frame(&frame(3, 0.4, 0.4), 3, Duration::ZERO, &tx, &c);
        s.frame(&frame(3, 0.39, 0.401), 3, Duration::from_millis(10), &tx, &c);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Begin { .. })
        ));
        s.frame(&frame(3, 0.37, 0.6), 3, Duration::from_millis(20), &tx, &c);
        assert_eq!(s.owner, Owner::Rift); // committed direction ignores later wobble
        assert!((c.latest(1).unwrap().total_x + 0.08).abs() < 1e-6);
        assert!(rx.try_recv().is_err()); // no per-frame actor traffic
        s.frame(&frame(4, 0.37, 0.6), 4, Duration::from_millis(30), &tx, &c);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::End { cancelled: true, .. })
        ));
        s.frame(&frame(3, 0.2, 0.4), 3, Duration::from_millis(40), &tx, &c);
        assert!(rx.try_recv().is_err());
        s.frame(&[], 0, Duration::from_millis(50), &tx, &c);
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn workspace_threshold_and_inversion_fire_only_once() {
        for invert in [false, true] {
            let (mut s, c, tx, mut rx) = setup_settings(false, 3, invert);
            for (i, x) in [0.5, 0.49, 0.45, 0.4, 0.3].into_iter().enumerate() {
                s.frame(
                    &frame(3, x, 0.5),
                    3,
                    Duration::from_millis(i as u64 * 10),
                    &tx,
                    &c,
                );
                if i < 3 {
                    assert!(rx.try_recv().is_err());
                }
            }
            let Event::Gesture(Lifecycle::Workspace { next, context, .. }) =
                rx.try_recv().unwrap().1
            else {
                panic!("workspace action");
            };
            assert_eq!(next, !invert);
            assert_eq!(context.space, SpaceId::new(10));
            assert!(rx.try_recv().is_err());
            assert!(c.latest(1).is_none());
        }
    }
    #[test]
    fn vertical_release_and_config_reset_do_not_rearm() {
        for reset in [false, true] {
            let (mut s, c, tx, mut rx) = setup(true);
            s.frame(&frame(3, 0.5, 0.5), 3, Duration::ZERO, &tx, &c);
            if reset {
                c.reset(&tx);
                rx.try_recv().unwrap();
            }
            s.frame(
                &frame(3, if reset { 0.6 } else { 0.501 }, if reset { 0.5 } else { 0.6 }),
                3,
                Duration::from_millis(10),
                &tx,
                &c,
            );
            s.frame(&frame(3, 0.3, 0.6), 3, Duration::from_millis(20), &tx, &c);
            assert_eq!(s.owner, Owner::System);
            assert!(rx.try_recv().is_err());
            s.frame(&[], 0, Duration::from_millis(30), &tx, &c);
        }
    }

    #[test]
    fn slow_horizontal_swipe_tolerates_initial_finger_placement_noise() {
        for scrolling in [false, true] {
            let (mut s, c, tx, mut rx) = setup(scrolling);
            s.frame(&frame(3, 0.4, 0.4), 3, Duration::ZERO, &tx, &c);
            s.frame(&frame(3, 0.401, 0.405), 3, Duration::from_millis(100), &tx, &c);
            assert_eq!(
                s.owner,
                Owner::Undecided,
                "placement noise must not reject the stroke"
            );
            s.frame(&frame(3, 0.41, 0.405), 3, Duration::from_millis(500), &tx, &c);
            s.frame(&frame(3, 0.5, 0.405), 3, Duration::from_secs(5), &tx, &c);
            assert_eq!(s.owner, Owner::Rift);
            let event = rx.try_recv().unwrap().1;
            assert!(
                matches!(event, Event::Gesture(Lifecycle::Begin { .. })) && scrolling
                    || matches!(event, Event::Gesture(Lifecycle::Workspace { .. })) && !scrolling
            );
            assert!(rx.try_recv().is_err());
        }
    }
    #[test]
    fn stationary_wobble_is_filtered_without_losing_slow_accumulated_motion() {
        let (mut s, c, tx, mut rx) = setup(true);
        s.frame(&frame(3, 0.5, 0.5), 3, Duration::ZERO, &tx, &c);
        s.frame(&frame(3, 0.55, 0.5), 3, Duration::from_millis(10), &tx, &c);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Begin { .. })
        ));
        let held = c.latest(1).unwrap().total_x;
        assert_eq!(held, 0.0, "intent-recognition travel must be invisible");
        for (time, x) in [(20, 0.55005), (30, 0.54995), (40, 0.5501), (50, 0.5502)] {
            s.frame(&frame(3, x, 0.5), 3, Duration::from_millis(time), &tx, &c);
            let sample = c.latest(1).unwrap();
            assert_eq!(
                sample.total_x, held,
                "stationary fingers must not move the camera"
            );
            assert_eq!(sample.timestamp, Duration::from_millis(time));
        }
        s.frame(&frame(3, 0.5504, 0.5), 3, Duration::from_secs(1), &tx, &c);
        assert!((c.latest(1).unwrap().total_x - held - 0.0016).abs() < 1e-6);
        assert!(s.active);
        assert!(rx.try_recv().is_err());
        s.frame(&[], 0, Duration::from_millis(1010), &tx, &c);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::End { cancelled: false, .. })
        ));
    }
    #[test]
    fn dock_delivery_prevents_a_late_physical_claim() {
        for native_owner in [Owner::System, Owner::Rift] {
            let (mut s, c, tx, mut rx) = setup(true);
            c.ownership_guard().dock_owner = Some(native_owner);
            s.frame(&frame(3, 0.5, 0.5), 3, Duration::ZERO, &tx, &c);
            s.frame(&frame(3, 0.6, 0.5), 3, Duration::from_secs(1), &tx, &c);
            if native_owner == Owner::System {
                assert!(
                    rx.try_recv().is_err(),
                    "Dock and Rift must not both handle a stroke"
                );
            } else {
                assert!(
                    matches!(rx.try_recv().unwrap().1, Event::Gesture(Lifecycle::Begin { .. })),
                    "reserving native delivery must still allow slow physical recognition"
                );
            }
        }
    }
    #[test]
    fn sequential_finger_lift_keeps_normal_release() {
        let (mut s, c, tx, mut rx) = setup(true);
        for (time, count, x) in [
            (0, 3, 0.5),
            (10, 3, 0.51),
            (20, 3, 0.55),
            (25, 2, 0.55),
            (30, 0, 0.55),
        ] {
            s.frame(
                &frame(count, x, 0.5),
                count,
                Duration::from_millis(time),
                &tx,
                &c,
            );
        }
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Begin { .. })
        ));
        let Event::Gesture(Lifecycle::End { sample, cancelled }) = rx.try_recv().unwrap().1 else {
            panic!("release");
        };
        assert!(
            !cancelled,
            "lifting fingers one at a time is an ordinary release"
        );
        assert_eq!(sample.timestamp, Duration::from_millis(30));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn scrolling_and_workspace_swipes_can_use_distinct_finger_counts() {
        let (mut s, c, tx, mut rx) = setup_settings(true, 4, false);
        for (time, count, x) in [(0, 1, 0.5), (5, 3, 0.5), (10, 4, 0.5), (20, 4, 0.4)] {
            s.frame(
                &frame(count, x, 0.5),
                count,
                Duration::from_millis(time),
                &tx,
                &c,
            );
        }
        let Event::Gesture(Lifecycle::Workspace { next, .. }) =
            rx.try_recv().expect("four-finger workspace swipe").1
        else {
            panic!("workspace action");
        };
        assert!(next);
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn partial_lift_that_stays_down_cancels_and_never_rearms() {
        let (mut s, c, tx, mut rx) = setup(true);
        s.frame(&frame(3, 0.5, 0.5), 3, Duration::ZERO, &tx, &c);
        s.frame(&frame(3, 0.55, 0.5), 3, Duration::from_millis(10), &tx, &c);
        rx.try_recv().unwrap();
        s.frame(&frame(2, 0.55, 0.5), 2, Duration::from_millis(20), &tx, &c);
        assert!(rx.try_recv().is_err());
        s.frame(&frame(2, 0.55, 0.5), 2, Duration::from_millis(75), &tx, &c);
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::End { cancelled: true, .. })
        ));
        s.frame(&frame(3, 0.7, 0.5), 3, Duration::from_millis(80), &tx, &c);
        assert!(rx.try_recv().is_err());
        s.frame(&[], 0, Duration::from_millis(90), &tx, &c);
        assert!(rx.try_recv().is_err());
    }

    fn overview_device(
        workspace_swipes: bool,
        overview_enabled: bool,
        overview_open: bool,
    ) -> (Control, Sender, crate::actor::Receiver<Event>) {
        let mut config = Config::default();
        config.settings.gestures.enabled = workspace_swipes;
        config.settings.gestures.overview_swipe = true;
        config.settings.gestures.fingers = 3;
        config.settings.gestures.haptics_enabled = false;
        config.settings.layout.scrolling.gestures.enabled = false;
        config.settings.ui.mission_control.enabled = overview_enabled;
        let settings = Settings::new(&config);
        let control = Control::new(&config);
        control.configure(settings, true, overview_open, vec![(
            CGRect::new(
                CGPoint::new(-1e9, -1e9),
                objc2_core_foundation::CGSize::new(2e9, 2e9),
            ),
            SpaceId::new(10),
            LayoutMode::Bsp,
        )]);
        let (tx, rx) = crate::actor::channel();
        (control, tx, rx)
    }

    #[test]
    fn overview_swipe_opens_closes_undoes_and_ignores_redundant_directions() {
        let (control, tx, mut rx) = overview_device(false, true, false);
        let t0 = Instant::now();
        let dev = Arc::new(Mutex::new(DeviceInput {
            device_id: 1,
            session: None,
            overview: None,
            control: control.clone(),
            tx: tx.clone(),
            origin: t0,
            last_count: 0,
        }));

        // Down while closed does nothing.
        DeviceInput::deliver_at(&dev, multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.5)), t0);
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.40)),
            t0 + Duration::from_millis(10),
        );
        assert!(rx.try_recv().is_err());
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&[]),
            t0 + Duration::from_millis(20),
        );

        // Up while closed opens once, and reversing mid-swipe by 0.07 undoes it.
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.40)),
            t0 + Duration::from_millis(30),
        );
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.48)),
            t0 + Duration::from_millis(40),
        );
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Overview { open: true })
        ));
        // Further upward travel updates peak without firing again.
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.60)),
            t0 + Duration::from_millis(50),
        );
        assert!(rx.try_recv().is_err());
        // Small pullback (< 0.07) does not undo.
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.55)),
            t0 + Duration::from_millis(60),
        );
        assert!(rx.try_recv().is_err());
        // Reversing by >= 0.07 from peak (0.60 -> 0.52) closes it.
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.52)),
            t0 + Duration::from_millis(70),
        );
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Overview { open: false })
        ));
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&[]),
            t0 + Duration::from_millis(80),
        );

        // With overview open: up does nothing, down closes.
        let settings = control.routing.lock().settings;
        let screens = control.routing.lock().screens.clone();
        control.configure(settings, true, true, screens);
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.40)),
            t0 + Duration::from_millis(90),
        );
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.50)),
            t0 + Duration::from_millis(100),
        );
        assert!(rx.try_recv().is_err());
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&[]),
            t0 + Duration::from_millis(110),
        );
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.50)),
            t0 + Duration::from_millis(120),
        );
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.42)),
            t0 + Duration::from_millis(130),
        );
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Overview { open: false })
        ));
    }

    #[test]
    fn overview_swipe_disabled_when_mission_control_off_and_independent_of_sideways() {
        // Overview switched off -> swipe does nothing.
        let (control, tx, mut rx) = overview_device(false, false, false);
        let t0 = Instant::now();
        let dev = Arc::new(Mutex::new(DeviceInput {
            device_id: 1,
            session: None,
            overview: None,
            control: control.clone(),
            tx: tx.clone(),
            origin: t0,
            last_count: 0,
        }));
        DeviceInput::deliver_at(&dev, multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.4)), t0);
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.55)),
            t0 + Duration::from_millis(10),
        );
        assert!(rx.try_recv().is_err());
        assert!(!control.should_block_scroll(t0 + Duration::from_millis(10), false));

        // Sideways swipe locks out vertical overview swipe, and vertical locks out sideways.
        let (control, tx, mut rx) = overview_device(true, true, false);
        let dev = Arc::new(Mutex::new(DeviceInput {
            device_id: 1,
            session: None,
            overview: None,
            control: control.clone(),
            tx: tx.clone(),
            origin: t0,
            last_count: 0,
        }));
        DeviceInput::deliver_at(&dev, multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.5)), t0);
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.4, 0.5)),
            t0 + Duration::from_millis(10),
        );
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Workspace { .. })
        ));
        // Later vertical drift in the same sideways stroke must NOT open overview.
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.4, 0.7)),
            t0 + Duration::from_millis(20),
        );
        assert!(rx.try_recv().is_err());
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&[]),
            t0 + Duration::from_millis(30),
        );

        // Vertical swipe first, then sideways drift must NOT switch workspace.
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.4)),
            t0 + Duration::from_millis(40),
        );
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.5)),
            t0 + Duration::from_millis(50),
        );
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Overview { open: true })
        ));
        DeviceInput::deliver_at(
            &dev,
            multitouch::ContactEvent::Frame(&frame(3, 0.2, 0.5)),
            t0 + Duration::from_millis(60),
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn overview_swipe_blocks_scroll_across_staggered_lift_and_two_devices() {
        let (control, tx, mut rx) = overview_device(false, true, false);
        let t0 = Instant::now();
        let make_dev = |id| {
            Arc::new(Mutex::new(DeviceInput {
                device_id: id,
                session: None,
                overview: None,
                control: control.clone(),
                tx: tx.clone(),
                origin: t0,
                last_count: 0,
            }))
        };
        let pad_a = make_dev(1);
        let pad_b = make_dev(2);

        // Two-finger scroll on pad B is never blocked when idle.
        DeviceInput::deliver_at(&pad_b, multitouch::ContactEvent::Frame(&frame(2, 0.5, 0.5)), t0);
        assert!(!control.should_block_scroll(t0, false));

        // Three-finger swipe up on pad A blocks scroll immediately.
        DeviceInput::deliver_at(&pad_a, multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.4)), t0);
        assert!(control.should_block_scroll(t0, false));
        DeviceInput::deliver_at(
            &pad_a,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.5)),
            t0 + Duration::from_millis(10),
        );
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Overview { open: true })
        ));

        // Fingers lift one at a time (3 -> 2 -> 1): scroll remains blocked!
        DeviceInput::deliver_at(
            &pad_a,
            multitouch::ContactEvent::Frame(&frame(2, 0.5, 0.5)),
            t0 + Duration::from_millis(20),
        );
        assert!(control.should_block_scroll(t0 + Duration::from_millis(20), false));
        DeviceInput::deliver_at(
            &pad_a,
            multitouch::ContactEvent::Frame(&frame(1, 0.5, 0.5)),
            t0 + Duration::from_millis(30),
        );
        assert!(control.should_block_scroll(t0 + Duration::from_millis(30), false));

        // Full lift at t_lift = t0 + 40ms.
        let t_lift = t0 + Duration::from_millis(40);
        DeviceInput::deliver_at(&pad_a, multitouch::ContactEvent::Frame(&[]), t_lift);
        // Settle window: < 250ms blocks both normal and momentum scroll.
        assert!(control.should_block_scroll(t_lift + Duration::from_millis(249), false));
        assert!(control.should_block_scroll(t_lift + Duration::from_millis(249), true));
        // Between 250ms and 1500ms: normal scroll passes, momentum scroll still blocked.
        assert!(!control.should_block_scroll(t_lift + Duration::from_millis(250), false));
        assert!(control.should_block_scroll(t_lift + Duration::from_millis(250), true));
        assert!(control.should_block_scroll(t_lift + Duration::from_millis(1499), true));
        // At 1500ms: momentum passes too.
        assert!(!control.should_block_scroll(t_lift + Duration::from_millis(1500), true));

        // Independent second device can also swipe down to close overview.
        let settings = control.routing.lock().settings;
        let screens = control.routing.lock().screens.clone();
        control.configure(settings, true, true, screens);
        DeviceInput::deliver_at(
            &pad_b,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.6)),
            t_lift + Duration::from_millis(1600),
        );
        DeviceInput::deliver_at(
            &pad_b,
            multitouch::ContactEvent::Frame(&frame(3, 0.5, 0.5)),
            t_lift + Duration::from_millis(1610),
        );
        assert!(matches!(
            rx.try_recv().unwrap().1,
            Event::Gesture(Lifecycle::Overview { open: false })
        ));
    }

    #[test]
    fn overview_swipe_keeps_scroll_block_when_overlapping_device_cancels() {
        let now = Instant::now();
        for overlap in [false, true] {
            let mut block = OverviewScrollBlock::default();
            block.begin(1);
            if overlap {
                block.begin(2);
            }
            block.end(1, now);
            assert!(block.should_block(now, false));
            if overlap {
                block.cancel(2);
            }
            assert!(
                block.should_block(now + Duration::from_millis(10), false),
                "overlap={overlap}: settle window must survive cancelling another pad"
            );
            assert!(
                block.should_block(now + Duration::from_millis(400), true),
                "overlap={overlap}: momentum window must survive cancelling another pad"
            );
            assert!(
                !block.should_block(now + Duration::from_millis(1500), true),
                "overlap={overlap}: momentum window must expire at 1500 ms"
            );
        }
    }
}
