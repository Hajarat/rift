//! Main-thread overlay actor for focus rings.
//!
//! Events only wake the overlay; live window geometry, level, opacity, and visibility
//! are always read from WindowServer right before placing a panel.

use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::NSWindowLevel;
use objc2_core_foundation::CGRect;
use tracing::{instrument, warn};

use crate::actor;
use crate::actor::spaces::ForwardedSpaceState;
use crate::common::collections::{HashMap, HashSet};
use crate::common::config::{BorderSettings, GapSettings};
use crate::sys::display_link::DisplayLink;
use crate::sys::geometry::CGRectExt;
use crate::sys::overlay_panel::OverlayPanel;
use crate::sys::screen::{CoordinateConverter, ScreenInfo, SpaceId};
use crate::sys::window_server::{self, LiveWindowInfo, WindowServerId};
use crate::ui::focus_border::{RingGeometry, RingStyle};

const EFFECTIVELY_INVISIBLE_ALPHA: f32 = 0.01;
const DISPLAY_LINK_IDLE_TIMEOUT: Duration = Duration::from_millis(150);

/// One window that should receive a focus or unfocused ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingTarget {
    pub window_server_id: WindowServerId,
    pub focused: bool,
    /// The Space the window is on. Its ring is drawn only while that Space is on a screen.
    pub space: SpaceId,
}

/// Complete desired set of overlay rings computed by the reactor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OverlayTargets {
    pub rings: Vec<RingTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowWakeKind {
    Moved,
    Changed,
}

#[derive(Debug)]
pub enum Event {
    TargetsUpdated(OverlayTargets),
    WindowWake {
        window_server_id: WindowServerId,
        kind: WindowWakeKind,
    },
    OverviewBounds(Vec<CGRect>),
    SpaceStateUpdated(CoordinateConverter, ForwardedSpaceState),
    ActiveSpaceChanged,
    ConfigUpdated {
        border: BorderSettings,
        gaps: GapSettings,
    },
    DisplayTick(u32),
}

pub type Sender = actor::Sender<Event>;
pub type Receiver = actor::Receiver<Event>;

/// Source of live window geometry and visibility.
pub(crate) trait WindowSource {
    fn read_window(&self, id: WindowServerId) -> Option<LiveWindowInfo>;
}

struct LiveWindowSource;

impl WindowSource for LiveWindowSource {
    fn read_window(&self, id: WindowServerId) -> Option<LiveWindowInfo> {
        window_server::live_window_info(id)
    }
}

/// Panel abstraction so the overlay state machine can be tested without AppKit.
pub(crate) trait RingPanel {
    fn set_frame(&self, appkit_frame: CGRect);
    fn set_ring_appearance(&self, geometry: &RingGeometry, style: &RingStyle);
    /// Returns whether the panel is on screen afterwards.
    fn order_below(&self, target_window_number: isize, level: NSWindowLevel) -> bool;
    fn hide(&self);
    fn is_visible(&self) -> bool;
}

impl RingPanel for OverlayPanel {
    fn set_frame(&self, appkit_frame: CGRect) { OverlayPanel::set_frame(self, appkit_frame); }

    fn set_ring_appearance(&self, geometry: &RingGeometry, style: &RingStyle) {
        OverlayPanel::set_ring_appearance(self, geometry, style);
    }

    fn order_below(&self, target_window_number: isize, level: NSWindowLevel) -> bool {
        OverlayPanel::order_below(self, target_window_number, level)
    }

    fn hide(&self) { OverlayPanel::hide(self); }

    fn is_visible(&self) -> bool { OverlayPanel::is_visible(self) }
}

pub(crate) trait PanelFactory {
    type Panel: RingPanel;
    fn create(&mut self) -> Option<Self::Panel>;
}

struct AppKitPanelFactory {
    mtm: MainThreadMarker,
}

impl PanelFactory for AppKitPanelFactory {
    type Panel = OverlayPanel;

    fn create(&mut self) -> Option<Self::Panel> { OverlayPanel::new(self.mtm) }
}

/// A running display clock. It posts one tick, then stays silent until that tick is acknowledged.
pub(crate) trait RingClock {
    fn acknowledge(&self);
}

impl RingClock for DisplayLink {
    fn acknowledge(&self) { let _ = self.latest(); }
}

pub(crate) trait DisplayLinkFactory {
    type Link: RingClock;
    fn start(&mut self, display_id: u32) -> Self::Link;
}

struct AppKitDisplayLinkFactory {
    tx: Sender,
}

impl DisplayLinkFactory for AppKitDisplayLinkFactory {
    type Link = DisplayLink;

    fn start(&mut self, display_id: u32) -> Self::Link {
        let tx = self.tx.clone();
        DisplayLink::for_display_callback(display_id, move || {
            tx.send(Event::DisplayTick(display_id));
        })
    }
}

/// Panel-local cutout shape, independent of screen position, so pure moves reuse the path.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LocalRingShape {
    outer_rect: CGRect,
    outer_radius: f64,
    inner_rect: CGRect,
    inner_radius: f64,
}

impl From<&RingGeometry> for LocalRingShape {
    fn from(geometry: &RingGeometry) -> Self {
        Self {
            outer_rect: geometry.outer_rect,
            outer_radius: geometry.outer_radius,
            inner_rect: geometry.inner_rect,
            inner_radius: geometry.inner_radius,
        }
    }
}

struct PanelSlot<P> {
    panel: P,
    placed_frame: Option<CGRect>,
    placed_shape: Option<LocalRingShape>,
    placed_style: Option<RingStyle>,
    ordered_level: Option<NSWindowLevel>,
}

impl<P: RingPanel> PanelSlot<P> {
    fn new(panel: P) -> Self {
        Self {
            panel,
            placed_frame: None,
            placed_shape: None,
            placed_style: None,
            ordered_level: None,
        }
    }

    fn hide(&mut self) {
        if self.panel.is_visible() {
            self.panel.hide();
        }
        self.placed_frame = None;
        self.ordered_level = None;
    }
}

