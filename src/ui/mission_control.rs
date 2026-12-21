// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling), a workspace floating flag and a preview grid per workspace.
//! Previews sit in a grid per workspace, apart from the desktop frames they stand for.
//! The camera projects the grid; opening and closing fly windows between the two.
mod preview_grid;
mod window_menu;

use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cgs::compositor::preview::{DesktopSurfaceFrame, PreviewLayer, WarmPreviewSize};
use cgs::compositor::{CgsWindow, LayerTransaction, WindowSurface, release_layer_tree};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DeclaredClass, define_class};
use objc2_app_kit::{
    NSApplication, NSColor, NSCursor, NSFont, NSImage, NSRunningApplication, NSScreen, NSWorkspace,
};
use objc2_core_foundation::{
    CFRetained, CFString, CFType, CGAffineTransform, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGColor, CGDisplayBounds, CGImage, CGPath, CGPreflightScreenCaptureAccess, CGWindowLevelForKey,
    CGWindowLevelKey,
};
use objc2_foundation::{MainThreadMarker, NSNumber, NSObject, NSObjectProtocol, NSString, NSValue};
use objc2_quartz_core::{
    CAAnimation, CAAnimationDelegate, CABasicAnimation, CALayer, CAMediaTiming, CATextLayer,
    CATransform3D, NSValueCATransform3DAdditions,
};

use crate::actor::app::WindowId;
use crate::actor::mission_control::{Event, Input, Sender};
use crate::actor::reactor::{OverviewDrop, OverviewTarget, ReactorHandle};
use crate::common::config::{AppWorkspaceRule, MissionControlSettings};
use crate::model::server::{
    PlacementReason, RuntimeDisplayData, RuntimeWindowData, RuntimeWorkspaceData,
};
use crate::sys::app::AutomaticFloat;
use crate::sys::geometry::IsWithin;
use crate::sys::screen::{NSScreenExt, ScreenInfo};
use crate::sys::window_server::{WindowServerId, WindowServerInfo, get_windows};
use crate::ui::mission_control::window_menu::WindowMenu;
pub(crate) use crate::ui::mission_control::window_menu::{RuleChoice, WindowChoice};

const MIN_ZOOM: f64 = 0.02;
const MAX_ZOOM: f64 = 2.0;
// Workspace labels have their natural size at this zoom.
const LABEL_ZOOM: f64 = 0.34;
const OFFSCREEN_PREVIEW_ZOOM: f64 = 0.20;
const EXIT_MOTION: f64 = 0.28;
const HANDOFF_RECOVERY: f64 = 1.5;
// Just a few refresh intervals: soften texture/chrome differences without a
// prolonged double image. This starts only after native handoff verification.
const REVEAL_MOTION: f64 = 0.04;
// The one animation that moves a preview between the grid and the desktop.
const PLACEMENT: &str = "placement";
const CAPTURE_PIXELS: usize = 96 * 1024 * 1024 / 4;

fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}
fn contains(r: CGRect, p: CGPoint) -> bool {
    p.x >= r.min().x && p.y >= r.min().y && p.x < r.max().x && p.y < r.max().y
}
fn intersects(a: CGRect, b: CGRect) -> bool {
    a.min().x < b.max().x && b.min().x < a.max().x && a.min().y < b.max().y && b.min().y < a.max().y
}
fn union(a: CGRect, b: CGRect) -> CGRect {
    rect(
        a.min().x.min(b.min().x),
        a.min().y.min(b.min().y),
        a.max().x.max(b.max().x) - a.min().x.min(b.min().x),
        a.max().y.max(b.max().y) - a.min().y.min(b.min().y),
    )
}

/// Position is the world coordinate at the viewport's top-left, in logical points.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Camera {
    position: CGPoint,
    zoom: f64,
}
impl Camera {
    fn project(self, p: CGPoint) -> CGPoint {
        CGPoint::new(
            (p.x - self.position.x) * self.zoom,
            (p.y - self.position.y) * self.zoom,
        )
    }

    fn transform(self) -> CATransform3D {
        CATransform3D::new_affine_transform(CGAffineTransform {
            a: self.zoom,
            b: 0.,
            c: 0.,
            d: self.zoom,
            tx: -self.position.x * self.zoom,
            ty: -self.position.y * self.zoom,
        })
    }

    fn unproject(self, p: CGPoint) -> CGPoint {
        CGPoint::new(
            p.x / self.zoom + self.position.x,
            p.y / self.zoom + self.position.y,
        )
    }

    fn frame(self, r: CGRect) -> CGRect {
        CGRect::new(
            self.project(r.origin),
            CGSize::new(r.size.width * self.zoom, r.size.height * self.zoom),
        )
    }

    fn zoom_at(&mut self, factor: f64, pivot: CGPoint) {
        let world = self.unproject(pivot);
        // A fitted scene can start below the usual floor; zooming never jumps back up to it.
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM.min(self.zoom), MAX_ZOOM);
        self.position = CGPoint::new(world.x - pivot.x / self.zoom, world.y - pivot.y / self.zoom);
    }

    fn fit(frame: CGRect, viewport: CGSize) -> Self {
        // No lower bound: fitting must show everything, however many workspaces there are.
        let zoom = ((viewport.width - preview_grid::SIDE_MARGINS).max(1.)
            / frame.size.width.max(1.))
        .min((viewport.height - preview_grid::END_MARGINS).max(1.) / frame.size.height.max(1.))
        .min(preview_grid::MAX_FIT_ZOOM);
        Self {
            zoom,
            position: CGPoint::new(
                frame.mid().x - viewport.width / (2. * zoom),
                frame.mid().y - (viewport.height - 32.) / (2. * zoom),
            ),
        }
    }
}

#[derive(Clone, Copy)]
enum MotionCurve {
    Enter,
    Smooth,
    Retarget(f64),
}
impl MotionCurve {
    /// Progress at elapsed share `t`. Entry settles quickly; focus accelerates into the
    /// window without a first-frame jump.
    fn at(self, t: f64) -> f64 {
        match self {
            // A direct initial response with a zero-velocity landing, without bounce.
            Self::Enter => 1. - (1. - t).powi(3),
            Self::Smooth => t * t * (3. - 2. * t),
            Self::Retarget(slope) => t * (slope + t * (3. - 2. * slope + t * (slope - 2.))),
        }
    }

    fn timing_function(self) -> Retained<objc2_quartz_core::CAMediaTimingFunction> {
        // Linear time control points reproduce the cubic curves.
        objc2_quartz_core::CAMediaTimingFunction::functionWithControlPoints(
            1. / 3.,
            match self {
                Self::Enter => 1.,
                Self::Smooth => 0.,
                Self::Retarget(slope) => (slope / 3.) as f32,
            },
            2. / 3.,
            1.,
        )
    }
}

define_class! {
    #[unsafe(super(NSObject))]
    #[ivars = (Arc<AtomicBool>, Option<crate::actor::mission_control::Sender>)]
    struct CameraCompletion;
    unsafe impl NSObjectProtocol for CameraCompletion {}
    unsafe impl CAAnimationDelegate for CameraCompletion {
        #[unsafe(method(animationDidStop:finished:))]
        fn stopped(&self, _animation: &CAAnimation, _finished: bool) {
            if !self.ivars().0.swap(true, Ordering::AcqRel) {
                if let Some(wake) = &self.ivars().1 {
                    wake.send(crate::actor::mission_control::Event::PumpPreviews);
                }
            }
        }
    }
}

struct Motion {
    from: Camera,
    to: Camera,
    start: Instant,
    duration: f64,
    curve: MotionCurve,
    submitted: bool,
    completed: Arc<AtomicBool>,
}
impl Motion {
    fn sample(&self, now: Instant) -> (Camera, bool) {
        let t = (now.duration_since(self.start).as_secs_f64() / self.duration).min(1.);
        let progress = self.curve.at(t);
        let mix = |a: f64, b: f64| a + (b - a) * progress;
        let zoom = mix(self.from.zoom, self.to.zoom);
        (
            Camera {
                zoom,
                position: CGPoint::new(
                    mix(
                        self.from.position.x * self.from.zoom,
                        self.to.position.x * self.to.zoom,
                    ) / zoom,
                    mix(
                        self.from.position.y * self.from.zoom,
                        self.to.position.y * self.to.zoom,
                    ) / zoom,
                ),
            },
            t >= 1.,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub workspace: usize,
    pub window: Option<WindowId>,
}
pub(crate) enum OverviewAction {
    Dismiss,
    Activate {
        display: String,
        workspace: crate::model::VirtualWorkspaceId,
        selection: Selection,
    },
}

/// Draws a layer whose own frame is `from` at `to`, about its centre.
fn exit_transform(from: CGRect, to: CGRect) -> CATransform3D {
    CATransform3D::new_affine_transform(CGAffineTransform {
        a: to.size.width / from.size.width.max(1.),
        b: 0.,
        c: 0.,
        d: to.size.height / from.size.height.max(1.),
        tx: to.mid().x - from.mid().x,
        ty: to.mid().y - from.mid().y,
    })
}

fn exit_origin_matches(planned: CGRect, native: CGRect) -> bool {
    (native.origin.x - planned.origin.x).abs() <= 1.
        && (native.origin.y - planned.origin.y).abs() <= 1.
        && native.size.width > 0.
        && native.size.height > 0.
}

fn align_exit_preview(
    preview: &CALayer,
    world: CGRect,
    planned: CGRect,
    native: CGRect,
    revealing: bool,
) -> bool {
    // An app can clamp or change its size after the reactor requests placement.
    // Keep the cover up until the window reaches its destination origin.
    if !exit_origin_matches(planned, native) {
        return false;
    }
    if preview.frame().is_within(1., native) {
        return true;
    }
    if revealing {
        return false;
    }
    let _tx = LayerTransaction::disabled();
    preview.removeAnimationForKey(&NSString::from_str(PLACEMENT));
    preview.setTransform(exit_transform(world, native));
    preview.frame().is_within(1., native)
}

fn color(r: f64, g: f64, b: f64, a: f64) -> CFRetained<CGColor> {
    CGColor::new_generic_rgb(r, g, b, a)
}
fn layer(frame: CGRect, scale: f64) -> Retained<CALayer> {
    let l = CALayer::layer();
    l.setFrame(frame);
    l.setContentsScale(scale);
    l
}
fn fade(layer: &CALayer, to: f32) {
    let from = unsafe { layer.presentationLayer() }.map_or(layer.opacity(), |p| p.opacity());
    let animation = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("opacity")));
    unsafe {
        animation.setFromValue(Some(&NSNumber::new_f32(from)));
        animation.setToValue(Some(&NSNumber::new_f32(to)));
    }
    animation.setDuration(REVEAL_MOTION);
    layer.setOpacity(to);
    layer.addAnimation_forKey(&animation, Some(&NSString::from_str("reveal")));
}

fn decoration_fade(layer: &CALayer, shadow: bool, to: f32, duration: f64) {
    let displayed = unsafe { layer.presentationLayer() };
    let from = if shadow {
        displayed.as_deref().unwrap_or(layer).shadowOpacity()
    } else {
        displayed.as_deref().unwrap_or(layer).opacity()
    };
    let key = NSString::from_str(if shadow { "shadowOpacity" } else { "opacity" });
    let animation = CABasicAnimation::animationWithKeyPath(Some(&key));
    unsafe {
        animation.setFromValue(Some(&NSNumber::new_f32(from)));
        animation.setToValue(Some(&NSNumber::new_f32(to)));
    }
    animation.setDuration(duration);
    if shadow {
        layer.setShadowOpacity(to);
    } else {
        layer.setOpacity(to);
    }
    if duration > 0. && from != to {
        layer.addAnimation_forKey(&animation, Some(&key));
    } else {
        layer.removeAnimationForKey(&key);
    }
}

fn place_workspace_label(label: &CALayer, target: CGPoint, motion: Option<&Motion>) {
    let key = NSString::from_str("position");
    let start = motion.filter(|_| !label.isHidden()).and_then(|motion| {
        let presented = unsafe { label.presentationLayer() };
        let source = presented.as_deref().unwrap_or(label);
        (source.opacity() > 0.).then(|| (motion, source.position()))
    });
    label.setPosition(target);
    if let Some((motion, from)) = start {
        let animation = CABasicAnimation::animationWithKeyPath(Some(&key));
        unsafe {
            animation.setFromValue(Some(&NSValue::valueWithPoint(from)));
            animation.setToValue(Some(&NSValue::valueWithPoint(target)));
        }
        animation.setDuration(motion.duration);
        animation.setTimingFunction(Some(&motion.curve.timing_function()));
        label.addAnimation_forKey(&animation, Some(&key));
    } else {
        // A label newly entering the viewport has no visible starting position.
        label.removeAnimationForKey(&key);
    }
}

fn set_text(l: &CATextLayer, text: &str) {
    let text = CFString::from_str(text);
    unsafe {
        l.setString(Some(&*(text.as_ref() as *const AnyObject)));
    }
}
fn text(
    parent: &CALayer,
    value: &str,
    frame: CGRect,
    scale: f64,
    size: f64,
) -> Retained<CATextLayer> {
    let l = CATextLayer::layer();
    l.setFrame(frame);
    l.setContentsScale(scale);
    let font = NSFont::systemFontOfSize(size);
    unsafe {
        l.setFont(Some(&*(Retained::as_ptr(&font) as *const CFType)));
        l.setTruncationMode(objc2_quartz_core::kCATruncationEnd);
    }
    l.setFontSize(size);
    l.setForegroundColor(Some(&color(1., 1., 1., 0.9)));
    set_text(&l, value);
    parent.addSublayer(&l);
    l
}
fn pill(frame: CGRect, scale: f64, radius: f64) -> Retained<CALayer> {
    let l = layer(frame, scale);
    l.setCornerRadius(radius);
    l.setMasksToBounds(true);
    if let Some(blur) = cgs::compositor::backdrop_blur(16.) {
        blur.setFrame(l.bounds());
        blur.setAutoresizingMask(
            objc2_quartz_core::CAAutoresizingMask::LayerWidthSizable
                | objc2_quartz_core::CAAutoresizingMask::LayerHeightSizable,
        );
        l.addSublayer(&blur);
    }
    let tint = layer(l.bounds(), scale);
    tint.setAutoresizingMask(
        objc2_quartz_core::CAAutoresizingMask::LayerWidthSizable
            | objc2_quartz_core::CAAutoresizingMask::LayerHeightSizable,
    );
    tint.setBackgroundColor(Some(&color(0.12, 0.13, 0.14, 0.72)));
    l.addSublayer(&tint);
    l.setBorderWidth(0.5);
    l.setBorderColor(Some(&color(1., 1., 1., 0.15)));
    l
}
fn symbol(parent: &CALayer, name: &str, x: f64, scale: f64) {
    let config = objc2_app_kit::NSImageSymbolConfiguration::configurationWithHierarchicalColor(
        &NSColor::colorWithWhite_alpha(0.85, 0.7),
    );
    if let Some(image) =
        cgs::image::Symbol::header(name).and_then(|i| i.imageWithSymbolConfiguration(&config))
        && let Some(cg) =
            unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }
    {
        let l = layer(rect(x, 11., 13., 13.), scale);
        image_contents(&l, &cg);
        parent.addSublayer(&l);
    }
}
fn image_contents(l: &CALayer, image: &CGImage) {
    unsafe {
        l.setContents(Some(&*(image as *const CGImage as *const AnyObject)));
    }
}
fn app_icon(pid: i32) -> Option<Retained<CGImage>> {
    let image = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?.icon()?;
    unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }
}

fn window_badge(
    name: &str,
    icon: Option<&CGImage>,
    scale: f64,
) -> (
    Retained<CALayer>,
    Retained<CATextLayer>,
    Retained<CALayer>,
    Retained<CALayer>,
    f64,
) {
    let width = (name.chars().count() as f64 * 7.5 + 42.).clamp(64., 240.);
    let badge = pill(rect(0., 0., width, 28.), scale, 14.);
    badge.setAnchorPoint(CGPoint::ZERO);
    badge.setZPosition(2.);
    let first = layer(rect(7., 6., 16., 16.), scale);
    if let Some(icon) = icon {
        image_contents(&first, icon);
    }
    badge.addSublayer(&first);
    let second = layer(rect(21., 6., 16., 16.), scale);
    second.setHidden(true);
    badge.addSublayer(&second);
    let title = text(&badge, name, rect(30., 5., width - 36., 20.), scale, 14.);
    (badge, title, first, second, width)
}

fn same_workspace_scene(
    a: &RuntimeWorkspaceData,
    b: &RuntimeWorkspaceData,
    shared: bool,
    space: Option<crate::sys::screen::SpaceId>,
) -> bool {
    a.workspace_id == b.workspace_id
        && a.index == b.index
        && a.name == b.name
        && a.space == b.space
        && a.display_frame == b.display_frame
        && a.layout_mode == b.layout_mode
        && a.floating == b.floating
        && a.display_uuid == b.display_uuid
        && a.focused_window == b.focused_window
        && a.is_active == (b.is_active && (!shared || Some(b.space) == space))
        && a.windows.len() == b.windows.len()
        && a.windows.iter().zip(&b.windows).all(|(a, b)| {
            a.id == b.id
                && a.info.sys_id == b.info.sys_id
                && a.app_name == b.app_name
                && window_name(a) == window_name(b)
                && a.is_floating == b.is_floating
                && a.reason == b.reason
                && a.layout_position == b.layout_position
                && a.layout_frame.unwrap_or(a.info.frame) == b.layout_frame.unwrap_or(b.info.frame)
                && a.info.is_minimized == b.info.is_minimized
        })
}

/// A preview on its way between the grid and the desktop. The same cubic drives the Core
/// Animation layer, so picking agrees with what is drawn at any moment.
#[derive(Clone, Copy)]
struct Flight {
    from: CGRect,
    to: CGRect,
    start: Instant,
    duration: f64,
    curve: MotionCurve,
}
impl Flight {
    /// The frame drawn now, or None once it has landed.
    fn sample(&self, now: Instant) -> Option<CGRect> {
        let t = now.saturating_duration_since(self.start).as_secs_f64() / self.duration;
        (t < 1.).then(|| {
            let progress = self.curve.at(t);
            let mix = |a: f64, b: f64| a + (b - a) * progress;
            rect(
                mix(self.from.origin.x, self.to.origin.x),
                mix(self.from.origin.y, self.to.origin.y),
                mix(self.from.size.width, self.to.size.width),
                mix(self.from.size.height, self.to.size.height),
            )
        })
    }
}

/// Icon and title shown while a window has no picture.
struct Card {
    root: Retained<CALayer>,
    icon: Retained<CALayer>,
    title: Retained<CATextLayer>,
}
impl Card {
    fn new(window: &RuntimeWindowData, icon: Option<&CGImage>) -> Self {
        let root = layer(CGRect::ZERO, 1.);
        let image = layer(CGRect::ZERO, 1.);
        if let Some(icon) = icon {
            image_contents(&image, icon);
        }
        root.addSublayer(&image);
        // The camera shrinks the card, so point resolution is already sharper than needed.
        let title = text(&root, &window_caption(window), CGRect::ZERO, 1., 14.);
        crate::sys::core_animation::center_text(&title);
        Self { root, icon: image, title }
    }

    fn set_size(&self, size: CGSize) {
        let icon = size.width.min(size.height) * 0.4;
        let font = (size.height * 0.09).min(size.width * 0.07).max(1.);
        self.root.setFrame(CGRect::new(CGPoint::ZERO, size));
        self.icon.setFrame(rect(
            (size.width - icon) / 2.,
            size.height * 0.45 - icon / 2.,
            icon,
            icon,
        ));
        self.title.setFontSize(font);
        self.title.setFrame(rect(
            size.width * 0.05,
            size.height * 0.45 + icon * 0.6,
            size.width * 0.9,
            font * 1.4,
        ));
    }
}

/// The window's title, or its app's name.
fn window_name(window: &RuntimeWindowData) -> &str {
    let title = window.info.title.trim();
    if title.is_empty() {
        window.app_name.as_deref().unwrap_or("Window")
    } else {
        title
    }
}

/// The name a card shows without a picture. A recognized installer says so, as a Finder
/// folder of the same name would look alike.
fn window_caption(window: &RuntimeWindowData) -> String {
    let name = window_name(window);
    match window.reason {
        PlacementReason::Evidence(AutomaticFloat::Installer) => format!("{name} · app installer"),
        _ => name.to_owned(),
    }
}

struct SceneWindow {
    data: RuntimeWindowData,
    workspace: crate::model::VirtualWorkspaceId,
    workspace_index: usize,
    /// The preview's place in the grid: drawing, picking, selection and drop targets.
    world: CGRect,
    /// The unparked frame in native coordinates: opening, closing and moves.
    desktop: CGRect,
    /// World frame drawn instead of the grid place while on, or bound for, the desktop.
    placed: Option<CGRect>,
    flight: Option<Flight>,
    // Decorations share the camera but stay sharp and understated at small scales.
    shadow: Retained<CALayer>,
    preview: cgs::compositor::preview::PreviewLayer,
    preview_frame: Option<(u32, i32, Instant)>,
    card: Option<Card>,
    icon_image: Option<Retained<CGImage>>,
}
impl SceneWindow {
    fn new(
        data: RuntimeWindowData,
        ws: &RuntimeWorkspaceData,
        world: CGRect,
        desktop: CGRect,
        root: &CALayer,
        scale: f64,
    ) -> Self {
        let shadow = layer(CGRect::ZERO, scale);
        shadow.setCornerRadius(10.);
        shadow.setBackgroundColor(Some(&color(0.10, 0.105, 0.115, 1.)));
        shadow.setShadowColor(Some(&color(0., 0., 0., 1.)));
        shadow.setShadowOpacity(0.28);
        shadow.setShadowRadius(18.);
        shadow.setShadowOffset(CGSize::new(0., 10.));
        shadow.setZPosition(0.5);
        root.addSublayer(&shadow);
        let icon_image = app_icon(data.id.pid);
        let card = Card::new(&data, icon_image.as_deref());
        shadow.addSublayer(&card.root);
        let preview = cgs::compositor::preview::PreviewLayer::new();
        preview.layer().setMasksToBounds(true);
        preview.layer().setCornerRadius(10.);
        shadow.addSublayer(preview.layer());
        Self {
            data,
            workspace: ws.workspace_id,
            workspace_index: ws.index,
            world,
            desktop,
            placed: None,
            flight: None,
            shadow,
            preview,
            preview_frame: None,
            card: Some(card),
            icon_image,
        }
    }

    /// The window the compositor can capture; one without a native id shows its card.
    fn source(&self) -> Option<(u32, i32)> {
        self.data.info.sys_id.map(|id| (id.as_u32(), self.data.id.pid))
    }

    fn set_frame(&mut self, frame: &cgs::compositor::preview::PreviewSurfaceFrame) -> bool {
        let identity = (frame.window_id(), frame.process_id());
        if self.preview_frame.is_some_and(|(id, pid, received)| {
            (id, pid) == identity && received > frame.received_at()
        }) {
            return false;
        }
        let changed = self.preview.set_surface_frame(frame);
        if changed {
            self.preview_frame = Some((identity.0, identity.1, frame.received_at()));
            if let Some(card) = self.card.take() {
                card.root.removeFromSuperlayer();
            }
        }
        changed
    }

    fn detach(&self) { self.shadow.removeFromSuperlayer(); }

    fn set_data(&mut self, data: RuntimeWindowData) {
        if let Some(card) = &self.card
            && window_caption(&self.data) != window_caption(&data)
        {
            set_text(&card.title, &window_caption(&data));
        }
        self.data = data;
    }

    /// The world frame drawn at `now`, on the way or settled.
    fn shown(&self, now: Instant) -> CGRect {
        self.flight
            .and_then(|flight| flight.sample(now))
            .unwrap_or_else(|| self.placed.unwrap_or(self.world))
    }

    /// Everything the preview covers until it lands, for culling.
    fn extent(&self) -> CGRect {
        let settled = self.placed.unwrap_or(self.world);
        self.flight.map_or(settled, |flight| union(flight.from, settled))
    }

