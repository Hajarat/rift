//! Safe wrappers for the Settings > Border native controls (`NSColorWell` and live preview).

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DeclaredClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSColor, NSColorSpace, NSColorWell, NSView};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSObject};
use objc2_quartz_core::{
    CAGradientLayer, CALayer, CAShapeLayer, CATransaction, kCAFillRuleEvenOdd,
};

use crate::common::config::{BorderSettings, GapSettings, RgbaColor};
use crate::sys::overlay_panel::{build_ring_path, make_cg_color};
use crate::ui::focus_border::RingGeometry;

type ColorCallback = Box<dyn Fn(RgbaColor)>;

struct ColorWellTargetIvars {
    on_change: ColorCallback,
}

define_class! {
    // SAFETY: `NSObject` has no subclassing requirements; `colorChanged:` matches AppKit's target/action selector.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RiftBorderColorWellTarget"]
    #[ivars = ColorWellTargetIvars]
    struct ColorWellTarget;

    impl ColorWellTarget {
        #[unsafe(method(colorChanged:))]
        fn color_changed(&self, sender: &NSColorWell) {
            (self.ivars().on_change)(ns_color_to_rgba(&sender.color()));
        }
    }
}

/// Safe wrapper around `NSColorWell` that emits normalized sRGB `RgbaColor` values.
pub struct ColorWellControl {
    well: Retained<NSColorWell>,
    _target: Retained<ColorWellTarget>,
}

impl ColorWellControl {
    pub fn new(mtm: MainThreadMarker, on_change: impl Fn(RgbaColor) + 'static) -> Self {
        let allocated = ColorWellTarget::alloc(mtm)
            .set_ivars(ColorWellTargetIvars { on_change: Box::new(on_change) });
        // SAFETY: `allocated` is a freshly allocated `NSObject` subclass on the main thread.
        let target: Retained<ColorWellTarget> = unsafe { msg_send![super(allocated), init] };

        let frame = CGRect::new(CGPoint::ZERO, CGSize::new(44.0, 24.0));
        let well = NSColorWell::initWithFrame(NSColorWell::alloc(mtm), frame);
        well.setSupportsAlpha(true);
        // SAFETY: `target` is kept alive by `ColorWellControl` for the lifetime of `well`.
        unsafe { well.setTarget(Some(&target)) };
        // SAFETY: `colorChanged:` is implemented on `ColorWellTarget`.
        unsafe { well.setAction(Some(sel!(colorChanged:))) };

        Self { well, _target: target }
    }

    pub fn set_color(&self, color: RgbaColor) {
        let ns_color =
            NSColor::colorWithSRGBRed_green_blue_alpha(color.r, color.g, color.b, color.a);
        self.well.setColor(&ns_color);
    }

    pub fn set_enabled(&self, enabled: bool) { self.well.setEnabled(enabled); }

    pub fn view(&self) -> &NSView { &self.well }
}

fn ns_color_to_rgba(color: &NSColor) -> RgbaColor {
    let space = NSColorSpace::sRGBColorSpace();
    if let Some(srgb) = color.colorUsingColorSpace(&space) {
        RgbaColor {
            r: srgb.redComponent(),
            g: srgb.greenComponent(),
            b: srgb.blueComponent(),
            a: srgb.alphaComponent(),
        }
    } else {
        RgbaColor { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }
    }
}

struct PreviewLayers {
    backdrop: Retained<CALayer>,
    focused_ring: Retained<CAGradientLayer>,
    focused_mask: Retained<CAShapeLayer>,
    focused_win: Retained<CALayer>,
    focused_bar: Retained<CALayer>,
    unfocused_ring: Retained<CAShapeLayer>,
    unfocused_win: Retained<CALayer>,
    unfocused_bar: Retained<CALayer>,
}

struct BorderPreviewIvars {
    state: RefCell<(BorderSettings, GapSettings)>,
    layers: PreviewLayers,
}