struct ActiveLink<L> {
    link: L,
    last_change: Instant,
}

/// A ring that is on screen after placement.
struct PlacedRing {
    display_id: u32,
    frame_changed: bool,
}

pub(crate) struct OverlayCore<S, F, D>
where
    F: PanelFactory,
    D: DisplayLinkFactory, {
    border: BorderSettings,
    gaps: GapSettings,
    targets: OverlayTargets,
    coordinate_converter: CoordinateConverter,
    screens: Vec<ScreenInfo>,
    overview_bounds: Vec<CGRect>,
    panels: HashMap<WindowServerId, PanelSlot<F::Panel>>,
    failed_windows: HashSet<WindowServerId>,
    display_links: HashMap<u32, ActiveLink<D::Link>>,
    window_source: S,
    panel_factory: F,
    link_factory: D,
}

impl<S, F, D> OverlayCore<S, F, D>
where
    S: WindowSource,
    F: PanelFactory,
    D: DisplayLinkFactory,
{
    pub(crate) fn new(
        border: BorderSettings,
        gaps: GapSettings,
        coordinate_converter: CoordinateConverter,
        window_source: S,
        panel_factory: F,
        link_factory: D,
    ) -> Self {
        Self {
            border,
            gaps,
            targets: OverlayTargets::default(),
            coordinate_converter,
            screens: Vec::new(),
            overview_bounds: Vec::new(),
            panels: HashMap::default(),
            failed_windows: HashSet::default(),
            display_links: HashMap::default(),
            window_source,
            panel_factory,
            link_factory,
        }
    }

    pub(crate) fn handle_event(&mut self, event: Event, now: Instant) {
        match event {
            Event::TargetsUpdated(targets) => self.replace_targets(targets),
            Event::WindowWake { window_server_id, kind } => {
                if !self.border.enabled {
                    return;
                }
                let Some(target) = self
                    .targets
                    .rings
                    .iter()
                    .find(|t| t.window_server_id == window_server_id)
                    .cloned()
                else {
                    return;
                };
                match kind {
                    WindowWakeKind::Moved => {
                        if let Some(ring) = self.place_target(&target, false) {
                            self.ensure_display_link(&ring, now);
                        }
                    }
                    WindowWakeKind::Changed => {
                        let _ = self.place_target(&target, true);
                    }
                }
            }
            Event::OverviewBounds(bounds) => {
                if self.overview_bounds == bounds {
                    return;
                }
                self.overview_bounds = bounds;
                if self.border.enabled {
                    self.place_all(false);
                }
            }
            Event::SpaceStateUpdated(converter, space_state) => {
                if !space_state.authoritative {
                    return;
                }
                self.coordinate_converter = converter;
                self.screens = space_state.screens;
                let screens = &self.screens;
                self.display_links
                    .retain(|id, _| screens.iter().any(|screen| screen.id.as_u32() == *id));
                for slot in self.panels.values_mut() {
                    slot.placed_frame = None;
                }
                if self.border.enabled {
                    let reorder =
                        space_state.should_force_refresh_layout || space_state.display_set_changed;
                    self.place_all(reorder);
                }
            }
            // These targets describe the Spaces being left. The reactor has been invalidated, so
            // it always publishes again once the new Spaces are known.
            Event::ActiveSpaceChanged => self.replace_targets(OverlayTargets::default()),
            Event::ConfigUpdated { border, gaps } => {
                self.border = border;
                self.gaps = gaps;
                if !self.border.enabled {
                    self.panels.clear();
                    self.failed_windows.clear();
                    self.display_links.clear();
                    return;
                }
                self.place_all(true);
            }
            Event::DisplayTick(display_id) => self.follow_display(display_id, now),
        }
    }

    fn replace_targets(&mut self, targets: OverlayTargets) {
        self.targets = targets;
        self.prune_panels();
        if !self.border.enabled || self.targets.rings.is_empty() {
            self.display_links.clear();
            return;
        }
        self.place_all(true);
    }

    /// Moves the rings on one display for one frame, and stops its clock once they are still.
    fn follow_display(&mut self, display_id: u32, now: Instant) {
        // A tick can still be queued when its clock has already been dropped.
        let Some(active) = self.display_links.get(&display_id) else {
            return;
        };
        active.link.acknowledge();
        let mut changed = false;
        for target in self.targets.rings.clone() {
            let Some(info) = self.window_source.read_window(target.window_server_id) else {
                self.hide_panel(target.window_server_id);
                continue;
            };
            // Another display's clock must see its own rings change, or it stops too early.
            if self
                .display_for_bounds(info.bounds)
                .is_some_and(|id| id != display_id && self.display_links.contains_key(&id))
            {
                continue;
            }
            changed |=
                self.place_window(&target, info, false).is_some_and(|ring| ring.frame_changed);
        }
        if let Some(active) = self.display_links.get_mut(&display_id) {
            if changed {
                active.last_change = now;
            } else if now.saturating_duration_since(active.last_change) >= DISPLAY_LINK_IDLE_TIMEOUT
            {
                self.display_links.remove(&display_id);
            }
        }
    }

    fn prune_panels(&mut self) {
        let live: HashSet<WindowServerId> =
            self.targets.rings.iter().map(|t| t.window_server_id).collect();
        self.panels.retain(|id, _| live.contains(id));
        self.failed_windows.retain(|id| live.contains(id));
    }

    fn place_all(&mut self, reorder: bool) {
        let targets = self.targets.rings.clone();
        for target in &targets {
            let _ = self.place_target(target, reorder);
        }
    }

    /// Reads the live window and places or hides its ring.
    fn place_target(&mut self, target: &RingTarget, reorder: bool) -> Option<PlacedRing> {
        let Some(info) = self.window_source.read_window(target.window_server_id) else {
            self.hide_panel(target.window_server_id);
            return None;
        };
        self.place_window(target, info, reorder)
    }

    /// Places or hides the ring of a window just read from WindowServer.
    /// Returns `None` when no ring is on screen afterwards.
    fn place_window(
        &mut self,
        target: &RingTarget,
        info: LiveWindowInfo,
        reorder: bool,
    ) -> Option<PlacedRing> {
        let id = target.window_server_id;
        let Some(style) = self.style_for_target(target) else {
            self.hide_panel(id);
            return None;
        };

        if !info.ordered_in || info.alpha <= EFFECTIVELY_INVISIBLE_ALPHA {
            self.hide_panel(id);
            return None;
        }

        let Some(geometry) = RingGeometry::compute(info.bounds, style.width, info.corner_radius)
        else {
            self.hide_panel(id);
            return None;
        };

        if self.overview_bounds.iter().any(|b| rects_intersect(*b, geometry.panel_frame)) {
            self.hide_panel(id);
            return None;
        }

        let display_id = self.display_for_bounds(info.bounds)?;
        let Some(appkit_frame) = self.coordinate_converter.convert_rect(geometry.panel_frame)
        else {
            self.hide_panel(id);
            return None;
        };

        if !self.panels.contains_key(&id) {
            if self.failed_windows.contains(&id) {
                return None;
            }
            let Some(panel) = self.panel_factory.create() else {
                warn!(
                    wsid = id.as_u32(),
                    "could not create overlay panel for window; skipping ring"
                );
                self.failed_windows.insert(id);
                return None;
            };
            self.panels.insert(id, PanelSlot::new(panel));
        }

        let Some(slot) = self.panels.get_mut(&id) else {
            return None;
        };

        let frame_changed = slot.placed_frame != Some(appkit_frame);
        if frame_changed {
            slot.panel.set_frame(appkit_frame);
            slot.placed_frame = Some(appkit_frame);
        }

        let shape = LocalRingShape::from(&geometry);
        if slot.placed_shape != Some(shape) || slot.placed_style != Some(style) {
            slot.panel.set_ring_appearance(&geometry, &style);
            slot.placed_shape = Some(shape);
            slot.placed_style = Some(style);
        }

        let level = info.level as NSWindowLevel;
        if reorder || !slot.panel.is_visible() || slot.ordered_level != Some(level) {
            if !slot.panel.order_below(id.as_u32() as isize, level) {
                warn!(
                    wsid = id.as_u32(),
                    "could not order overlay panel behind window; skipping ring"
                );
                self.panels.remove(&id);
                self.failed_windows.insert(id);
                return None;
            }
            slot.ordered_level = Some(level);
        }

        Some(PlacedRing { display_id, frame_changed })
    }

    fn hide_panel(&mut self, id: WindowServerId) {
        if let Some(slot) = self.panels.get_mut(&id) {
            slot.hide();
        }
    }

    /// `None` when the target's Space is not on a screen, or the gaps leave no room for its ring.
    fn style_for_target(&self, target: &RingTarget) -> Option<RingStyle> {
        let screen = self.screens.iter().find(|screen| screen.space == Some(target.space))?;
        if target.focused {
            Some(RingStyle {
                width: self.border.width,
                start_color: self.border.start_rgba(),
                end_color: self.border.end_rgba(),
            })
        } else {
            let effective_gaps = self.gaps.effective_for_display(screen.display_uuid_opt());
            let width = self.border.unfocused_width(&effective_gaps.inner)?;
            let color = self.border.unfocused_rgba();
            Some(RingStyle {
                width,
                start_color: color,
                end_color: color,
            })
        }
    }

    fn display_for_bounds(&self, bounds: CGRect) -> Option<u32> {
        let center = bounds.mid();
        self.screens
            .iter()
            .find(|screen| screen.frame.contains(center))
            .or_else(|| self.screens.iter().find(|screen| rects_intersect(screen.frame, bounds)))
            .or_else(|| self.screens.first())
            .map(|screen| screen.id.as_u32())
    }

    fn ensure_display_link(&mut self, ring: &PlacedRing, now: Instant) {
        if let Some(active) = self.display_links.get_mut(&ring.display_id)
            && now.saturating_duration_since(active.last_change) < DISPLAY_LINK_IDLE_TIMEOUT
        {
            if ring.frame_changed {
                active.last_change = now;
            }
            return;
        }
        // Either no clock, or one past its timeout that never ticked to retire itself.
        let link = self.link_factory.start(ring.display_id);
        self.display_links
            .insert(ring.display_id, ActiveLink { link, last_change: now });
    }
}

