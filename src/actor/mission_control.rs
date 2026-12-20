// Modified in the Hajarat/rift fork, December 2026: send overview bounds to the overlay actor;
// non-toggling OpenAll event for trackpad overview swipes.
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGEventFlags, CGPreflightScreenCaptureAccess};
use objc2_foundation::MainThreadMarker;

use crate::actor::{self, config, reactor};
use crate::common::config::{AppWorkspaceRule, MissionControlSettings};
use crate::ui::mission_control::{
    DesktopBackgrounds, OverviewAction, OverviewSession, PreviewCache, RuleChoice, WindowChoice,
};

#[derive(Debug)]
pub enum Event {
    Snapshot {
        generation: u64,
        moved: Option<super::app::WindowId>,
        displays: Vec<crate::model::server::RuntimeDisplayData>,
        workspaces: Vec<crate::model::server::RuntimeWorkspaceData>,
    },
    PumpPreviews,
    DesktopBackgroundReady(u32, u64),
    DesktopDisplays(Vec<crate::sys::screen::ScreenInfo>),
    ShowAll,
    OpenAll,
    Dismiss,
    RefreshCurrentWorkspace,
    DropFinished(super::app::WindowId, bool),
    ActivationTarget(reactor::OverviewTarget),
    FocusOutcome(std::time::Instant, bool),
    Configure {
        settings: MissionControlSettings,
        shared: bool,
        rules: Vec<AppWorkspaceRule>,
    },
    /// What came of saving an app rule, in words for the user.
    RuleSaved(String),
    Input(Input),
}

/// Semantic input; native CGEvents stay on the existing input thread.
#[derive(Debug)]
pub enum Input {
    Dismiss,
    MoveNode(crate::layout_engine::Direction),
    ConsumeOrExpel(crate::layout_engine::Direction),
    SwitchWorkspace(crate::common::config::WorkspaceSelector),
    MoveToWorkspace(crate::common::config::WorkspaceSelector, bool),
    Left,
    Right,
    Up,
    Down,
    Activate,
    /// The shortcut that opened the overview was let go: open the selection.
    HotkeyReleased,
    ZoomStep(i8),
    FitWorkspace,
    FitAllWorkspaces,
    Cycle(bool),
    WindowSteps(i64),
    WorkspaceSteps(i64),
    Click(CGPoint),
    PointerDown(CGPoint),
    PointerDrag(CGPoint),
    PointerUp(CGPoint),
    Move(CGPoint),
    BeginPan(CGPoint),
    Pan(CGPoint),
    EndPan(CGPoint),
    Scroll {
        point: CGPoint,
        delta: CGPoint,
    },
    Zoom {
        point: CGPoint,
        delta: CGPoint,
    },
    Magnify {
        point: CGPoint,
        factor: f64,
    },
}

impl Input {
    pub(crate) fn from_command(command: &super::wm_controller::WmCommand) -> Option<Self> {
        use super::wm_controller::{WmCmd, WmCommand};
        use crate::layout_engine::{Direction, LayoutCommand};
        match command {
            WmCommand::ReactorCommand(reactor::Command::Layout(command)) => match command {
                LayoutCommand::MoveFocus(direction) => Some(match direction {
                    Direction::Left => Self::Left,
                    Direction::Right => Self::Right,
                    Direction::Up => Self::Up,
                    Direction::Down => Self::Down,
                }),
                LayoutCommand::MoveNode(direction) => Some(Self::MoveNode(*direction)),
                LayoutCommand::ConsumeOrExpelWindow(direction) => {
                    Some(Self::ConsumeOrExpel(*direction))
                }
                LayoutCommand::SwitchToWorkspace(index) => Some(Self::SwitchWorkspace(
                    crate::common::config::WorkspaceSelector::Index(*index),
                )),
                LayoutCommand::MoveWindowToWorkspace {
                    workspace,
                    follow,
                    window_id: None,
                } => Some(Self::MoveToWorkspace(workspace.clone(), *follow)),
                _ => None,
            },
            WmCommand::Wm(WmCmd::SwitchToWorkspace(workspace)) => {
                Some(Self::SwitchWorkspace(workspace.clone()))
            }
            WmCommand::Wm(WmCmd::MoveWindowToWorkspace(workspace)) => {
                Some(Self::MoveToWorkspace(workspace.clone(), false))
            }
            _ => None,
        }
    }

