//! Pure computation of overlay focus-ring targets from reactor state.

use super::Reactor;
use crate::actor::app::WindowId;
use crate::actor::overlay::{OverlayTargets, RingTarget};
use crate::sys::screen::SpaceId;
use crate::sys::window_server::WindowServerId;

impl Reactor {
    /// Computes the desired overlay rings from the current reactor state.
    pub(crate) fn compute_overlay_targets(&self) -> OverlayTargets {
        let border = &self.config.settings.ui.border;
        if !border.enabled || self.is_mission_control_active() || self.refreshes_blocked() {
            return OverlayTargets::default();
        }

        let move_dragged = self
            .drag_manager
            .actor
            .kind()
            .filter(|kind| kind.is_move())
            .and_then(|_| self.drag_manager.actor.source())
            .map(|source| source.window);

        let mut rings = Vec::new();
        let mut focused_wsid = None;

        if let Some((wsid, display_uuid)) = self.focused_overlay_target(move_dragged) {
            focused_wsid = Some(wsid);
            rings.push(RingTarget {
                window_server_id: wsid,
                focused: true,
                display_uuid,
            });
        }

        if border.unfocused {
            let mut unfocused = Vec::new();
            for screen in &self.space_state.screens {
                let Some(space) = screen.space else {
                    continue;
                };
                if !self.space_allows_overlay_rings(space) {
                    continue;
                }
                let display_uuid = screen.display_uuid_owned();
                for wid in
                    self.layout_manager.layout_engine.visible_overlay_windows(&self.windows, space)
                {
                    if move_dragged == Some(wid) {
                        continue;
                    }
                    let Some(window) = self.windows.window(wid) else {
                        continue;
                    };
                    if window.info.is_minimized || window.info.ignores_mouse_events {
                        continue;
                    }
                    let Some(wsid) = window.info.sys_id else {
                        continue;
                    };
                    if focused_wsid == Some(wsid) {
                        continue;
                    }
                    unfocused.push(RingTarget {
                        window_server_id: wsid,
                        focused: false,
                        display_uuid: display_uuid.clone(),
                    });
                }
            }
            unfocused.sort_by_key(|ring| ring.window_server_id.as_u32());
            unfocused.dedup_by_key(|ring| ring.window_server_id);
            rings.extend(unfocused);
        }

        OverlayTargets { rings }
    }

    fn space_allows_overlay_rings(&self, space: SpaceId) -> bool {
        self.is_space_active(space)
            && !self.is_fullscreen_space(space)
            && !self
                .layout_manager
                .layout_engine
                .active_workspace_has_screen_fullscreen(&self.windows, space)
    }

    fn focused_overlay_target(
        &self,
        move_dragged: Option<WindowId>,
    ) -> Option<(WindowServerId, Option<String>)> {
        let wid = self.main_window()?;
        if move_dragged == Some(wid) {
            return None;
        }

        let (wsid, space) = if let Some(window) = self.windows.window(wid) {
            if !window.info.is_standard
                || window.info.is_minimized
                || window.info.ignores_mouse_events
            {
                return None;
            }
            let wsid = window.info.sys_id?;
            let space = self.best_space_for_window_id(wid);
            (wsid, space)
        } else if self.main_window_tracker.window_server_focus() == Some(wid) {
            // Unmanaged ordinary window resolved directly from WindowServer key focus.
            (
                WindowServerId::from(wid),
                self.main_window_tracker.native_space(),
            )
        } else {
            return None;
        };

        let space = space.or_else(|| self.raw_command_space())?;
        if !self.space_allows_overlay_rings(space) {
            return None;
        }
        let display_uuid = self
            .space_state
            .screen_by_space(space)
            .and_then(|screen| screen.display_uuid_owned());
        Some((wsid, display_uuid))
    }

