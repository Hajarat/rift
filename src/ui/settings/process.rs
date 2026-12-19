// Modified in the Hajarat/rift fork, December 2026: opens at a requested page; live status on the page on screen; the upstream
// update check is removed.
//! `rift --settings`: the Settings window in a short-lived child process.
//!
//! The daemon owns window management and configuration; this process owns only the native UI
//! and reaches the daemon over its Mach service. Closing the window exits the process, which
//! returns every Settings allocation to the system.
use std::collections::VecDeque;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use block2::RcBlock;
use cgs::Ui;
use cgs::window::Alert;
use dispatchr::time::Time;
use objc2::MainThreadMarker;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDidBecomeActiveNotification,
    NSApplicationDidChangeScreenParametersNotification,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSProcessInfo, NSString};
use rift_client::{
    ApplicationData, ClientError, DisplayData, RiftEvent, RiftMachClient, RiftRequest,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::{Action, Finish, LivePage, Request, Settings};
use crate::actor::config::{SourceEdit, SourceSnapshot};
use crate::common::config::ConfigSource;
use crate::sys::dispatch::DispatchExt;
use crate::sys::executor::Executor;
use crate::sys::screen::{ScreenId, ScreenInfo, SpaceId};
use crate::sys::timer::Timer;

type Runtime = (Vec<ScreenInfo>, Vec<ApplicationData>);

/// Daemon requests, answered in order by the IPC worker.
enum Job {
    Source,
    Reload,
    Apply(u64, Arc<ConfigSource>, SourceEdit),
    Runtime,
}

/// Results delivered to the main thread.
enum Message {
    Source(Result<Snapshot, String>),
    /// Candidate preparation failed locally; the acknowledged source is still valid.
    InvalidEdit(String),
    /// `None` when the daemon could not answer this time.
    Runtime(Option<Runtime>),
    ConfigChanged(u64),
    RefreshSettings,
    RefreshRuntime,
    Installed(Vec<(String, String)>),
    Closed,
    /// The daemon is gone.
    Lost(String),
}

/// Shared only within Settings; the wire format remains SourceSnapshot.
struct Snapshot {
    revision: u64,
    source: Arc<ConfigSource>,
}
impl From<SourceSnapshot> for Snapshot {
    fn from(snapshot: SourceSnapshot) -> Self {
        Self {
            revision: snapshot.revision,
            source: Arc::new(snapshot.source),
        }
    }
}

struct PendingEdit {
    control: Option<Rc<()>>,
    edit: Option<SourceEdit>,
    finishes: Vec<Finish>,
}
impl PendingEdit {
    fn into_finish(self) -> Finish {
        Box::new(move |result| {
            for finish in self.finishes {
                finish(result.clone());
            }
        })
    }
}

/// Only adjacent absolute assignments from the same native control supersede each other.
/// A different control, reload, or transaction is an ordering barrier.
fn enqueue(
    edits: &mut VecDeque<PendingEdit>,
    control: Option<Rc<()>>,
    edit: Option<SourceEdit>,
    finish: Finish,
) {
    if let Some(control) = &control
        && let Some(last) = edits.back_mut()
        && last.control.as_ref().is_some_and(|last| Rc::ptr_eq(last, control))
    {
        last.edit = edit;
        last.finishes.push(finish);
        return;
    }
    edits.push_back(PendingEdit {
        control,
        edit,
        finishes: vec![finish],
    });
}

/// `page` names the sidebar page to show first, such as "licenses".
pub fn run(config_path: PathBuf, page: Option<String>) -> ! {
    let startup = super::timing::start();
    let (messages, inbox) = unbounded_channel();
    // The daemon launches Settings; once it exits, nothing can save the configuration.
    let lost = messages.clone();
    let daemon = std::os::unix::process::parent_id();
    let _daemon_exit = crate::sys::dispatch::on_proc_exit(daemon as i32, move || {
        let _ = lost.send(Message::Lost("Rift quit.".into()));
    });
    if std::os::unix::process::parent_id() != daemon {
        let _ = messages.send(Message::Lost("Rift quit.".into()));
    }
    let (jobs, queue) = mpsc::channel();
    let worker = messages.clone();
    std::thread::Builder::new()
        .name("settings-ipc".into())
        .spawn(move || serve(queue, worker))
        .expect("spawn Settings IPC worker");

    // Keep the same executable and signing identity, but distinguish the Settings child
    // in OS process listings. Foundation's processName alone does not rename it in the kernel.
    NSProcessInfo::processInfo().setProcessName(&NSString::from_str("rift-settings"));
    let name = c"rift-settings";
    // SAFETY: both strings are valid for this call; only the current process is renamed.
    let result = unsafe {
        nix::libc::sysctlbyname(
            c"kern.procname".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_ptr().cast_mut().cast(),
            name.to_bytes().len(),
        )
    };
    if result != 0 {
        tracing::warn!(error = %std::io::Error::last_os_error(), "Could not name the Settings process");
    }
    let mtm = MainThreadMarker::new().expect("Settings runs on the main thread");
    crate::sys::hotkey::refresh_virtual_keymap(mtm);
    let appkit = super::timing::start();
    let app = NSApplication::sharedApplication(mtm);
    super::timing::finish(appkit, "NSApplication::sharedApplication");
    let policy = super::timing::start();
    // Settings uses a normal application menu and Dock presence while open.
    // Avoid registering as Accessory only to switch at presentation.
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    super::timing::finish(policy, "initial activation policy");
    let launch = super::timing::start();
    app.finishLaunching();
    super::timing::finish(launch, "finishLaunching");
    Executor::run_main(mtm, open(mtm, config_path, page, startup, jobs, messages, inbox));
    std::process::exit(0)
}

async fn open(
    mtm: MainThreadMarker,
    config_path: PathBuf,
    page: Option<String>,
    startup: Option<super::timing::Start>,
    jobs: mpsc::Sender<Job>,
    messages: UnboundedSender<Message>,
    mut inbox: UnboundedReceiver<Message>,
) {
    let snapshot_wait = super::timing::start();
    let (mut snapshot, mut announced) = (None, 0);
    while snapshot.is_none() {
        match inbox.recv().await {
            Some(Message::Source(Ok(source))) => snapshot = Some(source),
            Some(Message::Source(Err(error)) | Message::Lost(error)) => {
                fail(&error);
                return std::future::pending().await;
            }
            Some(Message::ConfigChanged(revision)) => announced = announced.max(revision),
            _ => {}
        }
    }
    super::timing::finish(snapshot_wait, "snapshot wait after AppKit");
    let Snapshot { revision, source } = snapshot.unwrap();
    let (requests, pending) = unbounded_channel();
    let closed = messages.clone();
    let construction = super::timing::start();
    let settings = Settings::new(
        Ui::new(mtm),
        source.clone(),
        config_path,
        Vec::new(),
        Vec::new(),
        requests,
        move || {
            // Keep the previous close behavior while submitted edits drain:
            // the window and Dock presence disappear before the process exits.
            NSApplication::sharedApplication(mtm)
                .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            let _ = closed.send(Message::Closed);
        },
    );
    settings.set_shortcut_capture(move |recording| {
        if recording && !NSApplication::sharedApplication(mtm).isActive() {
            return Err("Activate Settings before recording a shortcut".into());
        }
        RiftMachClient::connect()
            .and_then(|client| client.set_shortcut_recording(std::process::id() as i32, recording))
            .map_err(|error| {
                format!("Cannot safely record keys while Rift is unavailable: {error}")
            })
    });
    super::timing::finish(construction, "Settings::new");
    if let Some(page) = page {
        settings.open_page(&page);
    }
    if let Some(startup) = startup {
        let updated = std::cell::Cell::new(false);
        let update = RcBlock::new(move |note: NonNull<NSNotification>| {
            // Activation can update an invisible window. Only count an update after ordering.
            let visible = unsafe { note.as_ref() }
                .object()
                .and_then(|object| object.downcast::<objc2_app_kit::NSWindow>().ok())
                .is_some_and(|window| window.isVisible());
            if visible && !updated.replace(true) {
                super::timing::finish_from_parent(
                    "first visible native window update (render proxy)",
                );
                super::timing::finish(
                    Some(startup),
                    "first visible native window update (render proxy)",
                );
            }
        });
        let _ = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(objc2_app_kit::NSWindowDidUpdateNotification),
                Some(settings.window.ns_window()),
                None,
                &update,
            )
        };
    }
    for (name, activation) in unsafe {
        [
            (NSApplicationDidBecomeActiveNotification, true),
            (NSApplicationDidChangeScreenParametersNotification, false),
        ]
    } {
        let messages = messages.clone();
        let initial_activation =
            std::cell::Cell::new(activation && !NSApplication::sharedApplication(mtm).isActive());
        let refresh = RcBlock::new(move |_: NonNull<NSNotification>| {
            // The first activation only presents the snapshot just obtained. Later activations
            // recover missed broadcasts; screen changes only invalidate runtime data.
            if initial_activation.replace(false) {
                return;
            }
            let _ = messages.send(if activation {
                Message::RefreshSettings
            } else {
                Message::RefreshRuntime
            });
        });
        let _ = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                None,
                &refresh,
            )
        };
    }
    settings.show();
    super::timing::finish(startup, "child entry to presented");
    let mut session = Session {
        live: settings.router.live.clone(),
        settings: Some(settings),
        jobs,
        messages,
        source,
        revision,
        announced,
        edits: VecDeque::new(),
        in_flight: None,
        refresh: false,
        stalled: None,
        runtime: (false, false),
        scan: None,
    };
    session.pump();
    session.refresh_runtime();
    match session.run(pending, inbox, Timer::sleep).await {
        Ok(()) => std::process::exit(0),
        Err(_) if session.settings.is_none() => std::process::exit(1),
        Err(error) => {
            fail(&error);
            std::future::pending().await
        }
    }
}

