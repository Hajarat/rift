// Modified in the Hajarat/rift fork, December 2026: new file.
//! Merges the desktops of the last screen into one after another screen is unplugged.
//!
//! Unplugging a screen moves its desktops onto a remaining one, beside the desktop already
//! there. Workspaces belong to a desktop, so windows then seem to vanish whenever an app on the
//! other desktop opens. macOS has no call that closes a desktop: this opens Mission Control and
//! runs the close action of the buttons in its row of desktops. macOS moves the windows of a
//! closed desktop to one that stays.
//!
//! Every accessibility call here can take as long as the other process likes, so the actor has a
//! thread of its own. One step runs at a time with the queue read in between, so a screen that
//! is plugged back in stops the next close.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::CGPoint;
use objc2_foundation::{NSProcessInfo, NSString};
use tracing::{info, warn};

use super::spaces::ForwardedSpaceState;
use crate::sys::app::NSRunningApplicationExt;
use crate::sys::axuielement::AXUIElement;
use crate::sys::screen::{self, SpaceId};
use crate::sys::window_server;

/// The first macOS on which closing desktops this way is confirmed to work. Below it the merge
/// does nothing and Settings hides its switch.
const CONFIRMED_SINCE_MACOS: isize = 27;

/// Screens can come and go several times while a dock connects.
const SCREENS_SETTLE: Duration = Duration::from_secs(4);
const UNLOCK_SETTLE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(200);
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// The row is there before its buttons have finished arriving.
const ROW_SETTLE: Duration = Duration::from_millis(400);
/// Lets the last close finish before Mission Control goes away.
const CLOSE_SETTLE: Duration = Duration::from_millis(800);
const CHECK_AFTER: Duration = Duration::from_secs(2);
const MAX_PASSES: u8 = 3;

/// The processes that own Mission Control's row of desktops: macOS 27, then macOS 26.
const ROW_OWNERS: [&str; 2] = ["com.apple.WindowManager", "com.apple.dock"];
const ROW_IDENTIFIER: &str = "mc.spaces.list";
const ROW_MAX_DEPTH: usize = 8;

/// Whether the merge runs on this macOS.
pub fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        NSProcessInfo::processInfo().operatingSystemVersion().majorVersion >= CONFIRMED_SINCE_MACOS
    })
}

/// Says once that this macOS doesn't merge desktops, when a config file asks for it.
pub fn note_unsupported(config: &str) {
    static NOTED: Once = Once::new();
    if !supported() && asks_to_merge(config) {
        NOTED.call_once(|| {
            info!(
                "merge_desktops_on_unplug is on, but merging desktops needs macOS \
                 {CONFIRMED_SINCE_MACOS}; nothing happens on this Mac"
            );
        });
    }
}

fn asks_to_merge(config: &str) -> bool {
    config.parse::<toml_edit::DocumentMut>().is_ok_and(|document| {
        (document.get("settings"))
            .and_then(|settings| settings.get("merge_desktops_on_unplug"))
            .and_then(|value| value.as_bool())
            == Some(true)
    })
}

#[derive(Debug)]
pub enum Event {
    /// The screens of a snapshot the spaces actor accepted.
    Screens(Vec<Screen>),
    /// Whether the session is locked or the Mac asleep.
    Held(bool),
    Enabled(bool),
}

pub type Sender = mpsc::Sender<Event>;
pub type Receiver = mpsc::Receiver<Event>;

#[derive(Debug, Clone)]
pub struct Screen {
    uuid: String,
    origin: CGPoint,
    /// The user desktop on show. None behind a full-screen app.
    shown: Option<SpaceId>,
    /// Its user desktops, in no particular order.
    desktops: Vec<SpaceId>,
}

impl Screen {
    pub fn all(state: &ForwardedSpaceState) -> Vec<Self> {
        let screens = state.screens.iter().map(|screen| Self {
            uuid: screen.display_uuid.clone(),
            origin: screen.frame.origin,
            shown: screen.space,
            desktops: state
                .display_space_ids
                .get(&screen.display_uuid)
                .cloned()
                .unwrap_or_default(),
        });
        screens.collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    User,
    FullScreen,
}

/// What the merge reads from macOS and asks of it.
trait Mac {
    type Button;