    pub(super) fn publish_overlay_targets(&mut self) -> bool {
        let Some(tx) = &self.channels.overlay_tx else {
            return false;
        };
        let targets = self.compute_overlay_targets();
        if self.last_overlay_targets.as_ref() == Some(&targets) {
            return false;
        }
        self.last_overlay_targets = Some(targets.clone());
        if let Err(error) = tx.try_send(crate::actor::overlay::Event::TargetsUpdated(targets)) {
            tracing::warn!(%error, "failed to send overlay targets");
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;
    use crate::actor;
    use crate::actor::app::Quiet;
    use crate::actor::drag::{DragKind, DragScene, DragSource};
    use crate::actor::overlay;
    use crate::actor::reactor::testing::{Apps, make_windows, space_state_event};
    use crate::actor::reactor::{Command, Event};
    use crate::layout_engine::{LayoutCommand, LayoutEngine, WindowDropAction, WindowDropRequest};
    use crate::sys::screen::ScreenInfo;

    fn screen(id: u32, x: f64, uuid: &str, space: Option<SpaceId>) -> ScreenInfo {
        ScreenInfo {
            id: crate::sys::screen::ScreenId::new(id),
            frame: CGRect::new(CGPoint::new(x, 0.0), CGSize::new(1000.0, 800.0)),
            backing_scale: 2.0,
            is_builtin: id == 1,
            display_uuid: uuid.to_string(),
            name: Some(format!("Display {id}")),
            space,
        }
    }

    fn setup_reactor() -> (Apps, Reactor, actor::Receiver<overlay::Event>) {
        let apps = Apps::new();
        let mut reactor = Reactor::new_for_test(LayoutEngine::new(
            &crate::common::config::VirtualWorkspaceSettings::default(),
            &crate::common::config::LayoutSettings::default(),
        ));
        let (tx, rx) = actor::channel();
        reactor.channels.overlay_tx = Some(tx);
        (apps, reactor, rx)
    }

    #[test]
    fn focused_and_unfocused_rings_follow_main_window_and_stack_selection() {
        let (mut apps, mut reactor, mut rx) = setup_reactor();
        let space = SpaceId::new(1);
        reactor.handle_event(space_state_event(
            vec![CGRect::new(CGPoint::ZERO, CGSize::new(1000.0, 800.0))],
            vec![Some(space)],
        ));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_events(apps.make_app_with_opts(
            1,
            make_windows(3),
            Some(WindowId::new(1, 1)),
            true,
            true,
        ));
        let w1 = reactor.test_window_server_id(WindowId::new(1, 1));
        let w2 = reactor.test_window_server_id(WindowId::new(1, 2));
        let w3 = reactor.test_window_server_id(WindowId::new(1, 3));

        // Default: only focused ring.
        let targets = reactor.compute_overlay_targets();
        assert_eq!(targets.rings.len(), 1);
        assert_eq!(targets.rings[0].window_server_id, w1);
        assert!(targets.rings[0].focused);

        // Enable unfocused rings: all 3 visible tiles get rings.
        reactor.config.settings.ui.border.unfocused = true;
        let targets = reactor.compute_overlay_targets();
        assert_eq!(targets.rings.len(), 3);
        assert_eq!(targets.rings[0].window_server_id, w1);
        assert!(targets.rings[0].focused);
        assert!(targets.rings[1..].iter().all(|r| !r.focused));
        let unfocused_ids: Vec<_> = targets.rings[1..].iter().map(|r| r.window_server_id).collect();
        assert!(unfocused_ids.contains(&w2) && unfocused_ids.contains(&w3));

        // Stack w3 onto w2 so one window is hidden inside the stack.
        assert!(
            reactor.layout_manager.layout_engine.apply_window_drop(WindowDropRequest {
                source: WindowId::new(1, 3),
                target: WindowId::new(1, 2),
                space,
                action: WindowDropAction::Stack,
            })
        );
        apps.simulate_until_quiet(&mut reactor);
        let targets = reactor.compute_overlay_targets();
        assert_eq!(
            targets.rings.len(),
            2,
            "hidden stack members must not receive an unfocused ring"
        );

        // Unchanged finish does not send duplicate TargetsUpdated.
        while rx.try_recv().is_ok() {}
        reactor.publish_overlay_targets();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn fullscreen_within_gaps_keeps_rings_while_true_fullscreen_and_native_fullscreen_hide_them() {
        let (mut apps, mut reactor, _) = setup_reactor();
        let space = SpaceId::new(1);
        reactor.handle_event(space_state_event(
            vec![CGRect::new(CGPoint::ZERO, CGSize::new(1000.0, 800.0))],
            vec![Some(space)],
        ));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_events(apps.make_app_with_opts(
            1,
            make_windows(2),
            Some(WindowId::new(1, 1)),
            true,
            true,
        ));
        assert_eq!(reactor.compute_overlay_targets().rings.len(), 1);

        // Fullscreen within gaps keeps rings.
        reactor.handle_event(Event::Command(Command::Layout(
            LayoutCommand::ToggleFullscreenWithinGaps,
        )));
        assert_eq!(reactor.compute_overlay_targets().rings.len(), 1);

        // True fullscreen hides rings on that Space.
        reactor.handle_event(Event::Command(Command::Layout(LayoutCommand::ToggleFullscreen)));
        assert!(reactor.compute_overlay_targets().rings.is_empty());

        // Exit fullscreen restores rings.
        reactor.handle_event(Event::Command(Command::Layout(LayoutCommand::ToggleFullscreen)));
        assert_eq!(reactor.compute_overlay_targets().rings.len(), 1);

        // Native fullscreen Space hides rings on that Space.
        reactor.space_state.fullscreen_spaces.insert(space);
        assert!(reactor.compute_overlay_targets().rings.is_empty());
    }

    #[test]
    fn mission_control_session_lock_disabled_space_and_move_drag_rules() {
        let (mut apps, mut reactor, _) = setup_reactor();
        let space = SpaceId::new(1);
        let mut state = crate::actor::spaces::ForwardedSpaceState::default();
        state.revision = 1;
        state.authoritative = true;
        state.membership_complete = true;
        state.screens = vec![screen(1, 0.0, "uuid-1", Some(space))];
        state.active_spaces.insert(space);
        reactor.handle_event(Event::SpaceStateChanged(state));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_events(apps.make_app_with_opts(
            1,
            make_windows(2),
            Some(WindowId::new(1, 1)),
            true,
            true,
        ));
        assert_eq!(reactor.compute_overlay_targets().rings.len(), 1);

        // Mission Control hides all rings.
        reactor.handle_event(Event::MissionControlNativeEntered);
        assert!(reactor.compute_overlay_targets().rings.is_empty());
        reactor.handle_event(Event::MissionControlNativeExited);
        assert_eq!(reactor.compute_overlay_targets().rings.len(), 1);

        // Session lock (topology invalidation) hides all rings; a fresh authoritative sample restores them.
        reactor.handle_event(Event::TopologyInvalidated(2));
        assert!(reactor.compute_overlay_targets().rings.is_empty());
        let mut resumed = crate::actor::spaces::ForwardedSpaceState::default();
        resumed.revision = 2;
        resumed.authoritative = true;
        resumed.membership_complete = true;
        resumed.screens = vec![screen(1, 0.0, "uuid-1", Some(space))];
        resumed.active_spaces.insert(space);
        reactor.handle_event(Event::SpaceStateChanged(resumed));
        assert_eq!(reactor.compute_overlay_targets().rings.len(), 1);

        // Move drag hides the dragged window's ring; resize drag keeps it.
        let wid = WindowId::new(1, 1);
        let frame = CGRect::new(CGPoint::ZERO, CGSize::new(500.0, 400.0));
        let source = DragSource {
            window: wid,
            origin_frame: frame,
            last_frame: frame,
            origin_space: Some(space),
            current_space: Some(space),
            tiled: true,
        };
        reactor.drag_manager.actor.begin_native(source, DragScene::default());
        assert_eq!(reactor.drag_manager.actor.kind(), Some(DragKind::NativeMove));
        assert!(reactor.compute_overlay_targets().rings.is_empty());
        let _ = reactor.drag_manager.actor.cancel();
        assert_eq!(reactor.compute_overlay_targets().rings.len(), 1);

        reactor.drag_manager.actor.begin_modifier(
            source,
            crate::actor::drag::MouseButton::Right,
            CGPoint::new(490.0, 390.0),
            crate::actor::drag::ModifierDrag::Resize {
                min: CGSize::new(100.0, 100.0),
                max: CGSize::new(2000.0, 2000.0),
                screen_midpoint: None,
            },
        );
        assert_eq!(reactor.drag_manager.actor.kind(), Some(DragKind::ModifierResize));
        assert_eq!(reactor.compute_overlay_targets().rings.len(), 1);
        let _ = reactor.drag_manager.actor.cancel();

        // Tiling switched off on that Space hides rings on it.
        reactor.active_spaces.remove(&space);
        assert!(reactor.compute_overlay_targets().rings.is_empty());
        reactor.active_spaces.insert(space);

        // Unmanaged ordinary window resolved via WindowServer focus still gets focused ring.
        let unmanaged = WindowId::new(99, 777);
        reactor.handle_event(Event::ApplicationGloballyActivated(99));
        reactor.handle_event(Event::WindowServerFocusChanged(unmanaged, space, None));
        let targets = reactor.compute_overlay_targets();
        assert_eq!(targets.rings.len(), 1);
        assert_eq!(targets.rings[0].window_server_id, WindowServerId::new(777));
        assert!(targets.rings[0].focused);

        // Non-standard managed window gets no focused ring.
        let mut non_standard = make_windows(1);
        non_standard[0].is_standard = false;
        reactor.handle_event(Event::ApplicationGloballyActivated(2));
        reactor.handle_events(apps.make_app_with_opts(
            2,
            non_standard,
            Some(WindowId::new(2, 1)),
            true,
            true,
        ));
        reactor.handle_event(Event::ApplicationMainWindowChanged(
            2,
            Some(WindowId::new(2, 1)),
            Quiet::No,
        ));
        // Clear authoritative window_server_focus so main_window falls back to app 2's non-standard window.
        reactor.main_window_tracker.replace_window(unmanaged, None);
        assert!(reactor.compute_overlay_targets().rings.is_empty());
    }
}
