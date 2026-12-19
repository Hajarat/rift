//! The dictation watcher: notices when a ticked app records from a microphone, measures how
//! loud the speech is, and drives the overlay's glow.
//!
//! Detection reads macOS's audio log (`sys::audio_log`): a `Started` line from a ticked app
//! turns the glow on at once, and its `Stopped` line starts the fade. The app quitting or
//! crashing, or CoreAudio reporting that it runs no input, also ends its recording; running
//! input never starts one, because it can stay on after a recording (probes 1 to 3).
//!
//! The log reader runs only while the glow is on and a ticked app is running. The microphone
//! meter runs only during a recording, and only with the microphone allowed; otherwise the glow
//! pulses. Nothing is recorded, saved or sent.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use tracing::{info, warn};

use crate::actor::{self, overlay};
use crate::common::collections::HashMap;
use crate::common::config::GlowSettings;
use crate::common::crash_guard::CrashGuard;
use crate::sys::app_launches::{self, AppLaunchWatch};
use crate::sys::audio_log::{HEALTHY_RUN, InputPlayState, LogStream, PlayState};
use crate::sys::audio_process::{self, AudioObjectId};
use crate::sys::mic_meter::{self, MicMeter, MicrophoneAccess};
use crate::sys::timer::Timer;
use crate::ui::glow::{GlowMotion, MicCalibration, db_from_rms, pulse_level};

/// Dictation apps the Settings page offers: name, bundle identifier, and whether someone has
/// tried it with the glow on a real Mac. Identifiers come from Homebrew's cask data.
pub const KNOWN_TOOLS: &[(&str, &str, bool)] = &[
    ("Superwhisper", "com.superduper.superwhisper", true),
    ("Wispr Flow", "com.electron.wispr-flow", false),
    ("VoiceInk", "com.prakashjoshipax.VoiceInk", false),
    ("MacWhisper", "com.goodsnooze.MacWhisper", false),
    ("Aqua Voice", "com.electron.aqua-voice", false),
    ("Willow", "com.seewillow.WillowMac", false),
    ("Handy", "com.pais.handy", false),
];

const FRAME: Duration = Duration::from_nanos(16_666_667);
const LOG_RESTART_DELAY: Duration = Duration::from_secs(1);
const LOG_FAILURES_BEFORE_GIVING_UP: u32 = 3;
/// How often a recording app is checked for having quit or stopped its input.
const PROCESS_CHECK: Duration = Duration::from_millis(250);
/// The meter is restarted after this long without a reading.
const METER_STALE: Duration = Duration::from_millis(600);
const METER_RESTARTS_BEFORE_PULSE: u32 = 3;

/// Written while the log reader has given up, so the Settings page (another process) can say so.
pub fn watcher_failed_marker() -> Option<PathBuf> {
    CrashGuard::default_dir().map(|dir| dir.join("dictation-watcher-failed"))
}

/// Whether a process with `bundle_id` counts as the ticked app `tool`: the same identifier,
/// or one of its helpers (`tool` plus a dot and more).
pub fn tool_matches(bundle_id: &str, tool: &str) -> bool {
    let (bundle_id, tool) = (bundle_id.trim().as_bytes(), tool.trim().as_bytes());
    if tool.is_empty() {
        return false;
    }
    let Some((head, rest)) = bundle_id.split_at_checked(tool.len()) else {
        return false;
    };
    head.eq_ignore_ascii_case(tool) && (rest.is_empty() || rest.first() == Some(&b'.'))
}

#[derive(Debug)]
pub enum Event {
    ConfigUpdated(GlowSettings),
    /// An app launched or quit.
    AppsChanged,
    LogLine {
        generation: u64,
        line: InputPlayState,
    },
    LogEnded {
        generation: u64,
        ran: Duration,
    },
    MicrophoneAnswered(bool),
}

pub type Sender = actor::Sender<Event>;
pub type Receiver = actor::Receiver<Event>;

/// A running microphone meter.
pub(crate) trait Meter {
    fn device(&self) -> AudioObjectId;
    fn drain(&mut self, reading: &mut dyn FnMut(f64));
}

impl Meter for MicMeter {
    fn device(&self) -> AudioObjectId { MicMeter::device(self) }

    fn drain(&mut self, reading: &mut dyn FnMut(f64)) { MicMeter::drain(self, reading) }
}

