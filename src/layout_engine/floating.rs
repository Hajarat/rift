// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use rift_protocol::DirectionalDistance;
use serde::{Deserialize, Serialize};

use crate::actor::app::{WindowId, pid_t};
use crate::common::collections::{BTreeExt, BTreeSet, HashMap, HashSet};
use crate::layout_engine::Direction;
use crate::layout_engine::systems::WindowLayoutConstraints;
use crate::sys::screen::SpaceId;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FloatingFullscreenKind {
    Full,
    WithinGaps,
}

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct FloatingManager {
    floating_windows: BTreeSet<WindowId>,
    #[serde(skip)]
    active_floating_windows: HashMap<SpaceId, HashMap<pid_t, HashSet<WindowId>>>,
    last_floating_focus: Option<WindowId>,
    #[serde(skip)]
    fullscreen_windows: HashMap<WindowId, FloatingFullscreenKind>,
    /// Floating windows the user floated by hand that no floating workspace has laid out since.
    /// Every other floating window floats for an app rule (the window store says which) or for
    /// its workspace's flag, so only this one reason is recorded. It is saved with the rest, so
    /// a restart keeps it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    by_hand: BTreeSet<WindowId>,
}

impl FloatingManager {
    pub(crate) fn new() -> Self { Self::default() }

    pub(crate) fn is_floating(&self, window_id: WindowId) -> bool {
        self.floating_windows.contains(&window_id)
    }

    /// Saved floating windows leave the live marker set: they exist as restoration candidates
    /// until they match a window.
    /// The hand-float record stays, keyed by the saved identities, until each is matched to a
    /// live window or discarded.
    pub(crate) fn take_persisted_windows(&mut self) -> BTreeSet<WindowId> {
        let marked = std::mem::take(&mut self.floating_windows);
        self.by_hand.retain(|window| marked.contains(window));
        marked
    }

    /// A saved window that matched no live window leaves no hand-float record behind, unless a
    /// live window that floats shares its identity.
    pub(crate) fn forget_saved_window(&mut self, window_id: WindowId) {
        if !self.floating_windows.contains(&window_id) {
            self.by_hand.remove(&window_id);
        }
    }

    /// The serialized view of `windows`, which are live and pending floating windows alike.
    pub(crate) fn persisted_view(&self, windows: impl Iterator<Item = WindowId>) -> Self {
        let floating_windows: BTreeSet<_> = windows.collect();
        Self {
            last_floating_focus: self
                .last_floating_focus
                .filter(|focus| floating_windows.contains(focus)),
            by_hand: self
                .by_hand
                .iter()
                .copied()
                .filter(|window| floating_windows.contains(window))
                .collect(),
            floating_windows,
            ..Self::default()
        }
    }

    pub(crate) fn add_floating(&mut self, window_id: WindowId) {
        self.floating_windows.insert(window_id);
    }

    /// The user floats a window with toggle_window_floating.
    pub(crate) fn add_floating_by_hand(&mut self, window_id: WindowId) {
        self.floating_windows.insert(window_id);
        self.by_hand.insert(window_id);
    }

    /// A floating workspace lays the window out, so from now on it floats for the flag.
    pub(crate) fn add_floating_for_flag(&mut self, window_id: WindowId) {
        self.floating_windows.insert(window_id);
        self.by_hand.remove(&window_id);
    }

    pub(crate) fn floated_by_hand(&self, window_id: WindowId) -> bool {
        self.by_hand.contains(&window_id)
    }

    pub(crate) fn remove_floating(&mut self, window_id: WindowId) {
        self.floating_windows.remove(&window_id);
        self.by_hand.remove(&window_id);
        self.fullscreen_windows.remove(&window_id);
        self.remove_active_entries(window_id);
        if self.last_floating_focus == Some(window_id) {
            self.last_floating_focus = None;
        }
    }

    pub(crate) fn set_fullscreen(
        &mut self,
        window_id: WindowId,
        kind: Option<FloatingFullscreenKind>,
    ) {
        match kind {
            Some(k) => {
                self.fullscreen_windows.insert(window_id, k);
            }
            None => {
                self.fullscreen_windows.remove(&window_id);
            }
        }
    }

    pub(crate) fn fullscreen_kind(&self, window_id: WindowId) -> Option<FloatingFullscreenKind> {
        self.fullscreen_windows.get(&window_id).copied()
    }

    pub(crate) fn add_active(&mut self, space: SpaceId, pid: pid_t, wid: WindowId) {
        self.active_floating_windows
            .entry(space)
            .or_default()
            .entry(pid)
            .or_default()
            .insert(wid);
    }

    pub(crate) fn remove_active(&mut self, space: SpaceId, pid: pid_t, wid: WindowId) {
        if let Some(space_map) = self.active_floating_windows.get_mut(&space) {
            if let Some(app_set) = space_map.get_mut(&pid) {
                app_set.remove(&wid);
                if app_set.is_empty() {
                    space_map.remove(&pid);
                }
            }
        }
    }

    pub(crate) fn remove_active_for_window(&mut self, window_id: WindowId) {
        self.remove_active_entries(window_id);
    }

