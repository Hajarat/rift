//! The crash guard (foundation spec, appendix D).
//!
//! Each running instance writes its own running marker, `running-<pid>`, and holds an
//! exclusive lock on it for its whole life; the kernel drops the lock when the process
//! ends, however it ends. A clean shutdown deletes the marker. A marker that is still
//! there with nobody holding its lock means its process crashed, whatever killed it (a
//! panic, a segfault, an Objective-C exception, SIGKILL): the next instance to start
//! records one line for it in the crash record and deletes it. An instance only ever
//! deletes its own marker, so a second instance started by hand cannot hide the
//! daemon's crash, nor the daemon a second instance's. The panic hook writes its own
//! line, with the message, and deletes the marker so the crash is not counted twice.
//! Three crashes within five minutes start the app in safe mode, where it neither tiles
//! nor hides anything, so launchd cannot restart a crashing app forever.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::common::PRODUCT_NAME;

/// Crashes within this window count towards safe mode.
pub const CRASH_WINDOW: Duration = Duration::from_secs(5 * 60);
/// This many crashes within the window start safe mode.
pub const CRASH_LIMIT: usize = 3;
/// The record keeps this many lines; older ones are dropped when it is written.
const KEPT_LINES: usize = 32;

/// Markers are `running-<pid>`.
const MARKER_PREFIX: &str = "running-";
const RECORD: &str = "crashes";
/// Held while the record is read and rewritten, so two instances starting at once
/// neither lose a line nor count one dead marker twice.
const RECORD_LOCK: &str = "crashes.lock";

/// What the app should do at startup.
#[derive(Debug, PartialEq, Eq)]
pub enum Startup {
    Normal,
    /// Too many recent crashes: start without tiling.
    SafeMode {
        recent_crashes: usize,
    },
}

/// This process's marker, open and locked for as long as the process runs.
#[derive(Debug)]
struct Marker {
    path: PathBuf,
    _lock: File,
}

/// The markers and record for one install, in one directory.
#[derive(Debug)]
pub struct CrashGuard {
    dir: PathBuf,
    marker: OnceLock<Marker>,
}