/// Everything the watcher asks of macOS, so its rules can be tested without it.
pub(crate) trait Platform {
    type Log;
    type Meter: Meter;
    fn running_bundle_ids(&self) -> Vec<String>;
    fn bundle_id_for_pid(&self, pid: i32) -> Option<String>;
    fn process_exists(&self, pid: i32) -> bool;
    fn is_running_input(&self, pid: i32) -> Option<bool>;
    fn process_input_devices(&self, pid: i32) -> Vec<AudioObjectId>;
    fn device_for_uid(&self, uid: &str) -> Option<AudioObjectId>;
    fn device_uid(&self, _device: AudioObjectId) -> Option<String> { None }
    fn default_input_device(&self) -> Option<AudioObjectId>;
    fn device_is_alive(&self, device: AudioObjectId) -> bool;
    fn process_list_available(&self) -> bool;
    fn microphone_access(&self) -> MicrophoneAccess;
    fn request_microphone_access(&mut self);
    fn start_log(&mut self, generation: u64) -> Option<Self::Log>;
    fn start_meter(&mut self, device: AudioObjectId) -> Option<Self::Meter>;
    fn set_watcher_failed(&mut self, failed: bool);
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Recording {
    pid: i32,
    uid: String,
    /// Higher started later; the meter follows the latest.
    order: u64,
    /// CoreAudio has reported the process running input during this recording. Only a fall
    /// from 1 to 0 ends it, so a flag that lags behind the log line cannot.
    input_seen: bool,
}

struct ActiveMeter<M> {
    meter: M,
    /// Identity of the device being measured, used to key per-microphone calibration.
    calibration_key: String,
    last_reading: Instant,
}

pub(crate) struct DictationCore<P: Platform> {
    platform: P,
    settings: GlowSettings,
    tools: Vec<String>,
    own_pid: i32,
    log: Option<P::Log>,
    log_generation: u64,
    log_failures: u32,
    log_restart_at: Option<Instant>,
    watcher_failed: bool,
    process_list_logged: bool,
    asked_for_microphone: bool,
    microphone_allowed: bool,
    recordings: Vec<Recording>,
    next_order: u64,
    meter: Option<ActiveMeter<P::Meter>>,
    /// Order of the recording the meter retry/give-up state belongs to.
    meter_order: Option<u64>,
    /// Restarts since the last reading in the followed recording; past the limit the glow pulses.
    meter_restarts: u32,
    meter_gave_up: bool,
    calibrations: HashMap<String, MicCalibration>,
    target: f64,
    motion: GlowMotion,
    recording_since: Instant,
    last_frame: Option<Instant>,
    last_check: Instant,
    /// Whether the overlay was last told the glow shows.
    sent_visible: bool,
}

impl<P: Platform> DictationCore<P> {
    pub(crate) fn new(settings: GlowSettings, platform: P, own_pid: i32, now: Instant) -> Self {
        let mut core = Self {
            platform,
            tools: settings.normalized_tools(),
            settings,
            own_pid,
            log: None,
            log_generation: 0,
            log_failures: 0,
            log_restart_at: None,
            watcher_failed: false,
            process_list_logged: false,
            asked_for_microphone: false,
            microphone_allowed: false,
            recordings: Vec::new(),
            next_order: 0,
            meter: None,
            meter_order: None,
            meter_restarts: 0,
            meter_gave_up: false,
            calibrations: HashMap::default(),
            target: 0.0,
            motion: GlowMotion::default(),
            recording_since: now,
            last_frame: None,
            last_check: now,
            sent_visible: false,
        };
        core.platform.set_watcher_failed(false);
        core.settings_changed(now);
        core
    }

    pub(crate) fn is_recording(&self) -> bool { !self.recordings.is_empty() }

    #[cfg(test)]
    fn is_reading_log(&self) -> bool { self.log.is_some() }

    #[cfg(test)]
    fn meter_device(&self) -> Option<AudioObjectId> {
        self.meter.as_ref().map(|active| active.meter.device())
    }

    pub(crate) fn handle_event(&mut self, event: Event, now: Instant) {
        match event {
            Event::ConfigUpdated(settings) => {
                if settings == self.settings {
                    return;
                }
                self.settings = settings;
                self.tools = self.settings.normalized_tools();
                self.settings_changed(now);
            }
            Event::AppsChanged => {
                // Once no ticked app runs, a reader that gave up gets a fresh chance at the
                // next launch.
                if !self.wants_log() {
                    self.log_failures = 0;
                    if self.watcher_failed {
                        self.watcher_failed = false;
                        self.platform.set_watcher_failed(false);
                    }
                }
                self.update_log(now);
            }
            Event::LogLine { generation, line } => {
                if generation == self.log_generation && self.log.is_some() {
                    self.handle_line(line, now);
                }
            }
            Event::LogEnded { generation, ran } => {
                if generation != self.log_generation || self.log.is_none() {
                    return;
                }
                self.drop_log(now);
                if ran >= HEALTHY_RUN {
                    self.log_failures = 0;
                }
                self.log_failed(now);
            }
            Event::MicrophoneAnswered(allowed) => {
                self.microphone_allowed = allowed;
                self.sync_meter(now);
            }
        }
    }

    fn settings_changed(&mut self, now: Instant) {
        self.log_failures = 0;
        if self.watcher_failed {
            self.watcher_failed = false;
            self.platform.set_watcher_failed(false);
        }
        if !self.settings.is_active() {
            self.recordings.clear();
        } else {
            // Only apps still ticked keep recording.
            let tools = self.tools.clone();
            let platform = &self.platform;
            self.recordings.retain(|recording| {
                platform
                    .bundle_id_for_pid(recording.pid)
                    .is_some_and(|id| tools.iter().any(|tool| tool_matches(&id, tool)))
            });
            if !self.process_list_logged && !self.platform.process_list_available() {
                self.process_list_logged = true;
                warn!("CoreAudio lists no audio processes; the glow relies on the audio log alone");
            }
            if !self.asked_for_microphone
                && self.platform.microphone_access() == MicrophoneAccess::NotAsked
            {
                self.asked_for_microphone = true;
                self.platform.request_microphone_access();
            }
        }
        self.update_log(now);
        self.sync_meter(now);
    }

    fn is_ticked(&self, bundle_id: &str) -> bool {
        self.tools.iter().any(|tool| tool_matches(bundle_id, tool))
    }

    fn wants_log(&self) -> bool {
        self.settings.is_active()
            && self.platform.running_bundle_ids().iter().any(|id| self.is_ticked(id))
    }

    /// Stops the log reader and ends any in-flight recordings. Without a live reader, `Stopped`
    /// lines are missed while CoreAudio's `IsRunningInput` stays 1, so no recording may outlive
    /// its reader.
    fn drop_log(&mut self, now: Instant) {
        self.log = None;
        self.log_restart_at = None;
        if !self.recordings.is_empty() {
            self.recordings.clear();
            self.sync_meter(now);
        }
    }

    /// Starts or stops the log reader to match the settings and the running apps.
    fn update_log(&mut self, now: Instant) {
        if !self.wants_log() {
            self.drop_log(now);
            return;
        }
        if self.log.is_some() || self.log_restart_at.is_some() || self.watcher_failed {
            return;
        }
        self.start_log(now);
    }

    fn start_log(&mut self, now: Instant) {
        self.log_restart_at = None;
        self.log_generation += 1;
        match self.platform.start_log(self.log_generation) {
            Some(log) => self.log = Some(log),
            None => self.log_failed(now),
        }
    }