/// Reports `error`, then exits. The alert runs from the main queue rather than inside the
/// executor's poll, whose run-loop source would otherwise re-enter during the modal loop.
/// Callers stop handling messages until then.
fn fail(error: &str) {
    tracing::error!(%error, "Settings cannot reach Rift");
    dispatchr::queue::main().after_f_s(Time::NOW, error.to_owned(), |error| {
        let ui = Ui::new(MainThreadMarker::new().expect("main queue"));
        Alert::new(&ui, "Rift Settings can’t reach Rift", &error)
            .button("OK")
            .run_modal();
        std::process::exit(1)
    });
}

struct Session {
    settings: Option<Settings>,
    live: Rc<LivePage>,
    jobs: mpsc::Sender<Job>,
    messages: UnboundedSender<Message>,
    /// The daemon's last acknowledged source; queued edits apply to it in order.
    source: Arc<ConfigSource>,
    revision: u64,
    /// The newest revision the daemon announced.
    announced: u64,
    /// Edits waiting for the one in flight; `None` reloads the file.
    edits: VecDeque<PendingEdit>,
    /// The configuration request awaiting a reply; `Some(None)` is a snapshot refresh.
    in_flight: Option<Option<Finish>>,
    /// Re-read the source before the next edit.
    refresh: bool,
    /// The announced revision when a refresh last failed. Until a newer announcement, refreshes
    /// are retried only for user edits, so a persistent failure cannot loop.
    stalled: Option<u64>,
    /// Runtime query (in flight, outdated by a later notification).
    runtime: (bool, bool),
    /// Completions awaiting installed-application discovery; `Some` while a scan runs.
    scan: Option<Vec<Finish>>,
}

