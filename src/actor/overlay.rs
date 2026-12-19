//! Main-thread overlay actor for focus rings and the dictation glow.
//!
//! Events only wake the overlay; live window geometry, level, opacity, and visibility
//! are always read from WindowServer right before placing a panel.

use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSEvent, NSWindowLevel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use tracing::{instrument, warn};

use crate::actor;
use crate::actor::dictation::tool_matches;
use crate::actor::spaces::ForwardedSpaceState;
use crate::common::collections::{HashMap, HashSet};
use crate::common::config::{BorderSettings, GapSettings, GlowSettings};
use crate::sys::display_link::DisplayLink;
use crate::sys::geometry::CGRectExt;
use crate::sys::overlay_panel::{GlowPanel, OverlayPanel};
use crate::sys::screen::{CoordinateConverter, ScreenInfo, SpaceId};
use crate::sys::window_server::{self, LiveWindowInfo, WindowServerId};
use crate::ui::focus_border::{RingGeometry, RingStyle};
use crate::ui::glow::{FALLBACK_CLIP_RADIUS, GlowMotion, GlowShape};

const EFFECTIVELY_INVISIBLE_ALPHA: f32 = 0.01;
const DISPLAY_LINK_IDLE_TIMEOUT: Duration = Duration::from_millis(150);
/// `kCGStatusWindowLevel`. The glow never goes above it: helpers tell Rift's overview from its
/// other windows by a level above the status bar (setup/hammerspoon/trackswipe).
pub(crate) const GLOW_MAX_LEVEL: NSWindowLevel = 25;

/// One window that should receive a focus or unfocused ring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingTarget {
    pub window_server_id: WindowServerId,
    pub focused: bool,
    /// The Space the window is on. Its ring is drawn only while that Space is on a screen.
    pub space: SpaceId,
}

/// The focused window, for the dictation glow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlowWindow {
    pub window_server_id: WindowServerId,
    /// The owning app's bundle identifier: a ticked dictation app's own window is skipped.
    pub bundle_id: Option<String>,
    /// The Space the window is on. The glow frames it only while that Space is on a screen.
    pub space: SpaceId,
}

/// Where the reactor allows the dictation glow.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GlowTarget {
    /// The focused ordinary window; `None` puts the glow at the bottom of the screen.
    pub focused: Option<GlowWindow>,
    /// Mission Control is open, or the reactor cannot say: no glow.
    pub hidden: bool,
}

/// Complete desired set of overlay rings computed by the reactor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OverlayTargets {
    pub rings: Vec<RingTarget>,
    pub glow: GlowTarget,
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
        glow: GlowSettings,
    },
    DisplayTick(u32),
    /// The glow's next frame, or `None` once it has faded out.
    Glow(Option<GlowMotion>),
}

pub type Sender = actor::Sender<Event>;
pub type Receiver = actor::Receiver<Event>;

/// Source of live window geometry and visibility.
pub(crate) trait WindowSource {
    fn read_window(&self, id: WindowServerId) -> Option<LiveWindowInfo>;
    /// The pointer, in AppKit coordinates.
    fn pointer_location(&self) -> Option<CGPoint>;
}

struct LiveWindowSource;

impl WindowSource for LiveWindowSource {
    fn read_window(&self, id: WindowServerId) -> Option<LiveWindowInfo> {
        window_server::live_window_info(id)
    }

    fn pointer_location(&self) -> Option<CGPoint> { Some(NSEvent::mouseLocation()) }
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
    fn set_frame(&self, appkit_frame: CGRect) { OverlayPanel::set_frame(self, appkit_frame); }

    fn set_ring_appearance(&self, geometry: &RingGeometry, style: &RingStyle) {
        OverlayPanel::set_ring_appearance(self, geometry, style);
    }

    fn order_below(&self, target_window_number: isize, level: NSWindowLevel) {
        OverlayPanel::order_below(self, target_window_number, level);
    }

    fn hide(&self) { OverlayPanel::hide(self); }

    fn is_visible(&self) -> bool { OverlayPanel::is_visible(self) }
}

/// The glow's panel, so placing it can be tested without AppKit.
pub(crate) trait GlowSurface {
    fn set_frame(&self, appkit_frame: CGRect);
    fn draw(&self, shape: &GlowShape, opacity: f64, corner_radius: f64);
    /// Directly in front of `target_window_number`, at `level`.
    fn order_above(&self, target_window_number: isize, level: NSWindowLevel);
    /// In front of everything at `level`.
    fn order_front(&self, level: NSWindowLevel);
    fn hide(&self);
    fn is_visible(&self) -> bool;
}

impl GlowSurface for GlowPanel {
    fn set_frame(&self, appkit_frame: CGRect) { GlowPanel::set_frame(self, appkit_frame); }

    fn draw(&self, shape: &GlowShape, opacity: f64, corner_radius: f64) {
        GlowPanel::draw(self, shape, opacity, corner_radius);
    }

    fn order_above(&self, target_window_number: isize, level: NSWindowLevel) {
        GlowPanel::order_above(self, target_window_number, level);
    }

    fn order_front(&self, level: NSWindowLevel) { GlowPanel::order_front(self, level); }

    fn hide(&self) { GlowPanel::hide(self); }

    fn is_visible(&self) -> bool { GlowPanel::is_visible(self) }
}

pub(crate) trait PanelFactory {
    type Panel: RingPanel;
    type Glow: GlowSurface;
    fn create(&mut self) -> Option<Self::Panel>;
    fn create_glow(&mut self) -> Option<Self::Glow>;
}

struct AppKitPanelFactory {
    mtm: MainThreadMarker,
}

impl PanelFactory for AppKitPanelFactory {
    type Glow = GlowPanel;
    type Panel = OverlayPanel;

    fn create(&mut self) -> Option<Self::Panel> { OverlayPanel::new(self.mtm) }