fn rects_intersect(a: CGRect, b: CGRect) -> bool {
    a.min().x < b.max().x && a.max().x > b.min().x && a.min().y < b.max().y && a.max().y > b.min().y
}

fn can_coalesce(current: &Event, next: &Event) -> bool {
    match (current, next) {
        (Event::TargetsUpdated(_), Event::TargetsUpdated(_)) => true,
        (Event::DisplayTick(a), Event::DisplayTick(b)) => a == b,
        (
            Event::WindowWake {
                window_server_id: a,
                kind: WindowWakeKind::Moved,
            },
            Event::WindowWake {
                window_server_id: b,
                kind: WindowWakeKind::Moved,
            },
        ) => a == b,
        _ => false,
    }
}

pub struct Overlay {
    rx: Receiver,
    core: OverlayCore<LiveWindowSource, AppKitPanelFactory, AppKitDisplayLinkFactory>,
}

impl Overlay {
    pub fn new(
        border: BorderSettings,
        gaps: GapSettings,
        rx: Receiver,
        tx: Sender,
        mtm: MainThreadMarker,
        coordinate_converter: CoordinateConverter,
    ) -> Self {
        let core = OverlayCore::new(
            border,
            gaps,
            coordinate_converter,
            LiveWindowSource,
            AppKitPanelFactory { mtm },
            AppKitDisplayLinkFactory { tx },
        );
        Self { rx, core }
    }