    /// Show the preview at `to`, or in the grid for None, at once or over a camera motion.
    fn place(&mut self, to: Option<CGRect>, motion: Option<(Instant, f64, MotionCurve)>) {
        let from = self.shown(motion.map_or_else(Instant::now, |(start, _, _)| start));
        let key = NSString::from_str(PLACEMENT);
        self.placed = to;
        let target = to.unwrap_or(self.world);
        self.shadow.removeAnimationForKey(&key);
        self.flight = motion.filter(|_| from != target).map(|(start, duration, curve)| Flight {
            from,
            to: target,
            start,
            duration: duration.max(0.001),
            curve,
        });
        self.apply_geometry();
        let Some(flight) = self.flight else {
            return;
        };
        let animation =
            CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("transform")));
        crate::sys::core_animation::animate_transform(
            &animation,
            exit_transform(self.world, from),
            exit_transform(self.world, target),
        );
        animation.setDuration(flight.duration);
        animation.setTimingFunction(Some(&flight.curve.timing_function()));
        self.shadow.addAnimation_forKey(&animation, Some(&key));
    }

    /// Adopt a new grid place. A preview whose place changed lands there directly.
    fn set_world(&mut self, world: CGRect) {
        if self.world != world {
            self.world = world;
            self.flight = None;
            self.shadow.removeAnimationForKey(&NSString::from_str(PLACEMENT));
        }
    }

    fn apply_geometry(&self) {
        let bounds = CGRect::new(CGPoint::ZERO, self.world.size);
        if self.preview.layer().bounds() != bounds {
            let path = unsafe { CGPath::with_rounded_rect(bounds, 10., 10., std::ptr::null()) };
            self.shadow.setShadowPath(Some(&path));
            self.preview.layer().setFrame(bounds);
            if let Some(card) = &self.card {
                card.set_size(self.world.size);
            }
        }
        // A layer's frame is undefined under a transform, so set what it is made of.
        self.shadow.setBounds(bounds);
        self.shadow.setPosition(self.world.mid());
        self.shadow
            .setTransform(exit_transform(self.world, self.placed.unwrap_or(self.world)));
    }
}

/// The window's unparked native frame. A scrolling strip is laid out without its scroll
/// position, so the focused window, which is never parked, gives the offset to the screen.
fn desktop_frame(ws: &RuntimeWorkspaceData, window: &RuntimeWindowData) -> CGRect {
    let Some(strip) = window.layout_frame else {
        return window.info.frame;
    };
    let offset = ws
        .windows
        .iter()
        .find(|w| Some(w.id) == ws.focused_window)
        .and_then(|w| {
            let strip = w.layout_frame?;
            Some(CGPoint::new(
                w.info.frame.origin.x - strip.origin.x,
                w.info.frame.origin.y - strip.origin.y,
            ))
        })
        .unwrap_or(CGPoint::ZERO);
    CGRect::new(
        CGPoint::new(strip.origin.x + offset.x, strip.origin.y + offset.y),
        strip.size,
    )
}

struct WorkspaceRegion {
    id: crate::model::VirtualWorkspaceId,
    /// The strip of the scene that belongs to this workspace.
    band: CGRect,
    /// Its previews together, or the placeholder while it has none.
    bounds: CGRect,
    placeholder: Retained<CALayer>,
    label: Retained<CALayer>,
    title: Retained<CATextLayer>,
    caption: String,
    icon: Retained<CALayer>,
    extra_icon: Retained<CALayer>,
    drops: crate::actor::drag::DragScene,
}
impl WorkspaceRegion {
    fn new(ws: &RuntimeWorkspaceData, root: &CALayer, pictures: &CALayer, scale: f64) -> Self {
        let (label, title, icon, extra_icon, _) = window_badge("", None, scale);
        label.setOpacity(0.);
        label.setHidden(true);
        root.addSublayer(&label);
        let placeholder = layer(CGRect::ZERO, scale);
        placeholder.setBackgroundColor(Some(&color(1., 1., 1., 0.05)));
        placeholder.setBorderColor(Some(&color(1., 1., 1., 0.25)));
        placeholder.setCornerRadius(10.);
        placeholder.setHidden(true);
        pictures.addSublayer(&placeholder);
        Self {
            id: ws.workspace_id,
            band: CGRect::ZERO,
            bounds: CGRect::ZERO,
            placeholder,
            label,
            title,
            caption: String::new(),
            icon,
            extra_icon,
            drops: Default::default(),
        }
    }

    fn detach(&self) {
        self.label.removeFromSuperlayer();
        self.placeholder.removeFromSuperlayer();
    }

    fn update(&mut self, ws: &RuntimeWorkspaceData, windows: &[SceneWindow], display: CGSize) {
        let members = windows.iter().filter(|w| w.workspace == self.id);
        let content = members.clone().map(|w| w.world).reduce(union);
        self.placeholder.setHidden(content.is_some());
        self.bounds = content.unwrap_or_else(|| preview_grid::placeholder(self.band, display));
        self.placeholder.setFrame(self.bounds);
        let count = members.clone().count();
        let first = members.clone().min_by(|a, b| {
            a.world
                .origin
                .y
                .total_cmp(&b.world.origin.y)
                .then(a.world.origin.x.total_cmp(&b.world.origin.x))
        });
        let second = first.and_then(|first| members.clone().find(|w| w.data.id != first.data.id));
        for (layer, window) in [(&self.icon, first), (&self.extra_icon, second)] {
            let image = window.and_then(|w| w.icon_image.as_deref());
            layer.setHidden(image.is_none());
            if let Some(image) = image {
                image_contents(layer, image);
            } else {
                unsafe {
                    layer.setContents(None);
                }
            }
        }
        let detail = match count {
            0 => "Empty".into(),
            1 => first.and_then(|w| w.data.app_name.clone()).unwrap_or_else(|| "Window".into()),
            n => format!("{n} windows"),
        };
        let caption = format!("{} · {detail}", ws.name);
        let leading = if count == 0 {
            10.
        } else if count == 1 {
            30.
        } else {
            44.
        };
        if caption == self.caption {
            return;
        }
        let width = (caption.chars().count() as f64 * 7.5 + leading + 12.).clamp(64., 240.);
        self.label.setBounds(rect(0., 0., width, 28.));
        self.title.setFrame(rect(leading, 5., width - leading - 6., 20.));
        set_text(&self.title, &caption);
        self.caption = caption;
    }
}

type PictureSizes = std::collections::HashMap<(WindowServerId, i32), CGSize>;

/// A floating window can be parked at a different size from its predicted desktop frame.
/// Read its size once per display snapshot. Its parked origin never belongs in the scene.
fn floating_picture_sizes<'a>(
    workspaces: impl Iterator<Item = &'a RuntimeWorkspaceData>,
    read: impl FnOnce(&[WindowServerId]) -> Vec<WindowServerInfo>,
) -> PictureSizes {
    let ids: Vec<_> = workspaces
        .flat_map(|ws| ws.windows.iter().filter(move |w| ws.floating || w.is_floating))
        .filter(|w| !w.info.is_minimized)
        .filter_map(|w| w.info.sys_id)
        .collect();
    if ids.is_empty() {
        return PictureSizes::default();
    }
    read(&ids)
        .into_iter()
        .filter_map(|w| {
            let size = w.frame.size;
            let valid = |n: f64| n.is_finite() && n > 0.;
            (valid(size.width) && valid(size.height)).then_some(((w.id, w.pid), size))
        })
        .collect()
}

struct DisplayOverview {
    info: ScreenInfo,
    bounds: CGRect,
    safe_top: f64,
    scale: f64,
    /// World height above each workspace that its label may use.
    header: f64,
    regions: Vec<WorkspaceRegion>,
    picture_sizes: PictureSizes,
    workspaces: Vec<RuntimeWorkspaceData>,
    selection: Selection,
    windows: Vec<SceneWindow>,
    camera: Camera,
    /// Fits every workspace; each opening starts here.
    home: Camera,
    /// The view an interrupted closing returns to.
    resume: Camera,
    motion: Option<Motion>,
    background: PreviewLayer,
    root: Retained<CALayer>,
    pictures: Retained<CALayer>,
    focus_ring: Retained<CALayer>,
    controls: Retained<CALayer>,
    active: bool,
    percentage: Retained<CATextLayer>,
    help: Retained<CATextLayer>,
    help_index: Option<usize>,
    last_percentage: i32,
    captures: Option<cgs::compositor::preview::PreviewCaptureSession>,
    clock: Option<crate::sys::display_link::DisplayLink>,
    camera_input: Instant,
    sources: Vec<cgs::compositor::preview::PreviewSource>,
    policy_dirty: bool,
    capture_dirty: Arc<AtomicBool>,
    capture_pixels: usize,
    refresh_rate: f32,
    decoration_duration: f64,
    wake: Option<crate::actor::mission_control::Sender>,
    dragged: Option<WindowId>,
    applied: Option<(Camera, f32)>,
    host: Option<Host>,
}

/// The native window a scene is drawn in.
struct Host {
    // CAContext must detach before its CGS window is released.
    _surface: WindowSurface,
    window: CgsWindow,
}
impl Host {
    fn new(bounds: CGRect, scale: f64, root: &CALayer) -> Option<Self> {
        let window = CgsWindow::new_compositor(bounds, 0.).ok()?;
        window.set_resolution(scale).ok()?;
        // Cover both the menu bar and its status items while the overview is visible.
        window
            .set_level(CGWindowLevelForKey(CGWindowLevelKey::StatusWindowLevelKey) + 1)
            .ok()?;
        window.disable_shadow();
        let surface = WindowSurface::new_scaled(window.id(), root.bounds(), root, scale).ok()?;
        Some(Self { _surface: surface, window })
    }
}

