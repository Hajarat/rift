//! Pure computation of overlay focus-ring and glow targets from reactor state.

use super::Reactor;
use crate::actor::app::WindowId;
use crate::actor::overlay::{GlowTarget, GlowWindow, OverlayTargets, RingTarget};
use crate::sys::screen::SpaceId;
use crate::sys::window_server::WindowServerId;

impl Reactor {
    /// Computes the desired overlay rings and glow placement from the current reactor state.
    pub(crate) fn compute_overlay_targets(&self) -> OverlayTargets {
        OverlayTargets {
            rings: self.compute_ring_targets(),
            glow: self.compute_glow_target(),
        }
    }

    /// Where the dictation glow may go. Unlike the rings it shows in fullscreen. While the glow
    /// is off, `focused` stays `None` so focus changes send nothing new, but `hidden` still
    /// tracks Mission Control and topology invalidation so a Space change always publishes a
    /// clearing update once it settles.
    fn compute_glow_target(&self) -> GlowTarget {
        if self.is_mission_control_active() || self.refreshes_blocked() {
            return GlowTarget { focused: None, hidden: true };
        }
        if !self.config.settings.ui.glow.is_active() {
            return GlowTarget::default();
        }
        GlowTarget {
            focused: self.glow_window(),
            hidden: false,
        }
    }

    /// The focused window, if its Space is on a display now, a macOS fullscreen Space included.
    /// Only recorded facts name that Space: guessing one from the window's frame would always
    /// name a shown Space, and so accept a window nobody can see.
    fn glow_window(&self) -> Option<GlowWindow> {
        let wid = self.main_window()?;
        let sampled_space = (self.main_window_tracker.window_server_focus() == Some(wid))
            .then(|| self.main_window_tracker.native_space())
            .flatten();
        let (window_server_id, space) = if let Some(window) = self.windows.window(wid) {
            if !window.info.is_standard || window.info.is_minimized {
                return None;
            }
            let space = self
                .windows
                .native_space(wid)
                .or_else(|| self.assigned_space_for_window_id(wid))
                .or(sampled_space)?;
            (window.info.sys_id?, space)
        } else {
            (WindowServerId::from(wid), sampled_space?)
        };
        let shown = self.space_state.screens.iter().any(|screen| screen.space == Some(space))
            || self.space_state.shown_fullscreen_spaces.contains(&space);
        if !shown {
            return None;
        }
        let bundle_id = self.apps.get(&wid.pid).and_then(|app| app.info.bundle_id.clone());
        Some(GlowWindow {
            window_server_id,
            bundle_id,
            space,
        })
    }

    fn compute_ring_targets(&self) -> Vec<RingTarget> {
        let border = &self.config.settings.ui.border;
        if !border.enabled || self.is_mission_control_active() || self.refreshes_blocked() {
            return Vec::new();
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

        if let Some((wsid, space)) = self.focused_overlay_target(move_dragged) {
            focused_wsid = Some(wsid);
            rings.push(RingTarget {
                window_server_id: wsid,
                focused: true,
                space,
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
                        space,
                    });
                }
            }
            unfocused.sort_by_key(|ring| ring.window_server_id.as_u32());
            unfocused.dedup_by_key(|ring| ring.window_server_id);
            rings.extend(unfocused);
        }

