// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use rift_protocol::DirectionalDistance;
use serde::{Deserialize, Serialize};

use crate::actor::app::{WindowId, pid_t};
use crate::common::collections::{BTreeExt, BTreeSet, HashMap};
use crate::layout_engine::Direction;
use crate::layout_engine::systems::WindowLayoutConstraints;
use crate::sys::screen::SpaceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HalfSide {
    Left,
    Right,
}

impl HalfSide {
    pub(crate) fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FloatingFullscreenKind {
    Full,
    WithinGaps,
}

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct FloatingManager {
    floating_windows: BTreeSet<WindowId>,
    last_floating_focus: Option<WindowId>,
    #[serde(skip)]
    fullscreen_windows: HashMap<WindowId, FloatingFullscreenKind>,
    /// Last half the app placed each floating window into without an external move since.
    /// Lets a second half press cross screens even when the app refused to shrink to half width.
    #[serde(skip)]
    placed_half: HashMap<WindowId, (SpaceId, CGRect)>,
    /// Floating windows the user floated by hand that no floating workspace has laid out since.
    /// Saved with the rest; on loading, each saved window's entry carries it (see
    /// `take_persisted_windows`), so no saved identity keeps a record here.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    by_hand: BTreeSet<WindowId>,
    /// Floating windows an app rule floats now. Tiling a window by any path clears it; the app
    /// rules set it again when they apply. Saved and loaded like `by_hand`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    by_rule: BTreeSet<WindowId>,
    /// Windows the user tiled by hand. Neither a rule nor the window's own evidence floats one
    /// again; only its workspace or the user does. Saved and loaded like `by_hand`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    hand_tiled: BTreeSet<WindowId>,
    /// Set in every file saved with the reasons: in a file without it, an empty `by_hand` and
    /// `by_rule` say nothing.
    #[serde(default)]
    reasons_saved: bool,
    /// When each floating window started floating: the order floating windows are listed in.
    #[serde(skip)]
    opened: HashMap<WindowId, u64>,
    #[serde(skip)]
    next_opened: u64,
    /// Floating windows removed from their workspace with their floating state kept (a native
    /// move between spaces): they rejoin a workspace when they are added again.
    #[serde(skip)]
    detached: BTreeSet<WindowId>,
}

impl FloatingManager {
    pub(crate) fn new() -> Self { Self::default() }

    pub(crate) fn is_floating(&self, window_id: WindowId) -> bool {
        self.floating_windows.contains(&window_id)
    }

    /// Every floating window, in the order they started floating.
    pub(crate) fn windows(&self) -> Vec<WindowId> {
        let mut windows: Vec<_> = self.floating_windows.iter().copied().collect();
        windows.sort_by_key(|window| self.opened.get(window).copied().unwrap_or_default());
        windows
    }

    /// Whether the file this was loaded from recorded why its windows float.
    pub(crate) fn reasons_saved(&self) -> bool { self.reasons_saved }

    /// Saved floating windows leave the live marker set: they exist as restoration candidates
    /// until they match a window. Returns them, the ones floated by hand, the ones an app rule
    /// floated and the windows tiled by hand.
    pub(crate) fn take_persisted_windows(&mut self) -> [BTreeSet<WindowId>; 4] {
        [
            std::mem::take(&mut self.floating_windows),
            std::mem::take(&mut self.by_hand),
            std::mem::take(&mut self.by_rule),
            std::mem::take(&mut self.hand_tiled),
        ]
    }

    /// The serialized view of `windows`, which are live and pending floating windows alike, of
    /// which `by_hand` were floated by hand and `by_rule` by an app rule. `hand_tiled` are other
    /// saved windows.
    pub(crate) fn persisted_view(
        &self,
        windows: impl Iterator<Item = WindowId>,
        by_hand: BTreeSet<WindowId>,
        by_rule: BTreeSet<WindowId>,
        hand_tiled: BTreeSet<WindowId>,
    ) -> Self {
        let floating_windows: BTreeSet<_> = windows.collect();
        Self {
            last_floating_focus: self
                .last_floating_focus
                .filter(|focus| floating_windows.contains(focus)),
            by_hand: by_hand.intersection(&floating_windows).copied().collect(),
            by_rule: by_rule.intersection(&floating_windows).copied().collect(),
            hand_tiled,
            reasons_saved: true,
            floating_windows,
            ..Self::default()
        }
    }