    fn log_failed(&mut self, now: Instant) {
        self.log_failures += 1;
        if self.log_failures >= LOG_FAILURES_BEFORE_GIVING_UP {
            if !self.watcher_failed {
                self.watcher_failed = true;
                self.platform.set_watcher_failed(true);
                warn!(
                    "the audio log reader failed {} times; the dictation glow is off",
                    self.log_failures
                );
            }
            return;
        }
        self.log_restart_at = Some(now + LOG_RESTART_DELAY);
    }

    fn handle_line(&mut self, line: InputPlayState, now: Instant) {
        match line.state {
            PlayState::Started => {
                if line.pid == self.own_pid {
                    return;
                }
                let ticked =
                    self.platform.bundle_id_for_pid(line.pid).is_some_and(|id| self.is_ticked(&id));
                if !ticked {
                    return;
                }
                if self.recordings.is_empty() {
                    self.recording_since = now;
                    self.meter_restarts = 0;
                    self.meter_gave_up = false;
                    self.microphone_allowed =
                        self.platform.microphone_access() == MicrophoneAccess::Allowed;
                }
                self.next_order += 1;
                let order = self.next_order;
                if let Some(existing) = self
                    .recordings
                    .iter_mut()
                    .find(|r| r.pid == line.pid && r.uid == line.device_uid)
                {
                    existing.order = order;
                } else {
                    self.recordings.push(Recording {
                        pid: line.pid,
                        uid: line.device_uid,
                        order,
                        input_seen: false,
                    });
                }
            }
            PlayState::Stopped => {
                self.recordings.retain(|r| !(r.pid == line.pid && r.uid == line.device_uid));
            }
        }
        self.sync_meter(now);
    }

    /// The recording the meter follows: the one that started last.
    fn latest(&self) -> Option<&Recording> { self.recordings.iter().max_by_key(|r| r.order) }

    fn resolve_device(&self, recording: &Recording) -> Option<AudioObjectId> {
        self.platform
            .device_for_uid(&recording.uid)
            .or_else(|| self.platform.process_input_devices(recording.pid).first().copied())
            .or_else(|| self.platform.default_input_device())
    }

    /// Opens, moves or closes the meter to match the latest recording.
    fn sync_meter(&mut self, now: Instant) {
        let latest = self.latest().cloned();
        let latest_order = latest.as_ref().map(|r| r.order);
        if latest_order != self.meter_order {
            self.meter_order = latest_order;
            self.meter_restarts = 0;
            self.meter_gave_up = false;
        }
        let wanted = if self.microphone_allowed && !self.meter_gave_up {
            latest
        } else {
            None
        };
        let Some(recording) = wanted else {
            self.meter = None;
            return;
        };
        let device = self.resolve_device(&recording);
        if let Some(active) = &self.meter
            && Some(active.meter.device()) == device
            && self.platform.device_is_alive(active.meter.device())
        {
            return;
        }
        self.meter = None;
        let Some(device) = device else {
            self.meter_gave_up = true;
            return;
        };
        match self.platform.start_meter(device) {
            Some(meter) => {
                let calibration_key =
                    self.platform.device_uid(device).unwrap_or_else(|| format!("device:{device}"));
                self.meter = Some(ActiveMeter {
                    meter,
                    calibration_key,
                    last_reading: now,
                });
            }
            None => self.meter_failed(),
        }
    }

    fn meter_failed(&mut self) {
        self.meter = None;
        self.meter_restarts += 1;
        if self.meter_restarts > METER_RESTARTS_BEFORE_PULSE {
            info!("the microphone meter keeps failing; the glow pulses for this recording");
            self.meter_gave_up = true;
            return;
        }
        // Otherwise the next check tries again.
    }

    /// Checks recording apps, and restarts a meter whose readings stopped or whose device went.
    fn check(&mut self, now: Instant) {
        self.last_check = now;
        let platform = &self.platform;
        self.recordings.retain_mut(|recording| {
            if !platform.process_exists(recording.pid) {
                return false;
            }
            match platform.is_running_input(recording.pid) {
                Some(true) => recording.input_seen = true,
                Some(false) if recording.input_seen => return false,
                _ => {}
            }
            true
        });
        // A meter on a device that went is replaced by sync_meter.
        if self
            .meter
            .as_ref()
            .is_some_and(|active| now.saturating_duration_since(active.last_reading) >= METER_STALE)
        {
            self.meter_failed();
        }
        self.sync_meter(now);
    }

    /// When the actor next needs to run without an event.
    pub(crate) fn next_wake(&self, now: Instant) -> Option<Duration> {
        if self.is_recording() || self.motion.is_visible() {
            return Some(FRAME);
        }
        self.log_restart_at.map(|at| at.saturating_duration_since(now))
    }

    /// Runs timed work: log restarts, checks while recording, and one frame of the glow.
    /// Returns what the overlay should show, when that changed.
    pub(crate) fn tick(&mut self, now: Instant) -> Option<Option<GlowMotion>> {
        if let Some(at) = self.log_restart_at
            && now >= at
        {
            self.start_log(now);
        }
        if !self.is_recording() && !self.motion.is_visible() {
            self.last_frame = None;
            return None;
        }
        if self.is_recording() && now.saturating_duration_since(self.last_check) >= PROCESS_CHECK {
            self.check(now);
        }
        if let Some(active) = &mut self.meter {
            let calibration = self.calibrations.entry(active.calibration_key.clone()).or_default();
            let mut latest = None;
            active
                .meter
                .drain(&mut |rms| latest = Some(calibration.level(db_from_rms(rms))));
            if let Some(level) = latest {
                self.target = level;
                active.last_reading = now;
                self.meter_restarts = 0;
            }
        } else if self.is_recording() {
            let seconds = now.saturating_duration_since(self.recording_since).as_secs_f64();
            self.target = pulse_level(seconds);
        }
        let dt = self.last_frame.map_or(FRAME.as_secs_f64(), |last| {
            now.saturating_duration_since(last).as_secs_f64()
        });
        self.last_frame = Some(now);
        self.motion.step(self.target, self.is_recording(), dt);
        if self.motion.is_visible() {
            self.sent_visible = true;
            Some(Some(self.motion))
        } else {
            self.target = 0.0;
            self.motion.level = 0.0;
            std::mem::take(&mut self.sent_visible).then_some(None)
        }
    }
}

struct LivePlatform {
    tx: Sender,
    marker: Option<PathBuf>,
}

impl Platform for LivePlatform {
    type Log = LogStream;
    type Meter = MicMeter;