    /// The UUIDs of the screens connected right now.
    fn screens(&mut self) -> Vec<String>;
    fn separate_spaces(&mut self) -> bool;
    /// A screen's desktops and full-screen apps, in Mission Control's order.
    fn spaces(&mut self, screen: &str) -> Vec<(SpaceId, Kind)>;
    fn shown(&mut self, screen: &str) -> Option<SpaceId>;
    /// The buttons in Mission Control's row of desktops, or None when it isn't found.
    fn row(&mut self) -> Option<Vec<Self::Button>>;
    /// Opens Mission Control, or closes it when it is open.
    fn toggle(&mut self);
    /// Whether the Mission Control this opened is still on screen, also when its row isn't found.
    fn still_open(&mut self) -> bool;
    /// Closes a button's desktop. False when macOS refuses.
    fn close(&mut self, button: &Self::Button) -> bool;
}

enum Step<B> {
    /// Check the condition, then open Mission Control.
    Start,
    Opening {
        until: Instant,
    },
    Settled,
    /// The desktops still to close, the next one last.
    Closing(Vec<(SpaceId, B)>),
}

struct Job<B> {
    screen: String,
    /// The screens that went away, in physical order, as they last were.
    removed: Vec<Screen>,
    passes: u8,
    refused: bool,
    step: Step<B>,
    /// When the step runs. None while the session is held.
    at: Option<Instant>,
}

/// Mission Control on its way out, after a pass or a cancelled one.
struct Leaving {
    /// It was asked to open, and can still appear until then.
    appears_by: Instant,
    asked: Option<Instant>,
    at: Instant,
}

struct Merger<M: Mac> {
    mac: M,
    supported: bool,
    enabled: bool,
    held: bool,
    screens: Vec<Screen>,
    job: Option<Job<M::Button>>,
    leaving: Option<Leaving>,
}

impl<M: Mac> Merger<M> {
    fn new(mac: M, supported: bool, enabled: bool) -> Self {
        Self {
            mac,
            supported,
            enabled,
            held: false,
            screens: Vec::new(),
            job: None,
            leaving: None,
        }
    }

    /// When `tick` has something to do.
    fn next(&self) -> Option<Instant> {
        let job = self.job.as_ref().and_then(|job| job.at);
        let leaving = self.leaving.as_ref().map(|leaving| leaving.at);
        job.into_iter().chain(leaving).min()
    }

    fn handle(&mut self, event: Event, now: Instant) {
        match event {
            Event::Enabled(enabled) => self.enabled = enabled,
            Event::Screens(screens) => self.screens_accepted(screens, now),
            Event::Held(true) => {
                self.held = true;
                match &mut self.job {
                    // Unplugging and closing the lid go together: nothing has opened yet, so the
                    // merge waits until the user is back.
                    Some(job) if job.passes == 0 => job.at = None,
                    _ => self.cancel("the session was locked or the Mac went to sleep", now),
                }
            }
            Event::Held(false) => {
                self.held = false;
                if let Some(job) = self.job.as_mut().filter(|job| job.at.is_none()) {
                    job.at = Some(now + UNLOCK_SETTLE);
                }
            }
        }
    }

    fn screens_accepted(&mut self, screens: Vec<Screen>, now: Instant) {
        if screens.is_empty() {
            return;
        }
        let before = std::mem::replace(&mut self.screens, screens);
        let lists = |screens: &[Screen], uuid: &str| screens.iter().any(|s| s.uuid == uuid);
        let same = before.len() == self.screens.len()
            && before.iter().all(|screen| lists(&self.screens, &screen.uuid));
        // The first snapshot is the app's start, not a change.
        if before.is_empty() || same {
            return;
        }
        self.cancel("the screens changed", now);
        let [screen] = self.screens.as_slice() else {
            return;
        };
        let mut removed: Vec<_> =
            before.into_iter().filter(|old| old.uuid != screen.uuid).collect();
        removed.sort_by(|a, b| {
            (a.origin.x.total_cmp(&b.origin.x)).then(a.origin.y.total_cmp(&b.origin.y))
        });
        self.job = Some(Job {
            screen: screen.uuid.clone(),
            removed,
            passes: 0,
            refused: false,
            step: Step::Start,
            at: (!self.held).then(|| now + SCREENS_SETTLE),
        });
    }

    /// Closes nothing more, and leaves what is already closed.
    fn cancel(&mut self, reason: &str, now: Instant) {
        let Some(job) = self.job.take() else { return };
        if job.passes > 0 {
            info!(reason, "Merging desktops stopped");
        }
        match job.step {
            Step::Start => {}
            Step::Opening { until } => self.leave(until, now),
            Step::Settled | Step::Closing(_) => self.leave(now, now),
        }
    }

    fn leave(&mut self, appears_by: Instant, at: Instant) {
        self.leaving = Some(Leaving { appears_by, asked: None, at });
    }

    fn tick(&mut self, now: Instant) {
        if self.leaving.as_ref().is_some_and(|leaving| leaving.at <= now) {
            self.step_leaving(now);
        }
        if let Some(job) = self.job.take_if(|job| job.at.is_some_and(|at| at <= now)) {
            self.job = self.step(job, now);
        }
    }

