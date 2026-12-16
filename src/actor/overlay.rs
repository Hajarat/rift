//! Main-thread overlay actor for focus rings.
//!
//! Events only wake the overlay; live window geometry, level, opacity, and visibility
//! are always read from WindowServer right before placing a panel.

use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::NSWindowLevel;
use objc2_core_foundation::CGRect;
use tracing::{debug, instrument, warn};

use crate::actor;
use crate::actor::spaces::ForwardedSpaceState;
use crate::common::collections::{HashMap, HashSet};
use crate::common::config::{BorderSettings, GapSettings};
use crate::sys::display_link::DisplayLink;
use crate::sys::geometry::CGRectExt;
use crate::sys::overlay_panel::OverlayPanel;
use crate::sys::screen::{CoordinateConverter, ScreenInfo};
use crate::sys::window_server::{self, LiveWindowInfo, WindowServerId};
use crate::ui::focus_border::{RingGeometry, RingStyle};

const EFFECTIVELY_INVISIBLE_ALPHA: f32 = 0.01;
const DISPLAY_LINK_IDLE_TIMEOUT: Duration = Duration::from_millis(150);

/// One window that should receive a focus or unfocused ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingTarget {
    pub window_server_id: WindowServerId,
    pub focused: bool,
    pub display_uuid: Option<String>,
}

/// Complete desired set of overlay rings computed by the reactor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OverlayTargets {
    pub rings: Vec<RingTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowWakeKind {
    MovedOrResized,
    ClosedOrHidden,
    Unhidden,
    Reordered,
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
    fn order_below(&self, target_window_number: isize, level: NSWindowLevel);
    fn hide(&self);
    fn is_visible(&self) -> bool;
}

impl RingPanel for OverlayPanel {
    fn set_frame(&self, appkit_frame: CGRect) {
        OverlayPanel::set_frame(self, appkit_frame);
    }

    fn set_ring_appearance(&self, geometry: &RingGeometry, style: &RingStyle) {
        OverlayPanel::set_ring_appearance(self, geometry, style);
    }

    fn order_below(&self, target_window_number: isize, level: NSWindowLevel) {
        OverlayPanel::order_below(self, target_window_number, level);
    }

    fn hide(&self) {
        OverlayPanel::hide(self);
    }

    fn is_visible(&self) -> bool {
        OverlayPanel::is_visible(self)
    }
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

    fn create(&mut self) -> Option<Self::Panel> {
        OverlayPanel::new(self.mtm)
    }
}

pub(crate) trait DisplayLinkFactory {
    type Link;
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

struct PanelSlot<P> {
    panel: P,
    last_window_bounds: Option<CGRect>,
    placed_frame: Option<CGRect>,
    placed_geometry: Option<RingGeometry>,
    placed_style: Option<RingStyle>,
    ordered_level: Option<NSWindowLevel>,
}

impl<P: RingPanel> PanelSlot<P> {
    fn new(panel: P) -> Self {
        Self {
            panel,
            last_window_bounds: None,
            placed_frame: None,
            placed_geometry: None,
            placed_style: None,
            ordered_level: None,
        }
    }