    fn navigation(&self) -> Option<(bool, i64)> {
        match *self {
            Self::Left | Self::Cycle(false) => Some((true, -1)),
            Self::Right | Self::Cycle(true) => Some((true, 1)),
            Self::WindowSteps(steps) => Some((true, steps)),
            Self::Up => Some((false, -1)),
            Self::Down => Some((false, 1)),
            Self::WorkspaceSteps(steps) => Some((false, steps)),
            _ => None,
        }
    }

    pub(crate) fn from_keycode(keycode: u16, flags: CGEventFlags) -> Option<Self> {
        if flags.intersects(
            CGEventFlags::MaskCommand | CGEventFlags::MaskControl | CGEventFlags::MaskAlternate,
        ) {
            return None;
        }
        if (123..=126).contains(&keycode) && flags.contains(CGEventFlags::MaskShift) {
            return None;
        }
        Some(match keycode {
            53 => Self::Dismiss,
            123 => Self::Left,
            124 => Self::Right,
            125 => Self::Down,
            126 => Self::Up,
            36 | 76 => Self::Activate,
            48 => Self::Cycle(!flags.contains(CGEventFlags::MaskShift)),
            _ => return None,
        })
    }
}

/// Save an app rule the way Settings does. Returns whether it decides about the window it was
/// chosen for. Waits for the config file, so never call it from an actor.
fn save_rule(config: &config::Sender, choice: &RuleChoice) -> Result<bool, String> {
    let ask = |event: &dyn Fn(_) -> config::Event| {
        let (response, rx) = std::sync::mpsc::sync_channel(1);
        config.send(event(response));
        rx.recv()
            .unwrap_or_else(|_| Err(format!("{} is closing.", crate::common::PRODUCT_NAME)))
    };
    let snapshot: config::SourceSnapshot = ask(&config::Event::QuerySource)?;
    let mut source = snapshot.source;
    let offer = choice
        .facts
        .offer(
            &source.virtual_workspaces.app_rules,
            choice.scope,
            choice.floating,
        )
        .filter(|offer| offer.covers == choice.covers)
        .ok_or("The app rules changed in the meantime.")?;
    source.virtual_workspaces.app_rules = offer.rules;
    ask(&|response| config::Event::ApplySource {
        expected_revision: snapshot.revision,
        source: Box::new(source.clone()),
        response,
    })?;
    Ok(offer.decides)
}

/// Collapse queued motion without crossing clicks, direction changes, or display targets.
fn merge_motion(event: &mut Event, next: Event) -> Result<(), Event> {
    match (event, next) {
        (Event::RefreshCurrentWorkspace, Event::RefreshCurrentWorkspace) => Ok(()),
        (Event::Input(input), Event::Input(next))
            if input.navigation().zip(next.navigation()).is_some_and(
                |((windows, steps), (next_windows, next_steps))| {
                    windows == next_windows && steps.signum() == next_steps.signum()
                },
            ) =>
        {
            let (windows, steps) = input.navigation().unwrap();
            let (_, next_steps) = next.navigation().unwrap();
            let steps = steps.saturating_add(next_steps);
            *input = if windows {
                Input::WindowSteps(steps)
            } else {
                Input::WorkspaceSteps(steps)
            };
            Ok(())
        }
        (Event::Input(Input::Move(point)), Event::Input(Input::Move(next)))
        | (Event::Input(Input::PointerDrag(point)), Event::Input(Input::PointerDrag(next)))
        | (Event::Input(Input::Pan(point)), Event::Input(Input::Pan(next))) => {
            *point = next;
            Ok(())
        }
        (
            Event::Input(Input::Scroll { point, delta }),
            Event::Input(Input::Scroll {
                point: next_point,
                delta: next_delta,
            }),
        ) if *point == next_point
            && (delta.y.abs() >= delta.x.abs()) == (next_delta.y.abs() >= next_delta.x.abs())
            && delta.x * next_delta.x >= 0.0
            && delta.y * next_delta.y >= 0.0 =>
        {
            delta.x += next_delta.x;
            delta.y += next_delta.y;
            Ok(())
        }
        (
            Event::Input(Input::Zoom { point, delta }),
            Event::Input(Input::Zoom {
                point: next_point,
                delta: next_delta,
            }),
        ) if *point == next_point
            && (delta.y.abs() >= delta.x.abs()) == (next_delta.y.abs() >= next_delta.x.abs())
            && delta.x * next_delta.x >= 0.0
            && delta.y * next_delta.y >= 0.0 =>
        {
            delta.x += next_delta.x;
            delta.y += next_delta.y;
            Ok(())
        }
        (
            Event::Input(Input::Magnify { point, factor }),
            Event::Input(Input::Magnify {
                point: next_point,
                factor: next_factor,
            }),
        ) if *point == next_point && (*factor - 1.) * (next_factor - 1.) >= 0. => {
            *factor *= next_factor;
            Ok(())
        }
        (_, next) => Err(next),
    }
}