impl DisplayOverview {
    fn new(
        info: ScreenInfo,
        workspaces: Vec<RuntimeWorkspaceData>,
        mtm: MainThreadMarker,
        wallpaper: Option<&DesktopSurfaceFrame>,
    ) -> Option<Self> {
        let screen =
            NSScreen::screens(mtm).iter().find(|s| s.get_number().ok() == Some(info.id))?;
        let bounds = CGDisplayBounds(info.id.as_u32());
        let safe_top = screen.safeAreaInsets().top;
        let scale = screen.backingScaleFactor();
        let frame = CGRect::new(CGPoint::ZERO, bounds.size);
        let mut background = PreviewLayer::with_layer(layer(frame, scale));
        if let Some(image) = wallpaper {
            set_desktop_snapshot(&mut background, image);
        } else if let Some(url) = NSWorkspace::sharedWorkspace().desktopImageURLForScreen(&screen)
            && let Some(image) = NSImage::initWithContentsOfURL(NSImage::alloc(), &url)
            && let Some(image) = unsafe {
                image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None)
            }
        {
            image_contents(background.layer(), &image);
            unsafe {
                background
                    .layer()
                    .setContentsGravity(objc2_quartz_core::kCAGravityResizeAspectFill);
            }
        } else {
            // No usable image file; retain a neutral background if snapshot capture also fails.
            background
                .layer()
                .setBackgroundColor(Some(&NSColor::windowBackgroundColor().CGColor()));
        }
        let mut d = Self::scene(info, bounds, scale, workspaces, background);
        d.safe_top = safe_top;
        d.refresh_rate = screen.maximumFramesPerSecond().max(1) as f32;
        let host = Host::new(bounds, scale, &d.root)?;
        host.window.order_above(None).ok()?;
        d.host = Some(host);
        Some(d)
    }

    /// Everything the overview draws and answers for one display, without a native window.
    fn scene(
        info: ScreenInfo,
        bounds: CGRect,
        scale: f64,
        workspaces: Vec<RuntimeWorkspaceData>,
        background: PreviewLayer,
    ) -> Self {
        let root = layer(CGRect::new(CGPoint::ZERO, bounds.size), scale);
        root.setGeometryFlipped(true);
        root.setMasksToBounds(true);
        background.layer().setOpacity(0.);
        root.addSublayer(background.layer());
        let pictures = layer(CGRect::ZERO, scale);
        pictures.setZPosition(0.5);
        pictures.setAnchorPoint(CGPoint::ZERO);
        root.addSublayer(&pictures);
        let focus_ring = layer(CGRect::ZERO, scale);
        focus_ring.setZPosition(2.);
        focus_ring.setBorderWidth(2.5);
        focus_ring.setBorderColor(Some(&NSColor::controlAccentColor().CGColor()));
        focus_ring.setHidden(true);
        pictures.addSublayer(&focus_ring);
        // Toolbar and help stay in the bottom margin that a fitted scene leaves free.
        let controls = pill(rect(18., bounds.size.height - 57., 270., 35.), scale, 17.5);

        controls.setBorderWidth(0.5);
        controls.setBorderColor(Some(&color(1., 1., 1., 0.15)));
        controls.setZPosition(3.);
        controls.setOpacity(0.);
        controls.setHidden(true);
        root.addSublayer(&controls);
        symbol(&controls, "minus", 12., scale);
        let percentage = text(&controls, "34%", rect(42., 9., 40., 18.), scale, 13.);
        symbol(&controls, "plus", 88., scale);
        symbol(&controls, "arrow.up.left.and.arrow.down.right", 134., scale);
        symbol(&controls, "square.grid.2x2", 169., scale);
        // The final two compact glyphs focus the selected window / return to desktop.
        symbol(&controls, "rectangle.topthird.inset.filled", 211., scale);
        symbol(&controls, "macwindow", 242., scale);
        let help = text(
            &root,
            "",
            rect(18., bounds.size.height - 82., 620., 20.),
            scale,
            11.,
        );
        help.setZPosition(3.);
        help.setShadowOpacity(0.8);
        help.setShadowRadius(3.);
        help.setShadowOffset(CGSize::ZERO);
        help.setHidden(true);
        let camera = Camera {
            position: CGPoint::ZERO,
            zoom: 1.,
        };
        let origin_workspace = workspaces.iter().position(|w| w.is_active).unwrap_or(0);
        let selection = Selection {
            workspace: workspaces[origin_workspace].index,
            window: workspaces[origin_workspace].focused_window,
        };
        let mut d = Self {
            info,
            bounds,
            safe_top: 0.,
            scale,
            header: 0.,
            regions: Vec::new(),
            picture_sizes: floating_picture_sizes(workspaces.iter(), get_windows),
            workspaces,
            selection,
            windows: Vec::new(),
            camera,
            home: camera,
            resume: camera,
            motion: None,
            background,
            root,
            pictures,
            focus_ring,
            controls,
            active: false,
            percentage,
            help,
            help_index: None,
            last_percentage: 34,
            captures: None,
            clock: None,
            camera_input: Instant::now(),
            sources: Vec::new(),
            policy_dirty: true,
            capture_dirty: Arc::new(AtomicBool::new(true)),
            capture_pixels: CAPTURE_PIXELS,
            refresh_rate: 60.,
            decoration_duration: 0.,
            wake: None,
            dragged: None,
            applied: None,
            host: None,
        };
        d.reconcile();
        d.show_desktop();
        d
    }

    fn workspace(&self, index: usize) -> Option<&RuntimeWorkspaceData> {
        self.workspaces.iter().find(|ws| ws.index == index)
    }

    fn active_workspace(&self) -> Option<crate::model::VirtualWorkspaceId> {
        self.workspaces.iter().find(|ws| ws.is_active).map(|ws| ws.workspace_id)
    }

    fn region(&self, id: crate::model::VirtualWorkspaceId) -> Option<&WorkspaceRegion> {
        self.regions.iter().find(|r| r.id == id)
    }

    fn picture_size(&self, window: &RuntimeWindowData, desktop: CGRect) -> CGSize {
        window
            .info
            .sys_id
            .and_then(|id| self.picture_sizes.get(&(id, window.id.pid)).copied())
            .unwrap_or(desktop.size)
    }

    /// Lay the scene out again: workspaces in order, every window in its own grid cell.
    fn reconcile(&mut self) {
        self.regions.retain(|r| {
            let keep = self.workspaces.iter().any(|ws| ws.workspace_id == r.id);
            if !keep {
                r.detach();
            }
            keep
        });
        let display = self.bounds.size;
        let bands = preview_grid::bands(self.workspaces.len(), display, display);
        self.header = bands.header;
        let previous_order: Vec<_> =
            self.windows.iter().map(|w| (w.data.id, w.data.info.sys_id)).collect();
        let mut old = std::mem::take(&mut self.windows);
        for (ws, &band) in self.workspaces.iter().zip(&bands.frames) {
            if !self.regions.iter().any(|r| r.id == ws.workspace_id) {
                self.regions
                    .push(WorkspaceRegion::new(ws, &self.root, &self.pictures, self.scale));
            }
            for region in self.regions.iter_mut().filter(|r| r.id == ws.workspace_id) {
                region.band = band;
            }
            // Membership is the reactor's decision. Only a minimized window has no
            // picture and no place to fly to, and the lifecycle keeps those apart.
            let shown: Vec<_> = ws.windows.iter().filter(|w| !w.info.is_minimized).collect();
            let frames: Vec<_> = shown.iter().map(|w| desktop_frame(ws, w)).collect();
            let sizes: Vec<_> = shown
                .iter()
                .zip(&frames)
                .map(|(window, frame)| self.picture_size(window, *frame))
                .collect();
            let mut places = preview_grid::previews(band, display, &sizes);
            if ws.floating {
                preview_grid::align_floating_pair(&mut places);
            }
            for ((data, desktop), world) in shown.into_iter().zip(frames).zip(places) {
                if let Some(i) = old.iter().position(|w| w.data.id == data.id) {
                    let mut w = old.remove(i);
                    w.set_world(world);
                    w.desktop = desktop;
                    w.set_data(data.clone());
                    w.workspace = ws.workspace_id;
                    w.workspace_index = ws.index;
                    self.windows.push(w);
                } else {
                    self.windows.push(SceneWindow::new(
                        data.clone(),
                        ws,
                        world,
                        desktop,
                        &self.root,
                        self.scale,
                    ));
                }
            }
        }
        for w in old {
            w.detach();
        }
        let inventory_changed = previous_order.len() != self.windows.len()
            || self
                .windows
                .iter()
                .any(|w| !previous_order.contains(&(w.data.id, w.data.info.sys_id)));
        if inventory_changed {
            let order = crate::sys::window_server::stacking_order();
            self.windows.sort_by_key(|w| {
                std::cmp::Reverse(
                    order
                        .iter()
                        .position(|id| Some(*id) == w.data.info.sys_id)
                        .unwrap_or(usize::MAX),
                )
            });
        } else {
            self.windows
                .sort_by_key(|w| previous_order.iter().position(|(id, _)| *id == w.data.id));
        }
        for w in &self.windows {
            self.pictures.addSublayer(&w.shadow);
        }
        for region in &mut self.regions {
            if let Some(ws) = self.workspaces.iter().find(|ws| ws.workspace_id == region.id) {
                region.update(ws, &self.windows, display);
                region.drops.targets.clear();
                region.drops.targets.extend(
                    self.windows
                        .iter()
                        .filter(|w| w.workspace == region.id && !w.data.is_floating)
                        .map(|w| crate::actor::drag::DragSceneTarget {
                            window: w.data.id,
                            space: ws.space,
                            frame: w.world,
                        }),
                );
            }
        }
        self.home = self.fit(None);
        self.update_stacking(self.selection.window);
        self.invalidate_scene();
    }

    /// The world point that lies at the display's corner while `workspace` fills it. Each
    /// workspace opens out from its own band, so no other band shows at full size.
    fn desktop_origin(&self, workspace: Option<crate::model::VirtualWorkspaceId>) -> CGPoint {
        let size = self.bounds.size;
        let center = workspace.and_then(|id| self.region(id)).map_or_else(
            || {
                // The active workspace is empty and not listed: the desktop shows no
                // preview, so start below the whole scene.
                let bands = self.regions.iter().map(|r| r.band).reduce(union).unwrap_or_default();
                CGPoint::new(bands.mid().x, bands.max().y + self.header + size.height)
            },
            |region| region.band.mid(),
        );
        CGPoint::new(center.x - size.width / 2., center.y - size.height / 2.)
    }

    fn distance_to_band(&self, ws: &RuntimeWorkspaceData, world: CGPoint) -> f64 {
        self.region(ws.workspace_id).map_or(f64::MAX, |region| {
            let band = region.band;
            (band.min().y - world.y).max(world.y - band.max().y).max(0.)
        })
    }

    fn desktop_camera(&self, workspace: Option<crate::model::VirtualWorkspaceId>) -> Camera {
        Camera {
            zoom: 1.,
            position: self.desktop_origin(workspace),
        }
    }

    /// A native frame in the scene, with `origin` at the display's corner.
    fn on_desktop(&self, origin: CGPoint, native: CGRect) -> CGRect {
        let local = self.local(native.origin);
        CGRect::new(CGPoint::new(origin.x + local.x, origin.y + local.y), native.size)
    }

    /// Send the windows of `workspace` to their desktop frames and the others to the grid.
    /// `frames` holds destinations the reactor has prepared; the rest use the last query.
    fn place_windows(
        &mut self,
        workspace: Option<crate::model::VirtualWorkspaceId>,
        frames: &[(WindowId, CGRect)],
        motion: Option<(Instant, f64, MotionCurve)>,
    ) {
        let origin = self.desktop_origin(workspace);
        let places: Vec<_> = self
            .windows
            .iter()
            .map(|w| {
                (Some(w.workspace) == workspace).then(|| {
                    let native = frames
                        .iter()
                        .find(|(id, _)| *id == w.data.id)
                        .map_or(w.desktop, |(_, frame)| *frame);
                    self.on_desktop(origin, native)
                })
            })
            .collect();
        for (w, place) in self.windows.iter_mut().zip(places) {
            if w.placed != place || motion.is_none() {
                w.place(place, motion);
            }
        }
    }

    /// Match the real desktop exactly, ready to open from it.
    fn show_desktop(&mut self) {
        let active = self.active_workspace();
        self.motion = None;
        self.camera = self.desktop_camera(active);
        self.place_windows(active, &[], None);
        self.invalidate_scene();
    }

    /// Show every preview in the grid, at once or over the camera's own motion.
    fn show_grid(&mut self, motion: Option<(Instant, f64, MotionCurve)>) {
        self.place_windows(None, &[], motion);
        self.invalidate_scene();
    }

    /// Where the camera is, or is heading.
    fn settled_camera(&self) -> Camera {
        self.motion.as_ref().map_or(self.camera, |motion| motion.to)
    }

    /// Move the camera only when `target` is out of view, so browsing a fitted scene is still.
    fn reveal(&mut self, target: CGRect, duration: f64) {
        let mut camera = self.settled_camera();
        let viewport = CGRect::new(CGPoint::ZERO, self.bounds.size);
        if contains(viewport, camera.project(target.mid())) {
            return;
        }
        camera.position = CGPoint::new(
            target.mid().x - self.bounds.size.width / (2. * camera.zoom),
            target.mid().y - self.bounds.size.height / (2. * camera.zoom),
        );
        self.sample(Instant::now());
        self.animate(camera, duration);
    }

    /// A workspace together with the window that Return would open in it.
    fn workspace_selection(&self, ws: &RuntimeWorkspaceData) -> Selection {
        let shown = |id: &WindowId| self.windows.iter().any(|w| w.data.id == *id);
        Selection {
            workspace: ws.index,
            window: ws
                .focused_window
                .filter(shown)
                .or_else(|| ws.windows.iter().map(|w| w.id).find(shown)),
        }
    }

    fn fit(&self, workspace: Option<&RuntimeWorkspaceData>) -> Camera {
        let frame = match workspace {
            Some(ws) => self.region(ws.workspace_id).map(|region| region.bounds),
            // Whole bands, so the view never depends on which windows are open.
            None => self
                .regions
                .iter()
                .map(|r| {
                    let band = r.band;
                    rect(
                        band.origin.x,
                        band.origin.y - self.header,
                        band.size.width,
                        band.size.height + self.header,
                    )
                })
                .reduce(union),
        };
        frame.map_or(self.camera, |frame| Camera::fit(frame, self.bounds.size))
    }

    /// Show the whole grid at once.
    fn show_fitted(&mut self) {
        self.camera = self.home;
        self.show_grid(None);
        self.background.layer().setOpacity(1.);
        self.apply_camera(1.);
    }

    fn invalidate_scene(&mut self) {
        self.applied = None;
        self.policy_dirty = true;
    }

    fn apply_camera(&mut self, decorations: f32) {
        let camera = self.motion.as_ref().map_or(self.camera, |motion| motion.to);
        if self.applied == Some((camera, decorations))
            && !self.policy_dirty
            && self.motion.as_ref().is_none_or(|motion| motion.submitted)
        {
            return;
        }
        let previous = self.applied.replace((camera, decorations));
        let zoom = camera.zoom;
        let geometry = previous.is_none();
        let zoom_changed = previous.is_none_or(|(camera, _)| camera.zoom != zoom);
        let opacity_changed = previous.is_none_or(|(_, opacity)| opacity != decorations);
        let key = NSString::from_str("camera");
        let submitting = self.motion.as_ref().is_some_and(|motion| !motion.submitted);
        if let Some(motion) = &mut self.motion {
            if !motion.submitted {
                motion.submitted = true;
                motion.start = Instant::now();
                // Both curves are cubic polynomials. Linear time control points
                // reproduce the camera math exactly without sampled keyframes.
                let animation =
                    CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("transform")));
                let from = unsafe { NSValue::valueWithCATransform3D(motion.from.transform()) };
                let to = unsafe { NSValue::valueWithCATransform3D(motion.to.transform()) };
                unsafe {
                    animation.setFromValue(Some(&from));
                    animation.setToValue(Some(&to));
                }
                animation.setTimingFunction(Some(&motion.curve.timing_function()));
                animation.setDuration(motion.duration);
                if animation.respondsToSelector(objc2::sel!(setPreferredFrameRateRange:)) {
                    animation.setPreferredFrameRateRange(objc2_quartz_core::CAFrameRateRange::new(
                        30_f32.min(self.refresh_rate),
                        self.refresh_rate,
                        self.refresh_rate,
                    ));
                }
                let completion = CameraCompletion::alloc()
                    .set_ivars((motion.completed.clone(), self.wake.clone()));
                let completion: Retained<CameraCompletion> =
                    unsafe { objc2::msg_send![super(completion), init] };
                animation.setDelegate(Some(ProtocolObject::from_ref(&*completion)));
                self.pictures.setPosition(CGPoint::ZERO);
                self.pictures.setTransform(motion.to.transform());
                self.pictures.addAnimation_forKey(&animation, Some(&key));
                if let Some(clock) = &self.clock {
                    clock.set_paused(true);
                }
            }
        } else {
            self.pictures.removeAnimationForKey(&key);
            self.pictures.setPosition(CGPoint::ZERO);
            self.pictures.setTransform(self.camera.transform());
        }
        // Once exit chrome has faded, the compositor needs no decoration,
        // percentage-text, culling, or geometry writes on subsequent ticks.
        if !geometry
            && !submitting
            && !opacity_changed
            && decorations == 0.
            && self.motion.is_some()
        {
            return;
        }
        // Many workspaces leave little room above each one; labels shrink to stay in it.
        let factor = (zoom / LABEL_ZOOM)
            .sqrt()
            .clamp(0.75, 1.1)
            .min((self.header * zoom / 40.).max(0.25));
        let viewport = CGRect::new(CGPoint::ZERO, self.bounds.size);
        for region in &self.regions {
            let bounds = region.bounds;
            region.placeholder.setBorderWidth(1.5 / zoom);
            let group = camera.frame(bounds);
            let visible =
                intersects(group, viewport) && group.max().y >= self.safe_top + 44. * factor;
            let was_visible = !region.label.isHidden() && region.label.opacity() > 0.;
            let hidden = !visible
                && (!was_visible
                    || self
                        .motion
                        .as_ref()
                        .is_none_or(|motion| !intersects(motion.from.frame(bounds), viewport)));
            if !hidden {
                let width = region.label.bounds().size.width * factor;
                let x =
                    group.origin.x.max(12.).min((self.bounds.size.width - width - 12.).max(12.));
                let y = (group.origin.y - 38. * factor).max(self.safe_top + 12.);
                let position = CGPoint::new(x, y);
                if submitting || !was_visible || self.motion.is_none() {
                    place_workspace_label(
                        &region.label,
                        position,
                        self.motion.as_ref().filter(|_| submitting),
                    );
                } else {
                    region.label.setPosition(position);
                }
                if zoom_changed || !was_visible {
                    region.label.setAffineTransform(CGAffineTransform {
                        a: factor,
                        b: 0.,
                        c: 0.,
                        d: factor,
                        tx: 0.,
                        ty: 0.,
                    });
                }
            }
            if region.label.isHidden() != hidden {
                region.label.setHidden(hidden);
            }
            if opacity_changed {
                for layer in [&region.label, &region.placeholder] {
                    decoration_fade(layer, false, decorations, self.decoration_duration);
                }
            }
        }
        for w in &self.windows {
            let extent = w.extent();
            let visible = intersects(camera.frame(extent), viewport)
                || self.motion.as_ref().is_some_and(|m| {
                    intersects(union(m.from.frame(extent), m.to.frame(extent)), viewport)
                });
            let hidden = !visible || self.dragged == Some(w.data.id);
            if w.shadow.isHidden() != hidden {
                w.shadow.setHidden(hidden);
            }
            if opacity_changed {
                w.shadow.setOpacity(if w.preview.has_frame() || decorations > 0. {
                    1.
                } else {
                    0.
                });
                decoration_fade(&w.shadow, true, 0.28 * decorations, self.decoration_duration);
            }
            if geometry {
                w.apply_geometry();
            }
        }
        self.update_focus_ring(decorations);
        let percent = (self.camera.zoom * 100.).round() as i32;
        if percent != self.last_percentage {
            set_text(&self.percentage, &format!("{percent}%"));
            self.last_percentage = percent;
        }
        if opacity_changed {
            decoration_fade(&self.controls, false, decorations, self.decoration_duration);
        }
    }

    fn update_focus_ring(&self, opacity: f32) {
        let selected = match self.selection.window {
            Some(id) => self
                .windows
                .iter()
                .find(|w| w.data.id == id && self.dragged != Some(id))
                .map(|w| w.world),
            // An empty workspace is a target of its own.
            None => self
                .workspace(self.selection.workspace)
                .and_then(|ws| self.region(ws.workspace_id))
                .map(|region| region.bounds),
        };
        self.focus_ring.setHidden(!self.active || selected.is_none());
        if let Some(frame) = selected {
            self.focus_ring.setFrame(frame);
            self.focus_ring.setBorderWidth(
                2.5 / self.applied.map_or(self.camera.zoom, |(camera, _)| camera.zoom),
            );
            self.focus_ring.setCornerRadius(10.);
        }
        if self.focus_ring.opacity() != opacity {
            decoration_fade(&self.focus_ring, false, opacity, self.decoration_duration);
        }
    }

    fn request_camera_frame(&mut self) {
        self.camera_input = Instant::now();
        if let Some(clock) = &self.clock {
            clock.set_paused(self.motion.as_ref().is_some_and(|motion| motion.submitted));
        }
    }

    fn animate(&mut self, to: Camera, duration: f64) {
        let now = Instant::now();
        let velocity = self.motion.as_ref().map(|motion| {
            let t =
                (now.duration_since(motion.start).as_secs_f64() / motion.duration).clamp(0., 1.);
            let derivative = match motion.curve {
                MotionCurve::Enter => 3. * (1. - t).powi(2),
                MotionCurve::Smooth => 6. * t * (1. - t),
                MotionCurve::Retarget(slope) => {
                    slope + 2. * (3. - 2. * slope) * t + 3. * (slope - 2.) * t * t
                }
            } / motion.duration;
            let a = motion.from.transform();
            let b = motion.to.transform();
            [
                (b.m11 - a.m11) * derivative,
                (b.m41 - a.m41) * derivative,
                (b.m42 - a.m42) * derivative,
            ]
        });
        self.sample(now);
        let curve = velocity.map_or(MotionCurve::Enter, |velocity| {
            let a = self.camera.transform();
            let b = to.transform();
            let delta = [b.m11 - a.m11, b.m41 - a.m41, b.m42 - a.m42];
            let distance = delta.iter().map(|v| v * v).sum::<f64>();
            let slope = if distance > 1e-9 {
                velocity.iter().zip(delta).map(|(v, d)| v * d).sum::<f64>() * duration / distance
            } else {
                0.
            };
            // A scalar transform animation cannot preserve sideways velocity.
            // Projection preserves forward speed; clamping prevents overshoot.
            MotionCurve::Retarget(slope.clamp(0., 3.))
        });
        self.pictures.removeAnimationForKey(&NSString::from_str("camera"));
        self.pictures.setTransform(self.camera.transform());
        self.motion = Some(Motion {
            from: self.camera,
            to,
            start: Instant::now(),
            duration: duration.max(0.001),
            curve,
            submitted: false,
            completed: Arc::new(AtomicBool::new(false)),
        });
        self.request_camera_frame();
    }

    fn sample(&mut self, now: Instant) {
        if let Some(motion) = &self.motion {
            let (camera, done) = motion.sample(now);
            self.camera = unsafe { self.pictures.presentationLayer() }
                .filter(|_| motion.submitted)
                .map(|layer| {
                    let t = layer.transform();
                    Camera {
                        zoom: t.m11,
                        position: CGPoint::new(-t.m41 / t.m11, -t.m42 / t.m11),
                    }
                })
                .unwrap_or(camera);
            if motion.completed.load(Ordering::Acquire)
                || (!motion.submitted && done)
                || now.duration_since(motion.start).as_secs_f64() >= motion.duration + 0.25
            {
                self.camera = motion.to;
                self.motion = None;
                self.decoration_duration = 0.;
                self.policy_dirty = true;
                self.request_camera_frame();
            }
        }
    }

    fn local(&self, p: CGPoint) -> CGPoint {
        CGPoint::new(p.x - self.bounds.origin.x, p.y - self.bounds.origin.y)
    }

    fn toolbar_item_at(&self, local: CGPoint) -> Option<usize> {
        let frame = self.controls.frame();
        if self.controls.isHidden() || !contains(frame, local) {
            return None;
        }
        let x = local.x - frame.origin.x;
        [36., 82., 112., 162., 204., 237., 270.].iter().position(|end| x < *end)
    }

    fn workspace_label_at(&self, local: CGPoint) -> Option<crate::model::VirtualWorkspaceId> {
        self.regions
            .iter()
            .find(|r| !r.label.isHidden() && contains(r.label.frame(), local))
            .map(|r| r.id)
    }

    /// Keep capture inventory stable while focus changes the visible stacking order.
    fn update_stacking(&mut self, selected: Option<WindowId>) {
        for w in &self.windows {
            let focused =
                self.workspaces.iter().find(|ws| ws.workspace_id == w.workspace).and_then(|ws| {
                    selected
                        .filter(|id| ws.windows.iter().any(|window| window.id == *id))
                        .or(ws.focused_window)
                });
            w.shadow.setZPosition(if w.data.is_floating {
                1.5
            } else if focused == Some(w.data.id) {
                1.
            } else {
                0.5
            });
        }
    }

    /// The preview drawn under the pointer, also while it is still on its way.
    fn hit(&self, p: CGPoint) -> Option<usize> {
        let world = self.camera.unproject(self.local(p));
        let now = Instant::now();
        self.windows
            .iter()
            .enumerate()
            .filter(|(_, w)| contains(w.shown(now), world))
            .max_by(|(_, a), (_, b)| a.shadow.zPosition().total_cmp(&b.shadow.zPosition()))
            .map(|(index, _)| index)
    }

    /// What a click at `p` is for, by identity, so a new layout cannot change its meaning.
    fn target_at(&self, p: CGPoint) -> Target {
        let local = self.local(p);
        if let Some(item) = self.toolbar_item_at(local) {
            Target::Toolbar(item)
        } else if let Some(id) = self.workspace_label_at(local) {
            Target::Label(id)
        } else if let Some(index) = self.hit(p) {
            Target::Window(self.windows[index].data.id)
        } else {
            let world = self.camera.unproject(local);
            let empty = |r: &&WorkspaceRegion| {
                !r.placeholder.isHidden() && contains(r.placeholder.frame(), world)
            };
            Target::Ground(self.regions.iter().find(empty).map(|r| r.id))
        }
    }

    /// Capture sizes that let the next opening start sharp: each window's largest size
    /// on screen between its desktop frame and its place in the grid.
    fn warm_preview_sizes(&self) -> impl Iterator<Item = WarmPreviewSize> + '_ {
        let active = self.active_workspace();
        let desktop = self.desktop_camera(active);
        let viewport = self.bounds.size;
        self.windows.iter().filter_map(move |w| {
            let (window_id, process_id) = w.source()?;
            let size = self.picture_size(&w.data, w.desktop);
            let start = desktop.frame(if Some(w.workspace) == active {
                self.on_desktop(desktop.position, w.desktop)
            } else {
                w.world
            });
            let end = self.home.frame(w.world);
            // CA interpolates the projected edges. Intersect the four intervals
            // in which a window overlaps the viewport to find its peak on-screen size.
            let edges = |frame: CGRect| {
                [
                    frame.max().x,
                    frame.max().y,
                    viewport.width - frame.min().x,
                    viewport.height - frame.min().y,
                ]
            };
            let mut first: f64 = 0.;
            let mut last: f64 = 1.;
            for (a, b) in edges(start).into_iter().zip(edges(end)) {
                if a <= 0. && b <= 0. {
                    first = 2.;
                    break;
                }
                if a < 0. {
                    first = first.max(a / (a - b));
                } else if b < 0. {
                    last = last.min(a / (a - b));
                }
            }
            // Share of the window's own size, beyond which a capture holds no more detail.
            let share = if first <= last {
                let progress = if end.size.width >= start.size.width {
                    last
                } else {
                    first
                };
                self.scale
                    * ((start.size.width + (end.size.width - start.size.width) * progress)
                        / size.width.max(1.))
                    .min(1.)
            } else {
                // Keep parked cards that stay offscreen at point resolution.
                self.scale.min(1.)
                    * (w.world.size.width * self.home.zoom.min(OFFSCREEN_PREVIEW_ZOOM)
                        / size.width.max(1.))
                    .min(1.)
            };
            Some(WarmPreviewSize {
                window_id,
                process_id,
                width: (size.width * share).ceil().max(1.) as usize,
                height: (size.height * share).ceil().max(1.) as usize,
            })
        })
    }

    fn update_sources(&mut self, selected: Option<WindowId>, immediate: bool) {
        self.update_sources_at(selected, immediate, self.camera);
    }

    fn update_sources_at(&mut self, selected: Option<WindowId>, immediate: bool, camera: Camera) {
        if !self.policy_dirty && !immediate {
            return;
        }
        let viewport = CGRect::new(CGPoint::ZERO, self.bounds.size);
        let inventory_changed = !self
            .windows
            .iter()
            .filter_map(SceneWindow::source)
            .eq(self.sources.iter().map(|s| (s.window_id, s.process_id)));
        // Interactive camera updates can arrive at 120+ Hz. Reuse the current
        // capture sizes until input settles instead of reconfiguring SCStreams
        // for every fractional zoom. The existing input clock covers this tail.
        if !immediate
            && !inventory_changed
            && self.dragged.is_none()
            && self.camera_input.elapsed() < Duration::from_millis(100)
        {
            return;
        }
        let weight = |w: &SceneWindow| {
            if intersects(camera.frame(w.world), viewport) || self.dragged == Some(w.data.id) {
                if selected == Some(w.data.id) { 4 } else { 2 }
            } else {
                1
            }
        };
        let total_weight = self.windows.iter().map(&weight).sum::<usize>().max(1);
        self.sources.clear();
        for w in &self.windows {
            let Some((window_id, process_id)) = w.source() else {
                continue;
            };
            let projected = camera.frame(w.world);
            let visible = intersects(projected, viewport) || self.dragged == Some(w.data.id);
            let important = selected == Some(w.data.id);
            let zoom = self
                .motion
                .as_ref()
                .filter(|m| intersects(m.to.frame(w.world), viewport))
                .map_or(camera.zoom, |m| m.to.zoom.max(camera.zoom));
            // An enlarged preview gains no detail past the window's own size.
            let size = self.picture_size(&w.data, w.desktop);
            let natural = size.width.max(1.) / w.world.size.width;
            let zoom = zoom.min(if visible {
                natural
            } else {
                OFFSCREEN_PREVIEW_ZOOM
            });
            let width = (w.world.size.width * zoom * self.scale).ceil().max(1.) as usize;
            let height = (w.world.size.height * zoom * self.scale).ceil().max(1.) as usize;
            let pixels = (self.capture_pixels as f64 * weight(w) as f64 / total_weight as f64)
                .min(if important { 2_000_000. } else { 900_000. })
                .max(1.);
            let shrink = (pixels / (width as f64 * height as f64)).sqrt().min(1.);
            let width = (width as f64 * shrink).floor().max(1.) as usize;
            let height = (height as f64 * shrink).floor().max(1.) as usize;
            self.sources.push(cgs::compositor::preview::PreviewSource {
                window_id,
                process_id,
                mode: if visible {
                    cgs::compositor::preview::CaptureMode::Live
                } else {
                    cgs::compositor::preview::CaptureMode::Snapshot
                },
                resolution: cgs::compositor::preview::CaptureResolution::Thumbnail {
                    width,
                    height,
                },
                priority: if important && visible {
                    3
                } else if visible {
                    1
                } else {
                    -1
                },
                frame_interval: Duration::from_secs_f64(
                    1. / if important {
                        if camera.zoom >= 0.75 { 30. } else { 15. }
                    } else {
                        5.
                    },
                ),
            });
        }
        if let Some(m) = &mut self.captures {
            let result = if inventory_changed {
                m.set_sources(&self.sources)
            } else {
                m.update_sources(&self.sources)
            };
            if let Err(error) = result {
                tracing::warn!(?error, "Spatial source update failed");
            }
        }
        self.policy_dirty = false;
    }
}

fn set_desktop_snapshot(background: &mut PreviewLayer, frame: &DesktopSurfaceFrame) {
    // A capture already contains the wallpaper sized and cropped for this display.
    unsafe {
        background.layer().setContentsGravity(objc2_quartz_core::kCAGravityResize);
    }
    background.set_desktop_frame(frame);
}

// Keep one capture per connected display and mode across overview sessions.
#[derive(Default)]
pub(crate) struct DesktopBackgrounds {
    entries: Vec<DesktopBackground>,
    displays: Vec<(u32, CGSize, f64, Option<crate::sys::screen::SpaceId>)>,
    appearance: Option<Retained<NSString>>,
    generation: u64,
}

struct DesktopBackground {
    display_id: u32,
    size: CGSize,
    scale: f64,
    wallpaper: Option<Retained<objc2_foundation::NSURL>>,
    generation: u64,
    snapshot: Option<cgs::compositor::preview::DesktopSnapshot>,
    image: Option<DesktopSurfaceFrame>,
}

impl DesktopBackgrounds {
    fn sync_appearance(&mut self, appearance: Retained<NSString>) {
        if self.appearance.as_ref() != Some(&appearance) {
            // Dynamic wallpapers can change their rendered image without changing URL.
            // Drop pending captures too; their completion belongs to the old appearance.
            self.entries.clear();
            self.appearance = Some(appearance);
        }
    }

    pub(crate) fn displays_changed(&mut self, screens: &[ScreenInfo]) -> bool {
        let displays: Vec<_> = screens
            .iter()
            .map(|s| (s.id.as_u32(), s.frame.size, s.backing_scale, s.space))
            .collect();
        let changed = self.displays != displays;
        if changed {
            self.entries.retain(|entry| {
                let previous = self.displays.iter().find(|t| t.0 == entry.display_id);
                let current = displays.iter().find(|t| t.0 == entry.display_id);
                current.is_some_and(|new| previous.is_none_or(|old| old == new))
            });
            self.displays = displays;
        }
        changed
    }

    pub(crate) fn sync(&mut self, mtm: MainThreadMarker, wake: &Sender) {
        self.sync_appearance(NSApplication::sharedApplication(mtm).effectiveAppearance().name());
        if !CGPreflightScreenCaptureAccess() {
            self.entries.clear();
            return;
        }
        let workspace = NSWorkspace::sharedWorkspace();
        let screens: Vec<_> = NSScreen::screens(mtm)
            .iter()
            .filter_map(|screen| {
                let display = screen.get_number().ok()?.as_u32();
                Some((
                    display,
                    CGDisplayBounds(display).size,
                    screen.backingScaleFactor(),
                    workspace.desktopImageURLForScreen(&screen),
                ))
            })
            .collect();
        self.entries.retain(|entry| {
            screens.iter().any(|(id, size, scale, wallpaper)| {
                (*id, *size, *scale) == (entry.display_id, entry.size, entry.scale)
                    && wallpaper == &entry.wallpaper
            }) && (entry.image.is_some() || entry.snapshot.is_some())
        });
        for (display_id, size, scale, wallpaper) in screens {
            if self.entries.iter().any(|entry| entry.display_id == display_id) {
                continue;
            }
            let wake = wake.clone();
            self.generation += 1;
            let generation = self.generation;
            // Capture half a pixel per point for the dimmed overview background.
            match cgs::compositor::preview::DesktopSnapshot::new(display_id, 0.5, move || {
                wake.send(Event::DesktopBackgroundReady(display_id, generation));
            }) {
                Ok(snapshot) => self.entries.push(DesktopBackground {
                    display_id,
                    size,
                    scale,
                    wallpaper,
                    generation,
                    snapshot: Some(snapshot),
                    image: None,
                }),
                Err(error) => {
                    tracing::warn!(display_id, ?error, "Desktop snapshot unavailable");
                }
            }
        }
    }

    pub(crate) fn ready(
        &mut self,
        display_id: u32,
        generation: u64,
    ) -> Option<&DesktopSurfaceFrame> {
        let entry = self.entries.iter().find(|entry| entry.display_id == display_id)?;
        (entry.generation == generation).then(|| self.image(display_id)).flatten()
    }

    pub(crate) fn image(&mut self, display_id: u32) -> Option<&DesktopSurfaceFrame> {
        let entry = self.entries.iter_mut().find(|entry| entry.display_id == display_id)?;
        if let Some(pending) = &entry.snapshot {
            match pending.take_frame() {
                Ok(Some(captured)) => {
                    entry.image = Some(captured);
                    entry.snapshot = None;
                }
                Err(error) => {
                    tracing::warn!(display_id, ?error, "Desktop background unavailable");
                    entry.snapshot = None;
                }
                Ok(None) => {}
            }
        }
        entry.image.as_ref()
    }
}

// The selection survives between openings; the view does not, so each one shows everything.
struct ViewState {
    workspace: Option<crate::model::VirtualWorkspaceId>,
    selection: Selection,
    capture_dirty: Arc<AtomicBool>,
}
#[derive(Default)]
pub(crate) struct PreviewCache {
    captures: Vec<(
        ScreenInfo,
        CGRect,
        f64,
        cgs::compositor::preview::PreviewCaptureSession,
        ViewState,
    )>,
}
impl PreviewCache {
    pub(crate) fn retain_displays(&mut self, screens: &[ScreenInfo]) {
        self.captures.retain(|(cached, _, _, _, _)| {
            screens.iter().any(|screen| {
                screen.id == cached.id
                    && screen.display_uuid == cached.display_uuid
                    && screen.space == cached.space
                    && screen.backing_scale == cached.backing_scale
                    && screen.frame == cached.frame
            })
        });
    }

    fn take(
        &mut self,
        d: &mut DisplayOverview,
    ) -> Option<cgs::compositor::preview::PreviewCaptureSession> {
        self.captures.retain(|(key, bounds, scale, _, _)| {
            key.display_uuid != d.info.display_uuid
                || (key.id == d.info.id
                    && key.space == d.info.space
                    && *bounds == d.bounds
                    && *scale == d.scale)
        });
        let i = self
            .captures
            .iter()
            .position(|(key, _, _, _, _)| key.display_uuid == d.info.display_uuid)?;
        let (_, _, _, captures, state) = self.captures.swap_remove(i);
        d.capture_dirty = state.capture_dirty;
        if state.workspace == d.active_workspace()
            && d.windows.iter().any(|w| Some(w.data.id) == state.selection.window)
        {
            d.selection = state.selection;
            for w in d.windows.iter().filter(|w| Some(w.data.id) == state.selection.window) {
                d.selection.workspace = w.workspace_index;
            }
        }
        Some(captures)
    }
}

