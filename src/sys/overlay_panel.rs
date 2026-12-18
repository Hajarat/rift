//! Safe wrappers for the borderless, click-through, non-activating `NSPanel`s the overlay
//! draws with: one per focus ring, and one for the dictation glow.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowLevel, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGMutablePath};
use objc2_foundation::{NSArray, NSNumber};
use objc2_quartz_core::{
    CAGradientLayer, CALayer, CAShapeLayer, CATransaction, kCAFillRuleEvenOdd,
};

use crate::common::config::RgbaColor;
use crate::ui::focus_border::{RingGeometry, RingStyle};
use crate::ui::glow::{GlowPart, GlowShape, falloff_stops};

/// A borderless, click-through overlay panel that draws a focus ring using Core Animation layers.
pub struct OverlayPanel {
    panel: Retained<NSPanel>,
    gradient_layer: Retained<CAGradientLayer>,
    mask_layer: Retained<CAShapeLayer>,
}

/// A hidden, borderless, click-through panel with a layer-hosting content view.
fn new_click_through_panel(
    mtm: MainThreadMarker,
    behavior: NSWindowCollectionBehavior,
) -> Option<(Retained<NSPanel>, Retained<CALayer>)> {
    let initial_rect = CGRect::new(CGPoint::ZERO, CGSize::new(1.0, 1.0));
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let allocated = NSPanel::alloc(mtm);
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        allocated,
        initial_rect,
        style,
        NSBackingStoreType::Buffered,
        false,
    );

    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    panel.setIgnoresMouseEvents(true);
    panel.setHidesOnDeactivate(false);
    panel.setFloatingPanel(false);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setCanHide(false);
    // SAFETY: `Retained<NSPanel>` owns the panel's lifetime; AppKit must not release it
    // independently on `close()`.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setCollectionBehavior(behavior);

    let content_view = panel.contentView()?;
    let root_layer = CALayer::layer();
    root_layer.setOpaque(false);
    // Layer-hosting view: set the layer before enabling wantsLayer so AppKit does not
    // allocate a software bitmap backing store for the panel.
    content_view.setLayer(Some(&root_layer));
    content_view.setWantsLayer(true);
    Some((panel, root_layer))
}

impl OverlayPanel {
    /// Creates a new hidden overlay panel on the main thread.
    pub fn new(mtm: MainThreadMarker) -> Option<Self> {
        let (panel, root_layer) = new_click_through_panel(
            mtm,
            NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenNone,
        )?;

        let gradient_layer = CAGradientLayer::layer();
        gradient_layer.setOpaque(false);
        // Standard macOS Core Animation coordinates: (0, 1) is top-left, (1, 0) is bottom-right.
        gradient_layer.setStartPoint(CGPoint::new(0.0, 1.0));
        gradient_layer.setEndPoint(CGPoint::new(1.0, 0.0));

        let mask_layer = CAShapeLayer::layer();
        // SAFETY: `kCAFillRuleEvenOdd` is an immutable QuartzCore string constant.
        let fill_rule = unsafe { kCAFillRuleEvenOdd };
        mask_layer.setFillRule(fill_rule);

        // SAFETY: `mask_layer` is a valid `CAShapeLayer` owned by `OverlayPanel` for the
        // lifetime of `gradient_layer` and has no superlayer.
        unsafe { gradient_layer.setMask(Some(&mask_layer)) };
        root_layer.addSublayer(&gradient_layer);

        Some(Self {
            panel,
            gradient_layer,
            mask_layer,
        })
    }

    /// Updates the panel's AppKit screen frame and resizes its layers without implicit animation.
    pub fn set_frame(&self, appkit_frame: CGRect) {
        with_disabled_actions(|| {
            self.panel.setFrame_display(appkit_frame, false);
            let bounds = CGRect::new(CGPoint::ZERO, appkit_frame.size);
            self.gradient_layer.setFrame(bounds);
            self.mask_layer.setFrame(bounds);
        });
    }

