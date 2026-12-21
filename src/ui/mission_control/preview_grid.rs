//! Where the overview draws each window. Previews never overlap, unlike the desktop
//! frames they stand for, so a covered or off-viewport window stays easy to find.
use objc2_core_foundation::{CGPoint, CGRect, CGSize};

/// Viewport points a fitted scene leaves free: screen edges, notch and toolbar.
pub(super) const SIDE_MARGINS: f64 = 112.;
pub(super) const END_MARGINS: f64 = 160.;
pub(super) const MAX_FIT_ZOOM: f64 = 0.75;
/// Viewport points above each workspace for its label, once everything is fitted.
const HEADER: f64 = 44.;
/// Share of a cell left empty on each side of its preview.
const CELL_PADDING: f64 = 0.04;
/// How far a small window may grow beyond its size relative to the display.
const MAX_ENLARGEMENT: f64 = 2.5;

/// One full-width strip per workspace, stacked in workspace order.
pub(super) struct Bands {
    pub(super) frames: Vec<CGRect>,
    /// World height reserved above every strip for its label.
    pub(super) header: f64,
}

pub(super) fn bands(count: usize, display: CGSize, viewport: CGSize) -> Bands {
    let rows = count.max(1) as f64;
    let width = (viewport.width - SIDE_MARGINS).max(1.);
    let height = (viewport.height - END_MARGINS).max(1.);
    let header = HEADER.min(height * 0.5 / rows);
    let zoom = ((height - rows * header) / (rows * display.height)).min(MAX_FIT_ZOOM);
    let header = header / zoom;
    let size = CGSize::new((width / zoom).max(display.width), display.height);
    Bands {
        frames: (0..count)
            .map(|row| {
                let y = row as f64 * (size.height + header) + header;
                CGRect::new(CGPoint::new(0., y), size)
            })
            .collect(),
        header,
    }
}

/// A preview frame for every window size, in the given order. Cells depend on the number
/// of windows only, so a window that changes size never moves its neighbours.
pub(super) fn previews(band: CGRect, display: CGSize, windows: &[CGSize]) -> Vec<CGRect> {
    let (columns, cell) = cells(windows.len(), band.size, display);
    let rows = windows.len().div_ceil(columns);
    let left = band.mid().x - columns as f64 * cell.width / 2.;
    let top = band.mid().y - rows as f64 * cell.height / 2.;
    let inner = CGSize::new(
        cell.width * (1. - 2. * CELL_PADDING),
        cell.height * (1. - 2. * CELL_PADDING),
    );
    let natural = inner.height / display.height;
    windows
        .iter()
        .enumerate()
        .map(|(index, window)| {
            let (width, height) = (window.width.max(1.), window.height.max(1.));
            let scale =
                (inner.width / width).min(inner.height / height).min(natural * MAX_ENLARGEMENT);
            let size = CGSize::new(width * scale, height * scale);
            let x = left + ((index % columns) as f64 + 0.5) * cell.width;
            let y = top + ((index / columns) as f64 + 0.5) * cell.height;
            CGRect::new(CGPoint::new(x - size.width / 2., y - size.height / 2.), size)
        })
        .collect()
}

/// Two floating pictures share a central gutter. Align each to its own side of it, so
/// resizing either picture leaves the other exactly where it was.
pub(super) fn align_floating_pair(frames: &mut [CGRect]) {
    let [left, right] = frames else { return };
    let width = right.mid().x - left.mid().x;
    if width <= 0. || (left.mid().y - right.mid().y).abs() > 1e-6 {
        return;
    }
    let middle = (left.mid().x + right.mid().x) / 2.;
    left.origin.x = middle - width * CELL_PADDING - left.size.width;
    right.origin.x = middle + width * CELL_PADDING;
}

/// What an empty workspace shows: the outline of one whole display.
pub(super) fn placeholder(band: CGRect, display: CGSize) -> CGRect {
    previews(band, display, &[display]).pop().unwrap_or(band)
}

/// The column count that gives the largest display-shaped cells, preferring fewer rows.
fn cells(count: usize, band: CGSize, display: CGSize) -> (usize, CGSize) {
    let aspect = display.width / display.height;
    let mut best = (1, 0.);
    for columns in (1..=count.max(1)).rev() {
        let rows = count.max(1).div_ceil(columns) as f64;
        let height = (band.height / rows).min(band.width / (columns as f64 * aspect));
        if height > best.1 + 1e-6 {
            best = (columns, height);
        }
    }
    (best.0, CGSize::new(best.1 * aspect, best.1))
}

/// The frame a floating window takes when it moves to another display: the same offset
/// from the display's corner, pulled back inside when the new display is smaller.
pub(super) fn carry_frame(frame: CGRect, from: CGRect, to: CGRect) -> CGRect {
    if from == to {
        return frame;
    }
    let axis = |origin: f64, size: f64, from: f64, to: f64, room: f64| {
        to + (origin - from).clamp(0., (room - size).max(0.))
    };
    CGRect::new(
        CGPoint::new(
            axis(
                frame.origin.x,
                frame.size.width,
                from.origin.x,
                to.origin.x,
                to.size.width,
            ),
            axis(
                frame.origin.y,
                frame.size.height,
                from.origin.y,
                to.origin.y,
                to.size.height,
            ),
        ),
        frame.size,
    )
}

