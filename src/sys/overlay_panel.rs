//! Safe wrapper for a borderless, click-through, non-activating `NSPanel` used by the overlay.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowLevel, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGColor, CGMutablePath};
use objc2_foundation::NSArray;
use objc2_quartz_core::{
    CAGradientLayer, CALayer, CAShapeLayer, CATransaction, kCAFillRuleEvenOdd,
};

use crate::common::config::RgbaColor;
use crate::ui::focus_border::{RingGeometry, RingStyle};

/// A borderless, click-through overlay panel that draws a focus ring using Core Animation layers.
pub struct OverlayPanel {
    panel: Retained<NSPanel>,
    gradient_layer: Retained<CAGradientLayer>,
    mask_layer: Retained<CAShapeLayer>,
}

impl OverlayPanel {
    /// Creates a new hidden overlay panel on the main thread.
    pub fn new(mtm: MainThreadMarker) -> Option<Self> {
        let initial_rect = CGRect::new(CGPoint::ZERO, CGSize::new(1.0, 1.0));
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let allocated = NSPanel::alloc(mtm);
        // SAFETY: `allocated` is a freshly allocated `NSPanel` on the main thread; all arguments
        // are valid Cocoa constants and a finite rect.
        let panel = unsafe {
            NSPanel::initWithContentRect_styleMask_backing_defer(
                allocated,
                initial_rect,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };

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
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::FullScreenNone,
        );

        let content_view = panel.contentView()?;
        let root_layer = CALayer::layer();
        root_layer.setOpaque(false);

        let gradient_layer = CAGradientLayer::layer();
        gradient_layer.setOpaque(false);
        // Standard macOS Core Animation coordinates: (0, 1) is top-left, (1, 0) is bottom-right.
        gradient_layer.setStartPoint(CGPoint::new(0.0, 1.0));
        gradient_layer.setEndPoint(CGPoint::new(1.0, 0.0));

        let mask_layer = CAShapeLayer::layer();
        // SAFETY: `kCAFillRuleEvenOdd` is an immutable QuartzCore string constant.
        let fill_rule = unsafe { kCAFillRuleEvenOdd };
        mask_layer.setFillRule(fill_rule);

        gradient_layer.setMask(Some(&mask_layer));
        root_layer.addSublayer(&gradient_layer);

        // Layer-hosting view: set the layer before enabling wantsLayer so AppKit does not
        // allocate a software bitmap backing store for the panel.
        content_view.setLayer(Some(&root_layer));
        content_view.setWantsLayer(true);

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
            let bounds = CGRect::new(CGPoint::ZERO, geometry.outer_rect.size);
            self.gradient_layer.setFrame(bounds);
            self.mask_layer.setFrame(bounds);
            self.mask_layer.setPath(Some(path.as_ref()));
            // SAFETY: `CAGradientLayer.colors` expects an `NSArray` of `CGColor` objects.
            unsafe { self.gradient_layer.setColors(Some(&colors)) };
        });
    }

    /// Places the panel at `level`, ordered directly behind `target_window_number`.
    pub fn order_below(&self, target_window_number: isize, level: NSWindowLevel) {
        self.panel.setLevel(level);
        self.panel.orderWindow_relativeTo(NSWindowOrderingMode::Below, target_window_number);
    }

    /// Places the panel at `level`, ordered directly in front of `target_window_number`.
    #[allow(dead_code, reason = "stage 2 glow will order panels above the focused window")]
    pub fn order_above(&self, target_window_number: isize, level: NSWindowLevel) {
        self.panel.setLevel(level);
        self.panel.orderWindow_relativeTo(NSWindowOrderingMode::Above, target_window_number);
    }

    /// Hides the panel without destroying it.
    pub fn hide(&self) {
        self.panel.orderOut(None);
    }

    pub fn is_visible(&self) -> bool {
        self.panel.isVisible()
    }
}

impl Drop for OverlayPanel {
    fn drop(&mut self) {
        self.panel.orderOut(None);
        self.panel.close();
    }
}

fn with_disabled_actions(f: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    f();
    CATransaction::commit();
}

fn make_cg_color(color: RgbaColor) -> CFRetained<CGColor> {
    CGColor::new_srgb(color.r, color.g, color.b, color.a)
}

fn build_ring_path(geometry: &RingGeometry) -> CFRetained<CGMutablePath> {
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