    /// Updates the ring cutout path and gradient colours without implicit animation.
    pub fn set_ring_appearance(&self, geometry: &RingGeometry, style: &RingStyle) {
        let path = build_ring_path(geometry);
        let start = make_cg_color(style.start_color);
        let end = make_cg_color(style.end_color);
        let start_ptr = CFRetained::as_ptr(&start).as_ptr().cast::<AnyObject>();
        let end_ptr = CFRetained::as_ptr(&end).as_ptr().cast::<AnyObject>();
        // SAFETY: `CGColor` is toll-free bridged to an Objective-C object (`AnyObject`) and
        // `start` stays alive for the duration of `NSArray::from_slice`.
        let start_obj = unsafe { &*start_ptr };
        // SAFETY: `CGColor` is toll-free bridged to an Objective-C object (`AnyObject`) and
        // `end` stays alive for the duration of `NSArray::from_slice`.
        let end_obj = unsafe { &*end_ptr };
        let colors = NSArray::from_slice(&[start_obj, end_obj]);

        with_disabled_actions(|| {
            self.mask_layer.setPath(Some(path.as_ref()));
            // SAFETY: `CAGradientLayer.colors` expects an `NSArray` of `CGColor` objects.
            unsafe { self.gradient_layer.setColors(Some(&colors)) };
        });
    }

    /// Places the panel at `level`, ordered directly behind `target_window_number`.
    pub fn order_below(&self, target_window_number: isize, level: NSWindowLevel) {
        self.panel.setLevel(level);
        self.panel
            .orderWindow_relativeTo(NSWindowOrderingMode::Below, target_window_number);
    }

    /// Hides the panel without destroying it.
    pub fn hide(&self) { self.panel.orderOut(None); }

    pub fn is_visible(&self) -> bool { self.panel.isVisible() }
}

impl Drop for OverlayPanel {
    fn drop(&mut self) {
        self.panel.orderOut(None);
        self.panel.close();
    }
}

/// One part of the glow: a colour gradient masked by a quadratic falloff from the window edge.
struct GlowLayer {
    fill: Retained<CAGradientLayer>,
    fade: Retained<CAGradientLayer>,
}

impl GlowLayer {
    /// `color_from`/`color_to` and `fade_from`/`fade_to` are unit-space points, with (0, 0) at
    /// the bottom left.
    fn new(
        parent: &CALayer,
        color_from: CGPoint,
        color_to: CGPoint,
        fade_from: CGPoint,
        fade_to: CGPoint,
    ) -> Self {
        let fill = CAGradientLayer::layer();
        fill.setOpaque(false);
        fill.setStartPoint(color_from);
        fill.setEndPoint(color_to);
        let fade = CAGradientLayer::layer();
        fade.setStartPoint(fade_from);
        fade.setEndPoint(fade_to);
        let stops = falloff_stops();
        let colors: Vec<_> = stops
            .iter()
            .map(|(_, alpha)| CGColor::new_srgb(1.0, 1.0, 1.0, *alpha))
            .collect();
        let locations: Vec<_> = stops.iter().map(|(at, _)| NSNumber::new_f64(*at)).collect();
        let colors = cg_color_array(&colors);
        // SAFETY: `colors` is an `NSArray` of `CGColor` objects, as `colors` expects.
        unsafe { fade.setColors(Some(&colors)) };
        fade.setLocations(Some(&NSArray::from_retained_slice(&locations)));
        // SAFETY: `fade` is owned by this layer for the lifetime of `fill` and has no superlayer.
        unsafe { fill.setMask(Some(&fade)) };
        parent.addSublayer(&fill);
        Self { fill, fade }
    }

    fn update(&self, part: &GlowPart) {
        let size = part.frame.size;
        let hidden = !(size.width > 0.0 && size.height > 0.0);
        self.fill.setHidden(hidden);
        if hidden {
            return;
        }
        self.fill.setFrame(part.frame);
        self.fade.setFrame(CGRect::new(CGPoint::ZERO, size));
        let colors = cg_color_array(&[make_cg_color(part.start), make_cg_color(part.end)]);
        // SAFETY: `colors` is an `NSArray` of `CGColor` objects, as `colors` expects.
        unsafe { self.fill.setColors(Some(&colors)) };
    }
}

/// The dictation glow: a mist rising from the bottom edge and up the sides of the area it
/// covers, clipped to rounded corners. It never takes clicks.
pub struct GlowPanel {
    panel: Retained<NSPanel>,
    clip: Retained<CALayer>,
    bottom: GlowLayer,
    left: GlowLayer,
    right: GlowLayer,
}