/// A floating window dragged by `moved` across its workspace's `band`, which stands for the
/// whole `display`: its frame on the display, and that frame drawn in the band. It stays on the
/// display, or no further off it than it was.
pub(super) fn reposition(
    frame: CGRect,
    moved: CGPoint,
    band: CGRect,
    display: CGRect,
) -> (CGRect, CGRect) {
    let scale = CGSize::new(
        display.size.width / band.size.width,
        display.size.height / band.size.height,
    );
    let axis = |origin: f64, moved: f64, size: f64, from: f64, room: f64| {
        let (first, last) = (from, from + (room - size).max(0.));
        (origin + moved).clamp(first.min(origin), last.max(origin))
    };
    let frame = CGRect::new(
        CGPoint::new(
            axis(
                frame.origin.x,
                moved.x * scale.width,
                frame.size.width,
                display.origin.x,
                display.size.width,
            ),
            axis(
                frame.origin.y,
                moved.y * scale.height,
                frame.size.height,
                display.origin.y,
                display.size.height,
            ),
        ),
        frame.size,
    );
    let drawn = CGRect::new(
        CGPoint::new(
            band.origin.x + (frame.origin.x - display.origin.x) / scale.width,
            band.origin.y + (frame.origin.y - display.origin.y) / scale.height,
        ),
        CGSize::new(frame.size.width / scale.width, frame.size.height / scale.height),
    );
    (frame, drawn)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: CGSize = CGSize { width: 1440., height: 900. };
    const PORTRAIT: CGSize = CGSize { width: 1080., height: 1920. };

    fn overlaps(a: CGRect, b: CGRect) -> bool {
        a.min().x < b.max().x
            && b.min().x < a.max().x
            && a.min().y < b.max().y
            && b.min().y < a.max().y
    }

    fn inside(outer: CGRect, inner: CGRect) -> bool {
        inner.min().x >= outer.min().x - 1e-6
            && inner.min().y >= outer.min().y - 1e-6
            && inner.max().x <= outer.max().x + 1e-6
            && inner.max().y <= outer.max().y + 1e-6
    }

    #[test]
    fn every_window_gets_its_own_preview_with_its_own_shape() {
        let shapes = [
            CGSize::new(1440., 900.),
            CGSize::new(1440., 900.),
            CGSize::new(300., 200.),
            CGSize::new(200., 1600.),
            CGSize::new(5000., 400.),
        ];
        for display in [LAPTOP, PORTRAIT] {
            for count in [1, 2, 3, 7, 40, 200] {
                let windows: Vec<_> = (0..count).map(|i| shapes[i % shapes.len()]).collect();
                for band in bands(3, display, display).frames {
                    let frames = previews(band, display, &windows);
                    assert_eq!(frames.len(), count);
                    for (i, (frame, window)) in frames.iter().zip(&windows).enumerate() {
                        assert!(
                            inside(band, *frame),
                            "{count} windows: {frame:?} leaves {band:?}"
                        );
                        let aspect = frame.size.width / frame.size.height;
                        assert!((aspect - window.width / window.height).abs() < 1e-6);
                        assert!(frames[..i].iter().all(|other| !overlaps(*other, *frame)));
                    }
                }
            }
        }
    }

    #[test]
    fn floating_pairs_keep_a_fixed_gap_and_an_independent_place_on_each_side() {
        let wide = CGSize::new(1920., 1080.);
        for display in [wide, LAPTOP, PORTRAIT] {
            let band = bands(3, display, display).frames[2];
            let pair = |a, b| {
                let mut frames = previews(band, display, &[a, b]);
                let sizes = [frames[0].size, frames[1].size];
                align_floating_pair(&mut frames);
                assert_eq!([frames[0].size, frames[1].size], sizes);
                assert!(frames.iter().all(|&f| inside(band, f)));
                assert!(frames[0].max().x < frames[1].min().x);
                frames
            };
            let a = CGSize::new(900., 600.);
            let b = CGSize::new(668., 588.);
            let frames = pair(a, b);
            let full = pair(display, display);
            let gap = |p: &[CGRect]| p[1].min().x - p[0].max().x;
            assert!((gap(&frames) - gap(&full)).abs() < 1e-6);
            if display == wide {
                let fit = (wide.height - END_MARGINS - 3. * HEADER) / (3. * wide.height);
                assert!((gap(&frames) * fit - 37.36).abs() < 0.01);
            }
            assert!((frames[0].max().x + frames[1].min().x - 2. * band.mid().x).abs() < 1e-6);
            assert_eq!(pair(a, PORTRAIT)[0], frames[0]);
            assert_eq!(pair(wide, b)[1], frames[1]);
            let mut stacked = [frames[0], frames[0]];
            stacked[1].origin.y += band.size.height;
            let before = stacked;
            align_floating_pair(&mut stacked);
            assert_eq!(stacked, before);
            for count in [0, 1, 3, 6, 12] {
                let mut others = previews(band, display, &vec![b; count]);
                let before = others.clone();
                align_floating_pair(&mut others);
                assert_eq!(others, before);
            }
        }
    }

    #[test]
    fn previews_keep_their_place_when_a_neighbour_changes_size() {
        let band = bands(3, LAPTOP, LAPTOP).frames[1];
        let mut windows = vec![CGSize::new(720., 900.); 6];
        let before = previews(band, LAPTOP, &windows);
        windows[2] = CGSize::new(1200., 300.);
        let after = previews(band, LAPTOP, &windows);
        for i in [0, 1, 3, 4, 5] {
            assert_eq!(before[i], after[i]);
        }
        assert!((before[2].mid().x - after[2].mid().x).abs() < 1e-6);
        assert!((before[2].mid().y - after[2].mid().y).abs() < 1e-6);
    }

    #[test]
    fn previews_read_left_to_right_then_down() {
        let band = bands(2, LAPTOP, LAPTOP).frames[0];
        let frames = previews(band, LAPTOP, &vec![LAPTOP; 12]);
        for pair in frames.windows(2) {
            let same_row = (pair[0].mid().y - pair[1].mid().y).abs() < 1e-6;
            assert!(if same_row {
                pair[1].min().x > pair[0].max().x
            } else {
                pair[1].min().y > pair[0].max().y
            });
        }
    }

    #[test]
    fn a_small_window_stays_recognisably_smaller_than_a_full_one() {
        let band = bands(3, LAPTOP, LAPTOP).frames[0];
        let frames = previews(band, LAPTOP, &[LAPTOP, CGSize::new(200., 150.)]);
        assert!(frames[1].size.height < frames[0].size.height / 2.);
        assert!(frames[1].size.height > frames[0].size.height * 150. / 900.);
    }

    #[test]
    fn workspaces_stack_in_order_with_room_for_their_labels() {
        for count in [1, 3, 10, 128] {
            let layout = bands(count, LAPTOP, LAPTOP);
            assert_eq!(layout.frames.len(), count);
            let bottom = layout.frames[count - 1].max().y;
            let zoom = (LAPTOP.height - END_MARGINS) / bottom;
            assert!(layout.frames[0].min().y >= layout.header - 1e-6);
            assert!(
                layout.frames.windows(2).all(|pair| {
                    (pair[1].min().y - pair[0].max().y - layout.header).abs() < 1e-6
                })
            );
            if count <= 3 {
                assert!(layout.header * zoom.min(MAX_FIT_ZOOM) >= HEADER - 1e-6);
            }
        }
    }

    #[test]
    fn a_floating_window_keeps_its_offset_on_another_display_and_stays_inside() {
        let left = CGRect::new(CGPoint::new(-1920., 40.), CGSize::new(1920., 1080.));
        let main = CGRect::new(CGPoint::new(0., 25.), CGSize::new(1440., 875.));
        let frame = CGRect::new(CGPoint::new(-1800., 140.), CGSize::new(500., 400.));
        assert_eq!(carry_frame(frame, left, left), frame);
        assert_eq!(carry_frame(frame, left, main).origin, CGPoint::new(120., 125.));
        let corner = CGRect::new(CGPoint::new(-500., 700.), CGSize::new(500., 400.));
        assert_eq!(carry_frame(corner, left, main).origin, CGPoint::new(940., 500.));
        let huge = CGRect::new(CGPoint::new(-1900., 60.), CGSize::new(1900., 1000.));
        assert_eq!(carry_frame(huge, left, main).origin, main.origin);
    }

    #[test]
    fn a_floating_window_moves_as_far_on_its_display_as_its_preview_in_the_band() {
        let display = CGRect::new(CGPoint::new(-1000., 100.), CGSize::new(1000., 800.));
        let band = CGRect::new(CGPoint::new(50., 2000.), CGSize::new(500., 200.));
        let size = CGSize::new(300., 200.);
        let window = |x, y| CGRect::new(CGPoint::new(x, y), size);
        for (from, moved, to) in [
            (window(-900., 200.), (0., 0.), window(-900., 200.)),
            (window(-900., 200.), (100., 50.), window(-700., 400.)),
            // The edges of the display hold it.
            (window(-900., 200.), (900., 900.), window(-300., 700.)),
            (window(-900., 200.), (-900., -900.), window(-1000., 100.)),
            // One partly off the display already may stay so, or come back.
            (window(-100., 200.), (0., 0.), window(-100., 200.)),
            (window(-100., 200.), (-150., 0.), window(-400., 200.)),
        ] {
            let (frame, drawn) = reposition(from, CGPoint::new(moved.0, moved.1), band, display);
            assert_eq!(frame, to);
            assert_eq!(drawn.size, CGSize::new(150., 50.));
            assert_eq!(drawn.origin.x, 50. + (to.origin.x + 1000.) / 2.);
            assert_eq!(drawn.origin.y, 2000. + (to.origin.y - 100.) / 4.);
        }
    }
}