    fn hide(&mut self) {
        if self.panel.is_visible() {
            self.panel.hide();
        }
        self.last_window_bounds = None;
        self.placed_frame = None;
        self.ordered_level = None;
    }
}

struct ActiveLink<L> {
    _link: L,
    last_change: Instant,
}

pub(crate) struct OverlayCore<S, F, D>
where
    F: PanelFactory,
    D: DisplayLinkFactory,
{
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
            Event::TargetsUpdated(targets) => {
                self.targets = targets;
                self.prune_panels();
                if !self.border.enabled || self.targets.rings.is_empty() {
                    self.display_links.clear();
                    return;
                }
                self.place_all(true);
            }
            Event::WindowWake {
                window_server_id,
                kind,
            } => {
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
                    if let Some(slot) = self.panels.get_mut(&window_server_id) {
                        slot.hide();
                    }
                    return;
                };
                match kind {
                    WindowWakeKind::MovedOrResized => {
                        if let Some(info) = self.place_target(&target, false) {
                            if let Some(display_id) = self.display_for_bounds(info.bounds) {
                                self.ensure_display_link(display_id, now);
                            }
                        }
                    }
                    WindowWakeKind::ClosedOrHidden => {
                        let _ = self.place_target(&target, false);
                    }
                    WindowWakeKind::Unhidden | WindowWakeKind::Reordered => {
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
                for slot in self.panels.values_mut() {
                    slot.placed_frame = None;
                }
                if self.border.enabled {
                    let reorder =
                        space_state.should_force_refresh_layout || space_state.display_set_changed;
                    self.place_all(reorder);
                }
            }
            Event::ActiveSpaceChanged => {
                if self.border.enabled {
                    self.place_all(true);
                }
            }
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
            Event::DisplayTick(display_id) => {
                if !self.border.enabled || self.targets.rings.is_empty() {
                    self.display_links.clear();
                    return;
                }
                let mut any_changed = false;
                let targets = self.targets.rings.clone();
                for target in &targets {
                    let prev_bounds = self
                        .panels
                        .get(&target.window_server_id)
                        .and_then(|slot| slot.last_window_bounds);
                    if let Some(info) = self.place_target(target, false) {
                        let on_display = self
                            .display_for_bounds(info.bounds)
                            .is_none_or(|id| id == display_id);
                        if on_display && prev_bounds != Some(info.bounds) {
                            any_changed = true;
                        }
                    }
                }
                if let Some(active) = self.display_links.get_mut(&display_id) {
                    if any_changed {
                        active.last_change = now;
                    } else if now.saturating_duration_since(active.last_change)
                        >= DISPLAY_LINK_IDLE_TIMEOUT
                    {
                        self.display_links.remove(&display_id);
                    }
                }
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
    /// Returns `Some(LiveWindowInfo)` when the ring is visible after placement.
    fn place_target(&mut self, target: &RingTarget, reorder: bool) -> Option<LiveWindowInfo> {
        let id = target.window_server_id;
        let Some(style) = self.style_for_target(target) else {
            self.hide_panel(id);
            return None;
        };

        let Some(info) = self.window_source.read_window(id) else {
            self.hide_panel(id);
            return None;
        };

        if !info.ordered_in || info.alpha <= EFFECTIVELY_INVISIBLE_ALPHA {
            self.hide_panel(id);
            return None;
        }

        if self.overview_bounds.iter().any(|b| rects_intersect(*b, info.bounds)) {
            self.hide_panel(id);
            return None;
        }

        let Some(geometry) = RingGeometry::compute(info.bounds, style.width, info.corner_radius)
        else {
            self.hide_panel(id);
            return None;
        };

        let Some(appkit_frame) = self
            .coordinate_converter
            .convert_rect(geometry.panel_frame)
            .filter(|r| rect_is_finite_and_positive(*r))
        else {
            self.hide_panel(id);
            return None;
        };

        if !self.panels.contains_key(&id) {
            if self.failed_windows.contains(&id) {
                return None;
            }
            let Some(panel) = self.panel_factory.create() else {
                warn!(wsid = id.as_u32(), "could not create overlay panel for window; skipping ring");
                self.failed_windows.insert(id);
                return None;
            };
            self.panels.insert(id, PanelSlot::new(panel));
        }

        let Some(slot) = self.panels.get_mut(&id) else {
            return None;
        };

        slot.last_window_bounds = Some(info.bounds);

        if slot.placed_frame != Some(appkit_frame) {
            slot.panel.set_frame(appkit_frame);
            slot.placed_frame = Some(appkit_frame);
        }

        if slot.placed_geometry != Some(geometry) || slot.placed_style != Some(style) {
            slot.panel.set_ring_appearance(&geometry, &style);
            slot.placed_geometry = Some(geometry);
            slot.placed_style = Some(style);
        }

        let level = info.level as NSWindowLevel;
        if reorder || !slot.panel.is_visible() || slot.ordered_level != Some(level) {
            slot.panel.order_below(id.as_u32() as isize, level);
            slot.ordered_level = Some(level);
        }

        Some(info)
    }

    fn hide_panel(&mut self, id: WindowServerId) {
        if let Some(slot) = self.panels.get_mut(&id) {
            slot.hide();
        }
    }

    fn style_for_target(&self, target: &RingTarget) -> Option<RingStyle> {
        if !self.border.enabled {
            return None;
        }
        if target.focused {
            if !self.border.width.is_finite() || self.border.width < BorderSettings::MIN_WIDTH {
                return None;
            }
            Some(RingStyle {
                width: self.border.width,
                start_color: self.border.start_rgba(),
                end_color: self.border.end_rgba(),
            })
        } else {
            let effective_gaps = self.gaps.effective_for_display(target.display_uuid.as_deref());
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

    fn ensure_display_link(&mut self, display_id: u32, now: Instant) {
        if let Some(active) = self.display_links.get_mut(&display_id) {
            active.last_change = now;
            return;
        }
        let link = self.link_factory.start(display_id);
        self.display_links.insert(display_id, ActiveLink { _link: link, last_change: now });
    }
}

fn rects_intersect(a: CGRect, b: CGRect) -> bool {
    a.min().x < b.max().x
        && a.max().x > b.min().x
        && a.min().y < b.max().y
        && a.max().y > b.min().y
}

fn rect_is_finite_and_positive(r: CGRect) -> bool {
    r.origin.x.is_finite()
        && r.origin.y.is_finite()
        && r.size.width.is_finite()
        && r.size.height.is_finite()
        && r.size.width > 0.0
        && r.size.height > 0.0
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
        if !self.core.border.enabled {
            debug!("overlay border disabled at start; will listen for config changes");
        }
        let mut pending = None;
        loop {
            let next = if pending.is_some() {
                pending.take()
            } else {
                self.rx.recv().await
            };
            let Some((mut span, mut event)) = next else { break };

            // Coalesce bursts of identical-kind updates while keeping config, space, and
            // overview updates as ordering barriers.
            match &event {
                Event::TargetsUpdated(_) => {
                    for _ in 0..32 {
                        let Ok((next_span, next_event)) = self.rx.try_recv() else {
                            break;
                        };
                        if matches!(next_event, Event::TargetsUpdated(_)) {
                            (span, event) = (next_span, next_event);
                        } else {
                            pending = Some((next_span, next_event));
                            break;
                        }
                    }
                }
                Event::DisplayTick(display) => {
                    let display = *display;
                    for _ in 0..32 {
                        let Ok((next_span, next_event)) = self.rx.try_recv() else {
                            break;
                        };
                        if matches!(next_event, Event::DisplayTick(d) if d == display) {
                            (span, event) = (next_span, next_event);
                        } else {
                            pending = Some((next_span, next_event));
                            break;
                        }
                    }
                }
                Event::WindowWake {
                    window_server_id,
                    kind: WindowWakeKind::MovedOrResized,
                } => {
                    let wsid = *window_server_id;
                    for _ in 0..32 {
                        let Ok((next_span, next_event)) = self.rx.try_recv() else {
                            break;
                        };
                        if matches!(
                            next_event,
                            Event::WindowWake {
                                window_server_id: next_wsid,
                                kind: WindowWakeKind::MovedOrResized,
                            } if next_wsid == wsid
                        ) {
                            (span, event) = (next_span, next_event);
                        } else {
                            pending = Some((next_span, next_event));
                            break;
                        }
                    }
                }
                _ => {}
            }

            let _guard = span.enter();
            objc2::rc::autoreleasepool(|_| self.handle_event(event));
        }
    }

    #[instrument(name = "overlay::handle_event", skip_all)]
    fn handle_event(&mut self, event: Event) {
        self.core.handle_event(event, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use objc2_core_foundation::{CGPoint, CGSize};

    use super::*;
    use crate::common::config::InnerGaps;
    use crate::sys::screen::ScreenId;

    #[derive(Default)]
    struct FakeWindowSource {
        windows: Rc<RefCell<HashMap<WindowServerId, LiveWindowInfo>>>,
    }

    impl WindowSource for FakeWindowSource {
        fn read_window(&self, id: WindowServerId) -> Option<LiveWindowInfo> {
            self.windows.borrow().get(&id).copied()
        }
    }

    #[derive(Default, Debug)]
    struct FakePanelState {
        visible: bool,
        frame: Option<CGRect>,
        geometry: Option<RingGeometry>,
        style: Option<RingStyle>,
        ordered_below: Option<(isize, NSWindowLevel)>,
        order_calls: usize,
        dropped: bool,
    }

    struct FakePanel {
        state: Rc<RefCell<FakePanelState>>,
    }

    impl RingPanel for FakePanel {
        fn set_frame(&self, appkit_frame: CGRect) {
            self.state.borrow_mut().frame = Some(appkit_frame);
        }

        fn set_ring_appearance(&self, geometry: &RingGeometry, style: &RingStyle) {
            let mut s = self.state.borrow_mut();
            s.geometry = Some(*geometry);
            s.style = Some(*style);
        }

        fn order_below(&self, target_window_number: isize, level: NSWindowLevel) {
            let mut s = self.state.borrow_mut();
            s.visible = true;
            s.ordered_below = Some((target_window_number, level));
            s.order_calls += 1;
        }

        fn hide(&self) {
            self.state.borrow_mut().visible = false;
        }

        fn is_visible(&self) -> bool {
            self.state.borrow().visible
        }
    }

    impl Drop for FakePanel {
        fn drop(&mut self) {
            self.state.borrow_mut().dropped = true;
        }
    }

    #[derive(Default)]
    struct FakePanelFactory {
        created: Rc<RefCell<Vec<Rc<RefCell<FakePanelState>>>>>,
    }

    impl PanelFactory for FakePanelFactory {
        type Panel = FakePanel;

        fn create(&mut self) -> Option<Self::Panel> {
            let state = Rc::new(RefCell::new(FakePanelState::default()));
            self.created.borrow_mut().push(state.clone());
            Some(FakePanel { state })
        }
    }

    struct FakeLink {
        display_id: u32,
        active: Rc<RefCell<HashSet<u32>>>,
    }

    impl Drop for FakeLink {
        fn drop(&mut self) {
            self.active.borrow_mut().remove(&self.display_id);
        }
    }

    #[derive(Default)]
    struct FakeLinkFactory {
        active: Rc<RefCell<HashSet<u32>>>,
    }

    impl DisplayLinkFactory for FakeLinkFactory {
        type Link = FakeLink;

        fn start(&mut self, display_id: u32) -> Self::Link {
            self.active.borrow_mut().insert(display_id);
            FakeLink {
                display_id,
                active: self.active.clone(),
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

    fn make_core() -> (
        OverlayCore<FakeWindowSource, FakePanelFactory, FakeLinkFactory>,
        Rc<RefCell<HashMap<WindowServerId, LiveWindowInfo>>>,
        Rc<RefCell<Vec<Rc<RefCell<FakePanelState>>>>>,
        Rc<RefCell<HashSet<u32>>>,
    ) {
        let windows = Rc::new(RefCell::new(HashMap::default()));
        let created = Rc::new(RefCell::new(Vec::new()));
        let active_links = Rc::new(RefCell::new(HashSet::default()));
        let gaps = GapSettings {
            inner: InnerGaps { horizontal: 8.0, vertical: 8.0 },
            ..GapSettings::default()
        };
        let mut core = OverlayCore::new(
            BorderSettings::default(),
            gaps,
            CoordinateConverter::from_height(1080.0),
            FakeWindowSource { windows: windows.clone() },
            FakePanelFactory { created: created.clone() },
            FakeLinkFactory { active: active_links.clone() },
        );
        core.screens = vec![ScreenInfo {
            id: ScreenId::new(1),
            frame: CGRect::new(CGPoint::ZERO, CGSize::new(1920.0, 1080.0)),
            backing_scale: 2.0,
            is_builtin: true,
            display_uuid: "display-1".to_string(),
            name: Some("Built-in".to_string()),
            space: None,
        }];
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
                    display_uuid: Some("display-1".into()),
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
                kind: WindowWakeKind::ClosedOrHidden,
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
                    display_uuid: None,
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
                kind: WindowWakeKind::MovedOrResized,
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
                    display_uuid: Some("display-1".into()),
                }],
            }),
            t0,
        );
        // Move event starts display link.
        windows.borrow_mut().insert(wsid, live_win(120.0, 100.0, 500.0, 400.0));
        core.handle_event(
            Event::WindowWake {
                window_server_id: wsid,
                kind: WindowWakeKind::MovedOrResized,
            },
            t0,
        );
        assert!(active_links.borrow().contains(&1));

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

        // Display link stops after 150ms without a change.
        core.handle_event(Event::DisplayTick(1), t0 + Duration::from_millis(200));
        assert!(active_links.borrow().is_empty());

        // Start moving again, then disable border during animation: all panels and links gone.
        windows.borrow_mut().insert(wsid, live_win(140.0, 100.0, 500.0, 400.0));
        core.handle_event(
            Event::WindowWake {
                window_server_id: wsid,
                kind: WindowWakeKind::MovedOrResized,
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
                        display_uuid: Some("display-1".into()),
                    },
                    RingTarget {
                        window_server_id: w2,
                        focused: false,
                        display_uuid: Some("display-1".into()),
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
}