define_class! {
    // SAFETY: `NSView` has no subclassing requirements; `layout` calls `super.layout`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RiftSettingsBorderPreview"]
    #[ivars = BorderPreviewIvars]
    struct BorderPreviewView;

    impl BorderPreviewView {
        #[unsafe(method(layout))]
        fn layout_subviews(&self) {
            // SAFETY: forwarding `layout` to `NSView`'s superclass implementation on the main thread.
            unsafe {
                let _: () = msg_send![super(self), layout];
            }
            self.refresh_layers();
        }
    }
}

impl BorderPreviewView {
    fn refresh_layers(&self) {
        let bounds = self.bounds();
        if bounds.size.width <= 4.0 || bounds.size.height <= 4.0 {
            return;
        }
        let (border, gaps) = self.ivars().state.borrow().clone();
        let layers = &self.ivars().layers;

        let pad = 16.0;
        let gap = 14.0;
        let avail_w = (bounds.size.width - 2.0 * pad - gap).max(40.0);
        let win_w = avail_w / 2.0;
        let win_h = (bounds.size.height - 2.0 * pad).max(40.0);

        let left_win = CGRect::new(CGPoint::new(pad, pad), CGSize::new(win_w, win_h));
        let right_win =
            CGRect::new(CGPoint::new(pad + win_w + gap, pad), CGSize::new(win_w, win_h));
        let win_radius = 8.0_f64.min(win_w / 4.0).min(win_h / 4.0);
        let bar_h = 16.0_f64.min(win_h / 3.0);

        let preview_width = (border.width * 0.75).clamp(1.0, 12.0);
        let focused_geom = RingGeometry::compute(left_win, preview_width, Some(win_radius));

        let start = make_cg_color(border.start_rgba());
        let end = make_cg_color(border.end_rgba());
        let start_ptr = CFRetained::as_ptr(&start).as_ptr().cast::<AnyObject>();
        let end_ptr = CFRetained::as_ptr(&end).as_ptr().cast::<AnyObject>();
        // SAFETY: `CGColor` is toll-free bridged to `AnyObject` and stays alive for `NSArray::from_slice`.
        let start_obj = unsafe { &*start_ptr };
        // SAFETY: `CGColor` is toll-free bridged to `AnyObject` and stays alive for `NSArray::from_slice`.
        let end_obj = unsafe { &*end_ptr };
        let gradient_colors = NSArray::from_slice(&[start_obj, end_obj]);

        let unfocused_geom = border.unfocused_width(&gaps.inner).and_then(|uw| {
            RingGeometry::compute(right_win, (uw * 0.75).clamp(1.0, 10.0), Some(win_radius))
        });
        let unfocused_color = make_cg_color(border.unfocused_rgba());

        let backdrop_bg = make_cg_color(RgbaColor {
            r: 0.12,
            g: 0.14,
            b: 0.18,
            a: 1.0,
        });
        let win_bg = make_cg_color(RgbaColor {
            r: 0.20,
            g: 0.23,
            b: 0.28,
            a: 1.0,
        });
        let bar_bg = make_cg_color(RgbaColor {
            r: 0.26,
            g: 0.29,
            b: 0.35,
            a: 1.0,
        });

        CATransaction::begin();
        CATransaction::setDisableActions(true);

        layers.backdrop.setFrame(bounds);
        layers.backdrop.setCornerRadius(10.0);
        layers.backdrop.setBackgroundColor(Some(&backdrop_bg));

        if border.enabled
            && let Some(geom) = focused_geom
        {
            let path = build_ring_path(&geom);
            layers.focused_ring.setHidden(false);
            layers.focused_ring.setFrame(geom.panel_frame);
            layers.focused_mask.setFrame(geom.outer_rect);
            layers.focused_mask.setPath(Some(path.as_ref()));
            // SAFETY: `CAGradientLayer.colors` expects an `NSArray` of `CGColor` objects.
            unsafe { layers.focused_ring.setColors(Some(&gradient_colors)) };
        } else {
            layers.focused_ring.setHidden(true);
        }

        layers.focused_win.setFrame(left_win);
        layers.focused_win.setCornerRadius(win_radius);
        layers.focused_win.setBackgroundColor(Some(&win_bg));
        layers.focused_bar.setFrame(CGRect::new(
            CGPoint::new(0.0, win_h - bar_h),
            CGSize::new(win_w, bar_h),
        ));
        layers.focused_bar.setBackgroundColor(Some(&bar_bg));

        if let Some(geom) = unfocused_geom {
            let path = build_ring_path(&geom);
            layers.unfocused_ring.setHidden(false);
            layers.unfocused_ring.setFrame(geom.panel_frame);
            layers.unfocused_ring.setPath(Some(path.as_ref()));
            layers.unfocused_ring.setFillColor(Some(&unfocused_color));
        } else {
            layers.unfocused_ring.setHidden(true);
        }

        layers.unfocused_win.setFrame(right_win);
        layers.unfocused_win.setCornerRadius(win_radius);
        layers.unfocused_win.setBackgroundColor(Some(&win_bg));
        layers.unfocused_bar.setFrame(CGRect::new(
            CGPoint::new(0.0, win_h - bar_h),
            CGSize::new(win_w, bar_h),
        ));
        layers.unfocused_bar.setBackgroundColor(Some(&bar_bg));

        CATransaction::commit();
    }
}