pub type Sender = actor::Sender<Event>;
pub type Receiver = actor::Receiver<Event>;

pub fn channel_if_enabled(settings: &MissionControlSettings) -> Option<(Sender, Receiver)> {
    settings.enabled.then(actor::channel)
}

pub struct MissionControlActor {
    settings: MissionControlSettings,
    shared: bool,
    rules: Vec<AppWorkspaceRule>,
    rx: Receiver,
    tx: Sender,
    cache: Option<PreviewCache>,
    backgrounds: DesktopBackgrounds,
    reactor: reactor::ReactorHandle,
    config: config::Sender,
    session: Option<OverviewSession>,
    generation: u64,
    refresh_pending: bool,
    mtm: MainThreadMarker,
    input_tx: super::input::Sender,
    stack_line_tx: super::stack_line::Sender,
    overlay_tx: super::overlay::Sender,
}

impl MissionControlActor {
    pub fn new(
        mut settings: MissionControlSettings,
        shared: bool,
        rules: Vec<AppWorkspaceRule>,
        rx: Receiver,
        tx: Sender,
        reactor: reactor::ReactorHandle,
        config: config::Sender,
        mtm: MainThreadMarker,
        input_tx: super::input::Sender,
        stack_line_tx: super::stack_line::Sender,
        overlay_tx: super::overlay::Sender,
    ) -> Self {
        if settings.enabled && settings.window_previews && CGPreflightScreenCaptureAccess() {
            let _ = cgs::compositor::preview::PreviewCompositor::prepare();
        }
        settings.keys = None;
        let mut backgrounds = DesktopBackgrounds::default();
        backgrounds.sync(mtm, &tx);
        Self {
            settings,
            shared,
            rules,
            rx,
            tx,
            cache: None,
            backgrounds,
            reactor,
            config,
            session: None,
            generation: 0,
            refresh_pending: false,
            mtm,
            input_tx,
            stack_line_tx,
            overlay_tx,
        }
    }

    pub async fn run(mut self) {
        let mut pending_event = None;
        loop {
            tokio::select! {
                event = async {
                    if pending_event.is_some() { pending_event.take() } else { self.rx.recv().await }
                } => {
                    let Some((span, mut event)) = event else { break };
                    if matches!(event, Event::RefreshCurrentWorkspace | Event::Input(Input::Scroll { .. } | Input::Zoom { .. } | Input::Magnify { .. } | Input::Move(_) | Input::PointerDrag(_) | Input::Pan(_)))
                        || matches!(&event, Event::Input(input) if input.navigation().is_some())
                    {
                        for _ in 0..32 {
                            let Ok((next_span, next)) = self.rx.try_recv() else { break };
                            // Tab still wraps when directional movement stops at the edges.
                            if self.settings.prevent_wrapping
                                && (matches!(event, Event::Input(Input::Cycle(_)))
                                    || matches!(next, Event::Input(Input::Cycle(_))))
                            {
                                pending_event = Some((next_span, next));
                                break;
                            }
                            if let Err(next) = merge_motion(&mut event, next) {
                                pending_event = Some((next_span, next));
                                break;
                            }
                        }
                    }
                    let _guard = span.enter();
                    objc2::rc::autoreleasepool(|_| self.handle(event));
                    if !self.settings.enabled { break; }
                }
            }
        }
        self.close();
    }