impl CrashGuard {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            marker: OnceLock::new(),
        }
    }

    /// `~/Library/Application Support/<PRODUCT_NAME>`.
    pub fn default_dir() -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join("Library/Application Support").join(PRODUCT_NAME))
    }

    /// The marker process `pid` writes.
    pub fn marker_path(&self, pid: u32) -> PathBuf {
        self.dir.join(format!("{MARKER_PREFIX}{pid}"))
    }

    pub fn record_path(&self) -> PathBuf { self.dir.join(RECORD) }

    /// Whether this guard has written its marker and holds it.
    pub fn has_marker(&self) -> bool { self.marker.get().is_some() }

    /// Records one crash for each marker nobody holds, decides whether to start in safe
    /// mode and, unless it does, writes and locks this run's marker. Markers other
    /// instances hold are theirs and stay. Crash lines dated after `now` (the clock went
    /// back) are dropped, so they cannot count once the clock catches up.
    pub fn start(&self, now: SystemTime, pid: u32) -> Startup {
        if fs::create_dir_all(&self.dir).is_err() {
            return Startup::Normal;
        }
        let recent_crashes = self.with_record(|| {
            self.remove_leftovers(now);
            let mut lines = self.lines_until(unix_seconds(now));
            let mut counted = Vec::new();
            for (path, previous) in self.dead_markers() {
                let previous = previous.split_whitespace().collect::<Vec<_>>().join(" ");
                let crash = line(
                    now,
                    pid,
                    &format!("previous run did not shut down cleanly ({previous})"),
                );
                // A marker that could not be deleted last time is on record already.
                if !lines.iter().any(|line| description(line) == description(&crash)) {
                    lines.push(crash);
                }
                counted.push(path);
            }
            // A dead marker goes only once its crash is on record.
            if self.write_record(&lines) {
                for path in counted {
                    let _ = fs::remove_file(path);
                }
            }
            count_recent(&lines, now)
        });
        if recent_crashes >= CRASH_LIMIT {
            return Startup::SafeMode { recent_crashes };
        }
        self.write_marker(now, pid);
        Startup::Normal
    }

    /// Called from the panic hook, before the process aborts.
    pub fn record_panic(&self, now: SystemTime, pid: u32, description: &str) {
        let _ = fs::create_dir_all(&self.dir);
        self.with_record(|| {
            let mut lines = self.lines_until(unix_seconds(now));
            lines.push(line(now, pid, &format!("panic: {description}")));
            self.write_record(&lines);
        });
        self.remove_marker();
    }

    /// A clean shutdown: this run is not a crash.
    pub fn clean_shutdown(&self) { self.remove_marker(); }

    /// "Restart" from safe mode after repeated crashes: forget every crash.
    pub fn clear(&self) {
        let _ = self.with_record(|| fs::remove_file(self.record_path()));
        self.remove_marker();
    }

    /// Crashes recorded within `CRASH_WINDOW` before `now`. An unreadable record counts as
    /// empty, a line that does not parse is skipped, and a time after `now` is ignored.
    pub fn recent_crashes(&self, now: SystemTime) -> usize {
        count_recent(&self.lines_until(unix_seconds(now)), now)
    }

    fn remove_marker(&self) {
        if let Some(marker) = self.marker.get() {
            let _ = fs::remove_file(&marker.path);
        }
    }

    /// Writes the marker under a temporary name, locks it, then renames it: another
    /// instance never sees an unlocked marker of a live process.
    fn write_marker(&self, now: SystemTime, pid: u32) {
        if self.has_marker() {
            return;
        }
        let path = self.marker_path(pid);
        let temporary = self.dir.join(format!(".{MARKER_PREFIX}{pid}"));
        let Ok(file) = File::create(&temporary) else { return };
        if file.try_lock().is_err()
            || fs::write(&temporary, format!("pid {pid} started {}\n", unix_seconds(now))).is_err()
            || fs::rename(&temporary, &path).is_err()
        {
            let _ = fs::remove_file(&temporary);
            return;
        }
        let _ = self.marker.set(Marker { path, _lock: file });
    }

    fn markers(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(MARKER_PREFIX))
            .map(|entry| entry.path())
            .collect()
    }

    /// Each marker whose lock is free, with what it says. Its process has ended.
    fn dead_markers(&self) -> Vec<(PathBuf, String)> {
        self.markers()
            .into_iter()
            .filter(|path| {
                File::options()
                    .read(true)
                    .write(true)
                    .open(path)
                    .is_ok_and(|file| file.try_lock().is_ok())
            })
            .map(|path| {
                let text = fs::read_to_string(&path).unwrap_or_default();
                (path, text)
            })
            .collect()
    }

    /// Runs `f` holding the record's lock; without the lock (an unwritable directory)
    /// it runs `f` anyway.
    fn with_record<T>(&self, f: impl FnOnce() -> T) -> T {
        let lock = File::create(self.dir.join(RECORD_LOCK)).ok().filter(|file| file.lock().is_ok());
        let result = f();
        drop(lock);
        result
    }

    /// The record's lines dated at or before `now`; others, and an unreadable record,
    /// are left out.
    fn lines_until(&self, now: u64) -> Vec<String> {
        fs::read_to_string(self.record_path())
            .map(|text| {
                text.lines()
                    .filter(|line| line_time(line).is_some_and(|at| at <= now))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replaces the record with `lines`, through a new file renamed over it, so a
    /// failed write leaves the old record whole; a directory that takes no new file may
    /// still let the record be rewritten in place. Whether the lines are on disk.
    fn write_record(&self, lines: &[String]) -> bool {
        let keep = lines.len().saturating_sub(KEPT_LINES);
        let text = lines[keep..].iter().map(|line| format!("{line}\n")).collect::<String>();
        let temporary = self.dir.join(format!(".{RECORD}.new"));
        if fs::write(&temporary, &text).is_ok() {
            if fs::rename(&temporary, self.record_path()).is_ok() {
                return true;
            }
            let _ = fs::remove_file(&temporary);
        }
        fs::write(self.record_path(), text).is_ok()
    }

    /// Files no running instance needs: the single `running` marker that builds before
    /// one marker per process wrote, and a temporary marker whose process died before it
    /// renamed it (one older than a minute that nobody holds).
    fn remove_leftovers(&self, now: SystemTime) {
        let _ = fs::remove_file(self.dir.join("running"));
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            let stale =
                entry.file_name().to_string_lossy().starts_with(&format!(".{MARKER_PREFIX}"))
                    && entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|modified| {
                        now.duration_since(modified).is_ok_and(|age| age > Duration::from_secs(60))
                    })
                    && File::options()
                        .write(true)
                        .open(&path)
                        .is_ok_and(|file| file.try_lock().is_ok());
            if stale {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// One record line: the time, the pid that wrote it, and what happened.
fn line(now: SystemTime, pid: u32, description: &str) -> String {
    let description: String = description
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(500)
        .collect();
    format!("{}\t{pid}\t{description}", unix_seconds(now))
}

fn count_recent(lines: &[String], now: SystemTime) -> usize {
    let now = unix_seconds(now);
    let window = CRASH_WINDOW.as_secs();
    lines
        .iter()
        .filter_map(|line| line_time(line))
        .filter(|&at| at <= now && now - at <= window)
        .count()
}

/// What a record line says happened, without its time and pid.
fn description(line: &str) -> Option<&str> { line.splitn(3, '\t').nth(2) }

/// The time at the start of a record line.
fn line_time(line: &str) -> Option<u64> { line.split('\t').next()?.parse().ok() }

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0)
}

static INSTALLED: OnceLock<CrashGuard> = OnceLock::new();

/// Makes `guard` the one the panic hook and shutdown paths use.
pub fn install(guard: CrashGuard) -> &'static CrashGuard { INSTALLED.get_or_init(|| guard) }

/// The guard `install` set, if any.
pub fn installed() -> Option<&'static CrashGuard> { INSTALLED.get() }

/// Starts `guard` for this process, as rift.rs does at launch: the SIGTERM and SIGINT
/// handler that removes this process's marker goes in before the marker is written.
pub fn start_process(guard: &CrashGuard) -> Startup {
    let pid = std::process::id();
    crate::sys::termination::remove_marker_on_terminate(&guard.marker_path(pid));
    guard.start(SystemTime::now(), pid)
}

/// A clean shutdown of this process, if a guard is installed.
pub fn clean_shutdown() {
    if let Some(guard) = installed() {
        guard.clean_shutdown();
    }
}

/// `~/Library/Logs/<PRODUCT_NAME>`, where the launch agent writes the app's output.
pub fn log_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join("Library/Logs").join(PRODUCT_NAME))
}