impl GlowPanel {
    /// Creates the hidden glow panel on the main thread.
    pub fn new(mtm: MainThreadMarker) -> Option<Self> {
        let (panel, root_layer) = new_click_through_panel(
            mtm,
            NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        )?;
        let clip = CALayer::layer();
        clip.setOpaque(false);
        clip.setMasksToBounds(true);
        root_layer.addSublayer(&clip);
        let (middle_left, middle_right) = (CGPoint::new(0.0, 0.5), CGPoint::new(1.0, 0.5));
        let (middle_bottom, middle_top) = (CGPoint::new(0.5, 0.0), CGPoint::new(0.5, 1.0));
        // Bottom band: colour runs left to right and fades upwards.
        let bottom = GlowLayer::new(&clip, middle_left, middle_right, middle_bottom, middle_top);
        // Sides: colour fades upwards; each fades inwards from its own edge.
        let left = GlowLayer::new(&clip, middle_bottom, middle_top, middle_left, middle_right);
        let right = GlowLayer::new(&clip, middle_bottom, middle_top, middle_right, middle_left);
        Some(Self {
            panel,
            clip,
            bottom,
            left,
            right,
        })
    }

    pub fn set_frame(&self, appkit_frame: CGRect) {
        with_disabled_actions(|| {
            self.panel.setFrame_display(appkit_frame, false);
            self.clip.setFrame(CGRect::new(CGPoint::ZERO, appkit_frame.size));
        });
    }

    /// Draws one frame of the glow.
    pub fn draw(&self, shape: &GlowShape, opacity: f64, corner_radius: f64) {
        with_disabled_actions(|| {
            self.clip.setCornerRadius(corner_radius.max(0.0));
            self.clip.setOpacity(opacity.clamp(0.0, 1.0) as f32);
            self.bottom.update(&shape.bottom);
            self.left.update(&shape.left);
            self.right.update(&shape.right);
        });
    }

    /// Places the panel at `level`, directly in front of `target_window_number`.
    pub fn order_above(&self, target_window_number: isize, level: NSWindowLevel) {
        self.panel.setLevel(level);
        self.panel
            .orderWindow_relativeTo(NSWindowOrderingMode::Above, target_window_number);
    }

    /// Places the panel in front of every window at `level`.
    pub fn order_front(&self, level: NSWindowLevel) {
        self.panel.setLevel(level);
        self.panel.orderWindow_relativeTo(NSWindowOrderingMode::Above, 0);
    }

    pub fn hide(&self) { self.panel.orderOut(None); }

    pub fn is_visible(&self) -> bool { self.panel.isVisible() }
}

impl Drop for GlowPanel {
    fn drop(&mut self) {
        self.panel.orderOut(None);
        self.panel.close();
    }
}

/// An `NSArray` of `CGColor`s, for Core Animation's colour properties.
fn cg_color_array(colors: &[CFRetained<CGColor>]) -> Retained<NSArray<AnyObject>> {
    let objects: Vec<&AnyObject> = colors
        .iter()
        .map(|color| {
            let pointer = CFRetained::as_ptr(color).as_ptr().cast::<AnyObject>();
            // SAFETY: `CGColor` is toll-free bridged to an Objective-C object, and `colors`
            // outlives the array built from these references.
            unsafe { &*pointer }
        })
        .collect();
    NSArray::from_slice(&objects)
}

fn with_disabled_actions(f: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    f();
    CATransaction::commit();
}

pub(crate) fn make_cg_color(color: RgbaColor) -> CFRetained<CGColor> {
    CGColor::new_srgb(color.r, color.g, color.b, color.a)
}

pub(crate) fn build_ring_path(geometry: &RingGeometry) -> CFRetained<CGMutablePath> {
    let path = CGMutablePath::new();
    add_rounded_or_square(&path, geometry.outer_rect, geometry.outer_radius);
    if geometry.inner_rect.size.width > 0.0 && geometry.inner_rect.size.height > 0.0 {
        add_rounded_or_square(&path, geometry.inner_rect, geometry.inner_radius);
    }
    path
}

fn add_rounded_or_square(path: &CGMutablePath, rect: CGRect, radius: f64) {
    if radius <= 0.001 {
        // SAFETY: `path` is a valid mutable `CGPath` and `rect` is a finite rectangle;
        // a null transform means identity.
        unsafe { CGMutablePath::add_rect(Some(path), std::ptr::null(), rect) };
    } else {
        // SAFETY: `path` is a valid mutable `CGPath`, `rect` is finite, and `radius` is
        // positive and clamped to at most half of `rect`'s width and height.
        unsafe {
            CGMutablePath::add_rounded_rect(Some(path), std::ptr::null(), rect, radius, radius)
        };
    }
}