    fn running_bundle_ids(&self) -> Vec<String> { app_launches::running_bundle_ids() }

    fn bundle_id_for_pid(&self, pid: i32) -> Option<String> {
        audio_process::bundle_id_for_pid(pid)
    }

    fn process_exists(&self, pid: i32) -> bool { audio_process::process_exists(pid) }

    fn is_running_input(&self, pid: i32) -> Option<bool> { audio_process::is_running_input(pid) }

    fn process_input_devices(&self, pid: i32) -> Vec<AudioObjectId> {
        audio_process::process_input_devices(pid)
    }

    fn device_for_uid(&self, uid: &str) -> Option<AudioObjectId> {
        audio_process::device_for_uid(uid)
    }

    fn device_uid(&self, device: AudioObjectId) -> Option<String> {
        audio_process::device_uid(device)
    }

    fn default_input_device(&self) -> Option<AudioObjectId> {
        audio_process::default_input_device()
    }

    fn device_is_alive(&self, device: AudioObjectId) -> bool {
        audio_process::device_is_alive(device)
    }

    fn process_list_available(&self) -> bool { audio_process::process_list_available() }

    fn microphone_access(&self) -> MicrophoneAccess { mic_meter::microphone_access() }

    fn request_microphone_access(&mut self) {
        let tx = self.tx.clone();
        mic_meter::request_microphone_access(move |allowed| {
            tx.send(Event::MicrophoneAnswered(allowed));
        });
    }

    fn start_log(&mut self, generation: u64) -> Option<LogStream> {
        let lines = self.tx.clone();
        let end = self.tx.clone();
        LogStream::start(
            move |line| lines.send(Event::LogLine { generation, line }),
            move |ran| end.send(Event::LogEnded { generation, ran }),
        )
        .inspect_err(|error| warn!(%error, "could not start the audio log reader"))
        .ok()
    }

    fn start_meter(&mut self, device: AudioObjectId) -> Option<MicMeter> {
        MicMeter::start(device)
            .inspect_err(|error| info!(?error, "could not open the microphone meter"))
            .ok()
    }

    fn set_watcher_failed(&mut self, failed: bool) {
        let Some(marker) = &self.marker else { return };
        if failed {
            if let Some(dir) = marker.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(marker, b"");
        } else {
            let _ = std::fs::remove_file(marker);
        }
    }
}

/// The main-thread dictation actor.
pub struct Dictation {
    rx: Receiver,
    overlay_tx: overlay::Sender,
    core: DictationCore<LivePlatform>,
    _launches: AppLaunchWatch,
}

impl Dictation {
    pub fn new(
        settings: GlowSettings,
        rx: Receiver,
        tx: Sender,
        overlay_tx: overlay::Sender,
    ) -> Self {
        let launches = {
            let tx = tx.clone();
            AppLaunchWatch::start(move || tx.send(Event::AppsChanged))
        };
        let platform = LivePlatform {
            tx,
            marker: watcher_failed_marker(),
        };
        let core =
            DictationCore::new(settings, platform, std::process::id() as i32, Instant::now());
        Self {
            rx,
            overlay_tx,
            core,
            _launches: launches,
        }
    }