    pub async fn run(mut self) {
        let mut pending = None;
        loop {
            let next = if pending.is_some() {
                pending.take()
            } else {
                self.rx.recv().await
            };
            let Some((mut span, mut event)) = next else { break };

            for _ in 0..32 {
                let Ok((next_span, next_event)) = self.rx.try_recv() else {
                    break;
                };
                if can_coalesce(&event, &next_event) {
                    (span, event) = (next_span, next_event);
                } else {
                    pending = Some((next_span, next_event));
                    break;
                }
            }

            let _guard = span.enter();
            objc2::rc::autoreleasepool(|_| self.handle_event(event));
        }
    }

    #[instrument(name = "overlay::handle_event", skip_all)]
    fn handle_event(&mut self, event: Event) { self.core.handle_event(event, Instant::now()); }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use objc2_core_foundation::{CGPoint, CGSize};

    use super::*;
    use crate::common::config::InnerGaps;
    use crate::sys::screen::ScreenId;

    #[derive(Default)]
    struct FakeWindowSource {
        windows: Rc<RefCell<HashMap<WindowServerId, LiveWindowInfo>>>,
        reads: Cell<usize>,
    }

    impl WindowSource for FakeWindowSource {
        fn read_window(&self, id: WindowServerId) -> Option<LiveWindowInfo> {
            self.reads.set(self.reads.get() + 1);
            self.windows.borrow().get(&id).copied()
        }
    }

    #[derive(Default, Debug)]
    struct FakePanelState {
        visible: bool,
        frame: Option<CGRect>,
        geometry: Option<RingGeometry>,
        style: Option<RingStyle>,
        appearance_calls: usize,
        ordered_below: Option<(isize, NSWindowLevel)>,
        order_calls: usize,
        dropped: bool,
    }

    struct FakePanel {
        state: Rc<RefCell<FakePanelState>>,
        unorderable: Rc<RefCell<HashSet<WindowServerId>>>,
    }

    impl RingPanel for FakePanel {
        fn set_frame(&self, appkit_frame: CGRect) {
            self.state.borrow_mut().frame = Some(appkit_frame);
        }

        fn set_ring_appearance(&self, geometry: &RingGeometry, style: &RingStyle) {
            let mut s = self.state.borrow_mut();
            s.geometry = Some(*geometry);
            s.style = Some(*style);
            s.appearance_calls += 1;
        }

        fn order_below(&self, target_window_number: isize, level: NSWindowLevel) -> bool {
            let target = WindowServerId::new(target_window_number as u32);
            let mut s = self.state.borrow_mut();
            s.visible = !self.unorderable.borrow().contains(&target);
            s.ordered_below = Some((target_window_number, level));
            s.order_calls += 1;
            s.visible
        }

        fn hide(&self) { self.state.borrow_mut().visible = false; }

        fn is_visible(&self) -> bool { self.state.borrow().visible }
    }

    impl Drop for FakePanel {
        fn drop(&mut self) {
            let mut s = self.state.borrow_mut();
            s.visible = false;
            s.dropped = true;
        }
    }

    #[derive(Default)]
    struct FakePanelFactory {
        created: Rc<RefCell<Vec<Rc<RefCell<FakePanelState>>>>>,
        unorderable: Rc<RefCell<HashSet<WindowServerId>>>,
    }

    impl PanelFactory for FakePanelFactory {
        type Panel = FakePanel;

        fn create(&mut self) -> Option<Self::Panel> {
            let state = Rc::new(RefCell::new(FakePanelState::default()));
            self.created.borrow_mut().push(state.clone());
            Some(FakePanel {
                state,
                unorderable: self.unorderable.clone(),
            })
        }
    }

    /// The clocks running now. Like `DisplayLink`, each one posts a tick and then nothing more
    /// until that tick is acknowledged.
    #[derive(Default)]
    struct FakeClocks {
        started: usize,
        unacknowledged: HashMap<u32, (usize, bool)>,
    }

    impl FakeClocks {
        fn contains(&self, display_id: &u32) -> bool {
            self.unacknowledged.contains_key(display_id)
        }

        fn is_empty(&self) -> bool { self.unacknowledged.is_empty() }

        /// One screen refresh. Returns whether the clock posts a tick.
        fn refresh(&mut self, display_id: u32) -> bool {
            self.unacknowledged
                .get_mut(&display_id)
                .is_some_and(|(_, pending)| !std::mem::replace(pending, true))
        }
    }

    struct FakeLink {
        display_id: u32,
        id: usize,
        clocks: Rc<RefCell<FakeClocks>>,
    }

    impl RingClock for FakeLink {
        fn acknowledge(&self) {
            if let Some((_, pending)) =
                self.clocks.borrow_mut().unacknowledged.get_mut(&self.display_id)
            {
                *pending = false;
            }
        }
    }

    impl Drop for FakeLink {
        fn drop(&mut self) {
            let mut clocks = self.clocks.borrow_mut();
            let running = &mut clocks.unacknowledged;
            if running.get(&self.display_id).is_some_and(|(id, _)| *id == self.id) {
                running.remove(&self.display_id);
            }
        }
    }

    #[derive(Default)]
    struct FakeLinkFactory {
        clocks: Rc<RefCell<FakeClocks>>,
    }

    impl DisplayLinkFactory for FakeLinkFactory {
        type Link = FakeLink;

        fn start(&mut self, display_id: u32) -> Self::Link {
            let mut clocks = self.clocks.borrow_mut();
            clocks.started += 1;
            let id = clocks.started;
            clocks.unacknowledged.insert(display_id, (id, false));
            FakeLink {
                display_id,
                id,
                clocks: self.clocks.clone(),
            }
        }
    }