/// Live preview of focused and unfocused borders inside Settings > Border.
pub struct BorderPreviewControl {
    view: Retained<BorderPreviewView>,
}

impl BorderPreviewControl {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let backdrop = CALayer::layer();
        backdrop.setMasksToBounds(true);

        let focused_ring = CAGradientLayer::layer();
        focused_ring.setStartPoint(CGPoint::new(0.0, 1.0));
        focused_ring.setEndPoint(CGPoint::new(1.0, 0.0));

        let focused_mask = CAShapeLayer::layer();
        // SAFETY: `kCAFillRuleEvenOdd` is an immutable QuartzCore string constant.
        let even_odd = unsafe { kCAFillRuleEvenOdd };
        focused_mask.setFillRule(even_odd);
        // SAFETY: `focused_mask` is a valid `CAShapeLayer` owned by `PreviewLayers` for the
        // lifetime of `focused_ring` and has no superlayer.
        unsafe { focused_ring.setMask(Some(&focused_mask)) };

        let focused_win = CALayer::layer();
        focused_win.setMasksToBounds(true);
        let focused_bar = CALayer::layer();
        focused_win.addSublayer(&focused_bar);

        let unfocused_ring = CAShapeLayer::layer();
        unfocused_ring.setFillRule(even_odd);

        let unfocused_win = CALayer::layer();
        unfocused_win.setMasksToBounds(true);
        let unfocused_bar = CALayer::layer();
        unfocused_win.addSublayer(&unfocused_bar);

        backdrop.addSublayer(&focused_ring);
        backdrop.addSublayer(&focused_win);
        backdrop.addSublayer(&unfocused_ring);
        backdrop.addSublayer(&unfocused_win);

        let layers = PreviewLayers {
            backdrop: backdrop.clone(),
            focused_ring,
            focused_mask,
            focused_win,
            focused_bar,
            unfocused_ring,
            unfocused_win,
            unfocused_bar,
        };

        let allocated = BorderPreviewView::alloc(mtm).set_ivars(BorderPreviewIvars {
            state: RefCell::new((BorderSettings::default(), GapSettings::default())),
            layers,
        });
        // SAFETY: `allocated` is a freshly allocated `NSView` subclass on the main thread.
        let view: Retained<BorderPreviewView> = unsafe { msg_send![super(allocated), init] };
        view.setLayer(Some(&backdrop));
        view.setWantsLayer(true);

        Self { view }
    }

    pub fn update(&self, border: &BorderSettings, gaps: &GapSettings) {
        *self.view.ivars().state.borrow_mut() = (border.clone(), gaps.clone());
        self.view.refresh_layers();
    }

    pub fn view(&self) -> &NSView { &self.view }
}