    pub async fn run(mut self) {
        loop {
            let event = match self.core.next_wake(Instant::now()) {
                Some(wait) => {
                    tokio::select! {
                        event = self.rx.recv() => Some(event),
                        () = Timer::sleep(wait) => None,
                    }
                }
                None => Some(self.rx.recv().await),
            };
            match event {
                Some(None) => break,
                Some(Some((span, event))) => {
                    let _guard = span.enter();
                    objc2::rc::autoreleasepool(|_| self.core.handle_event(event, Instant::now()));
                }
                None => {}
            }
            if let Some(frame) = objc2::rc::autoreleasepool(|_| self.core.tick(Instant::now())) {
                self.overlay_tx.send(overlay::Event::Glow(frame));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    const TOOL: &str = "com.superduper.superwhisper";
    const OTHER_TOOL: &str = "com.electron.wispr-flow";

    #[derive(Default)]
    struct World {
        running: Vec<String>,
        bundles: HashMap<i32, String>,
        alive: Vec<i32>,
        input_stopped: Vec<i32>,
        devices: HashMap<String, AudioObjectId>,
        default_input: Option<AudioObjectId>,
        dead_devices: Vec<AudioObjectId>,
        access: Option<MicrophoneAccess>,
        microphone_requests: usize,
        logs_started: Vec<u64>,
        log_fails: bool,
        meters_started: Vec<AudioObjectId>,
        meter_fails: bool,
        open_meters: Vec<AudioObjectId>,
        /// Readings each open meter delivers on its next drain.
        readings: HashMap<AudioObjectId, Vec<f64>>,
        watcher_failed: bool,
    }

    #[derive(Clone, Default)]
    struct FakePlatform(Rc<RefCell<World>>);

    struct FakeMeter {
        device: AudioObjectId,
        world: Rc<RefCell<World>>,
    }

    impl Meter for FakeMeter {
        fn device(&self) -> AudioObjectId { self.device }

        fn drain(&mut self, reading: &mut dyn FnMut(f64)) {
            let readings =
                self.world.borrow_mut().readings.remove(&self.device).unwrap_or_default();
            readings.into_iter().for_each(reading);
        }
    }

    impl Drop for FakeMeter {
        fn drop(&mut self) {
            let mut world = self.world.borrow_mut();
            if let Some(index) = world.open_meters.iter().position(|d| *d == self.device) {
                world.open_meters.remove(index);
            }
        }
    }

    impl Platform for FakePlatform {
        type Log = ();
        type Meter = FakeMeter;

        fn running_bundle_ids(&self) -> Vec<String> { self.0.borrow().running.clone() }

        fn bundle_id_for_pid(&self, pid: i32) -> Option<String> {
            self.0.borrow().bundles.get(&pid).cloned()
        }

        fn process_exists(&self, pid: i32) -> bool { self.0.borrow().alive.contains(&pid) }

        fn is_running_input(&self, pid: i32) -> Option<bool> {
            Some(!self.0.borrow().input_stopped.contains(&pid))
        }

        fn process_input_devices(&self, _pid: i32) -> Vec<AudioObjectId> { Vec::new() }

        fn device_for_uid(&self, uid: &str) -> Option<AudioObjectId> {
            self.0.borrow().devices.get(uid).copied()
        }

        fn device_uid(&self, device: AudioObjectId) -> Option<String> {
            self.0
                .borrow()
                .devices
                .iter()
                .find_map(|(uid, &id)| (id == device).then(|| uid.clone()))
        }

        fn default_input_device(&self) -> Option<AudioObjectId> { self.0.borrow().default_input }

        fn device_is_alive(&self, device: AudioObjectId) -> bool {
            !self.0.borrow().dead_devices.contains(&device)
        }

        fn process_list_available(&self) -> bool { true }

        fn microphone_access(&self) -> MicrophoneAccess {
            self.0.borrow().access.unwrap_or(MicrophoneAccess::Allowed)
        }

        fn request_microphone_access(&mut self) { self.0.borrow_mut().microphone_requests += 1; }

        fn start_log(&mut self, generation: u64) -> Option<()> {
            let mut world = self.0.borrow_mut();
            world.logs_started.push(generation);
            (!world.log_fails).then_some(())
        }

        fn start_meter(&mut self, device: AudioObjectId) -> Option<FakeMeter> {
            let mut world = self.0.borrow_mut();
            world.meters_started.push(device);
            if world.meter_fails {
                return None;
            }
            world.open_meters.push(device);
            Some(FakeMeter { device, world: self.0.clone() })
        }

        fn set_watcher_failed(&mut self, failed: bool) {
            self.0.borrow_mut().watcher_failed = failed;
        }
    }

    fn settings(tools: &[&str]) -> GlowSettings {
        GlowSettings {
            enabled: true,
            tools: tools.iter().map(|t| t.to_string()).collect(),
        }
    }

    struct Harness {
        world: Rc<RefCell<World>>,
        core: DictationCore<FakePlatform>,
        now: Instant,
    }

    impl Harness {
        fn new(tools: &[&str]) -> Self {
            let platform = FakePlatform::default();
            let world = platform.0.clone();
            {
                let mut w = world.borrow_mut();
                w.running = vec![TOOL.into(), OTHER_TOOL.into()];
                w.bundles.insert(10, TOOL.into());
                w.bundles.insert(11, format!("{TOOL}.helper"));
                w.bundles.insert(20, OTHER_TOOL.into());
                w.bundles.insert(30, "com.example.recorder".into());
                w.bundles.insert(99, TOOL.into());
                w.alive = vec![10, 11, 20, 30, 99];
                w.devices.insert("wireless-mic".into(), 7);
                w.devices.insert("built-in".into(), 1);
                w.default_input = Some(1);
            }
            let now = Instant::now();
            let core = DictationCore::new(settings(tools), platform, 99, now);
            Self { world, core, now }
        }

        fn line(&mut self, pid: i32, state: PlayState, uid: &str) {
            let generation = self.core.log_generation;
            self.core.handle_event(
                Event::LogLine {
                    generation,
                    line: InputPlayState {
                        pid,
                        state,
                        device_uid: uid.into(),
                    },
                },
                self.now,
            );
        }

        /// Runs frames for `seconds`, feeding each open meter one reading per frame.
        fn run(&mut self, seconds: f64, rms: Option<f64>) -> Option<Option<GlowMotion>> {
            let mut last = None;
            let frames = (seconds * 60.0).round() as usize;
            for _ in 0..frames {
                self.now += FRAME;
                if let Some(rms) = rms {
                    let open = self.world.borrow().open_meters.clone();
                    for device in open {
                        self.world.borrow_mut().readings.entry(device).or_default().push(rms);
                    }
                }
                if let Some(frame) = self.core.tick(self.now) {
                    last = Some(frame);
                }
            }
            last
        }
    }

    #[test]
    fn tools_match_their_own_id_and_helpers_only() {
        assert!(tool_matches(TOOL, TOOL));
        assert!(tool_matches("com.superduper.superwhisper.helper", TOOL));
        assert!(tool_matches("COM.SuperDuper.Superwhisper", TOOL));
        assert!(!tool_matches("com.superduper.superwhisperx", TOOL));
        assert!(!tool_matches("com.superduper", TOOL));
        assert!(!tool_matches(TOOL, ""));
        assert!(!tool_matches(TOOL, "  "));
    }

    #[test]
    fn known_tools_have_unique_ids_and_only_superwhisper_is_tested() {
        let mut ids: Vec<_> = KNOWN_TOOLS.iter().map(|(_, id, _)| id.to_lowercase()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), KNOWN_TOOLS.len());
        let tested: Vec<_> = KNOWN_TOOLS.iter().filter(|t| t.2).map(|t| t.0).collect();
        assert_eq!(tested, ["Superwhisper"]);
    }

    #[test]
    fn the_log_runs_only_while_on_with_a_ticked_app_running() {
        let mut h = Harness::new(&[]);
        assert!(!h.core.is_reading_log(), "nothing ticked");
        h.core.handle_event(Event::ConfigUpdated(settings(&[TOOL])), h.now);
        assert!(h.core.is_reading_log());
        h.world.borrow_mut().running.retain(|id| id != TOOL);
        h.core.handle_event(Event::AppsChanged, h.now);
        assert!(!h.core.is_reading_log(), "the ticked app quit");
        h.world.borrow_mut().running.push(TOOL.into());
        h.core.handle_event(Event::AppsChanged, h.now);
        assert!(h.core.is_reading_log());
        h.core.handle_event(
            Event::ConfigUpdated(GlowSettings {
                enabled: false,
                ..settings(&[TOOL])
            }),
            h.now,
        );
        assert!(!h.core.is_reading_log(), "switched off");
        assert_eq!(h.core.next_wake(h.now), None, "no timers while idle");
    }

    #[test]
    fn the_microphone_is_asked_for_only_when_on_with_a_tool_ticked_and_unanswered() {
        let mut h = Harness::new(&[]);
        h.world.borrow_mut().access = Some(MicrophoneAccess::NotAsked);
        h.core.handle_event(
            Event::ConfigUpdated(GlowSettings { enabled: true, tools: vec![] }),
            h.now,
        );
        h.core.handle_event(
            Event::ConfigUpdated(GlowSettings {
                enabled: false,
                tools: vec![TOOL.into()],
            }),
            h.now,
        );
        assert_eq!(h.world.borrow().microphone_requests, 0);
        h.core.handle_event(Event::ConfigUpdated(settings(&[TOOL])), h.now);
        assert_eq!(h.world.borrow().microphone_requests, 1);
        h.core.handle_event(Event::ConfigUpdated(settings(&[TOOL, OTHER_TOOL])), h.now);
        assert_eq!(h.world.borrow().microphone_requests, 1, "asked once");
    }

    #[test]
    fn start_shows_at_once_and_stop_fades_out_and_closes_the_mic() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "wireless-mic");
        assert!(h.core.is_recording());
        assert_eq!(
            h.core.meter_device(),
            Some(7),
            "the device named in the log line"
        );
        let frame = h.run(0.25, Some(0.05)).flatten().unwrap();
        assert_eq!(frame.fade, 1.0);
        h.line(10, PlayState::Stopped, "wireless-mic");
        assert!(!h.core.is_recording());
        assert_eq!(h.core.meter_device(), None);
        assert!(h.world.borrow().open_meters.is_empty());
        let mid = h.run(0.15, None).flatten().unwrap();
        assert!(mid.fade > 0.0 && mid.fade < 1.0);
        assert_eq!(
            h.run(0.3, None),
            Some(None),
            "the overlay is told the glow is gone"
        );
        assert_eq!(h.core.next_wake(h.now), None);
    }