    pub(crate) fn add_floating(&mut self, window_id: WindowId) {
        self.floating_windows.insert(window_id);
        if !self.opened.contains_key(&window_id) {
            self.next_opened += 1;
            self.opened.insert(window_id, self.next_opened);
        }
    }

    /// The user floats a window with toggle_window_floating.
    pub(crate) fn add_floating_by_hand(&mut self, window_id: WindowId) {
        self.add_floating(window_id);
        self.by_hand.insert(window_id);
        self.hand_tiled.remove(&window_id);
    }

    /// The user tiles a window with toggle_window_floating.
    pub(crate) fn tile_by_hand(&mut self, window_id: WindowId) {
        self.remove_floating(window_id);
        self.hand_tiled.insert(window_id);
    }

    /// Whether the user floated (true) or tiled this one window; None leaves it to others.
    pub(crate) fn chosen_by_hand(&self, window_id: WindowId) -> Option<bool> {
        if self.hand_tiled.contains(&window_id) {
            Some(false)
        } else {
            self.floated_by_hand(window_id).then_some(true)
        }
    }

    pub(crate) fn set_tiled_by_hand(&mut self, window_id: WindowId, tiled: bool) {
        if tiled {
            self.hand_tiled.insert(window_id);
        } else {
            self.hand_tiled.remove(&window_id);
        }
    }

    pub(crate) fn forget_hand_choice(&mut self, window_id: WindowId) {
        self.by_hand.remove(&window_id);
        self.hand_tiled.remove(&window_id);
    }

    /// Neither a rule nor the window's own evidence floats it any more.
    pub(crate) fn drop_rule_reason(&mut self, window_id: WindowId) {
        self.by_rule.remove(&window_id);
    }

    /// An app rule floats the window.
    pub(crate) fn add_floating_by_rule(&mut self, window_id: WindowId) {
        self.add_floating(window_id);
        self.by_rule.insert(window_id);
    }

    /// The window floats for its workspace's flag. Its hand record goes once that workspace lays
    /// it out (`laid_out`, the workspace is shown); a hidden workspace keeps it until then.
    pub(crate) fn add_floating_for_flag(&mut self, window_id: WindowId, laid_out: bool) {
        self.add_floating(window_id);
        if laid_out {
            self.by_hand.remove(&window_id);
        }
    }

    pub(crate) fn floated_by_hand(&self, window_id: WindowId) -> bool {
        self.by_hand.contains(&window_id)
    }

    /// A restored window floats for the reasons its saved entry records.
    pub(crate) fn add_restored_floating(
        &mut self,
        window_id: WindowId,
        by_hand: bool,
        by_rule: bool,
    ) {
        self.add_floating(window_id);
        for (reasons, holds) in [(&mut self.by_hand, by_hand), (&mut self.by_rule, by_rule)] {
            if holds {
                reasons.insert(window_id);
            } else {
                reasons.remove(&window_id);
            }
        }
    }

    pub(crate) fn floated_by_rule(&self, window_id: WindowId) -> bool {
        self.by_rule.contains(&window_id)
    }

    /// The window floats for a reason of its own (by hand or for an app rule), not only for its
    /// workspace's flag.
    pub(crate) fn has_own_reason(&self, window_id: WindowId) -> bool {
        self.floated_by_hand(window_id) || self.floated_by_rule(window_id)
    }

    pub(crate) fn detach(&mut self, window_id: WindowId) {
        if self.is_floating(window_id) {
            self.detached.insert(window_id);
        }
    }

    pub(crate) fn attach(&mut self, window_id: WindowId) { self.detached.remove(&window_id); }

    /// The window floats and belongs to a workspace.
    pub(crate) fn is_member(&self, window_id: WindowId) -> bool {
        self.is_floating(window_id) && !self.detached.contains(&window_id)
    }

    pub(crate) fn remove_floating(&mut self, window_id: WindowId) {
        self.floating_windows.remove(&window_id);
        self.by_hand.remove(&window_id);
        self.by_rule.remove(&window_id);
        self.opened.remove(&window_id);
        self.fullscreen_windows.remove(&window_id);
        self.placed_half.remove(&window_id);
        self.detached.remove(&window_id);
        if self.last_floating_focus == Some(window_id) {
            self.last_floating_focus = None;
        }
    }

