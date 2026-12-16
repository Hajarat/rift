//! Pure focus-ring geometry and style definitions.

use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use crate::common::config::RgbaColor;

/// How far the ring tucks beneath the window edge so rounded corners never leave a gap.
pub const HOLE_INSET: f64 = 2.0;
/// Fallback outer corner radius base when macOS does not expose the window's corner radius.
pub const FALLBACK_OUTER_CORNER_BASE: f64 = 16.0;
/// Fallback inner hole radius (the largest corner radius reported on macOS 26).
pub const FALLBACK_INNER_CORNER_RADIUS: f64 = 26.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RingStyle {
    pub width: f64,
    pub start_color: RgbaColor,
    pub end_color: RgbaColor,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RingGeometry {
    /// Frame of the overlay panel in screen coordinates (same coordinate space as `window_bounds`).
    pub panel_frame: CGRect,
    /// Outer rounded rectangle in panel-local coordinates `(0, 0, w, h)`.
    pub outer_rect: CGRect,
    pub outer_radius: f64,
    /// Inner cutout rectangle in panel-local coordinates (even-odd hole).
    pub inner_rect: CGRect,
    pub inner_radius: f64,
}

impl RingGeometry {
    /// Computes the panel frame and even-odd cutout geometry for a window.
    ///
    /// Returns `None` if `window_bounds` or `width` is non-finite or non-positive.
    pub fn compute(window_bounds: CGRect, width: f64, corner_radius: Option<f64>) -> Option<Self> {
        if !rect_is_valid(window_bounds) || !width.is_finite() || width <= 0.0 {
            return None;
        }
        let panel_frame = CGRect::new(
            CGPoint::new(window_bounds.origin.x - width, window_bounds.origin.y - width),
            CGSize::new(
                window_bounds.size.width + 2.0 * width,
                window_bounds.size.height + 2.0 * width,
            ),
        );
        let outer_rect = CGRect::new(CGPoint::ZERO, panel_frame.size);
        let inset = HOLE_INSET
            .min(window_bounds.size.width / 2.0)
            .min(window_bounds.size.height / 2.0);
        let inner_rect = CGRect::new(
            CGPoint::new(width + inset, width + inset),
            CGSize::new(
                (window_bounds.size.width - 2.0 * inset).max(0.0),
                (window_bounds.size.height - 2.0 * inset).max(0.0),
            ),
        );

        let (raw_outer_radius, raw_inner_radius) = match corner_radius {
            Some(r) if !r.is_finite() => {
                (FALLBACK_OUTER_CORNER_BASE + width, FALLBACK_INNER_CORNER_RADIUS)
            }
            Some(r) if r <= 0.0 => (0.0, 0.0),
            Some(r) => (r + width, (r - HOLE_INSET).max(0.0)),
            None => (FALLBACK_OUTER_CORNER_BASE + width, FALLBACK_INNER_CORNER_RADIUS),
        };

        let outer_radius = clamp_radius(raw_outer_radius, outer_rect.size);
        let inner_radius = clamp_radius(raw_inner_radius, inner_rect.size);

        Some(Self {
            panel_frame,
            outer_rect,
            outer_radius,
            inner_rect,
            inner_radius,
        })
    }
}

fn rect_is_valid(rect: CGRect) -> bool {
    rect.origin.x.is_finite()
        && rect.origin.y.is_finite()
        && rect.size.width.is_finite()
        && rect.size.height.is_finite()
        && rect.size.width > 0.0
        && rect.size.height > 0.0
}

fn clamp_radius(radius: f64, size: CGSize) -> f64 {
    if !radius.is_finite() || radius <= 0.0 {
        return 0.0;
    }
    let max_radius = (size.width / 2.0).min(size.height / 2.0).max(0.0);
    radius.min(max_radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_window() -> CGRect {
        CGRect::new(CGPoint::new(100.0, 200.0), CGSize::new(800.0, 600.0))
    }

    #[test]
    fn ring_geometry_for_known_and_unknown_corner_radii() {
        let win = sample_window();
        let width = 6.0;

        // R = 0 gives square corners.
        let square = RingGeometry::compute(win, width, Some(0.0)).unwrap();
        assert_eq!(
            square.panel_frame,
            CGRect::new(CGPoint::new(94.0, 194.0), CGSize::new(812.0, 612.0))
        );
        assert_eq!(
            square.outer_rect,
            CGRect::new(CGPoint::ZERO, CGSize::new(812.0, 612.0))
        );
        assert_eq!(
            square.inner_rect,
            CGRect::new(CGPoint::new(8.0, 8.0), CGSize::new(796.0, 596.0))
        );
        assert_eq!(square.outer_radius, 0.0);
        assert_eq!(square.inner_radius, 0.0);

        // Known radii 12, 16, 26: outer = R + width, inner = R - 2.
        for (r, expected_outer, expected_inner) in
            [(12.0, 18.0, 10.0), (16.0, 22.0, 14.0), (26.0, 32.0, 24.0)]
        {
            let geom = RingGeometry::compute(win, width, Some(r)).unwrap();
            assert_eq!(geom.outer_radius, expected_outer, "R={r}");
            assert_eq!(geom.inner_radius, expected_inner, "R={r}");
        }

        // Unknown radius: outer = 16 + width, inner = 26, inset = 2.
        let unknown = RingGeometry::compute(win, width, None).unwrap();
        assert_eq!(unknown.outer_radius, 22.0);
        assert_eq!(unknown.inner_radius, 26.0);
        assert_eq!(
            unknown.inner_rect,
            CGRect::new(CGPoint::new(8.0, 8.0), CGSize::new(796.0, 596.0))
        );
    }

    #[test]
    fn ring_geometry_clamps_tiny_windows_and_rejects_invalid_inputs() {
        let tiny = CGRect::new(CGPoint::new(10.0, 10.0), CGSize::new(10.0, 10.0));
        let geom = RingGeometry::compute(tiny, 6.0, None).unwrap();
        assert_eq!(geom.inner_rect.size, CGSize::new(6.0, 6.0));
        assert_eq!(geom.inner_radius, 3.0);
        assert_eq!(geom.outer_radius, 11.0);

        assert!(
            RingGeometry::compute(CGRect::new(CGPoint::ZERO, CGSize::new(0.0, 100.0)), 6.0, None)
                .is_none()
        );
        assert!(RingGeometry::compute(sample_window(), 0.0, None).is_none());
        assert!(RingGeometry::compute(sample_window(), f64::NAN, None).is_none());
    }
}