    #[test]
    fn other_apps_our_own_process_and_unmatched_stops_are_ignored() {
        let mut h = Harness::new(&[TOOL]);
        h.line(30, PlayState::Started, "built-in");
        h.line(99, PlayState::Started, "built-in");
        assert!(!h.core.is_recording());
        h.line(11, PlayState::Started, "built-in");
        assert!(h.core.is_recording(), "a helper of the ticked app counts");
        h.line(11, PlayState::Stopped, "wireless-mic");
        assert!(h.core.is_recording(), "a stop for another mic leaves it on");
        h.line(10, PlayState::Stopped, "built-in");
        assert!(h.core.is_recording(), "a stop from another process leaves it on");
    }

    #[test]
    fn lines_from_an_old_reader_are_ignored() {
        let mut h = Harness::new(&[TOOL]);
        let old = h.core.log_generation;
        h.core.handle_event(
            Event::LogEnded {
                generation: old,
                ran: Duration::from_secs(60),
            },
            h.now,
        );
        h.run(1.1, None);
        assert!(h.core.log_generation > old, "restarted after a second");
        h.core.handle_event(
            Event::LogLine {
                generation: old,
                line: InputPlayState {
                    pid: 10,
                    state: PlayState::Started,
                    device_uid: "built-in".into(),
                },
            },
            h.now,
        );
        assert!(!h.core.is_recording());
    }

    #[test]
    fn a_failing_reader_restarts_after_1_s_and_gives_up_after_3_failures() {
        let mut h = Harness::new(&[TOOL]);
        assert_eq!(h.world.borrow().logs_started.len(), 1);
        h.world.borrow_mut().log_fails = true;
        let generation = h.core.log_generation;
        h.core.handle_event(
            Event::LogEnded {
                generation,
                ran: Duration::from_millis(5),
            },
            h.now,
        );
        h.now += Duration::from_millis(900);
        h.core.tick(h.now);
        assert_eq!(h.world.borrow().logs_started.len(), 1, "waits a second");
        h.now += Duration::from_millis(200);
        h.core.tick(h.now);
        assert_eq!(h.world.borrow().logs_started.len(), 2);
        assert!(!h.world.borrow().watcher_failed);
        h.now += Duration::from_millis(1100);
        h.core.tick(h.now);
        assert_eq!(h.world.borrow().logs_started.len(), 3);
        assert!(
            h.world.borrow().watcher_failed,
            "third failure: the page says so"
        );
        assert_eq!(h.core.next_wake(h.now), None, "no more retries");
        h.core.handle_event(Event::ConfigUpdated(settings(&[TOOL, OTHER_TOOL])), h.now);
        assert!(!h.world.borrow().watcher_failed, "a settings change tries again");
    }