fn start_display(
    d: &mut DisplayOverview,
    enabled: bool,
    wake: &crate::actor::mission_control::Sender,
    mut cache: Option<&mut PreviewCache>,
) {
    let tx = wake.clone();
    d.wake = Some(wake.clone());
    d.clock = Some(crate::sys::display_link::DisplayLink::for_display_callback(
        d.info.id.as_u32(),
        move || tx.send(crate::actor::mission_control::Event::PumpPreviews),
    ));
    if enabled {
        d.captures = cache.as_mut().and_then(|c| c.take(d));
        if d.captures.is_none() {
            let tx = wake.clone();
            let dirty = d.capture_dirty.clone();
            d.captures = cgs::compositor::preview::PreviewCaptureSession::new(move || {
                if !dirty.swap(true, Ordering::AcqRel) {
                    tx.send(crate::actor::mission_control::Event::PumpPreviews);
                }
            })
            .map_err(|error| tracing::warn!(?error, "Spatial capture unavailable"))
            .ok();
        }
        d.capture_dirty.store(true, Ordering::Release);
    }

    if d.captures.is_none() {
        d.show_fitted();
    }
}

struct Drag {
    window: WindowId,
    display: usize,
    start: CGPoint,
    anchor: CGPoint,
    original: CGRect,
    moved: bool,
    pending: bool,
    destination: usize,
    frame: CGRect,
    canvas: Option<cgs::compositor::preview::PreviewLayer>,
    badge: Retained<CALayer>,
    overlay: Retained<CALayer>,
    point: CGPoint,
    last_tick: Instant,
    indicator: Retained<CALayer>,
}
// Waiting keeps the real desktop visible until an actual preview has presented.
// Exiting keeps textures until the reactor has installed a visible, matching real window.
enum Phase {
    Waiting(Instant),
    Entering,
    Overview,
    Exiting {
        window: Option<WindowId>,
        start: Instant,
        target_ready: bool,
        focus_ready: bool,
    },
}

struct ExitScene {
    target: OverviewTarget,
    outgoing: Vec<WindowId>,
    start: Instant,
    duration: f64,
}

/// A floating window keeps its real size and offset when it changes workspace.
fn floating_drop_frame(
    source: &DisplayOverview,
    window: &SceneWindow,
    to: &RuntimeWorkspaceData,
) -> Option<CGRect> {
    let from = source.workspaces.iter().find(|ws| ws.workspace_id == window.workspace)?;
    window
        .data
        .is_floating
        .then(|| preview_grid::carry_frame(window.desktop, from.display_frame, to.display_frame))
}

/// A pointer that moved this little from where its button went down has clicked.
fn is_still(start: CGPoint, point: CGPoint) -> bool {
    (point.x - start.x).hypot(point.y - start.y) < 4.
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Toolbar(usize),
    Label(crate::model::VirtualWorkspaceId),
    Window(WindowId),
    /// Beside every preview, perhaps on the placeholder of an empty workspace.
    Ground(Option<crate::model::VirtualWorkspaceId>),
}

pub struct OverviewSession {
    displays: Vec<DisplayOverview>,
    active: usize,
    selection: Selection,
    drag: Option<Drag>,
    pending_drop: Option<(Drag, Option<cgs::compositor::preview::PreviewSurfaceFrame>)>,
    /// Where a pan began, and the camera it began from.
    pressed: Option<(CGPoint, Camera)>,
    /// What the button went down on. None once the press is called off: its release then
    /// does nothing, whatever lies under the pointer.
    press: Option<Target>,
    drop: Option<OverviewDrop>,
    /// The preview the right button went down on. A pan forgets it.
    menu_press: Option<WindowId>,
    menu: Option<WindowMenu>,
    choice: Option<WindowChoice>,
    notice: Option<Retained<CALayer>>,
    rules: Vec<AppWorkspaceRule>,
    phase: Phase,
    exit: Option<ExitScene>,
    reveal: Option<Instant>,
    show_empty: bool,
    hide_toolbar: bool,
    prevent_wrapping: bool,
    shared: bool,
    duration: f64,
    fade_duration: f64,
    wake: Option<crate::actor::mission_control::Sender>,
    previews: bool,
}

enum Cursor {
    Arrow,
    ClosedHand,
}

impl Drop for OverviewSession {
    fn drop(&mut self) {
        self.show_cursor(Cursor::Arrow);
        let _tx = LayerTransaction::disabled().flush_on_commit();
        for d in &self.displays {
            release_layer_tree(&d.root);
        }
        self.displays.clear();
    }
}
impl OverviewSession {
    pub(crate) fn new(
        reactor: &ReactorHandle,
        mtm: MainThreadMarker,
        settings: &MissionControlSettings,
        shared: bool,
        backgrounds: &mut DesktopBackgrounds,
    ) -> Option<Self> {
        let construction_start = Instant::now();
        let _tx = LayerTransaction::disabled();
        let mut displays = Vec::new();
        let mut active = 0;
        for d in reactor.query_displays() {
            if (shared && !d.is_active_context) || d.info.space.is_none() || !d.is_visible_space {
                continue;
            }
            let mut workspaces =
                reactor.query_overview_workspaces(if shared { None } else { d.info.space });
            if shared {
                for ws in &mut workspaces {
                    ws.is_active &= Some(ws.space) == d.info.space;
                }
            }
            if !settings.show_empty_workspaces {
                workspaces.retain(|w| !w.windows.is_empty());
            }
            if workspaces.is_empty() {
                continue;
            }
            let wallpaper = backgrounds.image(d.info.id.as_u32());
            if let Some(view) = DisplayOverview::new(d.info, workspaces, mtm, wallpaper) {
                if d.is_active_context {
                    active = displays.len();
                }
                displays.push(view);
            }
        }
        tracing::debug!(
            displays = displays.len(),
            construction_ms = construction_start.elapsed().as_secs_f64() * 1000.,
            "Spatial overview hosts created"
        );
        Self::with_displays(displays, active, settings, shared)
    }

    fn with_displays(
        displays: Vec<DisplayOverview>,
        active: usize,
        settings: &MissionControlSettings,
        shared: bool,
    ) -> Option<Self> {
        let selection = displays.get(active)?.selection;
        Some(Self {
            displays,
            active,
            selection,
            drag: None,
            pending_drop: None,
            pressed: None,
            press: None,
            drop: None,
            menu_press: None,
            menu: None,
            choice: None,
            notice: None,
            rules: Vec::new(),
            phase: Phase::Waiting(Instant::now()),
            exit: None,
            reveal: None,
            wake: None,
            previews: false,
            show_empty: settings.show_empty_workspaces,
            hide_toolbar: settings.hide_toolbar,
            prevent_wrapping: settings.prevent_wrapping,
            shared,
            duration: settings.fade_duration_ms.max(1.) / 1000.,
            fade_duration: if settings.fade_enabled {
                settings.fade_duration_ms.max(1.) / 1000.
            } else {
                0.
            },
        })
    }

    /// The pointer belongs to the overview only while it is on screen.
    fn show_cursor(&self, cursor: Cursor) {
        if self.displays.iter().all(|d| d.host.is_none()) {
            return;
        }
        match cursor {
            Cursor::Arrow => NSCursor::arrowCursor(),
            Cursor::ClosedHand => NSCursor::closedHandCursor(),
        }
        .set();
    }

    pub(crate) fn input_bounds(&self) -> Vec<CGRect> {
        self.displays.iter().map(|d| d.bounds).collect()
    }

    pub(crate) fn set_desktop_background(&mut self, display: u32, frame: &DesktopSurfaceFrame) {
        if let Some(d) = self.displays.iter_mut().find(|d| d.info.id.as_u32() == display) {
            let _tx = LayerTransaction::disabled().flush_on_commit();
            set_desktop_snapshot(&mut d.background, frame);
        }
    }

    pub(crate) fn is_empty(&self) -> bool { self.displays.is_empty() }

    pub(crate) fn take_drop(&mut self) -> Option<OverviewDrop> { self.drop.take() }

    pub(crate) fn take_choice(&mut self) -> Option<WindowChoice> { self.choice.take() }

    /// The saved app rules, which the window menu explains and adds to.
    pub(crate) fn set_rules(&mut self, rules: Vec<AppWorkspaceRule>) {
        self.rules = rules;
        let _tx = LayerTransaction::disabled().flush_on_commit();
        self.renew_menu();
    }

    /// Show what came of saving a rule, until the next key or click.
    pub(crate) fn notify(&mut self, message: &str) {
        let _tx = LayerTransaction::disabled().flush_on_commit();
        self.dismiss_notice();
        if let Some(d) = self.displays.get(self.active)
            && !matches!(self.phase, Phase::Exiting { .. })
        {
            let notice = window_menu::notice(message, d.bounds.size, d.scale);
            d.root.addSublayer(&notice);
            self.notice = Some(notice);
        }
    }

    fn dismiss_notice(&mut self) {
        if let Some(notice) = self.notice.take() {
            notice.removeFromSuperlayer();
        }
    }

    fn open_menu(&mut self, window: WindowId, display: usize, at: CGPoint) {
        self.close_menu();
        let d = &self.displays[display];
        let Some(w) = d.windows.iter().find(|w| w.data.id == window) else {
            return;
        };
        let menu = WindowMenu::new(
            &w.data,
            w.desktop,
            &self.rules,
            d.info.id.as_u32(),
            at,
            (d.bounds.size, d.safe_top, d.scale),
        );
        d.root.addSublayer(&menu.root);
        self.menu = Some(menu);
    }

    fn close_menu(&mut self) {
        self.menu_press = None;
        if let Some(menu) = self.menu.take() {
            menu.root.removeFromSuperlayer();
        }
    }

    /// Show the window as it is now, or close the menu of one that left its display.
    fn renew_menu(&mut self) {
        let Some(menu) = &self.menu else {
            return;
        };
        let (window, at, highlighted) = (menu.window, menu.at, menu.highlighted);
        let display = menu.display;
        self.close_menu();
        if let Some(index) = self.displays.iter().position(|d| d.info.id.as_u32() == display) {
            self.open_menu(window, index, at);
        }
        if let Some(menu) = &mut self.menu {
            menu.highlight(highlighted);
        }
    }

    /// An open menu takes the input meant for it. False leaves the input to the scene.
    fn menu_input(&mut self, input: &Input) -> bool {
        let Some(menu) = &mut self.menu else {
            return false;
        };
        let Some(d) = self.displays.iter().find(|d| d.info.id.as_u32() == menu.display) else {
            return false;
        };
        let mut choose = false;
        match *input {
            Input::Move(point) | Input::PointerDrag(point) | Input::Pan(point) => {
                menu.highlight(menu.row_at(d.local(point)));
            }
            Input::PointerDown(point) | Input::BeginPan(point) => {
                if !menu.contains(d.local(point)) {
                    self.close_menu();
                    // The left button only closes the menu; the right one goes on to the
                    // preview it is on.
                    self.press = None;
                    return matches!(input, Input::PointerDown(_));
                }
                menu.highlight(menu.row_at(d.local(point)));
            }
            Input::PointerUp(point) | Input::EndPan(point) | Input::Click(point) => {
                let row = menu.row_at(d.local(point));
                if row.is_none() && matches!(input, Input::Click(_)) {
                    choose = !menu.contains(d.local(point));
                }
                menu.highlight(row);
                choose |= menu.highlighted.is_some();
            }
            Input::Activate => choose = menu.highlighted.is_some(),
            Input::Up => menu.step(-1),
            Input::Down => menu.step(1),
            Input::Cycle(forward) => menu.step(if forward { 1 } else { -1 }),
            Input::WorkspaceSteps(steps) | Input::WindowSteps(steps) => menu.step(steps),
            Input::Dismiss => {
                self.close_menu();
            }
            // A trackpad moves a little under two fingers that press.
            Input::Left
            | Input::Right
            | Input::Scroll { .. }
            | Input::Zoom { .. }
            | Input::Magnify { .. } => {}
            _ => {
                self.close_menu();
                return false;
            }
        }
        if choose {
            self.choice = self.menu.as_ref().and_then(WindowMenu::choice);
            self.close_menu();
        }
        true
    }

    pub(crate) fn start_previews(
        &mut self,
        enabled: bool,
        wake: crate::actor::mission_control::Sender,
        mut cache: Option<&mut PreviewCache>,
    ) {
        let _tx = LayerTransaction::disabled().flush_on_commit();
        self.activate_display(self.active);
        self.wake = Some(wake.clone());
        self.previews = enabled;
        let pixels = CAPTURE_PIXELS / self.displays.len().max(1);
        for d in &mut self.displays {
            d.capture_pixels = pixels;
            start_display(d, enabled, &wake, cache.as_deref_mut());
        }
        self.selection = self.displays[self.active].selection;
        self.change_selection(self.selection);
        // Cached IOSurfaces are already presentable. Submit the warm opening
        // before source inventory changes can initialize or resize captures.
        drop(_tx);
        self.pump_previews();
        for d in &mut self.displays {
            d.update_sources_at(d.selection.window, true, d.home);
        }
        if self.displays.iter().all(|d| d.captures.is_none() || d.windows.is_empty()) {
            self.open_fitted();
        }
    }

    /// Show the fitted scene at once, when there is no picture to open from.
    fn open_fitted(&mut self) {
        self.phase = Phase::Overview;
        for d in &mut self.displays {
            d.show_fitted();
        }
    }

    /// Fly from the desktop to the fitted scene.
    fn begin_entering(&mut self) {
        let now = Instant::now();
        self.phase = Phase::Entering;
        for d in &mut self.displays {
            d.decoration_duration = self.fade_duration;
            d.animate(d.home, self.duration);
            if let Some(motion) = &mut d.motion {
                motion.start = now;
                motion.curve = MotionCurve::Enter;
            }
            d.show_grid(Some((now, self.duration, MotionCurve::Enter)));
            d.background.layer().setOpacity(1.);
        }
    }

    /// Return from an unfinished closing to the view it left.
    fn reopen(&mut self) {
        if let Some(wake) = &self.wake {
            wake.send(crate::actor::mission_control::Event::RefreshCurrentWorkspace);
        }
        self.exit = None;
        let revealing = self.reveal.take().is_some();
        let now = Instant::now();
        self.phase = Phase::Entering;
        for d in &mut self.displays {
            if revealing {
                fade(&d.root, 1.);
            }
            d.update_stacking(d.selection.window);
            d.animate(d.resume, self.duration);
            if let Some(motion) = &mut d.motion {
                motion.start = now;
                motion.curve = MotionCurve::Enter;
            }
            d.show_grid(Some((now, self.duration, MotionCurve::Enter)));
            d.background.layer().setOpacity(1.);
            d.apply_camera(1.);
        }
    }

    pub(crate) fn retain_previews(&mut self, cache: &mut Option<PreviewCache>) {
        // Remove the cover before stopping producers or releasing cached frames.
        // Capture cleanup must not extend the visible close transition.
        for d in &self.displays {
            if let Some(clock) = &d.clock {
                clock.set_paused(true);
            }
            if let Some(host) = &d.host
                && let Err(error) = host.window.order_out()
            {
                tracing::warn!(?error, "Failed to hide overview host");
            }
        }
        let cache = cache.get_or_insert_with(Default::default);
        cache.captures.clear();
        for d in &mut self.displays {
            if let Some(mut m) = d.captures.take() {
                tracing::debug!(display = %d.info.display_uuid, stats = ?m.stats(), "Spatial overview closed");
                // Every opening starts at the fitted view.
                m.park(d.warm_preview_sizes());
                let state = ViewState {
                    workspace: d.active_workspace(),
                    selection: d.selection,
                    capture_dirty: d.capture_dirty.clone(),
                };
                cache.captures.push((d.info.clone(), d.bounds, d.scale, m, state));
            }
        }
    }

    pub(crate) fn refresh(
        &mut self,
        topology: &[RuntimeDisplayData],
        catalog: &[RuntimeWorkspaceData],
        moved: Option<WindowId>,
        backgrounds: &mut DesktopBackgrounds,
    ) {
        let active_uuid = self.displays.get(self.active).map(|d| d.info.display_uuid.clone());
        // Workspace activation changes the live model behind us. Keep the visible
        // scene stable until the handoff; topology changes must still tear down hosts.
        if matches!(self.phase, Phase::Exiting { .. })
            && self.displays.iter().all(|d| {
                topology.iter().any(|s| {
                    s.is_visible_space
                        && s.info.id == d.info.id
                        && s.info.space == d.info.space
                        && s.info.frame == d.info.frame
                        && s.info.backing_scale == d.scale
                })
            })
        {
            return;
        }
        let contexts = topology
            .iter()
            .filter(|s| {
                s.is_visible_space
                    && s.info.space.is_some()
                    && (!self.shared || Some(&s.info.display_uuid) == active_uuid.as_ref())
            })
            .count();
        // A parked app can resize without changing the predicted workspace layout.
        let mut resized = false;
        for d in &mut self.displays {
            let workspaces =
                catalog.iter().filter(|ws| self.shared || Some(ws.space) == d.info.space);
            let sizes = floating_picture_sizes(workspaces, get_windows);
            resized |= sizes != d.picture_sizes;
            d.picture_sizes = sizes;
        }
        if !resized
            && moved.is_none()
            && contexts == self.displays.len()
            && self.displays.iter().all(|d| {
                topology.iter().any(|s| {
                    s.is_visible_space
                        && s.info.id == d.info.id
                        && s.info.space == d.info.space
                        && s.info.frame == d.info.frame
                        && s.info.backing_scale == d.scale
                }) && {
                    let mut incoming = catalog.iter().filter(|w| {
                        (self.shared || Some(w.space) == d.info.space)
                            && (self.show_empty || !w.windows.is_empty())
                    });
                    d.workspaces.iter().all(|a| {
                        incoming
                            .next()
                            .is_some_and(|b| same_workspace_scene(a, b, self.shared, d.info.space))
                    }) && incoming.next().is_none()
                }
            })
        {
            return;
        }
        let shared = self.shared;
        let workspaces_for = |space| {
            catalog
                .iter()
                .filter(|w| shared || Some(w.space) == space)
                .cloned()
                .collect::<Vec<_>>()
        };
        let _tx = LayerTransaction::disabled().flush_on_commit();
        let completed =
            if self.pending_drop.as_ref().is_some_and(|(drag, _)| Some(drag.window) == moved) {
                self.pending_drop.take().map(|(drag, frame)| {
                    let id = drag.window;
                    self.end_drag(drag, false);
                    (id, frame)
                })
            } else {
                None
            };
        if let Some(d) = self.displays.get_mut(self.active) {
            d.selection = self.selection;
        }
        let same_displays = self.displays.iter().all(|d| {
            topology.iter().any(|s| {
                s.is_visible_space
                    && s.info.id == d.info.id
                    && s.info.space == d.info.space
                    && s.info.frame == d.info.frame
                    && s.info.backing_scale == d.scale
            })
        });
        if !same_displays {
            self.cancel_press();
            if let Some((drag, _)) = self.pending_drop.take() {
                self.end_drag(drag, true);
            }
        }
        let active_uuid = self.displays.get(self.active).map(|d| d.info.display_uuid.clone());
        self.displays.retain(|d| {
            topology.iter().any(|s| {
                s.is_visible_space
                    && s.info.id == d.info.id
                    && s.info.space == d.info.space
                    && s.info.frame == d.info.frame
                    && s.info.backing_scale == d.scale
            })
        });
        for native in topology {
            if (self.shared && Some(&native.info.display_uuid) != active_uuid.as_ref())
                || native.info.space.is_none()
                || !native.is_visible_space
                || self.displays.iter().any(|d| d.info.id == native.info.id)
            {
                continue;
            }
            let mut workspaces = workspaces_for(native.info.space);
            if self.shared {
                for ws in &mut workspaces {
                    ws.is_active &= Some(ws.space) == native.info.space;
                }
            }
            if !self.show_empty {
                workspaces.retain(|w| !w.windows.is_empty());
            }
            if workspaces.is_empty() {
                continue;
            }
            if let Some(mut d) = DisplayOverview::new(
                native.info.clone(),
                workspaces,
                MainThreadMarker::new().unwrap(),
                backgrounds.image(native.info.id.as_u32()),
            ) {
                if let Some(wake) = &self.wake {
                    start_display(&mut d, self.previews, wake, None);
                    d.update_sources_at(d.selection.window, true, d.home);
                }
                d.show_fitted();
                self.displays.push(d);
            }
        }
        self.active = self
            .displays
            .iter()
            .position(|d| Some(&d.info.display_uuid) == active_uuid.as_ref())
            .unwrap_or(0);
        self.selection = self.displays.get(self.active).map_or(self.selection, |d| d.selection);
        let pixels = CAPTURE_PIXELS / self.displays.len().max(1);
        for d in &mut self.displays {
            d.capture_pixels = pixels;
            d.workspaces = workspaces_for(d.info.space);
            if self.shared {
                for ws in &mut d.workspaces {
                    ws.is_active &= Some(ws.space) == d.info.space;
                }
            }
            if !self.show_empty {
                d.workspaces.retain(|w| !w.windows.is_empty());
            }
            let fitted = d.settled_camera() == d.home;
            d.reconcile();
            if let Some(w) = d.windows.iter().find(|w| Some(w.data.id) == d.selection.window) {
                d.selection.workspace = w.workspace_index;
            } else if !d.workspaces.iter().any(|ws| ws.index == d.selection.workspace) {
                if let Some(ws) =
                    d.workspaces.iter().find(|ws| ws.is_active).or(d.workspaces.first())
                {
                    d.selection = d.workspace_selection(ws);
                }
            } else if let Some(ws) = d.workspace(d.selection.workspace) {
                d.selection = d.workspace_selection(ws);
            }
            d.update_stacking(d.selection.window);
            if matches!(self.phase, Phase::Waiting(_)) {
                d.show_desktop();
            } else if fitted && d.settled_camera() != d.home {
                // A workspace came or went: keep the whole scene in view.
                d.animate(d.home, self.duration);
            }
            d.apply_camera(
                if matches!(self.phase, Phase::Waiting(_) | Phase::Exiting { .. }) {
                    0.
                } else {
                    1.
                },
            );
            d.update_sources(d.selection.window, true);
        }
        if self.drag.as_ref().is_some_and(|drag| {
            !self.displays[drag.display].windows.iter().any(|w| w.data.id == drag.window)
                || self.displays.iter().any(|d| d.workspaces.is_empty())
        }) {
            self.cancel_press();
        }
        if let Some((id, Some(frame))) = completed {
            for d in &mut self.displays {
                if let Some(window) = d.windows.iter_mut().find(|window| {
                    window.data.id == id
                        && window.data.id.pid == frame.process_id()
                        && window
                            .data
                            .info
                            .sys_id
                            .is_some_and(|sys_id| sys_id.as_u32() == frame.window_id())
                }) {
                    window.set_frame(&frame);
                    window.shadow.setOpacity(1.);
                }
            }
        }
        self.displays.retain(|d| !d.workspaces.is_empty());
        self.active = self
            .displays
            .iter()
            .position(|d| Some(&d.info.display_uuid) == active_uuid.as_ref())
            .unwrap_or(0);
        let Some(d) = self.displays.get(self.active) else {
            return;
        };
        self.selection = d.selection;
        self.change_selection(self.selection);
        self.activate_display(self.active);
        if !self
            .displays
            .iter()
            .flat_map(|d| &d.windows)
            .any(|w| Some(w.data.id) == self.selection.window)
        {
            self.selection.window = None;
        }
        self.renew_menu();
    }

    pub(crate) fn needs_handoff(&self) -> bool {
        !matches!(self.phase, Phase::Waiting(_))
            && self.displays.get(self.active).is_some_and(|d| {
                d.captures.is_some()
                    && d.windows.iter().any(|w| {
                        w.preview.has_frame()
                            && intersects(
                                d.camera.frame(w.shown(Instant::now())),
                                CGRect::new(CGPoint::ZERO, d.bounds.size),
                            )
                    })
            })
    }