impl Session {
    /// Runs until the window has closed and its edits are saved, or the daemon is lost.
    async fn run<F: Future<Output = ()>>(
        &mut self,
        mut pending: UnboundedReceiver<Request>,
        mut inbox: UnboundedReceiver<Message>,
        sleep: impl Fn(Duration) -> F,
    ) -> Result<(), String> {
        let live = self.live.clone();
        let mut poll = std::pin::pin!(live.poll(sleep));
        loop {
            tokio::select! {
                // Queue edits sent before the window closed ahead of the close itself.
                biased;
                Some(request) = pending.recv() => self.request(request),
                Some(message) = inbox.recv() => {
                    if let Message::Lost(error) = message {
                        return Err(error);
                    }
                    self.handle(message);
                }
                () = &mut poll => {}
            }
            // Closing leaves submitted edits to finish; then nothing remains to wait for.
            if self.settings.is_none() && self.in_flight.is_none() && self.edits.is_empty() {
                return Ok(());
            }
        }
    }

    fn request(&mut self, Request { action, finish, control }: Request) {
        match action {
            Action::Edit(edit) => enqueue(&mut self.edits, control, Some(edit), finish),
            Action::Reload => enqueue(&mut self.edits, None, None, finish),
            Action::RefreshRuntime => return self.discover_applications(finish),
        }
        self.pump();
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Source(result) => {
                let finish = self.in_flight.take().flatten();
                match result {
                    Ok(snapshot) => {
                        self.stalled = None;
                        self.adopt(snapshot);
                        if let Some(finish) = finish {
                            finish(Ok(()));
                        }
                    }
                    // A failed change may have been rejected as stale; resynchronize first.
                    Err(error) => match finish {
                        Some(finish) => {
                            self.refresh = true;
                            finish(Err(error));
                        }
                        None => self.stall(error),
                    },
                }
                self.pump();
            }
            Message::InvalidEdit(error) => {
                if let Some(finish) = self.in_flight.take().flatten() {
                    finish(Err(error));
                }
                self.pump();
            }
            Message::ConfigChanged(revision) => {
                self.announced = self.announced.max(revision);
                self.pump();
            }
            Message::RefreshSettings => {
                // Broadcasts are best-effort. Refocusing also recovers a missed revision or
                // retries a previous failed refresh without creating a retry loop.
                self.refresh = true;
                self.stalled = None;
                self.pump();
                self.refresh_runtime();
                self.live.refresh();
            }
            Message::RefreshRuntime => self.refresh_runtime(),
            Message::Runtime(runtime) => {
                if let (Some((displays, applications)), Some(settings)) = (runtime, &self.settings)
                {
                    settings.refresh_applications(applications);
                    settings.refresh_displays(displays);
                }
                let (_, outdated) = std::mem::take(&mut self.runtime);
                if outdated {
                    self.refresh_runtime();
                }
            }
            Message::Installed(apps) => {
                if let Some(settings) = &self.settings {
                    settings.set_installed_applications(apps);
                }
                self.scan.take().into_iter().flatten().for_each(|finish| finish(Ok(())));
            }
            // Runs after windowWillClose returns, rather than dropping AppKit's active delegate.
            Message::Closed => autoreleasepool(|_| drop(self.settings.take())),
            Message::Lost(_) => unreachable!("handled by the session loop"),
        }
    }

    /// Starts the next configuration request unless one is in flight.
    fn pump(&mut self) {
        if self.in_flight.is_some() {
            return;
        }
        if self.stalled.is_some_and(|announced| self.announced > announced) {
            self.stalled = None;
        }
        let outdated = self.refresh || self.announced > self.revision;
        if (outdated && self.stalled.is_none())
            || (self.stalled.is_some() && !self.edits.is_empty())
        {
            self.refresh = false;
            return self.send(Job::Source, None);
        }
        let Some(mut pending) = self.edits.pop_front() else {
            return;
        };
        let edit = pending.edit.take();
        let finish = pending.into_finish();
        let Some(edit) = edit else {
            return self.send(Job::Reload, Some(finish));
        };
        self.send(
            Job::Apply(self.revision, self.source.clone(), edit),
            Some(finish),
        );
    }

    /// A refresh failed: edits queued behind it would apply to an unknown source, so reject
    /// them, and report the first failure of a stall.
    fn stall(&mut self, error: String) {
        tracing::warn!(%error, "Could not refresh Settings");
        let first = self.stalled.replace(self.announced).is_none();
        for pending in std::mem::take(&mut self.edits) {
            pending.into_finish()(Err(error.clone()));
        }
        if let (true, Some(settings)) = (first, &self.settings) {
            let ui = settings.router.ui;
            Alert::new(&ui, "Settings can’t load the latest configuration", &error)
                .button("OK")
                .show_sheet(settings.window.ns_window(), |_| {});
        }
    }

    fn send(&mut self, job: Job, finish: Option<Finish>) {
        self.in_flight = Some(finish);
        let _ = self.jobs.send(job);
    }

    fn adopt(&mut self, snapshot: Snapshot) {
        self.revision = snapshot.revision;
        self.source = snapshot.source;
        if let Some(settings) = &self.settings {
            settings.synchronize(self.source.clone());
        }
    }

    fn refresh_runtime(&mut self) {
        if self.runtime.0 {
            self.runtime.1 = true;
        } else {
            self.runtime = (true, false);
            let _ = self.jobs.send(Job::Runtime);
        }
    }

    /// Scan installed applications off the main thread, once per process.
    fn discover_applications(&mut self, finish: Finish) {
        if self.settings.as_ref().is_none_or(Settings::has_installed_applications) {
            return finish(Ok(()));
        }
        let messages = &self.messages;
        let waiting = self.scan.get_or_insert_with(|| {
            let messages = messages.clone();
            std::thread::spawn(move || {
                let _ = messages.send(Message::Installed(crate::sys::installed_apps::installed()));
            });
            Vec::new()
        });
        waiting.push(finish);
    }
}