    pub(crate) fn set_placed_half(&mut self, window_id: WindowId, space: SpaceId, target: CGRect) {
        self.placed_half.insert(window_id, (space, target));
    }

    pub(crate) fn placed_half(&self, window_id: WindowId) -> Option<(SpaceId, CGRect)> {
        self.placed_half.get(&window_id).copied()
    }

    pub(crate) fn clear_placed_half(&mut self, window_id: WindowId) {
        self.placed_half.remove(&window_id);
    }

    pub(crate) fn set_fullscreen(
        &mut self,
        window_id: WindowId,
        kind: Option<FloatingFullscreenKind>,
    ) {
        match kind {
            Some(k) => {
                self.fullscreen_windows.insert(window_id, k);
                self.placed_half.remove(&window_id);
            }
            None => {
                self.fullscreen_windows.remove(&window_id);
            }
        }
    }

    pub(crate) fn fullscreen_kind(&self, window_id: WindowId) -> Option<FloatingFullscreenKind> {
        self.fullscreen_windows.get(&window_id).copied()
    }

    pub(crate) fn transfer_window_identity(&mut self, from: WindowId, to: WindowId) {
        if from == to {
            return;
        }

        // Identity transfer is replacement, not union. `to` may already have provisional live
        // state while `from` carries restored state. Keeping both lets stale floating/fullscreen
        // flags survive reconciliation and disagree with the restored workspace tree.
        for set in [
            &mut self.floating_windows,
            &mut self.by_hand,
            &mut self.by_rule,
            &mut self.hand_tiled,
            &mut self.detached,
        ] {
            if set.remove(&from) {
                set.insert(to);
            } else {
                set.remove(&to);
            }
        }
        match self.opened.remove(&from) {
            Some(opened) => {
                self.opened.insert(to, opened);
            }
            None => {
                self.opened.remove(&to);
            }
        }
        match self.fullscreen_windows.remove(&from) {
            Some(kind) => {
                self.fullscreen_windows.insert(to, kind);
            }
            None => {
                self.fullscreen_windows.remove(&to);
            }
        }
        match self.placed_half.remove(&from) {
            Some(half) => {
                self.placed_half.insert(to, half);
            }
            None => {
                self.placed_half.remove(&to);
            }
        }

        if self.last_floating_focus == Some(from) {
            self.last_floating_focus = Some(to);
        }
    }

    pub(crate) fn set_last_focus(&mut self, wid: Option<WindowId>) {
        self.last_floating_focus = wid;
    }

    pub(crate) fn last_focus(&self) -> Option<WindowId> { self.last_floating_focus }