    #[test]
    fn the_tool_crashing_or_quitting_mid_recording_fades_the_glow_and_closes_the_mic() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "wireless-mic");
        h.run(0.3, Some(0.05));
        assert_eq!(h.world.borrow().open_meters, vec![7]);
        h.world.borrow_mut().alive.retain(|pid| *pid != 10);
        h.run(0.3, None);
        assert!(!h.core.is_recording());
        assert!(
            h.world.borrow().open_meters.is_empty(),
            "the microphone is closed"
        );
        assert_eq!(h.run(0.4, None), Some(None));
    }

    #[test]
    fn running_input_turning_off_ends_a_recording_but_never_starts_one() {
        let mut h = Harness::new(&[TOOL]);
        h.world.borrow_mut().input_stopped.push(10);
        h.line(10, PlayState::Started, "built-in");
        h.run(0.6, None);
        assert!(
            h.core.is_recording(),
            "0 before any 1 is a lagging flag, not a stop"
        );
        h.world.borrow_mut().input_stopped.clear();
        h.run(0.3, None);
        h.world.borrow_mut().input_stopped.push(10);
        h.run(0.3, None);
        assert!(!h.core.is_recording());
        h.world.borrow_mut().input_stopped.clear();
        h.run(0.3, None);
        assert!(!h.core.is_recording());
    }

    #[test]
    fn with_two_tools_recording_one_stopping_keeps_the_glow_and_moves_the_meter() {
        let mut h = Harness::new(&[TOOL, OTHER_TOOL]);
        h.line(20, PlayState::Started, "built-in");
        h.line(10, PlayState::Started, "wireless-mic");
        assert_eq!(h.core.meter_device(), Some(7), "the one that started last");
        h.run(0.3, Some(0.05));
        h.line(10, PlayState::Stopped, "wireless-mic");
        assert!(h.core.is_recording());
        assert_eq!(h.core.meter_device(), Some(1));
        assert_eq!(h.world.borrow().open_meters, vec![1]);
        assert_eq!(h.run(0.5, Some(0.05)).flatten().map(|f| f.fade), Some(1.0));
    }

    #[test]
    fn an_unplugged_microphone_moves_the_meter_to_the_default_input() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "wireless-mic");
        h.run(0.2, Some(0.05));
        {
            let mut w = h.world.borrow_mut();
            w.dead_devices.push(7);
            w.devices.remove("wireless-mic");
        }
        h.run(0.3, Some(0.05));
        assert_eq!(h.core.meter_device(), Some(1));
        assert_eq!(h.world.borrow().open_meters, vec![1]);
        assert!(h.core.is_recording());
    }

    #[test]
    fn a_switched_microphone_moves_the_meter_with_the_new_log_line() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "built-in");
        h.line(10, PlayState::Started, "wireless-mic");
        h.line(10, PlayState::Stopped, "built-in");
        assert!(h.core.is_recording());
        assert_eq!(h.core.meter_device(), Some(7));
        assert_eq!(h.world.borrow().open_meters, vec![7]);
    }

    #[test]
    fn a_meter_without_readings_restarts_then_falls_back_to_the_pulse() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "built-in");
        h.run(3.5, None);
        let started = h.world.borrow().meters_started.len();
        assert_eq!(started, 4, "the first meter and 3 restarts");
        assert_eq!(h.core.meter_device(), None);
        // The glow keeps pulsing between 0.15 and 0.5.
        let mut levels = Vec::new();
        for _ in 0..120 {
            if let Some(Some(frame)) = h.run(1.0 / 60.0, None) {
                levels.push(frame.level);
            }
        }
        let (low, high) = levels.iter().fold((1.0f64, 0.0f64), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(low < 0.25 && high > 0.4, "{low}..{high}");
        assert_eq!(h.world.borrow().meters_started.len(), started);
    }

    #[test]
    fn without_the_microphone_the_glow_pulses_and_no_meter_opens() {
        let mut h = Harness::new(&[TOOL]);
        h.world.borrow_mut().access = Some(MicrophoneAccess::Refused);
        h.line(10, PlayState::Started, "built-in");
        let frame = h.run(1.0, None).flatten().unwrap();
        assert!(frame.level > 0.3, "{}", frame.level);
        assert!(h.world.borrow().meters_started.is_empty());
        // Allowed mid-recording: the meter opens.
        h.core.handle_event(Event::MicrophoneAnswered(true), h.now);
        assert_eq!(h.core.meter_device(), Some(1));
    }

    #[test]
    fn loudness_follows_the_calibrated_readings() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "built-in");
        let quiet = h.run(1.0, Some(0.001)).flatten().unwrap();
        let loud = h.run(1.0, Some(0.3)).flatten().unwrap();
        assert!(quiet.level < 0.1, "{}", quiet.level);
        assert!(loud.level > 0.9, "{}", loud.level);
    }

    #[test]
    fn unticking_the_recording_app_ends_its_recording() {
        let mut h = Harness::new(&[TOOL, OTHER_TOOL]);
        h.line(10, PlayState::Started, "built-in");
        h.core.handle_event(Event::ConfigUpdated(settings(&[OTHER_TOOL])), h.now);
        assert!(!h.core.is_recording());
    }

    #[test]
    fn a_bundle_id_with_other_letters_does_not_panic_the_matcher() {
        // Nothing stops an app's identifier holding other letters. Here byte 27, the length of
        // the ticked identifier, falls inside the "Ü".
        let odd = "com.apple.automator.Meine Übersicht";
        assert!(!odd.is_char_boundary(TOOL.len()));
        assert!(!tool_matches(odd, TOOL));
    }

    #[test]
    fn a_reader_that_gives_up_mid_recording_ends_the_recording_and_closes_the_mic() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "built-in");
        h.run(0.3, Some(0.05));
        h.world.borrow_mut().log_fails = true;
        let generation = h.core.log_generation;
        h.core.handle_event(
            Event::LogEnded {
                generation,
                ran: Duration::from_millis(300),
            },
            h.now,
        );
        // No reader is left to see the stop, and IsRunningInput stays 1 (probes 1 to 3).
        h.run(600.0, Some(0.05));
        assert!(h.world.borrow().watcher_failed);
        assert_eq!(h.core.next_wake(h.now), None, "still drawing 10 minutes later");
        assert!(
            h.world.borrow().open_meters.is_empty(),
            "the microphone is still open"
        );
    }

    #[test]
    fn a_stop_lost_while_the_reader_restarts_does_not_leave_the_glow_on() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "built-in");
        h.run(20.0, Some(0.05));
        let generation = h.core.log_generation;
        h.core.handle_event(
            Event::LogEnded {
                generation,
                ran: Duration::from_secs(20),
            },
            h.now,
        );
        // The app stops during the 1 s wait: no reader sees that line.
        h.run(600.0, Some(0.05));
        assert!(h.core.is_reading_log(), "a healthy new reader runs");
        assert!(
            h.world.borrow().open_meters.is_empty(),
            "the microphone is still open 10 minutes after the recording ended"
        );
    }

    #[test]
    fn one_tools_broken_mic_does_not_leave_the_other_tool_pulsing() {
        let mut h = Harness::new(&[TOOL, OTHER_TOOL]);
        h.line(20, PlayState::Started, "built-in");
        h.run(0.3, Some(0.05));
        assert_eq!(h.core.meter_device(), Some(1));
        // The second tool's microphone cannot be opened: a pulse for that recording.
        h.world.borrow_mut().meter_fails = true;
        h.line(10, PlayState::Started, "wireless-mic");
        h.run(2.0, None);
        assert_eq!(h.core.meter_device(), None);
        h.world.borrow_mut().meter_fails = false;
        // It stops; the first tool still records from a microphone that worked.
        h.line(10, PlayState::Stopped, "wireless-mic");
        h.run(2.0, Some(0.05));
        assert!(h.core.is_recording());
        assert_eq!(h.core.meter_device(), Some(1), "the meter moves to the other");
    }

    #[test]
    fn a_meter_moved_to_another_mic_does_not_use_the_first_mics_calibration() {
        let speech = 10f64.powf(-35.0 / 20.0);
        // What the built-in microphone shows for this speech on its own.
        let mut alone = Harness::new(&[TOOL]);
        alone.line(10, PlayState::Started, "built-in");
        let expected = alone.run(1.0, Some(speech)).flatten().unwrap().level;

        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "wireless-mic");
        h.run(1.0, Some(0.5));
        {
            let mut w = h.world.borrow_mut();
            w.dead_devices.push(7);
            w.devices.remove("wireless-mic");
        }
        h.run(0.3, None);
        assert_eq!(
            h.core.meter_device(),
            Some(1),
            "moved to the built-in microphone"
        );
        let moved = h.run(1.0, Some(speech)).flatten().unwrap().level;
        assert!(
            (moved - expected).abs() < 0.1,
            "{moved} after the move, {expected} alone"
        );
    }

    #[test]
    fn a_second_tool_gets_its_meter_after_the_first_tools_mic_failed() {
        let mut h = Harness::new(&[TOOL, OTHER_TOOL]);
        h.world.borrow_mut().meter_fails = true;
        h.line(10, PlayState::Started, "wireless-mic");
        h.run(3.0, None);
        assert!(h.core.meter_gave_up, "precondition");
        h.world.borrow_mut().meter_fails = false;
        h.line(20, PlayState::Started, "built-in");
        h.run(1.0, Some(0.05));
        assert_eq!(h.core.meter_device(), Some(1));
    }

    #[test]
    fn a_new_recording_works_after_a_reader_restart_cleared_the_previous_one() {
        let mut h = Harness::new(&[TOOL]);
        h.line(10, PlayState::Started, "built-in");
        h.run(0.3, Some(0.05));
        assert!(h.core.is_recording());
        let generation = h.core.log_generation;
        h.core.handle_event(
            Event::LogEnded {
                generation,
                ran: Duration::from_secs(20),
            },
            h.now,
        );
        assert!(!h.core.is_recording());
        assert!(h.world.borrow().open_meters.is_empty());
        // Reader restarts after 1 s and handles a new recording normally.
        h.run(1.2, None);
        assert!(h.core.is_reading_log());
        h.line(10, PlayState::Started, "built-in");
        h.run(0.3, Some(0.05));
        assert!(h.core.is_recording());
        assert_eq!(h.core.meter_device(), Some(1));
    }

    #[test]
    fn a_recording_ends_when_its_reader_is_dropped_with_the_main_app() {
        let mut h = Harness::new(&[TOOL]);
        {
            let mut w = h.world.borrow_mut();
            w.bundles.insert(30, format!("{TOOL}.helper"));
            w.alive.push(30);
        }
        h.line(30, PlayState::Started, "built-in");
        h.run(0.3, Some(0.05));
        assert!(h.core.is_recording(), "precondition");
        // The app quits; its helper lingers. The reader is dropped, so no stop can be seen.
        h.world.borrow_mut().running.retain(|id| id != TOOL);
        h.core.handle_event(Event::AppsChanged, h.now);
        assert!(!h.core.is_reading_log(), "precondition: reader dropped");
        h.run(600.0, Some(0.05));
        assert!(
            h.world.borrow().open_meters.is_empty(),
            "the microphone is still open 10 minutes later"
        );
    }

    #[test]
    fn recording_reader_contract_boundary_live_reader_vs_dropped_reader() {
        let mut h = Harness::new(&[TOOL, OTHER_TOOL]);
        {
            let mut w = h.world.borrow_mut();
            w.running.push(OTHER_TOOL.into());
            w.bundles.insert(30, format!("{TOOL}.helper"));
            w.alive.push(30);
        }
        h.line(30, PlayState::Started, "built-in");
        h.run(0.3, Some(0.05));
        assert!(h.core.is_recording());
        assert_eq!(h.core.meter_device(), Some(1));

        // Supported boundary: TOOL quits, but OTHER_TOOL is still running so the log reader stays
        // live and can still observe the helper's Stopped line.
        h.world.borrow_mut().running.retain(|id| id != TOOL);
        h.core.handle_event(Event::AppsChanged, h.now);
        assert!(h.core.is_reading_log());
        assert!(h.core.is_recording());

        // Outside the contract: the last ticked app quits while the helper lingers. Dropping the
        // reader immediately ends the recording and closes the meter, and a late Started line is
        // refused while no reader is live.
        h.world.borrow_mut().running.clear();
        h.core.handle_event(Event::AppsChanged, h.now);
        assert!(!h.core.is_reading_log());
        assert!(!h.core.is_recording());
        assert!(h.world.borrow().open_meters.is_empty());

        h.line(30, PlayState::Started, "built-in");
        assert!(!h.core.is_recording());
        assert!(h.world.borrow().open_meters.is_empty());

        // Relaunching a ticked app restarts the reader and accepts new recordings cleanly.
        h.world.borrow_mut().running.push(TOOL.into());
        h.core.handle_event(Event::AppsChanged, h.now);
        assert!(h.core.is_reading_log());
        h.line(30, PlayState::Started, "built-in");
        assert!(h.core.is_recording());
        assert_eq!(h.core.meter_device(), Some(1));
    }
}