    fn create_glow(&mut self) -> Option<Self::Glow> { GlowPanel::new(self.mtm) }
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

struct PanelSlot<P> {
    panel: P,
    placed_frame: Option<CGRect>,
    /// Window size and corner radius the ring was drawn for, so pure moves reuse its path.
    placed_shape: Option<(CGSize, Option<f64>)>,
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

/// Where the glow was last ordered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlowOrder {
    Above(WindowServerId, NSWindowLevel),
    Front(NSWindowLevel),
}

struct GlowSlot<G> {
    panel: G,
    placed_frame: Option<CGRect>,
    order: Option<GlowOrder>,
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
    shown_fullscreen_spaces: HashSet<SpaceId>,
    overview_bounds: Vec<CGRect>,
    panels: HashMap<WindowServerId, PanelSlot<F::Panel>>,
    /// Windows whose panel failed once, and so was logged. True while the window is skipped.
    failed_windows: HashMap<WindowServerId, bool>,
    display_links: HashMap<u32, ActiveLink<D::Link>>,
    glow_settings: GlowSettings,
    glow_frame: Option<GlowMotion>,
    glow: Option<GlowSlot<F::Glow>>,
    /// Logged once when creating or ordering the glow panel fails.
    glow_failed: bool,
    /// True after a failed create/order until the target, screens, config or glow session changes.
    glow_skipped: bool,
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
            shown_fullscreen_spaces: HashSet::default(),
            overview_bounds: Vec::new(),
            panels: HashMap::default(),
            failed_windows: HashMap::default(),
            display_links: HashMap::default(),
            glow_settings: GlowSettings::default(),
            glow_frame: None,
            glow: None,
            glow_failed: false,
            glow_skipped: false,
            window_source,
            panel_factory,
            link_factory,
        }
    }

    pub(crate) fn handle_event(&mut self, event: Event, now: Instant) {
        match event {
            Event::TargetsUpdated(targets) => self.replace_targets(targets),
            Event::WindowWake { window_server_id, kind } => {
                if self.glow_frame.is_some()
                    && self.targets.glow.focused.as_ref().map(|w| w.window_server_id)
                        == Some(window_server_id)
                {
                    if kind == WindowWakeKind::Changed
                        && let Some(slot) = &mut self.glow
                    {
                        slot.order = None;
                    }
                    self.place_glow();
                }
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
                self.place_glow();
            }
            Event::SpaceStateUpdated(converter, space_state) => {
                if !space_state.authoritative {
                    return;
                }
                self.coordinate_converter = converter;
                self.screens = space_state.screens;
                self.shown_fullscreen_spaces = space_state.shown_fullscreen_spaces;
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
                if let Some(slot) = &mut self.glow {
                    slot.placed_frame = None;
                    slot.order = None;
                }
                self.glow_skipped = false;
                self.place_glow();
            }
            // These targets describe the Spaces being left. The reactor has been invalidated, so
            // it always publishes again once the new Spaces are known.
            // The glow waits for them too, rather than sit on a window that is sliding away.
            Event::ActiveSpaceChanged => self.replace_targets(OverlayTargets {
                rings: Vec::new(),
                glow: GlowTarget { focused: None, hidden: true },
            }),
            Event::ConfigUpdated { border, gaps, glow } => {
                self.border = border;
                self.gaps = gaps;
                self.glow_settings = glow;
                self.glow_skipped = false;
                // The glow uses the border colours, even with the border off.
                self.place_glow();
                if !self.border.enabled {
                    self.panels.clear();
                    self.failed_windows.values_mut().for_each(|skipped| *skipped = false);
                    self.display_links.clear();
                    return;
                }
                self.place_all(true);
            }
            Event::DisplayTick(display_id) => self.follow_display(display_id, now),
            Event::Glow(frame) => {
                self.glow_frame = frame;
                self.place_glow();
            }
        }
    }

    fn replace_targets(&mut self, targets: OverlayTargets) {
        if targets.glow != self.targets.glow {
            self.glow_skipped = false;
            if let Some(slot) = &mut self.glow {
                slot.order = None;
            }
        }
        self.targets = targets;
        self.place_glow();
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
        for (id, skipped) in &mut self.failed_windows {
            *skipped &= live.contains(id);
        }
    }

    /// Gives up on a window's ring until the window has stopped being a target.
    fn skip_ring(&mut self, id: WindowServerId, reason: &str) {
        self.panels.remove(&id);
        if self.failed_windows.insert(id, true).is_none() {
            warn!(wsid = id.as_u32(), "{reason}; skipping ring");
        }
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
            if self.failed_windows.get(&id) == Some(&true) {
                return None;
            }
            let Some(panel) = self.panel_factory.create() else {
                self.skip_ring(id, "could not create overlay panel for window");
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

        let shape = (info.bounds.size, info.corner_radius);
        if slot.placed_shape != Some(shape) || slot.placed_style != Some(style) {
            slot.panel.set_ring_appearance(&geometry, &style);
            slot.placed_shape = Some(shape);
            slot.placed_style = Some(style);
        }

        let level = info.level as NSWindowLevel;
        if reorder || !slot.panel.is_visible() || slot.ordered_level != Some(level) {
            slot.panel.order_below(id.as_u32() as isize, level);
            // AppKit reports no error, so look at the result.
            if !slot.panel.is_visible() {
                self.skip_ring(id, "could not order overlay panel behind window");
                return None;
            }
            slot.ordered_level = Some(level);
        }

        Some(PlacedRing { display_id, frame_changed })
    }

    /// Where the glow goes: in front of the focused window, clipped to its corners, or, with
    /// no focused window or a ticked dictation app's own window in front, along the bottom of
    /// the screen under the pointer. Returns the area in screen coordinates, the corner radius
    /// and the ordering.
    fn glow_placement(&self) -> Option<(CGRect, f64, GlowOrder)> {
        let tools = self.glow_settings.normalized_tools();
        let focused = self.targets.glow.focused.as_ref().filter(|window| {
            let shown = self.screens.iter().any(|screen| screen.space == Some(window.space))
                || self.shown_fullscreen_spaces.contains(&window.space);
            shown
                && !window
                    .bundle_id
                    .as_deref()
                    .is_some_and(|id| tools.iter().any(|tool| tool_matches(id, tool)))
        });
        if let Some(window) = focused
            && let Some(info) = self.window_source.read_window(window.window_server_id)
            && info.ordered_in
            && info.alpha > EFFECTIVELY_INVISIBLE_ALPHA
            && info.bounds.size.width > 0.0
            && info.bounds.size.height > 0.0
        {
            let level = (info.level as NSWindowLevel).min(GLOW_MAX_LEVEL);
            let radius = info.corner_radius.unwrap_or(FALLBACK_CLIP_RADIUS);
            return Some((
                info.bounds,
                radius,
                GlowOrder::Above(window.window_server_id, level),
            ));
        }
        let pointer = self
            .window_source
            .pointer_location()
            .and_then(|point| self.coordinate_converter.convert_point(point));
        let screen = pointer
            .and_then(|point| {
                self.screens
                    .iter()
                    .find(|screen| rect_contains_half_open(screen.frame, point))
                    .or_else(|| self.screens.iter().find(|screen| screen.frame.contains(point)))
            })
            .or_else(|| self.screens.first())?;
        Some((screen.frame, 0.0, GlowOrder::Front(GLOW_MAX_LEVEL)))
    }

    /// Places, draws or hides the glow for its current frame.
    fn place_glow(&mut self) {
        let Some(frame) = self.glow_frame else {
            // Faded out: close the panel, so nothing is kept while nobody dictates.
            self.glow = None;
            self.glow_skipped = false;
            return;
        };
        let placed = (!self.targets.glow.hidden)
            .then(|| self.glow_placement())
            .flatten()
            .filter(|(bounds, _, _)| {
                !self.overview_bounds.iter().any(|overview| rects_intersect(*overview, *bounds))
            })
            .and_then(|(bounds, radius, order)| {
                let appkit = self.coordinate_converter.convert_rect(bounds)?;
                let shape = GlowShape::compute(
                    bounds.size,
                    frame.level,
                    self.border.start_rgba(),
                    self.border.end_rgba(),
                )?;
                Some((appkit, radius, order, shape))
            });
        let Some((appkit_frame, radius, order, shape)) = placed else {
            if let Some(slot) = &mut self.glow
                && slot.panel.is_visible()
            {
                slot.panel.hide();
                slot.order = None;
            }
            return;
        };
        if self.glow.is_none() {
            if self.glow_skipped {
                return;
            }
            let Some(panel) = self.panel_factory.create_glow() else {
                self.skip_glow("could not create the dictation glow panel");
                return;
            };
            self.glow = Some(GlowSlot {
                panel,
                placed_frame: None,
                order: None,
            });
        }
        let Some(slot) = &mut self.glow else { return };
        if slot.placed_frame != Some(appkit_frame) {
            slot.panel.set_frame(appkit_frame);
            slot.placed_frame = Some(appkit_frame);
        }
        slot.panel.draw(&shape, frame.fade, radius);
        if slot.order != Some(order) || !slot.panel.is_visible() {
            match order {
                GlowOrder::Above(id, level) => slot.panel.order_above(id.as_u32() as isize, level),
                GlowOrder::Front(level) => slot.panel.order_front(level),
            }
            if !slot.panel.is_visible() {
                self.skip_glow("could not order the dictation glow panel");
                return;
            }
            slot.order = Some(order);
        }
    }

    fn skip_glow(&mut self, reason: &str) {
        self.glow = None;
        self.glow_skipped = true;
        if !self.glow_failed {
            self.glow_failed = true;
            warn!("{reason}; skipping the glow");
        }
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
            .find(|screen| rect_contains_half_open(screen.frame, center))
            .or_else(|| self.screens.iter().find(|screen| screen.frame.contains(center)))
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

fn rect_contains_half_open(rect: CGRect, point: CGPoint) -> bool {
    point.x >= rect.min().x
        && point.x < rect.max().x
        && point.y >= rect.min().y
        && point.y < rect.max().y
}

fn rects_intersect(a: CGRect, b: CGRect) -> bool {
    a.min().x < b.max().x && a.max().x > b.min().x && a.min().y < b.max().y && a.max().y > b.min().y
}

fn can_coalesce(current: &Event, next: &Event) -> bool {
    match (current, next) {
        (Event::TargetsUpdated(_), Event::TargetsUpdated(_)) => true,
        (Event::Glow(_), Event::Glow(_)) => true,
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
    /// The dictation watcher learns the glow settings from here.
    dictation_tx: crate::actor::dictation::Sender,
    core: OverlayCore<LiveWindowSource, AppKitPanelFactory, AppKitDisplayLinkFactory>,
}

impl Overlay {
    #[allow(
        clippy::too_many_arguments,
        reason = "one argument per channel and setting it owns"
    )]
    pub fn new(
        border: BorderSettings,
        gaps: GapSettings,
        glow: GlowSettings,
        rx: Receiver,
        tx: Sender,
        dictation_tx: crate::actor::dictation::Sender,
        mtm: MainThreadMarker,
        coordinate_converter: CoordinateConverter,
    ) -> Self {
        let mut core = OverlayCore::new(
            border,
            gaps,
            coordinate_converter,
            LiveWindowSource,
            AppKitPanelFactory { mtm },
            AppKitDisplayLinkFactory { tx },
        );
        core.glow_settings = glow;
        Self { rx, dictation_tx, core }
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
    fn handle_event(&mut self, event: Event) {
        if let Event::ConfigUpdated { glow, .. } = &event {
            self.dictation_tx
                .send(crate::actor::dictation::Event::ConfigUpdated(glow.clone()));
        }
        self.core.handle_event(event, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::{Rc, Weak};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use objc2_core_foundation::CGPoint;
    use tracing_subscriber::Layer;
    use tracing_subscriber::layer::{Context, SubscriberExt};

    use super::*;
    use crate::common::config::InnerGaps;
    use crate::sys::screen::ScreenId;

    #[derive(Default)]
    struct FakeWindowSource {
        windows: Rc<RefCell<HashMap<WindowServerId, LiveWindowInfo>>>,
        /// AppKit coordinates.
        pointer: Rc<Cell<Option<CGPoint>>>,
    }

    impl WindowSource for FakeWindowSource {
        fn read_window(&self, id: WindowServerId) -> Option<LiveWindowInfo> {
            self.windows.borrow().get(&id).copied()
        }

        fn pointer_location(&self) -> Option<CGPoint> { self.pointer.get() }
    }

    #[derive(Default, Debug)]
    struct FakeGlowState {
        visible: bool,
        frame: Option<CGRect>,
        opacity: f64,
        corner_radius: f64,
        bottom_height: f64,
        above: Option<(isize, NSWindowLevel)>,
        front: Option<NSWindowLevel>,
        order_calls: usize,
        dropped: bool,
    }

    struct FakeGlow(Rc<RefCell<FakeGlowState>>);

    impl GlowSurface for FakeGlow {
        fn set_frame(&self, appkit_frame: CGRect) {
            self.0.borrow_mut().frame = Some(appkit_frame);
        }

        fn draw(&self, shape: &GlowShape, opacity: f64, corner_radius: f64) {
            let mut s = self.0.borrow_mut();
            s.opacity = opacity;
            s.corner_radius = corner_radius;
            s.bottom_height = shape.bottom.frame.size.height;
        }

        fn order_above(&self, target_window_number: isize, level: NSWindowLevel) {
            let mut s = self.0.borrow_mut();
            s.visible = true;
            s.above = Some((target_window_number, level));
            s.front = None;
            s.order_calls += 1;
        }

        fn order_front(&self, level: NSWindowLevel) {
            let mut s = self.0.borrow_mut();
            s.visible = true;
            s.front = Some(level);
            s.above = None;
            s.order_calls += 1;
        }

        fn hide(&self) { self.0.borrow_mut().visible = false; }

        fn is_visible(&self) -> bool { self.0.borrow().visible }
    }

    impl Drop for FakeGlow {
        fn drop(&mut self) {
            let mut s = self.0.borrow_mut();
            s.visible = false;
            s.dropped = true;
        }
    }

    #[derive(Default, Debug)]
    struct FakePanelState {
        visible: bool,
        frame: Option<CGRect>,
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

        fn set_ring_appearance(&self, _geometry: &RingGeometry, style: &RingStyle) {
            let mut s = self.state.borrow_mut();
            s.style = Some(*style);
            s.appearance_calls += 1;
        }

        fn order_below(&self, target_window_number: isize, level: NSWindowLevel) {
            let target = WindowServerId::new(target_window_number as u32);
            let mut s = self.state.borrow_mut();
            s.visible = !self.unorderable.borrow().contains(&target);
            s.ordered_below = Some((target_window_number, level));
            s.order_calls += 1;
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
        glows: Rc<RefCell<Vec<Rc<RefCell<FakeGlowState>>>>>,
    }

    impl PanelFactory for FakePanelFactory {
        type Glow = FakeGlow;
        type Panel = FakePanel;

        fn create_glow(&mut self) -> Option<Self::Glow> {
            let state = Rc::new(RefCell::new(FakeGlowState::default()));
            self.glows.borrow_mut().push(state.clone());
            Some(FakeGlow(state))
        }

        fn create(&mut self) -> Option<Self::Panel> {
            let state = Rc::new(RefCell::new(FakePanelState::default()));
            self.created.borrow_mut().push(state.clone());
            Some(FakePanel {
                state,
                unorderable: self.unorderable.clone(),
            })
        }
    }

    /// Every clock started, by display. Like `DisplayLink`, each one posts a tick and then
    /// nothing more until that tick is acknowledged.
    #[derive(Default)]
    struct FakeClocks {
        started: Vec<(u32, Weak<Cell<bool>>)>,
    }

    impl FakeClocks {
        fn running(&self) -> impl Iterator<Item = (u32, Rc<Cell<bool>>)> + '_ {
            self.started.iter().filter_map(|(id, tick)| Some((*id, tick.upgrade()?)))
        }

        fn contains(&self, display_id: &u32) -> bool {
            self.running().any(|(id, _)| id == *display_id)
        }

        fn is_empty(&self) -> bool { self.running().next().is_none() }

        /// One screen refresh. Returns whether the clock posts a tick.
        fn refresh(&self, display_id: u32) -> bool {
            self.running().any(|(id, pending)| id == display_id && !pending.replace(true))
        }
    }

    struct FakeLink {
        pending: Rc<Cell<bool>>,
    }

    impl RingClock for FakeLink {
        fn acknowledge(&self) { self.pending.set(false); }
    }

    #[derive(Default)]
    struct FakeLinkFactory {
        clocks: Rc<RefCell<FakeClocks>>,
    }

    impl DisplayLinkFactory for FakeLinkFactory {
        type Link = FakeLink;

        fn start(&mut self, display_id: u32) -> Self::Link {
            let pending = Rc::new(Cell::new(false));
            self.clocks.borrow_mut().started.push((display_id, Rc::downgrade(&pending)));
            FakeLink { pending }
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

    fn targets(rings: Vec<RingTarget>) -> Event {
        Event::TargetsUpdated(OverlayTargets {
            rings,
            glow: GlowTarget::default(),
        })
    }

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

    fn glow_targets(focused: Option<(u32, &str)>, hidden: bool) -> Event {
        Event::TargetsUpdated(OverlayTargets {
            rings: Vec::new(),
            glow: GlowTarget {
                focused: focused.map(|(id, bundle)| GlowWindow {
                    window_server_id: WindowServerId::new(id),
                    bundle_id: Some(bundle.to_string()),
                    space: SpaceId::new(1),
                }),
                hidden,
            },
        })
    }

    fn glow_frame(level: f64, opacity: f64) -> Event {
        Event::Glow(Some(GlowMotion { level, fade: opacity }))
    }

    fn glow_state(
        core: &OverlayCore<FakeWindowSource, FakePanelFactory, FakeLinkFactory>,
    ) -> Rc<RefCell<FakeGlowState>> {
        core.panel_factory.glows.borrow().last().cloned().expect("a glow panel")
    }

    const DICTATION_APP: &str = "com.superduper.superwhisper";

    #[test]
    fn the_glow_sits_directly_in_front_of_the_focused_window_clipped_to_its_corners() {
        let (mut core, windows, _, _) = make_core();
        let t0 = Instant::now();
        let mut win = live_win(100.0, 100.0, 600.0, 400.0);
        win.level = 3;
        windows.borrow_mut().insert(WindowServerId::new(42), win);
        core.handle_event(glow_targets(Some((42, "com.example.editor")), false), t0);
        assert!(
            core.panel_factory.glows.borrow().is_empty(),
            "nothing before a recording"
        );
        core.handle_event(glow_frame(0.5, 1.0), t0);
        let glow = glow_state(&core);
        let g = glow.borrow();
        assert!(g.visible);
        assert_eq!(g.above, Some((42, 3)));
        assert_eq!(g.corner_radius, 12.0, "the window's own corner radius");
        // AppKit frame of the window: y flipped against the 1080-point screen.
        assert_eq!(
            g.frame,
            Some(CGRect::new(
                CGPoint::new(100.0, 580.0),
                CGSize::new(600.0, 400.0)
            ))
        );
        assert_eq!(g.opacity, 1.0);
    }

    #[test]
    fn unknown_corners_clip_the_glow_at_16_points() {
        let (mut core, windows, _, _) = make_core();
        let mut win = live_win(100.0, 100.0, 600.0, 400.0);
        win.corner_radius = None;
        windows.borrow_mut().insert(WindowServerId::new(42), win);
        let t0 = Instant::now();
        core.handle_event(glow_targets(Some((42, "com.example.editor")), false), t0);
        core.handle_event(glow_frame(0.2, 0.5), t0);
        assert_eq!(glow_state(&core).borrow().corner_radius, FALLBACK_CLIP_RADIUS);
    }

    #[test]
    fn the_glow_never_rises_above_the_status_bar_layer() {
        // trackswipe takes a large Rift window above the status bar layer for the overview.
        let (mut core, windows, _, _) = make_core();
        let mut win = live_win(100.0, 100.0, 600.0, 400.0);
        win.level = 101;
        windows.borrow_mut().insert(WindowServerId::new(42), win);
        let t0 = Instant::now();
        core.handle_event(glow_targets(Some((42, "com.example.editor")), false), t0);
        core.handle_event(glow_frame(0.2, 1.0), t0);
        assert_eq!(glow_state(&core).borrow().above, Some((42, GLOW_MAX_LEVEL)));
        core.handle_event(glow_targets(None, false), t0);
        assert_eq!(glow_state(&core).borrow().front, Some(GLOW_MAX_LEVEL));
    }

    #[test]
    fn with_no_window_or_the_dictation_apps_own_window_it_sits_at_the_bottom_of_the_pointers_screen()
     {
        let (mut core, windows, _, _) = make_core();
        windows
            .borrow_mut()
            .insert(WindowServerId::new(42), live_win(100.0, 100.0, 600.0, 400.0));
        core.glow_settings = GlowSettings {
            enabled: true,
            tools: vec![DICTATION_APP.to_string()],
        };
        // AppKit (2500, 500) is Quartz (2500, 580): display 2.
        core.window_source.pointer.set(Some(CGPoint::new(2500.0, 500.0)));
        let t0 = Instant::now();
        core.handle_event(glow_targets(Some((42, DICTATION_APP)), false), t0);
        core.handle_event(glow_frame(0.2, 1.0), t0);
        let glow = glow_state(&core);
        assert_eq!(glow.borrow().front, Some(GLOW_MAX_LEVEL));
        assert_eq!(
            glow.borrow().frame,
            Some(CGRect::new(
                CGPoint::new(1920.0, 0.0),
                CGSize::new(1920.0, 1080.0)
            ))
        );
        assert_eq!(glow.borrow().corner_radius, 0.0);
        // No focused window at all: the same.
        core.handle_event(glow_targets(None, false), t0);
        assert_eq!(glow.borrow().front, Some(GLOW_MAX_LEVEL));
        // Focus moves to another app's window: the glow follows it.
        core.handle_event(glow_targets(Some((42, "com.example.editor")), false), t0);
        assert_eq!(glow.borrow().above, Some((42, 0)));
    }

    #[test]
    fn the_glow_hides_in_mission_control_the_overview_and_a_space_change() {
        let (mut core, windows, _, _) = make_core();
        windows
            .borrow_mut()
            .insert(WindowServerId::new(42), live_win(100.0, 100.0, 600.0, 400.0));
        let t0 = Instant::now();
        core.handle_event(glow_targets(Some((42, "com.example.editor")), false), t0);
        core.handle_event(glow_frame(0.4, 1.0), t0);
        let glow = glow_state(&core);
        assert!(glow.borrow().visible);

        core.handle_event(glow_targets(Some((42, "com.example.editor")), true), t0);
        assert!(!glow.borrow().visible, "Mission Control");
        core.handle_event(glow_targets(Some((42, "com.example.editor")), false), t0);
        assert!(glow.borrow().visible);

        let overview = CGRect::new(CGPoint::ZERO, CGSize::new(1920.0, 1080.0));
        core.handle_event(Event::OverviewBounds(vec![overview]), t0);
        assert!(!glow.borrow().visible, "the overview on its display");
        core.handle_event(Event::OverviewBounds(Vec::new()), t0);
        assert!(glow.borrow().visible);

        core.handle_event(Event::ActiveSpaceChanged, t0);
        core.handle_event(glow_frame(0.4, 1.0), t0);
        assert!(!glow.borrow().visible, "waits for the new Space's targets");
        core.handle_event(glow_targets(Some((42, "com.example.editor")), false), t0);
        assert!(glow.borrow().visible);
    }

    #[test]
    fn the_glow_follows_its_window_and_closes_its_panel_once_faded() {
        let (mut core, windows, _, _) = make_core();
        let id = WindowServerId::new(42);
        windows.borrow_mut().insert(id, live_win(100.0, 100.0, 600.0, 400.0));
        let border = BorderSettings {
            enabled: false,
            ..BorderSettings::default()
        };
        let t0 = Instant::now();
        core.handle_event(
            Event::ConfigUpdated {
                border,
                gaps: core.gaps.clone(),
                glow: GlowSettings::default(),
            },
            t0,
        );
        core.handle_event(glow_targets(Some((42, "com.example.editor")), false), t0);
        core.handle_event(glow_frame(0.1, 1.0), t0);
        let glow = glow_state(&core);
        assert!(glow.borrow().visible, "the glow works with the border off");
        let quiet = glow.borrow().bottom_height;
        windows.borrow_mut().insert(id, live_win(300.0, 100.0, 600.0, 400.0));
        core.handle_event(glow_frame(1.0, 1.0), t0);
        assert_eq!(
            glow.borrow().frame.map(|f| f.origin.x),
            Some(300.0),
            "next frame follows"
        );
        assert!(glow.borrow().bottom_height > quiet, "louder rises higher");
        assert_eq!(
            glow.borrow().order_calls,
            1,
            "no reordering while nothing changes"
        );
        core.handle_event(wake(42, WindowWakeKind::Changed), t0);
        assert_eq!(glow.borrow().order_calls, 2, "reordered when its window is");

        core.handle_event(Event::Glow(None), t0);
        assert!(glow.borrow().dropped, "no panel kept once the glow has faded");
    }

    #[test]
    fn stale_focus_target_hides_when_window_disappears() {
        let (mut core, windows, created, _) = make_core();
        let wsid = WindowServerId::new(42);
        let t0 = Instant::now();

        windows.borrow_mut().insert(wsid, live_win(100.0, 100.0, 600.0, 400.0));
        core.handle_event(targets(vec![ring(42, true, 1)]), t0);
        assert_eq!(created.borrow().len(), 1);
        assert!(created.borrow()[0].borrow().visible);
        assert_eq!(created.borrow()[0].borrow().ordered_below, Some((42, 0)));

        // Focused window closes while its app stays frontmost (target list unchanged).
        windows.borrow_mut().remove(&wsid);
        core.handle_event(wake(42, WindowWakeKind::Changed), t0 + Duration::from_millis(10));
        assert!(!created.borrow()[0].borrow().visible);
    }

    #[test]
    fn late_move_event_after_close_does_not_create_panel_or_link() {
        let (mut core, windows, created, active_links) = make_core();
        let wsid = WindowServerId::new(99);
        let t0 = Instant::now();

        windows.borrow_mut().insert(wsid, live_win(50.0, 50.0, 400.0, 300.0));
        core.handle_event(targets(vec![ring(99, true, 1)]), t0);
        assert_eq!(created.borrow().len(), 1);

        // Close removes it from targets and drops its panel.
        core.handle_event(Event::TargetsUpdated(OverlayTargets::default()), t0);
        assert!(created.borrow()[0].borrow().dropped);
        assert!(active_links.borrow().is_empty());

        // Late move event arrives for the closed window.
        core.handle_event(wake(99, WindowWakeKind::Moved), t0 + Duration::from_millis(5));
        assert_eq!(created.borrow().len(), 1);
        assert!(active_links.borrow().is_empty());
    }

    #[test]
    fn border_disabled_or_width_changed_during_animation() {
        let (mut core, windows, created, active_links) = make_core();
        let wsid = WindowServerId::new(7);
        let t0 = Instant::now();

        windows.borrow_mut().insert(wsid, live_win(100.0, 100.0, 500.0, 400.0));
        core.handle_event(targets(vec![ring(7, true, 1)]), t0);
        assert_eq!(created.borrow()[0].borrow().appearance_calls, 1);

        // Pure move updates frame without rebuilding path/colors and starts display link.
        windows.borrow_mut().insert(wsid, live_win(120.0, 100.0, 500.0, 400.0));
        core.handle_event(wake(7, WindowWakeKind::Moved), t0);
        assert!(active_links.borrow().contains(&1));
        assert_eq!(created.borrow()[0].borrow().appearance_calls, 1);

        // Width changed during animation applies immediately to the moving ring.
        let mut updated = BorderSettings::default();
        updated.width = 10.0;
        core.handle_event(
            Event::ConfigUpdated {
                border: updated.clone(),
                gaps: core.gaps.clone(),
                glow: GlowSettings::default(),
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
        core.handle_event(wake(7, WindowWakeKind::Moved), t0 + Duration::from_millis(210));
        assert!(active_links.borrow().contains(&1));

        updated.enabled = false;
        core.handle_event(
            Event::ConfigUpdated {
                border: updated,
                gaps: core.gaps.clone(),
                glow: GlowSettings::default(),
            },
            t0 + Duration::from_millis(220),
        );
        assert!(created.borrow()[0].borrow().dropped);
        assert!(active_links.borrow().is_empty());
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
            assert!(clocks.borrow().refresh(1), "clock went silent at frame {step}");
            core.handle_event(Event::DisplayTick(1), now);
            let frame = created.borrow()[0].borrow().frame.unwrap();
            assert_eq!(frame.origin.x, window.bounds.origin.x - 6.0);
        }

        let still_since = now;
        while clocks.borrow().refresh(1) {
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
        assert!(clocks.borrow().refresh(1));
        assert_eq!(clocks.borrow().started.len(), 2);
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
        assert!(clocks.borrow().refresh(1));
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
                if clocks.borrow().refresh(display) {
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
        let (mut core, windows, created, clocks) = make_core();
        let t0 = Instant::now();
        windows
            .borrow_mut()
            .insert(WindowServerId::new(1), live_win(100.0, 100.0, 500.0, 400.0));
        core.handle_event(targets(vec![ring(1, true, 1)]), t0);

        // A tick still queued when its clock was dropped does no work.
        let placed = created.borrow()[0].borrow().frame;
        windows
            .borrow_mut()
            .insert(WindowServerId::new(1), live_win(200.0, 100.0, 500.0, 400.0));
        core.handle_event(Event::DisplayTick(1), t0);
        assert_eq!(created.borrow()[0].borrow().frame, placed);

        // A clock that never ticked cannot retire itself, so a later move replaces it.
        core.handle_event(wake(1, WindowWakeKind::Moved), t0);
        core.handle_event(wake(1, WindowWakeKind::Moved), t0 + Duration::from_millis(50));
        assert_eq!(clocks.borrow().started.len(), 1);
        core.handle_event(wake(1, WindowWakeKind::Moved), t0 + Duration::from_secs(1));
        assert_eq!(clocks.borrow().started.len(), 2);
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
                glow: GlowSettings::default(),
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

    struct CountWarnings(Arc<AtomicUsize>);

    impl<S: tracing::Subscriber> Layer<S> for CountWarnings {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            if *event.metadata().level() == tracing::Level::WARN {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    #[test]
    fn a_failing_panel_is_retried_but_logged_once_per_window() {
        let (mut core, windows, created, _) = make_core();
        let t0 = Instant::now();
        for id in [1, 2] {
            let id = WindowServerId::new(id);
            windows.borrow_mut().insert(id, live_win(100.0, 100.0, 500.0, 400.0));
            core.panel_factory.unorderable.borrow_mut().insert(id);
        }
        let warnings = Arc::new(AtomicUsize::new(0));
        let subscriber = tracing_subscriber::registry().with(CountWarnings(warnings.clone()));
        tracing::subscriber::with_default(subscriber, || {
            for id in [1, 2, 1, 2] {
                core.handle_event(targets(vec![ring(id, true, 1)]), t0);
                core.handle_event(Event::ActiveSpaceChanged, t0);
            }
        });
        assert_eq!(created.borrow().len(), 4, "each return is one more chance");
        assert_eq!(warnings.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn the_glow_never_frames_a_window_whose_space_is_not_on_a_screen() {
        let (mut core, windows, _, _) = make_core();
        let id = WindowServerId::new(42);
        windows.borrow_mut().insert(id, live_win(100.0, 100.0, 600.0, 400.0));
        core.window_source.pointer.set(Some(CGPoint::new(500.0, 500.0)));
        let t0 = Instant::now();
        // Focus is stale: the window is on Space 9, the displays show Spaces 1 and 2.
        core.handle_event(
            Event::TargetsUpdated(OverlayTargets {
                rings: vec![ring(42, true, 9)],
                glow: GlowTarget {
                    focused: Some(GlowWindow {
                        window_server_id: id,
                        bundle_id: Some("com.example.editor".into()),
                        space: SpaceId::new(9),
                    }),
                    hidden: false,
                },
            }),
            t0,
        );
        core.handle_event(glow_frame(0.5, 1.0), t0);
        assert!(!core.panels.contains_key(&id), "the ring knows better");
        let glow = glow_state(&core);
        assert_eq!(
            glow.borrow().above,
            None,
            "the glow frames a window nobody can see"
        );
        assert_eq!(glow.borrow().front, Some(GLOW_MAX_LEVEL));
    }

    #[test]
    fn the_glow_uses_the_second_display_when_the_pointer_is_on_its_first_column() {
        let (mut core, _, _, _) = make_core();
        // Display 1 covers x 0 to 1919, display 2 starts at 1920.
        core.window_source.pointer.set(Some(CGPoint::new(1920.0, 500.0)));
        let t0 = Instant::now();
        core.handle_event(glow_targets(None, false), t0);
        core.handle_event(glow_frame(0.5, 1.0), t0);
        let frame = glow_state(&core).borrow().frame.unwrap();
        assert_eq!(frame.origin.x, 1920.0);
    }

    struct CountGlowWarnings(Arc<AtomicUsize>);
    impl<S: tracing::Subscriber> Layer<S> for CountGlowWarnings {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            if *event.metadata().level() == tracing::Level::WARN {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    struct UnorderableGlow(Rc<Cell<usize>>);
    impl GlowSurface for UnorderableGlow {
        fn set_frame(&self, _: CGRect) {}

        fn draw(&self, _: &GlowShape, _: f64, _: f64) {}

        fn order_above(&self, _: isize, _: NSWindowLevel) { self.0.set(self.0.get() + 1); }

        fn order_front(&self, _: NSWindowLevel) { self.0.set(self.0.get() + 1); }

        fn hide(&self) {}

        fn is_visible(&self) -> bool { false }
    }
    #[derive(Default)]
    struct UnorderableFactory {
        inner: FakePanelFactory,
        calls: Rc<Cell<usize>>,
    }
    impl PanelFactory for UnorderableFactory {
        type Glow = UnorderableGlow;
        type Panel = FakePanel;

        fn create(&mut self) -> Option<FakePanel> { self.inner.create() }

        fn create_glow(&mut self) -> Option<UnorderableGlow> {
            Some(UnorderableGlow(self.calls.clone()))
        }
    }

    #[test]
    fn a_glow_panel_that_cannot_be_ordered_is_logged_once() {
        let calls = Rc::new(Cell::new(0));
        let mut core = OverlayCore::new(
            BorderSettings::default(),
            GapSettings::default(),
            CoordinateConverter::from_height(1080.0),
            FakeWindowSource::default(),
            UnorderableFactory {
                calls: calls.clone(),
                ..Default::default()
            },
            FakeLinkFactory::default(),
        );
        core.screens = vec![screen(1, Some(1))];
        let warnings = Arc::new(AtomicUsize::new(0));
        let subscriber = tracing_subscriber::registry().with(CountGlowWarnings(warnings.clone()));
        tracing::subscriber::with_default(subscriber, || {
            let t0 = Instant::now();
            core.handle_event(glow_targets(None, false), t0);
            for _ in 0..60 {
                core.handle_event(glow_frame(0.4, 1.0), t0);
            }
            assert_eq!(calls.get(), 1, "does not retry every frame");
            // Ending the glow and starting a new session gives it one more chance without
            // repeating the warning.
            core.handle_event(Event::Glow(None), t0);
            for _ in 0..10 {
                core.handle_event(glow_frame(0.4, 1.0), t0);
            }
            assert_eq!(calls.get(), 2, "one retry on a new glow session");
        });
        assert_eq!(
            warnings.load(Ordering::Relaxed),
            1,
            "warnings after {} order attempts",
            calls.get()
        );
    }

    #[test]
    fn display_for_bounds_picks_the_second_display_on_the_shared_seam() {
        let (core, _, _, _) = make_core();
        let on_seam = CGRect::new(CGPoint::new(1720.0, 100.0), CGSize::new(400.0, 200.0));
        assert_eq!(core.display_for_bounds(on_seam), Some(2));
    }

    #[test]
    fn glow_frames_native_fullscreen_and_split_view_windows_and_rejects_off_space_stale_focus() {
        let (mut core, windows, _, _) = make_core();
        let id = WindowServerId::new(42);
        let t0 = Instant::now();
        let fs_space = SpaceId::new(90);

        // Display 1 is in macOS native fullscreen (screen.space == None); display 2 has Space 2.
        let mut fs_state = ForwardedSpaceState::default();
        fs_state.authoritative = true;
        fs_state.screens = vec![screen(1, None), screen(2, Some(2))];
        fs_state.fullscreen_spaces.insert(fs_space);
        fs_state.shown_fullscreen_spaces.insert(fs_space);
        core.handle_event(
            Event::SpaceStateUpdated(CoordinateConverter::from_height(1080.0), fs_state),
            t0,
        );

        // Fullscreen window on display 1, pointer on display 2: glow frames display 1's window.
        windows.borrow_mut().insert(id, live_win(0.0, 0.0, 1920.0, 1080.0));
        core.window_source.pointer.set(Some(CGPoint::new(2500.0, 500.0)));
        core.handle_event(
            Event::TargetsUpdated(OverlayTargets {
                rings: Vec::new(),
                glow: GlowTarget {
                    focused: Some(GlowWindow {
                        window_server_id: id,
                        bundle_id: Some("com.example.editor".into()),
                        space: fs_space,
                    }),
                    hidden: false,
                },
            }),
            t0,
        );
        core.handle_event(glow_frame(0.5, 1.0), t0);
        let glow = glow_state(&core);
        assert_eq!(glow.borrow().above, Some((42, 0)));
        assert_eq!(glow.borrow().frame.unwrap().origin.x, 0.0);
        assert_eq!(glow.borrow().frame.unwrap().size.width, 1920.0);

        // Split View: focused left half (960 wide) with pointer on right half.
        windows.borrow_mut().insert(id, live_win(0.0, 0.0, 960.0, 1080.0));
        core.window_source.pointer.set(Some(CGPoint::new(1500.0, 500.0)));
        core.handle_event(glow_frame(0.6, 1.0), t0);
        assert_eq!(glow.borrow().above, Some((42, 0)));
        assert_eq!(glow.borrow().frame.unwrap().origin.x, 0.0);
        assert_eq!(glow.borrow().frame.unwrap().size.width, 960.0);

        // Stale focus on an inactive user Space 9 while display 1 is in fullscreen Space 90:
        // Space 9 is not in fullscreen_spaces and not on any screen, so fall back to screen bottom.
        core.handle_event(
            Event::TargetsUpdated(OverlayTargets {
                rings: Vec::new(),
                glow: GlowTarget {
                    focused: Some(GlowWindow {
                        window_server_id: id,
                        bundle_id: Some("com.example.editor".into()),
                        space: SpaceId::new(9),
                    }),
                    hidden: false,
                },
            }),
            t0,
        );
        core.handle_event(glow_frame(0.5, 1.0), t0);
        assert_eq!(glow.borrow().above, None);
        assert_eq!(glow.borrow().front, Some(GLOW_MAX_LEVEL));

        // Stale focus on fullscreen Space 90 after display 1 leaves fullscreen back to user Space 1.
        let mut normal_state = ForwardedSpaceState::default();
        normal_state.authoritative = true;
        normal_state.screens = vec![screen(1, Some(1)), screen(2, Some(2))];
        normal_state.fullscreen_spaces.insert(fs_space);
        core.handle_event(
            Event::SpaceStateUpdated(CoordinateConverter::from_height(1080.0), normal_state),
            t0,
        );
        core.handle_event(
            Event::TargetsUpdated(OverlayTargets {
                rings: Vec::new(),
                glow: GlowTarget {
                    focused: Some(GlowWindow {
                        window_server_id: id,
                        bundle_id: Some("com.example.editor".into()),
                        space: fs_space,
                    }),
                    hidden: false,
                },
            }),
            t0,
        );
        core.handle_event(glow_frame(0.5, 1.0), t0);
        assert_eq!(glow.borrow().above, None);
        assert_eq!(glow.borrow().front, Some(GLOW_MAX_LEVEL));
    }

    #[test]
    fn glow_leaves_a_hidden_fullscreen_space_while_another_is_shown() {
        let t0 = Instant::now();
        let id = WindowServerId::new(42);
        // The focused window is on fullscreen Space 90. `None` is a display showing one of the
        // `shown` fullscreen Spaces; 90 and 91 exist throughout.
        for (screens, shown, framed) in [
            (vec![screen(1, None), screen(2, Some(2))], vec![90], true),
            (vec![screen(1, None), screen(2, None)], vec![91, 90], true),
            (vec![screen(1, None), screen(2, Some(3))], vec![91], false),
            (vec![screen(1, None), screen(2, None)], vec![91, 92], false),
            (vec![screen(1, None)], vec![91], false),
            (vec![screen(1, None)], vec![90], true),
            (vec![screen(1, Some(1)), screen(2, Some(2))], vec![], false),
        ] {
            let case = format!("{shown:?} shown on {} displays", screens.len());
            let (mut core, windows, _, _) = make_core();
            // macOS may go on reporting the hidden window as ordered in.
            windows.borrow_mut().insert(id, live_win(0.0, 0.0, 960.0, 1080.0));
            let state = ForwardedSpaceState {
                authoritative: true,
                screens,
                fullscreen_spaces: [90, 91].into_iter().map(SpaceId::new).collect(),
                shown_fullscreen_spaces: shown.into_iter().map(SpaceId::new).collect(),
                ..Default::default()
            };
            core.handle_event(
                Event::SpaceStateUpdated(CoordinateConverter::from_height(1080.0), state),
                t0,
            );
            core.handle_event(
                Event::TargetsUpdated(OverlayTargets {
                    rings: Vec::new(),
                    glow: GlowTarget {
                        focused: Some(GlowWindow {
                            window_server_id: id,
                            bundle_id: Some("com.example.editor".into()),
                            space: SpaceId::new(90),
                        }),
                        hidden: false,
                    },
                }),
                t0,
            );
            core.handle_event(glow_frame(0.5, 1.0), t0);
            let glow = glow_state(&core);
            assert_eq!(glow.borrow().above, framed.then_some((42, 0)), "{case}");
            assert_eq!(glow.borrow().front.is_some(), !framed, "{case}");
        }
    }
}