    fn step_leaving(&mut self, now: Instant) {
        let open = self.mac.still_open();
        let Some(leaving) = &mut self.leaving else { return };
        leaving.at = now + POLL;
        match leaving.asked {
            None if open => {
                self.mac.toggle();
                leaving.asked = Some(now);
            }
            // The user closed it, or it never came.
            None if now >= leaving.appears_by => self.leaving = None,
            None => {}
            Some(asked) if open && now < asked + CHECK_AFTER => {}
            Some(_) => {
                if open {
                    warn!("Mission Control is still open after merging desktops");
                }
                self.leaving = None;
            }
        }
    }

    /// Runs the step of `job` that is due. None when the job is over.
    fn step(&mut self, mut job: Job<M::Button>, now: Instant) -> Option<Job<M::Button>> {
        if !matches!(job.step, Step::Start) && self.mac.screens() != [job.screen.as_str()] {
            self.job = Some(job);
            self.cancel("a screen was connected", now);
            return None;
        }
        match std::mem::replace(&mut job.step, Step::Start) {
            Step::Start => self.start(job, now),
            Step::Opening { until } => {
                if self.mac.row().is_some() {
                    job.step = Step::Settled;
                    job.at = Some(now + ROW_SETTLE);
                } else if now < until {
                    job.step = Step::Opening { until };
                    job.at = Some(now + POLL);
                } else {
                    warn!(
                        pass = job.passes,
                        "Mission Control or its row of desktops not found"
                    );
                    self.end_pass(&mut job, Duration::ZERO, now);
                }
                Some(job)
            }
            Step::Settled => {
                self.read_row(&mut job, now);
                Some(job)
            }
            Step::Closing(mut desktops) => {
                let Some((desktop, button)) = desktops.pop() else {
                    self.end_pass(&mut job, CLOSE_SETTLE, now);
                    return Some(job);
                };
                let closed = self.mac.close(&button);
                info!(desktop = desktop.get(), closed, "Closing a desktop");
                job.refused |= !closed;
                job.step = Step::Closing(desktops);
                job.at = Some(now);
                Some(job)
            }
        }
    }

    fn start(&mut self, mut job: Job<M::Button>, now: Instant) -> Option<Job<M::Button>> {
        if self.leaving.is_some() {
            job.at = Some(now + POLL);
            return Some(job);
        }
        // Turning the setting off lets a merge under way finish.
        if !self.supported
            || (job.passes == 0 && !self.enabled)
            || self.mac.screens() != [job.screen.as_str()]
            || !self.mac.separate_spaces()
        {
            return None;
        }
        let spaces = self.mac.spaces(&job.screen);
        if user_desktops(&spaces).nth(1).is_none() {
            if job.passes > 0 {
                info!(passes = job.passes, "Merged the desktops into one");
            }
            return None;
        }
        if job.passes == MAX_PASSES {
            warn!(
                passes = job.passes,
                "Gave up merging desktops until the screens change again"
            );
            return None;
        }
        if self.mac.row().is_some() {
            // The user is in Mission Control. Start over once they leave it.
            job.at = Some(now + POLL);
            return Some(job);
        }
        if self.desktop_to_keep(&job, &spaces).is_none() {
            warn!("macOS refused to close a desktop, and a full-screen app is on show");
            return None;
        }
        job.passes += 1;
        self.mac.toggle();
        job.step = Step::Opening { until: now + OPEN_TIMEOUT };
        job.at = Some(now + POLL);
        Some(job)
    }

    /// Reads the buttons and the desktops they stand for together, just before the first close.
    fn read_row(&mut self, job: &mut Job<M::Button>, now: Instant) {
        let buttons = self.mac.row().unwrap_or_default();
        let spaces = self.mac.spaces(&job.screen);
        if buttons.len() != spaces.len() {
            warn!(
                buttons = buttons.len(),
                desktops = spaces.len(),
                "Mission Control's row does not match the desktops; closing none"
            );
            return self.end_pass(job, Duration::ZERO, now);
        }
        let Some(keep) = self.desktop_to_keep(job, &spaces) else {
            return self.end_pass(job, Duration::ZERO, now);
        };
        info!(keep = keep.get(), desktops = spaces.len(), "Merging desktops");
        // Closing from the last to the first keeps the earlier positions valid.
        job.step = Step::Closing(
            (spaces.into_iter().zip(buttons))
                .filter(|((space, kind), _)| *kind == Kind::User && *space != keep)
                .map(|((space, _), button)| (space, button))
                .collect(),
        );
        job.at = Some(now);
    }

    /// Closes Mission Control after `delay`, then checks the result.
    fn end_pass(&mut self, job: &mut Job<M::Button>, delay: Duration, now: Instant) {
        self.leave(now, now + delay);
        job.step = Step::Start;
        job.at = Some(now + delay + CHECK_AFTER);
    }

