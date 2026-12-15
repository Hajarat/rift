// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
//! The windows of a floating workspace, held while the flag is on. The floating-window manager
//! places them; this keeps which windows the workspace holds, in what order, which is selected
//! and which take part, so the flag going off tiles them in that order. It tiles nothing, and
//! every tiling query and command finds nothing here.

use objc2_core_foundation::CGRect;
use serde::{Deserialize, Serialize};

use super::groups::GroupLayouts;
use super::{
    EditResult, Focus, FocusResult, LayoutEdit, LayoutSystem, WindowChange,
    WindowLayoutConstraints, WindowQuery,
};
use crate::actor::app::{WindowId, pid_t};
use crate::common::collections::HashMap;
use crate::common::config::WindowInsertionPoint;
use crate::layout_engine::{Direction, LayoutId};
use crate::model::tree::Placement;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HeldLayoutSystem {
    groups: GroupLayouts,
    #[serde(skip)]
    insertion: WindowInsertionPoint,
}

impl HeldLayoutSystem {
    pub fn new(insertion: WindowInsertionPoint) -> Self {
        Self {
            groups: GroupLayouts::default(),
            insertion,
        }
    }

    pub fn insertion_point(&self) -> WindowInsertionPoint { self.insertion }

    pub fn set_window_insertion_point(&mut self, point: WindowInsertionPoint) {
        self.insertion = point;
    }

    pub fn draw_tree(&self, layout: LayoutId) -> String { self.groups.draw_tree(layout, &[]) }

    pub fn container_tree(&self, layout: LayoutId) -> rift_protocol::ContainerTreeNode {
        self.groups.container_tree_with_roles(layout, &[])
    }

    pub fn window_slot(&self, layout: LayoutId, window: WindowId) -> Option<Vec<usize>> {
        self.groups.window_slot(layout, window)
    }

    /// An arrival goes after the selected window, or last with `end_of_tree`. The selection stays,
    /// as in the tiling layouts: the engine's insertion cursor chains windows arriving in a row.
    fn add_window(&mut self, layout: LayoutId, window: WindowId) {
        self.add_window_after(layout, window, None);
    }

    /// Adds `window` after `after` when given and held here, else after the selection (with
    /// `NextToSelection`) or last. The selection stays: only focus moves it.
    pub(crate) fn add_window_after(
        &mut self,
        layout: LayoutId,
        window: WindowId,
        after: Option<WindowId>,
    ) {
        if self.groups.contains_window(layout, window) {
            return;
        }
        // The tree is flat: every window is a child of the root.
        let after = after.and_then(|wid| self.groups.tree.window.node_for(layout, wid));
        let anchor = after.or_else(|| {
            (self.insertion == WindowInsertionPoint::NextToSelection)
                .then(|| self.groups.focused_leaf(layout).map(|(node, _)| node))
                .flatten()
        });
        let node = self.groups.tree.insert(match anchor {
            Some(anchor) => Placement::After(anchor),
            None => Placement::Back(self.groups.root(layout)),
        });
        self.groups
            .tree
            .window
            .set_window(&mut self.groups.tree.map, layout, node, window);
    }
}

impl LayoutSystem for HeldLayoutSystem {
    fn window_participates(&self, window: WindowId) -> bool {
        self.groups.window_participates(window)
    }

    fn set_window_participation(&mut self, window: WindowId, participates: bool) -> bool {
        self.groups.set_window_participation(window, participates)
    }

    fn create_layout(&mut self) -> LayoutId { self.groups.create_layout() }

    fn contains_layout(&self, layout: LayoutId) -> bool { self.groups.contains_layout(layout) }

    fn clone_layout(&mut self, layout: LayoutId) -> LayoutId { self.groups.clone_layout(layout) }

    fn remove_layout(&mut self, layout: LayoutId) { self.groups.remove_layout(layout) }

    fn calculate_layout(
        &self,
        _layout: LayoutId,
        _screen: CGRect,
        _stack_offset: f64,
        _constraints: &HashMap<WindowId, WindowLayoutConstraints>,
        _gaps: &crate::common::config::GapSettings,
        _stack_line: crate::common::config::StackLineReserve,
    ) -> Vec<(WindowId, CGRect)> {
        Vec::new()
    }

    fn selected_window(&self, layout: LayoutId) -> Option<WindowId> {
        self.groups.selected_window(layout)
    }

    fn window_in_direction(&self, _layout: LayoutId, _direction: Direction) -> Option<WindowId> {
        None
    }

    fn has_windows_for_app(&self, layout: LayoutId, pid: pid_t) -> bool {
        self.groups.has_windows_for_app(layout, pid)
    }

    fn contains_window(&self, layout: LayoutId, wid: WindowId) -> bool {
        self.groups.contains_window(layout, wid)
    }

    fn has_any_fullscreen_node(&self, _layout: LayoutId) -> bool { false }

    fn windows(&self, layout: LayoutId, query: WindowQuery) -> Vec<WindowId> {
        self.groups.windows(layout, query)
    }

    fn focus(&mut self, layout: LayoutId, focus: Focus) -> FocusResult {
        match focus {
            Focus::Select(_) => self.groups.focus(layout, focus),
            Focus::Ascend | Focus::Descend | Focus::Direction(_) => FocusResult::selection(false),
        }
    }

    fn update(&mut self, change: WindowChange<'_>) {
        match change {
            WindowChange::Add(layout, window, _) => self.add_window(layout, window),
            WindowChange::Remove(window) | WindowChange::RemoveAndRebalance(window) => {
                self.groups.remove_window(window);
            }
            WindowChange::Replace(from, to) => self.groups.replace_window(from, to),
            WindowChange::CloseApp(pid) => self.groups.close_app(pid),
            WindowChange::Resize { .. } => {}
        }
    }

    fn edit_layout(&mut self, _layout: LayoutId, _edit: LayoutEdit) -> EditResult {
        EditResult::Unsupported
    }

    fn edit(&mut self, _layout: LayoutId, _edit: LayoutEdit) -> EditResult {
        EditResult::Unsupported
    }
}
