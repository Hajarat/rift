//! The crash guard (foundation spec, appendix D).
//!
//! At startup the app writes a running marker and deletes it on a clean shutdown. A
//! marker still there at the next start means the previous run crashed, whatever
//! killed it (a panic, a segfault, an Objective-C exception, SIGKILL), and one line
//! goes into the crash record. The panic hook writes its own line, with the message,
//! and removes the marker so the crash is not counted twice. Three crashes within
//! five minutes start the app in safe mode, where it neither tiles nor hides
//! anything, so launchd cannot restart a crashing app forever.

use std::fs::{self, OpenOptions};
use std::io::Write;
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

const MARKER: &str = "running";
const RECORD: &str = "crashes";

/// What the app should do at startup.
#[derive(Debug, PartialEq, Eq)]
pub enum Startup {
    Normal,
    /// Too many recent crashes: start without tiling.
    SafeMode {
        recent_crashes: usize,
    },
}

/// The marker and record for one install, in one directory.
#[derive(Debug, Clone)]
pub struct CrashGuard {
    dir: PathBuf,
}

impl CrashGuard {
    pub fn new(dir: impl Into<PathBuf>) -> Self { Self { dir: dir.into() } }

    /// `~/Library/Application Support/<PRODUCT_NAME>`.
    pub fn default_dir() -> Option<PathBuf> {
        dirs::home_dir().map(|home| home.join("Library/Application Support").join(PRODUCT_NAME))
    }

    pub fn marker_path(&self) -> PathBuf { self.dir.join(MARKER) }

    pub fn record_path(&self) -> PathBuf { self.dir.join(RECORD) }

    /// Records a crash if the previous run left its marker, decides whether to start in
    /// safe mode, and, unless it does, writes this run's marker. A marker whose process
    /// is still running belongs to another instance: it is no crash, and it stays.
    pub fn start(&self, now: SystemTime, pid: u32) -> Startup {
        let mut another_instance = false;
        if let Ok(previous) = fs::read_to_string(self.marker_path()) {
            another_instance =
                marker_pid(&previous).is_some_and(|other| other != pid && is_running(other));
            if !another_instance {
                let previous = previous.split_whitespace().collect::<Vec<_>>().join(" ");
                self.append(
                    now,
                    pid,
                    &format!("previous run did not shut down cleanly ({previous})"),
                );
            }
        }
        let recent_crashes = self.recent_crashes(now);
        if recent_crashes >= CRASH_LIMIT {
            if !another_instance {
                let _ = fs::remove_file(self.marker_path());
            }
            return Startup::SafeMode { recent_crashes };
        }
        if !another_instance {
            self.write_marker(now, pid);
        }
        Startup::Normal
    }

    /// Called from the panic hook, before the process aborts.
    pub fn record_panic(&self, now: SystemTime, pid: u32, description: &str) {
        self.append(now, pid, &format!("panic: {description}"));
        let _ = fs::remove_file(self.marker_path());
    }

    /// A clean shutdown of process `pid`: its run is not a crash. A marker another
    /// instance wrote stays.
    pub fn clean_shutdown(&self, pid: u32) {
        let owner = fs::read_to_string(self.marker_path()).ok().and_then(|text| marker_pid(&text));
        if owner.is_none_or(|owner| owner == pid) {
            let _ = fs::remove_file(self.marker_path());
        }
    }

    /// Removes the marker whoever wrote it: `service stop` and `service restart`, which
    /// end the agent on purpose.
    pub fn forget_marker(&self) { let _ = fs::remove_file(self.marker_path()); }

    /// "Restart" from safe mode: forget every crash.
    pub fn clear(&self) {
        let _ = fs::remove_file(self.record_path());
        let _ = fs::remove_file(self.marker_path());
    }