    fn close(&mut self) {
        self.generation += 1;
        self.refresh_pending = false;
        if let Some(mut session) = self.session.take() {
            session.retain_previews(&mut self.cache);
            drop(session);
            cgs::compositor::preview::PreviewCaptureSession::relieve_memory_after_parking(self.mtm);
        }
        self.input_tx
            .send(super::input::Request::SetMissionControlActive(false, Vec::new()));
        self.stack_line_tx.send(super::stack_line::Event::OverviewBounds(Vec::new()));
        self.overlay_tx.send(super::overlay::Event::OverviewBounds(Vec::new()));
    }

    fn open_all(&mut self) {
        if self.session.is_some() || !self.settings.enabled {
            return;
        }
        // Without the permission every window still shows as an icon and title. Asking for
        // it belongs to the preview switch in Settings, not to a gesture.
        let previews = self.settings.window_previews && CGPreflightScreenCaptureAccess();
        if previews {
            let _ = cgs::compositor::preview::PreviewCompositor::prepare();
        }
        self.backgrounds.sync(self.mtm, &self.tx);
        self.session = OverviewSession::new(
            &self.reactor,
            self.mtm,
            &self.settings,
            self.shared,
            &mut self.backgrounds,
        );
        if let Some(session) = &mut self.session {
            session.set_rules(self.rules.clone());
            session.start_previews(previews, self.tx.clone(), self.cache.as_mut());
        }
        self.input_tx.send(super::input::Request::SetMissionControlActive(
            self.session.is_some(),
            self.session.as_ref().map_or_else(Vec::new, OverviewSession::input_bounds),
        ));
        self.stack_line_tx.send(super::stack_line::Event::OverviewBounds(
            self.session.as_ref().map_or_else(Vec::new, OverviewSession::input_bounds),
        ));
        self.overlay_tx.send(super::overlay::Event::OverviewBounds(
            self.session.as_ref().map_or_else(Vec::new, OverviewSession::input_bounds),
        ));
    }