    fn desktop_to_keep(
        &mut self,
        job: &Job<M::Button>,
        spaces: &[(SpaceId, Kind)],
    ) -> Option<SpaceId> {
        let exists = |space: &SpaceId| user_desktops(spaces).any(|desktop| desktop == *space);
        let shown = self.mac.shown(&job.screen).filter(exists);
        // macOS refuses to close some desktops while they are on show.
        if job.refused {
            return shown;
        }
        // The removed screen's desktop stays, so that its windows can go back with it.
        let removed = job.removed.iter().find_map(|screen| {
            screen
                .shown
                .filter(exists)
                .or_else(|| user_desktops(spaces).find(|desktop| screen.desktops.contains(desktop)))
        });
        removed.or(shown).or_else(|| user_desktops(spaces).next())
    }
}

fn user_desktops(spaces: &[(SpaceId, Kind)]) -> impl Iterator<Item = SpaceId> + '_ {
    spaces.iter().filter(|(_, kind)| *kind == Kind::User).map(|(space, _)| *space)
}

/// An accessibility element, as far as finding the row needs one.
trait Element: Sized {
    fn has_identifier(&self, identifier: &str) -> bool;
    fn children(&self) -> Vec<Self>;
}

impl Element for AXUIElement {
    fn has_identifier(&self, identifier: &str) -> bool {
        self.identifier().is_ok_and(|found| found == identifier)
    }

    fn children(&self) -> Vec<Self> { AXUIElement::children(self).unwrap_or_default() }
}

/// The row of desktops, from the first owner that has it.
fn find_row<E: Element>(owners: impl IntoIterator<Item = E>) -> Option<E> {
    fn search<E: Element>(element: E, depth: usize) -> Option<E> {
        if element.has_identifier(ROW_IDENTIFIER) {
            return Some(element);
        }
        if depth == ROW_MAX_DEPTH {
            return None;
        }
        element.children().into_iter().find_map(|child| search(child, depth + 1))
    }
    owners.into_iter().find_map(|owner| search(owner, 0))
}

#[derive(Default)]
struct ThisMac {
    /// Whether something that looks like Mission Control was there before it was opened.
    overlay_before: bool,
}

impl Mac for ThisMac {
    type Button = AXUIElement;

    fn screens(&mut self) -> Vec<String> { screen::active_display_uuids() }

    fn separate_spaces(&mut self) -> bool { screen::displays_have_separate_spaces() }

    fn spaces(&mut self, screen: &str) -> Vec<(SpaceId, Kind)> {
        let spaces = screen::managed_display_space_ids().remove(screen).unwrap_or_default();
        spaces
            .into_iter()
            .filter_map(|space| {
                if window_server::space_is_user(space.get()) {
                    Some((space, Kind::User))
                } else {
                    window_server::space_is_fullscreen(space.get())
                        .then_some((space, Kind::FullScreen))
                }
            })
            .collect()
    }

    fn shown(&mut self, screen: &str) -> Option<SpaceId> {
        screen::current_space_for_display_uuid(screen)
    }

    fn row(&mut self) -> Option<Vec<AXUIElement>> {
        let owners = ROW_OWNERS.into_iter().flat_map(|owner| {
            let owner = NSString::from_str(owner);
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&owner)
                .to_vec()
                .into_iter()
                .map(|app| AXUIElement::application(app.pid()))
        });
        find_row(owners)?.children().ok()
    }

    fn toggle(&mut self) {
        self.overlay_before = window_server::mission_control_dock_overlay_visible();
        crate::sys::space_switch::toggle_mission_control();
    }

    fn still_open(&mut self) -> bool {
        self.row().is_some()
            || (!self.overlay_before && window_server::mission_control_dock_overlay_visible())
    }

    fn close(&mut self, button: &AXUIElement) -> bool {
        button
            .perform_action("AXRemoveDesktop")
            .inspect_err(|error| warn!(%error, "macOS refused to close a desktop"))
            .is_ok()
    }
}

/// Runs on a thread of its own until every sender is gone.
pub fn run(events: Receiver, enabled: bool) {
    let mut merger = Merger::new(ThisMac::default(), supported(), enabled);
    loop {
        // An event that is already queued comes before a step that is due.
        let event = match merger.next() {
            Some(at) => events.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => events.recv().map_err(RecvTimeoutError::from),
        };
        let now = Instant::now();
        match event {
            Ok(event) => autoreleasepool(|_| merger.handle(event, now)),
            Err(RecvTimeoutError::Timeout) => autoreleasepool(|_| merger.tick(now)),
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests;