    fn activate(&mut self, dismiss: bool) -> Option<OverviewAction> {
        let d = &self.displays[self.active];
        let chosen = if dismiss {
            d.windows.iter().find(|w| {
                w.data.is_focused
                    && d.workspaces.iter().any(|ws| ws.workspace_id == w.workspace && ws.is_active)
            })
        } else {
            self.selection.window.and_then(|id| d.windows.iter().find(|w| w.data.id == id))
        };
        let workspace = d.workspaces.iter().find(|ws| {
            if dismiss {
                ws.is_active
            } else {
                ws.index == self.selection.workspace
            }
        });
        // A workspace of another display opens there; this one returns to its own desktop.
        let destination = workspace
            .filter(|ws| {
                !dismiss && ws.display_uuid.as_deref() == Some(d.info.display_uuid.as_str())
            })
            .map(|ws| ws.workspace_id)
            .or_else(|| d.active_workspace());
        let action = if !dismiss {
            chosen
                .map(|w| OverviewAction::Activate {
                    display: d.info.display_uuid.clone(),
                    workspace: w.workspace,
                    selection: Selection {
                        workspace: w.workspace_index,
                        window: Some(w.data.id),
                    },
                })
                .or_else(|| {
                    workspace.map(|ws| OverviewAction::Activate {
                        display: d.info.display_uuid.clone(),
                        workspace: ws.workspace_id,
                        selection: Selection {
                            workspace: ws.index,
                            window: None,
                        },
                    })
                })
        } else {
            None
        };
        if !matches!(self.phase, Phase::Exiting { .. }) {
            for d in &mut self.displays {
                d.resume = d.settled_camera();
            }
        }
        if !self.needs_handoff() {
            return action.or(Some(OverviewAction::Dismiss));
        }
        let dismiss = dismiss || action.is_none();
        self.close_menu();
        self.dismiss_notice();
        self.reveal = None;
        self.pressed = None;
        self.press = None;
        let window = if dismiss { None } else { self.selection.window };
        for (index, d) in self.displays.iter_mut().enumerate() {
            // Dismiss restores desktop focus; activation preserves the chosen preview.
            d.update_stacking((!dismiss && index == self.active).then_some(window).flatten());
        }
        let now = Instant::now();
        for d in &mut self.displays {
            d.sample(now);
            d.motion = None;
        }
        self.phase = Phase::Exiting {
            window,
            start: now,
            target_ready: dismiss,
            focus_ready: dismiss,
        };
        // Existing layout geometry gives immediate feedback. The reactor still
        // owns the destination and native reveal; its reply retargets from the
        // actual presentation transform rather than restarting at overview.
        self.animate_exit(destination, &[], EXIT_MOTION);
        tracing::debug!(dismiss, "Overview close submitted");
        action
    }

    pub(crate) fn activation_stamp(&self) -> Option<Instant> {
        if let Phase::Exiting { start, .. } = self.phase {
            Some(start)
        } else {
            None
        }
    }

    pub(crate) fn activation_target(&mut self, prepared: OverviewTarget) {
        if !matches!(self.phase, Phase::Exiting { window, start, target_ready: false, .. }
            if window == prepared.window && start == prepared.stamp)
        {
            return;
        }
        let _tx = LayerTransaction::disabled().flush_on_commit();
        let d = &self.displays[self.active];
        let local = d.workspaces.iter().any(|ws| {
            ws.workspace_id == prepared.workspace
                && ws.display_uuid.as_deref() == Some(d.info.display_uuid.as_str())
        });
        let destination = if local {
            Some(prepared.workspace)
        } else {
            d.active_workspace()
        };
        if let Phase::Exiting { target_ready, window, .. } = &mut self.phase {
            *target_ready = true;
            if prepared.window.is_some_and(|id| !prepared.frames.iter().any(|(w, _)| *w == id)) {
                *window = None;
            }
        }
        let now = Instant::now();
        let elapsed = prepared.stamp.elapsed().as_secs_f64();
        let remaining = (EXIT_MOTION - elapsed).max(0.12);
        tracing::debug!(
            geometry_wait_ms = elapsed * 1000.,
            remaining_ms = remaining * 1000.,
            "Overview close geometry prepared"
        );
        let frames = if local {
            prepared.frames.as_slice()
        } else {
            &[]
        };
        self.animate_exit(destination, frames, remaining);
        let d = &self.displays[self.active];
        let outgoing = d
            .windows
            .iter()
            .filter(|w| {
                w.workspace != prepared.workspace
                    && d.workspaces.iter().any(|ws| {
                        ws.workspace_id == w.workspace
                            && ws.is_active
                            && ws.display_uuid.as_deref() == Some(&d.info.display_uuid)
                    })
            })
            .map(|w| w.data.id)
            .collect();
        self.exit = Some(ExitScene {
            target: prepared,
            outgoing,
            start: now,
            duration: remaining,
        });
    }

    /// Fly to the desktop: the chosen workspace on the active display, the current one on
    /// the others. Previews open out to the frames their real windows have or will get.
    fn animate_exit(
        &mut self,
        workspace: Option<crate::model::VirtualWorkspaceId>,
        frames: &[(WindowId, CGRect)],
        duration: f64,
    ) {
        let now = Instant::now();
        for (i, d) in self.displays.iter_mut().enumerate() {
            let (workspace, frames) = if i == self.active {
                (workspace, frames)
            } else {
                (d.active_workspace(), &[][..])
            };
            let destination = d.desktop_camera(workspace);
            // An unchanged authoritative destination should not stop and restart
            // an already running close (especially on uninvolved displays).
            if !d.motion.as_ref().is_some_and(|motion| motion.to == destination) {
                d.animate(destination, duration);
                if let Some(motion) = &mut d.motion {
                    motion.start = now;
                    if !matches!(motion.curve, MotionCurve::Retarget(_)) {
                        motion.curve = MotionCurve::Smooth;
                    }
                }
                let curve = d.motion.as_ref().map_or(MotionCurve::Smooth, |motion| motion.curve);
                d.place_windows(workspace, frames, Some((now, duration, curve)));
            } else {
                // Only corrected frames move again, without a second slow start.
                d.place_windows(workspace, frames, Some((now, duration, MotionCurve::Enter)));
            }
            d.invalidate_scene();
            d.decoration_duration = self.fade_duration.min(0.12);
            d.apply_camera(0.);
            d.focus_ring.setHidden(true);
        }
    }

    /// Give the pointer or the camera keys a still scene to work on.
    fn interrupt(&mut self) {
        match self.phase {
            Phase::Waiting(_) => {
                self.begin_entering();
                return;
            }
            Phase::Exiting { .. } => self.reopen(),
            Phase::Entering => {}
            Phase::Overview => {
                if self.displays.iter().all(|d| d.motion.is_none()) {
                    return;
                }
            }
        }
        let now = Instant::now();
        for d in &mut self.displays {
            d.sample(now);
            d.motion = None;
            // Previews finish their way to the grid; picking follows what is drawn.
            let unfinished = d.windows.iter().any(|w| w.flight.is_some());
            d.show_grid(unfinished.then_some((now, 0.12, MotionCurve::Enter)));
            d.background.layer().setOpacity(1.);
            d.apply_camera(1.);
        }
        self.phase = Phase::Overview;
    }

    fn select_workspace(&mut self, index: usize) {
        let d = &mut self.displays[self.active];
        let ws = &d.workspaces[index];
        let selection = d.workspace_selection(ws);
        if let Some(bounds) = d.region(ws.workspace_id).map(|region| region.bounds) {
            d.reveal(bounds, self.duration);
        }
        d.policy_dirty = true;
        self.change_selection(selection);
    }

    fn select(&mut self, index: usize) {
        let d = &mut self.displays[self.active];
        let w = &d.windows[index];
        let selection = Selection {
            workspace: w.workspace_index,
            window: Some(w.data.id),
        };
        d.reveal(w.world, self.duration);
        d.policy_dirty = true;
        self.change_selection(selection);
    }

    // Zoom is one overview operation; workspace scrolling and ownership remain per display.
    fn zoom_view(&mut self, target: Camera, duration: Option<f64>) {
        let active = self.active;
        self.move_cameras(duration, |i, d| {
            if i == active {
                return target;
            }
            let mut camera = d.camera;
            camera.zoom_at(
                target.zoom / camera.zoom,
                CGPoint::new(d.bounds.size.width / 2., d.bounds.size.height / 2.),
            );
            camera
        });
    }

    fn move_cameras(
        &mut self,
        duration: Option<f64>,
        target: impl Fn(usize, &DisplayOverview) -> Camera,
    ) {
        let now = Instant::now();
        for (i, d) in self.displays.iter_mut().enumerate() {
            let camera = target(i, d);
            if let Some(duration) = duration {
                d.animate(camera, duration);
                d.motion.as_mut().unwrap().start = now;
            } else {
                d.camera = camera;
            }
            d.policy_dirty = true;
            d.request_camera_frame();
        }
    }

    fn camera_command(&mut self, input: &Input, center_on_selection: bool) {
        if self.pending_drop.is_some() {
            return;
        }
        let d = &self.displays[self.active];
        match input {
            Input::ZoomStep(step) => {
                let pivot = self
                    .selection
                    .window
                    .filter(|_| center_on_selection)
                    .and_then(|id| d.windows.iter().find(|w| w.data.id == id))
                    .map(|w| d.camera.project(w.world.mid()))
                    .unwrap_or(CGPoint::new(d.bounds.size.width / 2., d.bounds.size.height / 2.));
                let mut target = d.camera;
                target.zoom_at(
                    if *step == 0 {
                        1. / target.zoom
                    } else {
                        1.2_f64.powi(*step as i32)
                    },
                    pivot,
                );
                self.zoom_view(target, Some(0.18));
            }
            Input::FitWorkspace => {
                let ws = d
                    .workspaces
                    .iter()
                    .find(|ws| ws.index == d.selection.workspace)
                    .unwrap_or(&d.workspaces[0]);
                self.zoom_view(d.fit(Some(ws)), Some(self.duration));
            }
            Input::FitAllWorkspaces => {
                self.move_cameras(Some(self.duration), |_, d| d.home);
            }
            _ => unreachable!(),
        }
    }

    fn activate_display(&mut self, index: usize) {
        if self.active != index {
            self.displays[self.active].selection = self.selection;
            self.active = index;
            self.selection = self.displays[index].selection;
        }
        for (i, d) in self.displays.iter_mut().enumerate() {
            d.active = i == self.active;
            let hide_toolbar = self.hide_toolbar || !d.active;
            d.controls.setHidden(hide_toolbar);
            d.update_focus_ring(d.applied.map_or(0., |(_, opacity)| opacity));
            if hide_toolbar {
                d.help.setHidden(true);
                d.help_index = None;
            }
        }
    }

    fn change_selection(&mut self, selection: Selection) {
        let previous = self.selection.window;
        self.selection = selection;
        self.displays[self.active].selection = selection;
        let selected = selection.window;
        for d in &mut self.displays {
            d.policy_dirty |= previous != selected;
            d.update_stacking(d.selection.window);
            d.update_focus_ring(d.applied.map_or(0., |(_, opacity)| opacity));
        }
    }

    pub(crate) fn input(&mut self, input: Input) -> Option<OverviewAction> {
        if self.displays.is_empty() {
            return Some(OverviewAction::Dismiss);
        }
        let input = match input {
            // Someone reading a menu has not finished with the overview.
            Input::HotkeyReleased if self.menu.is_some() => return None,
            Input::HotkeyReleased => Input::Activate,
            input => input,
        };
        if matches!(
            input,
            Input::ZoomStep(_) | Input::FitWorkspace | Input::FitAllWorkspaces
        ) && (matches!(self.phase, Phase::Exiting { .. })
            || self.pending_drop.is_some()
            || self.drag.is_some()
            || self.pressed.is_some())
        {
            return None;
        }
        // Releases and repeated activation keys belong to the closing gesture;
        // they must not interrupt the exit or restart its handoff deadline.
        if matches!(self.phase, Phase::Exiting { .. })
            && matches!(
                input,
                Input::Move(_)
                    | Input::PointerDown(_)
                    | Input::PointerDrag(_)
                    | Input::PointerUp(_)
                    | Input::Click(_)
                    | Input::Activate
                    | Input::Dismiss
                    | Input::EndPan(_)
            )
        {
            return None;
        }
        // Nothing is drawn before the first pictures arrive, so there is nothing to point at.
        if matches!(self.phase, Phase::Waiting(_))
            && matches!(
                input,
                Input::Move(_)
                    | Input::PointerDown(_)
                    | Input::PointerDrag(_)
                    | Input::PointerUp(_)
                    | Input::Click(_)
                    | Input::BeginPan(_)
                    | Input::Pan(_)
                    | Input::EndPan(_)
                    | Input::Scroll { .. }
                    | Input::Zoom { .. }
                    | Input::Magnify { .. }
            )
        {
            return None;
        }
        for d in &mut self.displays {
            d.sample(Instant::now());
        }
        if self.menu.is_some() || self.notice.is_some() {
            let _tx = LayerTransaction::disabled().flush_on_commit();
            if !matches!(
                input,
                Input::Move(_)
                    | Input::Pan(_)
                    | Input::EndPan(_)
                    | Input::PointerDrag(_)
                    | Input::PointerUp(_)
                    | Input::Scroll { .. }
            ) {
                self.dismiss_notice();
            }
            if self.menu_input(&input) {
                return None;
            }
        }
        let transaction = LayerTransaction::disabled();
        let _tx = if matches!(
            input,
            Input::Pan(_)
                | Input::BeginPan(_)
                | Input::EndPan(_)
                | Input::Scroll { .. }
                | Input::Zoom { .. }
                | Input::Magnify { .. }
        ) || matches!(input, Input::PointerDrag(_))
        {
            transaction
        } else {
            transaction.flush_on_commit()
        };
        if matches!(input, Input::Dismiss) {
            if self.drag.is_some() {
                self.cancel_press();
                return None;
            }
            return self.activate(true);
        }
        if matches!(
            input,
            Input::Zoom { .. } | Input::Magnify { .. } | Input::Scroll { .. }
        ) {
            self.cancel_press();
        }
        if matches!(input, Input::Activate) {
            return self.activate(false);
        }
        // Choosing with the keyboard does not disturb the way into the fitted view.
        let choosing = matches!(
            input,
            Input::Up
                | Input::Down
                | Input::Left
                | Input::Right
                | Input::Cycle(_)
                | Input::WindowSteps(_)
                | Input::WorkspaceSteps(_)
                | Input::SwitchWorkspace(_)
                | Input::MoveToWorkspace(..)
                | Input::MoveNode(_)
                | Input::ConsumeOrExpel(_)
        );
        if choosing {
            match self.phase {
                Phase::Waiting(_) => self.begin_entering(),
                Phase::Exiting { .. } => self.reopen(),
                Phase::Entering | Phase::Overview => {}
            }
        } else if !matches!(input, Input::Move(_)) {
            self.interrupt();
        }
        match input {
            Input::Scroll { point, delta } | Input::Zoom { point, delta } => {
                if let Some(i) = self.displays.iter().position(|d| contains(d.bounds, point)) {
                    self.activate_display(i);
                }
                let d = &mut self.displays[self.active];
                if matches!(input, Input::Zoom { .. }) {
                    let mut target = d.camera;
                    target.zoom_at((delta.y * 0.008).exp(), d.local(point));
                    self.zoom_view(target, None);
                } else {
                    d.camera.position.x -= delta.x / d.camera.zoom;
                    d.camera.position.y -= delta.y / d.camera.zoom;
                    d.policy_dirty = true;
                }
            }
            Input::ZoomStep(_) | Input::FitWorkspace | Input::FitAllWorkspaces => {
                self.camera_command(&input, true);
            }
            Input::Magnify { point, factor } => {
                if let Some(i) = self.displays.iter().position(|d| contains(d.bounds, point)) {
                    self.activate_display(i);
                }
                let d = &mut self.displays[self.active];
                let mut target = d.camera;
                target.zoom_at(factor, d.local(point));
                self.zoom_view(target, None);
            }
            Input::Move(point) => {
                if self.drag.is_none()
                    && let Some(i) = self.displays.iter().position(|d| contains(d.bounds, point))
                {
                    self.activate_display(i);
                }
                for d in &mut self.displays {
                    let index = d.toolbar_item_at(d.local(point));
                    if index != d.help_index {
                        if let Some(i) = index {
                            set_text(
                                &d.help,
                                [
                                    "Zoom out",
                                    "Actual size",
                                    "Zoom in",
                                    "Fit current workspace",
                                    "Fit all workspaces",
                                    "Open selected window · Return · ←→ select",
                                    "Return to desktop · Escape",
                                ][i],
                            );
                        }
                        d.help.setHidden(index.is_none());
                        d.help_index = index;
                    }
                }
                if self.drag.is_none() && self.pressed.is_none() {
                    let d = &self.displays[self.active];
                    if contains(d.bounds, point)
                        && let Target::Window(id) = d.target_at(point)
                        && Some(id) != self.selection.window
                        && let Some(w) = d.windows.iter().find(|w| w.data.id == id)
                    {
                        self.change_selection(Selection {
                            workspace: w.workspace_index,
                            window: Some(w.data.id),
                        });
                    }
                }
            }
            Input::PointerDown(point) => {
                self.press = None;
                if self.pending_drop.is_some() {
                    return None;
                }
                self.pressed = None;
                if let Some(i) = self.displays.iter().position(|d| contains(d.bounds, point)) {
                    self.activate_display(i);
                    let d = &self.displays[i];
                    let target = d.target_at(point);
                    self.press = Some(target);
                    if matches!(target, Target::Toolbar(_) | Target::Label(_)) {
                        return None;
                    }
                    if let Target::Window(id) = target
                        && let Some(w) = d.windows.iter().find(|w| w.data.id == id)
                    {
                        self.drag = Some(Drag {
                            window: w.data.id,
                            display: i,
                            start: point,
                            anchor: d.camera.unproject(d.local(point)),
                            original: w.world,
                            moved: false,
                            pending: false,
                            destination: i,
                            frame: d.camera.frame(w.world),
                            canvas: None,
                            badge: window_badge(
                                w.data.app_name.as_deref().unwrap_or("Window"),
                                w.icon_image.as_deref(),
                                d.scale,
                            )
                            .0,
                            overlay: {
                                let l = layer(CGRect::new(CGPoint::ZERO, d.bounds.size), d.scale);
                                l.setZPosition(4.);
                                l
                            },
                            point,
                            last_tick: Instant::now(),
                            indicator: {
                                let l = layer(CGRect::ZERO, d.scale);
                                l.setZPosition(3.);
                                l.setBorderWidth(1.5);
                                l.setBorderColor(Some(&color(1., 1., 1., 0.55)));
                                l.setBackgroundColor(Some(&color(1., 1., 1., 0.05)));
                                l.setHidden(true);
                                l
                            },
                        });
                        self.change_selection(Selection {
                            workspace: w.workspace_index,
                            window: Some(w.data.id),
                        });
                    } else {
                        self.pressed = Some((point, d.camera));
                        self.show_cursor(Cursor::ClosedHand);
                    }
                }
            }
            Input::BeginPan(point) => {
                self.cancel_press();
                self.menu_press = None;
                if let Some(i) = self.displays.iter().position(|d| contains(d.bounds, point)) {
                    self.activate_display(i);
                    if let Target::Window(id) = self.displays[i].target_at(point) {
                        self.menu_press = Some(id);
                    }
                }
                self.pressed = Some((point, self.displays[self.active].camera));
                self.show_cursor(Cursor::ClosedHand);
            }
            Input::EndPan(point) => {
                self.show_cursor(Cursor::Arrow);
                let still = self.pressed.is_some_and(|(start, _)| is_still(start, point));
                if let Some(window) = self.menu_press.take().filter(|_| still) {
                    self.pressed = None;
                    let d = &self.displays[self.active];
                    let at = d.local(point);
                    if let Some(w) = d.windows.iter().find(|w| w.data.id == window) {
                        self.change_selection(Selection {
                            workspace: w.workspace_index,
                            window: Some(window),
                        });
                        self.open_menu(window, self.active, at);
                    }
                }
                self.pan_to(point);
                self.pressed = None;
            }
            Input::Pan(point)
                if self.menu_press.is_some()
                    && self.pressed.is_some_and(|(start, _)| is_still(start, point)) => {}
            Input::Pan(point) | Input::PointerDrag(point) => {
                self.menu_press = None;
                if let Some(drag) = &mut self.drag {
                    drag.point = point;
                    drag.pending = true;
                    let display = self.displays.iter_mut().find(|d| contains(d.bounds, point));
                    if let Some(display) = display {
                        display.request_camera_frame();
                    }
                } else {
                    self.pan_to(point);
                }
            }
            Input::PointerUp(point) => {
                let press = self.press.take()?;
                if self.drag.as_ref().is_some_and(|drag| drag.pending) {
                    self.move_drag(point);
                }
                self.show_cursor(Cursor::Arrow);
                self.pan_to(point);
                let panned = self.pressed.take().is_some_and(|(start, _)| !is_still(start, point));
                if let Some(drag) = self.drag.take().filter(|d| d.moved) {
                    self.drop = self.drop_target(&drag, point).map(|(intent, _)| intent);
                    if self.drop.is_some() {
                        let frame = self.displays[drag.display]
                            .windows
                            .iter()
                            .find(|w| w.data.id == drag.window)
                            .and_then(|w| {
                                self.displays[drag.display]
                                    .captures
                                    .as_ref()?
                                    .captured_frame(w.data.info.sys_id?.as_u32())
                            });
                        drag.indicator.removeFromSuperlayer();
                        self.pending_drop = Some((drag, frame));
                    } else {
                        self.end_drag(drag, true);
                    }
                } else if (matches!(press, Target::Window(_))
                    || self.displays[self.active].target_at(point) == press)
                    && !panned
                    && let ControlFlow::Break(action) = self.click(press)
                {
                    return action;
                }
            }
            Input::Click(point) => {
                self.cancel_press();
                let target = self.displays[self.active].target_at(point);
                if let ControlFlow::Break(action) = self.click(target) {
                    return action;
                }
            }
            Input::SwitchWorkspace(ref selector) | Input::MoveToWorkspace(ref selector, _) => {
                use crate::common::config::WorkspaceSelector;
                let d = &self.displays[self.active];
                let current =
                    d.workspaces.iter().position(|ws| ws.index == self.selection.workspace)?;
                let destination = match selector {
                    WorkspaceSelector::Index(index) => {
                        d.workspaces.iter().position(|ws| ws.index == *index)
                    }
                    WorkspaceSelector::Name(name) if name == "next" => {
                        (current + 1 < d.workspaces.len()).then_some(current + 1)
                    }
                    WorkspaceSelector::Name(name) if name == "prev" => current.checked_sub(1),
                    WorkspaceSelector::Name(name) => {
                        d.workspaces.iter().position(|ws| ws.name == *name)
                    }
                }?;
                if matches!(input, Input::MoveToWorkspace(..)) {
                    self.drop = Some(OverviewDrop {
                        window: self.selection.window?,
                        workspace: d.workspaces[destination].workspace_id,
                        target: None,
                        frame: d
                            .windows
                            .iter()
                            .find(|w| Some(w.data.id) == self.selection.window)
                            .and_then(|w| floating_drop_frame(d, w, &d.workspaces[destination])),
                    });
                    if matches!(input, Input::MoveToWorkspace(_, true)) {
                        self.select_workspace(destination);
                    }
                } else {
                    self.select_workspace(destination);
                }
            }
            Input::MoveNode(direction) | Input::ConsumeOrExpel(direction) => {
                use crate::layout_engine::WindowDropAction;
                let d = &self.displays[self.active];
                let source = d.windows.iter().find(|w| Some(w.data.id) == self.selection.window)?;
                let workspace =
                    d.workspaces.iter().find(|ws| ws.index == source.workspace_index)?;
                self.drop = Some(OverviewDrop {
                    window: source.data.id,
                    workspace: workspace.workspace_id,
                    target: Some((source.data.id, match input {
                        Input::ConsumeOrExpel(_) => WindowDropAction::ConsumeOrExpel(direction),
                        _ => WindowDropAction::Move(direction),
                    })),
                    frame: None,
                });
            }
            Input::Up | Input::Down | Input::WorkspaceSteps(_) => {
                let d = &mut self.displays[self.active];
                let current = d
                    .workspaces
                    .iter()
                    .position(|ws| ws.index == self.selection.workspace)
                    .unwrap_or(0);
                let steps = match input {
                    Input::Up => -1,
                    Input::Down => 1,
                    Input::WorkspaceSteps(steps) => steps,
                    _ => unreachable!(),
                };
                let next = (current as i64)
                    .saturating_add(steps)
                    .clamp(0, d.workspaces.len() as i64 - 1) as usize;
                self.select_workspace(next);
            }
            Input::Left | Input::Right | Input::Cycle(_) | Input::WindowSteps(_) => {
                let d = &self.displays[self.active];
                let ws = d.workspaces.iter().find(|ws| ws.index == self.selection.workspace)?;
                let windows: Vec<_> = ws
                    .windows
                    .iter()
                    .filter_map(|window| {
                        d.windows.iter().position(|scene| scene.data.id == window.id)
                    })
                    .collect();
                if windows.is_empty() {
                    return None;
                }
                let current = windows
                    .iter()
                    .position(|&index| Some(d.windows[index].data.id) == self.selection.window);
                let steps = match input {
                    Input::Right | Input::Cycle(true) => 1,
                    Input::WindowSteps(steps) => steps,
                    _ => -1,
                };
                let count = windows.len() as i64;
                let stop_at_edge = self.prevent_wrapping && !matches!(input, Input::Cycle(_));
                let next = if stop_at_edge {
                    let start = current.map_or(if steps < 0 { count } else { -1 }, |i| i as i64);
                    start.saturating_add(steps).clamp(0, count - 1)
                } else {
                    match current {
                        Some(index) => (index as i64 + steps % count).rem_euclid(count),
                        None => (steps - steps.signum()).rem_euclid(count),
                    }
                } as usize;
                if stop_at_edge && current == Some(next) {
                    return None;
                }
                self.select(windows[next]);
            }
            _ => {}
        }
        let d = &self.displays[self.active];
        let selected_in_view = d
            .workspace(self.selection.workspace)
            .and_then(|ws| d.region(ws.workspace_id))
            .is_some_and(|region| {
                intersects(
                    d.camera.frame(region.bounds),
                    CGRect::new(CGPoint::ZERO, d.bounds.size),
                )
            });
        if !selected_in_view
            && (matches!(input, Input::Scroll { .. } | Input::Pan(_))
                || (matches!(input, Input::PointerDrag(_)) && self.drag.is_none()))
        {
            let center = d
                .camera
                .unproject(CGPoint::new(d.bounds.size.width / 2., d.bounds.size.height / 2.));
            if let Some(ws) = d.workspaces.iter().min_by(|a, b| {
                d.distance_to_band(a, center).total_cmp(&d.distance_to_band(b, center))
            }) && ws.index != self.selection.workspace
            {
                self.change_selection(d.workspace_selection(ws));
            }
        }
        if !matches!(input, Input::Move(_) | Input::PointerDown(_))
            && !(matches!(input, Input::PointerDrag(_)) && self.drag.is_some())
        {
            let d = &mut self.displays[self.active];
            d.request_camera_frame();
        }
        for d in &mut self.displays {
            if d.motion.as_ref().is_some_and(|motion| !motion.submitted) {
                d.apply_camera(d.applied.map_or(1., |(_, opacity)| opacity));
            }
        }
        None
    }