    fn handle(&mut self, event: Event) {
        if !matches!(
            event,
            Event::PumpPreviews
                | Event::Snapshot { .. }
                | Event::Input(Input::Move(_))
                // Rules and their scope can name windows by title.
                | Event::Configure { .. }
                | Event::RuleSaved(_)
        ) {
            tracing::debug!(?event, "Overview event");
        }
        match event {
            Event::Snapshot {
                generation,
                moved,
                displays,
                workspaces,
            } => {
                if generation != self.generation {
                    return;
                }
                self.refresh_pending = false;
                if let Some(session) = &mut self.session {
                    self.backgrounds.sync(self.mtm, &self.tx);
                    session.refresh(&displays, &workspaces, moved, &mut self.backgrounds);
                    self.stack_line_tx
                        .send(super::stack_line::Event::OverviewBounds(session.input_bounds()));
                    self.overlay_tx
                        .send(super::overlay::Event::OverviewBounds(session.input_bounds()));
                    self.input_tx.send(super::input::Request::SetMissionControlActive(
                        !session.is_empty(),
                        session.input_bounds(),
                    ));
                }
                if self.session.as_ref().is_some_and(OverviewSession::is_empty) {
                    self.close();
                }
            }
            Event::PumpPreviews => {
                if let Some(session) = self.session.as_mut() {
                    session.pump_previews();
                    if session.handoff_ready() {
                        // Native layout, stacking and focus have already been
                        // prepared and verified underneath the cover.
                        self.close();
                    }
                }
            }
            Event::DesktopDisplays(screens) => {
                if self.backgrounds.displays_changed(&screens) {
                    if let Some(cache) = &mut self.cache {
                        cache.retain_displays(&screens);
                    }
                    self.backgrounds.sync(self.mtm, &self.tx);
                }
            }
            Event::DesktopBackgroundReady(display, generation) => {
                if let Some(image) = self.backgrounds.ready(display, generation)
                    && let Some(session) = &mut self.session
                {
                    session.set_desktop_background(display, image);
                }
            }
            Event::ActivationTarget(target) => {
                if let Some(session) = &mut self.session {
                    session.activation_target(target);
                }
            }
            Event::FocusOutcome(stamp, focused) => {
                if let Some(session) = &mut self.session
                    && session.focus_outcome(stamp, focused)
                    && session.handoff_ready()
                {
                    self.close();
                }
            }
            Event::DropFinished(window, changed) => {
                tracing::debug!(?window, changed, "Overview drop completed");
                self.request_refresh(Some(window));
            }
            Event::ShowAll => {
                tracing::debug!(
                    open = self.session.is_some(),
                    enabled = self.settings.enabled,
                    previews = self.settings.window_previews,
                    permission = CGPreflightScreenCaptureAccess(),
                    "Overview toggle"
                );
                if self.session.is_some() {
                    if self.session.as_ref().is_some_and(OverviewSession::needs_handoff) {
                        self.session.as_mut().unwrap().toggle();
                    } else {
                        self.close();
                    }
                } else {
                    self.open_all();
                }
            }
            Event::OpenAll => {
                self.open_all();
            }
            Event::Dismiss => self.handle(Event::Input(Input::Dismiss)),
            Event::RefreshCurrentWorkspace => {
                self.request_refresh(None);
            }
            Event::Configure { mut settings, shared, rules } => {
                if let Some(session) = &mut self.session {
                    session.set_rules(rules.clone());
                }
                self.rules = rules;
                settings.keys = None;
                // Saving a rule from the overview must leave it open.
                if settings == self.settings && shared == self.shared {
                    return;
                }
                self.close();
                if !settings.enabled || !settings.window_previews {
                    self.cache = None;
                }
                self.settings = settings;
                self.shared = shared;
            }

            Event::RuleSaved(message) => {
                if let Some(session) = &mut self.session {
                    session.notify(&message);
                }
            }
            Event::Input(input) => {
                let action = self.session.as_mut().and_then(|session| session.input(input));
                if let Some(intent) = self.session.as_mut().and_then(OverviewSession::take_drop) {
                    let window = intent.window;
                    let (reply, rx) = std::sync::mpsc::sync_channel(1);
                    self.reactor.send(reactor::Event::OverviewDrop { intent, reply });
                    let tx = self.tx.clone();
                    // Reactor application remains asynchronous; never wait on the input owner.
                    std::thread::spawn(move || {
                        let changed = rx.recv().unwrap_or(false);
                        tx.send(Event::DropFinished(window, changed));
                    });
                }
                match self.session.as_mut().and_then(OverviewSession::take_choice) {
                    Some(WindowChoice::Once { window, floating, frame }) => {
                        self.reactor.send(reactor::Event::OverviewFloat {
                            window,
                            floating: Some(floating),
                            frame,
                        });
                    }
                    Some(WindowChoice::Always(choice)) => self.save(*choice),
                    None => {}
                }
                if matches!(action, Some(OverviewAction::Dismiss)) {
                    self.close();
                } else if let Some(OverviewAction::Activate { display, workspace, selection }) =
                    action
                {
                    let transition =
                        self.session.as_ref().and_then(OverviewSession::activation_stamp);
                    self.reactor.send(reactor::Event::OverviewSelectWorkspace {
                        display,
                        workspace,
                        window: selection.window,
                        transition,
                    });
                    if transition.is_none() {
                        self.close();
                    }
                }
            }
        }
    }