/// The IPC worker: one blocking client, used sequentially, plus one event receiver.
fn serve(jobs: mpsc::Receiver<Job>, messages: UnboundedSender<Message>) {
    let client = RiftMachClient;
    let initialization = super::timing::start();
    let (snapshot, subscription) = match client.initialize_settings::<SourceSnapshot>() {
        Ok(session) => session,
        Err(error) => return drop(messages.send(Message::Lost(error.to_string()))),
    };
    super::timing::finish(initialization, "Settings session IPC (subscribe + snapshot)");
    if messages.send(Message::Source(Ok(snapshot.into()))).is_err() {
        return;
    }
    let events = messages.clone();
    std::thread::Builder::new()
        .name("settings-events".into())
        .spawn(move || {
            loop {
                match subscription.recv_event() {
                    Ok(RiftEvent::ConfigChanged { revision }) => {
                        if events.send(Message::ConfigChanged(revision)).is_err() {
                            return;
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        // Do not leave a window silently disconnected from future updates.
                        // Reopening Settings creates a fresh subscription.
                        let _ = events.send(Message::Lost(error.to_string()));
                        return;
                    }
                }
            }
        })
        .expect("spawn Settings event receiver");
    for job in jobs {
        let timing = super::timing::start();
        let stage = if matches!(job, Job::Runtime) {
            "runtime IPC"
        } else {
            "configuration IPC"
        };
        let message = match job {
            Job::Runtime => match runtime(&client) {
                Ok(runtime) => Message::Runtime(Some(runtime)),
                Err(error) => recoverable(error).map_or_else(Message::Lost, |error| {
                    tracing::warn!(%error, "Could not refresh displays and applications");
                    Message::Runtime(None)
                }),
            },
            Job::Source => source(&client, RiftRequest::GetSettingsSource),
            Job::Reload => source(&client, RiftRequest::ReloadSettingsSource),
            Job::Apply(expected_revision, base, edit) => {
                apply(&client, expected_revision, base, edit)
            }
        };
        super::timing::finish(timing, stage);
        let lost = matches!(message, Message::Lost(_));
        if messages.send(message).is_err() || lost {
            return;
        }
    }
}

fn call<T: serde::de::DeserializeOwned>(
    client: &RiftMachClient,
    request: &RiftRequest,
) -> Result<T, ClientError> {
    client.send_typed_request(request)?.into_result().map_err(ClientError::Server)
}

fn source(client: &RiftMachClient, request: RiftRequest) -> Message {
    match call::<SourceSnapshot>(client, &request) {
        Ok(snapshot) => Message::Source(Ok(snapshot.into())),
        Err(error) => recoverable(error).map_or_else(Message::Lost, |e| Message::Source(Err(e))),
    }
}

/// Clone, compare and serialize off the main thread. A no-op returns the same shared
/// snapshot, so it needs neither serialization nor a Mach request.
fn apply(
    client: &RiftMachClient,
    revision: u64,
    base: Arc<ConfigSource>,
    edit: SourceEdit,
) -> Message {
    let mut candidate = base.as_ref().clone();
    if let Err(error) = edit(&mut candidate) {
        return Message::InvalidEdit(error);
    }
    if candidate == *base {
        return Message::Source(Ok(Snapshot { revision, source: base }));
    }
    match serde_json::to_value(&candidate) {
        Ok(candidate) => source(client, RiftRequest::ApplySettingsSource {
            expected_revision: revision,
            source: candidate,
        }),
        Err(error) => Message::InvalidEdit(error.to_string()),
    }
}

fn runtime(client: &RiftMachClient) -> Result<Runtime, ClientError> {
    let displays: Vec<DisplayData> = call(client, &RiftRequest::GetDisplays)?;
    let applications = call(client, &RiftRequest::GetApplications)?;
    Ok((displays.into_iter().map(screen).collect(), applications))
}

/// A user-facing message, or `Err` when the daemon itself is unreachable.
fn recoverable(error: ClientError) -> Result<String, String> {
    match error {
        ClientError::ServiceUnavailable
        | ClientError::RequestTimedOut
        | ClientError::Mach { .. } => Err(error.to_string()),
        ClientError::MessageTooLarge => Ok("The configuration is too large for Settings to \
                                            send. Edit the configuration file directly."
            .into()),
        ClientError::Server(error) => Ok(match error.get("message").and_then(|m| m.as_str()) {
            Some(message) => message.to_owned(),
            None => error.to_string(),
        }),
        error => Ok(error.to_string()),
    }
}

fn screen(display: DisplayData) -> ScreenInfo {
    let rift_client::Rect { origin, size } = display.frame;
    ScreenInfo {
        id: ScreenId::new(display.screen_id),
        frame: CGRect::new(
            CGPoint::new(origin.x, origin.y),
            CGSize::new(size.width, size.height),
        ),
        is_builtin: false,
        backing_scale: display.backing_scale,
        display_uuid: display.uuid,
        name: display.name,
        space: display.space.map(SpaceId::new),
    }
}

/// The real session and its real loop, with no window: how live status stays true while a page
/// is on screen. Only the clock, the daemon and the page's view are stand-ins.
#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    use cgs::view::NativeView;
    use objc2_app_kit::NSView;
    use tokio::sync::Notify;

    use super::super::{Page, defaults};
    use super::*;

    struct NoView;
    impl NativeView for NoView {
        /// Nothing here draws, so nothing asks for the view.
        fn ns_view(&self) -> &NSView { std::process::abort() }
    }

    /// A page that shows `access` the way the Dictation Glow page shows the microphone
    /// permission, or a page with no live status.
    fn page(live: Option<(&Rc<Cell<bool>>, &Rc<RefCell<Vec<bool>>>)>) -> Rc<Page> {
        let live_refresh = live.map(|(access, shown)| {
            let (access, shown) = (access.clone(), shown.clone());
            Box::new(move || shown.borrow_mut().push(access.get())) as Box<dyn Fn()>
        });
        Rc::new(Page {
            view: Rc::new(NoView),
            sync: Vec::new(),
            live_refresh: live_refresh.into_iter().collect(),
            header: None,
            synced_revision: Cell::new(None),
        })
    }

    struct World {
        live: Rc<LivePage>,
        messages: UnboundedSender<Message>,
        access: Rc<Cell<bool>>,
        /// What the page has shown, one entry per re-read.
        shown: Rc<RefCell<Vec<bool>>>,
        glow: Rc<Page>,
        other: Rc<Page>,
        /// How long each sleep was asked to last.
        sleeps: Rc<RefCell<Vec<Duration>>>,
        tick: Rc<Notify>,
        session: Pin<Box<dyn Future<Output = Result<(), String>>>>,
        _requests: UnboundedSender<Request>,
        _jobs: mpsc::Receiver<Job>,
    }

    impl World {
        fn new() -> Self {
            let live = Rc::<LivePage>::default();
            let (messages, inbox) = unbounded_channel();
            let (requests, pending) = unbounded_channel();
            let (jobs, queue) = mpsc::channel();
            let mut session = Session {
                settings: None,
                live: live.clone(),
                jobs,
                messages: messages.clone(),
                source: Arc::new(defaults().clone()),
                revision: 0,
                announced: 0,
                edits: VecDeque::new(),
                // A reply is due, so the session keeps running without a window.
                in_flight: Some(None),
                refresh: false,
                stalled: None,
                runtime: (false, false),
                scan: None,
            };
            let (access, shown) = (Rc::default(), Rc::default());
            let (sleeps, tick) = (Rc::<RefCell<Vec<Duration>>>::default(), Rc::new(Notify::new()));
            let sleep = {
                let (sleeps, tick) = (sleeps.clone(), tick.clone());
                move |duration| {
                    sleeps.borrow_mut().push(duration);
                    let tick = tick.clone();
                    async move { tick.notified().await }
                }
            };
            let mut world = Self {
                glow: page(Some((&access, &shown))),
                other: page(None),
                live,
                messages,
                access,
                shown,
                sleeps,
                tick,
                session: Box::pin(async move { session.run(pending, inbox, sleep).await }),
                _requests: requests,
                _jobs: queue,
            };
            world.settle();
            world
        }

        /// Runs the session until it has nothing left to do.
        fn settle(&mut self) {
            let mut context = Context::from_waker(Waker::noop());
            let state = self.session.as_mut().poll(&mut context);
            assert!(matches!(state, Poll::Pending), "the session ended: {state:?}");
        }

        fn a_second_passes(&mut self) {
            self.tick.notify_waiters();
            self.settle();
        }

        fn shown(&self) -> Vec<bool> { self.shown.borrow().clone() }
    }

    #[test]
    fn opening_the_page_reads_its_live_status_every_time() {
        let mut world = World::new();
        world.live.open(&world.glow);
        assert_eq!(world.shown(), [false]);
        world.live.open(&world.other);
        world.access.set(true);
        assert_eq!(world.shown(), [false], "only the page on screen is read");
        world.live.open(&world.glow);
        assert_eq!(world.shown(), [false, true], "a page opened again is read again");
        world.settle();
    }

    #[test]
    fn refocusing_settings_reads_live_status_though_nothing_else_changed() {
        let mut world = World::new();
        world.live.open(&world.glow);
        world.settle();
        for access in [true, false, true] {
            world.access.set(access);
            world.messages.send(Message::RefreshSettings).unwrap();
            world.settle();
            assert_eq!(world.shown().last(), Some(&access));
        }
        assert_eq!(
            world.shown().len(),
            4,
            "one read per refocus, none from the clock"
        );
    }

    #[test]
    fn an_open_page_reads_its_live_status_once_a_second() {
        let mut world = World::new();
        world.live.open(&world.glow);
        world.settle();
        for access in [true, false, true] {
            world.access.set(access);
            world.a_second_passes();
            assert_eq!(world.shown().last(), Some(&access));
        }
        assert_eq!(world.shown().len(), 4);
        assert_eq!(*world.sleeps.borrow(), [Duration::from_secs(1); 4]);
    }

    #[test]
    fn other_messages_do_not_put_off_the_next_read() {
        let mut world = World::new();
        world.live.open(&world.glow);
        world.settle();
        world.access.set(true);
        for revision in 1..5 {
            world.messages.send(Message::ConfigChanged(revision)).unwrap();
            world.settle();
        }
        assert_eq!(world.sleeps.borrow().len(), 1, "still the same second");
        world.a_second_passes();
        assert_eq!(world.shown(), [false, true]);
    }

    #[test]
    fn the_clock_stops_on_other_pages_and_starts_again_on_return() {
        let mut world = World::new();
        assert!(world.sleeps.borrow().is_empty(), "no page is open");
        world.live.open(&world.other);
        world.settle();
        assert!(world.sleeps.borrow().is_empty(), "this page has no live status");

        world.live.open(&world.glow);
        world.settle();
        world.live.open(&world.other);
        world.settle();
        for _ in 0..3 {
            world.a_second_passes();
        }
        assert_eq!(world.shown(), [false]);
        assert_eq!(world.sleeps.borrow().len(), 1, "the clock stopped");

        // Nothing but the page itself wakes the session here.
        world.live.open(&world.glow);
        world.settle();
        world.access.set(true);
        world.a_second_passes();
        assert_eq!(world.shown(), [false, false, true]);

        // Closing the window drops its pages.
        world.glow = page(None);
        world.a_second_passes();
        let sleeps = world.sleeps.borrow().len();
        world.a_second_passes();
        assert_eq!(world.shown().len(), 3);
        assert_eq!(world.sleeps.borrow().len(), sleeps);
    }
}