    fn pan_to(&mut self, point: CGPoint) {
        if let Some((start, camera)) = self.pressed {
            let d = &mut self.displays[self.active];
            d.camera = Camera {
                zoom: camera.zoom,
                position: CGPoint::new(
                    camera.position.x - (point.x - start.x) / camera.zoom,
                    camera.position.y - (point.y - start.y) / camera.zoom,
                ),
            };
            d.policy_dirty = true;
        }
    }

    fn move_drag(&mut self, point: CGPoint) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        drag.pending = false;
        if !drag.moved && is_still(drag.start, point) {
            self.drag = Some(drag);
            return;
        }
        drag.point = point;
        let destination = self
            .displays
            .iter()
            .position(|d| contains(d.bounds, point))
            .unwrap_or(drag.destination);
        let d = &self.displays[destination];
        let zoom = d.camera.zoom;
        let frame = rect(
            point.x - d.bounds.origin.x - (drag.anchor.x - drag.original.origin.x) * zoom,
            point.y - d.bounds.origin.y - (drag.anchor.y - drag.original.origin.y) * zoom,
            drag.original.size.width * zoom,
            drag.original.size.height * zoom,
        );
        if !drag.moved || destination != drag.destination {
            self.show_cursor(Cursor::ClosedHand);
            drag.canvas = None;
            drag.overlay.setFrame(CGRect::new(CGPoint::ZERO, d.bounds.size));
            d.root.addSublayer(&drag.overlay);
            let mut canvas = cgs::compositor::preview::PreviewLayer::new();
            if let Some(owner) = &self.displays[drag.display].captures
                && let Some(w) =
                    self.displays[drag.display].windows.iter().find(|w| w.data.id == drag.window)
                && let Some((id, _)) = w.source()
                && let Some(frame) = owner.captured_frame(id)
            {
                canvas.set_surface_frame(&frame);
            }
            canvas.layer().setBackgroundColor(Some(&color(0.10, 0.105, 0.115, 1.)));
            canvas.layer().setMasksToBounds(true);
            canvas.layer().setCornerRadius(10. * zoom);
            canvas.layer().setBorderWidth(2.5);
            canvas.layer().setBorderColor(Some(&NSColor::controlAccentColor().CGColor()));
            canvas.layer().setFrame(frame);
            drag.overlay.addSublayer(canvas.layer());
            drag.canvas = Some(canvas);
            drag.overlay.addSublayer(&drag.badge);
            let source = &mut self.displays[drag.display];
            source.dragged = Some(drag.window);
            source.invalidate_scene();
            source.apply_camera(1.);
        } else if let Some(canvas) = &drag.canvas {
            canvas.layer().setFrame(frame);
        }
        if let Some((intent, marker)) = self.drop_target(&drag, point) {
            self.displays[destination].root.addSublayer(&drag.indicator);
            drag.indicator.setFrame(marker);
            drag.indicator.setHidden(false);
            if let Some(region) =
                self.displays[destination].regions.iter().find(|r| r.id == intent.workspace)
            {
                region.label.setOpacity(1.);
            }
        } else {
            drag.indicator.setHidden(true);
        }
        self.displays[destination].request_camera_frame();
        drag.moved = true;
        drag.destination = destination;
        drag.frame = frame;
        drag.badge.setPosition(CGPoint::new(frame.origin.x, frame.origin.y - 30.));
        drag.badge.setHidden(false);
        self.drag = Some(drag);
    }

    /// Act on a click. Breaks with the outcome when that leaves the overview.
    fn click(&mut self, target: Target) -> ControlFlow<Option<OverviewAction>> {
        let d = &self.displays[self.active];
        let workspace = |id| d.workspaces.iter().position(|ws| ws.workspace_id == id);
        match target {
            Target::Toolbar(item) => {
                let action = match item {
                    0 => Input::ZoomStep(-1),
                    1 => Input::ZoomStep(0),
                    2 => Input::ZoomStep(1),
                    3 => Input::FitWorkspace,
                    4 => Input::FitAllWorkspaces,
                    5 => return ControlFlow::Break(self.activate(false)),
                    _ => return ControlFlow::Break(self.activate(true)),
                };
                self.camera_command(&action, false);
            }
            Target::Label(id) => {
                if let Some(index) = workspace(id) {
                    self.select_workspace(index);
                }
            }
            Target::Window(id) => {
                if let Some(index) = d.windows.iter().position(|w| w.data.id == id) {
                    self.select(index);
                    return ControlFlow::Break(self.activate(false));
                }
            }
            Target::Ground(id) => {
                if let Some(index) = id.and_then(workspace) {
                    self.select_workspace(index);
                    return ControlFlow::Break(self.activate(false));
                }
            }
        }
        ControlFlow::Continue(())
    }

    /// Call off the button press in progress.
    fn cancel_press(&mut self) {
        self.press = None;
        self.pressed = None;
        if let Some(drag) = self.drag.take() {
            self.end_drag(drag, true);
        }
    }

    fn end_drag(&mut self, mut drag: Drag, _cancel: bool) {
        self.show_cursor(Cursor::Arrow);
        drag.indicator.removeFromSuperlayer();
        drag.overlay.removeFromSuperlayer();
        drag.canvas = None;
        if let Some(d) = self.displays.get_mut(drag.display) {
            d.dragged = None;
            d.reconcile();
            d.apply_camera(1.);
        }
    }

    pub(crate) fn toggle(&mut self) {
        let _tx = LayerTransaction::disabled().flush_on_commit();
        if matches!(self.phase, Phase::Exiting { .. }) {
            self.reopen();
        } else {
            self.activate(true);
        }
    }

    fn drop_target(&self, drag: &Drag, point: CGPoint) -> Option<(OverviewDrop, CGRect)> {
        let Some(destination) = self.displays.iter().position(|d| contains(d.bounds, point)) else {
            return None;
        };
        let d = &self.displays[destination];
        let world = d.camera.unproject(d.local(point));
        let ws = d
            .workspace_label_at(d.local(point))
            .and_then(|id| d.workspaces.iter().find(|w| w.workspace_id == id))
            .or_else(|| {
                d.workspaces.iter().min_by(|a, b| {
                    d.distance_to_band(a, world).total_cmp(&d.distance_to_band(b, world))
                })
            });
        let Some(ws) = ws else {
            return None;
        };
        let source = &self.displays[drag.display];
        let Some(w) = source.windows.iter().find(|w| w.data.id == drag.window) else {
            return None;
        };
        // Rift does not place such a window, so it could not land.
        if !w.data.reason.is_placed() {
            return None;
        }
        let region = d.region(ws.workspace_id)?;
        if w.data.is_floating && w.workspace == ws.workspace_id {
            if destination != drag.display {
                return None;
            }
            let moved = CGPoint::new(world.x - drag.anchor.x, world.y - drag.anchor.y);
            let (frame, marker) =
                preview_grid::reposition(w.desktop, moved, region.band, ws.display_frame);
            return Some((
                OverviewDrop {
                    window: drag.window,
                    workspace: ws.workspace_id,
                    target: None,
                    frame: Some(frame),
                },
                d.camera.frame(marker),
            ));
        }
        let target = crate::actor::drag::hit_test_projected(&region.drops, drag.window, world);
        let action = target.map(|t| (t.window, t.action));
        let marker = target.map_or(region.band, |t| {
            let mut frame = t.frame;
            let line = 2. / d.camera.zoom;
            match t.action {
                crate::layout_engine::WindowDropAction::Insert(
                    crate::layout_engine::Direction::Left,
                ) => frame.size.width = line,
                crate::layout_engine::WindowDropAction::Insert(
                    crate::layout_engine::Direction::Right,
                ) => {
                    frame.origin.x += frame.size.width - line;
                    frame.size.width = line;
                }
                crate::layout_engine::WindowDropAction::Insert(
                    crate::layout_engine::Direction::Up,
                ) => frame.size.height = line,
                crate::layout_engine::WindowDropAction::Insert(
                    crate::layout_engine::Direction::Down,
                ) => {
                    frame.origin.y += frame.size.height - line;
                    frame.size.height = line;
                }
                _ => {}
            }
            frame
        });
        Some((
            OverviewDrop {
                window: drag.window,
                workspace: ws.workspace_id,
                target: if w.data.is_floating { None } else { action },
                frame: floating_drop_frame(source, w, ws),
            },
            d.camera.frame(marker),
        ))
    }

    pub(crate) fn pump_previews(&mut self) {
        if !self.displays.iter().any(|d| {
            d.capture_dirty.load(Ordering::Acquire)
                || d.clock.as_ref().is_some_and(|clock| clock.has_update())
                || d.motion.as_ref().is_some_and(|m| m.completed.load(Ordering::Acquire))
        }) {
            return;
        }
        let _tx = LayerTransaction::disabled();
        let now = Instant::now();
        if let Phase::Waiting(start) = self.phase {
            // Reading retained frames does not pump captures or initialize streams.
            // Test readiness against this wake's content, not the previous tick.
            for d in &mut self.displays {
                if let Some(captures) = &mut d.captures {
                    // Cold captures must import their completed samples before
                    // readiness is evaluated. Warm sessions need no pump here.
                    if !d.windows.iter().any(|w| w.preview.has_frame()) {
                        if let Err(error) = captures.pump() {
                            tracing::warn!(?error, "Spatial capture startup failed");
                        }
                    }
                    for w in &mut d.windows {
                        if let Some((id, pid)) = w.source()
                            && let Some(frame) = captures.captured_frame(id)
                            && frame.process_id() == pid
                            && w.set_frame(&frame)
                        {
                            w.shadow.setOpacity(1.);
                        }
                    }
                }
            }
            let ready = self.displays.iter().all(|d| {
                let view = CGRect::new(CGPoint::ZERO, d.bounds.size);
                let mut shown = d.windows.iter().filter(|w| {
                    w.placed.is_some_and(|frame| intersects(d.camera.frame(frame), view))
                        && w.source().is_some()
                });
                // No window on screen: nothing to wait for.
                d.captures.is_none()
                    || shown.clone().next().is_none()
                    || shown.any(|w| w.preview.has_frame())
            });
            // Wallpaper capture must never delay the opening transition.
            if ready || now.duration_since(start) > Duration::from_secs(2) {
                tracing::debug!(
                    preview_wait_ms = start.elapsed().as_secs_f64() * 1000.,
                    ready,
                    "Overview opening submitted"
                );
                self.begin_entering();
            }
        }
        let decorations = match self.phase {
            Phase::Waiting(_) | Phase::Exiting { target_ready: true, .. } => 0.,
            _ => 1.,
        };
        let drag_frame =
            self.displays.iter().any(|d| d.clock.as_ref().is_some_and(|c| c.has_update()));
        if drag_frame && let Some(point) = self.drag.as_ref().filter(|d| d.pending).map(|d| d.point)
        {
            self.move_drag(point);
        }
        if drag_frame
            && let Some(drag) = &mut self.drag
            && drag.moved
        {
            let d = &mut self.displays[drag.destination];
            let y = d.local(drag.point).y;
            let edge = 64.;
            let velocity = if !contains(d.bounds, drag.point) {
                0.
            } else if y < edge {
                -((edge - y) / edge).clamp(0., 1.)
            } else {
                ((y - d.bounds.size.height + edge) / edge).clamp(0., 1.)
            };
            let elapsed = now.duration_since(drag.last_tick).as_secs_f64().min(0.05);
            drag.last_tick = now;
            if velocity != 0. {
                d.camera.position.y += velocity * 700. * elapsed / d.camera.zoom;
                d.policy_dirty = true;
                d.apply_camera(decorations);
                if let Some(clock) = &d.clock {
                    clock.set_paused(false);
                }
                let point = drag.point;
                self.move_drag(point);
            }
        }
        let mut submitted = false;
        for d in &mut self.displays {
            let tick = d.clock.as_ref().and_then(|clock| clock.latest());
            let completed = d.motion.as_ref().is_some_and(|m| m.completed.load(Ordering::Acquire));
            if completed || tick.is_some() {
                d.sample(now);
            }
            if completed
                || d.motion.as_ref().is_some_and(|m| !m.submitted)
                || d.applied.is_none()
                || tick.is_some() && d.motion.is_none()
            {
                submitted |= d.motion.as_ref().is_some_and(|motion| !motion.submitted);
                d.apply_camera(decorations);
                if matches!(self.phase, Phase::Exiting { .. }) {
                    d.focus_ring.setHidden(true);
                }
            }
            if let Some(clock) = &d.clock {
                clock.set_paused(
                    (d.motion.as_ref().is_some_and(|m| m.submitted)
                        || d.motion.is_none()
                            && !matches!(self.phase, Phase::Waiting(_) | Phase::Exiting { .. })
                            && d.camera_input.elapsed() > Duration::from_millis(100))
                        && self.pressed.is_none()
                        && !self.drag.as_ref().is_some_and(|drag| {
                            drag.moved && contains(d.bounds, drag.point) && {
                                let y = d.local(drag.point).y;
                                y < 64. || y > d.bounds.size.height - 64.
                            }
                        }),
                );
            }
        }
        // Commit motion before source policy changes or capture pumping can block.
        // A new animation must reach the custom CAContext before capture work.
        // Subsequent display ticks only commit decoration changes normally.
        drop(if submitted {
            _tx.flush_on_commit()
        } else {
            _tx
        });
        let _tx = LayerTransaction::disabled();
        for d in &mut self.displays {
            // Existing IOSurfaces keep updating during motion. Stream resizing
            // and snapshot/live policy changes wait until the camera settles.
            if !matches!(self.phase, Phase::Waiting(_) | Phase::Exiting { .. })
                && d.motion.is_none()
            {
                d.update_sources(d.selection.window, false);
            }
            if !matches!(self.phase, Phase::Exiting { .. })
                && d.capture_dirty.swap(false, Ordering::AcqRel)
                && let Some(m) = &mut d.captures
            {
                if let Err(e) = m.pump() {
                    tracing::warn!(?e, "Spatial capture update failed");
                }
                for w in &mut d.windows {
                    if let Some((id, _)) = w.source()
                        && let Some(frame) = m.captured_frame(id)
                        && w.set_frame(&frame)
                    {
                        w.shadow.setOpacity(1.);
                    }
                }
            }
        }
        for drag in self.drag.iter_mut().chain(self.pending_drop.iter_mut().map(|(d, _)| d)) {
            if let Some(canvas) = &mut drag.canvas
                && let Some(owner) = &self.displays[drag.display].captures
                && let Some(w) =
                    self.displays[drag.display].windows.iter().find(|w| w.data.id == drag.window)
                && let Some((id, _)) = w.source()
                && let Some(frame) = owner.captured_frame(id)
            {
                canvas.set_surface_frame(&frame);
            }
        }
        if let Some(drag) = &self.drag
            && drag.moved
        {
            drag.badge
                .setPosition(CGPoint::new(drag.frame.origin.x, drag.frame.origin.y - 30.));
            drag.badge.setHidden(false);
        }
        if matches!(self.phase, Phase::Entering) && self.displays.iter().all(|d| d.motion.is_none())
        {
            self.phase = Phase::Overview;
        }
    }

    pub(crate) fn handoff_ready(&mut self) -> bool {
        let Phase::Exiting { start, .. } = self.phase else {
            return false;
        };
        if let Some(reveal) = self.reveal {
            // Focus/placement can change during the short dissolve (for
            // example, a late AX acknowledgement). Abort before removing the
            // cover if the desktop no longer matches the verified destination.
            if !self.native_handoff_ready() {
                let _tx = LayerTransaction::disabled().flush_on_commit();
                for d in &self.displays {
                    d.root.removeAnimationForKey(&NSString::from_str("reveal"));
                    d.root.setOpacity(1.);
                }
                self.reveal = None;
            } else {
                return reveal.elapsed().as_secs_f64() >= REVEAL_MOTION;
            }
        }
        // Sample the elapsed-time fallback too: a lost CA completion callback
        // must not leave a submitted motion blocking handoff indefinitely.
        for d in &mut self.displays {
            d.sample(Instant::now());
        }
        if self.displays.iter().any(|d| d.motion.is_some()) {
            return false;
        }
        // Preparation precedes AX focus and frame acknowledgements. Reveal only
        // once native focus and placement agree; failed closes recover below.
        if self.native_handoff_ready() {
            // Geometry and key focus are now verified underneath the cover.
            // A very short render-server dissolve softens stale preview pixels
            // and native chrome differences without timing native placement.
            if let Some(exit) = &self.exit {
                tracing::debug!(
                    reveal_delay_ms =
                        (exit.start.elapsed().as_secs_f64() - exit.duration).max(0.) * 1000.,
                    "Overview native handoff ready"
                );
            }
            let _tx = LayerTransaction::disabled().flush_on_commit();
            for d in &self.displays {
                fade(&d.root, 0.);
                // Use the existing display clock only for this short verified
                // reveal tail. Automatic camera motion remains clock-paused.
                if let Some(clock) = &d.clock {
                    clock.set_paused(false);
                }
            }
            self.reveal = Some(Instant::now());
            return false;
        }
        // A failed/rejected geometry reply must not trap input forever, and a
        // timeout alone cannot justify revealing parked windows. Cancel the
        // close and refresh from the reactor so another selection can succeed.
        if start.elapsed().as_secs_f64() >= HANDOFF_RECOVERY {
            tracing::warn!("Overview handoff did not converge; restoring interactive overview");
            self.recover_handoff();
        }
        false
    }

    pub(crate) fn focus_outcome(&mut self, stamp: Instant, focused: bool) -> bool {
        if let Phase::Exiting { start, focus_ready, .. } = &mut self.phase
            && *start == stamp
        {
            if focused {
                *focus_ready = true;
                return true;
            } else {
                self.recover_handoff();
            }
        }
        false
    }

    fn recover_handoff(&mut self) {
        let _tx = LayerTransaction::disabled().flush_on_commit();
        self.reopen();
    }

    fn native_handoff_ready(&self) -> bool {
        let Phase::Exiting {
            window,
            target_ready,
            focus_ready,
            ..
        } = self.phase
        else {
            return false;
        };
        if !target_ready || !focus_ready || self.displays.iter().any(|d| d.motion.is_some()) {
            return false;
        }
        let d = &self.displays[self.active];
        let ids: Vec<_> = d
            .windows
            .iter()
            .filter(|w| {
                Some(w.data.id) == window
                    || self.exit.as_ref().is_some_and(|exit| {
                        exit.outgoing.contains(&w.data.id)
                            || exit.target.frames.iter().any(|(id, _)| *id == w.data.id)
                    })
            })
            .filter_map(|w| w.data.info.sys_id)
            .collect();
        let native: std::collections::HashMap<_, _> = if ids.is_empty() {
            Default::default()
        } else {
            get_windows(&ids).into_iter().map(|info| (info.id, info)).collect()
        };
        let mut ordered = std::collections::HashMap::new();
        let mut is_ordered = |id| {
            *ordered
                .entry(id)
                .or_insert_with(|| crate::sys::window_server::window_is_ordered_in(id))
        };
        if let Some(exit) = &self.exit {
            if exit.start.elapsed().as_secs_f64() < exit.duration {
                return false;
            }
            // A focused window alone is insufficient: its neighbours may still be
            // moving out of parking positions on other app threads.
            let workspace = d.workspaces.iter().find(|ws| ws.workspace_id == exit.target.workspace);
            let local = workspace
                .is_some_and(|ws| ws.display_uuid.as_deref() == Some(&d.info.display_uuid));
            for &(id, frame) in &exit.target.frames {
                let visible = workspace.is_some_and(|ws| {
                    !crate::model::hidden_window_placement::HiddenWindowPlacement::is_hidden(
                        ws.display_frame,
                        frame,
                        &[],
                    )
                });
                if !visible {
                    continue;
                }
                let Some(w) = d.windows.iter().find(|w| w.data.id == id) else {
                    continue;
                };
                let Some(sys_id) = w.data.info.sys_id else {
                    return false;
                };
                let Some(native) = native.get(&sys_id) else {
                    continue;
                };
                if native.pid != id.pid {
                    continue;
                }
                if !is_ordered(sys_id) {
                    return false;
                }
                if local {
                    let in_world = |frame: CGRect| {
                        CGRect::new(d.camera.unproject(d.local(frame.origin)), frame.size)
                    };
                    if !align_exit_preview(
                        &w.shadow,
                        w.world,
                        in_world(frame),
                        in_world(native.frame),
                        self.reveal.is_some(),
                    ) {
                        return false;
                    }
                } else if !exit_origin_matches(frame, native.frame) {
                    return false;
                }
            }
            for &id in &exit.outgoing {
                let native = d
                    .windows
                    .iter()
                    .find(|w| w.data.id == id)
                    .and_then(|w| w.data.info.sys_id)
                    .and_then(|id| native.get(&id))
                    .filter(|info| is_ordered(info.id));
                if let Some(native) = native.filter(|w| w.pid == id.pid) {
                    let width = native.frame.max().x.min(d.bounds.max().x)
                        - native.frame.min().x.max(d.bounds.min().x);
                    let height = native.frame.max().y.min(d.bounds.max().y)
                        - native.frame.min().y.max(d.bounds.min().y);
                    if width > 1. && height > 1. {
                        return false;
                    }
                }
            }
        }
        let aligned = window.is_none_or(|id| {
            let Some(w) = d.windows.iter().find(|w| w.data.id == id) else {
                return true;
            };
            let Some(sys_id) = w.data.info.sys_id else {
                return false;
            };
            let Some(native) = native.get(&sys_id) else {
                return false;
            };
            if native.pid != id.pid || !is_ordered(sys_id) {
                return false;
            }
            let Some(ws) = d.workspaces.iter().find(|ws| ws.workspace_id == w.workspace) else {
                return false;
            };
            // Ordered-in geometry does not prove this app is in front. Wait
            // for native key focus too; never expose the previously focused app
            // while an asynchronous AX raise is still in flight.
            if crate::sys::window_server::key_focused_window(ws.space) != Some(id) {
                return false;
            }
            if ws.display_uuid.as_deref() != Some(&d.info.display_uuid) {
                return intersects(native.frame, ws.display_frame);
            }
            let preview = d.camera.frame(w.shadow.frame());
            let tolerance = 1.;
            (preview.origin.x + d.bounds.origin.x - native.frame.origin.x).abs() <= tolerance
                && (preview.origin.y + d.bounds.origin.y - native.frame.origin.y).abs() <= tolerance
                && (preview.size.width - native.frame.size.width).abs() <= tolerance
                && (preview.size.height - native.frame.size.height).abs() <= tolerance
        });
        aligned
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn overview_handoff_aligns_an_app_adjusted_size_under_the_cover() {
        let _tx = LayerTransaction::disabled();
        let world = rect(100., 200., 640., 480.);
        let planned = rect(420., 300., 800., 600.);
        let resized = rect(420., 300., 900., 540.);
        let preview = layer(world, 2.);
        preview.setTransform(exit_transform(world, planned));

        assert!(!align_exit_preview(&preview, world, planned, resized, true));
        assert_eq!(preview.frame(), planned);
        assert!(align_exit_preview(&preview, world, planned, resized, false));
        assert_eq!(preview.frame(), resized);
        assert!(align_exit_preview(&preview, world, planned, resized, true));
        let still_parked = rect(420., 900., 900., 540.);
        assert!(!align_exit_preview(
            &preview,
            world,
            planned,
            still_parked,
            false
        ));
        assert_eq!(preview.frame(), resized);
    }

    fn cached_desktop_backgrounds(appearance: &str) -> DesktopBackgrounds {
        DesktopBackgrounds {
            appearance: Some(NSString::from_str(appearance)),
            generation: 2,
            entries: [1, 2]
                .into_iter()
                .map(|display_id| DesktopBackground {
                    display_id,
                    size: CGSize::new(1920., 1080.),
                    scale: 1.,
                    wallpaper: Some(objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(
                        "/System/Library/Desktop Pictures/Wallpaper.heic",
                    ))),
                    generation: u64::from(display_id),
                    snapshot: None,
                    image: None,
                })
                .collect(),
            ..DesktopBackgrounds::default()
        }
    }

    #[test]
    fn desktop_background_appearance_change_invalidates_every_display() {
        for (before, after) in [
            ("NSAppearanceNameAqua", "NSAppearanceNameDarkAqua"),
            ("NSAppearanceNameDarkAqua", "NSAppearanceNameAqua"),
        ] {
            let mut backgrounds = cached_desktop_backgrounds(before);
            backgrounds.sync_appearance(NSString::from_str(after));
            assert!(backgrounds.entries.is_empty(), "{before} -> {after}");
            assert_eq!(backgrounds.appearance, Some(NSString::from_str(after)));
            // A late capture from the previous appearance must not populate the new cache.
            assert!(backgrounds.ready(1, 1).is_none());
            assert_eq!(backgrounds.generation, 2);
        }
    }

    #[test]
    fn desktop_background_unchanged_appearance_keeps_cached_displays() {
        for appearance in ["NSAppearanceNameAqua", "NSAppearanceNameDarkAqua"] {
            let mut backgrounds = cached_desktop_backgrounds(appearance);
            backgrounds.sync_appearance(NSString::from_str(appearance));
            assert_eq!(backgrounds.entries.len(), 2);
            assert_eq!(backgrounds.generation, 2);
        }
    }

    #[test]
    fn workspace_labels_enter_at_their_target_and_visible_labels_follow_motion() {
        let _tx = LayerTransaction::disabled();
        let label = layer(rect(0., 0., 120., 28.), 1.);
        let camera = Camera {
            position: CGPoint::ZERO,
            zoom: 1.,
        };
        let motion = Motion {
            from: camera,
            to: camera,
            start: Instant::now(),
            duration: 0.18,
            curve: MotionCurve::Enter,
            submitted: true,
            completed: Arc::default(),
        };
        let position = NSString::from_str("position");
        for (y, hidden, opacity, animates) in [
            (75., false, 0., false),
            (150., false, 1., true),
            (225., true, 1., false),
        ] {
            label.setHidden(hidden);
            label.setOpacity(opacity);
            let target = CGPoint::new(200., y);
            place_workspace_label(&label, target, Some(&motion));
            assert_eq!(label.position(), target);
            assert_eq!(unsafe { label.animationForKey(&position) }.is_some(), animates);
        }
    }

    #[test]
    fn cancelled_compositor_animation_wakes_paused_presenter_once() {
        let completed = Arc::new(AtomicBool::new(false));
        let (wake, mut events) = crate::actor::channel();
        let delegate = CameraCompletion::alloc().set_ivars((completed.clone(), Some(wake)));
        let delegate: Retained<CameraCompletion> =
            unsafe { objc2::msg_send![super(delegate), init] };
        let animation = CAAnimation::animation();
        for finished in [false, true, false] {
            let _: () = unsafe {
                objc2::msg_send![&*delegate, animationDidStop: &*animation, finished: finished]
            };
        }
        assert!(completed.load(Ordering::Acquire));
        assert!(matches!(
            events.try_recv().unwrap().1,
            crate::actor::mission_control::Event::PumpPreviews
        ));
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn zoom_keeps_pointer_world_position_and_picking_consistent() {
        let mut c = Camera {
            position: CGPoint::new(-100., 50.),
            zoom: 0.5,
        };
        c.zoom_at(2., CGPoint::new(200., 100.));
        assert_eq!(c, Camera {
            position: CGPoint::new(100., 150.),
            zoom: 1.
        });
        assert_eq!(c.unproject(CGPoint::new(200., 100.)), CGPoint::new(300., 250.));
        assert!(contains(
            rect(280., 230., 40., 40.),
            c.unproject(CGPoint::new(200., 100.))
        ));
        let motion = Motion {
            from: Camera {
                position: CGPoint::new(-100., 50.),
                zoom: 0.5,
            },
            to: c,
            start: Instant::now(),
            duration: 0.3,
            curve: MotionCurve::Enter,
            submitted: false,
            completed: Arc::new(AtomicBool::new(false)),
        };
        // The compositor transform must preserve the same zoom pivot at both cadences.
        for frame in 1..36 {
            let camera =
                motion.sample(motion.start + Duration::from_secs_f64(frame as f64 / 120.)).0;
            let transform = camera.transform();
            assert!((300. * transform.m11 + transform.m41 - 200.).abs() < 1e-9);
            assert!((250. * transform.m22 + transform.m42 - 100.).abs() < 1e-9);
            let point = camera.project(CGPoint::new(300., 250.));
            assert!(
                (point.x - 200.).abs() < 1e-9 && (point.y - 100.).abs() < 1e-9,
                "animated zoom moved its pivot: {point:?}"
            );
        }
        c.zoom_at(0.5, CGPoint::new(200., 100.));
        assert_eq!(c, Camera {
            position: CGPoint::new(-100., 50.),
            zoom: 0.5
        });
    }
    #[test]
    fn camera_fit_preserves_world_aspect_and_leaves_controls_clear() {
        for (world, viewport, expected_zoom) in [
            (
                rect(-600., 200., 2400., 1600.),
                CGSize::new(1200., 900.),
                1088. / 2400.,
            ),
            (
                rect(100., -200., 1160., 3000.),
                CGSize::new(1920., 1080.),
                920. / 3000.,
            ),
        ] {
            let camera = Camera::fit(world, viewport);
            let fitted = camera.frame(world);
            assert!((camera.zoom - expected_zoom).abs() < 1e-9);
            assert!(fitted.min().x >= 55.999 && fitted.max().x <= viewport.width - 55.999);
            assert!(fitted.min().y >= 47.999 && fitted.max().y <= viewport.height - 79.999);
            assert!(
                (fitted.size.width / fitted.size.height - world.size.width / world.size.height)
                    .abs()
                    < 1e-9
            );
        }
    }
    #[test]
    fn interrupted_motion_starts_from_current_camera_without_overshoot() {
        let start = Instant::now();
        let first = Motion {
            from: Camera {
                position: CGPoint::ZERO,
                zoom: 1.,
            },
            to: Camera {
                position: CGPoint::new(800., 400.),
                zoom: 0.2,
            },
            start,
            duration: 0.3,
            curve: MotionCurve::Enter,
            submitted: false,
            completed: Arc::new(AtomicBool::new(false)),
        };
        let quarter = first.sample(start + Duration::from_millis(75)).0;
        let progress = (quarter.zoom - first.from.zoom) / (first.to.zoom - first.from.zoom);
        assert!(
            (0.4..0.65).contains(&progress),
            "entry must ease out without an initial lurch"
        );
        let (middle, done) = first.sample(start + Duration::from_millis(120));
        assert!(!done && middle.zoom > 0.2 && middle.zoom < 1.);
        let reverse = Motion {
            from: middle,
            to: first.from,
            start: start + Duration::from_millis(120),
            duration: 0.3,
            curve: MotionCurve::Smooth,
            submitted: false,
            completed: Arc::new(AtomicBool::new(false)),
        };
        assert_eq!(reverse.sample(reverse.start).0, middle);
        let early = reverse.sample(reverse.start + Duration::from_millis(75)).0;
        assert!(
            (early.zoom - middle.zoom) / (first.from.zoom - middle.zoom) < 0.25,
            "focus zoom should accelerate rather than jump most of the way on its first frames"
        );
        let (end, done) = reverse.sample(reverse.start + Duration::from_millis(300));
        assert!(done);
        assert_eq!(end, first.from);

        // Retargets retain forward speed while landing monotonically, including
        // the maximum admitted slope. This protects against a second ease-in
        // pause and against a velocity-preserving curve overshooting its target.
        for slope in [0., 0.5, 1.5, 3.] {
            let retarget = Motion {
                curve: MotionCurve::Retarget(slope),
                completed: reverse.completed.clone(),
                ..reverse
            };
            let mut previous = 0.;
            for step in 0..=300 {
                let camera = retarget.sample(retarget.start + Duration::from_millis(step)).0;
                let progress = (camera.zoom - middle.zoom) / (first.from.zoom - middle.zoom);
                assert!(progress >= previous - 1e-9 && progress <= 1. + 1e-9);
                previous = progress;
            }
            let early = retarget.sample(retarget.start + Duration::from_micros(30)).0;
            let speed = (early.zoom - middle.zoom) / (first.from.zoom - middle.zoom) / 0.0001;
            assert!((speed - slope).abs() < 0.001);
        }
    }

    const MAIN: CGRect = CGRect {
        origin: CGPoint { x: 0., y: 0. },
        size: CGSize { width: 1440., height: 900. },
    };
    const SIDE: CGRect = CGRect {
        origin: CGPoint { x: -1920., y: -200. },
        size: CGSize { width: 1920., height: 1080. },
    };

    fn workspace_id(n: u64) -> crate::model::VirtualWorkspaceId {
        slotmap::KeyData::from_ffi((1 << 32) | n).into()
    }

    fn screen(index: u32, frame: CGRect) -> ScreenInfo {
        ScreenInfo {
            id: crate::sys::screen::ScreenId::new(index),
            frame,
            backing_scale: 1.,
            is_builtin: false,
            display_uuid: format!("display-{index}"),
            name: None,
            space: Some(crate::sys::screen::SpaceId::new(u64::from(index) + 1)),
        }
    }

    fn window(pid: i32, idx: u32, frame: CGRect, floating: bool) -> RuntimeWindowData {
        RuntimeWindowData {
            reason: crate::model::server::PlacementReason::Other,
            opened_size: frame.size,
            layout_frame: None,
            id: WindowId::new(pid, idx),
            is_floating: floating,
            externally_managed: false,
            is_focused: false,
            layout_position: None,
            app_name: Some(format!("App {pid}")),
            info: crate::sys::app::WindowInfo {
                has_native_tabs: false,
                is_standard: true,
                is_root: true,
                is_minimized: false,
                is_resizable: true,
                min_size: None,
                max_size: None,
                title: format!("Window {pid}.{idx}"),
                frame,
                sys_id: Some(crate::sys::window_server::WindowServerId::new(
                    pid as u32 * 100 + idx,
                )),
                bundle_id: None,
                path: None,
                ax_role: None,
                ax_subrole: None,
                ignores_mouse_events: false,
                automatic_float: None,
            },
        }
    }

    fn workspace(
        n: u64,
        index: usize,
        on: &ScreenInfo,
        windows: Vec<RuntimeWindowData>,
    ) -> RuntimeWorkspaceData {
        RuntimeWorkspaceData {
            workspace_id: workspace_id(n),
            focused_window: windows.first().map(|w| w.id),
            display_frame: on.frame,
            space: on.space.unwrap(),
            id: n.to_string(),
            index,
            name: format!("{}", index + 1),
            layout_mode: "bsp".into(),
            floating: false,
            is_active: index == 0,
            display_uuid: Some(on.display_uuid.clone()),
            is_focused: false,
            window_count: windows.len(),
            windows,
        }
    }

    /// Main display: two windows of one browser and an editor under the very same frame,
    /// an empty workspace, and a dense floating one. Side display: two workspaces.
    fn catalog() -> Vec<RuntimeWorkspaceData> {
        let (main, side) = (screen(0, MAIN), screen(1, SIDE));
        let full = rect(0., 25., 1440., 875.);
        vec![
            workspace(1, 0, &main, vec![
                window(900_001, 1, full, false),
                window(900_001, 2, full, false),
                window(900_002, 1, full, false),
            ]),
            workspace(2, 1, &main, vec![]),
            workspace(
                3,
                2,
                &main,
                (1..=14)
                    .map(|i| {
                        let offset = f64::from(i) * 20.;
                        window(900_003, i, rect(offset, offset, 500., 300.), true)
                    })
                    .collect(),
            ),
            workspace(4, 0, &side, vec![window(
                900_004,
                1,
                rect(-1800., 700., 800., 170.),
                true,
            )]),
            workspace(5, 1, &side, vec![
                window(900_005, 1, rect(-1920., -200., 960., 1080.), false),
                window(900_005, 2, rect(-960., -200., 960., 1080.), false),
            ]),
        ]
    }

    fn opened(catalog: &[RuntimeWorkspaceData]) -> OverviewSession {
        // A display without workspaces has no scene, as when the overview opens for real.
        let displays = [(0, MAIN), (1, SIDE)]
            .into_iter()
            .map(|(index, frame)| (screen(index, frame), frame))
            .filter(|(info, _)| catalog.iter().any(|ws| Some(ws.space) == info.space))
            .map(|(info, frame)| {
                let own = catalog.iter().filter(|ws| Some(ws.space) == info.space);
                let background = PreviewLayer::with_layer(layer(frame, 1.));
                DisplayOverview::scene(info.clone(), frame, 1., own.cloned().collect(), background)
            })
            .collect();
        let settings: MissionControlSettings = serde_json::from_str("{}").unwrap();
        let mut session = OverviewSession::with_displays(displays, 0, &settings, false).unwrap();
        session.activate_display(0);
        session.open_fitted();
        session
    }

    fn refreshed(session: &mut OverviewSession, catalog: &[RuntimeWorkspaceData]) {
        let topology: Vec<_> = [(0, MAIN), (1, SIDE)]
            .into_iter()
            .map(|(index, frame)| RuntimeDisplayData {
                info: screen(index, frame),
                is_visible_space: true,
                is_active_space: true,
                is_active_context: index == 0,
                active_space_ids: vec![],
                inactive_space_ids: vec![],
            })
            .collect();
        session.refresh(&topology, catalog, None, &mut DesktopBackgrounds::default());
    }

    /// Where the preview's middle is drawn, in the coordinates the pointer uses.
    fn preview_point(session: &OverviewSession, id: WindowId) -> CGPoint {
        session
            .displays
            .iter()
            .find_map(|d| {
                let w = d.windows.iter().find(|w| w.data.id == id)?;
                let local = d.camera.project(w.world.mid());
                Some(CGPoint::new(
                    local.x + d.bounds.origin.x,
                    local.y + d.bounds.origin.y,
                ))
            })
            .unwrap()
    }

    /// What the overview, opened on the main display with workspaces as a reactor lists them,
    /// lets the user reach of `workspace`: the window a click on each preview opens, every
    /// window the keyboard selects there, and the one Return then opens. No pictures.
    pub(crate) fn reached(
        catalog: &[RuntimeWorkspaceData],
        workspace: crate::model::VirtualWorkspaceId,
    ) -> (Vec<Option<WindowId>>, Vec<WindowId>, Option<WindowId>) {
        let listed: Vec<_> = catalog
            .iter()
            .find(|ws| ws.workspace_id == workspace)
            .map(|ws| ws.windows.iter().map(|w| w.id).collect())
            .unwrap_or_default();
        let session = opened(catalog);
        assert!(session.displays[0].windows.iter().all(|w| w.card.is_some()));
        let clicked = listed
            .iter()
            .map(|&id| {
                let mut session = opened(catalog);
                let point = preview_point(&session, id);
                match click(&mut session, point) {
                    Some(OverviewAction::Activate { selection, .. }) => selection.window,
                    _ => None,
                }
            })
            .collect();
        let mut session = opened(catalog);
        let index = session.displays[0]
            .workspaces
            .iter()
            .position(|ws| ws.workspace_id == workspace)
            .unwrap();
        for _ in 0..catalog.len() {
            match session.selection.workspace.cmp(&index) {
                std::cmp::Ordering::Less => session.input(Input::Down),
                std::cmp::Ordering::Greater => session.input(Input::Up),
                std::cmp::Ordering::Equal => None,
            };
        }
        assert_eq!(session.selection.workspace, index);
        let mut selected = Vec::new();
        for right in (0..3 * listed.len()).map(|step| step < listed.len()) {
            selected.extend(session.selection.window.filter(|id| !selected.contains(id)));
            session.input(if right { Input::Right } else { Input::Left });
        }
        let current = session.selection.window;
        let opened = match session.input(Input::Activate) {
            Some(OverviewAction::Activate { selection, .. }) => selection.window,
            _ => None,
        };
        assert_eq!(opened, current);
        (clicked, selected, opened)
    }

    fn click(session: &mut OverviewSession, point: CGPoint) -> Option<OverviewAction> {
        assert!(session.input(Input::PointerDown(point)).is_none());
        session.input(Input::PointerUp(point))
    }

    fn assert_every_window_is_found(session: &OverviewSession, catalog: &[RuntimeWorkspaceData]) {
        for d in &session.displays {
            let viewport = CGRect::new(CGPoint::ZERO, d.bounds.size);
            let expected: usize = catalog
                .iter()
                .filter(|ws| Some(ws.space) == d.info.space)
                .map(|ws| ws.windows.len())
                .sum();
            assert_eq!(d.windows.len(), expected);
            for (i, w) in d.windows.iter().enumerate() {
                let drawn = d.camera.frame(w.world);
                assert!(contains(viewport, drawn.min()) && contains(viewport, drawn.max()));
                assert!(d.windows[..i].iter().all(|other| !intersects(other.world, w.world)));
                let hit = d.hit(preview_point(session, w.data.id)).map(|i| d.windows[i].data.id);
                assert_eq!(hit, Some(w.data.id));
                assert_eq!(w.shadow.frame(), w.world, "drawn and picked frames must agree");
                let desktop = w.desktop.size;
                let aspect = w.world.size.width / w.world.size.height;
                assert!((aspect - desktop.width / desktop.height).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn floating_previews_fit_their_pictures_and_keep_their_desktop_destinations() {
        let main = screen(0, MAIN);
        let predicted = rect(8., 39., 1904., 1033.);
        let sizes = [CGSize::new(900., 600.), CGSize::new(668., 588.), MAIN.size];
        let rear = WindowId::new(900_002, 2);
        for active in [false, true] {
            let mut tiled = workspace(1, 0, &main, vec![window(900_001, 1, predicted, false)]);
            tiled.is_active = !active;
            let mut floating = workspace(2, 1, &main, vec![
                window(900_002, 1, predicted, true),
                window(900_002, 2, predicted, true),
                window(900_003, 1, MAIN, true),
            ]);
            floating.is_active = active;
            floating.floating = true;
            let catalog = [tiled, floating];
            for activate in [false, true] {
                let mut session = opened(&catalog);
                let d = &mut session.displays[0];
                d.picture_sizes = floating_picture_sizes(catalog.iter(), |ids| {
                    let mut native = get_windows(ids);
                    assert_eq!(native.len(), sizes.len());
                    for ((source, w), size) in native.iter_mut().zip(&catalog[1].windows).zip(sizes)
                    {
                        assert_eq!(Some(source.id), w.info.sys_id);
                        source.pid = w.id.pid;
                        source.frame = CGRect::new(CGPoint::new(-5000., 8000.), size);
                    }
                    native
                });
                d.reconcile();
                d.show_fitted();
                for (w, size) in catalog[1].windows.iter().zip(sizes) {
                    let preview = d.windows.iter().find(|p| p.data.id == w.id).unwrap();
                    let drawn = d.camera.frame(preview.world);
                    let ratio = size.width / size.height;
                    assert!((drawn.size.width / drawn.size.height - ratio).abs() < 1e-6);
                    assert_eq!(preview.desktop, w.info.frame);
                    assert_eq!(preview.shadow.frame(), preview.world);
                    let warm = d
                        .warm_preview_sizes()
                        .find(|p| p.window_id == w.info.sys_id.unwrap().as_u32())
                        .unwrap();
                    assert!((warm.width as f64 - ratio * warm.height as f64).abs() < 2.);
                }
                let tile =
                    d.windows.iter().find(|p| p.data.id == catalog[0].windows[0].id).unwrap();
                let ratio = tile.world.size.width / tile.world.size.height;
                assert!((ratio - predicted.size.width / predicted.size.height).abs() < 1e-6);
                if activate {
                    let point = preview_point(&session, rear);
                    let Some(OverviewAction::Activate { selection, .. }) =
                        click(&mut session, point)
                    else {
                        panic!("the rear preview must open")
                    };
                    assert_eq!(selection.window, Some(rear));
                } else {
                    assert!(matches!(
                        session.input(Input::Dismiss),
                        Some(OverviewAction::Dismiss)
                    ));
                }
                assert!(session.take_drop().is_none());
                assert!(session.displays[0].windows.iter().all(|w| w.desktop == w.data.info.frame));
            }
        }
    }

    #[test]
    fn a_floating_picture_can_resize_without_a_catalog_change() {
        // The test WindowServer returns 800 by 600 for pid 1234.
        let main = screen(0, MAIN);
        let frame = rect(10., 20., 900., 500.);
        let catalog = [workspace(1, 0, &main, vec![window(1234, 1, frame, true)])];
        let mut session = opened(&catalog);
        let d = &mut session.displays[0];
        let w = &catalog[0].windows[0];
        let native = CGSize::new(800., 600.);
        assert_eq!(d.picture_size(w, frame), native);
        let mut other = w.clone();
        other.id = WindowId::new(1235, 1);
        assert_eq!(d.picture_size(&other, frame), frame.size);
        other.info.sys_id = None;
        assert_eq!(d.picture_size(&other, frame), frame.size);
        for height in [0., -1., f64::NAN, f64::INFINITY] {
            d.picture_sizes = floating_picture_sizes(catalog.iter(), |ids| {
                let mut sources = get_windows(ids);
                sources[0].frame.size.height = height;
                sources
            });
            assert_eq!(d.picture_size(w, frame), frame.size);
        }
        d.reconcile();
        let before = d.windows[0].world;
        refreshed(&mut session, &catalog);
        let d = &session.displays[0];
        assert_ne!(d.windows[0].world, before);
        assert_eq!(d.picture_size(w, frame), native);
        assert_eq!(d.windows[0].desktop, frame);
        let size = d.windows[0].world.size;
        assert!((size.width / size.height - native.width / native.height).abs() < 1e-6);
    }

    #[test]
    fn overview_opens_with_every_window_of_both_displays_in_reach() {
        let catalog = catalog();
        let session = opened(&catalog);
        assert_every_window_is_found(&session, &catalog);
        for d in &session.displays {
            assert!(d.regions.windows(2).all(|pair| pair[0].band.max().y < pair[1].band.min().y));
            assert!(
                d.windows.iter().all(|w| w.card.is_some()),
                "no picture yet: show a card"
            );
        }
    }

    #[test]
    fn overview_click_opens_exactly_the_covered_browser_window() {
        let catalog = catalog();
        for idx in [1, 2] {
            let mut session = opened(&catalog);
            let id = WindowId::new(900_001, idx);
            let point = preview_point(&session, id);
            let Some(OverviewAction::Activate { workspace, selection, .. }) =
                click(&mut session, point)
            else {
                panic!("a click must open the window under it");
            };
            assert_eq!((workspace, selection.window), (workspace_id(1), Some(id)));
            assert!(session.take_drop().is_none());
        }
    }

    #[test]
    fn overview_empty_workspace_is_selected_and_opened_like_a_window() {
        let catalog = catalog();
        let mut session = opened(&catalog);
        let d = &session.displays[0];
        let middle = d.camera.project(d.region(workspace_id(2)).unwrap().bounds.mid());
        let Some(OverviewAction::Activate { workspace, selection, .. }) =
            click(&mut session, middle)
        else {
            panic!("an empty workspace must open");
        };
        assert_eq!((workspace, selection.window), (workspace_id(2), None));

        let mut session = opened(&catalog);
        session.input(Input::Down);
        assert_eq!(session.selection, Selection { workspace: 1, window: None });
        let ring = session.displays[0].focus_ring.frame();
        assert_eq!(ring, session.displays[0].region(workspace_id(2)).unwrap().bounds);
    }

    #[test]
    fn overview_keyboard_walks_every_window_without_moving_a_fitted_view() {
        let catalog = catalog();
        let mut session = opened(&catalog);
        session.input(Input::Down);
        session.input(Input::Down);
        let mut seen = vec![session.selection.window.unwrap()];
        for _ in 1..14 {
            session.input(Input::Right);
            seen.push(session.selection.window.unwrap());
        }
        let expected: Vec<_> = catalog[2].windows.iter().map(|w| w.id).collect();
        assert_eq!(seen, expected);
        assert!(session.displays[0].motion.is_none());
        assert_eq!(session.displays[0].camera, session.displays[0].home);
    }

    #[test]
    fn overview_dismiss_changes_nothing() {
        let mut session = opened(&catalog());
        session.input(Input::Down);
        assert!(matches!(
            session.input(Input::Dismiss),
            Some(OverviewAction::Dismiss)
        ));
        assert!(session.take_drop().is_none());
    }

    #[test]
    fn overview_refresh_keeps_the_view_fitted_and_the_other_previews_in_place() {
        let mut catalog = catalog();
        let mut session = opened(&catalog);
        let kept = WindowId::new(900_005, 1);
        let before = preview_point(&session, kept);
        let removed = catalog[0].windows.remove(1);
        catalog[2].windows.push(window(900_006, 1, rect(10., 10., 400., 300.), true));
        refreshed(&mut session, &catalog);
        assert_every_window_is_found(&session, &catalog);
        assert_eq!(preview_point(&session, kept), before);
        assert!(session.displays[0].windows.iter().all(|w| w.data.id != removed.id));

        // A workspace that goes away refits the view instead of leaving a hole.
        catalog.remove(1);
        refreshed(&mut session, &catalog);
        let d = &session.displays[0];
        assert_eq!(d.settled_camera(), d.home);
        assert_eq!(d.regions.len(), 2);
    }

    #[test]
    fn overview_picking_agrees_with_drawing_after_zoom_and_refresh() {
        let mut catalog = catalog();
        let mut session = opened(&catalog);
        let target = WindowId::new(900_003, 9);
        let point = preview_point(&session, target);
        for _ in 0..4 {
            session.input(Input::Zoom {
                point,
                delta: CGPoint::new(0., 60.),
            });
        }
        let d = &session.displays[0];
        assert!(d.camera.zoom > d.home.zoom);
        assert_eq!(d.hit(point).map(|i| d.windows[i].data.id), Some(target));
        catalog[2].windows[0].info.frame.size.width = 700.;
        let zoomed = d.camera;
        refreshed(&mut session, &catalog);
        let d = &session.displays[0];
        assert_eq!(
            d.settled_camera(),
            zoomed,
            "a refresh must not take the view away"
        );
        assert_eq!(d.hit(point).map(|i| d.windows[i].data.id), Some(target));
    }

    #[test]
    fn overview_drag_carries_a_floating_window_to_another_display() {
        let catalog = catalog();
        for zoomed in [false, true] {
            let mut session = opened(&catalog);
            let id = WindowId::new(900_003, 2);
            if zoomed {
                let point = preview_point(&session, id);
                session.input(Input::Zoom {
                    point,
                    delta: CGPoint::new(0., 60.),
                });
                refreshed(&mut session, &catalog);
            }
            let start = preview_point(&session, id);
            let d = &session.displays[1];
            let target = d.camera.project(d.region(workspace_id(5)).unwrap().band.mid());
            let target = CGPoint::new(target.x + SIDE.origin.x, target.y + SIDE.origin.y);
            session.input(Input::PointerDown(start));
            session.input(Input::PointerDrag(target));
            session.input(Input::PointerUp(target));
            let drop = session.take_drop().unwrap();
            assert_eq!((drop.window, drop.workspace), (id, workspace_id(5)));
            assert_eq!(drop.target, None);
            // Same offset from the display's corner, same size: not the preview's size.
            assert_eq!(drop.frame, Some(rect(-1880., -160., 500., 300.)));
        }
    }

    #[test]
    fn overview_drag_within_its_workspace_moves_a_floating_window_on_the_desktop() {
        let catalog = catalog();
        // Cards of different places in the grid move their windows alike.
        for idx in [1, 2, 14] {
            let id = WindowId::new(900_003, idx);
            let before = catalog[2].windows[idx as usize - 1].info.frame;
            let mut session = opened(&catalog);
            let start = preview_point(&session, id);
            let d = &session.displays[0];
            let band = d.camera.frame(d.region(workspace_id(3)).unwrap().band);
            // A tenth of the workspace's width is a tenth of the display's.
            let end = CGPoint::new(start.x + band.size.width / 10., start.y);
            let drag = |session: &mut OverviewSession, end| {
                session.input(Input::PointerDown(start));
                session.input(Input::PointerDrag(end));
            };
            drag(&mut session, end);
            session.input(Input::Dismiss);
            session.input(Input::PointerUp(end));
            assert!(session.take_drop().is_none(), "Escape keeps the window in place");
            drag(&mut session, end);
            session.input(Input::PointerUp(end));
            let drop = session.take_drop().unwrap();
            assert_eq!((drop.window, drop.workspace), (id, workspace_id(3)));
            assert_eq!(drop.target, None);
            let frame = drop.frame.unwrap();
            assert_eq!(frame.size, before.size);
            assert!(
                (frame.origin.x - before.origin.x - 144.).abs() < 0.01,
                "{frame:?}"
            );
            assert!((frame.origin.y - before.origin.y).abs() < 0.01, "{frame:?}");
        }
    }

    #[test]
    fn overview_drag_of_a_tiled_window_targets_the_preview_under_the_pointer() {
        let mut session = opened(&catalog());
        let (source, target) = (WindowId::new(900_001, 1), WindowId::new(900_002, 1));
        let start = preview_point(&session, source);
        let end = preview_point(&session, target);
        session.input(Input::PointerDown(start));
        session.input(Input::PointerDrag(end));
        session.input(Input::PointerUp(end));
        let drop = session.take_drop().unwrap();
        assert_eq!(drop.target.map(|(window, _)| window), Some(target));
        assert_eq!(drop.frame, None);
    }

    #[test]
    fn overview_card_follows_a_title_change() {
        let mut catalog = catalog();
        let shown = |session: &OverviewSession| {
            let card = session.displays[0].windows.iter().find(|w| w.data.id.pid == 900_002);
            let text = card.unwrap().card.as_ref().unwrap().title.string().unwrap();
            text.downcast::<objc2_foundation::NSString>().unwrap().to_string()
        };
        let target = &mut catalog[0].windows[2];
        target.info.sys_id = None;
        target.app_name = Some("Editor".into());
        target.info.title = "First document".into();
        let mut session = opened(&catalog);
        assert_eq!(shown(&session), "First document");
        for (title, caption) in [("Second document", "Second document"), ("", "Editor")] {
            catalog[0].windows[2].info.title = title.into();
            refreshed(&mut session, &catalog);
            assert_eq!(shown(&session), caption);
        }
        // Only the evidence changes: a folder becomes an installer of the same name and back.
        catalog[0].windows[2].info.title = "Daylight".into();
        for (reason, caption) in [
            (
                PlacementReason::Evidence(AutomaticFloat::Installer),
                "Daylight · app installer",
            ),
            (PlacementReason::Other, "Daylight"),
        ] {
            catalog[0].windows[2].reason = reason;
            refreshed(&mut session, &catalog);
            assert_eq!(shown(&session), caption);
        }
    }

    fn right_click(session: &mut OverviewSession, window: WindowId) {
        let point = preview_point(session, window);
        assert!(session.input(Input::BeginPan(point)).is_none());
        // A hand is never quite still.
        let moved = CGPoint::new(point.x + 1., point.y - 1.);
        assert!(session.input(Input::Pan(moved)).is_none());
        assert!(session.input(Input::EndPan(moved)).is_none());
    }

    /// A catalog whose first window is a utility of an app with an identifier.
    fn menu_catalog() -> (Vec<RuntimeWorkspaceData>, WindowId, WindowId) {
        let mut catalog = catalog();
        for window in catalog.iter_mut().flat_map(|ws| &mut ws.windows) {
            window.info.bundle_id = Some(format!("com.example.App{}", window.id.pid));
        }
        // A window of a workspace that is not shown.
        let hidden = &mut catalog[2].windows[3];
        hidden.info.automatic_float = Some(crate::sys::app::AutomaticFloat::FixedSize);
        hidden.reason = PlacementReason::Evidence(crate::sys::app::AutomaticFloat::FixedSize);
        let (hidden, shown) = (hidden.id, catalog[0].windows[1].id);
        (catalog, hidden, shown)
    }

    /// The pointer position of a menu row.
    fn row_point(session: &OverviewSession, row: usize) -> CGPoint {
        let menu = session.menu.as_ref().expect("an open menu");
        let d = session.displays.iter().find(|d| d.info.id.as_u32() == menu.display).unwrap();
        let local = menu.middle_of(row);
        CGPoint::new(local.x + d.bounds.origin.x, local.y + d.bounds.origin.y)
    }

    #[test]
    fn overview_right_click_offers_choices_about_exactly_that_window() {
        let (catalog, hidden, shown) = menu_catalog();
        let mut session = opened(&catalog);
        right_click(&mut session, hidden);
        let menu = session.menu.as_ref().unwrap();
        assert_eq!(menu.window, hidden);
        assert_eq!(session.selection.window, Some(hidden));
        let size = "App 900003: windows that open at 500 × 300";
        assert_eq!(menu.labels(), [
            ("Tile this window", "Only this window, until it closes", true),
            ("Always float windows like this", size, true),
            ("Always tile windows like this", size, true),
            ("Always float this application", "App 900003: all windows", true),
        ]);
        assert!(session.take_choice().is_none());
        let tile = row_point(&session, 0);
        let action = click(&mut session, tile);
        assert!(action.is_none() && session.menu.is_none());
        let desktop = catalog[2].windows[3].info.frame;
        assert_eq!(
            session.take_choice(),
            Some(WindowChoice::Once {
                window: hidden,
                floating: false,
                frame: desktop
            })
        );

        // By keyboard, past the rows that offer nothing for a window like any other.
        right_click(&mut session, shown);
        let offered: Vec<_> =
            session.menu.as_ref().unwrap().labels().iter().map(|row| row.2).collect();
        assert_eq!(offered, [true, false, false, true]);
        session.input(Input::Down);
        session.input(Input::WorkspaceSteps(1));
        assert!(session.input(Input::Activate).is_none());
        let Some(WindowChoice::Always(choice)) = session.take_choice() else {
            panic!("a rule was chosen");
        };
        assert_eq!((choice.window, choice.floating), (shown, true));
        assert_eq!(choice.covers, "App 900001: all windows");
        assert!(matches!(session.phase, Phase::Overview));
        assert!(session.take_drop().is_none());
    }

    #[test]
    fn overview_menu_closes_without_a_choice_and_keeps_the_overview_open() {
        let (catalog, hidden, shown) = menu_catalog();
        let mut closed = catalog.clone();
        closed[2].windows.remove(3);
        let closes: [(&str, &dyn Fn(&mut OverviewSession)); 4] = [
            ("Escape", &|session| {
                assert!(session.input(Input::Dismiss).is_none())
            }),
            ("a click beside it", &|session| {
                let menu = session.menu.as_ref().unwrap().root.frame();
                let beside = CGPoint::new(menu.origin.x - 4., menu.origin.y);
                assert!(click(session, beside).is_none());
            }),
            ("the window closed", &|session| refreshed(session, &closed)),
            ("a drag with the right button", &|session| {
                let camera = session.displays[0].camera;
                let menu = session.menu.as_ref().unwrap().root.frame();
                let beside = CGPoint::new(menu.origin.x - 4., menu.origin.y);
                session.input(Input::BeginPan(beside));
                let end = CGPoint::new(beside.x - 60., beside.y);
                session.input(Input::Pan(end));
                session.input(Input::EndPan(end));
                assert_ne!(session.displays[0].camera, camera, "it still pans");
            }),
        ];
        for (reason, close) in closes {
            let mut session = opened(&catalog);
            right_click(&mut session, hidden);
            assert!(session.menu.is_some(), "{reason}");
            close(&mut session);
            assert!(session.menu.is_none(), "{reason}");
            assert!(session.take_choice().is_none(), "{reason}");
            assert!(matches!(session.phase, Phase::Overview), "{reason}");
        }
        // What does not close it: the shortcut let go, a trackpad under two fingers, a row
        // without a choice and news about another window.
        let mut session = opened(&catalog);
        right_click(&mut session, shown);
        let point = row_point(&session, 1);
        assert!(session.input(Input::HotkeyReleased).is_none());
        let delta = CGPoint::new(0., -3.);
        assert!(session.input(Input::Scroll { point, delta }).is_none());
        assert!(click(&mut session, point).is_none());
        refreshed(&mut session, &closed);
        assert_eq!(session.menu.as_ref().unwrap().window, shown);
        assert!(session.take_choice().is_none());
        // Opening a window leaves no menu behind.
        session.input(Input::Dismiss);
        assert!(matches!(
            session.input(Input::HotkeyReleased),
            Some(OverviewAction::Activate { .. })
        ));
    }

    #[test]
    fn overview_menu_says_why_a_window_floats_or_tiles() {
        use crate::sys::app::AutomaticFloat;
        let (mut catalog, hidden, _) = menu_catalog();
        let rules = vec![AppWorkspaceRule {
            app_id: Some("com.example.app900003".into()),
            floating: Some(true),
            ..Default::default()
        }];
        let mut session = opened(&catalog);
        session.set_rules(rules.clone());
        right_click(&mut session, hidden);
        for (reason, floating, says, free) in [
            (
                PlacementReason::ByHand,
                true,
                "Floats because you floated it.",
                true,
            ),
            (
                PlacementReason::ByHand,
                false,
                "Tiles because you tiled it.",
                true,
            ),
            (
                PlacementReason::Rule,
                true,
                "Floats because of a saved rule. App 900003: all windows.",
                true,
            ),
            // The rule that tiled it is gone or names another title now.
            (
                PlacementReason::Rule,
                false,
                "Tiles because of a saved rule.",
                true,
            ),
            (
                PlacementReason::Evidence(AutomaticFloat::Installer),
                true,
                "Floats because it shows an app installer.",
                true,
            ),
            (PlacementReason::Other, false, "Tiles like other windows.", true),
            (
                PlacementReason::Workspace,
                true,
                "Floats because its workspace floats every window.",
                false,
            ),
            (
                PlacementReason::Unmanaged,
                false,
                "Left alone, as it stays on top or on every Space.",
                false,
            ),
        ] {
            let window = &mut catalog[2].windows[3];
            (window.reason, window.is_floating) = (reason, floating);
            assert_eq!(window_menu::explain(window, &rules), says);
            // The open menu follows the window.
            refreshed(&mut session, &catalog);
            let rows = session.menu.as_ref().unwrap().labels();
            assert_eq!(rows[0].2, free, "{says}");
            assert_eq!(rows[3].2, reason != PlacementReason::Unmanaged, "{says}");
            assert_eq!(
                rows[3].0,
                if rows[3].2 {
                    "✓ Always float this application"
                } else {
                    "Always float this application"
                }
            );
        }
    }

    #[test]
    fn overview_does_not_offer_to_drop_a_window_that_rift_leaves_alone() {
        let mut catalog = catalog();
        let window = &mut catalog[0].windows[1];
        window.reason = PlacementReason::Unmanaged;
        let id = window.id;
        let mut session = opened(&catalog);
        session.input(Input::PointerDown(preview_point(&session, id)));
        let end = preview_point(&session, catalog[2].windows[0].id);
        session.input(Input::PointerDrag(end));
        assert!(session.input(Input::PointerUp(end)).is_none());
        assert!(session.take_drop().is_none() && session.drag.is_none());
    }

    #[test]
    fn overview_ignores_the_release_of_a_canceled_press() {
        let catalog = catalog();
        let (source, target) = (catalog[0].windows[1].id, catalog[2].windows[0].id);
        let mut closed = catalog.clone();
        closed[0].windows.remove(1);
        let cancels: [(&str, &dyn Fn(&mut OverviewSession)); 4] = [
            ("the window closed", &|session| refreshed(session, &closed)),
            ("Escape", &|session| {
                assert!(session.input(Input::Dismiss).is_none())
            }),
            ("zooming", &|session| {
                let point = preview_point(session, target);
                let delta = CGPoint::ZERO;
                session.input(Input::Zoom { point, delta });
            }),
            ("a pan began", &|session| {
                let point = preview_point(session, target);
                session.input(Input::BeginPan(point));
                session.input(Input::EndPan(CGPoint::new(point.x + 20., point.y)));
            }),
        ];
        for (reason, cancel) in cancels {
            let mut session = opened(&catalog);
            session.input(Input::PointerDown(preview_point(&session, source)));
            session.input(Input::PointerDrag(preview_point(&session, target)));
            cancel(&mut session);
            assert!(session.drag.is_none(), "{reason}");
            let end = preview_point(&session, target);
            assert!(session.input(Input::PointerUp(end)).is_none(), "{reason}");
            assert!(session.take_drop().is_none(), "{reason}");
            assert!(matches!(session.phase, Phase::Overview), "{reason}");
            // The next press and a whole click still open what they point at.
            let opens = |action: Option<OverviewAction>| {
                matches!(action, Some(OverviewAction::Activate { selection, .. })
                    if selection.window == Some(target))
            };
            assert!(opens(click(&mut session, end)), "{reason}");
            let mut session = opened(&catalog);
            let point = preview_point(&session, target);
            assert!(opens(session.input(Input::Click(point))), "{reason}");
        }
    }

    #[test]
    fn overview_release_belongs_to_what_was_pressed() {
        let mut catalog = catalog();
        let mut session = opened(&catalog);
        let pressed = catalog[0].windows[0].id;
        let point = preview_point(&session, pressed);
        session.input(Input::PointerDown(point));
        catalog[0].windows.swap(0, 1);
        refreshed(&mut session, &catalog);
        assert_ne!(preview_point(&session, pressed), point);
        assert!(matches!(
            session.input(Input::PointerUp(point)),
            Some(OverviewAction::Activate { selection, .. }) if selection.window == Some(pressed)
        ));
        // A press beside the previews does not open the one it is released over.
        let mut session = opened(&catalog);
        let d = &session.displays[0];
        let label = d.regions[1].label.frame().mid();
        let label = CGPoint::new(label.x + d.bounds.origin.x, label.y + d.bounds.origin.y);
        session.input(Input::PointerDown(label));
        let preview = preview_point(&session, pressed);
        assert!(session.input(Input::PointerUp(preview)).is_none());
        assert!(matches!(session.phase, Phase::Overview));
    }

    #[test]
    fn overview_opens_from_and_closes_onto_the_real_frames() {
        let catalog = catalog();
        let mut session = opened(&catalog);
        for _ in 0..3 {
            for d in &mut session.displays {
                for workspace in d.workspaces.clone() {
                    d.camera = d.desktop_camera(Some(workspace.workspace_id));
                    d.place_windows(Some(workspace.workspace_id), &[], None);
                    let now = Instant::now();
                    for data in &workspace.windows {
                        let w = d.windows.iter().find(|w| w.data.id == data.id).unwrap();
                        let drawn = d.camera.frame(w.shown(now));
                        let native = CGRect::new(d.local(data.info.frame.origin), drawn.size);
                        assert!(drawn.is_within(1e-6, native));
                        assert!(w.shadow.frame().is_within(1e-6, w.shown(now)));
                        assert_eq!(drawn.size, data.info.frame.size);
                    }
                    let viewport = CGRect::new(CGPoint::ZERO, d.bounds.size);
                    let others = d.windows.iter().filter(|w| w.workspace != workspace.workspace_id);
                    for w in others {
                        assert!(!intersects(d.camera.frame(w.shown(now)), viewport));
                    }
                }
            }
            session.open_fitted();
            assert_every_window_is_found(&session, &catalog);
        }
    }

    #[test]
    fn overview_picks_a_preview_where_it_is_drawn_during_the_opening() {
        let mut session = opened(&catalog());
        let d = &mut session.displays[0];
        let start = Instant::now();
        d.place_windows(d.active_workspace(), &[], None);
        let desktop = d.windows[0].shown(start);
        d.show_grid(Some((start, 10., MotionCurve::Enter)));
        let w = &d.windows[0];
        assert!(w.shown(start).is_within(1e-6, desktop));
        let halfway = w.shown(start + Duration::from_secs(1));
        assert!(!halfway.is_within(1., desktop) && !halfway.is_within(1., w.world));
        assert_eq!(w.shown(start + Duration::from_secs(10)), w.world);
    }

    #[test]
    fn overview_places_scrolled_windows_where_the_screen_shows_them() {
        let on = screen(0, MAIN);
        let mut ws = workspace(1, 0, &on, vec![
            window(900_001, 1, rect(1439., 899., 800., 875.), false),
            window(900_001, 2, rect(320., 25., 800., 875.), false),
        ]);
        ws.layout_mode = "scrolling".into();
        ws.focused_window = Some(ws.windows[1].id);
        ws.windows[0].layout_frame = Some(rect(0., 25., 800., 875.));
        ws.windows[1].layout_frame = Some(rect(800., 25., 800., 875.));
        assert_eq!(desktop_frame(&ws, &ws.windows[1]), rect(320., 25., 800., 875.));
        // The first window is parked in a corner; the strip puts it left of the second.
        assert_eq!(desktop_frame(&ws, &ws.windows[0]), rect(-480., 25., 800., 875.));
    }
}