    /// Crashes recorded within `CRASH_WINDOW` before `now`. An unreadable record counts as
    /// empty, a line that does not parse is skipped, and a time after `now` (the clock was
    /// set back) is ignored.
    pub fn recent_crashes(&self, now: SystemTime) -> usize {
        let now = unix_seconds(now);
        let window = CRASH_WINDOW.as_secs();
        self.read_lines()
            .iter()
            .filter_map(|line| line.split('\t').next()?.parse::<u64>().ok())
            .filter(|&at| at <= now && now - at <= window)
            .count()
    }

    fn read_lines(&self) -> Vec<String> {
        fs::read_to_string(self.record_path())
            .map(|text| text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn append(&self, now: SystemTime, pid: u32, description: &str) {
        let description: String = description
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(500)
            .collect();
        let mut lines = self.read_lines();
        lines.push(format!("{}\t{pid}\t{description}", unix_seconds(now)));
        let keep = lines.len().saturating_sub(KEPT_LINES);
        let _ = fs::create_dir_all(&self.dir);
        let _ = fs::write(self.record_path(), lines[keep..].join("\n") + "\n");
    }

    fn write_marker(&self, now: SystemTime, pid: u32) {
        let _ = fs::create_dir_all(&self.dir);
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(self.marker_path())
        {
            let _ = writeln!(file, "pid {pid} started {}", unix_seconds(now));
        }
    }
}

/// The pid in a marker written by `write_marker`.
fn marker_pid(marker: &str) -> Option<u32> {
    let mut words = marker.split_whitespace();
    (words.next() == Some("pid")).then(|| words.next()?.parse().ok()).flatten()
}

fn is_running(pid: u32) -> bool {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    let Ok(pid) = i32::try_from(pid) else { return false };
    pid > 0 && kill(Pid::from_raw(pid), None) != Err(Errno::ESRCH)
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0)
}

static INSTALLED: OnceLock<CrashGuard> = OnceLock::new();

/// Makes `guard` the one the panic hook and shutdown paths use.
pub fn install(guard: CrashGuard) -> &'static CrashGuard { INSTALLED.get_or_init(|| guard) }

/// The guard `install` set, if any.
pub fn installed() -> Option<&'static CrashGuard> { INSTALLED.get() }

/// A clean shutdown of this process, if a guard is installed.
pub fn clean_shutdown() {
    if let Some(guard) = installed() {
        guard.clean_shutdown(std::process::id());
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
    use super::*;

    fn at(seconds: u64) -> SystemTime { UNIX_EPOCH + Duration::from_secs(seconds) }

    /// Pids above macOS's limit, so no process has them.
    const GONE: u32 = 9_000_001;
    const NEXT: u32 = 9_000_002;

    fn guard() -> (tempfile::TempDir, CrashGuard) {
        let dir = tempfile::tempdir().unwrap();
        let guard = CrashGuard::new(dir.path().join("state"));
        (dir, guard)
    }

    /// One run that crashes without shutting down: its marker stays behind.
    fn crash_at(guard: &CrashGuard, seconds: u64) -> Startup { guard.start(at(seconds), GONE) }

    #[test]
    fn a_first_start_runs_normally_and_writes_the_marker() {
        let (_dir, guard) = guard();
        assert_eq!(guard.start(at(1_000), GONE), Startup::Normal);
        assert!(guard.marker_path().exists());
        assert_eq!(guard.recent_crashes(at(1_000)), 0);
    }

    #[test]
    fn a_leftover_running_marker_counts_as_a_crash() {
        let (_dir, guard) = guard();
        guard.start(at(1_000), GONE);
        assert_eq!(guard.start(at(1_020), NEXT), Startup::Normal);
        assert_eq!(guard.recent_crashes(at(1_020)), 1);
    }

    #[test]
    fn a_clean_shutdown_is_not_a_crash() {
        let (_dir, guard) = guard();
        guard.start(at(1_000), GONE);
        guard.clean_shutdown(GONE);
        guard.start(at(1_020), NEXT);
        assert_eq!(guard.recent_crashes(at(1_020)), 0);
    }

    #[test]
    fn two_crashes_run_normally() {
        let (_dir, guard) = guard();
        crash_at(&guard, 1_000);
        crash_at(&guard, 1_010);
        assert_eq!(crash_at(&guard, 1_020), Startup::Normal);
        assert_eq!(guard.recent_crashes(at(1_020)), 2);
    }

    #[test]
    fn three_crashes_within_five_minutes_start_safe_mode() {
        let (_dir, guard) = guard();
        crash_at(&guard, 1_000);
        crash_at(&guard, 1_060);
        crash_at(&guard, 1_120);
        assert_eq!(crash_at(&guard, 1_180), Startup::SafeMode { recent_crashes: 3 });
        assert!(!guard.marker_path().exists(), "safe mode leaves no marker");
    }

    #[test]
    fn three_crashes_spread_over_six_minutes_run_normally() {
        let (_dir, guard) = guard();
        crash_at(&guard, 1_000);
        crash_at(&guard, 1_180);
        crash_at(&guard, 1_360);
        // The crash recorded at 1_180 is more than five minutes before 1_540.
        assert_eq!(crash_at(&guard, 1_540), Startup::Normal);
    }

    #[test]
    fn a_running_instance_keeps_its_marker() {
        let (_dir, guard) = guard();
        // This test process is the instance that is still running.
        let running = std::process::id();
        guard.start(at(1_000), running);
        assert_eq!(guard.start(at(1_010), NEXT), Startup::Normal);
        assert_eq!(guard.recent_crashes(at(1_010)), 0, "no crash recorded");
        guard.clean_shutdown(NEXT);
        assert!(guard.marker_path().exists(), "the other instance's marker stays");
        guard.clean_shutdown(running);
        assert!(!guard.marker_path().exists());
    }

    #[test]
    fn panics_are_recorded_once_with_their_message() {
        let (_dir, guard) = guard();
        guard.start(at(1_000), GONE);
        guard.record_panic(at(1_005), GONE, "src/x.rs:1: boom\nsecond line");
        assert_eq!(guard.start(at(1_015), NEXT), Startup::Normal);
        assert_eq!(guard.recent_crashes(at(1_015)), 1);
        let record = fs::read_to_string(guard.record_path()).unwrap();
        assert!(
            record.contains("panic: src/x.rs:1: boom second line"),
            "{record}"
        );
    }

    #[test]
    fn restart_clears_the_record() {
        let (_dir, guard) = guard();
        for seconds in [1_000, 1_010, 1_020] {
            crash_at(&guard, seconds);
        }
        assert!(matches!(crash_at(&guard, 1_030), Startup::SafeMode { .. }));
        guard.clear();
        assert_eq!(guard.start(at(1_040), NEXT), Startup::Normal);
    }

    #[test]
    fn a_corrupt_record_counts_as_empty() {
        let (_dir, guard) = guard();
        fs::create_dir_all(guard.record_path().parent().unwrap()).unwrap();
        fs::write(guard.record_path(), [0xff, 0xfe, 0x00, b'\n', b'x']).unwrap();
        assert_eq!(guard.recent_crashes(at(1_000)), 0);
        fs::write(guard.record_path(), "garbage\n\t\t\nnot-a-time\t1\tx\n").unwrap();
        assert_eq!(guard.start(at(1_000), NEXT), Startup::Normal);
    }

    #[test]
    fn future_timestamps_are_ignored() {
        let (_dir, guard) = guard();
        fs::create_dir_all(guard.record_path().parent().unwrap()).unwrap();
        fs::write(guard.record_path(), "5000\t1\tx\n5001\t1\tx\n5002\t1\tx\n").unwrap();
        // The clock now reads earlier than every recorded crash.
        assert_eq!(guard.start(at(1_000), NEXT), Startup::Normal);
    }

    #[test]
    fn the_record_keeps_only_recent_lines() {
        let (_dir, guard) = guard();
        for seconds in 0..100 {
            guard.record_panic(at(seconds), 1, "x");
        }
        assert_eq!(guard.read_lines().len(), KEPT_LINES);
    }
}