    fn live_win(x: f64, y: f64, w: f64, h: f64) -> LiveWindowInfo {
        LiveWindowInfo {
            bounds: CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)),
            level: 0,
            alpha: 1.0,
            ordered_in: true,
            corner_radius: Some(12.0),
        }
    }

    /// Displays 1 and 2 sit side by side.
    fn screen(id: u32, space: Option<u64>) -> ScreenInfo {
        ScreenInfo {
            id: ScreenId::new(id),
            frame: CGRect::new(
                CGPoint::new(1920.0 * f64::from(id - 1), 0.0),
                CGSize::new(1920.0, 1080.0),
            ),
            backing_scale: 2.0,
            is_builtin: id == 1,
            display_uuid: format!("display-{id}"),
            name: None,
            space: space.map(SpaceId::new),
        }
    }

    fn ring(id: u32, focused: bool, space: u64) -> RingTarget {
        RingTarget {
            window_server_id: WindowServerId::new(id),
            focused,
            space: SpaceId::new(space),
        }
    }

    fn targets(rings: Vec<RingTarget>) -> Event { Event::TargetsUpdated(OverlayTargets { rings }) }

    fn wake(id: u32, kind: WindowWakeKind) -> Event {
        Event::WindowWake {
            window_server_id: WindowServerId::new(id),
            kind,
        }
    }

    fn spaces(left: u64, right: u64) -> Event {
        Event::SpaceStateUpdated(CoordinateConverter::from_height(1080.0), ForwardedSpaceState {
            authoritative: true,
            screens: vec![screen(1, Some(left)), screen(2, Some(right))],
            ..Default::default()
        })
    }

    fn make_core() -> (
        OverlayCore<FakeWindowSource, FakePanelFactory, FakeLinkFactory>,
        Rc<RefCell<HashMap<WindowServerId, LiveWindowInfo>>>,
        Rc<RefCell<Vec<Rc<RefCell<FakePanelState>>>>>,
        Rc<RefCell<FakeClocks>>,
    ) {
        let windows = Rc::new(RefCell::new(HashMap::default()));
        let created = Rc::new(RefCell::new(Vec::new()));
        let active_links = Rc::new(RefCell::new(FakeClocks::default()));
        let gaps = GapSettings {
            inner: InnerGaps { horizontal: 8.0, vertical: 8.0 },
            ..GapSettings::default()
        };
        let mut core = OverlayCore::new(
            BorderSettings::default(),
            gaps,
            CoordinateConverter::from_height(1080.0),
            FakeWindowSource {
                windows: windows.clone(),
                ..Default::default()
            },
            FakePanelFactory {
                created: created.clone(),
                ..Default::default()
            },
            FakeLinkFactory { clocks: active_links.clone() },
        );
        core.screens = vec![screen(1, Some(1)), screen(2, Some(2))];
        (core, windows, created, active_links)
    }

    #[test]
    fn stale_focus_target_hides_when_window_disappears() {
        let (mut core, windows, created, _) = make_core();
        let wsid = WindowServerId::new(42);
        let t0 = Instant::now();

        windows.borrow_mut().insert(wsid, live_win(100.0, 100.0, 600.0, 400.0));
        core.handle_event(
            Event::TargetsUpdated(OverlayTargets {
                rings: vec![RingTarget {
                    window_server_id: wsid,
                    focused: true,
                    space: SpaceId::new(1),
                }],
            }),
            t0,
        );
        assert_eq!(created.borrow().len(), 1);
        assert!(created.borrow()[0].borrow().visible);
        assert_eq!(created.borrow()[0].borrow().ordered_below, Some((42, 0)));

        // Focused window closes while its app stays frontmost (target list unchanged).
        windows.borrow_mut().remove(&wsid);
        core.handle_event(
            Event::WindowWake {
                window_server_id: wsid,
                kind: WindowWakeKind::Changed,
            },
            t0 + Duration::from_millis(10),
        );
        assert!(!created.borrow()[0].borrow().visible);
    }

    #[test]
    fn late_move_event_after_close_does_not_create_panel_or_link() {
        let (mut core, windows, created, active_links) = make_core();
        let wsid = WindowServerId::new(99);
        let t0 = Instant::now();

        windows.borrow_mut().insert(wsid, live_win(50.0, 50.0, 400.0, 300.0));
        core.handle_event(
            Event::TargetsUpdated(OverlayTargets {
                rings: vec![RingTarget {
                    window_server_id: wsid,
                    focused: true,
                    space: SpaceId::new(1),
                }],
            }),
            t0,
        );
        assert_eq!(created.borrow().len(), 1);

        // Close removes it from targets and drops its panel.
        core.handle_event(Event::TargetsUpdated(OverlayTargets::default()), t0);
        assert!(created.borrow()[0].borrow().dropped);
        assert!(active_links.borrow().is_empty());

        // Late move event arrives for the closed window.
        core.handle_event(
            Event::WindowWake {
                window_server_id: wsid,
                kind: WindowWakeKind::Moved,
            },
            t0 + Duration::from_millis(5),
        );
        assert_eq!(created.borrow().len(), 1);
        assert!(active_links.borrow().is_empty());
    }

    #[test]
    fn border_disabled_or_width_changed_during_animation() {
        let (mut core, windows, created, active_links) = make_core();
        let wsid = WindowServerId::new(7);
        let t0 = Instant::now();

        windows.borrow_mut().insert(wsid, live_win(100.0, 100.0, 500.0, 400.0));
        core.handle_event(
            Event::TargetsUpdated(OverlayTargets {
                rings: vec![RingTarget {
                    window_server_id: wsid,
                    focused: true,
                    space: SpaceId::new(1),
                }],
            }),
            t0,
        );
        assert_eq!(created.borrow()[0].borrow().appearance_calls, 1);

        // Pure move updates frame without rebuilding path/colors and starts display link.
        windows.borrow_mut().insert(wsid, live_win(120.0, 100.0, 500.0, 400.0));
        core.handle_event(
            Event::WindowWake {
                window_server_id: wsid,
                kind: WindowWakeKind::Moved,
            },
            t0,
        );
        assert!(active_links.borrow().contains(&1));
        assert_eq!(created.borrow()[0].borrow().appearance_calls, 1);

        // Width changed during animation applies immediately to the moving ring.
        let mut updated = BorderSettings::default();
        updated.width = 10.0;
        core.handle_event(
            Event::ConfigUpdated {
                border: updated.clone(),
                gaps: core.gaps.clone(),
            },
            t0 + Duration::from_millis(16),
        );
        assert_eq!(created.borrow()[0].borrow().style.unwrap().width, 10.0);
        assert_eq!(created.borrow()[0].borrow().appearance_calls, 2);

        // Display link stops after 150ms without a change.
        core.handle_event(Event::DisplayTick(1), t0 + Duration::from_millis(200));
        assert!(active_links.borrow().is_empty());

        // Start moving again, then disable border during animation: all panels and links gone.
        windows.borrow_mut().insert(wsid, live_win(140.0, 100.0, 500.0, 400.0));
        core.handle_event(
            Event::WindowWake {
                window_server_id: wsid,
                kind: WindowWakeKind::Moved,
            },
            t0 + Duration::from_millis(210),
        );
        assert!(active_links.borrow().contains(&1));

        updated.enabled = false;
        core.handle_event(
            Event::ConfigUpdated {
                border: updated,
                gaps: core.gaps.clone(),
            },
            t0 + Duration::from_millis(220),
        );
        assert!(created.borrow()[0].borrow().dropped);
        assert!(active_links.borrow().is_empty());
    }

    #[test]
    fn overview_bounds_hide_only_intersecting_rings() {
        let (mut core, windows, created, _) = make_core();
        let w1 = WindowServerId::new(1);
        let w2 = WindowServerId::new(2);
        let t0 = Instant::now();
        core.border.unfocused = true;

        windows.borrow_mut().insert(w1, live_win(50.0, 50.0, 400.0, 300.0));
        windows.borrow_mut().insert(w2, live_win(2000.0, 50.0, 400.0, 300.0));
        core.handle_event(
            Event::TargetsUpdated(OverlayTargets {
                rings: vec![
                    RingTarget {
                        window_server_id: w1,
                        focused: true,
                        space: SpaceId::new(1),
                    },
                    RingTarget {
                        window_server_id: w2,
                        focused: false,
                        space: SpaceId::new(2),
                    },
                ],
            }),
            t0,
        );
        assert_eq!(created.borrow().len(), 2);
        assert!(created.borrow()[0].borrow().visible);
        assert!(created.borrow()[1].borrow().visible);
        // Unfocused ring takes min(6, 8 - 6) = 2 pt.
        assert_eq!(created.borrow()[1].borrow().style.unwrap().width, 2.0);

        // Overview covers display 1 only.
        core.handle_event(
            Event::OverviewBounds(vec![CGRect::new(CGPoint::ZERO, CGSize::new(1920.0, 1080.0))]),
            t0,
        );
        assert!(!created.borrow()[0].borrow().visible);
        assert!(created.borrow()[1].borrow().visible);
    }

    const FRAME: Duration = Duration::from_millis(16);

    #[test]
    fn display_link_follows_every_frame_and_stops_150ms_after_the_last_change() {
        let (mut core, windows, created, clocks) = make_core();
        let wsid = WindowServerId::new(1);
        let mut now = Instant::now();
        windows.borrow_mut().insert(wsid, live_win(100.0, 100.0, 500.0, 400.0));
        core.handle_event(targets(vec![ring(1, true, 1)]), now);
        assert!(clocks.borrow().is_empty(), "nothing moves, so nothing runs");

        // One move event starts an animation that the clock alone then follows.
        windows.borrow_mut().insert(wsid, live_win(110.0, 100.0, 500.0, 400.0));
        core.handle_event(wake(1, WindowWakeKind::Moved), now);
        for step in 1..=20 {
            now += FRAME;
            let window = live_win(110.0 + f64::from(step), 100.0, 500.0, 400.0);
            windows.borrow_mut().insert(wsid, window);
            assert!(
                clocks.borrow_mut().refresh(1),
                "clock went silent at frame {step}"
            );
            core.handle_event(Event::DisplayTick(1), now);
            let frame = created.borrow()[0].borrow().frame.unwrap();
            assert_eq!(frame.origin.x, window.bounds.origin.x - 6.0);
        }

        let still_since = now;
        while clocks.borrow_mut().refresh(1) {
            now += FRAME;
            core.handle_event(Event::DisplayTick(1), now);
            assert!(
                now - still_since < Duration::from_millis(200),
                "clock never stopped"
            );
        }
        assert!(clocks.borrow().is_empty());
        assert!(now - still_since >= DISPLAY_LINK_IDLE_TIMEOUT);

        // The next move starts a new clock.
        windows.borrow_mut().insert(wsid, live_win(300.0, 100.0, 500.0, 400.0));
        core.handle_event(wake(1, WindowWakeKind::Moved), now);
        assert!(clocks.borrow_mut().refresh(1));
        assert_eq!(clocks.borrow().started, 2);
    }

    #[test]
    fn move_events_without_movement_do_not_keep_the_clock_running() {
        let (mut core, windows, _, clocks) = make_core();
        let t0 = Instant::now();
        windows
            .borrow_mut()
            .insert(WindowServerId::new(1), live_win(100.0, 100.0, 500.0, 400.0));
        core.handle_event(targets(vec![ring(1, true, 1)]), t0);
        core.handle_event(wake(1, WindowWakeKind::Moved), t0);
        core.handle_event(wake(1, WindowWakeKind::Moved), t0 + Duration::from_millis(140));
        assert!(clocks.borrow_mut().refresh(1));
        core.handle_event(Event::DisplayTick(1), t0 + Duration::from_millis(150));
        assert!(clocks.borrow().is_empty());
    }

    #[test]
    fn each_display_clock_follows_its_own_rings() {
        let (mut core, windows, created, clocks) = make_core();
        core.border.unfocused = true;
        let mut now = Instant::now();
        let place = |step: f64| {
            let mut windows = windows.borrow_mut();
            windows.insert(WindowServerId::new(1), live_win(100.0, 100.0, 500.0, 400.0));
            windows.insert(
                WindowServerId::new(2),
                live_win(2000.0 + step, 100.0, 500.0, 400.0),
            );
        };
        place(0.0);
        core.handle_event(targets(vec![ring(1, true, 1), ring(2, false, 2)]), now);
        core.handle_event(wake(1, WindowWakeKind::Moved), now);
        core.handle_event(wake(2, WindowWakeKind::Moved), now);

        // Only the window on display 2 keeps moving. Display 1 ticks first each time.
        for step in 1..=20 {
            now += FRAME;
            place(f64::from(step));
            for display in [1, 2] {
                if clocks.borrow_mut().refresh(display) {
                    core.handle_event(Event::DisplayTick(display), now);
                }
            }
            let frame = created.borrow()[1].borrow().frame.unwrap();
            assert_eq!(frame.origin.x, 2000.0 + f64::from(step) - 2.0);
        }
        assert!(
            !clocks.borrow().contains(&1),
            "display 1 was still and must stop"
        );
        assert!(
            clocks.borrow().contains(&2),
            "display 2 was moving and must keep going"
        );
    }

    #[test]
    fn a_dropped_or_silent_clock_is_never_relied_on() {
        let (mut core, windows, _, clocks) = make_core();
        let t0 = Instant::now();
        windows
            .borrow_mut()
            .insert(WindowServerId::new(1), live_win(100.0, 100.0, 500.0, 400.0));
        core.handle_event(targets(vec![ring(1, true, 1)]), t0);

        // A tick still queued when its clock was dropped does no work.
        let reads = core.window_source.reads.get();
        core.handle_event(Event::DisplayTick(1), t0);
        assert_eq!(core.window_source.reads.get(), reads);

        // A clock that never ticked cannot retire itself, so a later move replaces it.
        core.handle_event(wake(1, WindowWakeKind::Moved), t0);
        core.handle_event(wake(1, WindowWakeKind::Moved), t0 + Duration::from_millis(50));
        assert_eq!(clocks.borrow().started, 1);
        core.handle_event(wake(1, WindowWakeKind::Moved), t0 + Duration::from_secs(1));
        assert_eq!(clocks.borrow().started, 2);
        assert!(clocks.borrow().contains(&1));

        // A clock goes with its display.
        let only_second = ForwardedSpaceState {
            authoritative: true,
            screens: vec![screen(2, Some(2))],
            ..Default::default()
        };
        core.handle_event(
            Event::SpaceStateUpdated(CoordinateConverter::from_height(1080.0), only_second),
            t0 + Duration::from_secs(1),
        );
        assert!(clocks.borrow().is_empty());
    }

    #[test]
    fn no_ring_is_ordered_between_a_space_change_and_fresh_targets() {
        let (mut core, windows, created, clocks) = make_core();
        core.border.unfocused = true;
        let t0 = Instant::now();
        for (id, x) in [(1, 100.0), (2, 2000.0), (3, 700.0)] {
            windows
                .borrow_mut()
                .insert(WindowServerId::new(id), live_win(x, 100.0, 500.0, 400.0));
        }
        let visible = || created.borrow().iter().filter(|panel| panel.borrow().visible).count();
        let orders =
            || -> usize { created.borrow().iter().map(|panel| panel.borrow().order_calls).sum() };
        core.handle_event(targets(vec![ring(1, true, 1), ring(2, false, 2)]), t0);
        core.handle_event(wake(1, WindowWakeKind::Moved), t0);
        assert_eq!((visible(), orders()), (2, 2));

        // WindowServer still reports the old windows as ordered in, whatever wakes the overlay.
        core.handle_event(Event::ActiveSpaceChanged, t0);
        assert!(clocks.borrow().is_empty());
        for event in [
            wake(1, WindowWakeKind::Moved),
            wake(1, WindowWakeKind::Changed),
            wake(2, WindowWakeKind::Changed),
            Event::DisplayTick(1),
            Event::OverviewBounds(vec![CGRect::new(CGPoint::ZERO, CGSize::new(1.0, 1.0))]),
            Event::ConfigUpdated {
                border: core.border.clone(),
                gaps: core.gaps.clone(),
            },
            Event::ActiveSpaceChanged,
            spaces(3, 2),
        ] {
            core.handle_event(event, t0);
            assert_eq!((visible(), orders()), (0, 2));
        }

        core.handle_event(targets(vec![ring(3, true, 3), ring(2, false, 2)]), t0);
        assert_eq!((visible(), orders()), (2, 4));
    }

    #[test]
    fn a_ring_shows_only_while_its_space_is_on_a_screen() {
        let (mut core, windows, created, _) = make_core();
        core.border.unfocused = true;
        let t0 = Instant::now();
        for (id, x) in [(1, 100.0), (2, 2000.0)] {
            windows
                .borrow_mut()
                .insert(WindowServerId::new(id), live_win(x, 100.0, 500.0, 400.0));
        }
        let visible = || -> Vec<bool> {
            created.borrow().iter().map(|panel| panel.borrow().visible).collect()
        };
        core.handle_event(targets(vec![ring(1, true, 1), ring(2, false, 2)]), t0);
        assert_eq!(visible(), [true, true]);

        // A sample can report the new Space before any signal or fresh targets.
        core.handle_event(spaces(3, 2), t0);
        core.handle_event(wake(1, WindowWakeKind::Changed), t0);
        core.handle_event(wake(1, WindowWakeKind::Moved), t0);
        assert_eq!(visible(), [false, true]);
        core.handle_event(spaces(1, 2), t0);
        assert_eq!(visible(), [true, true]);
    }

    #[test]
    fn unfocused_width_uses_the_gaps_of_the_display_showing_its_space() {
        let (mut core, windows, created, _) = make_core();
        core.border.unfocused = true;
        core.gaps
            .per_display
            .insert("display-2".into(), crate::common::config::GapOverride {
                outer: None,
                inner: Some(InnerGaps {
                    horizontal: 10.0,
                    vertical: 10.0,
                }),
            });
        for (id, x) in [(1, 100.0), (2, 2000.0)] {
            windows
                .borrow_mut()
                .insert(WindowServerId::new(id), live_win(x, 100.0, 500.0, 400.0));
        }
        core.handle_event(
            targets(vec![ring(1, false, 1), ring(2, false, 2)]),
            Instant::now(),
        );
        let widths: Vec<f64> =
            created.borrow().iter().map(|p| p.borrow().style.unwrap().width).collect();
        assert_eq!(widths, [2.0, 4.0]);
    }

    #[test]
    fn overview_hides_a_ring_whose_border_alone_reaches_into_it() {
        let (mut core, windows, created, _) = make_core();
        core.border.unfocused = true;
        let t0 = Instant::now();
        // The 6 pt focused ring starts at 1916, the 2 pt one at 1925; the overview ends at 1920.
        for (id, x, y) in [(1, 1922.0, 100.0), (2, 1927.0, 600.0)] {
            windows
                .borrow_mut()
                .insert(WindowServerId::new(id), live_win(x, y, 500.0, 300.0));
        }
        let visible = || -> Vec<bool> {
            created.borrow().iter().map(|panel| panel.borrow().visible).collect()
        };
        core.handle_event(targets(vec![ring(1, true, 2), ring(2, false, 2)]), t0);
        core.handle_event(
            Event::OverviewBounds(vec![CGRect::new(CGPoint::ZERO, CGSize::new(1920.0, 1080.0))]),
            t0,
        );
        assert_eq!(visible(), [false, true]);
        core.handle_event(Event::OverviewBounds(Vec::new()), t0);
        assert_eq!(visible(), [true, true]);
    }

    #[test]
    fn a_panel_that_cannot_be_ordered_is_skipped_without_retrying_or_affecting_others() {
        let (mut core, windows, created, clocks) = make_core();
        core.border.unfocused = true;
        let t0 = Instant::now();
        for (id, x) in [(1, 100.0), (2, 700.0)] {
            windows
                .borrow_mut()
                .insert(WindowServerId::new(id), live_win(x, 100.0, 500.0, 400.0));
        }
        let unorderable = core.panel_factory.unorderable.clone();
        unorderable.borrow_mut().insert(WindowServerId::new(1));

        core.handle_event(targets(vec![ring(1, true, 1), ring(2, false, 1)]), t0);
        for kind in [
            WindowWakeKind::Moved,
            WindowWakeKind::Changed,
            WindowWakeKind::Moved,
        ] {
            core.handle_event(wake(1, kind), t0);
        }
        assert_eq!(created.borrow().len(), 2, "the failed panel must not be rebuilt");
        assert!(created.borrow()[0].borrow().dropped);
        assert_eq!(created.borrow()[0].borrow().order_calls, 1);
        assert!(created.borrow()[1].borrow().visible);
        assert!(
            clocks.borrow().is_empty(),
            "a ring that is not there needs no clock"
        );

        // Losing and regaining target status gives the window one more chance.
        unorderable.borrow_mut().clear();
        core.handle_event(targets(vec![ring(2, true, 1)]), t0);
        core.handle_event(targets(vec![ring(1, true, 1), ring(2, false, 1)]), t0);
        assert!(created.borrow()[2].borrow().visible);
    }

    #[test]
    fn ordered_out_and_transparent_windows_lose_their_ring_until_they_return() {
        let (mut core, windows, created, _) = make_core();
        let wsid = WindowServerId::new(1);
        let t0 = Instant::now();
        let shown = live_win(100.0, 100.0, 500.0, 400.0);
        let visible = || created.borrow().first().is_some_and(|panel| panel.borrow().visible);
        windows.borrow_mut().insert(wsid, shown);
        core.handle_event(targets(vec![ring(1, true, 1)]), t0);
        assert!(visible());

        // Minimising or hiding an app orders its windows out.
        for gone in [
            LiveWindowInfo { ordered_in: false, ..shown },
            LiveWindowInfo { alpha: 0.0, ..shown },
        ] {
            windows.borrow_mut().insert(wsid, gone);
            core.handle_event(wake(1, WindowWakeKind::Changed), t0);
            assert!(!visible(), "{gone:?}");
            core.handle_event(targets(vec![ring(1, true, 1)]), t0);
            assert!(!visible(), "{gone:?}");
            windows.borrow_mut().insert(wsid, shown);
            core.handle_event(wake(1, WindowWakeKind::Changed), t0);
            assert!(visible(), "{gone:?}");
        }
    }

    #[test]
    fn rings_are_reordered_on_window_reorder_and_focus_change() {
        let (mut core, windows, created, _) = make_core();
        core.border.unfocused = true;
        let t0 = Instant::now();
        let window = live_win(100.0, 100.0, 500.0, 400.0);
        windows.borrow_mut().insert(WindowServerId::new(1), window);
        windows
            .borrow_mut()
            .insert(WindowServerId::new(2), live_win(700.0, 100.0, 500.0, 400.0));
        let order = |panel: usize| {
            let created = created.borrow();
            let panel = created[panel].borrow();
            (panel.order_calls, panel.ordered_below)
        };
        core.handle_event(targets(vec![ring(1, true, 1), ring(2, false, 1)]), t0);
        assert_eq!(order(0), (1, Some((1, 0))));

        // A reorder puts a ring that is already showing back behind its window.
        core.handle_event(wake(1, WindowWakeKind::Changed), t0);
        assert_eq!(order(0), (2, Some((1, 0))));
        assert_eq!(order(1), (1, Some((2, 0))));

        // It also follows the window to a new level.
        windows
            .borrow_mut()
            .insert(WindowServerId::new(1), LiveWindowInfo { level: 3, ..window });
        core.handle_event(wake(1, WindowWakeKind::Changed), t0);
        assert_eq!(order(0), (3, Some((1, 3))));

        // Moving alone does not reorder.
        core.handle_event(wake(1, WindowWakeKind::Moved), t0);
        assert_eq!(order(0).0, 3);

        // A focus change reorders both rings and swaps their widths.
        core.handle_event(targets(vec![ring(2, true, 1), ring(1, false, 1)]), t0);
        assert_eq!((order(0).0, order(1).0), (4, 2));
        assert_eq!(created.borrow()[0].borrow().style.unwrap().width, 2.0);
        assert_eq!(created.borrow()[1].borrow().style.unwrap().width, 6.0);
    }
}