    pub(crate) fn remove_all_for_pid(&mut self, pid: pid_t) {
        let _ = self.floating_windows.remove_all_for_pid(pid);
        self.by_hand.retain(|w| w.pid != pid);
        self.by_rule.retain(|w| w.pid != pid);
        self.hand_tiled.retain(|w| w.pid != pid);
        self.detached.retain(|w| w.pid != pid);
        self.opened.retain(|w, _| w.pid != pid);
        self.fullscreen_windows.retain(|w, _| w.pid != pid);
        self.placed_half.retain(|w, _| w.pid != pid);

        if let Some(focus) = self.last_floating_focus {
            if focus.pid == pid {
                self.last_floating_focus = None;
            }
        }
    }
}

/// How far a new floating window steps from one that already sits where it would appear.
const CASCADE_STEP: f64 = 36.0;
/// The largest share of the screen a new floating window takes on each axis.
const NEW_WINDOW_SCREEN_SHARE: f64 = 0.7;
/// Tolerance for deciding a floating window already fills a screen half.
const HALF_TOLERANCE: f64 = 4.0;
/// Step per free edge when growing or shrinking a floating window.
const FLOATING_RESIZE_STEP: f64 = 30.0;
/// Edges within this distance of the usable area stay put during floating resize.
const FLOATING_EDGE_THRESHOLD: f64 = 6.0;
/// Minimum floating window size reached by shrinking.
const FLOATING_MIN_WIDTH: f64 = 200.0;
const FLOATING_MIN_HEIGHT: f64 = 150.0;

fn is_valid_rect(rect: CGRect) -> bool {
    rect.size.width >= 0.0
        && rect.size.height >= 0.0
        && rect.max().x.is_finite()
        && rect.max().y.is_finite()
}

fn clamp_interval_with_min(
    start: f64,
    end: f64,
    bound_start: f64,
    bound_end: f64,
    min_span: f64,
) -> (f64, f64) {
    let min = min_span.min(end - start).min(bound_end - bound_start);
    let s = start.min(bound_end - min).max(bound_start);
    (s, end.max(s + min).min(bound_end))
}

/// The left or right half of `usable`, leaving `inner_horizontal_gap` between the two halves.
pub(crate) fn half_frame(usable: CGRect, inner_horizontal_gap: f64, side: HalfSide) -> CGRect {
    let gap = inner_horizontal_gap.max(0.0);
    let width = ((usable.size.width - gap) / 2.0).max(0.0);
    let x = match side {
        HalfSide::Left => usable.origin.x,
        HalfSide::Right => usable.origin.x + width + gap,
    };
    CGRect::new(
        CGPoint::new(x, usable.origin.y),
        CGSize::new(width, usable.size.height),
    )
}

/// Whether `frame` already fills `target` within the 4 pt tolerance.
pub(crate) fn frame_fills_half(frame: CGRect, target: CGRect) -> bool {
    (frame.origin.x - target.origin.x).abs() <= HALF_TOLERANCE
        && (frame.origin.y - target.origin.y).abs() <= HALF_TOLERANCE
        && (frame.size.width - target.size.width).abs() <= HALF_TOLERANCE
        && (frame.size.height - target.size.height).abs() <= HALF_TOLERANCE
}

/// Grow or shrink a floating window by 30 pt on every free edge.
///
/// Edges within 6 pt of `usable` stay put. When all four edges are on `usable`, growing does
/// nothing and shrinking moves all four edges inward. The result never leaves `usable` and never
/// shrinks below 200 × 150.
pub(crate) fn resize_floating_frame(frame: CGRect, usable: CGRect, grow: bool) -> Option<CGRect> {
    if !is_valid_rect(frame)
        || !is_valid_rect(usable)
        || usable.size.width == 0.0
        || usable.size.height == 0.0
    {
        return None;
    }
    let (u_left, u_right, u_top, u_bottom) =
        (usable.origin.x, usable.max().x, usable.origin.y, usable.max().y);
    // Clamp overhanging edges into `usable` while preserving the 200 x 150 minimum whenever
    // `usable` has room for it.
    let (left, right) = clamp_interval_with_min(
        frame.origin.x,
        frame.max().x,
        u_left,
        u_right,
        FLOATING_MIN_WIDTH,
    );
    let (top, bottom) = clamp_interval_with_min(
        frame.origin.y,
        frame.max().y,
        u_top,
        u_bottom,
        FLOATING_MIN_HEIGHT,
    );

    let mut on_left = left - u_left <= FLOATING_EDGE_THRESHOLD;
    let mut on_right = u_right - right <= FLOATING_EDGE_THRESHOLD;
    let mut on_top = top - u_top <= FLOATING_EDGE_THRESHOLD;
    let mut on_bottom = u_bottom - bottom <= FLOATING_EDGE_THRESHOLD;

    if on_left && on_right && on_top && on_bottom {
        if grow {
            return None;
        }
        on_left = false;
        on_right = false;
        on_top = false;
        on_bottom = false;
    }

    let resize_axis = |start: f64,
                       end: f64,
                       on_start: bool,
                       on_end: bool,
                       bound_start: f64,
                       bound_end: f64,
                       min_span: f64| {
        let step = if grow {
            FLOATING_RESIZE_STEP
        } else {
            let effective_min = min_span.min(bound_end - bound_start);
            let free = usize::from(!on_start) + usize::from(!on_end);
            if free == 0 || end - start <= effective_min {
                return (start, end);
            }
            -FLOATING_RESIZE_STEP.min((end - start - effective_min) / free as f64)
        };
        let s = if on_start {
            start
        } else {
            (start - step).max(bound_start)
        };
        let e = if on_end {
            end
        } else {
            (end + step).min(bound_end)
        };
        (s, e)
    };

    let (next_left, next_right) = resize_axis(
        left,
        right,
        on_left,
        on_right,
        u_left,
        u_right,
        FLOATING_MIN_WIDTH,
    );
    let (next_top, next_bottom) = resize_axis(
        top,
        bottom,
        on_top,
        on_bottom,
        u_top,
        u_bottom,
        FLOATING_MIN_HEIGHT,
    );

    let next = CGRect::new(
        CGPoint::new(next_left, next_top),
        CGSize::new(
            (next_right - next_left).max(0.0),
            (next_bottom - next_top).max(0.0),
        ),
    );
    if (next.origin.x - frame.origin.x).abs() < 0.01
        && (next.origin.y - frame.origin.y).abs() < 0.01
        && (next.size.width - frame.size.width).abs() < 0.01
        && (next.size.height - frame.size.height).abs() < 0.01
    {
        None
    } else {
        Some(next)
    }
}

/// The window a directional focus move from `source` reaches: the nearest candidate whose centre
/// lies in `direction`, preferring candidates that overlap `source` across that direction.
pub(crate) fn directional_window(
    source: CGRect,
    candidates: impl IntoIterator<Item = (WindowId, CGRect)>,
    direction: Direction,
) -> Option<WindowId> {
    let origin = source.mid();
    let horizontal = matches!(direction, Direction::Left | Direction::Right);
    let mut best: Option<(WindowId, bool, f64)> = None;
    for (window, frame) in candidates {
        let candidate = frame.mid();
        let (across, overlaps) = if horizontal {
            (
                candidate.y - origin.y,
                source.origin.y < frame.max().y && frame.origin.y < source.max().y,
            )
        } else {
            (
                candidate.x - origin.x,
                source.origin.x < frame.max().x && frame.origin.x < source.max().x,
            )
        };
        let Some(along) =
            (origin.x, origin.y).distance_in_direction((candidate.x, candidate.y), direction)
        else {
            continue;
        };
        if along <= 0.0 {
            continue;
        }
        let distance = along * along + across * across;
        // Equal candidates go to the one listed first.
        if best.is_none_or(|(_, outside, previous)| {
            (!overlaps).cmp(&outside).then(distance.total_cmp(&previous)).is_lt()
        }) {
            best = Some((window, !overlaps, distance));
        }
    }
    best.map(|(window, _, _)| window)
}

/// The frame a floating window first takes: `preferred` (where its app put it), or else centred
/// at its own `size`. It is at most 70% of the screen, within the window's own size limits, and
/// re-centred when that changes its size.
pub(crate) fn initial_frame(
    screen: CGRect,
    limits: WindowLayoutConstraints,
    preferred: Option<CGRect>,
    size: CGSize,
) -> CGRect {
    let limits = limits.normalized();
    let fit = |value: f64, share: f64, horizontal| {
        if let Some(fixed) = limits.fixed_for_axis(horizontal) {
            return fixed;
        }
        let max = limits.max_for_axis(horizontal);
        let value = value.min(share);
        let value = if max > 0.0 { value.min(max) } else { value };
        value.max(limits.min_for_axis(horizontal))
    };
    let centred = |size: CGSize| {
        CGRect::new(
            CGPoint::new(
                screen.mid().x - size.width / 2.0,
                screen.mid().y - size.height / 2.0,
            ),
            size,
        )
    };
    let frame = preferred.unwrap_or_else(|| centred(size));
    let fitted = CGSize::new(
        fit(
            frame.size.width,
            screen.size.width * NEW_WINDOW_SCREEN_SHARE,
            true,
        ),
        fit(
            frame.size.height,
            screen.size.height * NEW_WINDOW_SCREEN_SHARE,
            false,
        ),
    );
    if fitted == frame.size {
        frame
    } else {
        centred(fitted)
    }
}

/// Steps `frame` down and right past floating windows already at its spot, sharing its origin
/// or its centre, while it stays on the screen.
pub(crate) fn step_past(frame: CGRect, screen: CGRect, taken: &[CGRect]) -> CGRect {
    let near = |a: CGPoint, b: CGPoint| (a.x - b.x).abs() < 1.0 && (a.y - b.y).abs() < 1.0;
    let mut frame = frame;
    while taken
        .iter()
        .any(|other| near(other.origin, frame.origin) || near(other.mid(), frame.mid()))
    {
        let next = CGRect::new(
            CGPoint::new(frame.origin.x + CASCADE_STEP, frame.origin.y + CASCADE_STEP),
            frame.size,
        );
        if next.max().x > screen.max().x || next.max().y > screen.max().y {
            break;
        }
        frame = next;
    }
    frame
}

/// Where window `index` of `count` that turn floating together goes: the windows step down and
/// right along a diagonal centred on the screen, so none hides another.
pub(crate) fn spread_frame(frame: CGRect, screen: CGRect, index: usize, count: usize) -> CGRect {
    if count <= 1 {
        return frame;
    }
    let slots = (count - 1) as f64;
    let available_x = (screen.size.width - frame.size.width).max(0.0);
    let available_y = (screen.size.height - frame.size.height).max(0.0);
    let span_x = (slots * CASCADE_STEP).min(available_x);
    let span_y = (slots * CASCADE_STEP).min(available_y);
    let fraction = index as f64 / slots;
    CGRect::new(
        CGPoint::new(
            screen.origin.x + available_x / 2.0 - span_x / 2.0 + span_x * fraction,
            screen.origin.y + available_y / 2.0 - span_y / 2.0 + span_y * fraction,
        ),
        frame.size,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    #[test]
    fn directional_focus_prefers_overlapping_windows_then_the_nearest() {
        let source = rect(400., 400., 200., 200.);
        let (near, far, diagonal, behind) = (
            WindowId::new(1, 1),
            WindowId::new(1, 2),
            WindowId::new(1, 3),
            WindowId::new(1, 4),
        );
        let candidates = [
            (far, rect(1200., 400., 200., 200.)),
            (near, rect(700., 400., 200., 200.)),
            (diagonal, rect(650., 0., 100., 100.)),
            (behind, rect(0., 400., 200., 200.)),
        ];
        assert_eq!(
            directional_window(source, candidates, Direction::Right),
            Some(near)
        );
        assert_eq!(
            directional_window(source, candidates, Direction::Left),
            Some(behind)
        );
        // Above the source only the diagonal window lies that way; it still counts.
        assert_eq!(
            directional_window(source, candidates, Direction::Up),
            Some(diagonal)
        );
        assert_eq!(directional_window(source, candidates, Direction::Down), None);
        // An overlapping window wins over a nearer one outside the source's band.
        let overlapping = [
            (far, rect(1000., 400., 200., 200.)),
            (diagonal, rect(650., 0., 100., 100.)),
        ];
        assert_eq!(
            directional_window(source, overlapping, Direction::Right),
            Some(far)
        );
    }

    #[test]
    fn new_floating_windows_fit_the_screen_and_step_past_each_other() {
        let screen = rect(0., 0., 1000., 800.);
        let none = WindowLayoutConstraints::default();
        // Where the app put it, when that fits.
        let placed = rect(10., 20., 300., 200.);
        assert_eq!(initial_frame(screen, none, Some(placed), placed.size), placed);
        // Too big: 70% of the screen, centred.
        let first = initial_frame(screen, none, None, CGSize::new(2000., 400.));
        assert_eq!(first, rect(150., 200., 700., 400.));
        // A window's minimum size wins over the 70% share.
        let wide = WindowLayoutConstraints {
            min_width: 900.0,
            ..WindowLayoutConstraints::default()
        };
        assert_eq!(
            initial_frame(screen, wide, None, CGSize::new(2000., 400.)).size.width,
            900.
        );
        // A window of another size centred on the same spot steps away too.
        let concentric = initial_frame(screen, none, None, CGSize::new(500., 300.));
        let second = step_past(concentric, screen, &[first]);
        assert_eq!(second.origin, CGPoint::new(286., 286.));
        // The first step lands on the second window's centre, so it steps once more.
        let third = step_past(first, screen, &[first, second]);
        assert_eq!(third.origin, CGPoint::new(222., 272.));
        // A step that would leave the screen stays at the last spot inside it.
        let crowded: Vec<_> = (0..20)
            .map(|i| rect(150. + 36. * i as f64, 200. + 36. * i as f64, 700., 400.))
            .collect();
        let last = step_past(first, screen, &crowded);
        assert!(last.max().x <= screen.max().x && last.max().y <= screen.max().y);
        // Windows turning floating together spread along a diagonal.
        let spread: Vec<_> = (0..3).map(|i| spread_frame(first, screen, i, 3).origin).collect();
        assert_eq!(spread, vec![
            CGPoint::new(114., 164.),
            CGPoint::new(150., 200.),
            CGPoint::new(186., 236.)
        ]);
    }

    #[test]
    fn identity_transfer_replaces_provisional_target_state() {
        let mut floating = FloatingManager::new();
        let restored_tiled = WindowId::new(1, 1);
        let provisional_live = WindowId::new(2, 2);

        floating.add_floating(provisional_live);
        floating.set_fullscreen(provisional_live, Some(FloatingFullscreenKind::Full));

        floating.transfer_window_identity(restored_tiled, provisional_live);

        assert!(!floating.is_floating(provisional_live));
        assert_eq!(floating.fullscreen_kind(provisional_live), None);
    }

    #[test]
    fn identity_transfer_and_app_exit_carry_the_hand_float_record() {
        let mut floating = FloatingManager::new();
        let (saved_hand, live_flag) = (WindowId::new(10, 1), WindowId::new(20, 1));
        floating.add_floating_for_flag(live_flag, true);
        floating.add_floating_by_hand(saved_hand);
        floating.transfer_window_identity(saved_hand, live_flag);
        assert!(
            floating.floated_by_hand(live_flag),
            "transferring a hand float onto a provisional flag float lost the hand record"
        );

        let (from_flag, to_hand) = (WindowId::new(30, 1), WindowId::new(40, 1));
        floating.add_floating_for_flag(from_flag, true);
        floating.add_floating_by_hand(to_hand);
        floating.transfer_window_identity(from_flag, to_hand);
        assert!(
            !floating.floated_by_hand(to_hand) && !floating.floated_by_hand(from_flag),
            "transferring a flag float onto a hand float kept the target's stale hand record"
        );

        let exiting = WindowId::new(50, 1);
        floating.add_floating_by_hand(exiting);
        floating.remove_all_for_pid(50);
        assert!(
            !floating.floated_by_hand(exiting),
            "an app's exit left its window in the hand record"
        );
    }

    #[test]
    fn halves_respect_outer_and_inner_gaps() {
        use crate::common::config::GapSettings;
        use crate::layout_engine::utils::compute_tiling_area;

        let screen = rect(0., 25., 1440., 875.);
        let mut gaps = GapSettings::default();
        assert_eq!(compute_tiling_area(screen, &gaps), screen);
        assert_eq!(
            half_frame(
                compute_tiling_area(screen, &gaps),
                gaps.inner.horizontal,
                HalfSide::Left
            ),
            rect(0., 25., 720., 875.)
        );
        assert_eq!(
            half_frame(
                compute_tiling_area(screen, &gaps),
                gaps.inner.horizontal,
                HalfSide::Right
            ),
            rect(720., 25., 720., 875.)
        );

        gaps.outer.top = 8.0;
        gaps.outer.left = 8.0;
        gaps.outer.bottom = 8.0;
        gaps.outer.right = 8.0;
        gaps.inner.horizontal = 8.0;
        let u = compute_tiling_area(screen, &gaps);
        assert_eq!(u, rect(8., 33., 1424., 859.));
        let left = half_frame(u, gaps.inner.horizontal, HalfSide::Left);
        let right = half_frame(u, gaps.inner.horizontal, HalfSide::Right);
        assert_eq!(left, rect(8., 33., 708., 859.));
        assert_eq!(right, rect(724., 33., 708., 859.));
        assert!(frame_fills_half(rect(11., 35., 705., 856.), left));
        assert!(!frame_fills_half(rect(13., 33., 708., 859.), left));
    }

    #[test]
    fn floating_resize_moves_only_free_edges_and_clamps() {
        let usable = rect(8., 8., 1424., 884.);
        // Free window grows and shrinks by 30 pt on all four edges.
        let free = rect(300., 200., 400., 300.);
        assert_eq!(
            resize_floating_frame(free, usable, true),
            Some(rect(270., 170., 460., 360.))
        );
        assert_eq!(
            resize_floating_frame(free, usable, false),
            Some(rect(330., 230., 340., 240.))
        );

        // Left half: left, top, and bottom are pinned; only the right edge moves.
        let left_half = rect(8., 8., 708., 884.);
        assert_eq!(
            resize_floating_frame(left_half, usable, true),
            Some(rect(8., 8., 738., 884.))
        );
        assert_eq!(
            resize_floating_frame(left_half, usable, false),
            Some(rect(8., 8., 678., 884.))
        );

        // Right half: right, top, and bottom are pinned; only the left edge moves.
        let right_half = rect(724., 8., 708., 884.);
        assert_eq!(
            resize_floating_frame(right_half, usable, true),
            Some(rect(694., 8., 738., 884.))
        );
        assert_eq!(
            resize_floating_frame(right_half, usable, false),
            Some(rect(754., 8., 678., 884.))
        );

        // Edges within 6 pt of the usable area stay put; beyond 6 pt move and clamp to usable.
        let near_edge = rect(14., 15., 1410., 870.);
        let grown = resize_floating_frame(near_edge, usable, true).unwrap();
        assert_eq!(grown.origin.x, 14.); // 6 pt from left -> stays put
        assert_eq!(grown.origin.y, 8.); // 7 pt from top -> moves, clamped to 8
        assert_eq!(grown.max().x, 1432.); // 8 pt from right -> moves, clamped to 1432
        assert_eq!(grown.max().y, 892.); // 7 pt from bottom -> moves, clamped to 892

        // All four edges on usable: grow does nothing, shrink moves all four inward.
        assert_eq!(resize_floating_frame(usable, usable, true), None);
        assert_eq!(
            resize_floating_frame(usable, usable, false),
            Some(rect(38., 38., 1364., 824.))
        );

        // Shrink stops at 200 x 150.
        let small = rect(300., 300., 220., 170.);
        assert_eq!(
            resize_floating_frame(small, usable, false),
            Some(rect(310., 310., 200., 150.))
        );
        assert_eq!(
            resize_floating_frame(rect(310., 310., 200., 150.), usable, false),
            None
        );

        // Overhanging windows on every side stay inside usable and never fall below 200 x 150.
        for overhanging in [
            rect(-100., 100., 250., 300.), // left overhang
            rect(1350., 100., 250., 300.), // right overhang
            rect(300., -100., 400., 200.), // top overhang
            rect(300., 820., 400., 200.),  // bottom overhang
            rect(-400., 100., 250., 300.), // fully off left
            rect(2000., 100., 250., 300.), // fully off right
        ] {
            for grow in [true, false] {
                let resized = resize_floating_frame(overhanging, usable, grow)
                    .expect("overhanging frame should clamp into usable");
                assert!(resized.origin.x >= usable.origin.x);
                assert!(resized.origin.y >= usable.origin.y);
                assert!(resized.max().x <= usable.max().x);
                assert!(resized.max().y <= usable.max().y);
                assert!(
                    resized.size.width >= FLOATING_MIN_WIDTH
                        && resized.size.height >= FLOATING_MIN_HEIGHT,
                    "overhanging={overhanging:?} grow={grow} -> {resized:?}"
                );
            }
        }

        // Small windows flush against an edge never enlarge on shrink, and grow by 30 pt only.
        let tiny_flush = rect(8., 8., 120., 100.);
        assert_eq!(resize_floating_frame(tiny_flush, usable, false), None);
        assert_eq!(
            resize_floating_frame(tiny_flush, usable, true),
            Some(rect(8., 8., 150., 130.))
        );

        // Non-finite or degenerate bounds never panic and return None.
        for bad_usable in [
            rect(f64::NAN, 0., 1000., 800.),
            rect(0., f64::INFINITY, 1000., 800.),
            rect(0., 0., f64::NAN, 800.),
            rect(0., 0., -100., 800.),
            rect(0., 0., 0., 800.),
        ] {
            assert_eq!(resize_floating_frame(free, bad_usable, true), None);
            assert_eq!(resize_floating_frame(free, bad_usable, false), None);
        }
        assert_eq!(
            resize_floating_frame(rect(f64::NAN, 100., 400., 300.), usable, true),
            None
        );
    }
}