/// The app's error log in `log_dir`.
pub fn error_log(dir: &Path) -> PathBuf { dir.join(format!("{PRODUCT_NAME}.err.log")) }

/// The app's output log in `log_dir`.
pub fn output_log(dir: &Path) -> PathBuf { dir.join(format!("{PRODUCT_NAME}.out.log")) }

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;

    use super::*;

    fn at(seconds: u64) -> SystemTime { UNIX_EPOCH + Duration::from_secs(seconds) }

    /// Two pids for instances that are not this process.
    const NEXT: u32 = 9_000_002;
    const OTHER: u32 = 9_000_003;

    fn state() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        (dir, state)
    }

    /// One run of an instance with `pid`. Dropping the guard ends the process: without
    /// a clean shutdown first, that is a crash.
    fn run(state: &Path, seconds: u64, pid: u32) -> (CrashGuard, Startup) {
        let guard = CrashGuard::new(state);
        let startup = guard.start(at(seconds), pid);
        (guard, startup)
    }

    /// One run that crashes without shutting down: its marker stays behind, unlocked.
    fn crash_at(state: &Path, seconds: u64) -> Startup { run(state, seconds, NEXT).1 }

    fn markers(state: &Path) -> usize { CrashGuard::new(state).markers().len() }

    #[test]
    fn a_first_start_runs_normally_and_writes_the_marker() {
        let (_dir, state) = state();
        let (guard, startup) = run(&state, 1_000, NEXT);
        assert_eq!(startup, Startup::Normal);
        assert!(guard.marker_path(NEXT).exists());
        assert_eq!(guard.recent_crashes(at(1_000)), 0);
    }

    #[test]
    fn a_leftover_running_marker_counts_as_a_crash() {
        let (_dir, state) = state();
        crash_at(&state, 1_000);
        let (guard, startup) = run(&state, 1_020, OTHER);
        assert_eq!(startup, Startup::Normal);
        assert_eq!(guard.recent_crashes(at(1_020)), 1);
        assert!(!guard.marker_path(NEXT).exists(), "the dead marker is removed");
    }

    #[test]
    fn a_clean_shutdown_is_not_a_crash() {
        let (_dir, state) = state();
        let (guard, _) = run(&state, 1_000, NEXT);
        guard.clean_shutdown();
        drop(guard);
        let (guard, _) = run(&state, 1_020, NEXT);
        assert_eq!(guard.recent_crashes(at(1_020)), 0);
    }

    #[test]
    fn two_crashes_run_normally() {
        let (_dir, state) = state();
        crash_at(&state, 1_000);
        crash_at(&state, 1_010);
        assert_eq!(crash_at(&state, 1_020), Startup::Normal);
        assert_eq!(CrashGuard::new(&state).recent_crashes(at(1_020)), 2);
    }

    #[test]
    fn three_crashes_within_five_minutes_start_safe_mode() {
        let (_dir, state) = state();
        crash_at(&state, 1_000);
        crash_at(&state, 1_060);
        crash_at(&state, 1_120);
        assert_eq!(crash_at(&state, 1_180), Startup::SafeMode { recent_crashes: 3 });
        assert_eq!(markers(&state), 0, "safe mode leaves no marker");
    }

    #[test]
    fn three_crashes_spread_over_six_minutes_run_normally() {
        let (_dir, state) = state();
        crash_at(&state, 1_000);
        crash_at(&state, 1_180);
        crash_at(&state, 1_360);
        // The crash recorded at 1_180 is more than five minutes before 1_540.
        assert_eq!(crash_at(&state, 1_540), Startup::Normal);
    }

    #[test]
    fn a_running_instances_marker_is_no_crash_and_only_it_removes_it() {
        let (_dir, state) = state();
        let (first, _) = run(&state, 1_000, NEXT);
        let (second, startup) = run(&state, 1_010, OTHER);
        assert_eq!(startup, Startup::Normal);
        assert_eq!(second.recent_crashes(at(1_010)), 0, "no crash recorded");
        assert!(second.has_marker(), "the second instance is guarded too");

        second.record_panic(at(1_020), OTHER, "src/x.rs:1: boom");
        second.clean_shutdown();
        second.clear();
        assert!(
            first.marker_path(NEXT).exists(),
            "the first instance's marker stays"
        );
        first.clean_shutdown();
        assert_eq!(markers(&state), 0);
    }

    #[test]
    fn two_instances_starting_after_a_crash_count_it_once() {
        let (_dir, state) = state();
        crash_at(&state, 1_000);
        let (_first, _) = run(&state, 1_010, OTHER);
        let (second, _) = run(&state, 1_011, OTHER + 1);
        assert_eq!(second.recent_crashes(at(1_011)), 1);
    }

    #[test]
    fn panics_are_recorded_once_with_their_message() {
        let (_dir, state) = state();
        let (guard, _) = run(&state, 1_000, NEXT);
        guard.record_panic(at(1_005), NEXT, "src/x.rs:1: boom\nsecond line");
        drop(guard);
        let (guard, startup) = run(&state, 1_015, NEXT);
        assert_eq!(startup, Startup::Normal);
        assert_eq!(guard.recent_crashes(at(1_015)), 1);
        let record = fs::read_to_string(guard.record_path()).unwrap();
        assert!(
            record.contains("panic: src/x.rs:1: boom second line"),
            "{record}"
        );
    }

    #[test]
    fn restart_clears_the_record() {
        let (_dir, state) = state();
        for seconds in [1_000, 1_010, 1_020] {
            crash_at(&state, seconds);
        }
        let (guard, startup) = run(&state, 1_030, NEXT);
        assert!(matches!(startup, Startup::SafeMode { .. }));
        guard.clear();
        drop(guard);
        assert_eq!(run(&state, 1_040, NEXT).1, Startup::Normal);
    }

    #[test]
    fn a_corrupt_record_counts_as_empty() {
        let (_dir, state) = state();
        fs::create_dir_all(&state).unwrap();
        let guard = CrashGuard::new(&state);
        fs::write(guard.record_path(), [0xff, 0xfe, 0x00, b'\n', b'x']).unwrap();
        assert_eq!(guard.recent_crashes(at(1_000)), 0);
        fs::write(guard.record_path(), "garbage\n\t\t\nnot-a-time\t1\tx\n").unwrap();
        assert_eq!(guard.start(at(1_000), NEXT), Startup::Normal);
    }

    #[test]
    fn the_record_keeps_only_recent_lines() {
        let (_dir, state) = state();
        let guard = CrashGuard::new(&state);
        for seconds in 0..100 {
            guard.record_panic(at(seconds), 1, "x");
        }
        assert_eq!(guard.lines_until(u64::MAX).len(), KEPT_LINES);
    }

    #[test]
    fn future_lines_do_not_count_once_the_clock_catches_up() {
        let (_dir, state) = state();
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join(RECORD), "5000\t1\tx\n5001\t1\tx\n5002\t1\tx\n").unwrap();
        for now in [1_000, 2_000, 3_000, 4_000] {
            let (guard, startup) = run(&state, now, NEXT);
            assert_eq!(startup, Startup::Normal, "start at {now}");
            guard.clean_shutdown();
        }
        let (guard, startup) = run(&state, 5_100, NEXT);
        assert_eq!(startup, Startup::Normal);
        assert_eq!(guard.recent_crashes(at(5_100)), 0);
    }

    /// A marker nobody holds is a crash whatever pid it names: a pid that now belongs
    /// to another process, pid 1, or this very process (an image that exec'd without
    /// a clean shutdown).
    #[test]
    fn an_unheld_marker_is_a_crash_whoever_has_its_pid_now() {
        let mut unrelated = Command::new("sleep").arg("120").spawn().unwrap();
        for pid in [unrelated.id(), 1, std::process::id()] {
            let (_dir, state) = state();
            fs::create_dir_all(&state).unwrap();
            let guard = CrashGuard::new(&state);
            fs::write(guard.marker_path(pid), format!("pid {pid} started 900\n")).unwrap();
            assert_eq!(guard.start(at(1_000), NEXT), Startup::Normal);
            assert_eq!(guard.recent_crashes(at(1_000)), 1, "marker naming pid {pid}");
        }
        let _ = unrelated.kill();
        let _ = unrelated.wait();
    }

    #[test]
    fn a_crash_loop_after_a_stale_marker_reaches_safe_mode() {
        let (_dir, state) = state();
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("running-1"), "pid 1 started 900\n").unwrap();
        // The run that left the stale marker crashed, then two runs that die: the third
        // start has seen three crashes.
        assert_eq!(crash_at(&state, 1_000), Startup::Normal);
        assert_eq!(crash_at(&state, 1_010), Startup::Normal);
        assert_eq!(crash_at(&state, 1_020), Startup::SafeMode { recent_crashes: 3 });
    }

    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A dead marker that cannot be deleted (the directory lost its write bit) is
    /// counted once, not at every start.
    #[test]
    fn a_marker_that_cannot_be_deleted_is_counted_once() {
        if nix::unistd::getuid().is_root() {
            return; // root ignores directory permissions
        }
        let (_dir, state) = state();
        crash_at(&state, 1_000);
        set_mode(&state, 0o555);
        for seconds in [1_010, 1_020, 1_030] {
            run(&state, seconds, OTHER);
        }
        let recorded = CrashGuard::new(&state).recent_crashes(at(1_030));
        set_mode(&state, 0o755);
        assert_eq!(recorded, 1);
    }

    /// A dead marker stays until its crash is on record: a record that cannot be written
    /// keeps the marker for the next start.
    #[test]
    fn a_crash_is_kept_when_the_record_cannot_be_written() {
        let (_dir, state) = state();
        crash_at(&state, 1_000);
        let guard = CrashGuard::new(&state);
        fs::remove_file(guard.record_path()).unwrap();
        fs::create_dir(guard.record_path()).unwrap();
        run(&state, 1_010, OTHER).0.clean_shutdown();
        assert!(
            guard.marker_path(NEXT).exists(),
            "the crashed run's marker waits"
        );
        fs::remove_dir(guard.record_path()).unwrap();
        run(&state, 1_020, OTHER + 1);
        assert_eq!(guard.recent_crashes(at(1_020)), 1);
        assert!(!guard.marker_path(NEXT).exists());
    }

    #[test]
    fn leftovers_of_older_builds_and_dead_temporaries_are_removed() {
        let (_dir, state) = state();
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("running"), "pid 1 started 1\n").unwrap();
        let stale = state.join(".running-9000004");
        fs::write(&stale, "").unwrap();
        File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(120))
            .unwrap();
        let fresh = state.join(".running-9000005");
        fs::write(&fresh, "").unwrap();
        CrashGuard::new(&state).start(SystemTime::now(), NEXT);
        assert!(!state.join("running").exists());
        assert!(!stale.exists());
        assert!(
            fresh.exists(),
            "a temporary marker may belong to an instance starting now"
        );
        assert_eq!(CrashGuard::new(&state).recent_crashes(SystemTime::now()), 0);
    }

    // The tests below run real instances: this test binary run again, as
    // `helper_instance`, wired as rift.rs wires the app (`start_process`, then
    // `clean_shutdown` and safe mode when startup fails), with real signals and a real
    // exec for safe mode's Restart.

    const HELPER_DIR: &str = "CRASH_GUARD_HELPER_DIR";
    const HELPER_MODE: &str = "CRASH_GUARD_HELPER_MODE";

    fn say(line: &str) {
        println!("guard: {line}");
        let _ = std::io::stdout().flush();
    }

    fn wait_forever() -> ! {
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    /// src/ui/safe_mode.rs: Restart forgets the crashes only after repeated crashes,
    /// then execs.
    fn helper_safe_mode(repeated_crashes: bool) -> ! {
        say(if repeated_crashes {
            "safe-mode: repeated crashes"
        } else {
            "safe-mode: startup failed"
        });
        for line in std::io::stdin().lock().lines() {
            if line.unwrap().trim() == "restart" {
                if repeated_crashes && let Some(guard) = installed() {
                    guard.clear();
                }
                let error = Command::new(std::env::current_exe().unwrap())
                    .args(std::env::args_os().skip(1))
                    .exec();
                panic!("could not restart: {error}");
            }
        }
        wait_forever()
    }

    /// Not a test: the body of a helper instance, which does nothing in a normal run.
    /// Modes: `runs` keeps running; `fails-to-start` fails a startup step at once, as
    /// every second instance does ("Another instance is already running"); `fails-late`
    /// prints "starting" and fails when "fail" arrives on stdin, as the wait for the
    /// Accessibility grant can.
    #[test]
    fn helper_instance() {
        let (Some(dir), Ok(mode)) = (std::env::var_os(HELPER_DIR), std::env::var(HELPER_MODE))
        else {
            return;
        };
        let guard = install(CrashGuard::new(dir));
        if let Startup::SafeMode { .. } = start_process(guard) {
            helper_safe_mode(true);
        }
        if mode == "fails-late" {
            say("starting");
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line).unwrap();
        }
        if mode == "fails-to-start" || mode == "fails-late" {
            clean_shutdown();
            helper_safe_mode(false);
        }
        say("running");
        wait_forever()
    }

    struct Instance {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
    }

    impl Instance {
        fn spawn(state: &Path, mode: &str) -> Self {
            let module = module_path!().split_once("::").map_or(module_path!(), |(_, rest)| rest);
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("{module}::helper_instance"),
                    "--nocapture",
                ])
                .env(HELPER_DIR, state)
                .env(HELPER_MODE, mode)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let stdin = child.stdin.take().unwrap();
            let stdout = BufReader::new(child.stdout.take().unwrap());
            Self { child, stdin, stdout }
        }

        /// The next line the instance says. The test harness may print its own text in
        /// front of it on the same line.
        fn line(&mut self) -> String {
            loop {
                let mut line = String::new();
                assert!(
                    self.stdout.read_line(&mut line).unwrap() > 0,
                    "the instance ended"
                );
                if let Some((_, said)) = line.trim().split_once("guard: ") {
                    return said.to_owned();
                }
            }
        }

        fn send(&mut self, line: &str) { writeln!(self.stdin, "{line}").unwrap(); }

        fn signal(&mut self, signal: Signal) -> Option<i32> {
            kill(Pid::from_raw(self.child.id() as i32), signal).unwrap();
            self.child.wait().unwrap().code()
        }
    }

    impl Drop for Instance {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn a_signal_to_a_second_instance_keeps_the_daemons_marker() {
        for (mode, ready) in [
            ("runs", "running"),
            ("fails-to-start", "safe-mode: startup failed"),
        ] {
            for signal in [Signal::SIGTERM, Signal::SIGINT] {
                let (_dir, state) = state();
                // This test process is the daemon.
                let daemon = std::process::id();
                let guard = CrashGuard::new(&state);
                assert_eq!(guard.start(SystemTime::now(), daemon), Startup::Normal);

                let mut second = Instance::spawn(&state, mode);
                assert_eq!(second.line(), ready);
                assert_eq!(second.signal(signal), Some(0), "the handler exits 0");
                assert!(
                    guard.marker_path(daemon).exists(),
                    "{signal} to a second instance ({mode})"
                );
                assert_eq!(markers(&state), 1, "the second instance removed its own marker");
                assert_eq!(guard.recent_crashes(SystemTime::now()), 0);
            }
        }
    }

    #[test]
    fn a_signal_to_an_instance_that_gave_up_its_marker_keeps_the_new_instances_marker() {
        for signal in [Signal::SIGTERM, Signal::SIGINT] {
            let (_dir, state) = state();
            let mut failed = Instance::spawn(&state, "fails-to-start");
            assert_eq!(failed.line(), "safe-mode: startup failed");
            assert_eq!(markers(&state), 0, "start_failed removed its own marker");

            // Another instance starts and runs: this test process.
            let daemon = std::process::id();
            let guard = CrashGuard::new(&state);
            assert_eq!(guard.start(SystemTime::now(), daemon), Startup::Normal);

            assert_eq!(failed.signal(signal), Some(0));
            assert!(
                guard.marker_path(daemon).exists(),
                "{signal} to the instance in safe mode"
            );
        }
    }

    #[test]
    fn restart_in_a_second_instances_safe_mode_keeps_the_daemons_marker_and_record() {
        let (_dir, state) = state();
        crash_at(&state, 1_000);
        let now = SystemTime::now();
        let daemon = std::process::id();
        let guard = CrashGuard::new(&state);
        guard.start(now, daemon);
        let record = fs::read_to_string(guard.record_path()).unwrap();

        let mut second = Instance::spawn(&state, "fails-to-start");
        assert_eq!(second.line(), "safe-mode: startup failed");
        second.send("restart");
        // The restarted image fails the same way and is in safe mode again.
        assert_eq!(second.line(), "safe-mode: startup failed");

        assert!(guard.marker_path(daemon).exists());
        assert_eq!(fs::read_to_string(guard.record_path()).unwrap(), record);
    }

    #[test]
    fn a_daemon_crash_after_a_second_instances_restart_is_recorded() {
        let (_dir, state) = state();
        let mut daemon = Instance::spawn(&state, "runs");
        assert_eq!(daemon.line(), "running");
        let mut second = Instance::spawn(&state, "fails-to-start");
        assert_eq!(second.line(), "safe-mode: startup failed");
        second.send("restart");
        assert_eq!(second.line(), "safe-mode: startup failed");

        // SIGKILL: a crash by appendix D. launchd then starts the daemon again.
        assert_eq!(daemon.signal(Signal::SIGKILL), None);
        let (guard, _) = run(&state, unix_seconds(SystemTime::now()), NEXT);
        assert_eq!(guard.recent_crashes(SystemTime::now()), 1);
    }

    /// A first instance is still starting (waiting for the Accessibility grant) when the
    /// daemon starts; then the first one fails and waits in safe mode.
    fn daemon_beside_a_failing_instance(state: &Path) -> (Instance, Instance) {
        let mut first = Instance::spawn(state, "fails-late");
        assert_eq!(first.line(), "starting");
        let mut daemon = Instance::spawn(state, "runs");
        assert_eq!(daemon.line(), "running");
        first.send("fail");
        assert_eq!(first.line(), "safe-mode: startup failed");
        (first, daemon)
    }

    #[test]
    fn a_daemon_started_beside_a_failing_instance_is_guarded() {
        let (_dir, state) = state();
        let (_first, mut daemon) = daemon_beside_a_failing_instance(&state);
        assert_eq!(daemon.signal(Signal::SIGKILL), None);
        let (guard, _) = run(&state, unix_seconds(SystemTime::now()), NEXT);
        assert_eq!(
            guard.recent_crashes(SystemTime::now()),
            1,
            "the daemon's crash is recorded"
        );

        let (_dir2, state2) = self::state();
        let (_first, mut daemon) = daemon_beside_a_failing_instance(&state2);
        assert_eq!(
            daemon.signal(Signal::SIGTERM),
            Some(0),
            "the daemon has the handler"
        );
        assert_eq!(markers(&state2), 0);
    }

    /// Closing the terminal a hand-run instance runs in sends SIGHUP.
    #[test]
    fn closing_the_terminal_is_a_clean_shutdown() {
        let (_dir, state) = state();
        let mut instance = Instance::spawn(&state, "runs");
        assert_eq!(instance.line(), "running");
        assert_eq!(instance.signal(Signal::SIGHUP), Some(0));
        assert_eq!(markers(&state), 0);
        assert_eq!(CrashGuard::new(&state).recent_crashes(SystemTime::now()), 0);
    }

    #[test]
    fn restart_of_a_lone_instance_records_no_crash() {
        let (_dir, state) = state();
        let mut lone = Instance::spawn(&state, "fails-to-start");
        assert_eq!(lone.line(), "safe-mode: startup failed");
        lone.send("restart");
        assert_eq!(lone.line(), "safe-mode: startup failed");
        assert_eq!(CrashGuard::new(&state).recent_crashes(SystemTime::now()), 0);
        assert_eq!(markers(&state), 0);
    }
}