        rings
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
    ) -> Option<(WindowServerId, SpaceId)> {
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
            // Recorded Spaces only. This runs after every event, so unlike
            // `best_space_for_window_id` it must not ask WindowServer.
            let space = self
                .windows
                .native_space(wid)
                .or_else(|| self.assigned_space_for_window_id(wid))
                .or_else(|| self.best_space_for_frame(&window.frame_monotonic));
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
        Some((wsid, space))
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
    use crate::layout_engine::{
        LayoutCommand, LayoutEngine, LayoutEvent, WindowDropAction, WindowDropRequest,
    };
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
    fn the_glow_target_follows_the_focused_window_even_in_fullscreen_and_hides_in_mission_control()
    {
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
        let w1 = reactor.test_window_server_id(WindowId::new(1, 1));

        // Off: nothing changes for the glow, so focus changes send nothing new.
        assert_eq!(
            reactor.compute_overlay_targets().glow,
            overlay::GlowTarget::default()
        );

        reactor.config.settings.ui.glow = crate::common::config::GlowSettings {
            enabled: true,
            tools: vec!["com.superduper.superwhisper".into()],
        };
        let glow = reactor.compute_overlay_targets().glow;
        assert!(!glow.hidden);
        assert_eq!(glow.focused.map(|w| w.window_server_id), Some(w1));

        // Unlike the rings, the glow stays in fullscreen.
        reactor.handle_event(Event::Command(Command::Layout(LayoutCommand::ToggleFullscreen)));
        assert!(reactor.compute_overlay_targets().rings.is_empty());
        let glow = reactor.compute_overlay_targets().glow;
        assert_eq!(glow.focused.map(|w| w.window_server_id), Some(w1));

        // The border's switch does not affect it either.
        reactor.config.settings.ui.border.enabled = false;
        assert!(reactor.compute_overlay_targets().glow.focused.is_some());

        reactor.handle_event(Event::MissionControlNativeEntered);
        let glow = reactor.compute_overlay_targets().glow;
        assert!(glow.hidden && glow.focused.is_none());
        reactor.handle_event(Event::MissionControlNativeExited);
        assert!(!reactor.compute_overlay_targets().glow.hidden);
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

    fn add_tile(reactor: &mut Reactor, wid: WindowId, wsid: u32, space: SpaceId, x: f64) {
        let frame = CGRect::new(CGPoint::new(x, 100.0), CGSize::new(300.0, 300.0));
        reactor.add_test_window(wid, WindowServerId::new(wsid), Some(space), frame);
        reactor.assign_test_window_to_active_workspace(space, wid);
        reactor.handle_test_layout_event(LayoutEvent::WindowAdded(space, wid));
    }

    /// Two displays, each showing its own Space, with two tiles on the first and one on the second.
    fn two_display_reactor() -> (Reactor, SpaceId, SpaceId) {
        let (_, mut reactor, _) = setup_reactor();
        let (left, right) = (SpaceId::new(1), SpaceId::new(2));
        reactor.handle_event(space_state_event(
            vec![
                CGRect::new(CGPoint::ZERO, CGSize::new(1000.0, 800.0)),
                CGRect::new(CGPoint::new(1000.0, 0.0), CGSize::new(1000.0, 800.0)),
            ],
            vec![Some(left), Some(right)],
        ));
        add_tile(&mut reactor, WindowId::new(1, 1), 101, left, 100.0);
        add_tile(&mut reactor, WindowId::new(1, 2), 102, left, 500.0);
        add_tile(&mut reactor, WindowId::new(1, 3), 103, right, 1100.0);
        reactor.config.settings.ui.border.unfocused = true;
        (reactor, left, right)
    }

    fn rings(reactor: &Reactor) -> Vec<(u32, bool, SpaceId)> {
        reactor
            .compute_overlay_targets()
            .rings
            .iter()
            .map(|ring| (ring.window_server_id.as_u32(), ring.focused, ring.space))
            .collect()
    }

    #[test]
    fn targets_use_the_recorded_space_and_never_ask_window_server() {
        use crate::sys::window_server::{set_window_spaces_override, window_space_query_count};

        let (mut reactor, left, right) = two_display_reactor();
        let (wid, wsid) = (WindowId::new(1, 1), WindowServerId::new(101));
        reactor.config.settings.ui.border.unfocused = false;
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_event(Event::WindowServerFocusChanged(wid, left, None));
        assert_eq!(reactor.main_window(), Some(wid));

        // WindowServer already reports the other Space, but the reactor has not recorded it.
        set_window_spaces_override(wsid, Some(vec![right.get()]));
        let queries = window_space_query_count();
        assert_eq!(rings(&reactor), vec![(101, true, left)]);
        assert_eq!(rings(&reactor), vec![(101, true, left)]);
        reactor.publish_overlay_targets();

        // Once recorded, the target follows the window to the other display.
        reactor.mark_test_window_visible_in_space(wsid, right);
        assert_eq!(rings(&reactor), vec![(101, true, right)]);
        assert!(reactor.publish_overlay_targets());

        // With nothing recorded, the assigned workspace decides.
        reactor.windows.set_window_server_space(wsid, None);
        assert_eq!(rings(&reactor), vec![(101, true, left)]);
        let asked = window_space_query_count() - queries;
        set_window_spaces_override(wsid, None);
        assert_eq!(asked, 0);
    }

    #[test]
    fn unfocused_rings_cover_the_active_workspace_of_each_visible_space() {
        let (mut reactor, left, right) = two_display_reactor();
        assert_eq!(rings(&reactor), vec![
            (101, false, left),
            (102, false, left),
            (103, false, right)
        ]);

        // Switching workspace on one display leaves the other display's rings alone.
        let first = reactor.test_workspace(left, 0);
        let second = reactor.test_workspace(left, 1);
        assert!(reactor.set_test_active_workspace(left, second));
        assert_eq!(rings(&reactor), vec![(103, false, right)]);
        assert!(reactor.set_test_active_workspace(left, first));
        assert_eq!(rings(&reactor).len(), 3);
    }

    #[test]
    fn minimised_windows_get_no_ring_until_restored() {
        let (mut reactor, left, right) = two_display_reactor();
        let focused = WindowId::new(1, 1);
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_event(Event::WindowServerFocusChanged(focused, left, None));
        let all = vec![(101, true, left), (102, false, left), (103, false, right)];
        assert_eq!(rings(&reactor), all);

        for (window, remaining) in [
            (focused, vec![(102, false, left), (103, false, right)]),
            (WindowId::new(1, 2), vec![(101, true, left), (103, false, right)]),
        ] {
            reactor.windows.window_mut(window).unwrap().info.is_minimized = true;
            assert_eq!(rings(&reactor), remaining);
            reactor.windows.window_mut(window).unwrap().info.is_minimized = false;
            assert_eq!(rings(&reactor), all);
        }
    }

    #[test]
    fn glow_switched_on_after_a_space_change_with_nothing_focused_shows() {
        for border_enabled in [false, true] {
            let (_, mut reactor, mut rx) = setup_reactor();
            reactor.config.settings.ui.border.enabled = border_enabled;
            let space1 = SpaceId::new(1);
            let space2 = SpaceId::new(2);
            let mut state = crate::actor::spaces::ForwardedSpaceState::default();
            state.revision = 1;
            state.authoritative = true;
            state.membership_complete = true;
            state.screens = vec![screen(1, 0.0, "uuid-1", Some(space1))];
            state.active_spaces.insert(space1);
            reactor.handle_event(Event::SpaceStateChanged(state));
            while rx.try_recv().is_ok() {}

            // Space switch while glow is off and no window is focused: invalidation publishes
            // hidden = true, and the settled sample publishes hidden = false so the overlay
            // clears ActiveSpaceChanged even when no window has focus.
            reactor.handle_event(Event::TopologyInvalidated(2));
            let mut settled = crate::actor::spaces::ForwardedSpaceState::default();
            settled.revision = 2;
            settled.authoritative = true;
            settled.membership_complete = true;
            settled.screens = vec![screen(1, 0.0, "uuid-1", Some(space2))];
            settled.active_spaces.insert(space2);
            reactor.handle_event(Event::SpaceStateChanged(settled));

            let mut last_glow = None;
            while let Ok((_, overlay::Event::TargetsUpdated(targets))) = rx.try_recv() {
                last_glow = Some(targets.glow);
            }
            assert_eq!(
                last_glow,
                Some(GlowTarget { focused: None, hidden: false }),
                "border={border_enabled}: reactor must clear glow.hidden after Space settles"
            );

            // Turning the glow on afterwards keeps hidden = false.
            reactor.config.settings.ui.glow = crate::common::config::GlowSettings {
                enabled: true,
                tools: vec!["com.superduper.superwhisper".into()],
            };
            let glow = reactor.compute_overlay_targets().glow;
            assert!(!glow.hidden && glow.focused.is_none());
        }
    }

    #[test]
    fn stale_focus_on_a_non_visible_space_does_not_get_a_glow_window() {
        let (mut apps, mut reactor, _) = setup_reactor();
        let space1 = SpaceId::new(1);
        let space2 = SpaceId::new(2);
        reactor.handle_event(space_state_event(
            vec![CGRect::new(CGPoint::ZERO, CGSize::new(1000.0, 800.0))],
            vec![Some(space1)],
        ));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_events(apps.make_app_with_opts(
            1,
            make_windows(1),
            Some(WindowId::new(1, 1)),
            true,
            true,
        ));
        reactor.config.settings.ui.glow = crate::common::config::GlowSettings {
            enabled: true,
            tools: vec!["com.superduper.superwhisper".into()],
        };
        assert!(reactor.compute_overlay_targets().glow.focused.is_some());

        // Switch to empty Space 2 while main_window() still points to the window on Space 1.
        reactor.handle_event(space_state_event(
            vec![CGRect::new(CGPoint::ZERO, CGSize::new(1000.0, 800.0))],
            vec![Some(space2)],
        ));
        let glow = reactor.compute_overlay_targets().glow;
        assert!(!glow.hidden);
        assert_eq!(glow.focused, None);
    }

    #[test]
    fn native_fullscreen_space_keeps_the_focused_glow_target_while_hiding_rings() {
        let (mut apps, mut reactor, _) = setup_reactor();
        let space1 = SpaceId::new(1);
        let space2 = SpaceId::new(2);
        let fullscreen_space = SpaceId::new(90);
        reactor.handle_event(space_state_event(
            vec![
                CGRect::new(CGPoint::ZERO, CGSize::new(1920.0, 1080.0)),
                CGRect::new(CGPoint::new(1920.0, 0.0), CGSize::new(1920.0, 1080.0)),
            ],
            vec![Some(space1), Some(space2)],
        ));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_events(apps.make_app_with_opts(
            1,
            make_windows(1),
            Some(WindowId::new(1, 1)),
            true,
            true,
        ));
        let wid = WindowId::new(1, 1);
        let wsid = reactor.test_window_server_id(wid);
        reactor.config.settings.ui.glow = crate::common::config::GlowSettings {
            enabled: true,
            tools: vec!["com.superduper.superwhisper".into()],
        };

        // Display 1 enters macOS native fullscreen: spaces.rs strips screen.space to None
        // and records the fullscreen Space in fullscreen_spaces.
        reactor.windows.set_window_server_space(wsid, Some(fullscreen_space));
        let mut fs_state = crate::actor::spaces::ForwardedSpaceState::default();
        fs_state.revision = 2;
        fs_state.authoritative = true;
        fs_state.membership_complete = true;
        fs_state.screens = vec![
            screen(1, 0.0, "uuid-1", None),
            screen(2, 1920.0, "uuid-2", Some(space2)),
        ];
        fs_state.active_spaces.insert(space2);
        fs_state.fullscreen_spaces.insert(fullscreen_space);
        fs_state.shown_fullscreen_spaces.insert(fullscreen_space);
        reactor.handle_event(Event::SpaceStateChanged(fs_state));

        let targets = reactor.compute_overlay_targets();
        assert!(targets.rings.is_empty(), "native fullscreen hides rings");
        assert!(!targets.glow.hidden);
        let focused = targets.glow.focused.expect("glow still targets native fullscreen window");
        assert_eq!(focused.window_server_id, wsid);
        assert_eq!(focused.space, fullscreen_space);
    }

    /// What one display shows: a user Space or a macOS fullscreen Space.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Shows {
        User(u64),
        Fullscreen(u64),
    }

    /// A settled sample at the current revision. Fullscreen Spaces 90 to 92 always exist.
    fn shows(reactor: &mut Reactor, displays: &[Shows]) {
        let screens = displays.iter().zip(1..).map(|(shows, id)| {
            let space = match shows {
                Shows::User(space) => Some(SpaceId::new(*space)),
                Shows::Fullscreen(_) => None,
            };
            screen(id, f64::from(id - 1) * 1000.0, &format!("uuid-{id}"), space)
        });
        let mut state = crate::actor::reactor::testing::forwarded_space_state(screens.collect());
        state.fullscreen_spaces = (90..=92).map(SpaceId::new).collect();
        state.shown_fullscreen_spaces = displays
            .iter()
            .filter_map(|shows| match shows {
                Shows::Fullscreen(space) => Some(SpaceId::new(*space)),
                Shows::User(_) => None,
            })
            .collect();
        reactor.handle_event(Event::SpaceStateChanged(state));
    }

    /// The boundary of the glow's contract: the focused window is framed exactly when its
    /// recorded Space is on a display now, whatever the other display shows.
    #[test]
    fn the_glow_targets_the_focused_window_exactly_when_its_space_is_shown() {
        use Shows::{Fullscreen, User};

        let (mut reactor, left, _) = two_display_reactor();
        reactor.config.settings.ui.glow = crate::common::config::GlowSettings {
            enabled: true,
            tools: vec!["com.superduper.superwhisper".into()],
        };
        let (wid, wsid) = (WindowId::new(1, 1), WindowServerId::new(101));
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_event(Event::WindowServerFocusChanged(wid, left, None));

        let all = [
            User(1),
            User(2),
            User(3),
            Fullscreen(90),
            Fullscreen(91),
            Fullscreen(92),
        ];
        let mut layouts: Vec<Vec<Shows>> = all.iter().map(|shows| vec![*shows]).collect();
        for first in all {
            layouts.extend(all.iter().filter(|s| **s != first).map(|second| vec![first, *second]));
        }
        // Each layout follows the last without a Space change signal, so a switch from one
        // fullscreen Space to another has to arrive through the sample alone.
        for layout in &layouts {
            shows(&mut reactor, layout);
            for home in all {
                let (User(space) | Fullscreen(space)) = home;
                let space = SpaceId::new(space);
                reactor.windows.set_window_server_space(wsid, Some(space));
                let glow = reactor.compute_overlay_targets().glow;
                assert!(!glow.hidden);
                assert_eq!(
                    glow.focused.map(|window| (window.window_server_id, window.space)),
                    layout.contains(&home).then_some((wsid, space)),
                    "window on {home:?}, displays show {layout:?}"
                );
            }
        }
    }

    #[test]
    fn a_window_with_no_recorded_space_gets_no_glow() {
        let (mut reactor, left, _) = two_display_reactor();
        reactor.config.settings.ui.glow = crate::common::config::GlowSettings {
            enabled: true,
            tools: vec!["com.superduper.superwhisper".into()],
        };
        reactor.config.settings.ui.border.enabled = false;
        let (wid, wsid) = (WindowId::new(1, 1), WindowServerId::new(101));
        let target = |reactor: &Reactor| {
            reactor.compute_overlay_targets().glow.focused.map(|window| window.space)
        };
        reactor.handle_event(Event::ApplicationGloballyActivated(1));
        reactor.handle_event(Event::WindowServerFocusChanged(wid, left, None));
        assert_eq!(target(&reactor), Some(left));

        // With nothing recorded natively, the assigned workspace decides, as for the rings.
        reactor.windows.set_window_server_space(wsid, None);
        assert_eq!(target(&reactor), Some(left));

        // An unmanaged window has only the Space of its focus sample.
        let unmanaged = WindowId::new(1, 77);
        for (space, shown) in [(left, true), (SpaceId::new(9), false)] {
            reactor.handle_event(Event::WindowServerFocusChanged(unmanaged, space, None));
            assert_eq!(reactor.main_window(), Some(unmanaged));
            assert_eq!(target(&reactor), shown.then_some(space));
        }
    }
}