    pub(crate) fn transfer_window_identity(&mut self, from: WindowId, to: WindowId) {
        if from == to {
            return;
        }

        // Identity transfer is replacement, not union. `to` may already have provisional live
        // state while `from` carries restored state. Keeping both lets stale floating/fullscreen
        // flags survive reconciliation and disagree with the restored workspace tree.
        let was_floating = self.floating_windows.remove(&from);
        self.floating_windows.remove(&to);
        if was_floating {
            self.floating_windows.insert(to);
        }
        let by_hand = self.by_hand.remove(&from);
        self.by_hand.remove(&to);
        if by_hand {
            self.by_hand.insert(to);
        }

        let fullscreen = self.fullscreen_windows.remove(&from);
        self.fullscreen_windows.remove(&to);
        if let Some(k) = fullscreen {
            self.fullscreen_windows.insert(to, k);
        }

        let active_spaces: Vec<_> = self
            .active_floating_windows
            .iter()
            .filter_map(|(space, apps)| {
                apps.get(&from.pid)
                    .is_some_and(|windows| windows.contains(&from))
                    .then_some(*space)
            })
            .collect();
        self.remove_active_entries(from);
        self.remove_active_entries(to);
        for space in active_spaces {
            self.add_active(space, to.pid, to);
        }

        if self.last_floating_focus == Some(from) {
            self.last_floating_focus = Some(to);
        }
    }

    pub(crate) fn active_windows(&self, space: SpaceId) -> impl Iterator<Item = WindowId> + '_ {
        self.active_floating_windows
            .get(&space)
            .into_iter()
            .flat_map(|apps| apps.values().flatten().copied())
    }

    pub(crate) fn is_active(&self, space: SpaceId, window: WindowId) -> bool {
        self.active_floating_windows
            .get(&space)
            .and_then(|apps| apps.get(&window.pid))
            .is_some_and(|windows| windows.contains(&window))
    }

    pub(crate) fn set_last_focus(&mut self, wid: Option<WindowId>) {
        self.last_floating_focus = wid;
    }

    pub(crate) fn last_focus(&self) -> Option<WindowId> { self.last_floating_focus }

    pub(crate) fn remove_all_for_pid(&mut self, pid: pid_t) {
        let _ = self.floating_windows.remove_all_for_pid(pid);
        self.by_hand.retain(|w| w.pid != pid);

        self.fullscreen_windows.retain(|w, _| w.pid != pid);

        for space_map in self.active_floating_windows.values_mut() {
            space_map.remove(&pid);
        }

        if let Some(focus) = self.last_floating_focus {
            if focus.pid == pid {
                self.last_floating_focus = None;
            }
        }
    }

    pub(crate) fn rebuild_active_for_workspace(
        &mut self,
        space: SpaceId,
        windows_in_workspace: Vec<WindowId>,
    ) {
        let space_map = self.active_floating_windows.entry(space).or_default();
        space_map.clear();
        for wid in windows_in_workspace.into_iter().filter(|&w| self.floating_windows.contains(&w))
        {
            space_map.entry(wid.pid).or_default().insert(wid);
        }
    }

    pub(crate) fn remap_space(&mut self, old_space: SpaceId, new_space: SpaceId) {
        if old_space == new_space {
            return;
        }

        let mut merged = self.active_floating_windows.remove(&new_space).unwrap_or_default();

        if let Some(old) = self.active_floating_windows.remove(&old_space) {
            for (pid, windows) in old {
                merged.entry(pid).or_default().extend(windows);
            }
        }

        if !merged.is_empty() {
            self.active_floating_windows.insert(new_space, merged);
        }
    }

    fn remove_active_entries(&mut self, window_id: WindowId) {
        for space_map in self.active_floating_windows.values_mut() {
            if let Some(app_set) = space_map.get_mut(&window_id.pid) {
                app_set.remove(&window_id);
                if app_set.is_empty() {
                    space_map.remove(&window_id.pid);
                }
            }
        }
    }
}

/// How far a new floating window steps from one that already sits where it would appear.
const CASCADE_STEP: f64 = 36.0;
/// The largest share of the screen a new floating window takes on each axis.
const NEW_WINDOW_SCREEN_SHARE: f64 = 0.7;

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
        // Equal candidates (windows sharing a frame) go to the lowest window id, not to
        // whichever the caller listed first.
        if best.is_none_or(|(best_window, outside, previous)| {
            (!overlaps)
                .cmp(&outside)
                .then(distance.total_cmp(&previous))
                .then(window.cmp(&best_window))
                .is_lt()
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
        let space = SpaceId::new(3);

        floating.add_floating(provisional_live);
        floating.set_fullscreen(provisional_live, Some(FloatingFullscreenKind::Full));
        floating.add_active(space, provisional_live.pid, provisional_live);

        floating.transfer_window_identity(restored_tiled, provisional_live);

        assert!(!floating.is_floating(provisional_live));
        assert_eq!(floating.fullscreen_kind(provisional_live), None);
        assert!(!floating.is_active(space, provisional_live));
    }

    #[test]
    fn identity_transfer_and_app_exit_carry_the_hand_float_record() {
        let mut floating = FloatingManager::new();
        let (saved_hand, live_flag) = (WindowId::new(10, 1), WindowId::new(20, 1));
        floating.add_floating_for_flag(live_flag);
        floating.add_floating_by_hand(saved_hand);
        floating.transfer_window_identity(saved_hand, live_flag);
        assert!(
            floating.floated_by_hand(live_flag),
            "transferring a hand float onto a provisional flag float lost the hand record"
        );

        let (from_flag, to_hand) = (WindowId::new(30, 1), WindowId::new(40, 1));
        floating.add_floating_for_flag(from_flag);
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
}
