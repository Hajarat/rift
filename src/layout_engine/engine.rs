// Modified in the Hajarat/rift fork, December 2026: reasons on its allow attributes, for the lint gates.
// Also three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
// Also moving a window to another display without focusing it.
use std::sync::Arc;

use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use rift_protocol::{FloatingWindowSize, FloatingWindowSizePreset, ToggleWindowFloatingOptions};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use super::{Direction, FloatingManager, LayoutId, LayoutSystemKind, ResizeOrientation};
#[cfg(test)]
use crate::actor::app::AppInfo;
use crate::actor::app::{WindowId, pid_t};
use crate::common::collections::{HashMap, HashSet};
use crate::common::config::{
    GapSettings, LayoutMode, LayoutSettings, WindowInsertionPoint, WorkspaceSelector,
};
use crate::layout_engine::LayoutSystem;
use crate::layout_engine::floating::{
    FloatingFullscreenKind, HalfSide, frame_fills_half, half_frame, resize_floating_frame,
};
use crate::layout_engine::systems::{
    Focus, GroupEdit, HeldLayoutSystem, LayoutEdit, WindowChange, WindowLayoutConstraints,
    WindowQuery,
};
use crate::layout_engine::utils::compute_tiling_area;
use crate::model::app_rules::{
    AppRuleFrame, AppRuleOutcome, AppRulePlacement, AppRuleResize, AppRuleWorkspaceFocus,
};
use crate::model::virtual_workspace::{
    VirtualWorkspace, VirtualWorkspaceId, WorkspaceContext, WorkspaceStore,
};
use crate::model::{
    AppRuleEffects, AppRuleEngine, AppRuleResult, FloatingPositionStore, WindowRuleContext,
    WindowStore, WindowVisibility,
};
use crate::sys::screen::SpaceId;

mod persistence;

use persistence::PersistenceState;
pub use persistence::{RestoreReport, RestoreRequest, RestoreScope, RestoreSource};
pub use rift_protocol::LayoutCommand;

const SMART_FLOATING_WIDTH_RATIO: f64 = 0.8;
const SMART_FLOATING_HEIGHT_RATIO: f64 = 0.93;

#[derive(Clone, Copy)]
pub(crate) struct DropPreview {
    pub frame: CGRect,
    pub same_slot: bool,
}

impl DropPreview {
    pub(crate) fn action(
        self,
        action: crate::layout_engine::WindowDropAction,
        center: crate::common::config::MouseDropAction,
    ) -> crate::layout_engine::WindowDropAction {
        if self.same_slot && matches!(action, crate::layout_engine::WindowDropAction::Insert(_)) {
            center.into()
        } else {
            action
        }
    }
}

fn interval_gap(a_min: f64, a_max: f64, b_min: f64, b_max: f64) -> f64 {
    (b_min - a_max).max(a_min - b_max).max(0.0)
}

fn requested_floating_frame(
    mut frame: CGRect,
    screen: CGRect,
    center: bool,
    size: Option<FloatingWindowSize>,
) -> CGRect {
    if let Some(size) = size {
        frame.size = match size {
            FloatingWindowSize::Dimensions { w, h } => CGSize::new(w, h),
            FloatingWindowSize::Preset(FloatingWindowSizePreset::Smart) => CGSize::new(
                screen.size.width * SMART_FLOATING_WIDTH_RATIO,
                screen.size.height * SMART_FLOATING_HEIGHT_RATIO,
            ),
        };
    }
    if center {
        frame.origin = CGPoint::new(
            screen.mid().x - frame.size.width / 2.0,
            screen.mid().y - frame.size.height / 2.0,
        );
    }
    frame
}

#[derive(Debug, Clone)]
pub struct GroupContainerInfo {
    pub node_id: crate::model::tree::NodeId,
    pub container_kind: super::LayoutKind,
    pub frame: CGRect,
    pub total_count: usize,
    pub selected_index: usize,
    pub window_ids: Vec<crate::actor::app::WindowId>,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(test), allow(dead_code, reason = "used by the tests"))]
pub(crate) struct WindowLayoutInfo {
    pub(crate) window_id: WindowId,
    pub(crate) title: Option<String>,
    pub(crate) ax_role: Option<String>,
    pub(crate) ax_subrole: Option<String>,
    pub(crate) is_resizable: bool,
    pub(crate) current_size: CGSize,
    pub(crate) min_size: Option<CGSize>,
    pub(crate) max_size: Option<CGSize>,
}

#[derive(Debug, Clone)]
pub struct ResolvedWindow {
    pub(crate) info: WindowLayoutInfo,
    pub(crate) effects: AppRuleEffects,
}

#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum LayoutEvent {
    /// Admit or update one window without making claims about any sibling window.
    WindowObserved(SpaceId, ResolvedWindow),
    #[cfg(test)]
    #[allow(private_interfaces, reason = "the type is internal to this API")]
    TestWindowsObserved(SpaceId, Vec<WindowLayoutInfo>, Option<AppInfo>),
    AppClosed(pid_t),
    WindowAdded(SpaceId, WindowId),
    WindowRemoved(WindowId),
    WindowRemovedPreserveFloating(WindowId),
    /// Suspend projection only; lifecycle state is owned by the window store.
    WindowSuspended(WindowId),
    WindowFocused(SpaceId, WindowId),
    WindowResized {
        wid: WindowId,
        old_frame: CGRect,
        new_frame: CGRect,
        screens: Arc<[(SpaceId, CGRect, Option<String>)]>,
    },
    SpaceExposed(SpaceId, CGSize),
}

#[cfg(test)]
impl LayoutEvent {
    fn windows_observed(
        space: SpaceId,
        _pid: pid_t,
        windows: Vec<WindowLayoutInfo>,
        app: Option<AppInfo>,
    ) -> Self {
        Self::TestWindowsObserved(space, windows, app)
    }
}

#[must_use]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventResponse {
    /// Whether handling the request changed layout-engine state.
    #[serde(default)]
    pub changed: bool,
    pub raise_windows: Vec<WindowId>,
    pub focus_window: Option<WindowId>,
    pub boundary_hit: Option<Direction>,
    /// Destination presentation context, resolved once by the command.
    #[serde(default)]
    pub workspace_space: Option<SpaceId>,
    /// Logical relocations needing native placement before arrangement.
    #[serde(default)]
    pub transferred_windows: Vec<WindowId>,
    /// Space edited by a command whose target may differ from the command display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_space: Option<SpaceId>,
    /// Directional focus reached a display whose active workspace has no windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_empty_space: Option<SpaceId>,
}

#[must_use]
pub struct LayoutEventOutcome {
    pub response: EventResponse,
    pub(crate) app_rules: AppRuleOutcome,
}

impl std::ops::Deref for LayoutEventOutcome {
    type Target = EventResponse;

    fn deref(&self) -> &Self::Target { &self.response }
}

#[derive(Default)]
struct LayoutConstraints {
    windows: HashMap<WindowId, WindowLayoutConstraints>,
    revision: u64,
}

impl LayoutConstraints {
    fn insert(&mut self, window: WindowId, constraints: WindowLayoutConstraints) {
        if self.windows.insert(window, constraints) != Some(constraints) {
            self.revision += 1;
        }
    }

    fn remove(&mut self, window: &WindowId) -> Option<WindowLayoutConstraints> {
        let removed = self.windows.remove(window);
        self.revision += u64::from(removed.is_some());
        removed
    }

    fn set_width(&mut self, window: WindowId, width: f64) {
        if let Some(constraints) = self.windows.get_mut(&window)
            && constraints.locked_width != width
        {
            constraints.locked_width = width;
            self.revision += 1;
        }
    }

    fn add_window(
        &self,
        system: &mut LayoutSystemKind,
        layout: LayoutId,
        window: WindowId,
        direction: Option<Direction>,
    ) {
        match system {
            LayoutSystemKind::Bsp(bsp) if direction.is_none() => {
                bsp.insert_with_constraints(layout, window, &self.windows);
            }
            LayoutSystemKind::Scrolling(scrolling) => {
                scrolling.insert_with_constraints(
                    layout,
                    window,
                    &self.windows,
                    Some(self.revision),
                );
            }
            _ => system.update(WindowChange::Add(layout, window, direction)),
        }
    }

    fn prepare(
        &self,
        system: &mut LayoutSystemKind,
        layout: LayoutId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
    ) {
        match system {
            LayoutSystemKind::Scrolling(scrolling) => {
                scrolling.prepare(layout, screen, &self.windows, Some(self.revision), gaps);
            }
            LayoutSystemKind::Bsp(bsp) => bsp.prepare_split_area(layout, screen, gaps),
            _ => {}
        }
    }
}

enum WindowRelocation {
    Workspace,
    Observed,
    Drop(Option<LayoutSystemKind>),
    Directional(Direction),
}

pub struct LayoutEngine {
    floating: FloatingManager,
    floating_positions: FloatingPositionStore,
    app_rules: AppRuleEngine,
    focused_window: Option<WindowId>,
    insertion_cursor: Option<(SpaceId, VirtualWorkspaceId, LayoutId, WindowId)>,
    window_layout_constraints: LayoutConstraints,
    workspaces: WorkspaceStore,
    layout_settings: LayoutSettings,
    space_display_map: HashMap<SpaceId, Option<String>>,
    display_last_space: HashMap<String, SpaceId>,
    persistence: PersistenceState,
    /// Legacy strip commands report boundary excess; workspace arbitration lives here.
    scroll_boundary: Option<((VirtualWorkspaceId, LayoutId, Direction), f64)>,
    // Display-relocation recovery only; temporary absence never snapshots topology.
    native_layouts:
        HashMap<VirtualWorkspaceId, (LayoutSystemKind, super::workspaces::WorkspaceLayoutState)>,
    native_reconcile_batch: Option<HashSet<VirtualWorkspaceId>>,
    // Tile changes awaiting the next presentation of their owning Space.
    retile_workspaces: HashSet<VirtualWorkspaceId>,
    // Windows a display departure moved to another display, by where they came from.
    evicted: HashMap<WindowId, EvictedWindow>,
    // Workspaces whose flag just turned on: their windows spread out when next shown.
    spread_floating: HashSet<VirtualWorkspaceId>,
}

/// Where a display departure moved a window from, so the display's return can put it back
/// at the same workspace position instead of the active one.
#[derive(Debug)]
struct EvictedWindow {
    display: String,
    ordinal: usize,
    /// The assignment the departure gave the window. If the window has since been placed
    /// anywhere else, the user (or another change) decided and the record no longer applies.
    landed: VirtualWorkspaceId,
}

pub(crate) struct WorkspaceLayoutQuerySnapshot {
    pub workspace_id: VirtualWorkspaceId,
    pub workspace_index: usize,
    pub is_active: bool,
    pub mode: LayoutMode,
    pub floating: bool,
    pub selected_window: Option<WindowId>,
    pub container_tree: rift_protocol::ContainerTreeNode,
}

impl LayoutEngine {
    pub fn focused_window(&self) -> Option<WindowId> { self.focused_window }

    pub(crate) fn apply_window_drop(
        &mut self,
        request: crate::layout_engine::WindowDropRequest,
    ) -> bool {
        self.insertion_cursor = None;
        if self.active_workspace_floating_at(request.space) {
            return false;
        }
        let Some((workspace, layout)) = self.workspaces.active_layout_for_space(request.space)
        else {
            return false;
        };
        self.forget_native_layout_for_window_id(request.source);
        self.native_layouts.remove(&workspace);
        self.workspaces[workspace]
            .layout_system
            .edit(layout, LayoutEdit::Drop {
                source: request.source,
                target: request.target,
                action: request.action,
            })
            .changed()
    }

    /// Validate a prospective drop on a workspace-local tree before touching membership.
    /// The regular relocation and target-drop primitives perform the committed operation.
    pub(crate) fn relocate_window_with_drop(
        &mut self,
        windows: &mut WindowStore,
        drop: &crate::layout_engine::WorkspaceDropRequest,
    ) -> bool {
        let Some(source) = windows.workspace_for_window(drop.window) else {
            return false;
        };
        if !self.workspaces.workspaces.contains_key(source) {
            return false;
        }
        let destination = drop.workspace;
        let Some(space) = self.workspaces.workspaces.get(destination).map(|ws| ws.space) else {
            return false;
        };
        let floating = self.is_window_floating(drop.window);
        let Some(layout) = self.workspaces.active_layout(space, destination) else {
            return false;
        };
        let different = source != destination;
        let prospective = if floating {
            let Some(frame) = drop.frame else { return false };
            if ![
                frame.origin.x,
                frame.origin.y,
                frame.size.width,
                frame.size.height,
            ]
            .iter()
            .all(|v| v.is_finite())
                || frame.size.width <= 0.0
                || frame.size.height <= 0.0
            {
                return false;
            }
            if drop.target.is_some()
                || (!different
                    && self.get_floating_position(destination, drop.window) == Some(frame))
            {
                return false;
            }
            None
        } else {
            if drop.frame.is_some() {
                return false;
            }

            if let Some((target, action)) = drop.target {
                if (target == drop.window
                    && !matches!(
                        action,
                        crate::layout_engine::WindowDropAction::Move(_)
                            | crate::layout_engine::WindowDropAction::ConsumeOrExpel(_)
                    ))
                    || windows.workspace_for_window(target) != Some(destination)
                    || self.is_window_floating(target)
                {
                    return false;
                }
                let Some((mut tree, before)) =
                    self.prospective_drop_tree(destination, layout, drop.window, target, action)
                else {
                    return false;
                };
                if before.is_some() && before == tree.window_slot(layout, drop.window) {
                    return false;
                }
                tree.focus(layout, Focus::Select(drop.window)).handled;
                Some(tree)
            } else if different {
                None // Generic relocation already inserts a rendered member.
            } else {
                return false;
            }
        };
        if different {
            if !self.relocate_window_to_workspace(
                windows,
                source,
                (space, destination),
                drop.window,
                WindowRelocation::Drop(prospective),
            ) {
                return false;
            }
        } else if let Some(tree) = prospective {
            self.native_layouts.remove(&destination);
            self.workspaces[destination].layout_system = tree;
        }
        if self.focused_window == Some(drop.window) {
            self.focused_window = None;
        }
        if let Some(frame) = drop.frame {
            windows.clear_floating_display_geometry(drop.window);
            self.store_floating_position(destination, drop.window, frame);
        }
        self.workspaces.set_last_focused_window(space, destination, Some(drop.window));
        true
    }

    /// Return the visible logical tiles eligible for drag targeting.
    /// Hidden members of stacked/grouped containers are excluded.
    pub(crate) fn drop_scene_windows(&self, space: SpaceId, source: WindowId) -> Vec<WindowId> {
        if self.active_workspace_floating_at(space) {
            return Vec::new();
        }
        let Some((workspace, layout)) = self.workspaces.active_layout_for_space(space) else {
            return Vec::new();
        };
        let system = &self.workspaces[workspace].layout_system;
        let mut windows = system.windows(layout, WindowQuery::Visible);
        for window in system.windows(layout, WindowQuery::Stack(source)) {
            if !windows.contains(&window) {
                windows.push(window);
            }
        }
        windows
    }

    pub(crate) fn drop_preview_frame(
        &self,
        space: SpaceId,
        source: WindowId,
        target: WindowId,
        action: crate::layout_engine::WindowDropAction,
        screen: CGRect,
        display_uuid: Option<&str>,
        stack_line: &crate::common::config::StackLineSettings,
    ) -> Option<DropPreview> {
        let (workspace, layout) = self.workspaces.active_layout_for_space(space)?;
        let system = &self.workspaces[workspace].layout_system;
        if !system.window_participates(source)
            || !system.window_participates(target)
            || !system.contains_window(layout, target)
        {
            return None;
        }
        let gaps = self.layout_settings.gaps.effective_for_display(display_uuid);
        let (mut system, before) =
            self.prospective_drop_tree(workspace, layout, source, target, action)?;
        self.window_layout_constraints.prepare(&mut system, layout, screen, &gaps);
        let frame = self
            .project_arrangement(&system, layout, screen, &gaps, stack_line.reserve())
            .into_iter()
            .find_map(|(window, frame)| (window == source).then_some(frame))?;
        Some(DropPreview {
            frame,
            same_slot: before.is_some() && system.window_slot(layout, source) == before,
        })
    }

    /// The layout a drop of `source` on `target` would leave, and `source`'s slot before it.
    /// A window from elsewhere (no slot) joins the layout first, as the drop adds it.
    fn prospective_drop_tree(
        &self,
        workspace: VirtualWorkspaceId,
        layout: LayoutId,
        source: WindowId,
        target: WindowId,
        action: crate::layout_engine::WindowDropAction,
    ) -> Option<(LayoutSystemKind, Option<Vec<usize>>)> {
        let mut tree = self.workspaces[workspace].layout_system.clone();
        let before = tree.window_slot(layout, source);
        if before.is_none() {
            self.window_layout_constraints.add_window(&mut tree, layout, source, None);
        }
        let changed = tree.edit(layout, LayoutEdit::Drop { source, target, action }).changed();
        changed.then_some((tree, before))
    }

    pub(crate) fn source_move_neighbors(&self, space: SpaceId, source: WindowId) -> [bool; 4] {
        let Some((workspace, layout)) = self.workspaces.active_layout_for_space(space) else {
            return [false; 4];
        };
        let baseline = &self.workspaces[workspace].layout_system;
        let directions = [
            Direction::Left,
            Direction::Right,
            Direction::Up,
            Direction::Down,
        ];
        directions.map(|direction| match baseline {
            LayoutSystemKind::Bsp(system) => system.can_move_window(layout, source, direction),
            LayoutSystemKind::MasterStack(system) => {
                system.can_move_window(layout, source, direction)
            }
            LayoutSystemKind::Scrolling(system) => {
                system.can_move_window(layout, source, direction)
            }
            LayoutSystemKind::Held(_) => false,
        })
    }

    /// Resolve an optional workspace index and snapshot its layout for read-only consumers.
    pub(crate) fn query_workspace_layout(
        &self,
        target: crate::model::virtual_workspace::WorkspaceTarget,
    ) -> Option<WorkspaceLayoutQuerySnapshot> {
        let workspace_id = target.id;
        let workspace = self.workspaces.workspaces.get(workspace_id)?;
        if workspace.space != target.space {
            return None;
        }
        let active = self.workspaces.active_workspace(target.space)?;
        let workspace_index = self.workspaces.workspace_index(target.space, workspace_id)?;
        let layout = workspace.active_layout()?;
        let selected_window = workspace.layout_system.selected_window(layout);
        let container_tree = workspace.layout_system.container_tree(layout);

        Some(WorkspaceLayoutQuerySnapshot {
            workspace_id,
            workspace_index,
            is_active: workspace_id == active,
            mode: workspace.layout_mode,
            floating: workspace.floating,
            selected_window,
            container_tree,
        })
    }

    pub(crate) fn calculate_workspace_layout(
        &self,
        space: SpaceId,
        workspace_id: VirtualWorkspaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
    ) -> Vec<(WindowId, CGRect)> {
        let Some(layout) = self.workspaces.active_layout(space, workspace_id) else {
            return Vec::new();
        };
        self.calculate_arrangement(workspace_id, layout, screen, gaps, stack_line)
    }

    fn calculate_arrangement(
        &self,
        workspace_id: VirtualWorkspaceId,
        layout: LayoutId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
    ) -> Vec<(WindowId, CGRect)> {
        self.project_arrangement(
            &self.workspaces[workspace_id].layout_system,
            layout,
            screen,
            gaps,
            stack_line,
        )
    }

    fn project_arrangement(
        &self,
        system: &LayoutSystemKind,
        layout: LayoutId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
    ) -> Vec<(WindowId, CGRect)> {
        if let LayoutSystemKind::Scrolling(scrolling) = system {
            return scrolling.calculate_frames(
                layout,
                screen,
                &self.window_layout_constraints.windows,
                Some(self.window_layout_constraints.revision),
                gaps,
                true,
            );
        }
        system.calculate_layout(
            layout,
            screen,
            self.layout_settings.stack.stack_offset,
            &self.window_layout_constraints.windows,
            gaps,
            stack_line,
        )
    }

    /// A window joins a workspace's layout. While a window has focus, windows arriving in a row
    /// go one after another (the insertion cursor) rather than each next to the selection.
    fn insert_window(
        &mut self,
        space: SpaceId,
        workspace: VirtualWorkspaceId,
        layout: LayoutId,
        wid: WindowId,
    ) {
        let mode = self.workspaces[workspace].layout_mode;
        let system = &mut self.workspaces[workspace].layout_system;
        let next_to_selection = match system {
            LayoutSystemKind::Held(held) => held.insertion_point(),
            _ => self.layout_settings.window_insertion_point_for(mode),
        } == WindowInsertionPoint::NextToSelection;
        if self.focused_window.is_some() && next_to_selection {
            let anchor = self.insertion_cursor.and_then(
                |(cursor_space, cursor_workspace, cursor_layout, anchor)| {
                    ((cursor_space, cursor_workspace, cursor_layout) == (space, workspace, layout)
                        && system.window_participates(anchor)
                        && system.contains_window(layout, anchor))
                    .then_some(anchor)
                },
            );
            self.insertion_cursor = Some((space, workspace, layout, wid));
            // A held layout's selection is the focus it returns to; the chain only places.
            if let LayoutSystemKind::Held(held) = system {
                return held.add_window_after(layout, wid, anchor);
            }
            if let Some(anchor) = anchor
                && system.selected_window(layout) != Some(anchor)
            {
                let _ = system.focus(layout, Focus::Select(anchor));
            }
        }
        self.window_layout_constraints.add_window(system, layout, wid, None);
    }

    /// Put `system` in place of a workspace's layout system, holding `order`, each window taking
    /// part as it did, and `selected` selected while it takes part.
    fn rebuild_layout(
        &mut self,
        window_store: &WindowStore,
        workspace_id: VirtualWorkspaceId,
        system: LayoutSystemKind,
        order: &[WindowId],
        selected: Option<WindowId>,
    ) {
        // Floats over the tiles keep sitting out too.
        let mut out = self.sitting_out(window_store, workspace_id);
        out.extend(order.iter().filter(|wid| window_store.is_temporarily_unavailable(**wid)));
        self.workspaces[workspace_id].rebuild_with(system, order, &out, selected);
    }

    /// A workspace's windows in its layout's order, then the rest of them (windows a stack or
    /// group selection hides) in id order.
    fn layout_order(
        &self,
        window_store: &WindowStore,
        workspace_id: VirtualWorkspaceId,
        layout: Option<LayoutId>,
    ) -> Vec<WindowId> {
        let system = &self.workspaces[workspace_id].layout_system;
        let mut order = layout
            .map(|layout| system.windows(layout, WindowQuery::All))
            .unwrap_or_default();
        let mut rest: Vec<_> = (window_store.workspace_windows(workspace_id).into_iter())
            .filter(|wid| !order.contains(wid))
            .collect();
        rest.sort();
        order.extend(rest);
        order
    }

    fn switch_workspace_layout_mode(
        &mut self,
        window_store: &WindowStore,
        space: SpaceId,
        workspace_id: VirtualWorkspaceId,
        mode: LayoutMode,
    ) -> bool {
        let Some(workspace) = self.workspaces.workspace_info(space, workspace_id) else {
            return false;
        };
        if workspace.layout_mode == mode {
            return false;
        }
        // A floating workspace keeps holding its windows; the mode is the one the flag going off
        // tiles them in.
        if workspace.floating {
            self.workspaces[workspace_id].layout_mode = mode;
            return true;
        }
        let old_layout = workspace.active_layout();
        let selected = old_layout
            .and_then(|layout| workspace.layout_system.selected_window(layout))
            .filter(|wid| !self.floating.is_floating(*wid));
        let mut order = self.layout_order(window_store, workspace_id, old_layout);
        order.retain(|wid| !self.floating.is_floating(*wid));
        self.forget_native_layout_for_workspace(workspace_id);
        self.workspaces[workspace_id].layout_mode = mode;
        self.tile_afresh(window_store, workspace_id, &order, selected);
        self.retile_workspaces.insert(workspace_id);
        true
    }

    /// Tiles `order` afresh in the workspace's layout mode, selecting `selected`.
    fn tile_afresh(
        &mut self,
        window_store: &WindowStore,
        workspace_id: VirtualWorkspaceId,
        order: &[WindowId],
        selected: Option<WindowId>,
    ) {
        let (mode, space) = (
            self.workspaces[workspace_id].layout_mode,
            self.workspaces[workspace_id].space,
        );
        let scrolling = mode == LayoutMode::Scrolling;
        if scrolling && self.layout_settings.scrolling.preserve_window_sizes {
            for &wid in order {
                self.preserve_scrolling_window_width(window_store, wid);
            }
        }
        let tiles = VirtualWorkspace::create_layout_system(mode, &self.layout_settings);
        self.rebuild_layout(window_store, workspace_id, tiles, order, selected);
        if scrolling {
            self.sync_scrolling_widths_for_space(space);
        }
    }

    /// Turn a workspace's floating flag on or off. On floats every window of the workspace; off
    /// tiles every floating window of it into the workspace's layout again. Remembered floating
    /// frames stay, so turning the flag back on puts each window where it was.
    pub(crate) fn set_workspace_floating(
        &mut self,
        window_store: &WindowStore,
        workspace_id: VirtualWorkspaceId,
        floating: bool,
    ) -> bool {
        let Some(workspace) = self.workspaces.workspaces.get_mut(workspace_id) else {
            return false;
        };
        if workspace.floating == floating {
            return false;
        }
        workspace.floating = floating;
        let space = workspace.space;
        let layout = self.workspaces.active_layout(space, workspace_id);
        let shown = self.workspaces.active_workspace(space) == Some(workspace_id);
        self.forget_native_layout_for_workspace(workspace_id);
        if floating {
            self.spread_floating.insert(workspace_id);
        } else {
            self.spread_floating.remove(&workspace_id);
        }
        // A floating workspace holds its windows untiled (HeldLayoutSystem), in the order they
        // tiled in, and the flag going off tiles them in the order it then holds them in.
        let selected = layout
            .and_then(|layout| self.workspaces[workspace_id].layout_system.selected_window(layout));
        let order = self.layout_order(window_store, workspace_id, layout);
        if floating {
            // Windows the store has float for the flag; a dormant saved window does once it is
            // found here.
            for &wid in order.iter().filter(|wid| window_store.contains_window(**wid)) {
                self.floating.add_floating_for_flag(wid, shown);
                self.floating.attach(wid);
            }
            // Filled in tree order, then given the configured insertion point.
            let held = HeldLayoutSystem::new(WindowInsertionPoint::EndOfTree).into();
            self.rebuild_layout(window_store, workspace_id, held, &order, selected);
            self.workspaces[workspace_id].apply_layout_settings(&self.layout_settings, None);
            self.settle_floating_focus(window_store);
        } else {
            for &wid in &order {
                self.floating.remove_floating(wid);
            }
            self.tile_saved_flag_floats(workspace_id);
            // Tiled afresh, starting from the window that has focus.
            let focused = self.focused_window.filter(|wid| order.contains(wid));
            self.tile_afresh(window_store, workspace_id, &order, focused.or(selected));
        }
        // A workspace that starts floating remembers the floating window focused on it.
        if floating
            && let Some(focused) = self.focused_window
            && window_store.workspace_for_window(focused) == Some(workspace_id)
        {
            self.workspaces[workspace_id].set_last_focused(Some(focused));
        }
        self.retile_workspaces.insert(workspace_id);
        true
    }

    fn response_for_raised_windows(raise_windows: Vec<WindowId>) -> EventResponse {
        if raise_windows.is_empty() {
            EventResponse::default()
        } else {
            EventResponse {
                changed: true,
                raise_windows,

                ..EventResponse::default()
            }
        }
    }

    fn toggle_orientation_for_system<S: LayoutSystem>(
        system: &mut S,
        layout: LayoutId,
        default_orientation: crate::common::config::StackDefaultOrientation,
    ) -> EventResponse {
        if system.parent_of_selection_is_stacked(layout) {
            let toggled_windows = system
                .edit(layout, LayoutEdit::Group(GroupEdit::Stack(default_orientation)))
                .into_windows();
            return Self::response_for_raised_windows(toggled_windows);
        }
        system.edit(layout, LayoutEdit::ToggleOrientation).discard();
        EventResponse::default()
    }

    fn toggle_stack_for_workspace(
        &mut self,
        workspace_id: VirtualWorkspaceId,
        layout: LayoutId,
        default_orientation: crate::common::config::StackDefaultOrientation,
    ) -> EventResponse {
        let system = &mut self.workspaces[workspace_id].layout_system;
        let selected_window = system.selected_window(layout);
        let unstacked_windows = system
            .edit(
                layout,
                LayoutEdit::Group(GroupEdit::Unstack(default_orientation)),
            )
            .into_windows();
        let raised_windows = if !unstacked_windows.is_empty() {
            unstacked_windows
        } else {
            let stacked_windows = system
                .edit(layout, LayoutEdit::Group(GroupEdit::Stack(default_orientation)))
                .into_windows();
            if !stacked_windows.is_empty() {
                stacked_windows
            } else {
                system.windows(layout, WindowQuery::Visible)
            }
        };

        let mut response = Self::response_for_raised_windows(raised_windows);
        if response.changed
            && let Some(selected_window) = selected_window
            && system.focus(layout, Focus::Select(selected_window)).handled
        {
            response.focus_window = Some(selected_window);
        }
        response
    }

    fn collect_group_containers_for_space(
        &self,
        space: SpaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
        selection_path_only: bool,
    ) -> Vec<GroupContainerInfo> {
        let Some((ws_id, layout_id)) = self.workspaces.active_layout_for_space(space) else {
            return Vec::new();
        };
        let stack_offset = self.layout_settings.stack.stack_offset;
        self.workspaces[ws_id].layout_system.collect_group_containers(
            layout_id,
            screen,
            stack_offset,
            &self.window_layout_constraints.windows,
            gaps,
            stack_line,
            selection_path_only,
        )
    }
}

impl LayoutEngine {
    pub fn set_layout_settings(&mut self, settings: &LayoutSettings) {
        self.insertion_cursor = None;
        if &self.layout_settings != settings {
            self.apply_layout_settings(settings);
        }
    }

    // Hydrated systems carry saved settings even though the runtime settings
    // field starts at its default. Loading must apply the current configuration.
    fn apply_layout_settings(&mut self, settings: &LayoutSettings) {
        self.native_layouts.clear();
        self.layout_settings = settings.clone();

        for (_, ws) in self.workspaces.workspaces.iter_mut() {
            let display = self.space_display_map.get(&ws.space).and_then(Option::as_deref);
            ws.apply_layout_settings(settings, display);
        }
    }

    pub(crate) fn update_virtual_workspace_settings(
        &mut self,
        window_store: &WindowStore,
        settings: &crate::common::config::VirtualWorkspaceSettings,
        plan: crate::model::virtual_workspace::WorkspaceSettingsPlan,
    ) {
        let mode_changed = self.workspaces.settings.mode != settings.mode;
        let previous_modes: HashMap<_, _> = self
            .workspaces
            .catalog()
            .filter_map(|id| {
                let workspace = &self.workspaces[id];
                let index = self.workspaces.workspace_index(workspace.space, id)?;
                Some((
                    id,
                    (
                        self.workspaces.resolve_layout_mode_for_workspace(index, &workspace.name),
                        self.workspaces.resolve_floating_for_workspace(index, &workspace.name),
                    ),
                ))
            })
            .collect();
        self.app_rules = AppRuleEngine::new(&settings.app_rules);
        self.workspaces.apply_settings(settings, &self.layout_settings, plan);

        // Changing namespace policy must preserve every existing layout tree.
        let ids: Vec<_> = self.workspaces.catalog().collect();
        for id in ids {
            let workspace = &self.workspaces[id];
            let space = workspace.space;
            let Some(index) = self.workspaces.workspace_index(space, id) else {
                continue;
            };
            let desired = self.workspaces.resolve_layout_mode_for_workspace(index, &workspace.name);
            let floating = self.workspaces.resolve_floating_for_workspace(index, &workspace.name);
            let previous = previous_modes.get(&id).copied();
            if !mode_changed
                && workspace.layout_mode() != desired
                && previous.is_some_and(|(previous, _)| previous != desired)
            {
                self.switch_workspace_layout_mode(window_store, space, id, desired);
            }
            if !mode_changed && previous.is_some_and(|(_, previous)| previous != floating) {
                self.set_workspace_floating(window_store, id, floating);
            }
        }
        for space in self.workspaces.initialized_spaces() {
            self.sync_scrolling_widths_for_space(space);
        }
    }

    pub fn active_layout_mode_at(&self, space: SpaceId) -> LayoutMode {
        self.workspaces
            .active_workspace(space)
            .map(|id| self.workspaces[id].layout_mode())
            .unwrap_or_default()
    }

    /// Whether the workspace shown on `space` lays its windows out as a scrolling strip. A
    /// floating workspace whose mode is scrolling holds its windows: it is no strip.
    pub fn active_layout_is_scrolling(&self, space: SpaceId) -> bool {
        self.workspaces.active_workspace(space).is_some_and(|id| {
            matches!(self.workspaces[id].layout_system, LayoutSystemKind::Scrolling(_))
        })
    }

    pub(crate) fn focus_changes_geometry(&self, space: SpaceId) -> bool {
        self.workspaces
            .active_layout_for_space(space)
            .is_some_and(|(workspace, layout)| {
                let system = &self.workspaces[workspace].layout_system;
                matches!(system, LayoutSystemKind::Scrolling(_))
                    || system.parent_of_selection_is_stacked(layout)
            })
    }

    pub fn layout_specific_animate_settings(&self, space: SpaceId) -> Option<bool> {
        if let Some(ws_id) = self.workspaces.active_workspace(space) {
            match &self.workspaces[ws_id].layout_system {
                LayoutSystemKind::Scrolling(_) => {
                    Some(self.layout_settings.scrolling.animate.unwrap_or(true))
                }
                _ => None,
            }
        } else {
            None
        }
    }

    fn active_floating_windows_in_workspace(
        &self,
        window_store: &WindowStore,
        space: SpaceId,
    ) -> Vec<WindowId> {
        self.floating
            .windows()
            .into_iter()
            .filter(|&window| self.floating_shown(window_store, space, window))
            .collect()
    }

    /// The floating window among `windows` that focus reaches from `source` in `direction`. A
    /// window's position is its own floating frame, not the screen it fills fullscreen.
    fn floating_window_in_direction(
        &self,
        window_store: &WindowStore,
        workspace: VirtualWorkspaceId,
        source: WindowId,
        windows: &[WindowId],
        direction: Direction,
    ) -> Option<WindowId> {
        let frame = |window: WindowId| {
            self.floating_positions
                .get(workspace, window)
                .or_else(|| window_store.window(window).map(|w| w.frame_monotonic))
        };
        let candidates = windows
            .iter()
            .copied()
            .filter(|&window| window != source)
            .filter_map(|window| Some((window, frame(window)?)));
        crate::layout_engine::floating::directional_window(frame(source)?, candidates, direction)
    }

    /// A floating window is shown on `space` when its workspace is the one shown there and it
    /// takes part in that workspace: worked out each time, so no change of the shown workspace
    /// or of the window's membership can leave it stale.
    fn floating_shown(&self, window_store: &WindowStore, space: SpaceId, window: WindowId) -> bool {
        let Some(workspace) = window_store.workspace_for_window(window) else {
            return false;
        };
        self.floating.is_member(window)
            && self.workspaces.active_workspace(space) == Some(workspace)
            && !window_store.is_temporarily_unavailable(window)
            && self
                .workspaces
                .workspaces
                .get(workspace)
                .is_some_and(|workspace| workspace.layout_system.window_participates(window))
    }

    fn preferred_focus_for_workspace(
        &self,
        window_store: &WindowStore,
        workspace_id: VirtualWorkspaceId,
        preferred_focus_window: Option<WindowId>,
    ) -> Option<WindowId> {
        let belongs = |wid: &WindowId| {
            window_store.workspace_for_window(*wid) == Some(workspace_id)
                && !window_store.is_temporarily_unavailable(*wid)
        };
        let workspace = &self.workspaces[workspace_id];
        preferred_focus_window
            .filter(belongs)
            .or_else(|| workspace.last_focused().filter(belongs))
            .or_else(|| {
                let layout = workspace.active_layout()?;
                workspace.layout_system.selected_window(layout).filter(belongs).or_else(|| {
                    workspace
                        .layout_system
                        .windows(layout, WindowQuery::Visible)
                        .into_iter()
                        .find(belongs)
                })
            })
            // Its own floating windows, shown or not (a hidden workspace's are not): the one
            // focused last, else the one floating longest.
            .or_else(|| self.floating.last_focus().filter(belongs))
            .or_else(|| self.floating.windows().into_iter().find(belongs))
    }

    pub fn commit_workspace_focus(
        &mut self,
        window_store: &mut WindowStore,
        space: SpaceId,
        focus_window: Option<WindowId>,
    ) {
        self.insertion_cursor = None;
        let Some(workspace_id) = self.workspaces.active_workspace(space) else {
            self.focused_window = None;
            return;
        };

        let focus_window = focus_window.filter(|wid| {
            window_store.workspace_for_window(*wid) == Some(workspace_id)
                && !window_store.is_temporarily_unavailable(*wid)
        });

        if let Some(wid) = focus_window {
            self.record_focus(window_store, wid);
            if !self.floating.is_floating(wid)
                && let Some(layout) = self.workspaces.active_layout(space, workspace_id)
            {
                let _ = self.workspaces[workspace_id]
                    .layout_system
                    .focus(layout, Focus::Select(wid))
                    .handled;
            }
        } else {
            self.focused_window = None;
            self.workspaces.set_last_focused_window(space, workspace_id, None);
        }
    }

    pub(crate) fn activate_workspace(
        &mut self,
        window_store: &mut WindowStore,
        space: SpaceId,
        workspace_id: VirtualWorkspaceId,
        preferred_focus_window: Option<WindowId>,
    ) -> EventResponse {
        self.insertion_cursor = None;
        if !self.workspaces.set_active_workspace(space, workspace_id) {
            return EventResponse::default();
        }
        EventResponse {
            changed: true,
            workspace_space: Some(space),
            focus_window: self.preferred_focus_for_workspace(
                window_store,
                workspace_id,
                preferred_focus_window,
            ),
            raise_windows: vec![],

            ..EventResponse::default()
        }
    }

    fn switch_to_workspace_id(
        &mut self,
        window_store: &mut WindowStore,
        context: WorkspaceContext<'_>,
        id: VirtualWorkspaceId,
        preferred_focus_window: Option<WindowId>,
    ) -> EventResponse {
        let command_space = context.space;
        if self.workspaces.active_workspace(command_space) == Some(id) {
            return if self.workspaces.settings.workspace_auto_back_and_forth {
                self.switch_to_previous_workspace(window_store, context)
            } else {
                EventResponse::default()
            };
        }
        self.navigate_to_workspace(window_store, command_space, id, preferred_focus_window)
    }

    fn switch_to_previous_workspace(
        &mut self,
        window_store: &mut WindowStore,
        context: WorkspaceContext<'_>,
    ) -> EventResponse {
        self.workspaces
            .previous_target(context)
            .map(|target| self.navigate_to_workspace(window_store, context.space, target.id, None))
            .unwrap_or_default()
    }

    fn navigate_to_workspace(
        &mut self,
        window_store: &mut WindowStore,
        command_space: SpaceId,
        id: VirtualWorkspaceId,
        preferred_focus_window: Option<WindowId>,
    ) -> EventResponse {
        let space = self.workspaces[id].space;
        let was_active = self.workspaces.active_workspace(space) == Some(id);
        if !self.workspaces.set_active_workspace_from(command_space, id) {
            return EventResponse::default();
        }
        if was_active && command_space != space {
            return EventResponse {
                workspace_space: Some(space),
                focus_window: self.preferred_focus_for_workspace(
                    window_store,
                    id,
                    preferred_focus_window,
                ),
                ..EventResponse::default()
            };
        }
        self.activate_workspace(window_store, space, id, preferred_focus_window)
    }

    fn filter_active_workspace_windows(
        &self,
        window_store: &WindowStore,
        space: SpaceId,
        mut windows: Vec<WindowId>,
    ) -> Vec<WindowId> {
        windows.retain(|&window| self.is_active_workspace_window(window_store, space, window));
        windows
    }

    fn filter_active_workspace_window(
        &self,
        window_store: &WindowStore,
        space: SpaceId,
        window: Option<WindowId>,
    ) -> Option<WindowId> {
        window.filter(|&window| self.is_active_workspace_window(window_store, space, window))
    }

    fn is_active_workspace_window(
        &self,
        window_store: &WindowStore,
        space: SpaceId,
        window: WindowId,
    ) -> bool {
        !window_store.is_temporarily_unavailable(window)
            && self.workspaces.is_window_in_active_workspace(window_store, space, window)
    }

    pub fn resize_selection(
        &mut self,
        ws_id: VirtualWorkspaceId,
        layout: LayoutId,
        resize_amount: f64,
    ) {
        self.forget_native_layout_for_workspace(ws_id);
        self.workspaces[ws_id]
            .layout_system
            .edit(layout, LayoutEdit::Resize {
                amount: resize_amount,
                orientation: ResizeOrientation::Horizontal,
            })
            .discard();
    }

    /// Focus is on `wid` now. Its workspace remembers it, which is where focus returns to that
    /// workspace or display, unless it floats over a tiled workspace: a tiled workspace
    /// remembers its tile, and the floating focus, which toggle_focus_floating returns to, the
    /// float over the tiles.
    fn record_focus(&mut self, window_store: &WindowStore, wid: WindowId) {
        self.focused_window = Some(wid);
        let floating = self.floating.is_floating(wid);
        let workspace = window_store
            .workspace_for_window(wid)
            .and_then(|workspace| self.workspaces.workspaces.get_mut(workspace));
        match workspace {
            // Its layout keeps the focused window selected.
            Some(workspace) if workspace.floating => {
                workspace.set_last_focused(Some(wid));
                if let Some(layout) = workspace.active_layout() {
                    let _ = workspace.layout_system.focus(layout, Focus::Select(wid)).handled;
                }
            }
            Some(workspace) if !floating => workspace.set_last_focused(Some(wid)),
            _ if floating => self.floating.set_last_focus(Some(wid)),
            _ => {}
        }
    }

    fn apply_focus_response(
        &mut self,
        window_store: &WindowStore,
        ws_id: VirtualWorkspaceId,
        layout: LayoutId,
        response: &EventResponse,
    ) {
        if let Some(wid) = response.focus_window {
            if !self.floating.is_floating(wid) {
                let _ =
                    self.workspaces[ws_id].layout_system.focus(layout, Focus::Select(wid)).handled;
            }
            self.record_focus(window_store, wid);
        }
    }

    fn move_focus_internal(
        &mut self,
        window_store: &mut WindowStore,
        current: (SpaceId, VirtualWorkspaceId, LayoutId),
        visible_spaces: &[SpaceId],
        visible_space_frames: &HashMap<SpaceId, CGRect>,
        direction: Direction,
        is_floating: bool,
    ) -> EventResponse {
        let (space, ws_id, layout) = current;
        let floating_workspace = self.workspaces[ws_id].floating;
        let floating_here = floating_workspace
            .then(|| self.active_floating_windows_in_workspace(window_store, space));
        let previous = if let Some(floating) = &floating_here {
            self.focused_window.filter(|window| floating.contains(window))
        } else if is_floating {
            self.focused_window
        } else {
            self.workspaces[ws_id].layout_system.selected_window(layout)
        };
        let floating_source = floating_here.as_ref().and_then(|floating| {
            previous.or_else(|| {
                self.workspaces[ws_id]
                    .layout_system
                    .selected_window(layout)
                    .filter(|window| floating.contains(window))
            })
        });

        let commit = |engine: &mut Self,
                      window_store: &mut WindowStore,
                      (_, ws, target_layout),
                      window,
                      raise_windows| {
            let mut response = EventResponse {
                changed: true,
                focus_window: Some(window),
                raise_windows,
                ..Default::default()
            };
            if engine.layout_settings.exit_fullscreen_on_move_focus
                && let Some(previous) = previous.filter(|&previous| previous != window)
            {
                if floating_workspace || is_floating {
                    if engine.floating.fullscreen_kind(previous).is_some()
                        && !window_store.is_window_native_fullscreen_suspended(previous)
                    {
                        engine.floating.set_fullscreen(previous, None);
                        response.layout_space = Some(space);
                    }
                } else if engine.workspaces[ws_id]
                    .layout_system
                    .edit(layout, LayoutEdit::ExitFullscreen(previous))
                    .changed()
                {
                    // A saved layout could otherwise restore the fullscreen flags.
                    engine.native_layouts.remove(&ws_id);
                    response.layout_space = Some(space);
                }
            }
            engine.apply_focus_response(window_store, ws, target_layout, &response);
            response
        };
        let visible =
            |engine: &Self,
             windows: &WindowStore,
             (space, ws, layout): (SpaceId, VirtualWorkspaceId, LayoutId)| {
                engine.filter_active_workspace_windows(
                    windows,
                    space,
                    engine.workspaces[ws].layout_system.windows(layout, WindowQuery::Visible),
                )
            };

        if is_floating && !floating_workspace {
            // A window floating over tiles: Left and Right cycle through the floating windows,
            // and anything else returns to the tiles.
            let windows = self.active_floating_windows_in_workspace(window_store, space);
            if matches!(direction, Direction::Left | Direction::Right)
                && windows.len() > 1
                && let Some(index) = windows.iter().position(|&w| Some(w) == previous)
            {
                let step = if direction == Direction::Left {
                    windows.len() - 1
                } else {
                    1
                };
                return commit(
                    self,
                    window_store,
                    current,
                    windows[(index + step) % windows.len()],
                    Vec::new(),
                );
            }
            let tiled = visible(self, window_store, current);
            return match tiled.first().copied() {
                Some(window) => commit(self, window_store, current, window, tiled),
                None => EventResponse::default(),
            };
        }
        if let Some(floating) = &floating_here {
            // On a floating workspace focus moves by position, starting from the focused window
            // or, when nothing here has focus, from the workspace's held selection.
            if let Some(window) = floating_source.and_then(|source| {
                self.floating_window_in_direction(window_store, ws_id, source, floating, direction)
            }) {
                return commit(self, window_store, current, window, Vec::new());
            }
        } else {
            let system = &mut self.workspaces[ws_id].layout_system;
            let focus = system.focus(layout, Focus::Direction(direction));
            if let Some(window) =
                self.filter_active_workspace_window(window_store, space, focus.window)
            {
                let raise = self.filter_active_workspace_windows(window_store, space, focus.raise);
                return commit(self, window_store, current, window, raise);
            }
            if let Some(window) = previous {
                self.workspaces[ws_id].layout_system.focus(layout, Focus::Select(window));
            }
            if matches!(direction, Direction::Left | Direction::Right)
                && matches!(
                    self.workspaces[ws_id].layout_system,
                    LayoutSystemKind::Scrolling(_)
                )
            {
                return EventResponse::default();
            }
        }

        if let Some(destination) =
            self.next_space_for_direction(space, direction, visible_spaces, visible_space_frames)
        {
            let Some((ws, layout)) = self.workspaces.active_layout_for_space(destination) else {
                return EventResponse::default();
            };
            let target = (destination, ws, layout);
            if self.workspaces[ws].floating {
                // A floating workspace is entered one step in the direction of travel from the
                // window last focused there, or else from the window that has floated there
                // longest; with nothing that way, at that window.
                let floating = self.active_floating_windows_in_workspace(window_store, destination);
                let from = self.workspaces[ws]
                    .last_focused()
                    .filter(|window| floating.contains(window))
                    .or_else(|| floating.first().copied());
                let stepped = from.and_then(|from| {
                    self.floating_window_in_direction(window_store, ws, from, &floating, direction)
                });
                if let Some(window) = stepped.or_else(|| floating.first().copied()) {
                    return commit(self, window_store, target, window, floating);
                }
            }
            let raise = visible(self, window_store, target);
            let directional =
                self.workspaces[ws].layout_system.window_in_direction(layout, direction);
            if let Some(window) = self
                .filter_active_workspace_window(window_store, destination, directional)
                .or_else(|| raise.first().copied())
            {
                self.workspaces[ws].layout_system.focus(layout, Focus::Select(window));
                return commit(self, window_store, target, window, raise);
            }
            if self.active_floating_windows_in_workspace(window_store, destination).is_empty() {
                return EventResponse {
                    focus_empty_space: Some(destination),
                    ..Default::default()
                };
            }
        }
        if let Some(floating) = floating_here {
            if previous.is_some() {
                // No display that way either: focus stays put.
                return EventResponse::default();
            }
            // Nothing on this floating workspace had focus: focus the held selection.
            return match floating_source.or_else(|| floating.first().copied()) {
                Some(window) => commit(self, window_store, current, window, Vec::new()),
                None => EventResponse::default(),
            };
        }
        if is_floating {
            // No display that way either: focus stays put.
            return EventResponse::default();
        }

        let fallback = self
            .active_floating_windows_in_workspace(window_store, space)
            .first()
            .copied()
            .or_else(|| self.filter_active_workspace_window(window_store, space, previous))
            .or_else(|| visible(self, window_store, current).first().copied());
        match fallback {
            Some(window) => commit(self, window_store, current, window, Vec::new()),
            None => EventResponse::default(),
        }
    }

    fn next_space_for_direction(
        &self,
        current_space: SpaceId,
        direction: Direction,
        visible_spaces: &[SpaceId],
        space_frames: &HashMap<SpaceId, CGRect>,
    ) -> Option<SpaceId> {
        let current = *space_frames.get(&current_space)?;
        let mut best: Option<(f64, f64, SpaceId)> = None;
        for &space in visible_spaces {
            if space == current_space {
                continue;
            }
            let Some(candidate) = space_frames.get(&space) else {
                continue;
            };
            let (primary_gap, orth_gap) = match direction {
                Direction::Left => (
                    current.min().x - candidate.max().x,
                    interval_gap(
                        current.min().y,
                        current.max().y,
                        candidate.min().y,
                        candidate.max().y,
                    ),
                ),
                Direction::Right => (
                    candidate.min().x - current.max().x,
                    interval_gap(
                        current.min().y,
                        current.max().y,
                        candidate.min().y,
                        candidate.max().y,
                    ),
                ),
                Direction::Up => (
                    current.min().y - candidate.max().y,
                    interval_gap(
                        current.min().x,
                        current.max().x,
                        candidate.min().x,
                        candidate.max().x,
                    ),
                ),
                Direction::Down => (
                    candidate.min().y - current.max().y,
                    interval_gap(
                        current.min().x,
                        current.max().x,
                        candidate.min().x,
                        candidate.max().x,
                    ),
                ),
            };
            if primary_gap < 0.0 {
                continue;
            }
            // Prefer aligned displays, then the nearest edge in the requested direction.
            if best.as_ref().is_none_or(|&(orth, primary, _)| {
                orth_gap < orth || (orth_gap == orth && primary_gap < primary)
            }) {
                best = Some((orth_gap, primary_gap, space));
            }
        }
        best.map(|(_, _, space)| space)
    }

    // Explicit placement edits revoke recovery even when logical membership is unchanged.
    // Native reconciliation deliberately does not use this boundary.
    fn forget_native_layout_for_window_id(&mut self, wid: WindowId) {
        self.evicted.remove(&wid);
        for (system, _) in self.native_layouts.values_mut() {
            system.update(WindowChange::Remove(wid));
        }
        self.prune_native_layouts();
    }

    fn forget_native_layout_for_workspace(&mut self, workspace: VirtualWorkspaceId) {
        self.native_layouts.remove(&workspace);
        let edited: Vec<_> = self
            .evicted
            .iter()
            .filter_map(|(&window, record)| (record.landed == workspace).then_some(window))
            .collect();
        for window in edited {
            self.forget_native_layout_for_window_id(window);
        }
    }

    fn prune_native_layouts(&mut self) {
        self.native_layouts.retain(|_, (system, state)| {
            state
                .all_layouts()
                .any(|layout| !system.windows(layout, WindowQuery::All).is_empty())
        });
    }

    pub(crate) fn forget_native_layout_for_window(&mut self, windows: &WindowStore, wid: WindowId) {
        self.forget_native_layout_for_window_id(wid);
        if let Some(assignment) = windows.workspace_for_window(wid) {
            self.native_layouts.remove(&assignment);
        }
    }

    pub(crate) fn remember_native_departure(&mut self, windows: &WindowStore, wid: WindowId) {
        let Some(assignment) = windows.workspace_for_window(wid) else {
            return;
        };
        let workspace = assignment;
        if self.floating.is_floating(wid) || self.native_layouts.contains_key(&workspace) {
            return;
        }
        let current = &self.workspaces[workspace];
        self.native_layouts.insert(
            workspace,
            (current.layout_system.clone(), current.layout_state.clone()),
        );
    }

    pub(crate) fn begin_native_reconcile(
        &mut self,
        windows: &WindowStore,
        moves: &[(WindowId, SpaceId)],
    ) {
        // Capture every source before the first arrival can modify another source tree.
        for &(window, target) in moves {
            if windows
                .workspace_for_window(window)
                .is_some_and(|source| self.workspaces[source].space != target)
            {
                self.remember_native_departure(windows, window);
            }
        }
        self.native_reconcile_batch = Some(HashSet::default());
    }

    pub(crate) fn finish_native_reconcile(&mut self, windows: &WindowStore) {
        let workspaces = self.native_reconcile_batch.take().unwrap_or_default();
        for workspace in workspaces {
            self.restore_native_layout(windows, workspace, None);
        }
        // Forget windows that were closed, rekeyed or placed somewhere else since.
        let stale: Vec<_> = self
            .evicted
            .iter()
            .filter_map(|(&wid, record)| {
                (windows.workspace_for_window(wid) != Some(record.landed)).then_some(wid)
            })
            .collect();
        for wid in stale {
            self.forget_native_layout_for_window_id(wid);
        }
        self.prune_native_layouts();
    }

    /// Records the display and workspace position `wid` was moved from because its display
    /// departed. Call after the window has been reassigned; `from` is its previous assignment.
    pub(crate) fn note_eviction(
        &mut self,
        windows: &WindowStore,
        wid: WindowId,
        from: VirtualWorkspaceId,
    ) {
        let (Some(landed), Some(display)) = (
            windows.workspace_for_window(wid),
            self.display_uuid_for_space(self.workspaces[from].space),
        ) else {
            return;
        };
        if self.display_uuid_for_space(self.workspaces[landed].space).as_deref() == Some(display) {
            return;
        }
        let Some(ordinal) = self
            .workspaces
            .workspaces_on(self.workspaces[from].space)
            .position(|id| id == from)
        else {
            return;
        };
        let display = display.to_owned();
        self.evicted.insert(wid, EvictedWindow { display, ordinal, landed });
    }

    /// The workspace position `wid` was evicted from, if the display now showing `space` is the
    /// one it was evicted from and nothing has placed the window elsewhere since.
    pub(crate) fn eviction_ordinal(
        &self,
        windows: &WindowStore,
        wid: WindowId,
        space: SpaceId,
    ) -> Option<usize> {
        let record = self.evicted.get(&wid)?;
        if windows.workspace_for_window(wid) != Some(record.landed) {
            return None;
        }
        if self.display_uuid_for_space(space).as_deref() != Some(record.display.as_str()) {
            return None;
        }
        Some(record.ordinal)
    }

    /// Consume recovery only after native reassignment has succeeded, including a fallback.
    pub(crate) fn take_eviction(&mut self, wid: WindowId) -> Option<usize> {
        self.evicted.remove(&wid).map(|record| record.ordinal)
    }

    fn restore_native_layout(
        &mut self,
        windows: &WindowStore,
        workspace: VirtualWorkspaceId,
        returning: Option<WindowId>,
    ) {
        let Some((saved, state)) = self.native_layouts.get(&workspace) else {
            return;
        };
        if returning.is_some_and(|window| {
            !state.all_layouts().any(|layout| saved.contains_window(layout, window))
        }) {
            return;
        }
        if let Some(workspaces) = self.native_reconcile_batch.as_mut() {
            workspaces.insert(workspace);
            return;
        }
        let original: HashSet<_> = state
            .all_layouts()
            .flat_map(|layout| saved.windows(layout, WindowQuery::All))
            .collect();
        let current = &self.workspaces[workspace];
        let Some(size) = current.layout_state.active_size() else {
            return;
        };
        let mut desired = HashSet::default();
        let ordered: Vec<_> = current
            .layout_state
            .all_layouts()
            .flat_map(|layout| current.layout_system.windows(layout, WindowQuery::All))
            .filter(|window| {
                windows
                    .workspace_for_window(*window)
                    .or_else(|| windows.claim(*window).and_then(|claim| claim.workspace()))
                    == Some(workspace)
                    && (windows.is_admitted(*window) || windows.is_temporarily_unavailable(*window))
                    && (current.floating || !self.floating.is_floating(*window))
                    && desired.insert(*window)
            })
            .collect();
        if original.is_disjoint(&desired) {
            return;
        }
        let sitting_out = self.sitting_out(windows, workspace);
        let mut system = saved.clone();
        let mut state = state.clone();
        // Prune only a working copy: partial returns must share one original arrangement.
        for window in original.difference(&desired) {
            system.update(WindowChange::Remove(*window));
        }
        state.ensure_active(size, &mut system);
        for layout in state.all_layouts() {
            for &window in &ordered {
                if !system.contains_window(layout, window) {
                    system.update(WindowChange::Add(layout, window, None));
                }
            }
        }
        // Display recovery restores topology, never historical eligibility.
        for &window in &ordered {
            system.set_window_participation(window, !windows.is_temporarily_unavailable(window));
        }
        for &window in sitting_out.iter().filter(|window| !ordered.contains(window)) {
            system.set_window_participation(window, false);
        }
        if let Some(focused) = self.focused_window.filter(|window| desired.contains(window))
            && let Some(layout) = state.active()
        {
            system.focus(layout, Focus::Select(focused)).handled;
        }
        let current = &mut self.workspaces[workspace];
        current.layout_system = system;
        current.layout_state = state;
        if original.is_subset(&desired) {
            self.native_layouts.remove(&workspace);
        }
    }

    /// The windows of a workspace that sit out (suspended, claimed or dormant), the floats over
    /// its tiles included. Only its layout says so, so a layout put in its place takes them over.
    fn sitting_out(
        &self,
        window_store: &WindowStore,
        workspace: VirtualWorkspaceId,
    ) -> Vec<WindowId> {
        let system = &self.workspaces[workspace].layout_system;
        let layout = self.workspaces[workspace].active_layout();
        (self.layout_order(window_store, workspace, layout).into_iter())
            .filter(|window| !system.window_participates(*window))
            .collect()
    }

    fn suspend_window(&mut self, window_store: &WindowStore, wid: WindowId) -> bool {
        if let Some(assignment) = window_store.workspace_for_window(wid)
            && let Some(workspace) = self.workspaces.workspaces.get_mut(assignment)
        {
            let projected = workspace
                .active_layout()
                .is_some_and(|layout| workspace.layout_system.contains_window(layout, wid));
            let changed = workspace.layout_system.set_window_participation(wid, false) && projected;
            if changed {
                self.retile_workspaces.insert(assignment);
            }
            if self.focused_window == Some(wid) {
                self.focused_window = None;
            }
            return changed;
        }
        false
    }

    fn remove_window_internal(
        &mut self,
        window_store: &mut WindowStore,
        wid: WindowId,
        preserve_floating: bool,
    ) -> bool {
        // A window floating only for its workspace's flag does not take it along: one on a
        // floating workspace that neither the user floated by hand since nor an app rule floats.
        let for_flag = window_store
            .last_workspace_for_window(wid)
            .and_then(|id| self.workspaces.workspaces.get(id))
            .is_some_and(|workspace| workspace.floating)
            && !self.floating.has_own_reason(wid);
        let removal = self.remove_window_layout_membership(window_store, wid);

        if !preserve_floating || for_flag {
            self.floating.remove_floating(wid);
            if !preserve_floating {
                self.floating.set_tiled_by_hand(wid, false);
            }
            // Only a float that travels needs the workspace it left.
            window_store.forget_departed(wid);
        } else {
            self.floating.detach(wid);
        }

        if !preserve_floating {
            self.workspaces.remove_window(window_store, wid);
            self.floating_positions.remove_window(wid);
            self.forget_persisted_window(wid);
            self.evicted.remove(&wid);
        }

        if self.focused_window == Some(wid) {
            self.focused_window = None;
        }

        removal.is_some()
    }

    fn remove_window_layout_membership(
        &mut self,
        window_store: &WindowStore,
        wid: WindowId,
    ) -> Option<SpaceId> {
        if let Some(assignment) = window_store.workspace_for_window(wid)
            && let Some(workspace) = self.workspaces.workspaces.get_mut(assignment)
        {
            let projected = workspace
                .active_layout()
                .is_some_and(|layout| workspace.layout_system.contains_window(layout, wid));
            if projected && workspace.layout_system.window_participates(wid) {
                self.retile_workspaces.insert(assignment);
            }
            workspace.layout_system.update(WindowChange::Remove(wid));
            if workspace.last_focused() == Some(wid) {
                workspace.set_last_focused(None);
            }
            return projected.then_some(workspace.space);
        }
        let mut projected_space = self.space_with_window(window_store, wid);

        // The store may already have dropped the record (for example after
        // WindowDestroyed). Layout membership is only a projection, so scrub
        // every tree when its authoritative assignment is unavailable.
        for (id, workspace) in self.workspaces.workspaces.iter_mut() {
            if workspace.layout_system.window_participates(wid)
                && workspace
                    .active_layout()
                    .is_some_and(|layout| workspace.layout_system.contains_window(layout, wid))
            {
                self.retile_workspaces.insert(id);
                projected_space = Some(workspace.space);
            }
            workspace.layout_system.update(WindowChange::RemoveAndRebalance(wid));
            if workspace.last_focused() == Some(wid) {
                workspace.set_last_focused(None);
            }
        }
        projected_space
    }

    fn add_window_to_layout(
        &mut self,
        window_store: &WindowStore,
        space: SpaceId,
        wid: WindowId,
    ) -> bool {
        let Some(assigned_workspace) =
            self.workspaces.workspace_for_window(window_store, space, wid)
        else {
            return false;
        };
        // Its workspace settles whether it floats, also while it is minimised.
        if self.workspaces[assigned_workspace].floating {
            // A floating workspace floats every window it holds.
            let shown = self.workspaces.active_workspace(space) == Some(assigned_workspace);
            self.floating.add_floating_for_flag(wid, shown);
        } else if !self.floating.has_own_reason(wid) {
            // It floated only for a flag it no longer has (a claim held it while the flag went
            // off or its workspace went away): a tiled workspace tiles it.
            self.floating.remove_floating(wid);
        }
        if !window_store.is_admitted(wid) || window_store.is_window_native_fullscreen_suspended(wid)
        {
            return false;
        }
        self.floating.attach(wid);

        let active_space_before = self.projected_space_in(window_store, assigned_workspace, wid);
        let mut inserted = false;
        let should_be_floating = self.floating.is_floating(wid);
        let resumed = self.workspaces[assigned_workspace]
            .layout_system
            .set_window_participation(wid, true);

        if (!should_be_floating || self.workspaces[assigned_workspace].floating)
            && let Some(layout) = self.workspaces.active_layout(space, assigned_workspace)
        {
            if !self.workspaces[assigned_workspace].layout_system.contains_window(layout, wid) {
                if matches!(
                    self.workspaces[assigned_workspace].layout_system,
                    LayoutSystemKind::Scrolling(_)
                ) && self.layout_settings.scrolling.preserve_window_sizes
                {
                    self.preserve_scrolling_window_width(window_store, wid);
                }
                self.insert_window(space, assigned_workspace, layout, wid);
                inserted = true;
            }
        } else {
            warn!(
                "No active layout for workspace {:?} on space {:?}; window {:?} not added to tree",
                assigned_workspace, space, wid
            );
        }

        if inserted {
            self.restore_native_layout(window_store, assigned_workspace, Some(wid));
        }
        if !should_be_floating && (inserted || resumed) {
            self.retile_workspaces.insert(assigned_workspace);
        }
        inserted
            || resumed
            || self.projected_space_in(window_store, assigned_workspace, wid) != active_space_before
    }

    fn preserve_scrolling_window_width(&mut self, window_store: &WindowStore, wid: WindowId) {
        if let Some(window) = window_store.window(wid) {
            let mut constraints =
                self.window_layout_constraints.windows.get(&wid).copied().unwrap_or_else(|| {
                    WindowLayoutConstraints {
                        is_resizable: window.info.is_resizable,
                        locked_height: window.frame_monotonic.size.height,
                        min_width: window.info.min_size.map_or(0.0, |size| size.width),
                        min_height: window.info.min_size.map_or(0.0, |size| size.height),
                        max_width: window.info.max_size.map_or(0.0, |size| size.width),
                        max_height: window.info.max_size.map_or(0.0, |size| size.height),
                        ..Default::default()
                    }
                    .normalized()
                });
            constraints.locked_width = window.frame_monotonic.size.width;
            self.window_layout_constraints.insert(wid, constraints);
        }
    }

    fn remove_window_from_all_tiling_trees(&mut self, wid: WindowId) {
        for workspace in self.workspaces.workspaces.values_mut() {
            workspace.layout_system.update(WindowChange::Remove(wid));
        }
    }

    fn workspace_contains_window(&self, workspace_id: VirtualWorkspaceId, wid: WindowId) -> bool {
        let workspace = &self.workspaces[workspace_id];
        workspace
            .layout_state
            .all_layouts()
            .any(|layout| workspace.layout_system.contains_window(layout, wid))
    }

    fn active_workspace_contains_window(
        &self,
        space: SpaceId,
        workspace_id: VirtualWorkspaceId,
        wid: WindowId,
    ) -> bool {
        self.workspaces.active_layout(space, workspace_id).is_some_and(|layout| {
            self.workspaces[workspace_id].layout_system.contains_window(layout, wid)
        })
    }

    fn projected_space_in(
        &self,
        window_store: &WindowStore,
        workspace: VirtualWorkspaceId,
        window: WindowId,
    ) -> Option<SpaceId> {
        let current = self.workspaces.workspaces.get(workspace)?;
        let tiled = || {
            current
                .active_layout()
                .is_some_and(|layout| current.layout_system.contains_window(layout, window))
        };
        let floating = || self.floating_membership(window_store, window) == Some(workspace);
        (self.workspaces.active_workspace(current.space) == Some(workspace)
            && (tiled() || floating()))
        .then_some(current.space)
    }

    pub(crate) fn space_with_layout_member(&self, wid: WindowId) -> Option<SpaceId> {
        self.workspaces.workspaces.values().find_map(|workspace| {
            workspace
                .active_layout()
                .filter(|&layout| workspace.layout_system.contains_window(layout, wid))
                .map(|_| workspace.space)
        })
    }

    pub(crate) fn space_with_window(
        &self,
        window_store: &WindowStore,
        wid: WindowId,
    ) -> Option<SpaceId> {
        self.workspaces
            .catalog()
            .find_map(|id| self.projected_space_in(window_store, id, wid))
    }

    /// The workspace a floating window takes part in while that workspace is shown.
    fn floating_membership(
        &self,
        window_store: &WindowStore,
        window: WindowId,
    ) -> Option<VirtualWorkspaceId> {
        if !self.floating.is_member(window) {
            return None;
        }
        let workspace = window_store.last_workspace_for_window(window)?;
        let current = self.workspaces.workspaces.get(workspace)?;
        (self.workspaces.active_workspace(current.space) == Some(workspace)
            && current.layout_system.window_participates(window))
        .then_some(workspace)
    }

    fn active_workspace_id_and_name(
        &self,
        space_id: SpaceId,
    ) -> Option<(crate::model::VirtualWorkspaceId, String)> {
        let workspace_id = self.workspaces.active_workspace(space_id)?;
        Some((workspace_id, self.workspaces[workspace_id].name.clone()))
    }

    pub fn update_space_display(&mut self, space: SpaceId, display_uuid: Option<&str>) {
        // An unchanged topology mapping is a no-op.
        if display_uuid.is_none() && !self.space_display_map.contains_key(&space) {
            return;
        }
        if let Some(uuid) = display_uuid
            && self.display_uuid_for_space(space) == Some(uuid)
            && self.display_last_space.get(uuid) == Some(&space)
            && !self
                .workspaces
                .workspaces
                .values()
                .any(|ws| ws.space == space && ws.preferred_display.is_none())
        {
            return;
        }
        if let Some(uuid) = display_uuid {
            for workspace in self
                .workspaces
                .workspaces
                .values_mut()
                .filter(|workspace| workspace.space == space)
            {
                if workspace.preferred_display.is_none() {
                    workspace.preferred_display = Some(uuid.to_owned());
                    workspace.home_space = Some(space);
                }
            }
            self.space_display_map.insert(space, Some(uuid.to_owned()));
            // An unresolved saved Space still needs this display's evidence.
            if !self.saved_space_is_unresolved(self.display_last_space.get(uuid).copied()) {
                self.display_last_space.insert(uuid.to_owned(), space);
            }
        } else {
            self.space_display_map.remove(&space);
        }
        self.sync_scrolling_widths_for_space(space);
    }

    fn sync_scrolling_widths_for_space(&mut self, space: SpaceId) {
        let display = self.space_display_map.get(&space).and_then(Option::as_deref);
        let widths = self.layout_settings.scrolling.widths_for_display(display);
        for (_, ws) in self.workspaces.workspaces.iter_mut() {
            if ws.space == space {
                if let LayoutSystemKind::Scrolling(system) = &mut ws.layout_system {
                    system.update_width_settings(widths);
                }
            }
        }
    }

    pub fn last_space_for_display_uuid(&self, display_uuid: &str) -> Option<SpaceId> {
        self.display_last_space.get(display_uuid).copied()
    }

    pub(crate) fn display_uuid_for_space(&self, space: SpaceId) -> Option<&str> {
        self.space_display_map.get(&space).and_then(Option::as_deref)
    }

    /// Move all per-space layout state from `old_space` to `new_space`.
    pub fn remap_space(
        &mut self,
        window_store: &mut WindowStore,
        old_space: SpaceId,
        new_space: SpaceId,
    ) {
        if old_space == new_space {
            return;
        }

        let before: Vec<_> = (self.workspaces.workspace_ids(new_space).into_iter())
            .flat_map(|id| window_store.workspace_windows(id).into_iter().map(move |w| (w, id)))
            .collect();
        let sitting_out: Vec<_> = (self.workspaces.workspace_ids(new_space).into_iter())
            .flat_map(|id| self.sitting_out(window_store, id))
            .collect();
        // Saved native arrangements are keyed by workspace; one for a deleted workspace
        // would no longer resolve.
        let deleted = self.workspaces.remap_space(window_store, old_space, new_space);
        // A deleted workspace's windows move to the migrated workspace in its place and join it
        // as an added window does, which also tiles one that floated only for the old flag.
        for (window, old) in before {
            if !deleted.contains(&old) || window_store.workspace_for_window(window).is_none() {
                continue;
            }
            self.add_window_to_layout(window_store, new_space, window);
            if sitting_out.contains(&window) || window_store.is_temporarily_unavailable(window) {
                self.suspend_window(window_store, window);
            }
        }
        for deleted in deleted {
            self.forget_workspace(deleted);
        }
        self.settle_floating_focus(window_store);

        if let Some(uuid) = self.space_display_map.remove(&old_space) {
            self.space_display_map.insert(new_space, uuid);
        }

        for (_uuid, space) in self.display_last_space.iter_mut() {
            if *space == old_space {
                *space = new_space;
            }
        }
    }

    /// Drop everything keyed by a workspace that no longer exists; one left behind would no
    /// longer resolve.
    fn forget_workspace(&mut self, workspace: VirtualWorkspaceId) {
        self.native_layouts.remove(&workspace);
        if let Some(batch) = self.native_reconcile_batch.as_mut() {
            batch.remove(&workspace);
        }
        self.floating_positions.remove_workspace(workspace);
        self.forget_persisted_workspace(workspace);
    }

    pub fn new(
        virtual_workspace_config: &crate::common::config::VirtualWorkspaceSettings,
        layout_settings: &LayoutSettings,
    ) -> Self {
        let workspaces = WorkspaceStore::new_with_config(virtual_workspace_config, layout_settings);

        LayoutEngine {
            floating: FloatingManager::new(),
            floating_positions: FloatingPositionStore::default(),
            app_rules: AppRuleEngine::new(&virtual_workspace_config.app_rules),
            focused_window: None,
            insertion_cursor: None,
            window_layout_constraints: LayoutConstraints::default(),
            workspaces,
            layout_settings: layout_settings.clone(),
            space_display_map: HashMap::default(),
            display_last_space: HashMap::default(),
            persistence: PersistenceState::default(),
            scroll_boundary: None,
            native_layouts: HashMap::default(),
            native_reconcile_batch: None,
            retile_workspaces: HashSet::default(),
            evicted: HashMap::default(),
            spread_floating: HashSet::default(),
        }
    }

    fn apply_app_rule_outcome(
        &mut self,
        window: WindowId,
        space: SpaceId,
        was_floating: bool,
        effects: AppRuleEffects,
        app_rule_outcome: &mut AppRuleOutcome,
    ) -> Option<(WindowId, VirtualWorkspaceId)> {
        let should_float = effects.should_float(was_floating);
        // A restored window floats for the reasons its saved entry gave it.
        if !effects.restored {
            if should_float && effects.floats_itself() {
                self.floating.add_floating_by_rule(window);
            } else if should_float {
                self.floating.add_floating(window);
                self.floating.drop_rule_reason(window);
            } else if was_floating {
                self.floating.remove_floating(window);
            }
        }

        app_rule_outcome.frame =
            effects.floating_placement(window, space).map(AppRuleFrame::Place).or_else(|| {
                effects.tiled_resize(window, space, was_floating).map(AppRuleFrame::Resize)
            });
        // A tile that turns out to be a utility takes back the size it opened with.
        if app_rule_outcome.frame.is_none()
            && effects.source_workspace.is_some()
            && !effects.restored
            && !was_floating
            && effects.floats_itself()
            && let Some(size) = effects.natural_size
        {
            app_rule_outcome.frame = Some(AppRuleFrame::Place(AppRulePlacement {
                window,
                space,
                position: None,
                size: Some(crate::common::config::AppRuleSize {
                    w: Some(size.width),
                    h: Some(size.height),
                }),
            }));
        }

        effects.focus.then_some((window, effects.workspace_id))
    }

    pub(crate) fn apply_app_rule_resize(
        &mut self,
        resize: AppRuleResize,
        old_frame: CGRect,
        new_frame: CGRect,
        screen_frame: CGRect,
        display_uuid: Option<&str>,
    ) {
        self.window_layout_constraints.set_width(resize.window, new_frame.size.width);
        let Some(layout) = self.workspaces.active_layout(resize.space, resize.workspace_id) else {
            return;
        };
        let gaps = self.layout_settings.gaps.effective_for_display(display_uuid);
        let previous_selection =
            self.workspaces[resize.workspace_id].layout_system.selected_window(layout);
        let tree = &mut self.workspaces[resize.workspace_id].layout_system;
        let _ = tree.focus(layout, Focus::Select(resize.window)).handled;
        tree.update(WindowChange::Resize {
            layout,
            window: resize.window,
            old: old_frame,
            new: new_frame,
            screen: screen_frame,
            gaps: &gaps,
        });
        if let Some(previous) = previous_selection.filter(|window| *window != resize.window) {
            let _ = tree.focus(layout, Focus::Select(previous)).handled;
        }
    }

    pub fn debug_tree(&self, space: SpaceId) { self.debug_tree_desc(space, "", false); }

    pub fn debug_tree_desc(&self, space: SpaceId, desc: &'static str, print: bool) {
        if let Some(workspace_id) = self.workspaces.active_workspace(space) {
            if let Some(layout) = self.workspaces.active_layout(space, workspace_id) {
                if print {
                    println!(
                        "Tree {desc}\n{}",
                        self.workspaces[workspace_id].layout_system.draw_tree(layout).trim()
                    );
                } else {
                    debug!(
                        "Tree {desc}\n{}",
                        self.workspaces[workspace_id].layout_system.draw_tree(layout).trim()
                    );
                }
            } else {
                debug!("No layout for workspace {workspace_id:?} on space {space:?}");
            }
        } else {
            debug!("No active workspace for space {space:?}");
        }
    }

    /// Lifecycle additions restore participation, never logical ownership.
    fn normalize_event(&self, windows: &WindowStore, event: LayoutEvent) -> LayoutEvent {
        match event {
            LayoutEvent::WindowAdded(space, window) => LayoutEvent::WindowAdded(
                windows
                    .workspace_for_window(window)
                    .and_then(|workspace| self.workspaces.workspace_space(workspace))
                    .unwrap_or(space),
                window,
            ),
            event => event,
        }
    }

    pub fn handle_event(
        &mut self,
        window_store: &mut WindowStore,
        event: LayoutEvent,
    ) -> LayoutEventOutcome {
        let event = self.normalize_event(window_store, event);
        // A closed app's floats are no change: the windows are gone.
        let member = match &event {
            LayoutEvent::WindowAdded(_, window)
            | LayoutEvent::WindowRemoved(window)
            | LayoutEvent::WindowRemovedPreserveFloating(window)
            | LayoutEvent::WindowSuspended(window) => Some(*window),
            LayoutEvent::WindowObserved(_, resolved) => Some(resolved.info.window_id),
            _ => None,
        };
        let before = member.map(|window| self.floating_membership(window_store, window));
        let mut app_rules = AppRuleOutcome::default();
        let mut response = self.handle_event_inner(window_store, event, &mut app_rules);
        response.changed |=
            member.map(|window| self.floating_membership(window_store, window)) != before;
        LayoutEventOutcome { response, app_rules }
    }

    fn handle_event_inner(
        &mut self,
        window_store: &mut WindowStore,
        event: LayoutEvent,
        app_rule_outcome: &mut AppRuleOutcome,
    ) -> EventResponse {
        debug!(?event);
        match &event {
            LayoutEvent::WindowFocused(_, wid) if self.focused_window != Some(*wid) => {
                self.insertion_cursor = None;
            }
            LayoutEvent::WindowResized { .. } => self.insertion_cursor = None,
            _ => {}
        }
        // Claims keep a nonparticipating canonical slot until release. Ordinary
        // observations cannot reactivate it; destruction ends the claim first.
        if let LayoutEvent::WindowAdded(_, wid)
        | LayoutEvent::WindowSuspended(wid)
        | LayoutEvent::WindowRemoved(wid)
        | LayoutEvent::WindowObserved(
            _,
            ResolvedWindow {
                info: WindowLayoutInfo { window_id: wid, .. },
                ..
            },
        ) = &event
            && window_store.is_claimed(*wid)
        {
            return EventResponse::default();
        }
        match event {
            LayoutEvent::SpaceExposed(space, size) => {
                self.debug_tree(space);

                self.ensure_workspace_layouts(space, size);
            }
            #[cfg(test)]
            LayoutEvent::TestWindowsObserved(space, windows, app_info) => {
                let (app_bundle_id, app_name) = app_info.as_ref().map_or((None, None), |app| {
                    (app.bundle_id.as_deref(), app.localized_name.as_deref())
                });
                let mut response = EventResponse::default();
                for info in windows {
                    if window_store.window(info.window_id).is_none() {
                        let _ = self.observe_window_for_persistence(
                            window_store,
                            space,
                            info.window_id,
                            info.title.as_deref(),
                            info.current_size,
                            app_bundle_id,
                            None,
                        );
                    }
                    let Ok(Some(AppRuleResult::Managed(effects))) = self
                        .assign_window_with_app_info(
                            window_store,
                            info.window_id,
                            space,
                            WindowRuleContext {
                                app_bundle_id,
                                app_name,
                                window_title: info.title.as_deref(),
                                ax_role: info.ax_role.as_deref(),
                                ax_subrole: info.ax_subrole.as_deref(),
                                window_tags: None,
                                initial_size: None,
                            },
                            false,
                        )
                    else {
                        continue;
                    };
                    let next = self.handle_event_inner(
                        window_store,
                        LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
                        &mut AppRuleOutcome::default(),
                    );
                    response.changed |= next.changed;
                    response.raise_windows.extend(next.raise_windows);
                    response.focus_window = next.focus_window.or(response.focus_window);
                    response.boundary_hit = next.boundary_hit.or(response.boundary_hit);
                }
                return response;
            }
            LayoutEvent::WindowObserved(_, ResolvedWindow { info, effects }) => {
                let space = self.workspaces[effects.workspace_id].space;
                self.debug_tree(space);
                let wid = info.window_id;
                self.window_layout_constraints.insert(
                    wid,
                    WindowLayoutConstraints {
                        is_resizable: info.is_resizable,
                        locked_width: info.current_size.width,
                        locked_height: info.current_size.height,
                        min_width: info.min_size.map_or(0.0, |s| s.width),
                        min_height: info.min_size.map_or(0.0, |s| s.height),
                        max_width: info.max_size.map_or(0.0, |s| s.width),
                        max_height: info.max_size.map_or(0.0, |s| s.height),
                    }
                    .normalized(),
                );

                let target_workspace = effects.workspace_id;
                let source_workspace = effects.source_workspace;
                let should_focus = effects.focus;
                let projected_space_before = source_workspace.map_or_else(
                    || self.space_with_window(window_store, wid),
                    |id| self.projected_space_in(window_store, id, wid),
                );
                let was_floating = self.floating.is_floating(wid);
                // A saved window matched while the rules were applied has already moved.
                let restored = effects.restored;
                let focus_request = self.apply_app_rule_outcome(
                    wid,
                    space,
                    was_floating,
                    effects,
                    app_rule_outcome,
                );

                // A floating workspace floats every window, whatever its rule says.
                if self.workspaces[target_workspace].floating {
                    let shown = self.workspaces.active_workspace(space) == Some(target_workspace);
                    self.floating.add_floating_for_flag(wid, shown);
                }
                let should_float = self.floating.is_floating(wid);
                let relocated = source_workspace
                    .filter(|&source| source != target_workspace)
                    .is_some_and(|source| {
                        self.relocate_window_to_workspace(
                            window_store,
                            source,
                            (space, target_workspace),
                            wid,
                            WindowRelocation::Observed,
                        )
                    });
                let mut membership_changed = relocated;
                // A floating workspace holds its windows in its layout; elsewhere a float is out.
                let held = self.workspaces[target_workspace].floating;
                if source_workspace.is_some() {
                    if should_float && !held && !relocated {
                        membership_changed |= self.workspace_contains_window(target_workspace, wid);
                        if self.active_workspace_contains_window(space, target_workspace, wid) {
                            self.retile_workspaces.insert(target_workspace);
                        }
                        self.workspaces[target_workspace]
                            .layout_system
                            .update(WindowChange::Remove(wid));
                    }
                } else {
                    // Initial discovery and snapshot recovery have no authoritative source
                    // projection. Keep the defensive scrub at that boundary only.
                    let ids: Vec<_> = self.workspaces.catalog().collect();
                    for id in ids {
                        if (!should_float || held) && id == target_workspace {
                            continue;
                        }
                        membership_changed |= self.workspace_contains_window(id, wid);
                        self.workspaces[id].layout_system.update(WindowChange::Remove(wid));
                    }
                }

                if !relocated {
                    let previous_selection = self
                        .workspaces
                        .active_layout(space, target_workspace)
                        .filter(|_| !should_float && !should_focus)
                        .and_then(|layout| {
                            self.workspaces[target_workspace].layout_system.selected_window(layout)
                        });
                    let contained =
                        self.active_workspace_contains_window(space, target_workspace, wid);
                    membership_changed |= self.add_window_to_layout(window_store, space, wid);
                    membership_changed |= !contained
                        && self.active_workspace_contains_window(space, target_workspace, wid);
                    if let (Some(previous), Some(layout)) = (
                        previous_selection,
                        self.workspaces.active_layout(space, target_workspace),
                    ) && self.workspaces[target_workspace]
                        .layout_system
                        .contains_window(layout, previous)
                    {
                        self.workspaces[target_workspace]
                            .layout_system
                            .focus(layout, Focus::Select(previous))
                            .handled;
                    }
                }
                membership_changed |= restored
                    || self.projected_space_in(window_store, target_workspace, wid)
                        != projected_space_before;

                if let Some((window, workspace)) = focus_request {
                    if self.workspaces.active_workspace(space) != Some(workspace) {
                        app_rule_outcome.workspace_focus =
                            Some(AppRuleWorkspaceFocus { window, space, workspace });
                        return EventResponse {
                            changed: membership_changed,
                            ..EventResponse::default()
                        };
                    }
                    self.commit_workspace_focus(window_store, space, Some(window));
                    return EventResponse {
                        changed: membership_changed,
                        raise_windows: vec![window],
                        focus_window: Some(window),

                        ..EventResponse::default()
                    };
                }
                if membership_changed {
                    return EventResponse {
                        changed: true,
                        ..EventResponse::default()
                    };
                }
            }
            LayoutEvent::AppClosed(pid) => {
                for (system, _) in self.native_layouts.values_mut() {
                    system.update(WindowChange::CloseApp(pid));
                }
                let mut changed = false;
                if self.focused_window.is_some_and(|wid| wid.pid == pid) {
                    self.insertion_cursor = None;
                    self.focused_window = None;
                }
                for (id, ws) in self.workspaces.workspaces.iter_mut() {
                    if ws
                        .active_layout()
                        .is_some_and(|layout| ws.layout_system.has_windows_for_app(layout, pid))
                    {
                        self.retile_workspaces.insert(id);
                        changed = true;
                    }
                    ws.layout_system.update(WindowChange::CloseApp(pid));
                    if ws.last_focused().is_some_and(|wid| wid.pid == pid) {
                        ws.set_last_focused(None);
                    }
                }
                self.evicted.retain(|wid, _| wid.pid != pid);
                self.prune_native_layouts();
                self.floating.remove_all_for_pid(pid);
                window_store.forget_departed_app(pid);
                self.forget_persisted_app(pid);

                self.floating_positions.remove_app(pid);
                return EventResponse {
                    changed,
                    ..EventResponse::default()
                };
            }
            LayoutEvent::WindowAdded(space, wid) => {
                self.debug_tree(space);
                return EventResponse {
                    changed: self.add_window_to_layout(window_store, space, wid),
                    ..EventResponse::default()
                };
            }
            LayoutEvent::WindowRemoved(wid) => {
                self.forget_native_layout_for_window_id(wid);
                return EventResponse {
                    changed: self.remove_window_internal(window_store, wid, false),
                    ..EventResponse::default()
                };
            }
            LayoutEvent::WindowSuspended(wid) => {
                return EventResponse {
                    changed: self.suspend_window(window_store, wid),
                    ..EventResponse::default()
                };
            }
            LayoutEvent::WindowRemovedPreserveFloating(wid) => {
                return EventResponse {
                    changed: self.remove_window_internal(window_store, wid, true),
                    ..EventResponse::default()
                };
            }
            LayoutEvent::WindowFocused(space, wid) => {
                if window_store.is_temporarily_unavailable(wid) {
                    return EventResponse::default();
                }
                if self.floating.is_floating(wid) {
                    self.record_focus(window_store, wid);
                } else if let Some((ws_id, layout)) = self.workspaces.active_layout_for_space(space)
                {
                    if !self.workspaces[ws_id].layout_system.contains_window(layout, wid) {
                        warn!(
                            "WindowFocused ignored: wid={:?} not in active layout for space {:?}",
                            wid, space
                        );
                        return EventResponse::default();
                    }
                    let preserve_selection = self.focused_window == Some(wid)
                        && self.workspaces[ws_id]
                            .layout_system
                            .selection_contains_window(layout, wid);
                    let selection_changed =
                        self.workspaces[ws_id].layout_system.selected_window(layout) != Some(wid);
                    if !preserve_selection {
                        let _ = self.workspaces[ws_id]
                            .layout_system
                            .focus(layout, Focus::Select(wid))
                            .handled;
                    }
                    self.record_focus(window_store, wid);
                    return EventResponse {
                        changed: selection_changed && self.active_layout_is_scrolling(space),
                        ..EventResponse::default()
                    };
                } else {
                    warn!(
                        "No active workspace/layout for focused window {:?} on space {:?}",
                        wid, space
                    );
                }
            }
            LayoutEvent::WindowResized {
                wid,
                old_frame,
                new_frame,
                screens,
            } => {
                // Native departure no longer suspends logical availability. Its
                // ordered-out transition frames still cannot edit the saved split.
                if window_store
                    .record(wid)
                    .is_some_and(|r| r.visibility() == WindowVisibility::Hidden)
                {
                    return EventResponse::default();
                }
                self.window_layout_constraints.set_width(wid, new_frame.size.width);
                for (space, screen_frame, display_uuid) in screens.iter() {
                    let Some((ws_id, layout)) = self.workspaces.active_layout_for_space(*space)
                    else {
                        debug!(
                            "No active workspace/layout for resized window {:?} on space {:?}; skipping",
                            wid, space
                        );
                        continue;
                    };
                    let gaps =
                        self.layout_settings.gaps.effective_for_display(display_uuid.as_deref());
                    self.workspaces[ws_id].layout_system.update(WindowChange::Resize {
                        layout,
                        window: wid,
                        old: old_frame,
                        new: new_frame,
                        screen: *screen_frame,
                        gaps: &gaps,
                    });
                }
            }
        }
        EventResponse::default()
    }

    fn tile_by_hand(&mut self, workspace: VirtualWorkspaceId, window: WindowId) {
        let space = self.workspaces[workspace].space;
        if let Some(layout) = self.workspaces.active_layout(space, workspace) {
            self.workspaces[workspace]
                .layout_system
                .update(WindowChange::Add(layout, window, None));
            debug!(?window, ?workspace, "Re-added floating window to tiling tree");
        }
        self.floating.tile_by_hand(window);
    }

    /// Float or tile one window by hand, on a shown or a hidden workspace. One that never
    /// floated there floats at `frame`. None where the window's workspace decides for it, else
    /// the space to arrange.
    pub(crate) fn choose_floating(
        &mut self,
        window_store: &mut WindowStore,
        window: WindowId,
        floating: bool,
        frame: CGRect,
    ) -> Option<SpaceId> {
        let workspace = window_store.workspace_for_window(window)?;
        if self.workspaces[workspace].floating {
            return None;
        }
        self.forget_native_layout_for_workspace(workspace);
        if !floating {
            if self.floating.is_floating(window) {
                self.tile_by_hand(workspace, window);
                if self.floating.last_focus() == Some(window) {
                    self.floating.set_last_focus(None);
                }
            } else {
                self.floating.set_tiled_by_hand(window, true);
            }
        } else {
            if !self.floating.is_floating(window) {
                window_store.clear_floating_display_geometry(window);
                self.workspaces[workspace].layout_system.update(WindowChange::Remove(window));
                if self.floating_positions.get(workspace, window).is_none() {
                    self.floating_positions.store(workspace, window, frame);
                }
            }
            self.floating.add_floating_by_hand(window);
        }
        Some(self.workspaces[workspace].space)
    }

    /// Leave one window to the app rules and its own evidence again.
    pub(crate) fn forget_hand_choice(&mut self, window: WindowId) {
        self.floating.forget_hand_choice(window);
    }

    pub(crate) fn chosen_by_hand(&self, window: WindowId) -> Option<bool> {
        self.floating.chosen_by_hand(window)
    }

    pub fn handle_command(
        &mut self,
        window_store: &mut WindowStore,
        space: Option<SpaceId>,
        visible_spaces: &[SpaceId],
        visible_space_frames: &HashMap<SpaceId, CGRect>,
        command: LayoutCommand,
    ) -> EventResponse {
        self.insertion_cursor = None;
        if !matches!(
            command,
            LayoutCommand::NextWindow
                | LayoutCommand::PrevWindow
                | LayoutCommand::MoveFocus(_)
                | LayoutCommand::ToggleFocusFloating
                | LayoutCommand::Ascend
                | LayoutCommand::Descend
                | LayoutCommand::ScrollStrip { .. }
                | LayoutCommand::MoveStackTab { .. }
                | LayoutCommand::NextWorkspace(_)
                | LayoutCommand::PrevWorkspace(_)
                | LayoutCommand::SwitchToWorkspace(_)
                | LayoutCommand::SwitchToLastWorkspace
                | LayoutCommand::CreateWorkspace
                | LayoutCommand::SetWorkspaceLayout { .. }
                | LayoutCommand::ToggleWorkspaceFloating
                | LayoutCommand::SetWorkspaceFloating { .. }
                | LayoutCommand::SnapStrip
                | LayoutCommand::CenterSelection
                | LayoutCommand::RotateMasterStackNext
                | LayoutCommand::RotateMasterStackPrev
        ) && let Some(workspace) =
            space.and_then(|space| self.workspaces.active_workspace(space))
        {
            self.forget_native_layout_for_workspace(workspace);
        }
        if !matches!(command, LayoutCommand::ScrollStrip { .. }) {
            self.scroll_boundary = None;
        }
        if let Some(space) = space {
            if let Some(ws_id) = self.workspaces.active_workspace(space) {
                if let Some(layout) = self.workspaces.active_layout(space, ws_id) {
                    debug!(
                        "Tree:\n{}",
                        self.workspaces[ws_id].layout_system.draw_tree(layout).trim()
                    );
                    debug!(selection_window = ?self.workspaces[ws_id].layout_system.selected_window(layout));
                } else {
                    debug!("No active layout for workspace {:?} on space {:?}", ws_id, space);
                }
            } else {
                debug!("No active workspace for space {:?}", space);
            }
        }
        if let LayoutCommand::MoveStackTab { window, target } = command {
            // The stack line belongs to whichever display it was dragged on, not the
            // command space, so find the layout that holds the window.
            let window = crate::actor::app::WindowId::new(window.pid, window.idx);
            let target = crate::actor::app::WindowId::new(target.pid, target.idx);
            self.forget_native_layout_for_window(window_store, window);
            let changed = visible_spaces.iter().any(|&space| {
                self.workspaces.active_layout_for_space(space).is_some_and(|(ws_id, layout)| {
                    let system = &mut self.workspaces[ws_id].layout_system;
                    system.contains_window(layout, window)
                        && system.edit(layout, LayoutEdit::ReorderTab { window, target }).changed()
                })
            });
            return EventResponse {
                changed,
                ..EventResponse::default()
            };
        }
        let is_floating = if let Some(focus) = self.focused_window {
            self.floating.is_floating(focus)
        } else {
            false
        };
        debug!(?self.focused_window, last_floating_focus=?self.floating.last_focus(), ?is_floating);

        let floating_options = match &command {
            LayoutCommand::ToggleWindowFloating => Some(ToggleWindowFloatingOptions::default()),
            LayoutCommand::ToggleWindowFloatingWithOptions(options) => Some(*options),
            _ => None,
        };
        if let Some(options) = floating_options {
            if let Some(window) = self.focused_window {
                window_store.clear_floating_display_geometry(window);
            }
            let Some(wid) = self.focused_window else {
                return EventResponse::default();
            };
            // The focused window's own workspace decides, whichever display the command came
            // from. Every window of a floating workspace floats.
            let Some(ws_id) = window_store
                .workspace_for_window(wid)
                .or_else(|| space.and_then(|space| self.workspaces.active_workspace(space)))
            else {
                return EventResponse::default();
            };
            if self.workspaces[ws_id].floating {
                return EventResponse::default();
            }
            let window_space = self.workspaces[ws_id].space;
            if is_floating {
                self.tile_by_hand(ws_id, wid);
                self.floating.set_last_focus(None);
                self.record_focus(window_store, wid);
            } else {
                self.workspaces[ws_id].layout_system.update(WindowChange::Remove(wid));
                if options != ToggleWindowFloatingOptions::default()
                    && let (Some(center), Some(size), Some(current)) = (
                        visible_space_frames.get(&window_space).map(|frame| frame.mid()),
                        self.workspaces[ws_id].layout_state.active_size(),
                        window_store.window(wid).map(|window| window.frame_monotonic),
                    )
                {
                    let screen = CGRect::new(
                        CGPoint::new(center.x - size.width / 2.0, center.y - size.height / 2.0),
                        size,
                    );
                    let frame =
                        requested_floating_frame(current, screen, options.center, options.size);
                    self.floating_positions.store(ws_id, wid, frame);
                }
                self.floating.add_floating_by_hand(wid);
                self.floating.set_last_focus(Some(wid));
                debug!("Removed window {:?} from tiling tree, now floating", wid);
            }
            return EventResponse::default();
        }

        if let LayoutCommand::ToggleFullscreen | LayoutCommand::ToggleFullscreenWithinGaps =
            &command
            && is_floating
        {
            let Some(wid) = self.focused_window else {
                return EventResponse::default();
            };
            let target = match command {
                LayoutCommand::ToggleFullscreenWithinGaps => FloatingFullscreenKind::WithinGaps,
                _ => FloatingFullscreenKind::Full,
            };
            return self.toggle_floating_fullscreen(window_store, space, wid, target);
        }

        let Some(space) = space else {
            return EventResponse::default();
        };
        let workspace_id = match self.workspaces.active_workspace(space) {
            Some(id) => id,
            None => {
                warn!("No active virtual workspace for space {:?}", space);
                return EventResponse::default();
            }
        };
        let layout = match self.workspaces.active_layout(space, workspace_id) {
            Some(id) => id,
            None => {
                warn!(
                    "No active layout for workspace {:?} on space {:?}; command ignored",
                    workspace_id, space
                );
                return EventResponse::default();
            }
        };

        if let LayoutCommand::ToggleFocusFloating = &command {
            // A floating workspace has no tiles to toggle to, nor floats over tiles.
            if self.workspaces[workspace_id].floating {
                return EventResponse::default();
            }
            let (mut raise_windows, selection) = if is_floating {
                let system = &self.workspaces[workspace_id].layout_system;
                (
                    system.windows(layout, WindowQuery::Visible),
                    system.selected_window(layout),
                )
            } else {
                // The floating windows over these tiles, the one focused last first.
                let mut windows = self.active_floating_windows_in_workspace(window_store, space);
                let selection = self.floating.last_focus().filter(|wid| windows.contains(wid));
                windows.retain(|wid| Some(*wid) != selection);
                (windows, selection)
            };
            let focus_window = selection.or_else(|| raise_windows.pop());
            let response = EventResponse {
                changed: true,
                raise_windows,
                focus_window,
                ..Default::default()
            };
            self.apply_focus_response(window_store, workspace_id, layout, &response);
            return response;
        }

        match command {
            LayoutCommand::ToggleWindowFloating
            | LayoutCommand::ToggleWindowFloatingWithOptions(_) => {
                unreachable!()
            }
            LayoutCommand::ToggleFocusFloating => unreachable!(),
            LayoutCommand::MoveStackTab { .. } => unreachable!(),

            LayoutCommand::SwapWindows(a, b) => {
                let a = crate::actor::app::WindowId::new(a.pid, a.idx);
                let b = crate::actor::app::WindowId::new(b.pid, b.idx);
                self.forget_native_layout_for_window_id(a);
                self.forget_native_layout_for_window_id(b);
                let _ = self.workspaces[workspace_id]
                    .layout_system
                    .edit(layout, LayoutEdit::Swap(a, b))
                    .changed();

                EventResponse::default()
            }
            LayoutCommand::NextWindow | LayoutCommand::PrevWindow => {
                let forward = matches!(command, LayoutCommand::NextWindow);
                // A floating workspace cycles in its held order.
                let windows = if is_floating && !self.workspaces[workspace_id].floating {
                    self.active_floating_windows_in_workspace(window_store, space)
                } else {
                    self.filter_active_workspace_windows(
                        window_store,
                        space,
                        self.workspaces[workspace_id]
                            .layout_system
                            .windows(layout, WindowQuery::Visible),
                    )
                };
                let focus_window = if let Some(idx) =
                    windows.iter().position(|&w| Some(w) == self.focused_window)
                {
                    let next = if forward {
                        (idx + 1) % windows.len()
                    } else {
                        (idx + windows.len() - 1) % windows.len()
                    };
                    Some(windows[next])
                } else {
                    self.workspaces[workspace_id]
                        .layout_system
                        .selected_window(layout)
                        .filter(|wid| windows.contains(wid))
                        .or_else(|| windows.first().copied())
                };
                let response = EventResponse {
                    changed: true,
                    focus_window,
                    raise_windows: focus_window.into_iter().collect(),
                    ..Default::default()
                };
                self.apply_focus_response(window_store, workspace_id, layout, &response);
                return response;
            }

            LayoutCommand::MoveFocus(direction) => {
                debug!(
                    "MoveFocus command received, direction: {:?}, is_floating: {}",
                    direction, is_floating
                );
                return self.move_focus_internal(
                    window_store,
                    (space, workspace_id, layout),
                    visible_spaces,
                    visible_space_frames,
                    direction,
                    is_floating,
                );
            }
            LayoutCommand::Ascend | LayoutCommand::Descend => {
                let focus = if matches!(command, LayoutCommand::Descend) {
                    Focus::Descend
                } else if is_floating {
                    return EventResponse::default();
                } else {
                    Focus::Ascend
                };
                let changed =
                    self.workspaces[workspace_id].layout_system.focus(layout, focus).handled;
                EventResponse { changed, ..Default::default() }
            }
            LayoutCommand::MoveNode(direction) => {
                let adjacent = self
                    .next_space_for_direction(
                        space,
                        direction,
                        visible_spaces,
                        visible_space_frames,
                    )
                    .and_then(|space| {
                        let (workspace, layout) = self.workspaces.active_layout_for_space(space)?;
                        Some((space, workspace, layout))
                    });
                if let Some(wid) =
                    self.floating_command_target(window_store, space, workspace_id, layout)
                {
                    return self.move_floating_window(
                        window_store,
                        (space, workspace_id),
                        visible_space_frames,
                        adjacent.map(|(dest_space, dest_ws, _)| (dest_space, dest_ws)),
                        wid,
                        direction,
                    );
                }
                if self.workspaces[workspace_id].floating {
                    return EventResponse::default();
                }
                let changed = self.workspaces[workspace_id]
                    .layout_system
                    .edit(layout, LayoutEdit::Move {
                        direction,
                        has_display_neighbor: adjacent.is_some(),
                    })
                    .changed();
                let mut response = EventResponse {
                    changed,
                    ..EventResponse::default()
                };
                if !changed && let Some((space, target_workspace, _)) = adjacent {
                    let windows = self.workspaces[workspace_id]
                        .layout_system
                        .windows(layout, WindowQuery::Selection);
                    for wid in windows {
                        if self.relocate_window_to_workspace(
                            window_store,
                            workspace_id,
                            (space, target_workspace),
                            wid,
                            WindowRelocation::Directional(direction),
                        ) {
                            response.transferred_windows.push(wid);
                        }
                    }
                }
                response
            }
            LayoutCommand::ToggleFullscreen | LayoutCommand::ToggleFullscreenWithinGaps => {
                let within_gaps = matches!(command, LayoutCommand::ToggleFullscreenWithinGaps);
                if let Some(wid) =
                    self.floating_command_target(window_store, space, workspace_id, layout)
                {
                    let target = if within_gaps {
                        FloatingFullscreenKind::WithinGaps
                    } else {
                        FloatingFullscreenKind::Full
                    };
                    return self.toggle_floating_fullscreen(window_store, Some(space), wid, target);
                }
                if self.workspaces[workspace_id].floating {
                    return EventResponse::default();
                }
                let windows = self.workspaces[workspace_id]
                    .layout_system
                    .edit(layout, LayoutEdit::Fullscreen { within_gaps })
                    .into_windows();
                Self::response_for_raised_windows(windows)
            }
            // handled by upper reactor
            LayoutCommand::NextWorkspace(_)
            | LayoutCommand::PrevWorkspace(_)
            | LayoutCommand::SwitchToWorkspace(_)
            | LayoutCommand::MoveWindowToWorkspace { .. }
            | LayoutCommand::SetWorkspaceLayout { .. }
            | LayoutCommand::ToggleWorkspaceFloating
            | LayoutCommand::SetWorkspaceFloating { .. }
            | LayoutCommand::CreateWorkspace
            | LayoutCommand::SwitchToLastWorkspace => EventResponse::default(),
            LayoutCommand::JoinWindow(_)
            | LayoutCommand::ConsumeOrExpelWindow(_)
            | LayoutCommand::UnjoinWindows
            | LayoutCommand::Balance => {
                let edit = match command {
                    LayoutCommand::JoinWindow(direction) => {
                        LayoutEdit::Group(GroupEdit::Join(direction))
                    }
                    LayoutCommand::ConsumeOrExpelWindow(direction) => {
                        LayoutEdit::Group(GroupEdit::ConsumeOrExpel(direction))
                    }
                    LayoutCommand::UnjoinWindows => LayoutEdit::Group(GroupEdit::Unjoin),
                    _ => LayoutEdit::Rebalance,
                };
                self.workspaces[workspace_id].layout_system.edit(layout, edit).discard();
                EventResponse::default()
            }
            LayoutCommand::ToggleStack => self.toggle_stack_for_workspace(
                workspace_id,
                layout,
                self.layout_settings.stack.default_orientation,
            ),
            LayoutCommand::ToggleOrientation => {
                let default_orientation = self.layout_settings.stack.default_orientation;
                Self::toggle_orientation_for_system(
                    &mut self.workspaces[workspace_id].layout_system,
                    layout,
                    default_orientation,
                )
            }
            LayoutCommand::ResizeWindowGrow(_)
            | LayoutCommand::ResizeWindowShrink(_)
            | LayoutCommand::ResizeWindowBy { .. } => {
                if let Some(wid) =
                    self.floating_command_target(window_store, space, workspace_id, layout)
                {
                    let grow = match command {
                        LayoutCommand::ResizeWindowGrow(_) => true,
                        LayoutCommand::ResizeWindowShrink(_) => false,
                        _ => return EventResponse::default(),
                    };
                    return self.resize_floating_window(
                        window_store,
                        (space, workspace_id),
                        visible_space_frames,
                        wid,
                        grow,
                    );
                }
                if is_floating || self.workspaces[workspace_id].floating {
                    return EventResponse::default();
                }
                let (amount, orientation) = match command {
                    LayoutCommand::ResizeWindowGrow(orientation) => (0.05, orientation),
                    LayoutCommand::ResizeWindowShrink(orientation) => (-0.05, orientation),
                    LayoutCommand::ResizeWindowBy { amount } => {
                        (amount, ResizeOrientation::Horizontal)
                    }
                    _ => unreachable!(),
                };
                let edit = LayoutEdit::Resize { amount, orientation };
                match &mut self.workspaces[workspace_id].layout_system {
                    LayoutSystemKind::Bsp(bsp) => bsp.edit_with_constraints(
                        layout,
                        edit,
                        &self.window_layout_constraints.windows,
                    ),
                    system => system.edit(layout, edit),
                }
                .discard();
                EventResponse::default()
            }
            LayoutCommand::AdjustMasterRatio(_)
            | LayoutCommand::AdjustMasterCount { .. }
            | LayoutCommand::PromoteToMaster
            | LayoutCommand::SwapMasterStack => {
                if let LayoutSystemKind::MasterStack(system) =
                    &mut self.workspaces[workspace_id].layout_system
                {
                    match command {
                        LayoutCommand::AdjustMasterRatio(delta) => {
                            system.adjust_master_ratio(layout, delta)
                        }
                        LayoutCommand::AdjustMasterCount { delta } => {
                            system.adjust_master_count(layout, delta)
                        }
                        LayoutCommand::PromoteToMaster => system.promote_to_master(layout),
                        LayoutCommand::SwapMasterStack => system.swap_master_stack(layout),
                        _ => unreachable!(),
                    }
                }
                EventResponse::default()
            }
            LayoutCommand::RotateMasterStackNext | LayoutCommand::RotateMasterStackPrev => {
                let backwards = matches!(command, LayoutCommand::RotateMasterStackPrev);
                let changed = match &mut self.workspaces[workspace_id].layout_system {
                    LayoutSystemKind::MasterStack(system) => {
                        system.rotate_master_stack(layout, backwards)
                    }
                    _ => false,
                };
                if changed {
                    self.forget_native_layout_for_workspace(workspace_id);
                }
                EventResponse {
                    changed,
                    ..EventResponse::default()
                }
            }
            LayoutCommand::ScrollStrip { .. }
            | LayoutCommand::SnapStrip
            | LayoutCommand::SwitchPresetColumnWidth { .. }
            | LayoutCommand::CenterSelection => {
                let LayoutSystemKind::Scrolling(system) =
                    &mut self.workspaces[workspace_id].layout_system
                else {
                    return EventResponse::default();
                };
                let mut response = EventResponse::default();
                match command {
                    LayoutCommand::ScrollStrip { delta } => {
                        if let Some((direction, excess)) = system.scroll_by_delta(layout, delta) {
                            let key = (workspace_id, layout, direction);
                            let accumulated = self
                                .scroll_boundary
                                .filter(|(previous, _)| *previous == key)
                                .map_or(excess, |(_, amount)| amount + excess);
                            let boundary = accumulated
                                >= self
                                    .layout_settings
                                    .scrolling
                                    .gestures
                                    .workspace_switch_threshold;
                            self.scroll_boundary = (!boundary).then_some((key, accumulated));
                            response.boundary_hit = boundary.then_some(direction);
                        } else {
                            self.scroll_boundary = None;
                        }
                    }
                    LayoutCommand::SnapStrip => {
                        response.focus_window = system.snap_to_nearest_column(layout);
                        response.changed = response.focus_window.is_some();
                    }
                    LayoutCommand::SwitchPresetColumnWidth { backwards } => {
                        response.changed = system.switch_preset_column_width(layout, backwards);
                    }
                    LayoutCommand::CenterSelection => system.center_selected_column(layout),
                    _ => unreachable!(),
                }
                response
            }
        }
    }

    pub fn calculate_layout(
        &mut self,
        space: SpaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
    ) -> Vec<(WindowId, CGRect)> {
        let Some((workspace_id, layout)) = self.workspaces.active_layout_for_space(space) else {
            return Vec::new();
        };
        self.window_layout_constraints.prepare(
            &mut self.workspaces[workspace_id].layout_system,
            layout,
            screen,
            gaps,
        );
        self.calculate_arrangement(workspace_id, layout, screen, gaps, stack_line)
    }

    pub fn calculate_layout_with_virtual_workspaces<F>(
        &mut self,
        window_store: &WindowStore,
        space: SpaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
        get_window_frame: F,
        all_screens: &[CGRect],
    ) -> Vec<(WindowId, CGRect)>
    where
        F: Fn(WindowId) -> Option<CGRect>,
    {
        self.calculate_layout_with_groups(
            window_store,
            space,
            screen,
            gaps,
            stack_line,
            get_window_frame,
            screen,
            all_screens,
            None,
            false,
            |_, _, _| {},
        )
    }

    pub(crate) fn calculate_layout_with_groups<F>(
        &mut self,
        window_store: &WindowStore,
        space: SpaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
        get_window_frame: F,
        parking: CGRect,
        all_screens: &[CGRect],
        groups: Option<&mut Vec<GroupContainerInfo>>,
        finish_scrolling: bool,
        mut parked: impl FnMut(WindowId, crate::model::hidden_window_placement::ParkingLocation, CGRect),
    ) -> Vec<(WindowId, CGRect)>
    where
        F: Fn(WindowId) -> Option<CGRect>,
    {
        use crate::model::{HiddenWindowPlacement, HideCorner};
        let mut positions = HashMap::default();
        let center = screen.mid();
        let floating_frame = |window, candidate: Option<CGRect>| {
            candidate
                .filter(|rect| !HiddenWindowPlacement::is_hidden(parking, *rect, all_screens))
                .unwrap_or_else(|| {
                    let size = get_window_frame(window)
                        .map_or(CGSize::new(500.0, 500.0), |frame| frame.size);
                    CGRect::new(
                        CGPoint::new(center.x - size.width / 2.0, center.y - size.height / 2.0),
                        size,
                    )
                })
        };

        // Where a floating window with no remembered frame first goes: in a floating workspace
        // where its app put it, over tiles centred; either way fitted to the screen.
        let first_frame = |engine: &Self, wid: WindowId, floating_workspace: bool| {
            let live = get_window_frame(wid);
            let size = live.map_or(CGSize::new(500.0, 500.0), |frame| frame.size);
            let preferred = live
                .filter(|frame| !HiddenWindowPlacement::is_hidden(parking, *frame, all_screens))
                .filter(|_| floating_workspace);
            let limits =
                engine.window_layout_constraints.windows.get(&wid).copied().unwrap_or_default();
            crate::layout_engine::floating::initial_frame(screen, limits, preferred, size)
        };

        if let Some(active_workspace_id) = self.workspaces.active_workspace(space) {
            self.retile_workspaces.remove(&active_workspace_id);
            // A floating workspace holds its windows in its layout without tiling them.
            if !self.workspaces[active_workspace_id].floating
                && let Some(layout) = self.workspaces.active_layout(space, active_workspace_id)
            {
                let constraints = &self.window_layout_constraints.windows;
                let system = &self.workspaces[active_workspace_id].layout_system;
                let frames = groups.and_then(|groups| {
                    let offset = self.layout_settings.stack.stack_offset;
                    if let Some(frames) = system.project_groups(
                        layout,
                        screen,
                        offset,
                        constraints,
                        gaps,
                        stack_line,
                        true,
                        groups,
                        false,
                    ) {
                        return Some(frames);
                    }
                    *groups = system.collect_group_containers(
                        layout,
                        screen,
                        offset,
                        constraints,
                        gaps,
                        stack_line,
                        false,
                    );
                    None
                });
                positions.extend(frames.unwrap_or_else(|| {
                    let system = &mut self.workspaces[active_workspace_id].layout_system;
                    self.window_layout_constraints.prepare(system, layout, screen, gaps);
                    if finish_scrolling && let LayoutSystemKind::Scrolling(scrolling) = system {
                        scrolling.finish_viewport(layout);
                    }
                    self.calculate_arrangement(
                        active_workspace_id,
                        layout,
                        screen,
                        gaps,
                        stack_line,
                    )
                }));
            }

            // Look up this workspace's frames directly. Scanning the entire
            // floating-position store makes every switch depend on windows in
            // unrelated workspaces (and displays).
            for window_id in window_store.workspace_windows(active_workspace_id) {
                if self.floating_shown(window_store, space, window_id)
                    && let Some(stored_position) =
                        self.floating_positions.get(active_workspace_id, window_id)
                {
                    let frame = floating_frame(window_id, Some(stored_position));
                    positions.insert(window_id, frame);
                    self.floating_positions.store(active_workspace_id, window_id, frame);
                }
            }

            let floating_windows = self.active_floating_windows_in_workspace(window_store, space);
            let floating_workspace = self.workspaces[active_workspace_id].floating;
            if floating_workspace {
                // The floating workspace lays these windows out: from now on they float for
                // its flag, and a hand record kept while it was hidden goes.
                for &wid in &floating_windows {
                    self.floating.add_floating_for_flag(wid, true);
                }
            }
            if self.spread_floating.remove(&active_workspace_id) {
                let unplaced: Vec<_> =
                    floating_windows.iter().filter(|wid| !positions.contains_key(*wid)).collect();
                for (index, &&wid) in unplaced.iter().enumerate() {
                    let frame = crate::layout_engine::floating::spread_frame(
                        first_frame(self, wid, floating_workspace),
                        screen,
                        index,
                        unplaced.len(),
                    );
                    positions.insert(wid, frame);
                }
            }
            for wid in floating_windows {
                // Remembered frames were already moved off the parking spot above.
                let frame = positions.get(&wid).copied().unwrap_or_else(|| {
                    let taken: Vec<_> = positions
                        .iter()
                        .filter(|(window, _)| self.floating.is_floating(**window))
                        .map(|(_, frame)| *frame)
                        .collect();
                    crate::layout_engine::floating::step_past(
                        first_frame(self, wid, floating_workspace),
                        screen,
                        &taken,
                    )
                });
                positions.insert(wid, frame);
                self.floating_positions.store(active_workspace_id, wid, frame);
            }

            for (wid, frame) in &mut positions {
                if let Some(kind) = self.floating.fullscreen_kind(*wid) {
                    *frame = match kind {
                        FloatingFullscreenKind::Full => screen,
                        FloatingFullscreenKind::WithinGaps => {
                            let o = &gaps.outer;
                            CGRect::new(
                                CGPoint::new(screen.origin.x + o.left, screen.origin.y + o.top),
                                CGSize::new(
                                    screen.size.width - o.left - o.right,
                                    screen.size.height - o.top - o.bottom,
                                ),
                            )
                        }
                    };
                }
            }
        }

        let mut tile_sizes = HashMap::default();
        if !self.retile_workspaces.is_empty() {
            self.retile_workspaces.retain(|id| self.workspaces.workspaces.contains_key(*id));
            for (id, workspace) in self.workspaces.workspaces.iter() {
                if workspace.space == space
                    && self.retile_workspaces.remove(&id)
                    && !workspace.floating
                    && window_store.workspace_window_count(id) != 0
                {
                    tile_sizes.extend(
                        self.calculate_workspace_layout(space, id, screen, gaps, stack_line)
                            .into_iter()
                            .filter(|(wid, _)| window_store.workspace_for_window(*wid) == Some(id))
                            .map(|(wid, frame)| (wid, frame.size)),
                    );
                }
            }
        }

        for wid in self.workspaces.windows_in_inactive_workspaces(window_store, space) {
            let original_frame = get_window_frame(wid);
            let floating = self.floating.is_floating(wid);
            if floating
                && let Some(id) = window_store.workspace_for_window(wid)
                && !self.spread_floating.contains(&id)
                && self.floating_positions.get(id, wid).is_none()
            {
                // A window sent to a hidden floating workspace is placed the way it would be on
                // arrival there; over tiles it keeps the frame it had.
                let frame = if self.workspaces[id].floating {
                    let taken: Vec<_> = window_store
                        .workspace_windows(id)
                        .into_iter()
                        .filter(|&other| other != wid)
                        .filter_map(|other| self.floating_positions.get(id, other))
                        .collect();
                    crate::layout_engine::floating::step_past(
                        first_frame(self, wid, true),
                        screen,
                        &taken,
                    )
                } else {
                    floating_frame(wid, original_frame.or_else(|| positions.get(&wid).copied()))
                };
                self.floating_positions.store(id, wid, frame);
            }

            if window_store.is_temporarily_unavailable(wid) {
                continue;
            }
            let reference = original_frame
                .unwrap_or_else(|| CGRect::new(screen.origin, CGSize::new(500.0, 500.0)));
            let resized = if let Some(&size) = tile_sizes.get(&wid)
                && size != reference.size
                && !floating
                && window_store.can_place_window(wid)
                && window_store.window(wid).is_some_and(|w| w.info.is_resizable)
            {
                HiddenWindowPlacement::calculate_resized(parking, reference, size, all_screens)
            } else {
                None
            };
            let (hidden_rect, location) = resized.unwrap_or_else(|| {
                HiddenWindowPlacement::calculate(
                    parking,
                    reference,
                    HideCorner::BottomRight,
                    all_screens,
                )
            });
            parked(wid, location, hidden_rect);
            positions.insert(wid, hidden_rect);
        }

        // Membership survives native fullscreen; geometry never targets it.
        positions
            .into_iter()
            .filter(|(wid, _)| !window_store.is_temporarily_unavailable(*wid))
            .collect()
    }

    pub fn collect_group_containers_in_selection_path(
        &mut self,
        space: SpaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
    ) -> Vec<GroupContainerInfo> {
        self.collect_group_containers_for_space(space, screen, gaps, stack_line, true)
    }

    pub fn active_workspace_for_space_has_fullscreen(&mut self, space: SpaceId) -> bool {
        let Some((ws_id, layout_id)) = self.workspaces.active_layout_for_space(space) else {
            return false;
        };
        self.workspaces[ws_id].layout_system.has_any_fullscreen_node(layout_id)
    }

    /// True when the active workspace on `space` has a `toggle_fullscreen` window
    /// (excluding `toggle_fullscreen_within_gaps`).
    pub(crate) fn active_workspace_has_screen_fullscreen(
        &self,
        windows: &WindowStore,
        space: SpaceId,
    ) -> bool {
        let tiled =
            self.workspaces.active_layout_for_space(space).is_some_and(|(ws_id, layout)| {
                self.workspaces[ws_id].layout_system.has_any_screen_fullscreen_node(layout)
            });
        if tiled {
            return true;
        }
        self.workspaces
            .windows_in_active_workspace(windows, space)
            .into_iter()
            .any(|wid| self.floating.fullscreen_kind(wid) == Some(FloatingFullscreenKind::Full))
    }

    /// Visible managed windows in the active workspace of `space` (in a stack, only the selected window).
    pub(crate) fn visible_overlay_windows(
        &self,
        windows: &WindowStore,
        space: SpaceId,
    ) -> Vec<WindowId> {
        let active_windows = self.workspaces.windows_in_active_workspace(windows, space);
        if self.active_workspace_floating_at(space) {
            return active_windows;
        }
        let mut visible = self
            .workspaces
            .active_layout_for_space(space)
            .map(|(ws_id, layout)| {
                self.workspaces[ws_id].layout_system.windows(layout, WindowQuery::Visible)
            })
            .unwrap_or_default();
        for wid in active_windows {
            if self.floating.is_floating(wid) && !visible.contains(&wid) {
                visible.push(wid);
            }
        }
        visible
    }

    pub fn workspace_has_fullscreen(
        &self,
        space: SpaceId,
        workspace: VirtualWorkspaceId,
        windows: &[WindowId],
    ) -> bool {
        if windows.is_empty() {
            return false;
        }
        self.workspaces.active_layout(space, workspace).is_some_and(|layout_id| {
            self.workspaces[workspace].layout_system.has_any_fullscreen_node(layout_id)
        }) || windows.iter().any(|wid| self.floating.fullscreen_kind(*wid).is_some())
    }

    pub fn collect_group_containers(
        &mut self,
        space: SpaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
    ) -> Vec<GroupContainerInfo> {
        self.collect_group_containers_for_space(space, screen, gaps, stack_line, false)
    }

    /// Scrolling strips expose their calculated coordinates before native offscreen parking.
    pub(crate) fn logical_window_frames(
        &self,
        space: SpaceId,
        workspace: VirtualWorkspaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
    ) -> HashMap<WindowId, CGRect> {
        match (
            &self.workspaces[workspace].layout_system,
            self.workspaces.active_layout(space, workspace),
        ) {
            (LayoutSystemKind::Scrolling(system), Some(layout)) => system
                .calculate_frames(
                    layout,
                    screen,
                    &self.window_layout_constraints.windows,
                    Some(self.window_layout_constraints.revision),
                    gaps,
                    false,
                )
                .into_iter()
                .collect(),
            _ => HashMap::default(),
        }
    }

    pub fn calculate_layout_for_workspace(
        &self,
        window_store: &WindowStore,
        space: SpaceId,
        workspace_id: crate::model::VirtualWorkspaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
    ) -> Vec<(WindowId, CGRect)> {
        self.workspace_frames(window_store, space, workspace_id, screen, gaps, stack_line)
            .into_iter()
            .collect()
    }

    pub(crate) fn workspace_frames(
        &self,
        window_store: &WindowStore,
        space: SpaceId,
        workspace_id: VirtualWorkspaceId,
        screen: CGRect,
        gaps: &crate::common::config::GapSettings,
        stack_line: crate::common::config::StackLineReserve,
    ) -> HashMap<WindowId, CGRect> {
        let mut positions: HashMap<_, _> = self
            .calculate_workspace_layout(space, workspace_id, screen, gaps, stack_line)
            .into_iter()
            .collect();

        let floating_positions = self.floating_positions.workspace_positions(workspace_id);
        for (window_id, stored_position) in floating_positions {
            if self.floating.is_floating(window_id)
                && window_store.workspace_for_window(window_id) == Some(workspace_id)
            {
                positions.insert(window_id, stored_position);
            }
        }

        positions
    }

    pub(crate) fn selected_window(&mut self, space: SpaceId) -> Option<WindowId> {
        let (ws_id, layout) = self.workspaces.active_layout_for_space(space)?;
        self.workspaces[ws_id].layout_system.selected_window(layout)
    }

    pub(crate) fn handle_virtual_workspace_command<'a>(
        &mut self,
        window_store: &mut WindowStore,
        context: impl Into<crate::model::virtual_workspace::WorkspaceContext<'a>>,
        command: &LayoutCommand,
    ) -> EventResponse {
        self.insertion_cursor = None;
        let context = context.into();
        let space = context.space;
        match command {
            LayoutCommand::NextWorkspace(skip_empty) | LayoutCommand::PrevWorkspace(skip_empty) => {
                let Some(current) = self.workspaces.active_workspace(space) else {
                    return EventResponse::default();
                };
                let direction = if matches!(command, LayoutCommand::NextWorkspace(_)) {
                    Direction::Right
                } else {
                    Direction::Left
                };
                let target = self.workspaces.step_workspace(
                    window_store,
                    context,
                    current,
                    *skip_empty,
                    direction,
                );
                // Global targets on another display are shown there and focus follows.
                if let Some(target) = target.filter(|&target| target != current) {
                    return self.switch_to_workspace_id(window_store, context, target, None);
                }
                EventResponse::default()
            }
            LayoutCommand::SwitchToWorkspace(workspace_index) => {
                let Some(target) = self
                    .workspaces
                    .resolve_workspace(context, &WorkspaceSelector::Index(*workspace_index))
                else {
                    return EventResponse::default();
                };
                self.switch_to_workspace_id(window_store, context, target.id, None)
            }
            LayoutCommand::MoveWindowToWorkspace {
                workspace,
                follow,
                window_id: maybe_id,
            } => {
                let window = match maybe_id {
                    Some(index) => self.workspaces.resolve_window_index(
                        window_store,
                        Some(space),
                        |space| context.visible.contains(&space),
                        *index,
                    ),
                    None => self.focused_window,
                };
                let Some(focused_window) =
                    window.filter(|&window| window_store.can_move_assigned_window(window))
                else {
                    return EventResponse::default();
                };
                let current_workspace_id =
                    window_store.workspace_for_window(focused_window).unwrap();
                let Some(op_space) = self.workspaces.workspace_space(current_workspace_id) else {
                    return EventResponse::default();
                };
                let target_workspace_id = match workspace {
                    WorkspaceSelector::Name(name) if name == "next" || name == "prev" => {
                        let direction = if name == "next" {
                            Direction::Right
                        } else {
                            Direction::Left
                        };
                        self.workspaces.step_workspace(
                            window_store,
                            WorkspaceContext {
                                space: op_space,
                                visible: context.visible,
                            },
                            current_workspace_id,
                            None,
                            direction,
                        )
                    }
                    selector => {
                        self.workspaces.resolve_workspace(context, selector).map(|target| target.id)
                    }
                };
                let Some(target_workspace_id) = target_workspace_id else {
                    return EventResponse::default();
                };

                if current_workspace_id == target_workspace_id {
                    return EventResponse::default();
                }
                let target_space = self.workspaces[target_workspace_id].space;
                if !self.relocate_window_to_workspace(
                    window_store,
                    current_workspace_id,
                    (target_space, target_workspace_id),
                    focused_window,
                    WindowRelocation::Workspace,
                ) {
                    return EventResponse::default();
                }
                let placeable = window_store.can_place_window(focused_window);
                if *follow || target_space != op_space {
                    let mut response = if *follow {
                        self.activate_workspace(
                            window_store,
                            target_space,
                            target_workspace_id,
                            placeable.then_some(focused_window),
                        )
                    } else {
                        EventResponse {
                            changed: true,
                            ..Default::default()
                        }
                    };
                    response.changed = true;
                    response.layout_space = Some(op_space);
                    if target_space != op_space {
                        response.transferred_windows.push(focused_window);
                    }
                    return response;
                }

                if !placeable {
                    return EventResponse {
                        changed: true,
                        layout_space: Some(op_space),
                        ..EventResponse::default()
                    };
                }
                let active_workspace = self.workspaces.active_workspace(op_space);

                if Some(target_workspace_id) == active_workspace {
                    return EventResponse {
                        changed: true,
                        layout_space: Some(op_space),
                        focus_window: Some(focused_window),
                        raise_windows: vec![],

                        ..EventResponse::default()
                    };
                } else if Some(current_workspace_id) == active_workspace {
                    self.focused_window = None;
                    self.workspaces.set_last_focused_window(op_space, current_workspace_id, None);

                    let remaining_windows =
                        self.workspaces.windows_in_active_workspace(window_store, op_space);
                    if let Some(&new_focus) = remaining_windows.first() {
                        return EventResponse {
                            changed: true,
                            layout_space: Some(op_space),
                            focus_window: Some(new_focus),
                            raise_windows: vec![],

                            ..EventResponse::default()
                        };
                    }
                }

                self.workspaces.set_last_focused_window(
                    op_space,
                    target_workspace_id,
                    Some(focused_window),
                );

                EventResponse {
                    changed: true,
                    layout_space: Some(op_space),
                    ..EventResponse::default()
                }
            }
            LayoutCommand::CreateWorkspace => match self.workspaces.create_workspace(space, None) {
                Ok(_workspace_id) => {
                    self.sync_scrolling_widths_for_space(space);
                    EventResponse {
                        changed: true,
                        ..EventResponse::default()
                    }
                }
                Err(e) => {
                    warn!("Failed to create new workspace: {:?}", e);
                    EventResponse::default()
                }
            },
            LayoutCommand::SwitchToLastWorkspace => {
                self.switch_to_previous_workspace(window_store, context)
            }
            LayoutCommand::SetWorkspaceLayout { .. }
            | LayoutCommand::SetWorkspaceFloating { .. }
            | LayoutCommand::ToggleWorkspaceFloating => {
                let workspace = match command {
                    LayoutCommand::SetWorkspaceLayout { workspace, .. }
                    | LayoutCommand::SetWorkspaceFloating { workspace, .. } => *workspace,
                    _ => None,
                };
                let workspace_id = if let Some(index) = workspace {
                    self.workspaces
                        .resolve_workspace(context, &WorkspaceSelector::Index(index))
                        .map(|target| target.id)
                } else {
                    self.workspaces.active_workspace(space)
                };
                let Some(workspace_id) = workspace_id else {
                    return EventResponse::default();
                };
                let space = self.workspaces[workspace_id].space;

                let changed = match *command {
                    // Choosing a tiling layout tiles the workspace again.
                    // A floating workspace records the mode first, so it tiles straight into it.
                    LayoutCommand::SetWorkspaceLayout { mode, .. } => {
                        let switched = self.switch_workspace_layout_mode(
                            window_store,
                            space,
                            workspace_id,
                            mode,
                        );
                        self.set_workspace_floating(window_store, workspace_id, false) || switched
                    }
                    LayoutCommand::SetWorkspaceFloating { floating, .. } => {
                        self.set_workspace_floating(window_store, workspace_id, floating)
                    }
                    _ => {
                        let floating = !self.workspaces[workspace_id].floating;
                        self.set_workspace_floating(window_store, workspace_id, floating)
                    }
                };
                if !changed {
                    return EventResponse::default();
                }

                let is_active_workspace =
                    self.workspaces.active_workspace(space) == Some(workspace_id);
                let raise_windows = if is_active_workspace {
                    self.workspaces.windows_in_active_workspace(window_store, space)
                } else {
                    Vec::new()
                };

                EventResponse {
                    changed: true,
                    layout_space: Some(space),
                    raise_windows,
                    focus_window: if is_active_workspace {
                        self.focused_window
                    } else {
                        None
                    },

                    ..EventResponse::default()
                }
            }
            _ => EventResponse::default(),
        }
    }

    pub fn workspaces(&self) -> &WorkspaceStore { &self.workspaces }

    pub fn workspaces_mut(&mut self) -> &mut WorkspaceStore { &mut self.workspaces }

    pub(crate) fn app_rules(&self) -> &AppRuleEngine { &self.app_rules }

    pub(crate) fn assign_window_with_app_info<'a>(
        &mut self,
        window_store: &mut WindowStore,
        window_id: WindowId,
        workspace_context: impl Into<crate::model::virtual_workspace::WorkspaceContext<'a>>,
        context: WindowRuleContext<'_>,
        reapply_workspace_rule: bool,
    ) -> Result<Option<AppRuleResult>, crate::model::virtual_workspace::WorkspaceError> {
        let mut decision = {
            let window = window_store.window(window_id).map(|window| &window.info);
            let context = WindowRuleContext {
                initial_size: window.map(|info| info.frame.size),
                window_title: context
                    .window_title
                    .or_else(|| window.map(|info| info.title.as_str())),
                ax_role: context
                    .ax_role
                    .or_else(|| window.and_then(|info| info.ax_role.as_deref())),
                ax_subrole: context
                    .ax_subrole
                    .or_else(|| window.and_then(|info| info.ax_subrole.as_deref())),
                ..context
            };
            self.app_rules.evaluate_observation(context, reapply_workspace_rule, || {
                window
                    .and_then(|info| info.sys_id)
                    .and_then(crate::sys::window_server::window_tags)
            })
        };
        if window_store.is_claimed(window_id) {
            if let Some(window) = window_store.window_mut(window_id) {
                window.manage_override = decision.as_ref().and_then(|rule| rule.manage);
            }
            return Ok(None);
        }
        let automatic = window_store.window(window_id).and_then(|w| w.automatic_float());
        let rule_says = decision.as_ref().and_then(|decision| decision.floating);
        let floating = rule_says.unwrap_or(automatic.is_some());
        if let Some(window) = window_store.window_mut(window_id) {
            window.rule_floats = rule_says;
        }
        let workspace_context = workspace_context.into();
        let space = workspace_context.space;
        let observation =
            window_store.window(window_id).filter(|_| self.is_restoring()).map(|window| {
                (
                    context.window_title.unwrap_or(&window.info.title).to_owned(),
                    window.frame_monotonic.size,
                )
            });
        let restored = observation.is_some_and(|(title, size)| {
            self.observe_window_for_persistence(
                window_store,
                space,
                window_id,
                Some(&title),
                size,
                context.app_bundle_id,
                Some(floating),
            )
        });
        // A persistence match is an explicit restoration of the user's previous
        // workspace. App rules still control admission and other effects, but
        // their default placement must not relocate the window during restore.
        if restored && let Some(decision) = &mut decision {
            decision.workspace = None;
        }
        if reapply_workspace_rule
            && decision.as_ref().is_some_and(|decision| decision.workspace.is_some())
        {
            self.forget_native_layout_for_window(window_store, window_id);
        }
        self.workspaces
            .apply_app_rule_decision(
                window_store,
                window_id,
                workspace_context,
                decision,
                floating,
                !reapply_workspace_rule,
            )
            .map(|result| match result {
                AppRuleResult::Managed(effects) => {
                    let natural_size = window_store
                        .window(window_id)
                        .filter(|_| rule_says.is_none() && floating)
                        .map(|window| window.info.frame.size);
                    Some(AppRuleResult::Managed(AppRuleEffects {
                        restored,
                        by_hand: self.floating.chosen_by_hand(window_id),
                        natural_size,
                        ..effects
                    }))
                }
                rejected => Some(rejected),
            })
    }

    pub fn ensure_active_workspace_info(
        &mut self,
        space: SpaceId,
    ) -> Option<(crate::model::VirtualWorkspaceId, String)> {
        if self.workspaces.active_workspace(space).is_none() {
            if let Some(id) = self.workspaces.workspace_id_at(space, Some(0)) {
                self.workspaces.set_active_workspace(space, id);
            }
        }
        self.active_workspace_id_and_name(space)
    }

    pub fn move_window_to_space(
        &mut self,
        window_store: &mut WindowStore,
        source_space: SpaceId,
        target_space: SpaceId,
        target_screen_size: CGSize,
        window_id: WindowId,
        focus: bool,
    ) -> EventResponse {
        let Some(source_workspace_id) =
            self.workspaces.workspace_for_window(window_store, source_space, window_id)
        else {
            return EventResponse::default();
        };

        let Some(target_workspace_id) = self.workspaces.active_workspace(target_space) else {
            debug!(
                ?window_id,
                ?target_space,
                "Window move ignored: destination has no workspace"
            );
            return EventResponse::default();
        };

        self.ensure_workspace_layouts(target_space, target_screen_size);
        if !self.relocate_window_to_workspace(
            window_store,
            source_workspace_id,
            (target_space, target_workspace_id),
            window_id,
            WindowRelocation::Workspace,
        ) {
            return EventResponse::default();
        }

        if !focus || !window_store.can_place_window(window_id) {
            return EventResponse {
                changed: true,
                ..EventResponse::default()
            };
        }
        self.record_focus(window_store, window_id);

        EventResponse {
            changed: true,
            raise_windows: vec![window_id],
            focus_window: Some(window_id),

            ..EventResponse::default()
        }
    }

    /// Transfer the workspace object; no window changes logical workspace identity.
    pub fn move_active_workspace_to_space(
        &mut self,
        window_store: &mut WindowStore,
        source_space: SpaceId,
        target_space: SpaceId,
        target_screen_size: CGSize,
    ) -> EventResponse {
        let Some(id) = self.workspaces.active_workspace(source_space) else {
            return EventResponse::default();
        };
        if self.workspaces.effective_mode() == crate::common::config::WorkspaceMode::PerDisplay {
            if source_space == target_space {
                return EventResponse::default();
            }
            let Some(index) = self.workspaces.active_workspace_idx(source_space) else {
                return EventResponse::default();
            };
            let Some(destination) =
                self.workspaces.workspace_id_at(target_space, Some(index as usize))
            else {
                return EventResponse::default();
            };
            let focus = self.preferred_focus_for_workspace(window_store, id, None);
            let members = window_store.workspace_windows(id);
            self.ensure_workspace_layouts(target_space, target_screen_size);
            let moved: Vec<_> = members
                .into_iter()
                .filter(|&window| {
                    self.relocate_window_to_workspace(
                        window_store,
                        id,
                        (target_space, destination),
                        window,
                        WindowRelocation::Workspace,
                    )
                })
                .collect();
            let changed = self.workspaces.active_workspace(target_space) != Some(destination);
            self.workspaces.set_active_workspace(target_space, destination);
            return EventResponse {
                changed: changed || !moved.is_empty(),
                workspace_space: Some(target_space),
                focus_window: focus
                    .filter(|window| moved.contains(window))
                    .or_else(|| moved.first().copied()),
                transferred_windows: moved.clone(),
                raise_windows: moved,
                ..EventResponse::default()
            };
        }
        let display = self.space_display_map.get(&target_space).cloned().flatten();
        self.transfer_workspace(
            window_store,
            id,
            target_space,
            target_screen_size,
            display.as_deref(),
            crate::model::virtual_workspace::WorkspaceTransferReason::Explicit,
        )
    }

    pub(crate) fn transfer_workspace(
        &mut self,
        windows: &mut WindowStore,
        id: VirtualWorkspaceId,
        target: SpaceId,
        size: CGSize,
        display: Option<&str>,
        reason: crate::model::virtual_workspace::WorkspaceTransferReason,
    ) -> EventResponse {
        let source = self.workspaces[id].space;
        let source_size = self.workspaces[id].layout_state.active_size();
        let members = windows.workspace_windows(id);
        let focus = self.preferred_focus_for_workspace(windows, id, None);
        if !self.workspaces.transfer_workspace(id, target, display, reason) {
            return EventResponse::default();
        }
        self.native_layouts.remove(&id);
        if reason == crate::model::virtual_workspace::WorkspaceTransferReason::Explicit
            && let Some(source_size) = source_size
        {
            self.ensure_workspace_layouts(source, source_size);
        }
        if reason == crate::model::virtual_workspace::WorkspaceTransferReason::Explicit {
            let display = self.display_uuid_for_space(source).map(str::to_owned);
            self.update_space_display(source, display.as_deref());
        }
        self.sync_scrolling_widths_for_space(target);
        self.workspaces[id].ensure_layout_for_size(size);
        for &window in &members {
            self.evicted.remove(&window);
            if source != target {
                self.floating.clear_placed_half(window);
            }
        }

        EventResponse {
            changed: true,
            workspace_space: Some(target),
            raise_windows: members.clone(),
            transferred_windows: if source == target {
                Vec::new()
            } else {
                members
            },
            focus_window: focus,
            ..EventResponse::default()
        }
    }

    fn ensure_workspace_layouts(&mut self, space: SpaceId, screen_size: CGSize) {
        self.workspaces.ensure_layouts_for_size(space, screen_size);
        self.sync_scrolling_widths_for_space(space);
    }

    pub(crate) fn relocate_window_to_active_workspace(
        &mut self,
        windows: &mut WindowStore,
        window: WindowId,
        space: SpaceId,
    ) -> Option<SpaceId> {
        if !windows.can_move_assigned_window(window) {
            return None;
        }
        let source = windows.workspace_for_window(window)?;
        let source_space = self.workspaces.workspace_space(source)?;
        let destination = self.workspaces.active_workspace(space)?;
        (source != destination
            && self.relocate_window_to_workspace(
                windows,
                source,
                (space, destination),
                window,
                WindowRelocation::Workspace,
            ))
        .then_some(source_space)
    }

    fn relocate_window_to_workspace(
        &mut self,
        windows: &mut WindowStore,
        source: VirtualWorkspaceId,
        (space, destination): (SpaceId, VirtualWorkspaceId),
        window: WindowId,
        policy: WindowRelocation,
    ) -> bool {
        let Some(source_workspace) = self.workspaces.workspaces.get(source) else {
            return false;
        };
        let Some(target_workspace) = self.workspaces.workspaces.get(destination) else {
            return false;
        };
        let observed = matches!(policy, WindowRelocation::Observed);
        let suspended = windows.is_temporarily_unavailable(window)
            || (matches!(policy, WindowRelocation::Workspace) && !windows.can_place_window(window));
        let owner = windows.workspace_for_window(window);
        // App rules can commit assignment before observation applies the layout change.
        if target_workspace.space != space
            || owner.is_some_and(|owner| owner != source && !(observed && owner == destination))
        {
            return false;
        }

        let source_floating_layout = source_workspace.floating;
        let target_floating_layout = target_workspace.floating;
        let directional = match policy {
            WindowRelocation::Directional(direction) => Some(direction),
            _ => None,
        };
        let preserve_floating = observed || matches!(policy, WindowRelocation::Drop(_));
        // A window that floated only for a workspace's flag does not carry it to another.
        let was_floating = if preserve_floating {
            self.is_window_floating(window)
        } else {
            self.floating.is_floating(window)
                && (directional.is_some()
                    || self.floating.has_own_reason(window)
                    || !(source_floating_layout || target_floating_layout))
        };
        let target_layout = self.workspaces.active_layout(space, destination);
        if (directional.is_some() && target_layout.is_none())
            || (owner != Some(destination)
                && !self.workspaces.assign_window_to_workspace(windows, space, window, destination))
        {
            return false;
        }

        self.forget_native_layout_for_window_id(window);
        self.native_layouts.remove(&source);
        self.native_layouts.remove(&destination);
        self.floating.attach(window);
        self.floating.clear_placed_half(window);
        if self.workspaces[source].layout_system.window_participates(window)
            && self.active_workspace_contains_window(self.workspaces[source].space, source, window)
        {
            self.retile_workspaces.insert(source);
        }
        self.workspaces[source].layout_system.update(WindowChange::Remove(window));
        // A floating workspace floats whatever arrives, also by a directional move. Elsewhere a
        // window floats on only for its own reasons.
        let own_reasons = self.floating.has_own_reason(window);
        let project_as_floating = target_floating_layout || (was_floating && own_reasons);
        // A window that floated only for its workspace's flag tiles when it leaves it.
        let leaves_flag = source_floating_layout && !target_floating_layout;
        if directional.is_none() || project_as_floating || leaves_flag {
            if project_as_floating {
                if target_floating_layout {
                    let shown = self.workspaces.active_workspace(space) == Some(destination);
                    self.floating.add_floating_for_flag(window, shown);
                } else {
                    self.floating.add_floating(window);
                }
                if observed && !target_floating_layout {
                    if self.active_workspace_contains_window(space, destination, window) {
                        self.retile_workspaces.insert(destination);
                    }
                    self.workspaces[destination].layout_system.update(WindowChange::Remove(window));
                }
            } else {
                self.floating.remove_floating(window);
            }
            if was_floating {
                self.floating_positions.remove_window(window);
                if self.floating.is_floating(window) && !target_floating_layout {
                    self.floating.set_last_focus(Some(window));
                }
            }
        }

        // A floating workspace holds what arrives in its layout, as tiles are held.
        if !project_as_floating || target_floating_layout {
            if !suspended && target_layout.is_some() {
                self.retile_workspaces.insert(destination);
            }
            if (!was_floating || directional.is_some())
                && matches!(
                    self.workspaces[destination].layout_system,
                    LayoutSystemKind::Scrolling(_)
                )
                && self.layout_settings.scrolling.preserve_window_sizes
                && target_layout.is_some()
            {
                self.preserve_scrolling_window_width(windows, window);
            }
            if let WindowRelocation::Drop(Some(edited)) = policy {
                self.workspaces[destination].layout_system = edited;
            } else if let Some(layout) = target_layout {
                // A window moved onto a floating workspace goes after its selection and is
                // selected, so windows moved there in a row keep their order.
                let system = &mut self.workspaces[destination].layout_system;
                self.window_layout_constraints.add_window(system, layout, window, directional);
                if target_floating_layout {
                    let _ = system.focus(layout, Focus::Select(window)).handled;
                }
            }
        }

        if suspended {
            self.suspend_window(windows, window);
        } else if observed {
            self.workspaces[destination]
                .layout_system
                .set_window_participation(window, true);
        }
        if self.focused_window == Some(window) {
            if directional.is_none() {
                self.focused_window = None;
            } else {
                // A directional move carries focus along: the new workspace returns to it.
                self.record_focus(windows, window);
            }
        }
        self.settle_floating_focus(windows);
        true
    }

    pub fn workspace_name(
        &self,
        space: SpaceId,
        workspace_id: crate::model::VirtualWorkspaceId,
    ) -> Option<String> {
        self.workspaces.workspace_info(space, workspace_id).map(|ws| ws.name.clone())
    }

    pub fn is_window_floating(&self, window_id: WindowId) -> bool {
        self.floating.is_floating(window_id)
    }

    /// Whether the active workspace on `space` floats every window.
    pub fn active_workspace_floating_at(&self, space: SpaceId) -> bool {
        self.workspaces
            .active_workspace(space)
            .is_some_and(|id| self.workspaces[id].floating)
    }

    fn effective_gaps_for_space(&self, space: SpaceId) -> GapSettings {
        self.layout_settings
            .gaps
            .effective_for_display(self.display_uuid_for_space(space))
    }

    fn floating_command_target(
        &self,
        window_store: &WindowStore,
        space: SpaceId,
        workspace_id: VirtualWorkspaceId,
        layout: LayoutId,
    ) -> Option<WindowId> {
        if let Some(wid) = self.focused_window
            && window_store.workspace_for_window(wid) == Some(workspace_id)
            && !window_store.is_temporarily_unavailable(wid)
        {
            return self.floating.is_floating(wid).then_some(wid);
        }
        if !self.workspaces[workspace_id].floating {
            return None;
        }
        let selected = self.workspaces[workspace_id].layout_system.selected_window(layout);
        self.filter_active_workspace_window(window_store, space, selected)
            .or_else(|| {
                self.active_floating_windows_in_workspace(window_store, space).first().copied()
            })
            .filter(|&wid| self.floating.is_floating(wid))
    }

    fn toggle_floating_fullscreen(
        &mut self,
        window_store: &WindowStore,
        space: Option<SpaceId>,
        wid: WindowId,
        target: FloatingFullscreenKind,
    ) -> EventResponse {
        if window_store.is_temporarily_unavailable(wid) {
            return EventResponse::default();
        }
        let ws = window_store
            .workspace_for_window(wid)
            .or_else(|| space.and_then(|s| self.workspaces.active_workspace(s)));
        let layout_space = ws.map(|id| self.workspaces[id].space).or(space);
        if self.floating.fullscreen_kind(wid) == Some(target) {
            self.floating.set_fullscreen(wid, None);
        } else {
            // Only save the pre-fullscreen frame when switching from a non-fullscreen state,
            // and _not_ when switching between fullscreen kinds.
            if self.floating.fullscreen_kind(wid).is_none()
                && let (Some(ws), Some(frame)) =
                    (ws, window_store.window(wid).map(|w| w.frame_monotonic))
            {
                self.floating_positions.store(ws, wid, frame);
            }
            self.floating.set_fullscreen(wid, Some(target));
        }
        EventResponse {
            changed: true,
            layout_space,
            raise_windows: vec![wid],
            focus_window: Some(wid),
            ..EventResponse::default()
        }
    }

    fn move_floating_window(
        &mut self,
        window_store: &mut WindowStore,
        (space, workspace_id): (SpaceId, VirtualWorkspaceId),
        visible_space_frames: &HashMap<SpaceId, CGRect>,
        adjacent: Option<(SpaceId, VirtualWorkspaceId)>,
        wid: WindowId,
        direction: Direction,
    ) -> EventResponse {
        let side = match direction {
            Direction::Left => Some(HalfSide::Left),
            Direction::Right => Some(HalfSide::Right),
            Direction::Up | Direction::Down => None,
        };
        if let Some(side) = side
            && let Some(&screen) = visible_space_frames.get(&space)
        {
            let gaps = self.effective_gaps_for_space(space);
            let usable = compute_tiling_area(screen, &gaps);
            let target_half = half_frame(usable, gaps.inner.horizontal, side);
            let current_frame = window_store
                .window(wid)
                .map(|w| w.frame_monotonic)
                .or_else(|| self.floating_positions.get(workspace_id, wid));
            let already_fills = self.floating.fullscreen_kind(wid).is_none()
                && (current_frame.is_some_and(|frame| frame_fills_half(frame, target_half))
                    || self.floating.placed_half(wid).is_some_and(|(s, placed)| {
                        s == space && frame_fills_half(placed, target_half)
                    }));
            if !already_fills {
                window_store.clear_floating_display_geometry(wid);
                self.floating.set_fullscreen(wid, None);
                self.floating_positions.store(workspace_id, wid, target_half);
                self.floating.set_placed_half(wid, space, target_half);
                return EventResponse {
                    changed: true,
                    layout_space: Some(space),
                    raise_windows: vec![wid],
                    focus_window: Some(wid),
                    ..EventResponse::default()
                };
            }
        }

        let Some((dest_space, dest_workspace)) = adjacent else {
            return EventResponse::default();
        };
        if !self.relocate_window_to_workspace(
            window_store,
            workspace_id,
            (dest_space, dest_workspace),
            wid,
            WindowRelocation::Directional(direction),
        ) {
            return EventResponse::default();
        }
        if let Some(side) = side {
            self.floating.set_fullscreen(wid, None);
            if self.floating.is_floating(wid)
                && let Some(&dest_screen) = visible_space_frames.get(&dest_space)
            {
                window_store.clear_floating_display_geometry(wid);
                let dest_gaps = self.effective_gaps_for_space(dest_space);
                let dest_usable = compute_tiling_area(dest_screen, &dest_gaps);
                let dest_side = side.opposite();
                let dest_half = half_frame(dest_usable, dest_gaps.inner.horizontal, dest_side);
                self.floating_positions.store(dest_workspace, wid, dest_half);
                self.floating.set_placed_half(wid, dest_space, dest_half);
            }
        }
        EventResponse {
            changed: true,
            layout_space: Some(space),
            transferred_windows: vec![wid],
            focus_window: Some(wid),
            ..EventResponse::default()
        }
    }

    fn resize_floating_window(
        &mut self,
        window_store: &mut WindowStore,
        (space, workspace_id): (SpaceId, VirtualWorkspaceId),
        visible_space_frames: &HashMap<SpaceId, CGRect>,
        wid: WindowId,
        grow: bool,
    ) -> EventResponse {
        let Some(&screen) = visible_space_frames.get(&space) else {
            return EventResponse::default();
        };
        let gaps = self.effective_gaps_for_space(space);
        let usable = compute_tiling_area(screen, &gaps);
        let current_frame = match self.floating.fullscreen_kind(wid) {
            Some(FloatingFullscreenKind::Full) => screen,
            Some(FloatingFullscreenKind::WithinGaps) => usable,
            None => self
                .floating_positions
                .get(workspace_id, wid)
                .or_else(|| window_store.window(wid).map(|w| w.frame_monotonic))
                .unwrap_or(usable),
        };
        let Some(next_frame) = resize_floating_frame(current_frame, usable, grow) else {
            return EventResponse::default();
        };
        window_store.clear_floating_display_geometry(wid);
        self.floating.set_fullscreen(wid, None);
        self.floating.clear_placed_half(wid);
        self.floating_positions.store(workspace_id, wid, next_frame);
        EventResponse {
            changed: true,
            layout_space: Some(space),
            raise_windows: vec![wid],
            focus_window: Some(wid),
            ..EventResponse::default()
        }
    }

    pub fn toggle_fullscreen_within_gaps_for_window(
        &mut self,
        window_store: &WindowStore,
        space: SpaceId,
        window: WindowId,
    ) -> EventResponse {
        if window_store.is_temporarily_unavailable(window) {
            return EventResponse::default();
        }
        let Some(workspace_id) = self.workspaces.active_workspace(space) else {
            return EventResponse::default();
        };
        if window_store.workspace_for_window(window) != Some(workspace_id) {
            return EventResponse::default();
        }
        if self.floating.is_floating(window) {
            return self.toggle_floating_fullscreen(
                window_store,
                Some(space),
                window,
                FloatingFullscreenKind::WithinGaps,
            );
        }
        let Some(layout) = self.workspaces.active_layout(space, workspace_id) else {
            return EventResponse::default();
        };
        if !self.workspaces[workspace_id].layout_system.contains_window(layout, window) {
            return EventResponse::default();
        }
        self.forget_native_layout_for_workspace(workspace_id);
        let _ = self.workspaces[workspace_id].layout_system.focus(layout, Focus::Select(window));
        if self.workspaces[workspace_id].layout_system.selected_window(layout) != Some(window) {
            return EventResponse::default();
        }
        let windows = self.workspaces[workspace_id]
            .layout_system
            .edit(layout, LayoutEdit::Fullscreen { within_gaps: true })
            .into_windows();
        let mut response = Self::response_for_raised_windows(windows);
        response.changed = true;
        response.layout_space = Some(space);
        response.focus_window = Some(window);
        response
    }

    pub(crate) fn has_placed_half_frame(
        &self,
        window: WindowId,
        space: SpaceId,
        frame: CGRect,
    ) -> bool {
        self.floating
            .placed_half(window)
            .is_some_and(|(s, placed)| s == space && frame_fills_half(frame, placed))
    }

    /// Requested geometry is presentation intent, never native membership evidence.
    pub(crate) fn prepare_window_placement(
        &mut self,
        windows: &mut WindowStore,
        window: WindowId,
        frame: CGRect,
    ) {
        if let Some(state) = windows.window_mut(window) {
            state.frame_monotonic = frame;
        }
        if self.is_window_floating(window)
            && let Some(assignment) = windows.workspace_for_window(window)
        {
            self.floating_positions.store(assignment, window, frame);
        }
    }

    pub fn store_floating_position(
        &mut self,
        workspace: VirtualWorkspaceId,
        window: WindowId,
        frame: CGRect,
    ) {
        self.floating.clear_placed_half(window);
        self.floating_positions.store(workspace, window, frame);
    }

    pub fn get_floating_position(
        &self,
        workspace: VirtualWorkspaceId,
        window: WindowId,
    ) -> Option<CGRect> {
        self.floating_positions.get(workspace, window)
    }

    pub fn workspace_floating_positions(
        &self,
        workspace: VirtualWorkspaceId,
    ) -> Vec<(WindowId, CGRect)> {
        self.floating_positions.workspace_positions(workspace)
    }

    pub fn remove_floating_position(&mut self, window: WindowId) {
        self.floating_positions.remove_window(window);
    }

    /// A window's size constraints live as long as the window, so only its retirement drops
    /// them. Leaving a layout doesn't: a move between Spaces arrives as a layout removal.
    pub(crate) fn retire_window(&mut self, wid: WindowId) {
        self.window_layout_constraints.remove(&wid);
    }

    #[cfg(test)]
    pub(crate) fn has_window_constraints(&self, wid: WindowId) -> bool {
        self.window_layout_constraints.windows.contains_key(&wid)
    }

    pub(crate) fn transfer_persistent_window_identity(&mut self, from: WindowId, to: WindowId) {
        if from == to {
            return;
        }

        // A live window holds `to` from now on, so a saved window still waiting under that id
        // is not this one and can no longer be restored by it.
        self.forget_persisted_window(to);
        self.evicted.remove(&to);
        if let Some(eviction) = self.evicted.remove(&from) {
            self.evicted.insert(to, eviction);
        }
        for (system, _) in self.native_layouts.values_mut() {
            system.update(WindowChange::Remove(to));
            system.update(WindowChange::Replace(from, to));
        }
        // A live `to` identity can already be provisionally present when a saved `from` identity
        // is matched. Remove that projection before replacement; LayoutSystem::replace_window is
        // not required to deduplicate and otherwise the same window can survive in two workspaces.
        self.remove_window_from_all_tiling_trees(to);
        for (_, workspace) in self.workspaces.workspaces.iter_mut() {
            workspace.layout_system.update(WindowChange::Replace(from, to));
        }
        self.workspaces.transfer_window_identity(from, to);
        self.floating_positions.transfer_window_identity(from, to);
        self.floating.transfer_window_identity(from, to);
        if let Some(constraints) = self.window_layout_constraints.remove(&from) {
            self.window_layout_constraints.insert(to, constraints);
        }
        if self.focused_window == Some(from) {
            self.focused_window = Some(to);
        }
    }

    /// Keeps the frames of a workspace's floating windows before it is switched away from. A
    /// floating workspace keeps only the windows it shows:
    /// a minimised or hidden window's frame (a fullscreen one's, the screen) is not its own.
    pub fn store_floating_window_positions(
        &mut self,
        window_store: &WindowStore,
        space: SpaceId,
        floating_positions: &[(WindowId, CGRect)],
    ) {
        if let Some(workspace) = self.workspaces.active_workspace(space) {
            for &(window, frame) in floating_positions {
                if self.workspaces[workspace].floating
                    && !self.floating_shown(window_store, space, window)
                {
                    continue;
                }
                self.floating_positions.store(workspace, window, frame);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGSize};

    use super::*;
    use crate::common::collections::HashMap;
    use crate::common::config::{
        LayoutMode, LayoutSettings, VirtualWorkspaceSettings, WorkspaceSelector,
    };
    use crate::layout_engine::systems::WindowQuery;

    #[test]
    fn bsp_admissions_advance_insertion_while_native_focus_stays_put() {
        assert_bsp_admission_frames(CGSize::new(1920.0, 1080.0), CGSize::new(960.0, 1080.0));
        assert_bsp_admission_frames(CGSize::new(1080.0, 1920.0), CGSize::new(1080.0, 960.0));
    }

    fn assert_bsp_admission_frames(size: CGSize, first_tile: CGSize) {
        let settings = LayoutSettings::default();
        let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
        let mut store = WindowStore::default();
        let space = SpaceId::new(91);
        let screen = CGRect::new(CGPoint::ZERO, size);
        let gaps = &settings.gaps;
        let _ = engine.handle_event(&mut store, LayoutEvent::SpaceExposed(space, size));
        let owner = engine.workspaces.active_workspace(space).unwrap();
        let focused = WindowId::new(1, 1);
        for index in 1..=4 {
            let window = WindowId::new(1, index);
            store.insert_window(window, live_window(size));
            assert!(engine.workspaces.assign_window_to_workspace(&mut store, space, window, owner));
            let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, window));
            // The OS keeps reporting the first window while the new ones appear.
            let _ = engine.handle_event(&mut store, LayoutEvent::WindowFocused(space, focused));
            if index > 1 {
                let frame = engine
                    .calculate_layout(space, screen, gaps, Default::default())
                    .into_iter()
                    .find(|(wid, _)| *wid == focused)
                    .unwrap()
                    .1;
                assert_eq!(frame, CGRect::new(CGPoint::ZERO, first_tile));
            }
        }
        assert_eq!(engine.focused_window(), Some(focused));
    }

    #[test]
    fn simultaneous_suspensions_keep_workspace_owners_through_inactive_returns_and_mode_changes() {
        for mode in [
            LayoutMode::Bsp,
            LayoutMode::MasterStack,
            LayoutMode::Scrolling,
        ] {
            let mut settings = LayoutSettings::default();
            settings.mode = mode;
            let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
            let mut store = WindowStore::default();
            let space = SpaceId::new(91);
            let _ = engine.handle_event(
                &mut store,
                LayoutEvent::SpaceExposed(space, CGSize::new(1200.0, 800.0)),
            );
            let owner = engine.workspaces.active_workspace(space).unwrap();
            let other = engine.workspaces.list_workspaces(space)[1].0;
            let windows = [WindowId::new(1, 1), WindowId::new(2, 1)];
            for &window in &windows {
                store.insert_window(window, live_window(CGSize::new(500.0, 500.0)));
                assert!(
                    engine.workspaces.assign_window_to_workspace(&mut store, space, window, owner)
                );
                let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, window));
            }
            assert!(engine.relocate_window_to_workspace(
                &mut store,
                owner,
                (space, other),
                windows[1],
                WindowRelocation::Observed
            ));
            for &window in &windows {
                store.invalidate_ax_identity(window);
                let _ = engine.handle_event(&mut store, LayoutEvent::WindowSuspended(window));
            }
            let _ = engine.handle_event(&mut store, LayoutEvent::WindowFocused(space, windows[0]));
            assert_eq!(
                engine.focused_window(),
                None,
                "stale focus must not reactivate a suspended member"
            );
            assert!(
                engine.native_layouts.is_empty(),
                "suspension never snapshots topology"
            );
            engine.workspaces.set_active_workspace(space, other);
            store.validate_ax_identity(windows[0]);
            let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, windows[0]));
            assert_eq!(engine.workspaces.active_workspace(space), Some(other));
            assert_eq!(store.workspace_for_window(windows[0]), Some(owner));
            assert!(
                engine.workspaces[owner].layout_system.window_participates(windows[0]),
                "a confirmed AX return restores its slot without selecting its workspace"
            );
            assert!(!engine.workspaces[other].layout_system.window_participates(windows[1]));
            let next_mode = if mode == LayoutMode::Bsp {
                LayoutMode::MasterStack
            } else {
                LayoutMode::Bsp
            };
            engine.switch_workspace_layout_mode(&store, space, other, next_mode);
            assert!(!engine.workspaces[other].layout_system.window_participates(windows[1]));
            store.validate_ax_identity(windows[1]);
            let _ = engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, windows[1]));
            assert_eq!(store.workspace_for_window(windows[1]), Some(other));
            store.remove_window(windows[0]);
            let _ = engine.handle_event(&mut store, LayoutEvent::WindowRemoved(windows[0]));
            assert!(
                engine.workspaces[owner]
                    .layout_system
                    .windows(
                        engine.workspaces[owner].active_layout().unwrap(),
                        WindowQuery::All
                    )
                    .is_empty()
            );
            let _ = engine.handle_event(&mut store, LayoutEvent::AppClosed(windows[1].pid));
            assert!(
                engine.workspaces[other]
                    .layout_system
                    .windows(
                        engine.workspaces[other].active_layout().unwrap(),
                        WindowQuery::All
                    )
                    .is_empty()
            );
        }
    }

    fn test_engine() -> LayoutEngine {
        LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default())
    }

    fn live_window(size: CGSize) -> crate::model::reactor::WindowState {
        let frame = CGRect::new(CGPoint::ZERO, size);
        let mut state: crate::model::reactor::WindowState =
            crate::actor::reactor::testing::make_window_info(frame, None, "Window", None).into();
        state.is_manageable = true;
        state
    }

    pub(super) fn window_layout_info(
        window_id: WindowId,
        current_size: CGSize,
    ) -> WindowLayoutInfo {
        WindowLayoutInfo {
            window_id,
            title: None,
            ax_role: None,
            ax_subrole: None,
            is_resizable: true,
            current_size,
            min_size: None,
            max_size: None,
        }
    }

    fn test_display_frame(center: CGPoint) -> CGRect {
        CGRect::new(
            CGPoint::new(center.x - 500.0, center.y - 500.0),
            CGSize::new(1000.0, 1000.0),
        )
    }

    #[test]
    fn move_node_crosses_display_edge_and_enters_at_near_edge() {
        use crate::layout_engine::WindowDropAction;
        let size = CGSize::new(1000.0, 1000.0);
        let w = |idx| WindowId::new(1, idx);
        for mode in [
            LayoutMode::Bsp,
            LayoutMode::MasterStack,
            LayoutMode::Scrolling,
        ] {
            for direction in [
                Direction::Left,
                Direction::Right,
                Direction::Up,
                Direction::Down,
            ] {
                for stacked in [false, true] {
                    // Master stack moves a stacked window into its stack area first.
                    if stacked && mode != LayoutMode::Bsp {
                        continue;
                    }
                    let settings = LayoutSettings {
                        mode,
                        ..LayoutSettings::default()
                    };
                    let mut engine =
                        LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
                    let mut store = WindowStore::default();
                    let (source, target) = (SpaceId::new(1), SpaceId::new(2));
                    // A lone tile, or a stack of two, has no neighbour on its display.
                    let on_source = if stacked { vec![1, 2] } else { vec![2] };
                    for (space, ids) in [(source, on_source), (target, vec![3, 4, 5])] {
                        for &idx in &ids {
                            store.insert_window(w(idx), live_window(size));
                        }
                        let _ =
                            engine.handle_event(&mut store, LayoutEvent::SpaceExposed(space, size));
                        let _ = engine.handle_event(
                            &mut store,
                            LayoutEvent::windows_observed(
                                space,
                                1,
                                ids.iter().map(|&idx| window_layout_info(w(idx), size)).collect(),
                                None,
                            ),
                        );
                        let (ws, layout) =
                            engine.workspaces.active_layout_for_space(space).unwrap();
                        let system = &mut engine.workspaces[ws].layout_system;
                        if stacked && space == source {
                            assert!(
                                system
                                    .edit(layout, LayoutEdit::Drop {
                                        source: w(1),
                                        target: w(2),
                                        action: WindowDropAction::Stack,
                                    })
                                    .changed()
                            );
                        }
                        // Select the far side on the destination, so selection-based insertion is wrong.
                        let selected = if space == source { w(2) } else { w(5) };
                        system.focus(layout, Focus::Select(selected)).handled;
                    }
                    let _ =
                        engine.handle_event(&mut store, LayoutEvent::WindowFocused(source, w(2)));
                    let offset = match direction {
                        Direction::Left => CGPoint::new(-1000.0, 0.0),
                        Direction::Right => CGPoint::new(1000.0, 0.0),
                        Direction::Up => CGPoint::new(0.0, -1000.0),
                        Direction::Down => CGPoint::new(0.0, 1000.0),
                    };
                    let centers = HashMap::from_iter([
                        (source, test_display_frame(CGPoint::new(0.0, 0.0))),
                        (target, test_display_frame(offset)),
                    ]);
                    let response = engine.handle_command(
                        &mut store,
                        Some(source),
                        &[source, target],
                        &centers,
                        LayoutCommand::MoveNode(direction),
                    );
                    let case = format!("{mode:?} {direction:?}, stacked={stacked}");
                    assert!(response.transferred_windows.contains(&w(2)), "{case}");
                    let (source_ws, source_layout) =
                        engine.workspaces.active_layout_for_space(source).unwrap();
                    let (target_ws, target_layout) =
                        engine.workspaces.active_layout_for_space(target).unwrap();
                    assert!(
                        !engine.workspaces[source_ws]
                            .layout_system
                            .contains_window(source_layout, w(2)),
                        "{case}"
                    );
                    assert!(
                        engine.workspaces[target_ws]
                            .layout_system
                            .contains_window(target_layout, w(2)),
                        "{case}"
                    );
                    // Only bsp places an arriving window by the side it came from.
                    if mode != LayoutMode::Bsp {
                        continue;
                    }
                    let gaps = engine.layout_settings.gaps.clone();
                    let frames: HashMap<_, _> = engine
                        .calculate_layout(
                            target,
                            CGRect::new(CGPoint::new(0.0, 0.0), size),
                            &gaps,
                            Default::default(),
                        )
                        .into_iter()
                        .collect();
                    for other in [3, 4, 5].map(w) {
                        let (a, b) = (frames[&w(2)], frames[&other]);
                        assert!(
                            match direction {
                                Direction::Right => a.max().x <= b.min().x,
                                Direction::Left => a.min().x >= b.max().x,
                                Direction::Down => a.max().y <= b.min().y,
                                Direction::Up => a.min().y >= b.max().y,
                            },
                            "{case}: {a:?} vs {b:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn observing_one_window_cannot_rewrite_sibling_topology() {
        let mut window_store = WindowStore::default();
        let mut engine = test_engine();
        let space = SpaceId::new(94);
        let screen = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1000.0, 1000.0));
        let pid: pid_t = 5153;
        let w1 = WindowId::new(pid, 1);
        let w2 = WindowId::new(pid, 2);
        let size = CGSize::new(500.0, 500.0);
        for window in [w1, w2] {
            window_store.insert_window(window, live_window(size));
        }
        let info = |wid| window_layout_info(wid, size);

        let _ =
            engine.handle_event(&mut window_store, LayoutEvent::SpaceExposed(space, screen.size));
        let _ = engine.handle_event(
            &mut window_store,
            LayoutEvent::windows_observed(space, pid, vec![info(w1), info(w2)], None),
        );
        let _ = engine.handle_event(&mut window_store, LayoutEvent::WindowFocused(space, w1));
        let _ = engine.handle_command(
            &mut window_store,
            Some(space),
            &[space],
            &HashMap::default(),
            LayoutCommand::ResizeWindowBy { amount: 0.2 },
        );

        let gaps = engine.layout_settings.gaps.clone();
        let before = engine.calculate_layout(space, screen, &gaps, Default::default());

        // A partial AX inventory observes w1 but says nothing about w2.
        let _ = engine.handle_event(
            &mut window_store,
            LayoutEvent::windows_observed(space, pid, vec![info(w1)], None),
        );

        assert_eq!(
            engine.calculate_layout(space, screen, &gaps, Default::default()),
            before,
            "partial discovery must not remove an assigned window or reset its split"
        );
    }

    #[test]
    fn drag_preview_matches_committed_geometry_with_asymmetric_constraints() {
        use crate::layout_engine::{WindowDropAction, WindowDropRequest};

        for mode in [
            LayoutMode::Bsp,
            LayoutMode::MasterStack,
            LayoutMode::Scrolling,
        ] {
            for action in [
                WindowDropAction::Swap,
                WindowDropAction::Insert(Direction::Down),
            ] {
                let settings = LayoutSettings {
                    mode,
                    ..LayoutSettings::default()
                };
                let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
                let mut store = WindowStore::default();
                let space = SpaceId::new(96);
                let screen = CGRect::new(CGPoint::ZERO, CGSize::new(1200.0, 800.0));
                let gaps = settings.gaps.effective_for_display(None);
                let line = crate::common::config::StackLineSettings::default();
                let source = WindowId::new(1, 1);
                let target = WindowId::new(1, 2);
                let _ =
                    engine.handle_event(&mut store, LayoutEvent::SpaceExposed(space, screen.size));
                let owner = engine.workspaces.active_workspace(space).unwrap();
                for window in [source, target, WindowId::new(1, 3)] {
                    store.insert_window(window, live_window(screen.size));
                    assert!(
                        engine
                            .workspaces
                            .assign_window_to_workspace(&mut store, space, window, owner)
                    );
                    let _ =
                        engine.handle_event(&mut store, LayoutEvent::WindowAdded(space, window));
                }
                engine.window_layout_constraints.insert(source, WindowLayoutConstraints {
                    is_resizable: true,
                    max_width: 180.0,
                    ..Default::default()
                });
                let before = engine.calculate_layout(space, screen, &gaps, line.reserve());
                let preview = engine
                    .drop_preview_frame(space, source, target, action, screen, None, &line)
                    .unwrap_or_else(|| panic!("missing {mode:?} {action:?} preview"));

                assert_eq!(
                    engine.calculate_layout(space, screen, &gaps, line.reserve()),
                    before
                );
                assert!(engine.apply_window_drop(WindowDropRequest {
                    source,
                    target,
                    space,
                    action
                }));
                let after = engine.calculate_layout(space, screen, &gaps, line.reserve());
                assert_eq!(
                    after.iter().find(|(window, _)| *window == source).unwrap().1,
                    preview.frame,
                    "{mode:?} {action:?}"
                );
            }
        }
    }

    fn overview_fixture() -> (LayoutEngine, WindowStore, crate::actor::reactor::OverviewDrop) {
        let mut engine = test_engine();
        let mut store = WindowStore::default();
        let space = SpaceId::new(95);
        let _ = engine.handle_event(
            &mut store,
            LayoutEvent::SpaceExposed(space, CGSize::new(1000.0, 800.0)),
        );
        let window = WindowId::new(6001, 1);
        store.insert_window(window, live_window(CGSize::new(500.0, 500.0)));
        let _ = engine.handle_event(
            &mut store,
            LayoutEvent::windows_observed(
                space,
                window.pid,
                vec![window_layout_info(window, CGSize::new(500.0, 500.0))],
                None,
            ),
        );
        let workspaces = engine.workspaces.list_workspaces(space);
        let drop = crate::actor::reactor::OverviewDrop {
            window,
            workspace: workspaces[1].0,
            target: None,
            frame: None,
        };
        (engine, store, drop)
    }

    #[test]
    fn overview_drop_moves_membership_once_without_switching_workspace() {
        let (mut engine, mut store, drop) = overview_fixture();
        let active = engine.workspaces().active_workspace(SpaceId::new(95));
        assert!(engine.relocate_window_with_drop(&mut store, &drop));
        assert_eq!(engine.workspaces().active_workspace(SpaceId::new(95)), active);
        let destination = engine
            .workspaces()
            .workspace_for_window(&store, SpaceId::new(95), drop.window)
            .unwrap();
        assert_eq!(destination, drop.workspace);
        let layout = engine.workspaces.active_layout(SpaceId::new(95), destination).unwrap();
        assert_eq!(
            engine.workspaces[destination].layout_system.selected_window(layout),
            Some(drop.window)
        );
        assert!(
            !engine.relocate_window_with_drop(&mut store, &drop),
            "stale source rejects duplicate mouse-up"
        );
    }

    #[test]
    fn window_added_projects_only_admitted_windows_with_canonical_ownership() {
        let mut engine = test_engine();
        let mut store = WindowStore::default();
        let space = SpaceId::new(95);
        let screen = test_display_frame(CGPoint::new(500., 500.));
        let window = WindowId::new(1, 1);
        store.insert_window(window, live_window(screen.size));
        let _ = engine.handle_event(&mut store, LayoutEvent::SpaceExposed(space, screen.size));

        assert!(
            !engine
                .handle_event(&mut store, LayoutEvent::WindowAdded(space, window))
                .response
                .changed
        );
        assert!(store.workspace_for_window(window).is_none());

        let workspace = engine.workspaces.active_workspace(space).unwrap();
        assert!(
            engine
                .workspaces
                .assign_window_to_workspace(&mut store, space, window, workspace)
        );
        store.window_mut(window).unwrap().manage_override = Some(false);
        assert!(
            !engine
                .handle_event(&mut store, LayoutEvent::WindowAdded(space, window))
                .response
                .changed
        );
        store.window_mut(window).unwrap().manage_override = None;
        assert!(
            engine
                .handle_event(&mut store, LayoutEvent::WindowAdded(space, window))
                .response
                .changed
        );
    }

    #[test]
    fn move_window_to_workspace_updates_authoritative_workspace_membership() {
        let mut window_store = WindowStore::default();
        let mut engine = test_engine();
        let space = SpaceId::new(95);
        let screen = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1000.0, 1000.0));
        let pid: pid_t = 6001;
        let wid = WindowId::new(pid, 1);

        let mut window = crate::model::reactor::WindowState::from(
            crate::actor::reactor::testing::make_window_info(screen, None, "Window", None),
        );
        window.is_manageable = true;
        window_store.insert_window(wid, window);

        let _ =
            engine.handle_event(&mut window_store, LayoutEvent::SpaceExposed(space, screen.size));
        let _ = engine.handle_event(
            &mut window_store,
            LayoutEvent::windows_observed(
                space,
                pid,
                vec![window_layout_info(wid, CGSize::new(500.0, 500.0))],
                None,
            ),
        );

        let _ = engine.handle_virtual_workspace_command(
            &mut window_store,
            space,
            &LayoutCommand::CreateWorkspace,
        );
        let workspaces = engine.workspaces_mut().list_workspaces(space).to_vec();
        let ws1 = workspaces[0].0;
        let ws2 = workspaces[1].0;

        let layout = engine.workspaces.active_layout(space, ws1).unwrap();
        let before = engine.workspaces[ws1].layout_system.container_tree(layout);
        assert!(!engine.relocate_window_to_workspace(
            &mut window_store,
            ws1,
            (SpaceId::new(96), ws2),
            wid,
            WindowRelocation::Workspace,
        ));
        assert_eq!(window_store.workspace_for_window(wid), Some(ws1));
        assert_eq!(
            engine.workspaces[ws1].layout_system.container_tree(layout),
            before
        );

        let _ = engine.handle_virtual_workspace_command(
            &mut window_store,
            space,
            &LayoutCommand::MoveWindowToWorkspace {
                workspace: WorkspaceSelector::Index(1),
                follow: false,
                window_id: Some(wid.idx.get()),
            },
        );

        assert!(
            window_store.workspace_windows(ws1).is_empty(),
            "source workspace must be empty after a same-space workspace move"
        );
        assert_eq!(
            engine.workspaces().workspace_for_window(&window_store, space, wid),
            Some(ws2)
        );
        assert_eq!(window_store.workspace_windows(ws2), vec![wid]);

        for (target, expected) in [("next", workspaces[2].0), ("prev", ws2)] {
            let _ = engine.handle_virtual_workspace_command(
                &mut window_store,
                space,
                &LayoutCommand::MoveWindowToWorkspace {
                    workspace: WorkspaceSelector::Name(target.into()),
                    follow: false,
                    window_id: Some(wid.idx.get()),
                },
            );
            assert_eq!(
                engine.workspaces().workspace_for_window(&window_store, space, wid),
                Some(expected)
            );
        }
        window_store.invalidate_ax_identity(wid);
        let _ = engine.handle_event(&mut window_store, LayoutEvent::WindowSuspended(wid));
        assert!(engine.relocate_window_to_workspace(
            &mut window_store,
            ws2,
            (space, ws1),
            wid,
            WindowRelocation::Observed
        ));
        assert!(window_store.is_temporarily_unavailable(wid));
        assert!(!engine.workspaces[ws1].layout_system.window_participates(wid));
        window_store.validate_ax_identity(wid);
        let _ = engine.handle_event(&mut window_store, LayoutEvent::WindowAdded(space, wid));
        assert_eq!(window_store.workspace_for_window(wid), Some(ws1));
        for (id, workspace) in engine.workspaces.workspaces.iter() {
            let layout = workspace.active_layout().unwrap();
            assert_eq!(workspace.layout_system.contains_window(layout, wid), id == ws1);
        }
    }

    #[test]
    fn moving_a_window_between_spaces_keeps_its_size_constraints() {
        let mut engine = test_engine();
        let mut window_store = WindowStore::default();
        let space = SpaceId::new(93);
        let screen = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1200.0, 800.0));
        let _ =
            engine.handle_event(&mut window_store, LayoutEvent::SpaceExposed(space, screen.size));
        let (fixed, other) = (WindowId::new(7, 1), WindowId::new(8, 1));
        let mut state = live_window(CGSize::new(300.0, 800.0));
        state.info.is_resizable = false;
        let fixed_info = state.layout_info(fixed);
        window_store.insert_window(fixed, state);
        window_store.insert_window(other, live_window(CGSize::new(500.0, 500.0)));
        let _ = engine.handle_event(
            &mut window_store,
            LayoutEvent::windows_observed(space, fixed.pid, vec![fixed_info], None),
        );
        let _ = engine.handle_event(
            &mut window_store,
            LayoutEvent::windows_observed(
                space,
                other.pid,
                vec![window_layout_info(other, CGSize::new(500.0, 500.0))],
                None,
            ),
        );
        let width = |engine: &mut LayoutEngine| {
            let frames =
                engine.calculate_layout(space, screen, &Default::default(), Default::default());
            frames
                .into_iter()
                .find(|(w, _)| *w == fixed)
                .expect("fixed window is tiled")
                .1
                .size
                .width
        };
        assert_eq!(width(&mut engine), 300.0);

        // A display move: the window leaves the layout and comes back.
        let _ = engine.handle_event(
            &mut window_store,
            LayoutEvent::WindowRemovedPreserveFloating(fixed),
        );
        let _ = engine.handle_event(&mut window_store, LayoutEvent::WindowAdded(space, fixed));
        assert_eq!(width(&mut engine), 300.0);

        // Leaving the layout for good still isn't the window's end.
        let _ = engine.handle_event(&mut window_store, LayoutEvent::WindowRemoved(fixed));
        assert!(engine.window_layout_constraints.windows.contains_key(&fixed));
    }

    #[test]
    fn scrolling_window_observed_then_focused_reveals_preserved_width() {
        let mut settings = LayoutSettings {
            mode: LayoutMode::Scrolling,
            ..LayoutSettings::default()
        };
        settings.scrolling.column_width_ratio = 0.7;
        settings.scrolling.preserve_window_sizes = true;
        settings.scrolling.max_column_width_ratio = 1.0;

        let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
        let mut store = WindowStore::default();
        let space = SpaceId::new(1);
        let screen = CGRect::new(CGPoint::new(0.0, 40.0), CGSize::new(1800.0, 1129.0));
        let gaps = crate::common::config::GapSettings::default();
        let _ = engine.handle_event(&mut store, LayoutEvent::SpaceExposed(space, screen.size));

        let mut open = |wid: WindowId, width: f64| {
            let size = CGSize::new(width, 1121.0);
            store.insert_window(wid, live_window(size));
            let _ = engine.handle_event(
                &mut store,
                LayoutEvent::windows_observed(
                    space,
                    wid.pid,
                    vec![window_layout_info(wid, size)],
                    None,
                ),
            );
            let _ = engine.handle_event(&mut store, LayoutEvent::WindowFocused(space, wid));
            engine
                .calculate_layout(space, screen, &gaps, Default::default())
                .into_iter()
                .find(|(w, _)| *w == wid)
                .unwrap()
                .1
        };

        assert_eq!(open(WindowId::new(1, 1), 1548.0).size.width, 1548.0);
        let wide = open(WindowId::new(2, 1), 1548.0);
        assert_eq!((wide.size.width, wide.max().x), (1548.0, screen.max().x));
        let narrow = open(WindowId::new(3, 1), 919.0);
        assert_eq!((narrow.size.width, narrow.max().x), (919.0, screen.max().x));

        // Preserved pixel width stays locked after moving to a wider display.
        let wider = CGRect::new(CGPoint::new(0.0, 40.0), CGSize::new(2400.0, 1129.0));
        let moved = engine
            .calculate_layout(space, wider, &gaps, Default::default())
            .into_iter()
            .find(|(w, _)| *w == WindowId::new(3, 1))
            .unwrap()
            .1;
        assert_eq!(moved.size.width, 919.0);
    }
}

// What a floating workspace does with its windows, as the floating layout it replaces did.
#[cfg(test)]
mod floating_workspace_tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{
        LayoutSettings, VirtualWorkspaceSettings, WorkspaceLayoutRule, WorkspaceSelector,
    };
    use crate::model::reactor::WindowState;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn screen() -> CGRect { rect(0., 0., 1440., 900.) }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    /// An engine with `displays` displays side by side, each 1440x900, and their frames.
    fn fixture(
        displays: u64,
    ) -> (LayoutEngine, WindowStore, Vec<SpaceId>, HashMap<SpaceId, CGRect>) {
        let mut engine =
            LayoutEngine::new(&VirtualWorkspaceSettings::default(), &LayoutSettings::default());
        let mut store = WindowStore::default();
        let spaces: Vec<_> = (1..=displays).map(SpaceId::new).collect();
        engine.workspaces.ensure_visible_spaces(&spaces, spaces.len(), |_| None);
        let mut frames = HashMap::default();
        for (index, space) in spaces.iter().enumerate() {
            let _ =
                engine.handle_event(&mut store, LayoutEvent::SpaceExposed(*space, screen().size));
            frames.insert(*space, rect(1440. * index as f64, 0., 1440., 900.));
        }
        (engine, store, spaces, frames)
    }

    /// A new window appears on `space` at `frame`, the way the reactor reports it.
    fn open(
        engine: &mut LayoutEngine,
        store: &mut WindowStore,
        space: SpaceId,
        window: WindowId,
        frame: CGRect,
    ) {
        let mut state: WindowState =
            crate::actor::reactor::testing::make_window_info(frame, None, "Window", None).into();
        state.is_manageable = true;
        store.insert_window(window, state);
        let info = super::tests::window_layout_info(window, frame.size);
        let _ = engine.handle_event(
            store,
            LayoutEvent::windows_observed(space, window.pid, vec![info], None),
        );
    }

    /// One layout pass on `space`, applied the way the reactor applies it: every window takes
    /// the frame it is given (a window of a hidden workspace takes its parking frame).
    fn layout(
        engine: &mut LayoutEngine,
        store: &mut WindowStore,
        space: SpaceId,
    ) -> HashMap<WindowId, CGRect> {
        let frames: HashMap<WindowId, CGRect> = engine
            .calculate_layout_with_virtual_workspaces(
                store,
                space,
                screen(),
                &Default::default(),
                Default::default(),
                |window| store.window(window).map(|state| state.frame_monotonic),
                &[screen()],
            )
            .into_iter()
            .collect();
        for (window, frame) in &frames {
            store.window_mut(*window).unwrap().frame_monotonic = *frame;
        }
        frames
    }

    /// The window each direction's `move_focus` reaches from `from`, on one display.
    fn reachable(
        engine: &mut LayoutEngine,
        store: &mut WindowStore,
        space: SpaceId,
        from: WindowId,
    ) -> Vec<(Direction, Option<WindowId>)> {
        let frames = HashMap::from_iter([(space, screen())]);
        [
            Direction::Left,
            Direction::Right,
            Direction::Up,
            Direction::Down,
        ]
        .into_iter()
        .map(|direction| {
            let _ = engine.handle_event(store, LayoutEvent::WindowFocused(space, from));
            let response = engine.handle_command(
                store,
                Some(space),
                &[space],
                &frames,
                LayoutCommand::MoveFocus(direction),
            );
            (direction, response.focus_window)
        })
        .collect()
    }

    /// Turn the floating flag on for the workspace at `index` (the visible one when `None`).
    fn float(
        engine: &mut LayoutEngine,
        store: &mut WindowStore,
        space: SpaceId,
        index: Option<usize>,
    ) {
        let response = engine.handle_virtual_workspace_command(
            store,
            space,
            &LayoutCommand::SetWorkspaceFloating {
                workspace: index,
                floating: true,
            },
        );
        assert!(response.changed);
    }

    /// One display whose second workspace floats by a workspace rule, as in
    /// `{ workspace = 1, floating = true }`. The first workspace is showing.
    fn fixture_with_floating_rule() -> (LayoutEngine, WindowStore, SpaceId) {
        let settings = VirtualWorkspaceSettings {
            workspace_rules: vec![WorkspaceLayoutRule {
                workspace: WorkspaceSelector::Index(1),
                layout: None,
                floating: Some(true),
                display: None,
            }],
            ..VirtualWorkspaceSettings::default()
        };
        let mut engine = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut store = WindowStore::default();
        let space = SpaceId::new(1);
        engine.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = engine.handle_event(&mut store, LayoutEvent::SpaceExposed(space, screen().size));
        let ids = engine.workspaces.workspace_ids(space);
        assert!(!engine.workspaces[ids[0]].floating, "the first workspace tiles");
        assert!(
            engine.workspaces[ids[1]].floating,
            "the rule floats the second workspace"
        );
        assert_eq!(engine.workspaces.active_workspace(space), Some(ids[0]));
        (engine, store, space)
    }

    #[test]
    fn two_new_floating_windows_reach_each_other_by_directional_focus() {
        let (mut engine, mut store, spaces, _) = fixture(1);
        let space = spaces[0];
        float(&mut engine, &mut store, space, None);
        // Two apps open one window each, of different sizes, where the apps put them.
        open(
            &mut engine,
            &mut store,
            space,
            w(1),
            rect(100., 100., 800., 600.),
        );
        let _ = layout(&mut engine, &mut store, space);
        open(
            &mut engine,
            &mut store,
            space,
            w(2),
            rect(300., 200., 1000., 620.),
        );
        layout(&mut engine, &mut store, space);
        let from_first = reachable(&mut engine, &mut store, space, w(1));
        let from_second = reachable(&mut engine, &mut store, space, w(2));
        assert!(
            from_first.iter().any(|(_, target)| *target == Some(w(2))),
            "no direction moves focus from the first floating window to the second: {from_first:?}"
        );
        assert!(
            from_second.iter().any(|(_, target)| *target == Some(w(1))),
            "no direction moves focus from the second floating window to the first: {from_second:?}"
        );
    }

    #[test]
    fn floating_a_hidden_workspace_spreads_its_windows() {
        let (mut engine, mut store, spaces, _) = fixture(1);
        let space = spaces[0];
        for idx in 1..=3 {
            open(
                &mut engine,
                &mut store,
                space,
                w(idx),
                rect(10. * idx as f64, 10., 600., 500.),
            );
        }
        let _ = layout(&mut engine, &mut store, space);
        // The user looks at the second workspace; the first one's windows are parked.
        let _ = engine.handle_virtual_workspace_command(
            &mut store,
            space,
            &LayoutCommand::SwitchToWorkspace(1),
        );
        let _ = layout(&mut engine, &mut store, space);
        float(&mut engine, &mut store, space, Some(0));
        let _ = layout(&mut engine, &mut store, space);
        let _ = engine.handle_virtual_workspace_command(
            &mut store,
            space,
            &LayoutCommand::SwitchToWorkspace(0),
        );
        let frames = layout(&mut engine, &mut store, space);
        for (a, b) in [(1, 2), (1, 3), (2, 3)] {
            assert_ne!(
                frames[&w(a)].origin,
                frames[&w(b)].origin,
                "windows {a} and {b} sit at the same origin"
            );
        }
        for idx in 1..=3 {
            assert!(
                frames[&w(idx)].size.height <= screen().size.height * 0.7 + 1.0,
                "window {idx} is taller than 70% of the screen: {:?}",
                frames[&w(idx)]
            );
        }
    }

    #[test]
    fn move_node_carries_a_floating_window_to_the_next_display() {
        let (mut engine, mut store, spaces, frames) = fixture(2);
        let (left, right) = (spaces[0], spaces[1]);
        open(&mut engine, &mut store, left, w(1), rect(100., 100., 600., 500.));
        open(&mut engine, &mut store, left, w(2), rect(200., 100., 600., 500.));
        open(
            &mut engine,
            &mut store,
            right,
            w(3),
            rect(1500., 100., 600., 500.),
        );
        float(&mut engine, &mut store, left, None);
        let _ = layout(&mut engine, &mut store, left);
        let _ = engine.handle_event(&mut store, LayoutEvent::WindowFocused(left, w(2)));
        // First press fills the right half; second press crosses to the right display.
        let first = engine.handle_command(
            &mut store,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::MoveNode(Direction::Right),
        );
        assert!(first.transferred_windows.is_empty());
        let _ = layout(&mut engine, &mut store, left);
        let response = engine.handle_command(
            &mut store,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::MoveNode(Direction::Right),
        );
        let right_workspace = engine.workspaces.active_workspace(right).unwrap();
        assert_eq!(response.transferred_windows, vec![w(2)]);
        assert_eq!(store.workspace_for_window(w(2)), Some(right_workspace));
    }

    /// A display whose workspace tiles but shows only a hand float is not entered from the
    /// display beside it; from the float itself, sideways focus stays put.
    #[test]
    fn focus_passes_by_a_display_that_shows_only_a_hand_float() {
        let (mut engine, mut store, spaces, frames) = fixture(2);
        let (left, right) = (spaces[0], spaces[1]);
        // The right display's workspace tiles but holds only a floating window.
        open(&mut engine, &mut store, left, w(1), rect(0., 0., 1440., 900.));
        open(
            &mut engine,
            &mut store,
            right,
            w(2),
            rect(1640., 150., 600., 500.),
        );
        let _ = engine.handle_event(&mut store, LayoutEvent::WindowFocused(right, w(2)));
        let _ = engine.handle_command(
            &mut store,
            Some(right),
            &[left, right],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(engine.is_window_floating(w(2)));
        assert!(!engine.active_workspace_floating_at(right));

        let _ = layout(&mut engine, &mut store, left);
        let right_frames = engine.calculate_layout_with_virtual_workspaces(
            &store,
            right,
            frames[&right],
            &Default::default(),
            Default::default(),
            |window| store.window(window).map(|state| state.frame_monotonic),
            &[frames[&left], frames[&right]],
        );
        for (window, frame) in right_frames {
            store.window_mut(window).unwrap().frame_monotonic = frame;
        }

        let _ = engine.handle_event(&mut store, LayoutEvent::WindowFocused(left, w(1)));
        let entered = engine.handle_command(
            &mut store,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::MoveFocus(Direction::Right),
        );
        assert!(
            entered.focus_window.is_none_or(|window| window == w(1)),
            "{entered:?}"
        );

        let _ = engine.handle_event(&mut store, LayoutEvent::WindowFocused(right, w(2)));

        let returned = engine.handle_command(
            &mut store,
            Some(right),
            &[left, right],
            &frames,
            LayoutCommand::MoveFocus(Direction::Left),
        );
        assert_eq!(returned.focus_window, None, "focus stays on the floating window");
    }

    /// A window opens on the showing (tiled) workspace, is laid out, and is then sent to the
    /// second workspace with `move_window_to_workspace 1`, which stays hidden.
    fn open_and_send_to_the_floating_workspace(
        engine: &mut LayoutEngine,
        store: &mut WindowStore,
        space: SpaceId,
        window: WindowId,
    ) {
        open(engine, store, space, window, rect(50., 60., 700., 500.));
        let _ = layout(engine, store, space);
        let response = engine.handle_virtual_workspace_command(
            store,
            space,
            &LayoutCommand::MoveWindowToWorkspace {
                workspace: WorkspaceSelector::Index(1),
                follow: false,
                window_id: Some(window.idx.get()),
            },
        );
        assert!(response.changed, "{window:?} moves to the floating workspace");
        assert!(engine.is_window_floating(window));
        let _ = layout(engine, store, space);
    }

    fn show_the_floating_workspace(
        engine: &mut LayoutEngine,
        store: &mut WindowStore,
        space: SpaceId,
    ) -> HashMap<WindowId, CGRect> {
        let _ = engine.handle_virtual_workspace_command(
            store,
            space,
            &LayoutCommand::SwitchToWorkspace(1),
        );
        layout(engine, store, space)
    }

    /// A full-screen tile sent to a hidden floating workspace is fitted to 70% of the screen, as
    /// the floating layout fitted it.
    #[test]
    fn window_sent_to_a_hidden_floating_workspace_is_fitted_to_the_screen() {
        let (mut engine, mut store, space) = fixture_with_floating_rule();
        open_and_send_to_the_floating_workspace(&mut engine, &mut store, space, w(1));
        let frames = show_the_floating_workspace(&mut engine, &mut store, space);
        let frame = frames[&w(1)];
        assert!(
            frame.size.width <= screen().size.width * 0.7 + 1.0
                && frame.size.height <= screen().size.height * 0.7 + 1.0,
            "the floating window is larger than 70% of the screen: {frame:?}"
        );
    }

    /// Two windows sent there one after the other step past each other, so directional focus
    /// reaches the second from the first.
    #[test]
    fn windows_sent_to_a_hidden_floating_workspace_step_past_each_other() {
        let (mut engine, mut store, space) = fixture_with_floating_rule();
        open_and_send_to_the_floating_workspace(&mut engine, &mut store, space, w(1));
        open_and_send_to_the_floating_workspace(&mut engine, &mut store, space, w(2));
        let frames = show_the_floating_workspace(&mut engine, &mut store, space);
        let reached = reachable(&mut engine, &mut store, space, w(1));
        assert!(
            frames[&w(1)].origin != frames[&w(2)].origin
                && reached.iter().any(|(_, window)| *window == Some(w(2))),
            "the two windows sit at {:?} and {:?}; focus left, right, up, down from the first \
             reaches {reached:?}",
            frames[&w(1)],
            frames[&w(2)]
        );
    }

    /// Several displays side by side, driven the way the reactor drives the engine.
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        spaces: Vec<SpaceId>,
        frames: HashMap<SpaceId, CGRect>,
    }

    impl Rig {
        /// `displays` displays side by side, each 1440x900, every workspace bsp and tiled.
        fn new(displays: u64) -> Self {
            let (engine, store, spaces, frames) = fixture(displays);
            Self { engine, store, spaces, frames }
        }

        fn open(&mut self, space: SpaceId, window: WindowId, frame: CGRect) {
            open(&mut self.engine, &mut self.store, space, window, frame);
        }

        /// One layout pass per display, applied the way the reactor applies it.
        fn layout(&mut self) -> HashMap<WindowId, CGRect> {
            let screens: Vec<_> = self.spaces.iter().map(|space| self.frames[space]).collect();
            let mut all = HashMap::default();
            for space in self.spaces.clone() {
                let store = &self.store;
                let frames = self.engine.calculate_layout_with_virtual_workspaces(
                    store,
                    space,
                    self.frames[&space],
                    &Default::default(),
                    Default::default(),
                    |window| store.window(window).map(|state| state.frame_monotonic),
                    &screens,
                );
                for (window, frame) in frames {
                    self.store.window_mut(window).unwrap().frame_monotonic = frame;
                    all.insert(window, frame);
                }
            }
            all
        }

        fn command(&mut self, space: SpaceId, command: LayoutCommand) -> EventResponse {
            let (spaces, frames) = (self.spaces.clone(), self.frames.clone());
            self.engine
                .handle_command(&mut self.store, Some(space), &spaces, &frames, command)
        }

        fn focus(&mut self, window: WindowId) {
            let space = self.space_of(window);
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, window));
        }

        fn space_of(&self, window: WindowId) -> SpaceId {
            self.engine.workspaces[self.store.workspace_for_window(window).unwrap()].space
        }

        /// Float one window over its workspace's tiles (`toggle_window_floating`).
        fn float_window(&mut self, window: WindowId) {
            self.focus(window);
            let space = self.space_of(window);
            let _ = self.command(space, LayoutCommand::ToggleWindowFloating);
            assert!(self.engine.is_window_floating(window));
        }

        /// Turn the floating flag on for the workspace showing on `space`.
        fn float_workspace(&mut self, space: SpaceId) {
            float(&mut self.engine, &mut self.store, space, None);
            assert!(self.engine.active_workspace_floating_at(space));
        }

        /// `move_focus` pressed `presses` times starting on `from`, following focus across
        /// displays; the windows focus visited, in order.
        fn walk(&mut self, from: WindowId, direction: Direction, presses: usize) -> Vec<u32> {
            self.focus(from);
            let mut at = from;
            let mut path = vec![from.idx.get()];
            for _ in 0..presses {
                let space = self.space_of(at);
                let response = self.command(space, LayoutCommand::MoveFocus(direction));
                let Some(next) = response.focus_window else { break };
                path.push(next.idx.get());
                self.focus(next);
                at = next;
            }
            path
        }

        /// The engine calls the reactor makes when macOS reports `window` on another display's
        /// Space, as after a display goes away or comes back, or after a native "Move to
        /// display" (`Reactor::reassign_window_to_authoritative_space`): WindowRemovedPreserveFloating, then
        /// assign_window_to_workspace on the Space's showing workspace, then WindowAdded.
        fn macos_moves_window(&mut self, window: WindowId, space: SpaceId, frame: CGRect) {
            let destination = self.engine.workspaces.active_workspace(space).unwrap();
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::WindowRemovedPreserveFloating(window),
            );
            assert!(self.engine.workspaces.assign_window_to_workspace(
                &mut self.store,
                space,
                window,
                destination
            ));
            self.store.window_mut(window).unwrap().frame_monotonic = frame;
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowAdded(space, window));
        }

        fn tiles(&self, space: SpaceId) -> Vec<u32> {
            let (workspace, layout) =
                self.engine.workspaces.active_layout_for_space(space).unwrap();
            let mut tiles: Vec<_> = self.engine.workspaces[workspace]
                .layout_system
                .windows(layout, WindowQuery::All)
                .into_iter()
                .map(|window| window.idx.get())
                .collect();
            tiles.sort();
            tiles
        }
    }

    /// Sideways focus does not enter a display whose workspace tiles but holds only floating
    /// windows. From one of those windows, Left and Right cycle through them.
    #[test]
    fn two_floating_windows_without_tiles_cycle_sideways() {
        let mut rig = Rig::new(3);
        let (left, middle, right) = (rig.spaces[0], rig.spaces[1], rig.spaces[2]);
        rig.open(left, w(1), rect(0., 0., 1440., 900.));
        rig.open(middle, w(2), rect(1540., 150., 500., 400.));
        rig.open(middle, w(3), rect(2200., 300., 500., 400.));
        rig.open(right, w(4), rect(2880., 0., 1440., 900.));
        // The middle display's workspace tiles, but both its windows float: it has no tiles.
        rig.float_window(w(2));
        rig.float_window(w(3));
        assert!(!rig.engine.active_workspace_floating_at(middle));
        let _ = rig.layout();

        let rightwards = rig.walk(w(1), Direction::Right, 3);
        let leftwards = rig.walk(w(4), Direction::Left, 3);
        let cycle = rig.walk(w(2), Direction::Right, 2);
        assert!(
            rightwards == [1, 1, 1, 1] && leftwards == [4, 4, 4, 4] && cycle == [2, 3, 2],
            "three presses of move_focus right from window 1 visit {rightwards:?}, three left from \
             window 4 visit {leftwards:?}, and two right from window 2 visit {cycle:?}"
        );
    }

    /// macOS moves a window off a floating workspace onto another display's tiled workspace (its
    /// display went away, or "Move to display"). It floated only for the flag of the workspace it
    /// left, so it tiles where it lands.
    #[test]
    fn window_macos_moves_from_a_floating_workspace_to_a_tiled_one_tiles() {
        let mut rig = Rig::new(2);
        let (left, right) = (rig.spaces[0], rig.spaces[1]);
        rig.float_workspace(right);
        rig.open(left, w(1), rect(0., 0., 1440., 900.));
        rig.open(right, w(2), rect(1540., 100., 600., 500.));
        let _ = rig.layout();
        assert!(rig.engine.is_window_floating(w(2)));

        rig.macos_moves_window(w(2), left, rect(100., 100., 600., 500.));
        let frames = rig.layout();
        assert!(
            !rig.engine.is_window_floating(w(2)) && rig.tiles(left) == vec![1, 2],
            "window 2 left the floating workspace for a tiled one and still floats there: \
             floating={}, the tiled workspace's tiles are {:?}, its frame is {:?}",
            rig.engine.is_window_floating(w(2)),
            rig.tiles(left),
            frames[&w(2)]
        );
    }

    /// A tile lands on another display's floating workspace (its display went away) and is moved
    /// back when the display returns. It tiles again.
    #[test]
    fn tile_macos_moves_to_a_floating_workspace_and_back_tiles_again() {
        let mut rig = Rig::new(2);
        let (left, right) = (rig.spaces[0], rig.spaces[1]);
        rig.float_workspace(left);
        rig.open(left, w(1), rect(100., 100., 600., 500.));
        rig.open(right, w(2), rect(1540., 100., 600., 500.));
        rig.open(right, w(3), rect(1540., 100., 600., 500.));
        let _ = rig.layout();
        assert_eq!(rig.tiles(right), vec![2, 3]);

        rig.macos_moves_window(w(2), left, rect(100., 100., 600., 500.));
        let _ = rig.layout();
        assert!(
            rig.engine.is_window_floating(w(2)),
            "it floats on the floating workspace"
        );

        rig.macos_moves_window(w(2), right, rect(1540., 100., 600., 500.));
        let frames = rig.layout();
        assert!(
            !rig.engine.is_window_floating(w(2)) && rig.tiles(right) == vec![2, 3],
            "window 2 is back on its tiled workspace and floats over it: floating={}, the \
             workspace's tiles are {:?}, its frame is {:?}",
            rig.engine.is_window_floating(w(2)),
            rig.tiles(right),
            frames[&w(2)]
        );
    }
}

// Windows floated by hand keep floating across native moves, and floating windows stay reachable
// by focus when they share a frame.
#[cfg(test)]
mod hand_floating_tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{LayoutMode, LayoutSettings, VirtualWorkspaceSettings};
    use crate::model::reactor::WindowState;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    const SCREEN: CGSize = CGSize { width: 1440., height: 900. };

    /// One display showing `shown`, every workspace bsp and tiled.
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        shown: SpaceId,
    }

    impl Rig {
        fn new() -> Self {
            let settings = LayoutSettings {
                mode: LayoutMode::Bsp,
                ..LayoutSettings::default()
            };
            let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
            let mut store = WindowStore::default();
            let shown = SpaceId::new(1);
            engine.workspaces.ensure_visible_spaces(&[shown], 1, |_| None);
            let _ = engine.handle_event(&mut store, LayoutEvent::SpaceExposed(shown, SCREEN));
            Self { engine, store, shown }
        }

        fn open(&mut self, window: WindowId, frame: CGRect) {
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            let info = WindowLayoutInfo {
                window_id: window,
                title: None,
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(self.shown, window.pid, vec![info], None),
            );
        }

        /// One layout pass on the shown Space, applied the way the reactor applies it.
        fn layout(&mut self) -> HashMap<WindowId, CGRect> {
            let screen = CGRect::new(CGPoint::new(0., 0.), SCREEN);
            let store = &self.store;
            let frames: HashMap<WindowId, CGRect> = self
                .engine
                .calculate_layout_with_virtual_workspaces(
                    store,
                    self.shown,
                    screen,
                    &Default::default(),
                    Default::default(),
                    |window| store.window(window).map(|state| state.frame_monotonic),
                    &[screen],
                )
                .into_iter()
                .collect();
            for (window, frame) in &frames {
                self.store.window_mut(*window).unwrap().frame_monotonic = *frame;
            }
            frames
        }

        fn command(&mut self, command: LayoutCommand) -> EventResponse {
            let frames =
                HashMap::from_iter([(self.shown, CGRect::new(CGPoint::new(0., 0.), SCREEN))]);
            self.engine.handle_command(
                &mut self.store,
                Some(self.shown),
                &[self.shown],
                &frames,
                command,
            )
        }

        fn focus(&mut self, window: WindowId) {
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(self.shown, window));
        }

        /// The user floats one window over its workspace's tiles (`toggle_window_floating`).
        fn float_window(&mut self, window: WindowId) {
            self.focus(window);
            let _ = self.command(LayoutCommand::ToggleWindowFloating);
            assert!(self.engine.is_window_floating(window));
        }

        /// The user drags a floating window to `frame`.
        fn drag_to(&mut self, window: WindowId, frame: CGRect) {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.store.window_mut(window).unwrap().frame_monotonic = frame;
            self.engine.store_floating_position(workspace, window, frame);
        }

        /// `move_focus` once from `from`.
        fn press(&mut self, from: WindowId, direction: Direction) -> Option<u32> {
            self.focus(from);
            self.command(LayoutCommand::MoveFocus(direction))
                .focus_window
                .map(|window| window.idx.get())
        }

        /// Turn on floating for the workspace `space` shows.
        fn float_workspace(&mut self, space: SpaceId) {
            let command = LayoutCommand::SetWorkspaceFloating {
                workspace: None,
                floating: true,
            };
            let response =
                self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            assert!(response.changed);
        }

        /// The engine calls of `Reactor::reassign_window_to_authoritative_space` when macOS
        /// reports `window` on `space`: WindowRemovedPreserveFloating, then
        /// assign_window_to_workspace on the workspace that Space shows, then WindowAdded, which
        /// the reactor sends only when the Space is showing (`is_space_active`).
        fn macos_reports_window_on(&mut self, window: WindowId, space: SpaceId) {
            self.engine.workspaces_mut().ensure_space_initialized(space);
            let (destination, _) = self.engine.ensure_active_workspace_info(space).unwrap();
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::WindowRemovedPreserveFloating(window),
            );
            assert!(self.engine.workspaces.assign_window_to_workspace(
                &mut self.store,
                space,
                window,
                destination
            ));
            if space == self.shown {
                let _ = self
                    .engine
                    .handle_event(&mut self.store, LayoutEvent::WindowAdded(space, window));
            }
        }

        fn tiles(&self) -> Vec<u32> {
            let (workspace, layout) =
                self.engine.workspaces.active_layout_for_space(self.shown).unwrap();
            let mut tiles: Vec<_> = self.engine.workspaces[workspace]
                .layout_system
                .windows(layout, WindowQuery::All)
                .into_iter()
                .map(|window| window.idx.get())
                .collect();
            tiles.sort();
            tiles
        }
    }

    /// A window the user floated is dragged in Mission Control to another desktop and back
    /// before that desktop is shown (or macOS reports it there for a moment). It is still the
    /// window the user floated when it returns, whether or not the other desktop's workspace
    /// floats: it was never laid out there.
    #[test]
    fn a_hand_float_parked_on_a_hidden_floating_desktop_floats_on_return() {
        let mut rig = Rig::new();
        let shown = rig.shown;
        // Another desktop of the same display; it showed earlier and is not showing now.
        let other = SpaceId::new(77);
        rig.engine.workspaces_mut().ensure_space_initialized(other);
        let _ = rig
            .engine
            .handle_event(&mut rig.store, LayoutEvent::SpaceExposed(other, SCREEN));

        rig.open(w(1), rect(0., 0., 600., 500.));
        rig.open(w(2), rect(300., 200., 600., 500.));
        rig.float_window(w(2));
        let home = rig.layout()[&w(2)];

        // The other desktop's workspace tiles: the trip keeps the manual float.
        rig.macos_reports_window_on(w(2), other);
        let _ = rig.layout();
        rig.macos_reports_window_on(w(2), shown);
        let frames = rig.layout();
        assert!(
            rig.engine.is_window_floating(w(2)) && rig.tiles() == vec![1] && frames[&w(2)] == home,
            "a trip over a tiled workspace already loses the manual float"
        );

        // The other desktop's workspace floats: the same trip.
        rig.float_workspace(other);
        rig.macos_reports_window_on(w(2), other);
        let _ = rig.layout();
        rig.macos_reports_window_on(w(2), shown);
        let frames = rig.layout();
        assert!(
            rig.engine.is_window_floating(w(2)) && rig.tiles() == vec![1] && frames[&w(2)] == home,
            "window 2 was floated by hand on a tiled workspace, was parked on a desktop that was \
             never shown, and came back tiled: floating={}, the workspace's tiles are {:?}, its \
             frame is {:?} (it floated at {:?})",
            rig.engine.is_window_floating(w(2)),
            rig.tiles(),
            frames[&w(2)],
            home
        );
    }

    /// One display, a tiled workspace whose two windows both float, one over the other (the same
    /// centre, as when both are zoomed to the same frame). Left and Right cycle between them.
    #[test]
    fn floating_windows_sharing_a_centre_without_tiles_stay_reachable_sideways() {
        let mut rig = Rig::new();
        rig.open(w(1), rect(100., 100., 600., 500.));
        rig.open(w(2), rect(100., 100., 600., 500.));
        rig.float_window(w(1));
        rig.float_window(w(2));
        let _ = rig.layout();
        rig.drag_to(w(1), rect(300., 200., 800., 500.));
        rig.drag_to(w(2), rect(400., 250., 600., 400.));
        let frames = rig.layout();
        assert!(rig.tiles().is_empty());

        let reached = [
            rig.press(w(1), Direction::Right),
            rig.press(w(2), Direction::Right),
            rig.press(w(1), Direction::Left),
            rig.press(w(2), Direction::Left),
            rig.press(w(1), Direction::Up),
            rig.press(w(1), Direction::Down),
        ];
        assert!(
            reached[..4] == [Some(2), Some(1), Some(2), Some(1)],
            "windows 1 {:?} and 2 {:?} both float on a tiled workspace with no tiles, on the only \
             display. move_focus from 1 right, from 2 right, from 1 left, from 2 left, from 1 up \
             and from 1 down reach {reached:?}: neither window can reach the other",
            frames[&w(1)],
            frames[&w(2)]
        );
    }

    /// Two windows of a floating workspace, both fullscreen, share one frame; Left and Right still
    /// move focus between them.
    #[test]
    fn two_fullscreen_windows_on_a_floating_workspace_stay_reachable() {
        let mut rig = Rig::new();
        let shown = rig.shown;
        rig.float_workspace(shown);
        rig.open(w(1), rect(300., 200., 800., 500.));
        rig.open(w(2), rect(400., 250., 600., 400.));
        let _ = rig.layout();
        for window in [w(1), w(2)] {
            rig.focus(window);
            let _ = rig.command(LayoutCommand::ToggleFullscreen);
        }
        let frames = rig.layout();
        assert_eq!(frames[&w(1)], frames[&w(2)], "both fill the screen");

        let reached = [
            rig.press(w(1), Direction::Right),
            rig.press(w(2), Direction::Left),
            rig.press(w(1), Direction::Down),
            rig.press(w(2), Direction::Up),
        ];
        assert!(
            reached[0] == Some(2) && reached[1] == Some(1),
            "windows 1 and 2 are both fullscreen on a floating workspace. move_focus from 1 \
             right, from 2 left, from 1 down and from 2 up reach {reached:?}: the window \
             underneath cannot be reached"
        );
    }
}

/// Why a window floats, worked out rather than recorded, and move_focus among floating windows.
#[cfg(test)]
mod flag_floating_tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{LayoutMode, LayoutSettings, VirtualWorkspaceSettings};
    use crate::model::reactor::WindowState;

    const W: f64 = 1440.;
    const H: f64 = 900.;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    /// Displays side by side, left to right, each showing its first workspace (bsp, tiled).
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        spaces: Vec<SpaceId>,
        frames: HashMap<SpaceId, CGRect>,
    }

    impl Rig {
        fn new(displays: u64) -> Self {
            Self::with_settings(displays, &VirtualWorkspaceSettings::default())
        }

        fn with_settings(displays: u64, workspaces: &VirtualWorkspaceSettings) -> Self {
            let settings = LayoutSettings {
                mode: LayoutMode::Bsp,
                ..LayoutSettings::default()
            };
            let mut engine = LayoutEngine::new(workspaces, &settings);
            let mut store = WindowStore::default();
            let spaces: Vec<_> = (1..=displays).map(SpaceId::new).collect();
            engine.workspaces.ensure_visible_spaces(&spaces, spaces.len(), |_| None);
            let mut frames = HashMap::default();
            for (index, space) in spaces.iter().enumerate() {
                let _ = engine
                    .handle_event(&mut store, LayoutEvent::SpaceExposed(*space, CGSize::new(W, H)));
                frames.insert(*space, rect(W * index as f64, 0., W, H));
            }
            Self { engine, store, spaces, frames }
        }

        /// The inventory reports `window` on `space` (window_discovery.rs: assign, then
        /// `project_observed_window`). It does so for windows it already knows as well.
        fn observe(&mut self, space: SpaceId, window: WindowId) {
            self.observe_as(space, window, None);
        }

        fn observe_as(&mut self, space: SpaceId, window: WindowId, app: Option<AppInfo>) {
            let size = self.store.window(window).unwrap().frame_monotonic.size;
            let info = WindowLayoutInfo {
                window_id: window,
                title: None,
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(space, window.pid, vec![info], app),
            );
        }

        fn open(&mut self, space: SpaceId, window: WindowId, frame: CGRect) {
            self.open_as(space, window, frame, None);
        }

        fn open_as(
            &mut self,
            space: SpaceId,
            window: WindowId,
            frame: CGRect,
            app: Option<AppInfo>,
        ) {
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            self.observe_as(space, window, app);
        }

        /// One layout pass on every display, applied the way the reactor applies it.
        fn layout(&mut self) -> HashMap<WindowId, CGRect> {
            let screens: Vec<_> = self.spaces.iter().map(|space| self.frames[space]).collect();
            let mut all = HashMap::default();
            for (space, screen) in self.spaces.clone().into_iter().zip(screens.clone()) {
                let store = &self.store;
                let frames = self.engine.calculate_layout_with_virtual_workspaces(
                    store,
                    space,
                    screen,
                    &Default::default(),
                    Default::default(),
                    |window| store.window(window).map(|state| state.frame_monotonic),
                    &screens,
                );
                for (window, frame) in frames {
                    self.store.window_mut(window).unwrap().frame_monotonic = frame;
                    all.insert(window, frame);
                }
            }
            all
        }

        fn command(&mut self, space: SpaceId, command: LayoutCommand) -> EventResponse {
            let (spaces, frames) = (self.spaces.clone(), self.frames.clone());
            self.engine
                .handle_command(&mut self.store, Some(space), &spaces, &frames, command)
        }

        fn space_of(&self, window: WindowId) -> SpaceId {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.engine.workspaces[workspace].space
        }

        fn focus(&mut self, window: WindowId) {
            let space = self.space_of(window);
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, window));
        }

        /// Turn the floating flag of the workspace `space` shows on or off.
        fn float_workspace(&mut self, space: SpaceId, on: bool) {
            let command = LayoutCommand::SetWorkspaceFloating { workspace: None, floating: on };
            let _ = self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
        }

        /// The user's `toggle_window_floating` on `window`.
        fn toggle_window_floating(&mut self, window: WindowId) {
            self.focus(window);
            let space = self.space_of(window);
            let _ = self.command(space, LayoutCommand::ToggleWindowFloating);
        }

        /// The user drags a floating window to `frame`.
        fn drag_to(&mut self, window: WindowId, frame: CGRect) {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.store.window_mut(window).unwrap().frame_monotonic = frame;
            self.engine.store_floating_position(workspace, window, frame);
        }

        fn fullscreen(&mut self, window: WindowId) {
            self.focus(window);
            let space = self.space_of(window);
            let _ = self.command(space, LayoutCommand::ToggleFullscreen);
        }

        /// The engine calls of `Reactor::reassign_window_to_authoritative_space` when macOS
        /// reports `window` on the showing Space `space`: WindowRemovedPreserveFloating, the
        /// assignment to the workspace that Space shows, then WindowAdded.
        fn native_move(&mut self, window: WindowId, space: SpaceId) {
            let destination = self.engine.workspaces.active_workspace(space).unwrap();
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::WindowRemovedPreserveFloating(window),
            );
            assert!(self.engine.workspaces.assign_window_to_workspace(
                &mut self.store,
                space,
                window,
                destination
            ));
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowAdded(space, window));
        }

        /// The reactor's native tab replacement (native_tabs.rs): the tab that comes to the
        /// front takes the outgoing tab's slot under its own window id. A window id is the
        /// tab's WindowServer id, so switching back brings the first id back.
        fn tab_switch(&mut self, outgoing: WindowId, incoming: WindowId) {
            let state = self.store.window(outgoing).unwrap().clone();
            self.store.insert_window(incoming, state);
            self.store.replace_window_identity(outgoing, incoming);
            self.engine.transfer_persistent_window_identity(outgoing, incoming);
        }

        fn tiles(&self, space: SpaceId) -> Vec<u32> {
            let (workspace, layout) =
                self.engine.workspaces.active_layout_for_space(space).unwrap();
            let mut tiles: Vec<_> = self.engine.workspaces[workspace]
                .layout_system
                .windows(layout, WindowQuery::All)
                .into_iter()
                .map(|window| window.idx.get())
                .collect();
            tiles.sort();
            tiles
        }

        /// `move_focus` once from `from`.
        fn press(&mut self, from: WindowId, direction: Direction) -> Option<WindowId> {
            self.focus(from);
            let space = self.space_of(from);
            self.command(space, LayoutCommand::MoveFocus(direction)).focus_window
        }

        /// Every window `move_focus` can bring focus to from `start`, over any presses.
        fn reachable(&mut self, start: WindowId) -> Vec<u32> {
            let mut seen = vec![start];
            let mut queue = vec![start];
            while let Some(at) = queue.pop() {
                for direction in [
                    Direction::Left,
                    Direction::Right,
                    Direction::Up,
                    Direction::Down,
                ] {
                    if let Some(next) = self.press(at, direction)
                        && !seen.contains(&next)
                    {
                        seen.push(next);
                        queue.push(next);
                    }
                }
            }
            let mut reached: Vec<_> = seen.into_iter().map(|window| window.idx.get()).collect();
            reached.sort();
            reached
        }

        fn state(&self, window: WindowId) -> String {
            format!(
                "floating={}, tiles of its display {:?}",
                self.engine.is_window_floating(window),
                self.tiles(self.space_of(window))
            )
        }
    }

    /// The left display's workspace floats and the right one tiles. Window 1 opens on the left,
    /// so it floats only for the flag. The inventory then reports it again, as it does for every
    /// window of an app whenever that app's windows are listed. macOS moves the window to the
    /// right display: it tiles there, as it does when the inventory has not run in between.
    #[test]
    fn a_window_floating_for_the_flag_still_tiles_on_a_native_move_once_seen_again() {
        let journey = |seen_again: bool| {
            let mut rig = Rig::new(2);
            let (left, right) = (rig.spaces[0], rig.spaces[1]);
            rig.float_workspace(left, true);
            rig.open(left, w(1), rect(100., 100., 600., 500.));
            rig.open(right, w(2), rect(1540., 100., 600., 500.));
            let _ = rig.layout();
            assert!(rig.engine.is_window_floating(w(1)) && rig.tiles(right) == vec![2]);
            if seen_again {
                rig.observe(left, w(1));
                let _ = rig.layout();
            }
            rig.native_move(w(1), right);
            let _ = rig.layout();
            (
                rig.engine.is_window_floating(w(1)),
                rig.tiles(right),
                rig.state(w(1)),
            )
        };
        let (floating, tiles, state) = journey(false);
        assert!(
            !floating && tiles == vec![1, 2],
            "the plain native move: {state}"
        );
        let (floating, tiles, state) = journey(true);
        assert!(
            !floating && tiles == vec![1, 2],
            "window 1 floated only for its workspace's flag, the inventory reported it once \
             more, and macOS then moved it to a tiled workspace, where it still floats: {state}"
        );
    }

    /// The same window, a native-tabbed one: the user switches to its other tab, so the slot
    /// passes to that tab's window id. It still floats only for the flag, and tiles when macOS
    /// moves it to the tiled display.
    #[test]
    fn a_window_floating_for_the_flag_still_tiles_on_a_native_move_after_a_tab_switch() {
        let mut rig = Rig::new(2);
        let (left, right) = (rig.spaces[0], rig.spaces[1]);
        rig.float_workspace(left, true);
        rig.open(left, w(1), rect(100., 100., 600., 500.));
        rig.open(right, w(2), rect(1540., 100., 600., 500.));
        let _ = rig.layout();
        rig.tab_switch(w(1), w(11));
        let _ = rig.layout();
        assert!(rig.engine.is_window_floating(w(11)));
        rig.native_move(w(11), right);
        let _ = rig.layout();
        assert!(
            !rig.engine.is_window_floating(w(11)) && rig.tiles(right) == vec![2, 11],
            "the window floated only for its workspace's flag, its native tab changed, and \
             macOS then moved it to a tiled workspace, where it still floats: {}",
            rig.state(w(11))
        );
    }

    /// A native-tabbed window opens on a floating workspace, the user switches tabs, turns the
    /// workspace's floating off (everything tiles), then floats the window by hand and switches
    /// back to the first tab. It is a window the user floated, so a native move keeps it
    /// floating, as it does for the same journey without the tab switches.
    #[test]
    fn a_hand_float_keeps_floating_on_a_native_move_after_switching_tabs_back() {
        let journey = |tabs: bool| {
            let mut rig = Rig::new(2);
            let (left, right) = (rig.spaces[0], rig.spaces[1]);
            rig.float_workspace(left, true);
            rig.open(left, w(1), rect(100., 100., 600., 500.));
            rig.open(right, w(2), rect(1540., 100., 600., 500.));
            let _ = rig.layout();
            let mut window = w(1);
            if tabs {
                rig.tab_switch(w(1), w(11));
                window = w(11);
            }
            rig.float_workspace(left, false);
            let _ = rig.layout();
            assert!(
                !rig.engine.is_window_floating(window),
                "the flag is off: it tiles"
            );
            rig.toggle_window_floating(window);
            let _ = rig.layout();
            assert!(rig.engine.is_window_floating(window), "the user floated it");
            if tabs {
                rig.tab_switch(w(11), w(1));
                let _ = rig.layout();
                assert!(rig.engine.is_window_floating(w(1)), "the slot keeps floating");
            }
            rig.native_move(w(1), right);
            let _ = rig.layout();
            (
                rig.engine.is_window_floating(w(1)),
                rig.tiles(right),
                rig.state(w(1)),
            )
        };
        let (floating, tiles, state) = journey(false);
        assert!(
            floating && tiles == vec![2],
            "without tabs the hand float is already lost: {state}"
        );
        let (floating, tiles, state) = journey(true);
        assert!(
            floating && tiles == vec![2],
            "the user floated the window by hand on a tiled workspace; after switching back to \
             its first tab, a native move tiled it: {state}"
        );
    }

    /// An app rule floats the calculator's window. With its workspace's floating turned on once,
    /// it still floats for its rule, so it keeps floating when macOS moves it to the tiled
    /// display. Turning floating off tiles it, and a tiled window no longer floats for its rule:
    /// after turning floating on again it floats for the flag only, and tiles on the same move.
    #[test]
    fn an_app_rule_float_tiled_by_the_flag_tiles_on_a_native_move() {
        let journey = |flag: &[bool]| {
            let settings = VirtualWorkspaceSettings {
                app_rules: vec![crate::common::config::AppWorkspaceRule {
                    app_id: Some("com.example.calculator".into()),
                    floating: Some(true),
                    ..Default::default()
                }],
                ..VirtualWorkspaceSettings::default()
            };
            let mut rig = Rig::with_settings(2, &settings);
            let (left, right) = (rig.spaces[0], rig.spaces[1]);
            let calculator = WindowId::new(2, 5);
            let app = AppInfo {
                bundle_id: Some("com.example.calculator".into()),
                localized_name: Some("Calculator".into()),
            };
            rig.open(left, w(1), rect(100., 100., 600., 500.));
            rig.open(left, w(2), rect(100., 100., 600., 500.));
            rig.open_as(left, calculator, rect(300., 300., 300., 400.), Some(app));
            rig.open(right, w(3), rect(1540., 100., 600., 500.));
            let _ = rig.layout();
            assert!(
                rig.store.rule_floating(calculator) && rig.engine.is_window_floating(calculator)
            );
            for on in flag {
                rig.float_workspace(left, *on);
                let _ = rig.layout();
            }
            assert!(rig.engine.is_window_floating(calculator), "the workspace floats");
            rig.native_move(calculator, right);
            let _ = rig.layout();
            (
                rig.engine.is_window_floating(calculator),
                rig.tiles(right),
                rig.state(calculator),
            )
        };
        let (floating, tiles, state) = journey(&[true]);
        assert!(
            floating && tiles == vec![3],
            "after turning the flag on once: {state}"
        );
        let (floating, tiles, state) = journey(&[true, false, true]);
        assert!(
            !floating && tiles == vec![3, 5],
            "an app rule floats the window; its workspace's floating was turned on, off and on, \
             and a native move then kept it floating: {state}"
        );
    }

    /// Three displays: the left and right workspaces tile, the middle one floats. A window the
    /// user floated on the left is moved by macOS to the middle display, is laid out there, and
    /// is then moved on to the right display. It left a floating workspace for a tiled one, so
    /// it tiles, as it does for the same two steps made with move_window_to_workspace.
    #[test]
    fn a_hand_float_that_stayed_on_a_floating_workspace_tiles_when_macos_moves_it_on() {
        let mut rig = Rig::new(3);
        let (left, middle, right) = (rig.spaces[0], rig.spaces[1], rig.spaces[2]);
        rig.float_workspace(middle, true);
        rig.open(left, w(1), rect(100., 100., 600., 500.));
        rig.open(left, w(2), rect(100., 100., 600., 500.));
        rig.open(right, w(3), rect(2980., 100., 600., 500.));
        rig.toggle_window_floating(w(2));
        let _ = rig.layout();
        assert!(rig.engine.is_window_floating(w(2)) && rig.tiles(left) == vec![1]);

        rig.native_move(w(2), middle);
        let _ = rig.layout();
        assert!(
            rig.engine.is_window_floating(w(2)),
            "every window of a floating workspace floats"
        );
        rig.native_move(w(2), right);
        let _ = rig.layout();
        assert!(
            !rig.engine.is_window_floating(w(2)) && rig.tiles(right) == vec![2, 3],
            "window 2 was shown and laid out on a floating workspace, then macOS moved it to a \
             tiled one, where it still floats: {}",
            rig.state(w(2))
        );
    }

    /// One display and a floating workspace with three windows: 1 and 2 are fullscreen, 3 sits
    /// to one side. Every window can be brought into focus from every other with move_focus,
    /// whichever side window 3 is on.
    #[test]
    fn two_fullscreen_windows_and_a_third_on_a_floating_workspace_stay_reachable() {
        let mut failures = Vec::new();
        for (side, third) in [
            ("right", rect(900., 300., 400., 300.)),
            ("left", rect(100., 300., 400., 300.)),
        ] {
            let mut rig = Rig::new(1);
            let shown = rig.spaces[0];
            rig.float_workspace(shown, true);
            let frames = [
                rect(100., 100., 500., 400.),
                rect(700., 300., 500., 400.),
                third,
            ];
            for (index, frame) in frames.iter().enumerate() {
                rig.open(shown, w(index as u32 + 1), *frame);
            }
            let _ = rig.layout();
            for (index, frame) in frames.iter().enumerate() {
                rig.drag_to(w(index as u32 + 1), *frame);
            }
            let _ = rig.layout();
            for start in 1..=3 {
                assert_eq!(rig.reachable(w(start)), vec![1, 2, 3], "before fullscreen");
            }
            rig.fullscreen(w(1));
            rig.fullscreen(w(2));
            let laid_out = rig.layout();
            assert_eq!(laid_out[&w(1)], laid_out[&w(2)], "both fill the screen");
            for start in 1..=3 {
                let reached = rig.reachable(w(start));
                if reached != vec![1, 2, 3] {
                    failures.push(format!(
                        "window 3 on the {side}: from window {start} move_focus reaches only \
                         {reached:?}"
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "windows 1 and 2 are fullscreen on a floating workspace beside window 3, on the only \
             display, and a window cannot be brought into focus: {failures:#?}"
        );
    }

    /// One display and a tiled workspace whose three windows all float by hand, so there are no
    /// tiles: 1 and 2 share a centre and 3 sits to one side. Every window stays reachable from
    /// every other.
    #[test]
    fn three_hand_floats_two_sharing_a_centre_stay_reachable() {
        let mut failures = Vec::new();
        for (side, third) in [
            ("right", rect(900., 300., 400., 300.)),
            ("left", rect(100., 300., 400., 300.)),
        ] {
            let mut rig = Rig::new(1);
            let shown = rig.spaces[0];
            for index in 1..=3 {
                rig.open(shown, w(index), rect(100., 100., 600., 500.));
            }
            for index in 1..=3 {
                rig.toggle_window_floating(w(index));
            }
            let _ = rig.layout();
            rig.drag_to(w(1), rect(300., 200., 800., 500.));
            rig.drag_to(w(2), rect(400., 250., 600., 400.));
            rig.drag_to(w(3), third);
            let _ = rig.layout();
            assert!(rig.tiles(shown).is_empty());
            for start in 1..=3 {
                let reached = rig.reachable(w(start));
                if reached != vec![1, 2, 3] {
                    failures.push(format!(
                        "window 3 on the {side}: from window {start} move_focus reaches only \
                         {reached:?}"
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "three windows float by hand on a tiled workspace with no tiles, on the only \
             display; 1 and 2 share a centre, and a window cannot be brought into focus: \
             {failures:#?}"
        );
    }

    /// Three displays, each with a window; the middle workspace floats and holds two fullscreen
    /// windows. Both stay reachable from the neighbouring displays.
    #[test]
    fn two_fullscreen_windows_between_two_displays_stay_reachable() {
        let mut rig = Rig::new(3);
        let (left, middle, right) = (rig.spaces[0], rig.spaces[1], rig.spaces[2]);
        rig.float_workspace(middle, true);
        rig.open(middle, w(1), rect(W + 100., 200., 500., 400.));
        rig.open(middle, w(2), rect(W + 800., 250., 500., 400.));
        rig.open(left, w(3), rect(100., 100., 600., 500.));
        rig.open(right, w(4), rect(2. * W + 100., 100., 600., 500.));
        let _ = rig.layout();
        rig.fullscreen(w(1));
        rig.fullscreen(w(2));
        let laid_out = rig.layout();
        assert_eq!(laid_out[&w(1)], laid_out[&w(2)], "both fill the middle screen");

        let from_left = rig.reachable(w(3));
        let from_right = rig.reachable(w(4));
        assert!(
            from_left == vec![1, 2, 3, 4] && from_right == vec![1, 2, 3, 4],
            "windows 1 and 2 are fullscreen on the floating workspace of the middle display. \
             move_focus from window 3 (left display) reaches {from_left:?} and from window 4 \
             (right display) reaches {from_right:?}: one fullscreen window cannot be focused \
             from anywhere"
        );
    }

    /// One display and a floating workspace with three windows side by side. Nothing lies right
    /// of the rightmost window or left of the leftmost one, and there is no other display, so
    /// focus stays where it is. It must not jump to a window the other way.
    #[test]
    fn focus_stays_put_at_the_edge_of_a_floating_workspace() {
        let mut rig = Rig::new(1);
        let shown = rig.spaces[0];
        rig.float_workspace(shown, true);
        // Opened right to left, so the order they were opened in is not the order on screen.
        let frames = [
            rect(1000., 300., 300., 300.),
            rect(550., 300., 300., 300.),
            rect(100., 300., 300., 300.),
        ];
        for (index, frame) in frames.iter().enumerate() {
            rig.open(shown, w(index as u32 + 1), *frame);
        }
        let _ = rig.layout();
        for (index, frame) in frames.iter().enumerate() {
            rig.drag_to(w(index as u32 + 1), *frame);
        }
        let _ = rig.layout();
        assert_eq!(
            rig.press(w(2), Direction::Right),
            Some(w(1)),
            "the middle window's neighbours"
        );
        assert_eq!(
            rig.press(w(2), Direction::Left),
            Some(w(3)),
            "the middle window's neighbours"
        );

        let right_edge = rig.press(w(1), Direction::Right);
        let left_edge = rig.press(w(3), Direction::Left);
        assert!(
            right_edge.is_none_or(|window| window == w(1))
                && left_edge.is_none_or(|window| window == w(3)),
            "windows 3, 2, 1 stand left to right on a floating workspace, on the only display. \
             move_focus right from the rightmost window (1) gives {right_edge:?} and left from \
             the leftmost window (3) gives {left_edge:?}: focus jumps to a window on the other \
             side"
        );
    }
}

/// A config's workspace rules, reloaded the way the reactor reloads them, against the floating
/// flag's bookkeeping.
#[cfg(test)]
mod config_reload_floating_tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use crate::actor::app::{AppInfo, WindowId};
    use crate::common::collections::HashMap;
    use crate::common::config::Config;
    use crate::layout_engine::LayoutCommand;
    use crate::layout_engine::engine::{
        LayoutEngine, LayoutEvent, ResolvedWindow, WindowLayoutInfo,
    };
    use crate::model::VirtualWorkspaceId;
    use crate::model::app_rules::{AppRuleResult, WindowRuleContext};
    use crate::model::reactor::WindowState;
    use crate::model::window_store::WindowStore;
    use crate::sys::screen::SpaceId;

    const SCREEN: CGRect = CGRect {
        origin: CGPoint { x: 0., y: 0. },
        size: CGSize { width: 1440., height: 900. },
    };

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(pid: i32, idx: u32) -> WindowId { WindowId::new(pid, idx) }

    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        shown: SpaceId,
    }

    impl Rig {
        fn from_toml(toml: &str) -> Self {
            let config = Config::parse(toml).expect("valid initial config");
            assert!(config.validate().is_empty(), "{:?}", config.validate());
            let mut engine = LayoutEngine::new(&config.virtual_workspaces, &config.settings.layout);
            let mut store = WindowStore::default();
            let shown = SpaceId::new(1);
            engine.workspaces.ensure_visible_spaces(&[shown], 1, |_| None);
            let _ = engine.handle_event(&mut store, LayoutEvent::SpaceExposed(shown, SCREEN.size));
            Self { engine, store, shown }
        }

        /// Mirrors `Reactor::apply_config`.
        fn reload_toml(&mut self, toml: &str) {
            let new_config = Config::parse(toml).expect("valid reload config");
            let issues = new_config.validate();
            assert!(issues.is_empty(), "reload validation failed: {issues:?}");
            let plan = self
                .engine
                .workspaces()
                .plan_settings(&new_config.virtual_workspaces)
                .expect("plan_settings failed");
            self.engine.set_layout_settings(&new_config.settings.layout);
            self.engine.update_virtual_workspace_settings(
                &self.store,
                &new_config.virtual_workspaces,
                plan,
            );
        }

        /// Mirrors `Reactor::process_windows_for_app_rules`.
        fn process_windows_for_app_rules(
            &mut self,
            window_ids: Vec<WindowId>,
            app_info: AppInfo,
            reapply_effects: bool,
        ) {
            for wid in window_ids {
                let space = self.shown;
                let was_floating = self.engine.is_window_floating(wid);
                let title = self.store.window(wid).map(|s| s.info.title.clone());
                let size = self
                    .store
                    .window(wid)
                    .map(|s| s.frame_monotonic.size)
                    .unwrap_or(CGSize::new(600., 500.));
                let Ok(Some(AppRuleResult::Managed(effects))) =
                    self.engine.assign_window_with_app_info(
                        &mut self.store,
                        wid,
                        space,
                        WindowRuleContext {
                            app_bundle_id: app_info.bundle_id.as_deref(),
                            app_name: app_info.localized_name.as_deref(),
                            window_title: title.as_deref(),
                            ax_role: None,
                            ax_subrole: None,
                            window_tags: None,
                            initial_size: None,
                        },
                        reapply_effects,
                    )
                else {
                    continue;
                };
                if reapply_effects
                    || effects.source_workspace != Some(effects.workspace_id)
                    || was_floating != effects.should_float(was_floating)
                    || self.store.is_temporarily_unavailable(wid)
                {
                    let info = WindowLayoutInfo {
                        window_id: wid,
                        title,
                        ax_role: None,
                        ax_subrole: None,
                        is_resizable: true,
                        current_size: size,
                        min_size: None,
                        max_size: None,
                    };
                    let _ = self.engine.handle_event(
                        &mut self.store,
                        LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
                    );
                }
            }
        }

        fn open(&mut self, window: WindowId, frame: CGRect, app_id: Option<&str>) {
            let app_info = AppInfo {
                bundle_id: app_id.map(str::to_string),
                localized_name: app_id.map(str::to_string),
            };
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            let info = WindowLayoutInfo {
                window_id: window,
                title: Some("Window".into()),
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(self.shown, window.pid, vec![info], Some(app_info)),
            );
        }

        fn layout(&mut self) -> HashMap<WindowId, CGRect> {
            let store = &self.store;
            let frames: HashMap<WindowId, CGRect> = self
                .engine
                .calculate_layout_with_virtual_workspaces(
                    store,
                    self.shown,
                    SCREEN,
                    &Default::default(),
                    Default::default(),
                    |window| store.window(window).map(|state| state.frame_monotonic),
                    &[SCREEN],
                )
                .into_iter()
                .collect();
            for (window, frame) in &frames {
                if let Some(state) = self.store.window_mut(*window) {
                    state.frame_monotonic = *frame;
                }
            }
            frames
        }

        fn switch_workspace(&mut self, index: usize) {
            let _ = self.engine.handle_virtual_workspace_command(
                &mut self.store,
                self.shown,
                &LayoutCommand::SwitchToWorkspace(index),
            );
        }

        fn native_move_to(&mut self, window: WindowId, target_space: SpaceId) {
            self.engine.workspaces_mut().ensure_space_initialized(target_space);
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::SpaceExposed(target_space, SCREEN.size),
            );
            let (destination, _) = self.engine.ensure_active_workspace_info(target_space).unwrap();
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::WindowRemovedPreserveFloating(window),
            );
            assert!(self.engine.workspaces.assign_window_to_workspace(
                &mut self.store,
                target_space,
                window,
                destination
            ));
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowAdded(target_space, window));
        }

        fn ws_ids(&self) -> Vec<VirtualWorkspaceId> {
            self.engine.workspaces.workspace_ids(self.shown)
        }
    }

    /// A title change re-applies app rules (`reapply_app_rules_on_title_change`). That must not
    /// turn a window floating only for its workspace's flag into one floated by hand: a later
    /// native move to a tiled desktop tiles it.
    #[test]
    fn reapplying_app_rules_keeps_a_flag_float_tiling_on_a_native_move() {
        let toml = r#"
[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 2
workspace_names = ["one", "two"]
reapply_app_rules_on_title_change = true
workspace_rules = [{ workspace = "two", floating = true }]
"#;
        let mut rig = Rig::from_toml(toml);
        rig.switch_workspace(1); // "two" (floating)
        rig.open(w(1, 1), rect(100., 100., 600., 500.), Some("com.browser"));
        let _ = rig.layout();
        assert!(rig.engine.is_window_floating(w(1, 1)));
        assert!(!rig.engine.floating.floated_by_hand(w(1, 1)));

        // Title change triggers process_windows_for_app_rules(..., reapply_effects = true).
        rig.store.window_mut(w(1, 1)).unwrap().info.title = "New Tab".into();
        let app_info = AppInfo {
            bundle_id: Some("com.browser".into()),
            localized_name: Some("com.browser".into()),
        };
        rig.process_windows_for_app_rules(vec![w(1, 1)], app_info, true);
        assert!(
            !rig.engine.floating.floated_by_hand(w(1, 1)),
            "WindowObserved recorded a flag-floated window as floated by hand (no floating app \
             rule matched)"
        );

        // Native move to Space 2 (default active workspace "one" is tiled) must tile w(1, 1).
        let tiled_space = SpaceId::new(2);
        rig.native_move_to(w(1, 1), tiled_space);
        assert!(
            !rig.engine.is_window_floating(w(1, 1)),
            "flag-floated window stayed floating on tiled Space 2 after title change + native move"
        );
    }

    /// Turning a workspace's floating on leaves its minimised windows out of the active floating
    /// windows, as every other path does.
    #[test]
    fn turning_floating_on_leaves_a_minimised_window_inactive() {
        let tiled = r#"
[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 2
workspace_names = ["one", "two"]
"#;
        let floated = r#"
[settings.layout]
mode = "bsp"
[keys]
[virtual_workspaces]
default_workspace_count = 2
workspace_names = ["one", "two"]
workspace_rules = [{ workspace = "one", floating = true }]
"#;
        let mut rig = Rig::from_toml(tiled);
        rig.open(w(1, 1), rect(0., 0., 600., 500.), None);
        rig.open(w(1, 2), rect(100., 100., 600., 500.), None);
        let _ = rig.layout();

        rig.store.window_mut(w(1, 2)).unwrap().info.is_minimized = true;
        let _ = rig.engine.handle_event(&mut rig.store, LayoutEvent::WindowSuspended(w(1, 2)));
        assert!(rig.store.is_temporarily_unavailable(w(1, 2)));
        assert!(!rig.engine.floating_shown(&rig.store, rig.shown, w(1, 2)));

        rig.reload_toml(floated);
        let ws0 = rig.ws_ids()[0];
        let projected = rig.engine.projected_space_in(&rig.store, ws0, w(1, 2));
        let is_active = rig.engine.floating_shown(&rig.store, rig.shown, w(1, 2));
        let re_suspend = rig
            .engine
            .handle_event(&mut rig.store, LayoutEvent::WindowSuspended(w(1, 2)))
            .response
            .changed;
        // It stays in the workspace's layout, not taking part, as in origin/main's floating
        // layout, so it is on the display but not shown.
        assert!(
            !is_active && projected == Some(rig.shown) && !re_suspend,
            "minimised w(1, 2) on a newly floating workspace: is_active={is_active}, \
             projected_space_in={projected:?} (expected the shown display), \
             spurious_resuspend_changed={re_suspend}"
        );
    }
}

/// move_focus among floating windows: by position on a floating workspace, and over tiles a
/// cycle through the floating windows with Left and Right.
#[cfg(test)]
mod floating_focus_tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{LayoutMode, LayoutSettings, VirtualWorkspaceSettings};
    use crate::model::reactor::WindowState;

    const W: f64 = 1440.;
    const H: f64 = 900.;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    /// One display showing a bsp workspace.
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        space: SpaceId,
    }

    impl Rig {
        fn new() -> Self {
            let settings = LayoutSettings {
                mode: LayoutMode::Bsp,
                ..LayoutSettings::default()
            };
            let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
            let mut store = WindowStore::default();
            let space = SpaceId::new(1);
            engine.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
            let _ = engine
                .handle_event(&mut store, LayoutEvent::SpaceExposed(space, CGSize::new(W, H)));
            Self { engine, store, space }
        }

        fn open(&mut self, window: WindowId, frame: CGRect) {
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            let info = WindowLayoutInfo {
                window_id: window,
                title: None,
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(self.space, window.pid, vec![info], None),
            );
        }

        /// One layout pass, applied the way the reactor applies it.
        fn layout(&mut self) -> HashMap<WindowId, CGRect> {
            let screen = rect(0., 0., W, H);
            let store = &self.store;
            let frames: HashMap<WindowId, CGRect> = self
                .engine
                .calculate_layout_with_virtual_workspaces(
                    store,
                    self.space,
                    screen,
                    &Default::default(),
                    Default::default(),
                    |window| store.window(window).map(|state| state.frame_monotonic),
                    &[screen],
                )
                .into_iter()
                .collect();
            for (window, frame) in &frames {
                self.store.window_mut(*window).unwrap().frame_monotonic = *frame;
            }
            frames
        }

        fn command(&mut self, command: LayoutCommand) -> EventResponse {
            let frames: HashMap<SpaceId, CGRect> =
                [(self.space, rect(0., 0., W, H))].into_iter().collect();
            self.engine.handle_command(
                &mut self.store,
                Some(self.space),
                &[self.space],
                &frames,
                command,
            )
        }

        fn focus(&mut self, window: WindowId) {
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(self.space, window));
        }

        /// Turn the floating flag of the shown workspace on.
        fn float_workspace(&mut self, on: bool) {
            let command = LayoutCommand::SetWorkspaceFloating { workspace: None, floating: on };
            let _ =
                self.engine
                    .handle_virtual_workspace_command(&mut self.store, self.space, &command);
        }

        /// The user's `toggle_window_floating` on `window`.
        fn toggle_window_floating(&mut self, window: WindowId) {
            self.focus(window);
            let _ = self.command(LayoutCommand::ToggleWindowFloating);
        }

        /// The user drags a floating window to `frame`.
        fn drag_to(&mut self, window: WindowId, frame: CGRect) {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.store.window_mut(window).unwrap().frame_monotonic = frame;
            self.engine.store_floating_position(workspace, window, frame);
        }

        /// `move_focus` once from `from`.
        fn press(&mut self, from: WindowId, direction: Direction) -> Option<WindowId> {
            self.focus(from);
            self.command(LayoutCommand::MoveFocus(direction)).focus_window
        }

        /// The windows focus visits while `direction` is held from `from`, until it stays put.
        fn hold(&mut self, from: WindowId, direction: Direction, presses: usize) -> Vec<u32> {
            let mut path = vec![from.idx.get()];
            let mut at = from;
            for _ in 0..presses {
                match self.press(at, direction) {
                    Some(next) if next != at => {
                        path.push(next.idx.get());
                        at = next;
                    }
                    _ => break,
                }
            }
            path
        }

        /// Every window `move_focus` can bring focus to from `start`, over any presses.
        fn reachable(&mut self, start: WindowId) -> Vec<u32> {
            let mut seen = vec![start];
            let mut queue = vec![start];
            while let Some(at) = queue.pop() {
                for direction in [
                    Direction::Left,
                    Direction::Right,
                    Direction::Up,
                    Direction::Down,
                ] {
                    if let Some(next) = self.press(at, direction)
                        && !seen.contains(&next)
                    {
                        seen.push(next);
                        queue.push(next);
                    }
                }
            }
            let mut reached: Vec<_> = seen.into_iter().map(|window| window.idx.get()).collect();
            reached.sort();
            reached
        }
    }

    /// Four floating windows in a row on a floating workspace: 3 on the left, then 2 and 1
    /// almost on top of each other (window 1 half a point right of window 2, as two windows
    /// one pixel apart on a Retina display are), then 4 on the right. Holding Right from 3
    /// walks to 4 and stops, and every window reaches every other.
    #[test]
    fn floating_windows_half_a_point_apart_do_not_trap_focus() {
        let mut rig = Rig::new();
        rig.float_workspace(true);
        for idx in 1..=4 {
            rig.open(w(idx), rect(100. * f64::from(idx), 200., 300., 300.));
        }
        let _ = rig.layout();
        rig.drag_to(w(3), rect(50., 200., 300., 300.));
        rig.drag_to(w(2), rect(500., 200., 300., 300.));
        rig.drag_to(w(1), rect(500.5, 200., 300., 300.));
        rig.drag_to(w(4), rect(1000., 200., 300., 300.));
        let _ = rig.layout();

        let right = rig.hold(w(3), Direction::Right, 8);
        let left = rig.hold(w(4), Direction::Left, 8);
        let reached: Vec<_> = (1..=4).map(|idx| rig.reachable(w(idx))).collect();
        assert!(
            right == [3, 2, 1, 4] && left == [4, 1, 2, 3],
            "windows 3, 2, 1, 4 stand left to right on a floating workspace, 1 half a point \
             right of 2. Holding Right from 3 visits {right:?} and holding Left from 4 visits \
             {left:?}; from windows 1 to 4 move_focus reaches {reached:?}"
        );
        assert!(
            reached.iter().all(|reached| reached == &[1, 2, 3, 4]),
            "from windows 1 to 4 move_focus reaches {reached:?}"
        );
    }

    /// The same four windows floated by hand on a tiled workspace with no tiles: window 4 can
    /// be focused from window 3.
    #[test]
    fn hand_floats_half_a_point_apart_do_not_trap_focus() {
        let mut rig = Rig::new();
        for idx in 1..=4 {
            rig.open(w(idx), rect(100. * f64::from(idx), 200., 300., 300.));
        }
        for idx in 1..=4 {
            rig.toggle_window_floating(w(idx));
        }
        let _ = rig.layout();
        rig.drag_to(w(3), rect(50., 200., 300., 300.));
        rig.drag_to(w(2), rect(500., 200., 300., 300.));
        rig.drag_to(w(1), rect(500.5, 200., 300., 300.));
        rig.drag_to(w(4), rect(1000., 200., 300., 300.));
        let _ = rig.layout();

        let reached: Vec<_> = (1..=4).map(|idx| rig.reachable(w(idx))).collect();
        let right = rig.hold(w(3), Direction::Right, 8);
        assert!(
            reached.iter().all(|reached| reached == &[1, 2, 3, 4]),
            "windows 3, 2, 1, 4 float by hand left to right, 1 half a point right of 2. From \
             windows 1 to 4 move_focus reaches {reached:?}; holding Right from 3 visits {right:?}"
        );
    }

    /// One tile fills the screen. Two windows float over it: `centred` in the middle of the
    /// screen (where a window floated over tiles starts), so it shares the tile's centre, and
    /// `aside` to the left. Every window can be focused from every other, whichever ids the
    /// two floating windows have.
    #[test]
    fn a_floating_window_sharing_a_tiles_centre_stays_reachable() {
        let mut failures = Vec::new();
        for (centred, aside) in [
            (2, 3),
            (3, 2),
            (2, 4),
            (4, 2),
            (3, 5),
            (5, 3),
            (6, 7),
            (7, 6),
        ] {
            let mut rig = Rig::new();
            rig.open(w(1), rect(0., 0., 600., 500.));
            rig.open(w(centred), rect(100., 100., 400., 300.));
            rig.open(w(aside), rect(100., 100., 300., 300.));
            rig.toggle_window_floating(w(centred));
            rig.toggle_window_floating(w(aside));
            let _ = rig.layout();
            rig.drag_to(w(centred), rect(520., 300., 400., 300.));
            rig.drag_to(w(aside), rect(50., 100., 300., 300.));
            let frames = rig.layout();
            assert_eq!(frames[&w(1)].mid(), frames[&w(centred)].mid());
            assert!(
                rig.engine.is_window_floating(w(centred)) && !rig.engine.is_window_floating(w(1))
            );

            let mut all = vec![1, centred, aside];
            all.sort();
            for start in [1, centred, aside] {
                let reached = rig.reachable(w(start));
                if reached != all {
                    let from_aside = rig.press(w(aside), Direction::Right).map(|w| w.idx.get());
                    failures.push(format!(
                        "tile 1, floating {centred} at the tile's centre and floating {aside} to \
                         the left: from {start} move_focus reaches only {reached:?} (Right from \
                         {aside} gives {from_aside:?})"
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// One tile fills the screen and two windows float over its top corners, mirror images of
    /// each other. The tile's centre is nearer to each than the other floating window is, so
    /// geometry never offers one from the other; both can still be focused.
    #[test]
    fn floating_windows_over_a_tile_stay_reachable_when_the_tile_is_nearer() {
        let mut rig = Rig::new();
        for idx in 1..=3 {
            rig.open(w(idx), rect(0., 0., 600., 500.));
        }
        rig.toggle_window_floating(w(2));
        rig.toggle_window_floating(w(3));
        let _ = rig.layout();
        rig.drag_to(w(2), rect(30., 20., 640., 540.));
        rig.drag_to(w(3), rect(770., 20., 640., 540.));
        let _ = rig.layout();
        assert!(!rig.engine.is_window_floating(w(1)));

        let reached: Vec<_> = (1..=3).map(|idx| rig.reachable(w(idx))).collect();
        let presses: Vec<_> = (1..=3)
            .map(|idx| {
                [
                    Direction::Left,
                    Direction::Right,
                    Direction::Up,
                    Direction::Down,
                ]
                .map(|direction| rig.press(w(idx), direction).map(|w| w.idx.get()))
            })
            .collect();
        assert!(
            reached.iter().all(|reached| reached == &[1, 2, 3]),
            "tile 1 fills the screen; windows 2 and 3 float over its top left and top right. \
             From windows 1, 2 and 3 move_focus reaches {reached:?}. Left, Right, Up and Down \
             from each give {presses:?}"
        );
    }
}

/// Restores, restarts and moves that involve a floating workspace not on screen.
#[cfg(test)]
mod hidden_floating_workspace_tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::*;
    use crate::model::reactor::WindowState;
    use crate::sys::app::WindowInfo;
    use crate::sys::window_server::WindowServerId;

    pub(super) fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    pub(super) fn live_state(wid: WindowId, app_id: Option<&str>) -> WindowState {
        live_state_titled(app_id, &format!("win-{}", wid.idx.get()), 10_000 + wid.idx.get())
    }

    pub(super) fn live_state_titled(app_id: Option<&str>, title: &str, wsid: u32) -> WindowState {
        let frame = rect(100., 100., 400., 300.);
        WindowState {
            native_transient: false,
            info: WindowInfo {
                has_native_tabs: false,
                is_standard: true,
                is_root: true,
                is_minimized: false,
                is_resizable: true,
                min_size: None,
                max_size: None,
                title: title.to_owned(),
                frame,
                sys_id: Some(WindowServerId::new(wsid)),
                bundle_id: app_id.map(str::to_owned),
                path: None,
                ax_role: None,
                ax_subrole: None,
                ignores_mouse_events: false,
                automatic_float: None,
            },
            frame_monotonic: frame,
            is_manageable: true,
            manage_override: None,
            shows_installer: None,
            rule_floats: None,
            installer_questions: 0,
        }
    }

    pub(super) fn open_with_app_rule(
        eng: &mut LayoutEngine,
        st: &mut WindowStore,
        space: SpaceId,
        wid: WindowId,
        app_id: &str,
    ) {
        st.insert_window(wid, live_state(wid, Some(app_id)));
        let effects = match eng
            .assign_window_with_app_info(
                st,
                wid,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some(app_id),
                    ..Default::default()
                },
                false,
            )
            .unwrap()
            .unwrap()
        {
            crate::model::AppRuleResult::Managed(e) => e,
            other => panic!("expected managed, got {other:?}"),
        };
        let info = st.window(wid).unwrap().layout_info(wid);
        let _ = eng.handle_event(
            st,
            LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
        );
    }

    /// A hand float parked on a floating workspace, and absent from a tiled file restored onto
    /// that workspace, keeps floating.
    #[test]
    fn restore_tiled_file_keeps_unmatched_parked_hand_float() {
        let settings = VirtualWorkspaceSettings::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let (w1, w2, w_hand) = (WindowId::new(7, 1), WindowId::new(7, 2), WindowId::new(8, 3));
        let dir = tempfile::tempdir().unwrap();
        let tiled_file = dir.path().join("tiled_left.ron");
        {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
            );
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
            );
            let ws_l = eng.workspaces.active_workspace(left).unwrap();
            for w in [w1, w2] {
                st.insert_window(w, live_state(w, Some("com.example.App")));
                eng.workspaces.assign_window_to_workspace(&mut st, left, w, ws_l);
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w));
            }
            eng.save_current_layout(tiled_file.clone(), &st, Some(left)).unwrap();
        }

        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();
        assert!(eng.set_workspace_floating(&st, ws_l, true));
        for w in [w1, w2] {
            st.insert_window(w, live_state(w, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, left, w, ws_l);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w));
        }
        // Float w_hand by hand on tiled `right`, then park it on floating `left` without laying it out there.
        st.insert_window(w_hand, live_state(w_hand, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_hand, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w_hand));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(right, w_hand));
        let frames = crate::common::collections::HashMap::default();
        let _ = eng.handle_command(
            &mut st,
            Some(right),
            &[left, right],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
        eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
        assert!(eng.floating.floated_by_hand(w_hand));

        eng.restore_layout(
            tiled_file,
            RestoreRequest {
                scope: RestoreScope::Workspace,
                active_space: left,
                source: RestoreSource::SavedActiveSpace,
            },
            &[left, right],
            &mut st,
            &LayoutSettings::default(),
        )
        .unwrap();
        assert!(!eng.workspaces[ws_l].floating);
        assert!(
            eng.is_window_floating(w_hand),
            "unmatched hand float parked on floating workspace was tiled by restore_layout"
        );
    }

    /// An app-rule float on a floating workspace, absent from a tiled file restored onto that
    /// workspace, keeps floating.
    #[test]
    fn restore_tiled_file_keeps_unmatched_app_rule_float() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let space = SpaceId::new(900);
        let (w1, w2, w_calc) = (WindowId::new(7, 1), WindowId::new(7, 2), WindowId::new(8, 3));
        let dir = tempfile::tempdir().unwrap();
        let tiled_file = dir.path().join("tiled_app_rule.ron");
        {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
            );
            let ws0 = eng.workspaces.active_workspace(space).unwrap();
            for w in [w1, w2] {
                st.insert_window(w, live_state(w, Some("com.example.App")));
                eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws0);
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
            }
            eng.save_current_layout(tiled_file.clone(), &st, Some(space)).unwrap();
        }

        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let ws0 = eng.workspaces.active_workspace(space).unwrap();
        assert!(eng.set_workspace_floating(&st, ws0, true));
        for w in [w1, w2] {
            st.insert_window(w, live_state(w, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws0);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
        }
        open_with_app_rule(&mut eng, &mut st, space, w_calc, "com.apple.Calculator");
        assert!(st.rule_floating(w_calc) && eng.is_window_floating(w_calc));

        eng.restore_layout(
            tiled_file,
            RestoreRequest {
                scope: RestoreScope::Workspace,
                active_space: space,
                source: RestoreSource::SavedActiveSpace,
            },
            &[space],
            &mut st,
            &LayoutSettings::default(),
        )
        .unwrap();
        assert!(!eng.workspaces[ws0].floating);
        assert!(
            eng.is_window_floating(w_calc),
            "unmatched app-rule float (rule_floating={}) was tiled by restore_layout",
            st.rule_floating(w_calc)
        );
    }

    /// Restoring a Space leaves the windows of a hidden floating workspace off the Space.
    #[test]
    fn restore_space_leaves_hidden_floating_workspace_windows_inactive() {
        let settings = VirtualWorkspaceSettings::default();
        let space = SpaceId::new(900);
        let (w1, w_hidden) = (WindowId::new(7, 1), WindowId::new(7, 2));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("space_hidden_float.ron");
        {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
            );
            let ws_ids = eng.workspaces.workspace_ids(space);
            assert!(eng.set_workspace_floating(&st, ws_ids[1], true));
            for (ws, w) in [(ws_ids[0], w1), (ws_ids[1], w_hidden)] {
                st.insert_window(w, live_state(w, Some("com.example.App")));
                eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws);
                let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
            }
            eng.save_current_layout(file.clone(), &st, Some(space)).unwrap();
        }

        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let ws_ids = eng.workspaces.workspace_ids(space);
        for (ws, w) in [(ws_ids[0], w1), (ws_ids[1], w_hidden)] {
            st.insert_window(w, live_state(w, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, space, w, ws);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w));
        }

        eng.restore_layout(
            file,
            RestoreRequest {
                scope: RestoreScope::Space,
                active_space: space,
                source: RestoreSource::SavedActiveSpace,
            },
            &[space],
            &mut st,
            &LayoutSettings::default(),
        )
        .unwrap();
        assert_eq!(eng.workspaces.active_workspace(space), Some(ws_ids[0]));
        assert!(
            !eng.floating_shown(&st, space, w_hidden)
                && eng.projected_space_in(&st, ws_ids[1], w_hidden).is_none(),
            "hidden floating workspace window was marked active on visible space after restore_layout: \
             floating_shown={}, projected={:?}",
            eng.floating_shown(&st, space, w_hidden),
            eng.projected_space_in(&st, ws_ids[1], w_hidden)
        );
    }

    /// A reload that removes a floating app rule leaves a window on a hidden floating workspace
    /// off the Space.
    #[test]
    fn config_reload_removing_app_rule_leaves_hidden_floating_window_inactive() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            workspace: Some(WorkspaceSelector::Index(1)),
            floating: Some(true),
            ..Default::default()
        });
        let space = SpaceId::new(1);
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let ws_ids = eng.workspaces.workspace_ids(space);
        assert!(eng.set_workspace_floating(&st, ws_ids[1], true));
        let w_calc = WindowId::new(1, 1);
        open_with_app_rule(&mut eng, &mut st, space, w_calc, "com.apple.Calculator");
        assert!(!eng.floating_shown(&st, space, w_calc));

        // Config reload removes the app rule (mirrors Reactor::apply_config -> process_windows_for_app_rules).
        let mut updated = settings.clone();
        updated.app_rules.clear();
        let plan = eng.workspaces.plan_settings(&updated).unwrap();
        eng.update_virtual_workspace_settings(&st, &updated, plan);
        let was_floating = eng.is_window_floating(w_calc);
        let effects = match eng
            .assign_window_with_app_info(
                &mut st,
                w_calc,
                space,
                crate::model::WindowRuleContext {
                    app_bundle_id: Some("com.apple.Calculator"),
                    ..Default::default()
                },
                false,
            )
            .unwrap()
            .unwrap()
        {
            crate::model::AppRuleResult::Managed(e) => e,
            other => panic!("expected managed, got {other:?}"),
        };
        assert_ne!(was_floating, effects.should_float(was_floating));
        let info = st.window(w_calc).unwrap().layout_info(w_calc);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::WindowObserved(space, ResolvedWindow { info, effects }),
        );

        assert!(
            !eng.floating_shown(&st, space, w_calc)
                && eng.projected_space_in(&st, ws_ids[1], w_calc).is_none(),
            "removing app rule showed a window on a hidden floating workspace: floating_shown={}, projected={:?}",
            eng.floating_shown(&st, space, w_calc),
            eng.projected_space_in(&st, ws_ids[1], w_calc)
        );
    }

    /// A window sent to a hidden floating workspace without following it is off the Space.
    #[test]
    fn move_window_to_hidden_floating_workspace_leaves_window_inactive() {
        let settings = VirtualWorkspaceSettings::default();
        let space = SpaceId::new(1);
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[space], 1, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(space, CGSize::new(1440., 900.)),
        );
        let ws_ids = eng.workspaces.workspace_ids(space);
        assert!(eng.set_workspace_floating(&st, ws_ids[1], true));
        let w1 = WindowId::new(1, 1);
        st.insert_window(w1, live_state(w1, Some("com.example.App")));
        eng.workspaces.assign_window_to_workspace(&mut st, space, w1, ws_ids[0]);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(space, w1));

        let _ = eng.handle_virtual_workspace_command(
            &mut st,
            space,
            &LayoutCommand::MoveWindowToWorkspace {
                workspace: WorkspaceSelector::Index(1),
                follow: false,
                window_id: Some(w1.idx.get()),
            },
        );
        assert_eq!(st.workspace_for_window(w1), Some(ws_ids[1]));
        assert_eq!(eng.workspaces.active_workspace(space), Some(ws_ids[0]));
        assert!(
            !eng.floating_shown(&st, space, w1)
                && eng.projected_space_in(&st, ws_ids[1], w1).is_none()
                && eng.space_with_window(&st, w1).is_none(),
            "MoveWindowToWorkspace(follow=false) to hidden floating workspace marked window active: \
             floating_shown={}, projected={:?}, space_with_window={:?}",
            eng.floating_shown(&st, space, w1),
            eng.projected_space_in(&st, ws_ids[1], w1),
            eng.space_with_window(&st, w1)
        );
    }

    /// A hand float on a tiled workspace is still one after a restart: parked on a hidden
    /// floating desktop and moved back, it keeps floating.
    #[test]
    fn a_hand_float_on_a_tiled_workspace_keeps_its_record_across_a_restart() {
        let settings = VirtualWorkspaceSettings::default();
        let (left, right) = (SpaceId::new(900), SpaceId::new(901));
        let w_hand = WindowId::new(8, 3);
        let session = || {
            let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
            let mut st = WindowStore::default();
            eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
            );
            let _ = eng.handle_event(
                &mut st,
                LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
            );
            let ws_l = eng.workspaces.active_workspace(left).unwrap();
            let ws_r = eng.workspaces.active_workspace(right).unwrap();
            assert!(eng.set_workspace_floating(&st, ws_r, true));
            st.insert_window(w_hand, live_state(w_hand, Some("com.example.App")));
            eng.workspaces.assign_window_to_workspace(&mut st, left, w_hand, ws_l);
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));
            let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_hand));
            let frames = crate::common::collections::HashMap::default();
            let _ = eng.handle_command(
                &mut st,
                Some(left),
                &[left, right],
                &frames,
                LayoutCommand::ToggleWindowFloating,
            );
            eng.store_floating_position(ws_l, w_hand, rect(200., 200., 400., 300.));
            (eng, st)
        };
        let park_and_return = |eng: &mut LayoutEngine, st: &mut WindowStore| {
            let ws_l = eng.workspaces.active_workspace(left).unwrap();
            let ws_r = eng.workspaces.active_workspace(right).unwrap();
            let _ = eng.handle_event(st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
            eng.workspaces.assign_window_to_workspace(st, right, w_hand, ws_r);
            let _ = eng.handle_event(st, LayoutEvent::WindowRemovedPreserveFloating(w_hand));
            eng.workspaces.assign_window_to_workspace(st, left, w_hand, ws_l);
            let _ = eng.handle_event(st, LayoutEvent::WindowAdded(left, w_hand));
            eng.is_window_floating(w_hand)
        };

        let (mut no_restart_eng, mut no_restart_st) = session();
        assert!(
            park_and_return(&mut no_restart_eng, &mut no_restart_st),
            "control: without restart a hand float parked on hidden floating desktop stays floating on return"
        );

        let (saved_eng, saved_st) = session();
        let checkpoint = saved_eng.serialize_to_string(&saved_st);
        let mut eng = LayoutEngine::deserialize_from_str(&checkpoint).unwrap();
        eng.finish_loading(&settings, &LayoutSettings::default()).unwrap();
        let mut st = WindowStore::default();
        let live = live_state(w_hand, Some("com.example.App"));
        let (title, size, app_id) = (
            live.info.title.clone(),
            live.frame_monotonic.size,
            live.info.bundle_id.clone(),
        );
        st.insert_window(w_hand, live);
        assert!(eng.observe_window_for_persistence(
            &mut st,
            left,
            w_hand,
            Some(&title),
            size,
            app_id.as_deref(),
            None,
        ));
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(left, w_hand));

        let floated_after_restart = park_and_return(&mut eng, &mut st);
        assert!(
            floated_after_restart,
            "hand float on a TILED workspace lost by_hand across a restart, so parking it on a \
             hidden floating desktop later tiled it on return"
        );
    }

    /// An app-rule float tiled by hand floats only for the flag once its workspace floats, so
    /// macOS moving it to a tiled workspace tiles it.
    #[test]
    fn tiling_an_app_rule_float_by_hand_tiles_on_native_move_after_flag_on() {
        let mut settings = VirtualWorkspaceSettings::default();
        settings.app_rules.push(AppWorkspaceRule {
            app_id: Some("com.apple.Calculator".into()),
            floating: Some(true),
            ..Default::default()
        });
        let (left, right) = (SpaceId::new(1), SpaceId::new(2));
        let mut eng = LayoutEngine::new(&settings, &LayoutSettings::default());
        let mut st = WindowStore::default();
        eng.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(left, CGSize::new(1440., 900.)),
        );
        let _ = eng.handle_event(
            &mut st,
            LayoutEvent::SpaceExposed(right, CGSize::new(1440., 900.)),
        );
        let ws_l = eng.workspaces.active_workspace(left).unwrap();
        let ws_r = eng.workspaces.active_workspace(right).unwrap();
        let w_calc = WindowId::new(9, 1);

        open_with_app_rule(&mut eng, &mut st, left, w_calc, "com.apple.Calculator");
        assert!(eng.is_window_floating(w_calc) && st.rule_floating(w_calc));

        // User explicitly tiles Calculator via ToggleWindowFloating.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowFocused(left, w_calc));
        let frames = crate::common::collections::HashMap::default();
        let _ = eng.handle_command(
            &mut st,
            Some(left),
            &[left, right],
            &frames,
            LayoutCommand::ToggleWindowFloating,
        );
        assert!(!eng.is_window_floating(w_calc), "Calculator should now be tiled");

        // Workspace turns floating on (via config reload or toggle_workspace_floating).
        assert!(eng.set_workspace_floating(&st, ws_l, true));
        assert!(eng.is_window_floating(w_calc));

        // Native move to tiled `right`: should tile because Calculator only floated for the flag.
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowRemovedPreserveFloating(w_calc));
        eng.workspaces.assign_window_to_workspace(&mut st, right, w_calc, ws_r);
        let _ = eng.handle_event(&mut st, LayoutEvent::WindowAdded(right, w_calc));
        assert!(
            !eng.is_window_floating(w_calc),
            "app-rule float that was tiled by hand before its workspace floated stayed floating \
             after native move to a tiled workspace (floated_by_rule={})",
            eng.floating.floated_by_rule(w_calc)
        );
    }
}

// Directional focus between displays that show floating windows.
#[cfg(test)]
mod focus_crossing_tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{LayoutMode, LayoutSettings, VirtualWorkspaceSettings};
    use crate::model::reactor::WindowState;

    const W: f64 = 1440.;
    const H: f64 = 900.;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    /// Two displays side by side, each showing a bsp workspace.
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        left: SpaceId,
        right: SpaceId,
    }

    impl Rig {
        fn new() -> Self {
            let settings = LayoutSettings {
                mode: LayoutMode::Bsp,
                ..LayoutSettings::default()
            };
            let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
            let mut store = WindowStore::default();
            let (left, right) = (SpaceId::new(1), SpaceId::new(2));
            engine.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            for space in [left, right] {
                let _ = engine
                    .handle_event(&mut store, LayoutEvent::SpaceExposed(space, CGSize::new(W, H)));
            }
            Self { engine, store, left, right }
        }

        fn screens(&self) -> [(SpaceId, CGRect); 2] {
            [
                (self.left, rect(0., 0., W, H)),
                (self.right, rect(W, 0., W, H)),
            ]
        }

        fn open(&mut self, space: SpaceId, window: WindowId, frame: CGRect) {
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            let info = WindowLayoutInfo {
                window_id: window,
                title: None,
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(space, window.pid, vec![info], None),
            );
            self.layout();
        }

        /// One layout pass per display, applied the way the reactor applies it.
        fn layout(&mut self) {
            let all: Vec<CGRect> = self.screens().iter().map(|(_, screen)| *screen).collect();
            for (space, screen) in self.screens() {
                let store = &self.store;
                let frames: Vec<(WindowId, CGRect)> = self
                    .engine
                    .calculate_layout_with_virtual_workspaces(
                        store,
                        space,
                        screen,
                        &Default::default(),
                        Default::default(),
                        |window| store.window(window).map(|state| state.frame_monotonic),
                        &all,
                    )
                    .into_iter()
                    .collect();
                for (window, frame) in frames {
                    self.store.window_mut(window).unwrap().frame_monotonic = frame;
                }
            }
        }

        fn space_of(&self, window: WindowId) -> SpaceId {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.engine.workspaces[workspace].space
        }

        fn command(&mut self, space: SpaceId, command: LayoutCommand) -> EventResponse {
            let frames: HashMap<SpaceId, CGRect> = self.screens().into_iter().collect();
            self.engine.handle_command(
                &mut self.store,
                Some(space),
                &[self.left, self.right],
                &frames,
                command,
            )
        }

        fn focus(&mut self, window: WindowId) {
            let space = self.space_of(window);
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, window));
        }

        /// Make the workspace shown on `space` a floating one.
        fn float_workspace(&mut self, space: SpaceId) {
            let command = LayoutCommand::SetWorkspaceFloating {
                workspace: None,
                floating: true,
            };
            let _ = self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
        }

        /// The user's `toggle_window_floating` on `window`.
        fn toggle_window_floating(&mut self, window: WindowId) {
            self.focus(window);
            let space = self.space_of(window);
            let _ = self.command(space, LayoutCommand::ToggleWindowFloating);
            self.layout();
        }

        /// The user drags a floating window to `frame`.
        fn drag_to(&mut self, window: WindowId, frame: CGRect) {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.store.window_mut(window).unwrap().frame_monotonic = frame;
            self.engine.store_floating_position(workspace, window, frame);
            self.layout();
        }

        /// `move_focus` once from `from`: the window focus is on afterwards.
        fn press(&mut self, from: WindowId, direction: Direction) -> WindowId {
            self.focus(from);
            let space = self.space_of(from);
            let next = self.command(space, LayoutCommand::MoveFocus(direction)).focus_window;
            let next = next.unwrap_or(from);
            self.focus(next);
            self.layout();
            next
        }

        /// The windows focus is on after each of `presses` presses of `direction` from `from`.
        fn hold(&mut self, from: WindowId, direction: Direction, presses: usize) -> Vec<u32> {
            let mut at = from;
            (0..presses)
                .map(|_| {
                    at = self.press(at, direction);
                    at.idx.get()
                })
                .collect()
        }
    }

    /// A display that shows only hand-floated windows (no tile) must not swallow focus.
    ///
    /// `move_focus` towards such a display does not enter it: focus stays on the display it is
    /// on. Entering it would strand focus there, since from a hand float Left and Right only
    /// cycle through the display's floating windows, and Up and Down look for a tile it does not
    /// have.
    #[test]
    fn focus_does_not_get_stuck_on_a_display_that_shows_only_hand_floats() {
        let mut failures = Vec::new();
        for left_floats in [false, true] {
            for hand_floats in [1u32, 2] {
                let mut rig = Rig::new();
                if left_floats {
                    rig.float_workspace(rig.left);
                }
                rig.open(rig.left, w(1), rect(100., 100., 600., 500.));
                for index in 0..hand_floats {
                    rig.open(rig.right, w(2 + index), rect(W + 100., 100., 600., 500.));
                }
                for index in 0..hand_floats {
                    rig.toggle_window_floating(w(2 + index));
                    let x = W + 100. + 500. * index as f64;
                    rig.drag_to(w(2 + index), rect(x, 150., 400., 300.));
                }
                assert!((0..hand_floats).all(|i| rig.engine.is_window_floating(w(2 + i))));

                let right = rig.hold(w(1), Direction::Right, 2);
                let at = w(*right.last().unwrap());
                let back: Vec<_> = [
                    Direction::Left,
                    Direction::Left,
                    Direction::Up,
                    Direction::Down,
                ]
                .into_iter()
                .scan(at, |at, direction| {
                    *at = rig.press(*at, direction);
                    Some(at.idx.get())
                })
                .collect();
                if right != [1, 1] || back != [1, 1, 1, 1] {
                    failures.push(format!(
                        "left display {}, right display shows {hand_floats} hand float(s) and no \
                         tile: holding Right from window 1 visits {right:?}, then Left, Left, Up, \
                         Down visit {back:?} (expected [1, 1] and [1, 1, 1, 1])",
                        if left_floats { "floats" } else { "is tiled" },
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "focus crosses onto a display that shows only hand floats and cannot come back:\n{}",
            failures.join("\n")
        );
    }

    /// Focus enters a display the same way whatever its layout: it steps from the window last
    /// focused there in the direction of travel, and with nothing that way it takes the
    /// display's first window. The right display's floating workspace holds two windows side by
    /// side, so Right from the left display lands on the right-hand window when the left-hand one
    /// was focused last, and on the left-hand window (opened first) otherwise.
    #[test]
    fn crossing_onto_a_floating_display_steps_from_its_last_focused_window() {
        let mut failures = Vec::new();
        let mut scenes = 0;
        for (near, far) in [
            (2, 3),
            (3, 2),
            (2, 4),
            (4, 2),
            (3, 5),
            (5, 3),
            (2, 9),
            (9, 2),
        ] {
            for last in [near, far] {
                let mut rig = Rig::new();
                rig.float_workspace(rig.right);
                rig.open(rig.left, w(1), rect(100., 100., 600., 500.));
                rig.open(rig.right, w(near), rect(W + 100., 200., 400., 300.));
                rig.open(rig.right, w(far), rect(W + 800., 200., 400., 300.));
                rig.drag_to(w(near), rect(W + 100., 200., 400., 300.));
                rig.drag_to(w(far), rect(W + 800., 200., 400., 300.));
                rig.focus(w(last));

                scenes += 1;
                let landed = rig.press(w(1), Direction::Right);
                let expected = if last == near { far } else { near };
                if landed != w(expected) {
                    failures.push(format!(
                        "right display floats window {near} at its left and window {far} at its \
                         right, window {last} focused last there: Right from window 1 lands on \
                         window {} (expected {expected})",
                        landed.idx.get(),
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "crossing onto a floating display lands on the wrong window ({} of {scenes} scenes):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}

// Focus memory on floating workspaces across displays and switches, and the frames a switch keeps.
#[cfg(test)]
mod floating_focus_memory_tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{LayoutMode, LayoutSettings, VirtualWorkspaceSettings};
    use crate::model::reactor::WindowState;

    const W: f64 = 1440.;
    const H: f64 = 900.;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    /// Two displays side by side, each showing a bsp workspace.
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        left: SpaceId,
        right: SpaceId,
    }

    impl Rig {
        fn new() -> Self {
            let settings = LayoutSettings {
                mode: LayoutMode::Bsp,
                ..LayoutSettings::default()
            };
            let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
            let mut store = WindowStore::default();
            let (left, right) = (SpaceId::new(1), SpaceId::new(2));
            engine.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            for space in [left, right] {
                let _ = engine
                    .handle_event(&mut store, LayoutEvent::SpaceExposed(space, CGSize::new(W, H)));
            }
            Self { engine, store, left, right }
        }

        fn screens(&self) -> [(SpaceId, CGRect); 2] {
            [
                (self.left, rect(0., 0., W, H)),
                (self.right, rect(W, 0., W, H)),
            ]
        }

        fn open(&mut self, space: SpaceId, window: WindowId, frame: CGRect) {
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            let info = WindowLayoutInfo {
                window_id: window,
                title: None,
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(space, window.pid, vec![info], None),
            );
            self.layout();
        }

        /// One layout pass per display, applied the way the reactor applies it.
        fn layout(&mut self) {
            let all: Vec<CGRect> = self.screens().iter().map(|(_, screen)| *screen).collect();
            for (space, screen) in self.screens() {
                let store = &self.store;
                let frames: Vec<(WindowId, CGRect)> = self
                    .engine
                    .calculate_layout_with_virtual_workspaces(
                        store,
                        space,
                        screen,
                        &Default::default(),
                        Default::default(),
                        |window| store.window(window).map(|state| state.frame_monotonic),
                        &all,
                    )
                    .into_iter()
                    .collect();
                for (window, frame) in frames {
                    self.store.window_mut(window).unwrap().frame_monotonic = frame;
                }
            }
        }

        fn space_of(&self, window: WindowId) -> SpaceId {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.engine.workspaces[workspace].space
        }

        fn command(&mut self, space: SpaceId, command: LayoutCommand) -> EventResponse {
            let frames: HashMap<SpaceId, CGRect> = self.screens().into_iter().collect();
            self.engine.handle_command(
                &mut self.store,
                Some(space),
                &[self.left, self.right],
                &frames,
                command,
            )
        }

        /// A focus event for `window`: the user clicked it, or macOS focused it.
        fn focus(&mut self, window: WindowId) {
            let space = self.space_of(window);
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, window));
        }

        /// Make the workspace shown on `space` a floating one.
        fn float_workspace(&mut self, space: SpaceId) {
            let command = LayoutCommand::SetWorkspaceFloating {
                workspace: None,
                floating: true,
            };
            let _ = self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
        }

        /// The user's `toggle_window_floating` on `window`.
        fn toggle_window_floating(&mut self, window: WindowId) {
            self.focus(window);
            let space = self.space_of(window);
            let _ = self.command(space, LayoutCommand::ToggleWindowFloating);
            self.layout();
        }

        /// The user drags a floating window to `frame`.
        fn drag_to(&mut self, window: WindowId, frame: CGRect) {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.store.window_mut(window).unwrap().frame_monotonic = frame;
            self.engine.store_floating_position(workspace, window, frame);
            self.layout();
        }

        /// `move_focus` once from `from`: the window focus is on afterwards.
        fn press(&mut self, from: WindowId, direction: Direction) -> WindowId {
            self.focus(from);
            let space = self.space_of(from);
            let next = self.command(space, LayoutCommand::MoveFocus(direction)).focus_window;
            let next = next.unwrap_or(from);
            self.focus(next);
            self.layout();
            next
        }

        /// `space` switches to its second workspace and back, the way the reactor carries a
        /// switch out: the answer's focus window is committed and then gets its focus event.
        /// Returns the window focus is given to on the way back.
        fn switch_away_and_back(&mut self, space: SpaceId) -> Option<WindowId> {
            let mut focused = None;
            for workspace in [1, 0] {
                let command = LayoutCommand::SwitchToWorkspace(workspace);
                let response =
                    self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
                self.layout();
                focused = response.focus_window;
                if let Some(window) = focused {
                    self.engine.commit_workspace_focus(&mut self.store, space, Some(window));
                    self.focus(window);
                }
            }
            focused
        }

        /// The right display floats windows 2, 3 and 4 in a row from left to right, opened in
        /// that order; the left display holds window 1.
        fn with_a_floating_row_on_the_right() -> Self {
            let mut rig = Rig::new();
            rig.float_workspace(rig.right);
            rig.open(rig.left, w(1), rect(100., 100., 600., 500.));
            for (index, id) in [2u32, 3, 4].into_iter().enumerate() {
                let frame = rect(W + 100. + 450. * index as f64, 200., 300., 300.);
                rig.open(rig.right, w(id), frame);
                rig.drag_to(w(id), frame);
            }
            rig
        }
    }

    /// The rule for entering the row: step from the window focused last there in the direction
    /// of travel; with nothing that way, take the display's first window.
    fn expected_entry(last: u32) -> u32 {
        match last {
            2 => 3,
            3 => 4,
            _ => 2,
        }
    }

    /// Focus enters a floating display from the window that was focused last *on that display*,
    /// whatever has been focused since on other displays, the window the key is pressed on
    /// included.
    #[test]
    fn crossing_onto_a_floating_display_remembers_the_window_focused_last_there() {
        let mut failures = Vec::new();
        let mut scenes = 0;
        for scene in [
            "both displays float",
            "a hand float was focused on the left display since",
        ] {
            for last in [2u32, 3, 4] {
                let mut rig = Rig::with_a_floating_row_on_the_right();
                if scene == "both displays float" {
                    rig.float_workspace(rig.left);
                } else {
                    rig.open(rig.left, w(5), rect(200., 200., 400., 300.));
                    rig.toggle_window_floating(w(5));
                    assert!(rig.engine.is_window_floating(w(5)));
                    assert!(!rig.engine.is_window_floating(w(1)));
                }
                // The user works on the right display, and its window `last` is focused last.
                rig.focus(w(last));
                if scene != "both displays float" {
                    rig.focus(w(5));
                }
                scenes += 1;
                // `press` focuses window 1 first: the user is back on the left display.
                let landed = rig.press(w(1), Direction::Right).idx.get();
                let expected = expected_entry(last);
                if landed != expected {
                    failures.push(format!(
                        "{scene}; the right display floats windows 2, 3, 4 from left to right, \
                         window {last} focused last there: Right from window 1 lands on window \
                         {landed} (expected {expected})"
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "crossing onto a floating display forgets the window focused last there ({} of \
             {scenes} scenes):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// A floating workspace that is switched away from and back gives focus to the window that
    /// was focused last on it, by a focus event as well as by a switch.
    #[test]
    fn a_floating_workspace_gets_its_last_focused_window_back_after_a_switch() {
        let mut failures = Vec::new();
        for scene in [
            "an earlier switch",
            "focused as a tile before the workspace floated",
        ] {
            let mut rig = Rig::new();
            let space = rig.left;
            if scene == "an earlier switch" {
                rig.float_workspace(space);
            }
            rig.open(space, w(1), rect(100., 200., 400., 300.));
            rig.open(space, w(2), rect(700., 200., 400., 300.));
            rig.focus(w(1));
            if scene == "an earlier switch" {
                let back = rig.switch_away_and_back(space);
                assert_eq!(
                    back,
                    Some(w(1)),
                    "the first switch returns to the focused window"
                );
            } else {
                rig.float_workspace(space);
            }
            // The user clicks window 2, then leaves the workspace and returns.
            rig.focus(w(2));
            let back = rig.switch_away_and_back(space);
            if back != Some(w(2)) {
                failures.push(format!(
                    "{scene}: window 2 was focused last on the floating workspace, and the \
                     switch back focuses {:?} (expected window 2)",
                    back.map(|window| window.idx.get())
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "a floating workspace forgets its last focused window across a switch:\n{}",
            failures.join("\n")
        );
    }

    /// A fullscreen window on a floating workspace that is minimised while the workspace is
    /// switched away from and back keeps the floating frame it leaves fullscreen to. Before a
    /// switch the reactor stores the frames of the workspace's floating windows
    /// (`store_current_floating_positions`); a window that is not shown keeps the frame it had.
    #[test]
    fn a_minimised_fullscreen_window_keeps_its_floating_frame_over_a_switch() {
        let mut rig = Rig::new();
        let space = rig.left;
        rig.float_workspace(space);
        let frame = rect(200., 150., 500., 400.);
        rig.open(space, w(1), frame);
        rig.open(space, w(2), rect(800., 150., 500., 400.));
        rig.drag_to(w(1), frame);
        rig.focus(w(1));
        let _ = rig.command(space, LayoutCommand::ToggleFullscreen);
        rig.layout();
        assert_eq!(
            rig.store.window(w(1)).unwrap().frame_monotonic,
            rect(0., 0., W, H),
            "window 1 is fullscreen"
        );
        // The user minimises it.
        rig.store.window_mut(w(1)).unwrap().info.is_minimized = true;
        assert!(rig.store.is_temporarily_unavailable(w(1)));
        let _ = rig.engine.handle_event(&mut rig.store, LayoutEvent::WindowSuspended(w(1)));
        rig.layout();
        // The reactor's `store_current_floating_positions`, then the switch away and back.
        let floating: Vec<(WindowId, CGRect)> = rig
            .engine
            .workspaces
            .windows_in_active_workspace(&rig.store, space)
            .into_iter()
            .filter(|&window| rig.engine.is_window_floating(window))
            .filter_map(|window| {
                rig.store.window(window).map(|state| (window, state.frame_monotonic))
            })
            .collect();
        rig.engine.store_floating_window_positions(&rig.store, space, &floating);
        rig.switch_away_and_back(space);
        // It comes back from the Dock and leaves fullscreen.
        rig.store.window_mut(w(1)).unwrap().info.is_minimized = false;
        let _ = rig.engine.handle_event(&mut rig.store, LayoutEvent::WindowAdded(space, w(1)));
        rig.layout();
        rig.focus(w(1));
        let _ = rig.command(space, LayoutCommand::ToggleFullscreen);
        rig.layout();
        let left_at = rig.store.window(w(1)).unwrap().frame_monotonic;
        assert_eq!(
            left_at, frame,
            "window 1 was dragged to {frame:?}, went fullscreen, was minimised over a workspace \
             switch and left fullscreen: it lands on {left_at:?} (expected its own frame)"
        );
    }

    /// A floating display nobody has focused yet (windows found at startup) is entered by
    /// stepping from its first window in the direction of travel.
    #[test]
    fn crossing_onto_an_unfocused_floating_display_steps_from_its_first_window() {
        let mut rig = Rig::with_a_floating_row_on_the_right();
        let landed = rig.press(w(1), Direction::Right).idx.get();
        assert_eq!(
            landed, 3,
            "the right display floats windows 2, 3, 4 from left to right and none was focused: \
             Right from window 1 lands on window {landed} (expected 3)"
        );
    }
}

/// Focus over floats and the flag going off, the verifier's checks with their assertions as
/// written; each holds on origin/main with the floating layout in place of the flag.
#[cfg(test)]
mod verify_9_focus_repros {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{LayoutMode, LayoutSettings, VirtualWorkspaceSettings};
    use crate::model::reactor::WindowState;

    const W: f64 = 1440.;
    const H: f64 = 900.;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    /// Two displays side by side, each showing a bsp workspace.
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        left: SpaceId,
        right: SpaceId,
    }

    impl Rig {
        fn new() -> Self {
            let settings = LayoutSettings {
                mode: LayoutMode::Bsp,
                ..LayoutSettings::default()
            };
            let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
            let mut store = WindowStore::default();
            let (left, right) = (SpaceId::new(1), SpaceId::new(2));
            engine.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            for space in [left, right] {
                let _ = engine
                    .handle_event(&mut store, LayoutEvent::SpaceExposed(space, CGSize::new(W, H)));
            }
            Self { engine, store, left, right }
        }

        fn screens(&self) -> [(SpaceId, CGRect); 2] {
            [
                (self.left, rect(0., 0., W, H)),
                (self.right, rect(W, 0., W, H)),
            ]
        }

        fn open(&mut self, space: SpaceId, window: WindowId, frame: CGRect) {
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            let info = WindowLayoutInfo {
                window_id: window,
                title: None,
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(space, window.pid, vec![info], None),
            );
            self.layout();
        }

        /// One layout pass per display, applied the way the reactor applies it.
        fn layout(&mut self) {
            let all: Vec<CGRect> = self.screens().iter().map(|(_, screen)| *screen).collect();
            for (space, screen) in self.screens() {
                let store = &self.store;
                let frames: Vec<(WindowId, CGRect)> = self
                    .engine
                    .calculate_layout_with_virtual_workspaces(
                        store,
                        space,
                        screen,
                        &Default::default(),
                        Default::default(),
                        |window| store.window(window).map(|state| state.frame_monotonic),
                        &all,
                    )
                    .into_iter()
                    .collect();
                for (window, frame) in frames {
                    self.store.window_mut(window).unwrap().frame_monotonic = frame;
                }
            }
        }

        fn space_of(&self, window: WindowId) -> SpaceId {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.engine.workspaces[workspace].space
        }

        fn command(&mut self, space: SpaceId, command: LayoutCommand) -> EventResponse {
            let frames: HashMap<SpaceId, CGRect> = self.screens().into_iter().collect();
            self.engine.handle_command(
                &mut self.store,
                Some(space),
                &[self.left, self.right],
                &frames,
                command,
            )
        }

        /// A focus event for `window`: the user clicked it, or macOS focused it.
        fn focus(&mut self, window: WindowId) {
            let space = self.space_of(window);
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, window));
        }

        /// Make the workspace shown on `space` a floating one.
        fn float_workspace(&mut self, space: SpaceId) {
            let command = LayoutCommand::SetWorkspaceFloating {
                workspace: None,
                floating: true,
            };
            let _ = self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
        }

        /// The user's `toggle_window_floating` on `window`.
        fn toggle_window_floating(&mut self, window: WindowId) {
            self.focus(window);
            let space = self.space_of(window);
            let _ = self.command(space, LayoutCommand::ToggleWindowFloating);
            self.layout();
        }

        /// The user drags a floating window to `frame`.
        fn drag_to(&mut self, window: WindowId, frame: CGRect) {
            let workspace = self.store.workspace_for_window(window).unwrap();
            self.store.window_mut(window).unwrap().frame_monotonic = frame;
            self.engine.store_floating_position(workspace, window, frame);
            self.layout();
        }

        /// `space` switches to its second workspace and back, the way the reactor carries a
        /// switch out: the answer's focus window is committed and then gets its focus event.
        /// Returns the window focus is given to on the way back.
        fn switch_away_and_back(&mut self, space: SpaceId) -> Option<WindowId> {
            let mut focused = None;
            for workspace in [1, 0] {
                let command = LayoutCommand::SwitchToWorkspace(workspace);
                let response =
                    self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
                self.layout();
                focused = response.focus_window;
                if let Some(window) = focused {
                    self.engine.commit_workspace_focus(&mut self.store, space, Some(window));
                    self.focus(window);
                }
            }
            focused
        }

        /// `space` switches to the workspace at `index`, the way the reactor carries a switch
        /// out: the answer's focus window is committed and then gets its focus event.
        fn switch_to(&mut self, space: SpaceId, index: usize) -> Option<WindowId> {
            let command = LayoutCommand::SwitchToWorkspace(index);
            let response =
                self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
            if let Some(window) = response.focus_window {
                self.engine.commit_workspace_focus(&mut self.store, space, Some(window));
                self.focus(window);
            }
            response.focus_window
        }

        /// Turn the floating flag of the workspace shown on `space` off again.
        fn tile_workspace(&mut self, space: SpaceId) {
            let command = LayoutCommand::SetWorkspaceFloating {
                workspace: None,
                floating: false,
            };
            let _ = self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
        }

        /// `toggle_focus_floating` pressed while `from` has focus: the window it answers.
        fn toggle_focus_floating(&mut self, from: WindowId) -> Option<WindowId> {
            self.focus(from);
            let space = self.space_of(from);
            self.command(space, LayoutCommand::ToggleFocusFloating).focus_window
        }
    }

    /// The left display tiles window 1 and floats window 2 over it by hand; the right display
    /// shows a floating workspace with window 3.
    fn a_float_over_tiles_beside_a_floating_workspace() -> Rig {
        let mut rig = Rig::new();
        rig.float_workspace(rig.right);
        rig.open(rig.left, w(1), rect(0., 0., 700., 800.));
        rig.open(rig.left, w(2), rect(100., 100., 400., 300.));
        rig.toggle_window_floating(w(2));
        rig.drag_to(w(2), rect(100., 100., 400., 300.));
        rig.open(rig.right, w(3), rect(W + 200., 200., 400., 300.));
        rig.drag_to(w(3), rect(W + 200., 200., 400., 300.));
        rig
    }

    /// toggle_focus_floating from a tile goes to the window floating over those tiles, and
    /// pressed again comes back to the tile, as on origin/main, even after a click on another
    /// display's floating workspace.
    #[test]
    fn toggle_focus_floating_from_a_tile_goes_to_the_float_over_those_tiles() {
        let mut failures = Vec::new();
        for clicks in [&[2u32, 3, 1][..], &[3, 1], &[3, 2, 3, 1]] {
            let mut rig = a_float_over_tiles_beside_a_floating_workspace();
            for &id in clicks {
                rig.focus(w(id));
            }
            let first = rig.toggle_focus_floating(w(1));
            if first != Some(w(2)) {
                failures.push(format!(
                    "clicks {clicks:?}, then toggle_focus_floating on tile 1: it answers {:?} \
                     (origin/main: window 2, the float over the tiles)",
                    first.map(|window| window.idx.get())
                ));
                continue;
            }
            let back = rig.toggle_focus_floating(w(2));
            if back != Some(w(1)) {
                failures.push(format!(
                    "clicks {clicks:?}: pressed again on window 2 it answers {:?} (origin/main: \
                     tile 1)",
                    back.map(|window| window.idx.get())
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "toggle_focus_floating leaves the display for a floating workspace's window ({} of 3 \
             scenes):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// The same on one display: a window of the floating workspace hidden when the key is
    /// pressed is never the answer.
    #[test]
    fn toggle_focus_floating_never_answers_a_window_of_a_hidden_floating_workspace() {
        let mut rig = Rig::new();
        let left = rig.left;
        rig.open(left, w(1), rect(0., 0., 700., 800.));
        rig.open(left, w(2), rect(100., 100., 400., 300.));
        rig.toggle_window_floating(w(2));
        rig.focus(w(1));
        // The second workspace floats and holds window 3; the user clicks it there.
        rig.switch_to(left, 1);
        rig.float_workspace(left);
        rig.open(left, w(3), rect(200., 200., 400., 300.));
        rig.focus(w(3));
        let returned = rig.switch_to(left, 0);
        assert_eq!(returned, Some(w(1)), "setup: the switch back returns to tile 1");
        let shown = rig.engine.workspaces.active_workspace(left);
        let answer = rig.toggle_focus_floating(w(1));
        let hidden = answer.is_some_and(|window| rig.store.workspace_for_window(window) != shown);
        assert!(
            answer == Some(w(2)) && !hidden,
            "toggle_focus_floating on tile 1 answers {:?}{} (origin/main: window 2, the float \
             over the tiles)",
            answer.map(|window| window.idx.get()),
            if hidden {
                ", a window of the hidden floating workspace"
            } else {
                ""
            }
        );
    }

    /// A tiled workspace switched away from and back gets the focus origin/main gave it: a
    /// window floating over tiles is never the workspace's last focus, so the switch returns to
    /// the tile focused before it.
    #[test]
    fn a_switch_back_to_tiles_focuses_what_origin_main_did_after_a_float_had_focus() {
        let mut rig = Rig::new();
        let left = rig.left;
        rig.open(left, w(1), rect(0., 0., 700., 800.));
        rig.open(left, w(2), rect(700., 0., 700., 800.));
        rig.open(left, w(3), rect(100., 100., 400., 300.));
        rig.toggle_window_floating(w(3));
        rig.focus(w(1));
        rig.focus(w(3));
        let returned = rig.switch_away_and_back(left);
        assert_eq!(
            returned.map(|window| window.idx.get()),
            Some(1),
            "tile 1 was focused, then the float over the tiles (window 3); after a switch away \
             and back origin/main focuses tile 1"
        );
    }

    /// Turning a floating workspace's flag off tiles its windows in an arrangement that follows
    /// the order they were opened in, as leaving origin/main's floating layout did: the window
    /// opened first takes the first tile, and bsp stacks the others beside it, the one opened
    /// last on top.
    #[test]
    fn turning_the_flag_off_tiles_windows_in_the_order_they_opened() {
        let mut failures = Vec::new();
        let orders = [[1u32, 2, 3], [3, 1, 2], [2, 3, 1], [3, 2, 1]];
        for opening in orders {
            let mut rig = Rig::new();
            let left = rig.left;
            rig.float_workspace(left);
            for id in opening {
                let frame = rect(50. + 300. * id as f64, 100., 280., 300.);
                rig.open(left, w(id), frame);
                rig.drag_to(w(id), frame);
            }
            rig.tile_workspace(left);
            let mut frames: Vec<(u32, CGRect)> = opening
                .into_iter()
                .map(|id| (id, rig.store.window(w(id)).unwrap().frame_monotonic))
                .collect();
            frames.sort_by(|a, b| {
                (a.1.origin.x, a.1.origin.y).partial_cmp(&(b.1.origin.x, b.1.origin.y)).unwrap()
            });
            let tiled: Vec<u32> = frames.iter().map(|(id, _)| *id).collect();
            // origin/main: opened first on the left, then top to bottom the last and the second.
            let expected = vec![opening[0], opening[2], opening[1]];
            if tiled != expected {
                failures.push(format!(
                    "opened {opening:?}: tiled left, top right, bottom right as {tiled:?} \
                     (origin/main: {expected:?})"
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "turning the flag off ignores the order the windows opened in ({} of 4 scenes):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}

/// Tiling order, selection and focus around the floating flag: the verifier's checks with their
/// assertions as written.
#[cfg(test)]
mod verify_10_focus_repros {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{LayoutMode, LayoutSettings, VirtualWorkspaceSettings};
    use crate::model::reactor::WindowState;

    const W: f64 = 1440.;
    const H: f64 = 900.;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    fn id(window: Option<WindowId>) -> Option<u32> { window.map(|window| window.idx.get()) }

    /// Two displays side by side, each showing a workspace of the same tiling layout.
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        left: SpaceId,
        right: SpaceId,
    }

    impl Rig {
        fn new(mode: LayoutMode) -> Self {
            let settings = LayoutSettings {
                mode,
                ..LayoutSettings::default()
            };
            let mut engine = LayoutEngine::new(&VirtualWorkspaceSettings::default(), &settings);
            let mut store = WindowStore::default();
            let (left, right) = (SpaceId::new(1), SpaceId::new(2));
            engine.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            for space in [left, right] {
                let _ = engine
                    .handle_event(&mut store, LayoutEvent::SpaceExposed(space, CGSize::new(W, H)));
            }
            Self { engine, store, left, right }
        }

        fn screens(&self) -> [(SpaceId, CGRect); 2] {
            [
                (self.left, rect(0., 0., W, H)),
                (self.right, rect(W, 0., W, H)),
            ]
        }

        /// A window opens on `space`; `focus` says whether macOS gives it focus, as it does
        /// for a window the user opens.
        fn open(&mut self, space: SpaceId, idx: u32, focus: bool) {
            let window = w(idx);
            let x = if space == self.left { 0. } else { W };
            let frame = rect(x + 40. + 150. * idx as f64, 60. + 40. * idx as f64, 280., 300.);
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            let info = WindowLayoutInfo {
                window_id: window,
                title: None,
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(space, window.pid, vec![info], None),
            );
            self.layout();
            if self.engine.is_window_floating(window) {
                let workspace = self.store.workspace_for_window(window).unwrap();
                self.store.window_mut(window).unwrap().frame_monotonic = frame;
                self.engine.store_floating_position(workspace, window, frame);
                self.layout();
            }
            if focus {
                self.focus(idx);
            }
        }

        /// One layout pass per display, applied the way the reactor applies it.
        fn layout(&mut self) {
            let all: Vec<CGRect> = self.screens().iter().map(|(_, screen)| *screen).collect();
            for (space, screen) in self.screens() {
                let store = &self.store;
                let frames: Vec<(WindowId, CGRect)> = self
                    .engine
                    .calculate_layout_with_virtual_workspaces(
                        store,
                        space,
                        screen,
                        &Default::default(),
                        Default::default(),
                        |window| store.window(window).map(|state| state.frame_monotonic),
                        &all,
                    )
                    .into_iter()
                    .collect();
                for (window, frame) in frames {
                    self.store.window_mut(window).unwrap().frame_monotonic = frame;
                }
            }
        }

        fn space_of(&self, idx: u32) -> SpaceId {
            let workspace = self.store.workspace_for_window(w(idx)).unwrap();
            self.engine.workspaces[workspace].space
        }

        fn command(&mut self, space: SpaceId, command: LayoutCommand) -> EventResponse {
            let frames: HashMap<SpaceId, CGRect> = self.screens().into_iter().collect();
            let response = self.engine.handle_command(
                &mut self.store,
                Some(space),
                &[self.left, self.right],
                &frames,
                command,
            );
            self.layout();
            response
        }

        /// A focus event for the window: the user clicked it, or macOS focused it.
        fn focus(&mut self, idx: u32) {
            let space = self.space_of(idx);
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, w(idx)));
        }

        /// Turn the floating flag of the workspace shown on `space` on or off.
        fn flag(&mut self, space: SpaceId, on: bool) {
            let command = LayoutCommand::SetWorkspaceFloating { workspace: None, floating: on };
            let _ = self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
        }

        /// The user closes the window.
        fn close(&mut self, idx: u32) {
            let _ = self.engine.handle_event(&mut self.store, LayoutEvent::WindowRemoved(w(idx)));
            self.store.remove_window(w(idx));
            self.layout();
        }

        /// The user minimises the window.
        fn minimise(&mut self, idx: u32) {
            self.store.window_mut(w(idx)).unwrap().info.is_minimized = true;
            let _ = self.engine.handle_event(&mut self.store, LayoutEvent::WindowSuspended(w(idx)));
            self.layout();
        }

        /// The user's `toggle_window_floating` on the window.
        fn toggle_window_floating(&mut self, idx: u32) {
            self.focus(idx);
            let space = self.space_of(idx);
            let _ = self.command(space, LayoutCommand::ToggleWindowFloating);
        }

        /// `space` switches to the workspace at `index`, the way the reactor carries a switch
        /// out: the answer's focus window is committed and then gets its focus event.
        fn switch_to(&mut self, space: SpaceId, index: usize) -> Option<WindowId> {
            let command = LayoutCommand::SwitchToWorkspace(index);
            let response =
                self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
            if let Some(window) = response.focus_window {
                self.engine.commit_workspace_focus(&mut self.store, space, Some(window));
                let _ = self
                    .engine
                    .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, window));
            }
            response.focus_window
        }

        /// The windows shown on `space`, read off their frames: left to right, then top to
        /// bottom.
        fn arrangement(&self, space: SpaceId) -> Vec<(u32, [i64; 4])> {
            let mut frames: Vec<(u32, [i64; 4])> = self
                .engine
                .workspaces
                .windows_in_active_workspace(&self.store, space)
                .into_iter()
                .filter(|&window| !self.store.is_temporarily_unavailable(window))
                .filter_map(|window| {
                    let f = self.store.window(window)?.frame_monotonic;
                    let frame = [f.origin.x, f.origin.y, f.size.width, f.size.height];
                    Some((window.idx.get(), frame.map(|v| v.round() as i64)))
                })
                .collect();
            frames.sort_by_key(|(idx, frame)| (frame[0], frame[1], *idx));
            frames
        }

        fn order(&self, space: SpaceId) -> Vec<u32> {
            self.arrangement(space).into_iter().map(|(idx, _)| idx).collect()
        }

        /// The window the tiling layout shown on `space` has selected.
        fn selected(&self, space: SpaceId) -> Option<u32> {
            let (workspace, layout) = self.engine.workspaces.active_layout_for_space(space)?;
            id(self.engine.workspaces[workspace].layout_system.selected_window(layout))
        }
    }
    #[derive(Clone, Copy)]
    enum Step {
        /// The next window opens; `true` when macOS focuses it, as it does for a window the
        /// user opens.
        Open(bool),
        Click(u32),
        Close(u32),
        Minimise(u32),
    }
    use Step::{Click, Close, Minimise, Open};

    /// Plays `steps` on the left display. Returns the window focused at the end.
    fn play(rig: &mut Rig, steps: &[Step]) -> Option<u32> {
        let left = rig.left;
        let mut next = 1;
        for step in steps {
            match *step {
                Open(focus) => {
                    rig.open(left, next, focus);
                    next += 1;
                }
                Click(idx) => rig.focus(idx),
                Close(idx) => rig.close(idx),
                Minimise(idx) => rig.minimise(idx),
            }
        }
        id(rig.engine.focused_window)
    }

    fn describe(steps: &[Step]) -> String {
        let mut next = 0;
        let words: Vec<String> = steps
            .iter()
            .map(|step| match *step {
                Open(focus) => {
                    next += 1;
                    format!("open {next}{}", if focus { " (focused)" } else { "" })
                }
                Click(idx) => format!("click {idx}"),
                Close(idx) => format!("close {idx}"),
                Minimise(idx) => format!("minimise {idx}"),
            })
            .collect();
        words.join(", ")
    }

    /// Turning the floating flag on and straight off again leaves a bsp workspace's tiles where
    /// they were, as switching to origin/main's floating layout and back did.
    #[test]
    fn a_flag_round_trip_leaves_bsp_tiles_where_they_were() {
        let scenes: [&[Step]; 4] = [
            &[Open(true), Open(true)],
            &[Open(true), Open(true), Open(true)],
            &[Open(true), Open(true), Open(true), Click(1)],
            &[Open(true), Open(true), Open(true), Click(2)],
        ];
        let mut failures = Vec::new();
        for steps in scenes {
            let mut rig = Rig::new(LayoutMode::Bsp);
            let left = rig.left;
            play(&mut rig, steps);
            let before = rig.arrangement(left);
            rig.flag(left, true);
            rig.flag(left, false);
            if rig.arrangement(left) != before {
                failures.push(format!(
                    "{}: tiled left to right, top to bottom as {:?}; after the flag went on and \
                     off as {:?}",
                    describe(steps),
                    before.iter().map(|(idx, _)| *idx).collect::<Vec<_>>(),
                    rig.order(left)
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "a flag round trip rearranges the tiles ({} of 4 scenes; origin/main: none):\n  {}",
            failures.len(),
            failures.join("\n  ")
        );
    }

    /// A workspace that floated from the start and stops floating tiles its windows in the
    /// order origin/main's floating layout handed them over: the order they opened in when each
    /// window took focus as it opened, which is what macOS does. The expected orders are
    /// origin/main's, read left to right, then top to bottom.
    #[test]
    fn flag_off_tiles_a_floating_workspace_in_opening_order() {
        use LayoutMode::{Bsp, MasterStack, Scrolling};
        let scenes: [(LayoutMode, &[Step], &[u32]); 9] = [
            (Bsp, &[Open(false), Open(true)], &[1, 2]),
            (Bsp, &[Open(true), Open(true), Open(true), Open(true)], &[
                1, 2, 3, 4,
            ]),
            (Scrolling, &[Open(true), Open(true), Open(true), Open(true)], &[
                1, 2, 3, 4,
            ]),
            (
                MasterStack,
                &[Open(true), Open(true), Open(true), Open(true)],
                &[4, 3, 2, 1],
            ),
            (MasterStack, &[Open(false), Open(true), Open(true)], &[3, 2, 1]),
            (Bsp, &[Open(true), Open(true), Open(true), Minimise(2)], &[1, 3]),
            (
                Bsp,
                &[Open(false), Open(false), Close(2), Open(true), Open(true)],
                &[1, 3, 4],
            ),
            (
                Bsp,
                &[Open(true), Open(true), Open(true), Open(true), Close(4)],
                &[1, 2, 3],
            ),
            (
                MasterStack,
                &[Open(true), Open(true), Open(true), Close(3), Open(true)],
                &[4, 2, 1],
            ),
        ];
        let mut failures = Vec::new();
        for (mode, steps, expected) in scenes {
            let mut rig = Rig::new(mode);
            let left = rig.left;
            rig.flag(left, true);
            play(&mut rig, steps);
            rig.flag(left, false);
            let tiled = rig.order(left);
            if tiled != expected {
                failures.push(format!(
                    "{mode:?}, {}: tiled as {tiled:?} (origin/main: {expected:?})",
                    describe(steps)
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "the flag going off tiles windows in another order than origin/main ({} of 9 \
             scenes):\n  {}",
            failures.len(),
            failures.join("\n  ")
        );
    }

    /// After the flag goes off the tiling layout has the focused window selected, as on
    /// origin/main, so the next focus key steps from the window that has focus. No focus event
    /// follows the command: the focused window did not change.
    #[test]
    fn flag_off_leaves_the_focused_window_selected() {
        let mut failures = Vec::new();
        // A tiled bsp workspace, flag on and off: the tiles stay, the selection must too.
        let mut rig = Rig::new(LayoutMode::Bsp);
        let left = rig.left;
        let focused = play(&mut rig, &[Open(true), Open(false)]);
        rig.flag(left, true);
        rig.flag(left, false);
        if rig.selected(left) != focused {
            failures.push(format!(
                "bsp, open 1 (focused), open 2, flag on and off: window {:?} has focus, the \
                 layout has {:?} selected",
                focused,
                rig.selected(left)
            ));
        }
        // A floating scrolling workspace stops floating with window 1 focused; focus right must
        // go to the column on its right.
        let mut rig = Rig::new(LayoutMode::Scrolling);
        rig.flag(left, true);
        let focused = play(&mut rig, &[Open(true), Open(true), Open(true), Click(1)]);
        rig.flag(left, false);
        let arrangement = rig.arrangement(left);
        let at = arrangement.iter().position(|(idx, _)| Some(*idx) == focused).unwrap();
        let neighbour = arrangement.get(at + 1).map(|(idx, _)| *idx);
        let answer = id(rig.command(left, LayoutCommand::MoveFocus(Direction::Right)).focus_window);
        if rig.selected(left) != focused && answer != neighbour {
            failures.push(format!(
                "scrolling, a floating workspace with 1, 2, 3 and window 1 clicked, flag off: \
                 columns {:?}, window {focused:?} has focus, focus right answers {answer:?} \
                 (the column on its right is {neighbour:?})",
                rig.order(left)
            ));
        } else if answer != neighbour {
            failures.push(format!(
                "scrolling: focus right answers {answer:?}, not {neighbour:?}"
            ));
        }
        assert!(
            failures.is_empty(),
            "after the flag goes off the layout's selection is not the focused window \
             (origin/main: it is):\n  {}",
            failures.join("\n  ")
        );
    }

    /// A scrolling workspace centres its only window. It still does after the flag went on and
    /// off, as after origin/main's floating layout and back.
    #[test]
    fn a_scrolling_workspace_that_stops_floating_centres_its_only_window() {
        let mut rig = Rig::new(LayoutMode::Scrolling);
        let left = rig.left;
        play(&mut rig, &[Open(true)]);
        let before = rig.arrangement(left);
        rig.flag(left, true);
        rig.flag(left, false);
        rig.focus(1);
        rig.layout();
        assert_eq!(
            rig.arrangement(left),
            before,
            "one scrolling window, flag on and off: its frame after (left) against before \
             (right; origin/main puts it back)"
        );
    }

    /// A tiled workspace whose windows all float (here by hand, the last tile closed) returns
    /// to the float that had focus last after a switch away and back, as on origin/main.
    #[test]
    fn a_workspace_of_only_floats_returns_to_the_float_focused_last() {
        let mut rig = Rig::new(LayoutMode::Bsp);
        let left = rig.left;
        play(&mut rig, &[Open(true), Open(true), Open(true)]);
        rig.toggle_window_floating(1);
        rig.toggle_window_floating(2);
        rig.focus(3);
        rig.close(3);
        rig.focus(1);
        rig.focus(2);
        rig.switch_to(left, 1);
        let returned = id(rig.switch_to(left, 0));
        assert_eq!(
            returned,
            Some(2),
            "windows 1 and 2 float by hand over a workspace with no tile left; 1 was clicked, \
             then 2; after a switch away and back origin/main focuses window 2"
        );
    }
    /// toggle_focus_floating from a tile goes to the float over those tiles that had focus
    /// last, as on origin/main, also after a window of a floating workspace had focus in
    /// between (on the other display, or on this display's other workspace).
    #[test]
    fn toggle_focus_floating_from_a_tile_returns_to_the_float_focused_last_there() {
        let mut failures = Vec::new();
        for other_display in [true, false] {
            let mut rig = Rig::new(LayoutMode::Bsp);
            let (left, right) = (rig.left, rig.right);
            // The left display tiles window 1 and floats 2 and 3 over it by hand.
            play(&mut rig, &[Open(true), Open(true), Open(true)]);
            rig.toggle_window_floating(2);
            rig.toggle_window_floating(3);
            rig.focus(1);
            rig.focus(3);
            rig.focus(2);
            // Window 4 lives on a floating workspace and gets a click.
            if other_display {
                rig.flag(right, true);
                rig.open(right, 4, true);
            } else {
                rig.switch_to(left, 1);
                rig.flag(left, true);
                rig.open(left, 4, true);
                rig.switch_to(left, 0);
            }
            rig.focus(1);
            let answer = id(rig.command(left, LayoutCommand::ToggleFocusFloating).focus_window);
            if answer != Some(2) {
                failures.push(format!(
                    "floats 3 then 2 clicked, then window 4 of the floating workspace {}, then \
                     tile 1: toggle_focus_floating answers {answer:?} (origin/main: 2, the float \
                     focused last over these tiles)",
                    if other_display {
                        "on the other display"
                    } else {
                        "this display hides"
                    }
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "toggle_focus_floating forgets the float focused last over the tiles ({} of 2 \
             scenes):\n  {}",
            failures.len(),
            failures.join("\n  ")
        );
    }
}

/// The order and selection a floating workspace tiles in when it stops floating, and focus
/// commands on it: the verifier's checks with their assertions as written. Each scene expects
/// what origin/main gave.
#[cfg(test)]
mod verify_11_focus_repros {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::common::config::{LayoutMode, LayoutSettings, VirtualWorkspaceSettings};
    use crate::model::reactor::WindowState;

    const W: f64 = 1440.;
    const H: f64 = 900.;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn w(idx: u32) -> WindowId { WindowId::new(1, idx) }

    fn id(window: Option<WindowId>) -> Option<u32> { window.map(|window| window.idx.get()) }

    /// Two displays side by side, each showing a workspace of the same tiling layout.
    struct Rig {
        engine: LayoutEngine,
        store: WindowStore,
        left: SpaceId,
        right: SpaceId,
        gaps: GapSettings,
    }

    impl Rig {
        fn new(mode: LayoutMode) -> Self {
            Self::with_settings(LayoutSettings {
                mode,
                ..LayoutSettings::default()
            })
        }

        fn with_settings(settings: LayoutSettings) -> Self {
            Self::with_workspace_settings(VirtualWorkspaceSettings::default(), settings)
        }

        fn with_workspace_settings(
            workspaces: VirtualWorkspaceSettings,
            settings: LayoutSettings,
        ) -> Self {
            let gaps = settings.gaps.clone();
            let mut engine = LayoutEngine::new(&workspaces, &settings);
            let mut store = WindowStore::default();
            let (left, right) = (SpaceId::new(1), SpaceId::new(2));
            engine.workspaces.ensure_visible_spaces(&[left, right], 2, |_| None);
            engine.update_space_display(left, Some("disp-left"));
            engine.update_space_display(right, Some("disp-right"));
            for space in [left, right] {
                let _ = engine
                    .handle_event(&mut store, LayoutEvent::SpaceExposed(space, CGSize::new(W, H)));
            }
            Self {
                engine,
                store,
                left,
                right,
                gaps,
            }
        }

        fn screens(&self) -> [(SpaceId, CGRect); 2] {
            [
                (self.left, rect(0., 0., W, H)),
                (self.right, rect(W, 0., W, H)),
            ]
        }

        /// A window opens on `space`; `focus` says whether macOS gives it focus, as it does
        /// for a window the user opens.
        fn open(&mut self, space: SpaceId, idx: u32, focus: bool) {
            let window = w(idx);
            let x = if space == self.left { 0. } else { W };
            let frame = rect(x + 40. + 150. * idx as f64, 60. + 40. * idx as f64, 280., 300.);
            let mut state: WindowState =
                crate::actor::reactor::testing::make_window_info(frame, None, "Window", None)
                    .into();
            state.is_manageable = true;
            self.store.insert_window(window, state);
            let info = WindowLayoutInfo {
                window_id: window,
                title: None,
                ax_role: None,
                ax_subrole: None,
                is_resizable: true,
                current_size: frame.size,
                min_size: None,
                max_size: None,
            };
            let _ = self.engine.handle_event(
                &mut self.store,
                LayoutEvent::windows_observed(space, window.pid, vec![info], None),
            );
            self.layout();
            if self.engine.is_window_floating(window) {
                let workspace = self.store.workspace_for_window(window).unwrap();
                self.store.window_mut(window).unwrap().frame_monotonic = frame;
                self.engine.store_floating_position(workspace, window, frame);
                self.layout();
            }
            if focus {
                self.focus(idx);
            }
        }

        /// One layout pass per display, applied the way the reactor applies it.
        fn layout(&mut self) {
            let all: Vec<CGRect> = self.screens().iter().map(|(_, screen)| *screen).collect();
            for (space, screen) in self.screens() {
                let display = self.engine.display_uuid_for_space(space);
                let effective_gaps = self.gaps.effective_for_display(display);
                let store = &self.store;
                let frames: Vec<(WindowId, CGRect)> = self
                    .engine
                    .calculate_layout_with_virtual_workspaces(
                        store,
                        space,
                        screen,
                        &effective_gaps,
                        Default::default(),
                        |window| store.window(window).map(|state| state.frame_monotonic),
                        &all,
                    )
                    .into_iter()
                    .collect();
                for (window, frame) in frames {
                    self.store.window_mut(window).unwrap().frame_monotonic = frame;
                }
            }
        }

        fn frame_of(&self, idx: u32) -> CGRect {
            self.store.window(w(idx)).unwrap().frame_monotonic
        }

        fn space_of(&self, idx: u32) -> SpaceId {
            let workspace = self.store.workspace_for_window(w(idx)).unwrap();
            self.engine.workspaces[workspace].space
        }

        fn command(&mut self, space: SpaceId, command: LayoutCommand) -> EventResponse {
            let frames: HashMap<SpaceId, CGRect> = self.screens().into_iter().collect();
            let response = self.engine.handle_command(
                &mut self.store,
                Some(space),
                &[self.left, self.right],
                &frames,
                command,
            );
            self.layout();
            response
        }

        /// A focus event for the window: the user clicked it, or macOS focused it.
        fn focus(&mut self, idx: u32) {
            let space = self.space_of(idx);
            let _ = self
                .engine
                .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, w(idx)));
        }

        /// Turn the floating flag of the workspace shown on `space` on or off.
        fn flag(&mut self, space: SpaceId, on: bool) {
            let command = LayoutCommand::SetWorkspaceFloating { workspace: None, floating: on };
            let _ = self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
        }

        /// The user closes the window.
        fn close(&mut self, idx: u32) {
            let _ = self.engine.handle_event(&mut self.store, LayoutEvent::WindowRemoved(w(idx)));
            self.store.remove_window(w(idx));
            self.layout();
        }

        /// The user minimises the window.
        fn minimise(&mut self, idx: u32) {
            self.store.window_mut(w(idx)).unwrap().info.is_minimized = true;
            let _ = self.engine.handle_event(&mut self.store, LayoutEvent::WindowSuspended(w(idx)));
            self.layout();
        }

        /// `space` switches to the workspace at `index`, the way the reactor carries a switch
        /// out: the answer's focus window is committed and then gets its focus event.
        fn switch_to(&mut self, space: SpaceId, index: usize) -> Option<WindowId> {
            let command = LayoutCommand::SwitchToWorkspace(index);
            let response =
                self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
            if let Some(window) = response.focus_window {
                self.engine.commit_workspace_focus(&mut self.store, space, Some(window));
                let _ = self
                    .engine
                    .handle_event(&mut self.store, LayoutEvent::WindowFocused(space, window));
            }
            response.focus_window
        }

        /// The windows shown on `space`, read off their frames: left to right, then top to
        /// bottom.
        fn arrangement(&self, space: SpaceId) -> Vec<(u32, [i64; 4])> {
            let mut frames: Vec<(u32, [i64; 4])> = self
                .engine
                .workspaces
                .windows_in_active_workspace(&self.store, space)
                .into_iter()
                .filter(|&window| !self.store.is_temporarily_unavailable(window))
                .filter_map(|window| {
                    let f = self.store.window(window)?.frame_monotonic;
                    let frame = [f.origin.x, f.origin.y, f.size.width, f.size.height];
                    Some((window.idx.get(), frame.map(|v| v.round() as i64)))
                })
                .collect();
            frames.sort_by_key(|(idx, frame)| (frame[0], frame[1], *idx));
            frames
        }

        fn order(&self, space: SpaceId) -> Vec<u32> {
            self.arrangement(space).into_iter().map(|(idx, _)| idx).collect()
        }

        /// The window the tiling layout shown on `space` has selected.
        fn selected(&self, space: SpaceId) -> Option<u32> {
            let (workspace, layout) = self.engine.workspaces.active_layout_for_space(space)?;
            id(self.engine.workspaces[workspace].layout_system.selected_window(layout))
        }
    }

    impl Rig {
        /// The user's `move_window_to_workspace` on the window, without following it.
        fn send_to(&mut self, idx: u32, workspace: usize) {
            let space = self.space_of(idx);
            self.focus(idx);
            let command = LayoutCommand::MoveWindowToWorkspace {
                workspace: WorkspaceSelector::Index(workspace),
                follow: false,
                window_id: Some(idx),
            };
            let _ = self.engine.handle_virtual_workspace_command(&mut self.store, space, &command);
            self.layout();
        }
    }

    const MODES: [LayoutMode; 3] = [
        LayoutMode::Bsp,
        LayoutMode::MasterStack,
        LayoutMode::Scrolling,
    ];

    /// A rig whose left display shows a floating workspace.
    fn floating_rig(mode: LayoutMode) -> Rig {
        let mut rig = Rig::new(mode);
        let left = rig.left;
        rig.flag(left, true);
        rig
    }

    /// The same with `window_insertion_point = "end_of_tree"`.
    fn end_of_tree_rig(mode: LayoutMode) -> Rig {
        let mut settings = LayoutSettings {
            mode,
            ..LayoutSettings::default()
        };
        settings.base.window_insertion_point = Some(WindowInsertionPoint::EndOfTree);
        let mut rig = Rig::with_settings(settings);
        let left = rig.left;
        rig.flag(left, true);
        rig
    }

    /// Runs `scene` once per tiling layout and collects the layouts whose tiles, read left to
    /// right and top to bottom once the flag is off, are not origin/main's.
    fn tiles_differ(
        what: &str,
        expected: [&[u32]; 3],
        scene: impl Fn(LayoutMode) -> Rig,
    ) -> Vec<String> {
        let mut failures = Vec::new();
        for (mode, expected) in MODES.into_iter().zip(expected) {
            let mut rig = scene(mode);
            let left = rig.left;
            rig.flag(left, false);
            let tiled = rig.order(left);
            if tiled != expected {
                failures.push(format!(
                    "  {mode:?}, {what}: tiled as {tiled:?} (origin/main: {expected:?})"
                ));
            }
        }
        failures
    }

    /// Windows that arrive on a floating workspace without taking focus tile, once the flag
    /// goes off, where origin/main's floating layout had them: each after the one before it.
    /// Windows sent there tile in the held order in every layout (decision 1), which in
    /// scrolling differs from origin/main's [1, 2, 9, 3].
    #[test]
    fn windows_arriving_without_focus_tile_in_the_order_origin_main_did() {
        let failures = arrival_order_failures();
        assert!(
            failures.is_empty(),
            "the flag going off tiles windows that arrived without focus in another order than \
             origin/main ({} of 6 scenes):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    fn arrival_order_failures() -> Vec<String> {
        let mut failures = tiles_differ(
            "open 1 (focused), open 2, open 3",
            [&[1, 2, 3], &[3, 2, 1], &[1, 2, 3]],
            |mode| {
                let mut rig = floating_rig(mode);
                let left = rig.left;
                rig.open(left, 1, true);
                rig.open(left, 2, false);
                rig.open(left, 3, false);
                rig
            },
        );
        // The user sends three windows, one after another, to a hidden floating workspace that
        // holds window 9, then switches to it.
        failures.extend(tiles_differ(
            "windows 1, 2, 3 sent one by one to the hidden floating workspace of window 9",
            [&[9, 1, 2, 3], &[3, 2, 1, 9], &[9, 1, 2, 3]],
            |mode| {
                let mut rig = Rig::new(mode);
                let left = rig.left;
                rig.switch_to(left, 1);
                rig.flag(left, true);
                rig.open(left, 9, true);
                rig.switch_to(left, 0);
                rig.open(left, 1, true);
                rig.open(left, 2, true);
                rig.open(left, 3, true);
                rig.send_to(1, 1);
                rig.send_to(2, 1);
                rig.send_to(3, 1);
                rig.switch_to(left, 1);
                rig
            },
        ));
        failures
    }

    /// A window sent away from a floating workspace and back arrives anew: origin/main puts it
    /// after the selected window.
    #[test]
    fn a_window_that_leaves_a_floating_workspace_and_returns_tiles_where_origin_main_put_it() {
        let failures = tiles_differ(
            "1 2 3 floating, 1 sent to workspace 2 and back while 3 has focus",
            [&[2, 3, 1], &[1, 3, 2], &[2, 3, 1]],
            |mode| {
                let mut rig = floating_rig(mode);
                let left = rig.left;
                rig.open(left, 1, true);
                rig.open(left, 2, true);
                rig.open(left, 3, true);
                rig.send_to(1, 1);
                rig.focus(3);
                rig.switch_to(left, 1);
                rig.send_to(1, 0);
                rig.switch_to(left, 0);
                rig
            },
        );
        assert!(
            failures.is_empty(),
            "a window that left a floating workspace and came back tiles in its old place ({} of \
             3 layouts):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// `window_insertion_point = "end_of_tree"` holds on a floating workspace as it did in
    /// origin/main's floating layout: a new window goes last, not after the selected one.
    #[test]
    fn the_end_of_tree_insertion_point_holds_on_a_floating_workspace() {
        let failures = tiles_differ(
            "end_of_tree, 1 2 3 opened, 1 clicked, 4 opened",
            [&[1, 2, 3, 4], &[1, 2, 3, 4], &[1, 2, 3, 4]],
            |mode| {
                let mut rig = end_of_tree_rig(mode);
                let left = rig.left;
                rig.open(left, 1, true);
                rig.open(left, 2, true);
                rig.open(left, 3, true);
                rig.focus(1);
                rig.open(left, 4, true);
                rig
            },
        );
        assert!(
            failures.is_empty(),
            "a floating workspace ignores window_insertion_point = end_of_tree ({} of 3 \
             layouts):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// toggle_focus_floating pressed on a floating workspace answers nothing, as on
    /// origin/main: no window floats over tiles there.
    #[test]
    fn toggle_focus_floating_on_a_floating_workspace_moves_no_focus() {
        let mut failures = Vec::new();
        for mode in MODES {
            for from in [1u32, 2, 3] {
                let mut rig = floating_rig(mode);
                let left = rig.left;
                rig.open(left, 1, true);
                rig.open(left, 2, true);
                rig.open(left, 3, true);
                rig.focus(from);
                let response = rig.command(left, LayoutCommand::ToggleFocusFloating);
                let raised: Vec<u32> = response.raise_windows.iter().map(|w| w.idx.get()).collect();
                if response.focus_window.is_some() || !raised.is_empty() {
                    failures.push(format!(
                        "  {mode:?}, window {from} focused: it answers focus {:?} and raises \
                         {raised:?} (origin/main: no focus, nothing raised)",
                        id(response.focus_window)
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "toggle_focus_floating on a floating workspace moves focus ({} of 9 scenes):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// toggle_stack pressed on a floating workspace leaves focus on the focused window, as on
    /// origin/main.
    #[test]
    fn toggle_stack_on_a_floating_workspace_keeps_the_focused_window() {
        let mut failures = Vec::new();
        for mode in MODES {
            let mut rig = floating_rig(mode);
            let left = rig.left;
            rig.open(left, 1, true);
            rig.open(left, 2, true);
            rig.open(left, 3, true);
            rig.focus(2);
            let response = rig.command(left, LayoutCommand::ToggleStack);
            if response.focus_window != Some(w(2)) {
                failures.push(format!(
                    "  {mode:?}, window 2 focused: toggle_stack answers focus {:?} (origin/main: \
                     window 2)",
                    id(response.focus_window)
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "toggle_stack on a floating workspace moves focus to another window ({} of 3 \
             layouts):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// A floating workspace with no window to return to (none ever had focus, or the one focused
    /// last was minimised): a switch away and back focuses its first window, as on origin/main,
    /// which is also the fallback when none had focus (the window floating there longest).
    #[test]
    fn a_switch_back_to_a_floating_workspace_nobody_focused_takes_its_first_window() {
        let mut failures = Vec::new();
        for mode in MODES {
            let mut rig = floating_rig(mode);
            let (left, right) = (rig.left, rig.right);
            rig.open(right, 7, true);
            rig.open(left, 1, false);
            rig.open(left, 2, false);
            rig.open(left, 3, false);
            rig.switch_to(left, 1);
            let back = id(rig.switch_to(left, 0));
            if back != Some(1) {
                failures.push(format!(
                    "  {mode:?}, 1 2 3 never focused: the switch back focuses {back:?} \
                     (origin/main: window 1)"
                ));
            }
            // The window focused last there was minimised and nothing got focus after it.
            let mut rig = floating_rig(mode);
            rig.open(left, 1, true);
            rig.open(left, 2, true);
            rig.open(left, 3, true);
            rig.focus(2);
            rig.minimise(2);
            rig.switch_to(left, 1);
            let back = id(rig.switch_to(left, 0));
            if back != Some(1) {
                failures.push(format!(
                    "  {mode:?}, 1 2 3 opened, 2 focused and minimised: the switch back focuses \
                     {back:?} (origin/main: window 1)"
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "a switch back to a floating workspace with no window to return to focuses the one \
             opened last ({} of 6 scenes):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// The focused window is minimised and the flag goes off before another gets focus:
    /// origin/main leaves a shown window selected in the tiling layout, so the next focus key
    /// has somewhere to step from.
    #[test]
    fn flag_off_after_the_focused_window_was_minimised_selects_a_shown_window() {
        let mut failures = Vec::new();
        for mode in MODES {
            let mut rig = floating_rig(mode);
            let left = rig.left;
            rig.open(left, 1, true);
            rig.open(left, 2, true);
            rig.open(left, 3, true);
            rig.minimise(3);
            rig.flag(left, false);
            let selected = rig.selected(left);
            if !matches!(selected, Some(1 | 2)) {
                failures.push(format!(
                    "  {mode:?}, 1 2 3 opened, 3 minimised, flag off: the layout has {selected:?} \
                     selected (origin/main: a shown window)"
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "the flag going off leaves no shown window selected ({} of 3 layouts):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// Focus and order on workspaces floating by configuration or emptied of focus, on the rig
    /// above.
    mod verify_12_focus_repros {
        use super::*;

        /// A rig whose workspaces all float by configuration from the start, never by a command,
        /// tiling in `mode` once a flag goes off.
        fn configured_floating_rig(mode: LayoutMode) -> Rig {
            Rig::with_settings(LayoutSettings {
                mode,
                floating: true,
                ..LayoutSettings::default()
            })
        }

        /// Whether the workspace shown on `space` floats its windows. (On origin/main a floating
        /// layout's windows are not in the floating set, so the mode says it.)
        fn configured_floats(rig: &Rig, space: SpaceId) -> bool {
            format!("{:?}", rig.engine.active_layout_mode_at(space)) == "Floating"
        }

        /// A window that opens after an unfocused arrival closed again tiles, once the flag goes
        /// off, where origin/main's floating layout had it: next to the focused window. (The tiling
        /// layouts put it there too.)
        #[test]
        fn a_window_opening_after_an_unfocused_arrival_closed_tiles_where_origin_main_put_it() {
            let left = SpaceId::new(1);
            // Per layout: origin/main's tiles for the two scenes below.
            let expected: [(LayoutMode, [&[u32]; 2]); 3] = [
                (LayoutMode::Bsp, [&[1, 4, 2], &[1, 6, 4, 2, 3]]),
                (LayoutMode::MasterStack, [&[2, 4, 1], &[3, 2, 4, 6, 1]]),
                (LayoutMode::Scrolling, [&[1, 4, 2], &[1, 6, 4, 2, 3]]),
            ];
            let mut failures = Vec::new();
            for (mode, [first, second]) in expected {
                // Window 1 has focus; 2 and 3 open behind it; 3 closes; 4 opens with focus.
                let mut rig = floating_rig(mode);
                rig.open(left, 1, true);
                rig.open(left, 2, false);
                rig.open(left, 3, false);
                rig.close(3);
                rig.open(left, 4, true);
                rig.flag(left, false);
                let tiled = rig.order(left);
                if tiled != first {
                    failures.push(format!(
                        "  {mode:?}, open 1 (focused), 2 and 3 unfocused, close 3, open 4 (focused): tiled as {tiled:?} (origin/main: {first:?})"
                    ));
                }
                // The same after clicks, with the last arrival unfocused too.
                let mut rig = floating_rig(mode);
                rig.open(left, 1, true);
                rig.open(left, 2, true);
                rig.open(left, 3, true);
                rig.focus(1);
                rig.open(left, 4, false);
                rig.open(left, 5, false);
                rig.close(5);
                rig.open(left, 6, false);
                rig.flag(left, false);
                let tiled = rig.order(left);
                if tiled != second {
                    failures.push(format!(
                        "  {mode:?}, 1 2 3 focused, click 1, open 4 and 5 unfocused, close 5, open 6 unfocused: tiled as {tiled:?} (origin/main: {second:?})"
                    ));
                }
            }
            assert!(
                failures.is_empty(),
                "{} of 6 scenes tile differently from origin/main:\n{}",
                failures.len(),
                failures.join("\n")
            );
        }

        /// A floating workspace whose focused window left it (moved to the other display, closed,
        /// or
        /// sent to another workspace) returns, on a switch away and back, to the window origin/main
        /// returned to: the one next to the window that left.
        #[test]
        fn a_switch_back_after_the_focused_window_left_takes_the_window_origin_main_took() {
            let (left, right) = (SpaceId::new(1), SpaceId::new(2));
            let mut failures = Vec::new();
            for mode in MODES {
                // The window that leaves, and the window origin/main focuses on the switch back.
                for (leaves, expected) in [(2u32, 3u32), (3, 4), (4, 3)] {
                    for how in [
                        "move_node to the other display",
                        "closed",
                        "sent to workspace 2",
                    ] {
                        let mut rig = floating_rig(mode);
                        rig.open(right, 9, true);
                        for idx in 1..=4 {
                            rig.open(left, idx, true);
                        }
                        rig.focus(leaves);
                        match how {
                            "move_node to the other display" => {
                                let _ =
                                    rig.command(left, LayoutCommand::MoveNode(Direction::Right));
                                let _ =
                                    rig.command(left, LayoutCommand::MoveNode(Direction::Right));
                                assert_eq!(rig.space_of(leaves), right, "the window crossed");
                            }
                            "closed" => rig.close(leaves),
                            _ => rig.send_to(leaves, 1),
                        }
                        rig.switch_to(left, 1);
                        let back = id(rig.switch_to(left, 0));
                        if back != Some(expected) {
                            failures.push(format!(
                                "  {mode:?}, floating 1 2 3 4, window {leaves} focused and {how}: the switch back focuses {back:?} (origin/main: window {expected})"
                            ));
                        }
                    }
                }
            }
            assert!(
                failures.is_empty(),
                "{} of 27 scenes return to another window than origin/main:\n{}",
                failures.len(),
                failures.join("\n")
            );
        }

        /// A tiled workspace nobody focused that then starts floating returns, on a switch away and
        /// back, to its first window in every layout, as on origin/main.
        #[test]
        fn a_switch_back_to_a_workspace_that_started_floating_unfocused_takes_its_first_window() {
            let (left, right) = (SpaceId::new(1), SpaceId::new(2));
            let mut failures = Vec::new();
            for mode in MODES {
                let mut rig = Rig::new(mode);
                rig.open(right, 7, true);
                rig.open(left, 1, false);
                rig.open(left, 2, false);
                rig.open(left, 3, false);
                rig.flag(left, true);
                rig.switch_to(left, 1);
                let back = id(rig.switch_to(left, 0));
                if back != Some(1) {
                    failures.push(format!(
                        "  {mode:?}, tiles 1 2 3 never focused, flag on: the switch back focuses {back:?} (origin/main: window 1)"
                    ));
                }
            }
            assert!(
                failures.is_empty(),
                "{} of 3 layouts return to another window than origin/main:\n{}",
                failures.len(),
                failures.join("\n")
            );
        }

        /// A workspace that floats by configuration (`settings.layout.floating`) holds, tiles and
        /// answers commands as one floated by the command does, and as origin/main's floating
        /// layout
        /// did. Each scene runs on both and must come out the same.
        #[test]
        fn a_workspace_floating_by_configuration_behaves_as_one_floated_by_the_command() {
            let left = SpaceId::new(1);
            type Scene = (&'static str, fn(&mut Rig) -> String);
            let scenes: [Scene; 5] = [
                ("open 1 2 3 (each focused), flag off", |rig| {
                    let left = rig.left;
                    for idx in 1..=3 {
                        rig.open(left, idx, true);
                    }
                    rig.flag(left, false);
                    format!("tiled as {:?}", rig.order(left))
                }),
                ("open 1 (focused), 2 and 3 unfocused, flag off", |rig| {
                    let left = rig.left;
                    rig.open(left, 1, true);
                    rig.open(left, 2, false);
                    rig.open(left, 3, false);
                    rig.flag(left, false);
                    format!("tiled as {:?}", rig.order(left))
                }),
                (
                    "1 2 3, 1 sent away and back while 3 has focus, flag off",
                    |rig| {
                        let left = rig.left;
                        for idx in 1..=3 {
                            rig.open(left, idx, true);
                        }
                        rig.send_to(1, 1);
                        rig.focus(3);
                        rig.switch_to(left, 1);
                        rig.send_to(1, 0);
                        rig.switch_to(left, 0);
                        rig.flag(left, false);
                        format!("tiled as {:?}", rig.order(left))
                    },
                ),
                ("1 2 3 (2 focused), toggle_stack", |rig| {
                    let left = rig.left;
                    for idx in 1..=3 {
                        rig.open(left, idx, true);
                    }
                    rig.focus(2);
                    let answer = rig.command(left, LayoutCommand::ToggleStack);
                    format!(
                        "focus {:?}, {} raised",
                        id(answer.focus_window),
                        answer.raise_windows.len()
                    )
                }),
                ("1 2 3 (2 focused), toggle_orientation", |rig| {
                    let left = rig.left;
                    for idx in 1..=3 {
                        rig.open(left, idx, true);
                    }
                    rig.focus(2);
                    let answer = rig.command(left, LayoutCommand::ToggleOrientation);
                    format!(
                        "focus {:?}, {} raised",
                        id(answer.focus_window),
                        answer.raise_windows.len()
                    )
                }),
            ];
            let mut failures = Vec::new();
            for mode in MODES {
                for (what, scene) in scenes {
                    let by_command = scene(&mut floating_rig(mode));
                    let mut rig = configured_floating_rig(mode);
                    rig.open(left, 9, false);
                    assert!(rig.engine.is_window_floating(w(9)) || configured_floats(&rig, left));
                    rig.close(9);
                    let by_configuration = scene(&mut rig);
                    if by_configuration != by_command {
                        failures.push(format!(
                            "  {mode:?}, {what}: {by_configuration} when the workspace floats by configuration, {by_command} when the command floated it"
                        ));
                    }
                }
            }
            assert!(
                failures.is_empty(),
                "{} of 15 scenes differ between a workspace floating by configuration and one floated by the command:\n{}",
                failures.len(),
                failures.join("\n")
            );
        }
    }

    mod stage4_floating_window_keys_tests {
        use super::*;
        use crate::common::config::{
            GapOverride, GapSettings, InnerGaps, LayoutMode, LayoutSettings, OuterGaps,
            VirtualWorkspaceSettings, WorkspaceLayoutRule,
        };

        const STARTS: [Start; 3] = [Start::Command, Start::Default, Start::Rule];

        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Start {
            Command,
            Default,
            Rule,
        }

        fn stage4_rig(mode: LayoutMode, start: Start, gaps: GapSettings) -> Rig {
            let workspaces = VirtualWorkspaceSettings {
                workspace_rules: if start == Start::Rule {
                    vec![WorkspaceLayoutRule {
                        workspace: WorkspaceSelector::Index(0),
                        layout: Some(mode),
                        display: None,
                        floating: Some(true),
                    }]
                } else {
                    Vec::new()
                },
                ..VirtualWorkspaceSettings::default()
            };
            let layout = LayoutSettings {
                mode,
                floating: start == Start::Default,
                gaps,
                ..LayoutSettings::default()
            };
            let mut rig = Rig::with_workspace_settings(workspaces, layout);
            if start == Start::Command {
                let left = rig.left;
                rig.flag(left, true);
            }
            rig
        }

        fn after_departure(mode: LayoutMode, start: Start, how: &str) -> Rig {
            let mut rig = stage4_rig(mode, start, GapSettings::default());
            let left = rig.left;
            for idx in 1..=4 {
                rig.open(left, idx, true);
            }
            rig.focus(2);
            if how == "closes" {
                rig.close(2);
            } else {
                rig.minimise(2);
            }
            rig
        }

        #[test]
        fn bug9_move_focus_after_departure_starts_from_held_selection() {
            let scenes = [("closes", [1, 4, 1, 4]), ("is minimised", [1, 3, 1, 3])];
            let directions = [
                Direction::Left,
                Direction::Right,
                Direction::Up,
                Direction::Down,
            ];
            for mode in MODES {
                for start in STARTS {
                    for (how, expected) in scenes {
                        for (direction, expected) in directions.into_iter().zip(expected) {
                            let mut rig = after_departure(mode, start, how);
                            let left = rig.left;
                            let answer = rig.command(left, LayoutCommand::MoveFocus(direction));
                            assert_eq!(
                                id(answer.focus_window),
                                Some(expected),
                                "{mode:?} {start:?} 2 {how} {direction:?}"
                            );
                        }
                    }
                }
            }
        }

        #[test]
        fn bug10_move_node_without_focus_fills_half_then_crosses_screen() {
            for mode in MODES {
                for start in STARTS {
                    for (how, expected) in [("closes", 3), ("is minimised", 1)] {
                        let mut rig = after_departure(mode, start, how);
                        let (left, right) = (rig.left, rig.right);
                        // First press fills the right half on left display.
                        let first = rig.command(left, LayoutCommand::MoveNode(Direction::Right));
                        assert!(first.transferred_windows.is_empty());
                        assert_eq!(rig.space_of(expected), left);
                        assert_eq!(rig.frame_of(expected), rect(W / 2., 0., W / 2., H));

                        // Second press crosses to right display and fills its left half (if floating).
                        let second = rig.command(left, LayoutCommand::MoveNode(Direction::Right));
                        assert_eq!(second.transferred_windows, vec![w(expected)]);
                        assert_eq!(rig.space_of(expected), right);
                        if rig.engine.is_window_floating(w(expected)) {
                            assert_eq!(rig.frame_of(expected), rect(W, 0., W / 2., H));
                        }
                    }

                    // Focus on the other display, command aimed at left floating workspace.
                    let mut rig = stage4_rig(mode, start, GapSettings::default());
                    let (left, right) = (rig.left, rig.right);
                    for idx in 1..=3 {
                        rig.open(left, idx, true);
                    }
                    rig.focus(2);
                    rig.open(right, 5, true);
                    let first = rig.command(left, LayoutCommand::MoveNode(Direction::Right));
                    assert!(first.transferred_windows.is_empty());
                    assert_eq!(rig.frame_of(2), rect(W / 2., 0., W / 2., H));
                    let second = rig.command(left, LayoutCommand::MoveNode(Direction::Right));
                    assert_eq!(second.transferred_windows, vec![w(2)]);
                    assert_eq!(rig.space_of(2), right);
                }
            }
        }

        #[test]
        fn bug11_toggle_fullscreen_without_focus_uses_held_selection() {
            for mode in MODES {
                for start in STARTS {
                    for (how, expected) in [("closes", 3), ("is minimised", 1)] {
                        let mut rig = after_departure(mode, start, how);
                        let left = rig.left;
                        let _ = rig.command(left, LayoutCommand::ToggleFullscreen);
                        assert_eq!(
                            rig.frame_of(expected),
                            rect(0., 0., W, H),
                            "{mode:?} {start:?} 2 {how} ToggleFullscreen"
                        );

                        let mut rig_gaps = after_departure(mode, start, how);
                        let _ = rig_gaps.command(left, LayoutCommand::ToggleFullscreenWithinGaps);
                        assert_eq!(
                            rig_gaps.frame_of(expected),
                            rect(0., 0., W, H),
                            "{mode:?} {start:?} 2 {how} ToggleFullscreenWithinGaps"
                        );
                    }
                }
            }
        }

        #[test]
        fn halves_and_screen_crossing_respect_per_display_gaps_and_min_size_refusal() {
            let mut per_display = HashMap::default();
            per_display.insert("disp-right".to_string(), GapOverride {
                outer: Some(OuterGaps {
                    top: 20.,
                    left: 20.,
                    bottom: 20.,
                    right: 20.,
                }),
                inner: Some(InnerGaps { horizontal: 16., vertical: 16. }),
            });
            let gaps = GapSettings {
                outer: OuterGaps {
                    top: 8.,
                    left: 8.,
                    bottom: 8.,
                    right: 8.,
                },
                inner: InnerGaps { horizontal: 8., vertical: 8. },
                per_display,
            };
            let mut rig = stage4_rig(LayoutMode::Bsp, Start::Default, gaps);
            let (left, right) = (rig.left, rig.right);
            rig.open(left, 1, true);

            // Right half on left display (8 px outer + 8 px inner -> width = (1424 - 8)/2 = 708).
            let _ = rig.command(left, LayoutCommand::MoveNode(Direction::Right));
            assert_eq!(rig.frame_of(1), rect(724., 8., 708., 884.));

            // Simulate an app that refuses to shrink below 900 px wide (no external drag).
            rig.store.window_mut(w(1)).unwrap().frame_monotonic = rect(724., 8., 900., 884.);

            // Second MoveNode(Right) still recognizes it was placed in the right half and crosses
            // to right display's left half using disp-right's per-display gaps (20 outer, 16 inner).
            let crossed = rig.command(left, LayoutCommand::MoveNode(Direction::Right));
            assert_eq!(crossed.transferred_windows, vec![w(1)]);
            assert_eq!(rig.space_of(1), right);
            // Usable on disp-right: (1460, 20, 1400, 860); half width = (1400 - 16)/2 = 692.
            assert_eq!(rig.frame_of(1), rect(1460., 20., 692., 860.));

            // External drag clears placed_half: pressing Left again refills the left half instead of crossing.
            let ws_right = rig.store.workspace_for_window(w(1)).unwrap();
            let dragged = rect(1600., 120., 500., 400.);
            rig.store.window_mut(w(1)).unwrap().frame_monotonic = dragged;
            rig.engine.store_floating_position(ws_right, w(1), dragged);
            let back_to_half = rig.command(right, LayoutCommand::MoveNode(Direction::Left));
            assert!(back_to_half.transferred_windows.is_empty());
            assert_eq!(rig.space_of(1), right);
            assert_eq!(rig.frame_of(1), rect(1460., 20., 692., 860.));

            // Pressing Left again crosses back to left display's right half.
            let back_left = rig.command(right, LayoutCommand::MoveNode(Direction::Left));
            assert_eq!(back_left.transferred_windows, vec![w(1)]);
            assert_eq!(rig.space_of(1), left);
            assert_eq!(rig.frame_of(1), rect(724., 8., 708., 884.));

            // Left half on left display; pressing Left again with no display to the left does nothing.
            let _ = rig.command(left, LayoutCommand::MoveNode(Direction::Left));
            assert_eq!(rig.frame_of(1), rect(8., 8., 708., 884.));
            let noop = rig.command(left, LayoutCommand::MoveNode(Direction::Left));
            assert!(!noop.changed);
            assert!(noop.transferred_windows.is_empty());
            assert_eq!(rig.frame_of(1), rect(8., 8., 708., 884.));
        }

        #[test]
        fn fullscreen_within_gaps_and_halves_compose_and_grow_shrink_work_on_floats() {
            let gaps = GapSettings {
                outer: OuterGaps {
                    top: 8.,
                    left: 8.,
                    bottom: 8.,
                    right: 8.,
                },
                inner: InnerGaps { horizontal: 8., vertical: 8. },
                per_display: HashMap::default(),
            };
            let mut rig = stage4_rig(LayoutMode::Bsp, Start::Command, gaps);
            let left = rig.left;
            rig.open(left, 1, true);

            // Half -> full size within gaps -> back to half.
            let _ = rig.command(left, LayoutCommand::MoveNode(Direction::Left));
            let left_half = rect(8., 8., 708., 884.);
            assert_eq!(rig.frame_of(1), left_half);

            let _ = rig.command(left, LayoutCommand::ToggleFullscreenWithinGaps);
            assert_eq!(rig.frame_of(1), rect(8., 8., 1424., 884.));

            let _ = rig.command(left, LayoutCommand::ToggleFullscreenWithinGaps);
            assert_eq!(rig.frame_of(1), left_half);

            // Full size -> half replaces full size.
            let _ = rig.command(left, LayoutCommand::ToggleFullscreenWithinGaps);
            assert_eq!(rig.frame_of(1), rect(8., 8., 1424., 884.));
            let _ = rig.command(left, LayoutCommand::MoveNode(Direction::Right));
            assert_eq!(rig.frame_of(1), rect(724., 8., 708., 884.));
            assert_eq!(rig.engine.floating.fullscreen_kind(w(1)), None);

            // Grow on right half moves only the free left edge; horizontal/vertical/smart match.
            let _ = rig.command(
                left,
                LayoutCommand::ResizeWindowGrow(ResizeOrientation::Vertical),
            );
            assert_eq!(rig.frame_of(1), rect(694., 8., 738., 884.));
            let _ = rig.command(left, LayoutCommand::ResizeWindowShrink(ResizeOrientation::Smart));
            assert_eq!(rig.frame_of(1), rect(724., 8., 708., 884.));

            // ResizeWindowBy still does nothing for floating windows.
            let noop_by = rig.command(left, LayoutCommand::ResizeWindowBy { amount: 0.1 });
            assert!(!noop_by.changed);
            assert_eq!(rig.frame_of(1), rect(724., 8., 708., 884.));

            // Full size: grow does nothing; shrink moves all four edges inward and keeps the frame.
            let _ = rig.command(left, LayoutCommand::ToggleFullscreenWithinGaps);
            let grow_full = rig.command(
                left,
                LayoutCommand::ResizeWindowGrow(ResizeOrientation::Horizontal),
            );
            assert!(!grow_full.changed);
            assert_eq!(rig.frame_of(1), rect(8., 8., 1424., 884.));
            let shrink_full = rig.command(
                left,
                LayoutCommand::ResizeWindowShrink(ResizeOrientation::Horizontal),
            );
            assert!(shrink_full.changed);
            assert_eq!(rig.engine.floating.fullscreen_kind(w(1)), None);
            assert_eq!(rig.frame_of(1), rect(38., 38., 1364., 824.));

            // Hand-floated window on a tiled workspace gets the same halves & resize rules.
            let right = rig.right;
            rig.open(right, 2, true);
            let _ = rig.command(right, LayoutCommand::ToggleWindowFloating);
            assert!(rig.engine.is_window_floating(w(2)));
            let _ = rig.command(right, LayoutCommand::MoveNode(Direction::Left));
            assert_eq!(rig.frame_of(2), rect(1448., 8., 708., 884.));
            let _ = rig.command(
                right,
                LayoutCommand::ResizeWindowGrow(ResizeOrientation::Horizontal),
            );
            assert_eq!(rig.frame_of(2), rect(1448., 8., 738., 884.));
        }

        #[test]
        fn toggle_fullscreen_within_gaps_for_window_targets_by_id() {
            // Tiled workspace: window 2 is focused, toggle window 1 by ID.
            let mut rig = stage4_rig(LayoutMode::Bsp, Start::Command, GapSettings::default());
            let right = rig.right;
            rig.open(right, 1, true);
            rig.open(right, 2, true);
            rig.focus(2);
            let resp = rig.engine.toggle_fullscreen_within_gaps_for_window(&rig.store, right, w(1));
            assert!(resp.changed);
            rig.layout();
            assert_eq!(rig.frame_of(1), rect(W, 0., W, H));

            // Floating workspace: window 4 is focused, toggle window 3 by ID.
            let left = rig.left;
            rig.open(left, 3, true);
            rig.open(left, 4, true);
            rig.focus(4);
            let before_4 = rig.frame_of(4);
            let resp = rig.engine.toggle_fullscreen_within_gaps_for_window(&rig.store, left, w(3));
            assert!(resp.changed);
            rig.layout();
            assert_eq!(rig.frame_of(3), rect(0., 0., W, H));
            assert_eq!(rig.frame_of(4), before_4);
        }
    }
}