    fn save(&self, choice: RuleChoice) {
        let (config, reactor, tx) = (self.config.clone(), self.reactor.sender(), self.tx.clone());
        std::thread::spawn(move || {
            let message = match save_rule(&config, &choice) {
                Ok(decides) => {
                    if decides {
                        // The window follows its new rule, whatever was chosen for it before.
                        reactor.send(reactor::Event::OverviewFloat {
                            window: choice.window,
                            floating: None,
                            frame: objc2_core_foundation::CGRect::ZERO,
                        });
                    }
                    let verb = if choice.floating { "float" } else { "tile" };
                    format!("Saved to always {verb}. {}.", choice.covers)
                }
                Err(error) => format!("Nothing was saved. {error}"),
            };
            tx.send(Event::RuleSaved(message));
        });
    }

    fn request_refresh(&mut self, moved: Option<super::app::WindowId>) {
        if self.session.is_some() && (!self.refresh_pending || moved.is_some()) {
            self.refresh_pending = true;
            self.reactor
                .overview_snapshot(self.shared, self.generation, moved, self.tx.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_settings_do_not_create_a_channel() {
        assert!(channel_if_enabled(&MissionControlSettings::default()).is_none());
        assert!(!MissionControlSettings::default().window_previews);
        let settings: MissionControlSettings =
            toml::from_str("enabled = true\nwindow_previews = false").unwrap();
        assert!(channel_if_enabled(&settings).is_some());
        assert!(!settings.window_previews);
    }

    #[test]
    fn a_rule_saved_from_the_overview_changes_nothing_else_in_the_config() {
        use crate::actor::config::{ConfigActor, Event as ConfigEvent};
        use crate::common::config::Config;
        use crate::model::app_rule_offer::{RuleFacts, RuleScope};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        let text = "# mine\n[settings]\nanimate = false # quiet\n[keys]\n\
                    [virtual_workspaces]\napp_rules = [\n  # mail\n  \
                    { app_id = \"com.example.mail\", workspace = 2 },\n]\n";
        std::fs::write(&path, text).unwrap();
        let (reactor_tx, _updates) = actor::channel();
        let (events, _changes) = actor::channel();
        let config =
            ConfigActor::spawn_with_path(Config::default(), reactor_tx, events, path.clone());
        let choice = |floating| RuleChoice {
            window: crate::actor::app::WindowId::new(1, 1),
            facts: RuleFacts {
                app_id: "com.example.Editor".into(),
                app_name: "Editor".into(),
                title: "Settings".into(),
                ax_role: None,
                ax_subrole: None,
                window_tags: None,
                opened_size: objc2_core_foundation::CGSize::new(500., 400.),
                has_fixed_size: false,
            },
            scope: RuleScope::Similar,
            floating,
            covers: "Editor: windows titled “Settings”".into(),
        };
        let rules = || {
            let (response, rx) = std::sync::mpsc::sync_channel(1);
            config.send(ConfigEvent::QuerySource(response));
            rx.recv().unwrap().unwrap().source.virtual_workspaces.app_rules
        };
        for floating in [true, true, false] {
            assert_eq!(save_rule(&config, &choice(floating)), Ok(true));
            let saved = std::fs::read_to_string(&path).unwrap();
            for kept in [
                "# mine",
                "animate = false # quiet",
                "# mail",
                "workspace = 2",
            ] {
                assert!(saved.contains(kept), "{saved}");
            }
            assert_eq!(rules().len(), 2, "{saved}");
            assert_eq!(rules()[1].floating, Some(floating));
        }

        // The menu showed another scope than the rule would have now.
        let mut other = choice(true);
        other.covers = "Editor: all windows".into();
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(save_rule(&config, &other).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

        // Someone else edited the file: it stays, and the next try adds to it.
        let edited = before.replace("# mine", "# mine too");
        std::fs::write(&path, &edited).unwrap();
        assert!(save_rule(&config, &choice(true)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
        assert_eq!(save_rule(&config, &choice(true)), Ok(true));
        assert!(std::fs::read_to_string(&path).unwrap().contains("# mine too"));

        // The file cannot be written: nothing changes, and it works again afterwards.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(save_rule(&config, &choice(false)).is_err());
        assert_eq!(rules()[1].floating, Some(true));
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(save_rule(&config, &choice(false)), Ok(true));
        assert_eq!(rules()[1].floating, Some(false));
    }

    #[test]
    fn queued_scroll_preserves_distance_and_input_boundaries() {
        let mut refresh = Event::RefreshCurrentWorkspace;
        assert!(merge_motion(&mut refresh, Event::RefreshCurrentWorkspace).is_ok());
        assert!(merge_motion(&mut refresh, Event::Dismiss).is_err());
        let mut navigation = Event::Input(Input::Right);
        assert!(merge_motion(&mut navigation, Event::Input(Input::Right)).is_ok());
        assert!(merge_motion(&mut navigation, Event::Input(Input::Cycle(true))).is_ok());
        assert!(matches!(navigation, Event::Input(Input::WindowSteps(3))));
        assert!(merge_motion(&mut navigation, Event::Input(Input::Left)).is_err());
        assert!(merge_motion(&mut navigation, Event::Input(Input::Activate)).is_err());
        assert!(merge_motion(&mut navigation, Event::Input(Input::Down)).is_err());
        let mut workspace = Event::Input(Input::Up);
        assert!(merge_motion(&mut workspace, Event::Input(Input::Up)).is_ok());
        assert!(matches!(workspace, Event::Input(Input::WorkspaceSteps(-2))));

        let pivot = CGPoint::new(120., 90.);
        let mut pinch = Event::Input(Input::Magnify { point: pivot, factor: 1.1 });
        assert!(
            merge_motion(
                &mut pinch,
                Event::Input(Input::Magnify { point: pivot, factor: 1.2 })
            )
            .is_ok()
        );
        assert!(
            matches!(pinch, Event::Input(Input::Magnify { factor, .. }) if (factor - 1.32).abs() < 1e-12)
        );
        assert!(
            merge_motion(
                &mut pinch,
                Event::Input(Input::Magnify { point: pivot, factor: 0.9 })
            )
            .is_err()
        );

        let point = CGPoint::new(40.0, 50.0);
        let scroll = |y| {
            Event::Input(Input::Scroll {
                point,
                delta: CGPoint::new(0.0, y),
            })
        };
        let mut event = scroll(-2.5);
        assert!(merge_motion(&mut event, scroll(-1.25)).is_ok());
        assert!(matches!(&event, Event::Input(Input::Scroll { delta, .. }) if delta.y == -3.75));
        assert!(merge_motion(&mut event, scroll(1.0)).is_err());
        assert!(merge_motion(&mut event, Event::Input(Input::PointerUp(point))).is_err());
        assert!(merge_motion(&mut event, Event::Dismiss).is_err());
        assert!(
            merge_motion(
                &mut event,
                Event::Input(Input::Scroll {
                    point: CGPoint::new(500.0, 50.0),
                    delta: CGPoint::new(0.0, -1.0)
                })
            )
            .is_err()
        );
    }

    #[test]
    fn existing_keycodes_route_to_semantic_input() {
        assert!(matches!(
            Input::from_keycode(53, CGEventFlags::empty()),
            Some(Input::Dismiss)
        ));
        assert!(matches!(
            Input::from_keycode(36, CGEventFlags::empty()),
            Some(Input::Activate)
        ));
        assert!(matches!(
            Input::from_keycode(48, CGEventFlags::empty()),
            Some(Input::Cycle(true))
        ));
        assert!(matches!(
            Input::from_keycode(48, CGEventFlags::MaskShift),
            Some(Input::Cycle(false))
        ));
        for code in [123, 124, 125, 126] {
            assert!(Input::from_keycode(code, CGEventFlags::empty()).is_some());
            assert!(Input::from_keycode(code, CGEventFlags::MaskControl).is_none());
            assert!(Input::from_keycode(code, CGEventFlags::MaskShift).is_none());
        }
        assert!(Input::from_keycode(0, CGEventFlags::empty()).is_none());
    }
}
