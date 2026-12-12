//! The crash guard (foundation spec, appendix D).
//!
//! At startup the app writes a running marker and deletes it on a clean shutdown. A
//! marker still there at the next start means the previous run crashed, whatever
//! killed it (a panic, a segfault, an Objective-C exception, SIGKILL), and one line
//! goes into the crash record. The panic hook writes its own line, with the message,
//! and removes the marker so the crash is not counted twice. Three crashes within
//! five minutes start the app in safe mode, where it neither tiles nor hides
//! anything, so launchd cannot restart a crashing app forever.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::common::PRODUCT_NAME;
use crate::sys::process;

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
    /// is still running (the same pid and start time) belongs to another instance: it is
    /// no crash, and it stays. Crash lines dated after `now` (the clock went back) are
    /// dropped, so they cannot count once the clock catches up.
    pub fn start(&self, now: SystemTime, pid: u32) -> Startup {
        self.prune(now);
        let marker = fs::read_to_string(self.marker_path()).ok();
        let another_instance = marker
            .as_deref()
            .and_then(Owner::parse)
            .is_some_and(|owner| owner.pid != pid && owner.is_running());
        if let Some(previous) = marker.filter(|_| !another_instance) {
            let previous = previous.split_whitespace().collect::<Vec<_>>().join(" ");
            self.append(
                now,
                pid,
                &format!("previous run did not shut down cleanly ({previous})"),
            );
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

    /// Whether the running marker is process `pid`'s own. Only its owner removes it.
    pub fn owns_marker(&self, pid: u32) -> bool {
        fs::read_to_string(self.marker_path())
            .ok()
            .as_deref()
            .and_then(Owner::parse)
            .is_some_and(|owner| owner.is(pid))
    }

    /// Called from the panic hook, before the process aborts.
    pub fn record_panic(&self, now: SystemTime, pid: u32, description: &str) {
        self.append(now, pid, &format!("panic: {description}"));
        if self.owns_marker(pid) {
            let _ = fs::remove_file(self.marker_path());
        }
    }

    /// A clean shutdown of process `pid`: its run is not a crash. A marker another
    /// instance wrote stays; one that cannot be read goes.
    pub fn clean_shutdown(&self, pid: u32) {
        let Ok(text) = fs::read_to_string(self.marker_path()) else {
            return;
        };
        if Owner::parse(&text).is_none_or(|owner| owner.is(pid)) {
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
    /// empty, a line that does not parse is skipped, and a time after `now` is ignored.
    pub fn recent_crashes(&self, now: SystemTime) -> usize {
        let now = unix_seconds(now);
        let window = CRASH_WINDOW.as_secs();
        self.lines_until(now)
            .iter()
            .filter_map(|line| line_time(line))
            .filter(|&at| now - at <= window)
            .count()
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

    /// Rewrites the record without the lines `lines_until` leaves out.
    fn prune(&self, now: SystemTime) {
        let Ok(text) = fs::read_to_string(self.record_path()) else {
            return;
        };
        let kept = self.lines_until(unix_seconds(now));
        if kept.len() != text.lines().count() {
            self.write_record(&kept);
        }
    }

    fn append(&self, now: SystemTime, pid: u32, description: &str) {
        let description: String = description
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(500)
            .collect();
        let now = unix_seconds(now);
        let mut lines = self.lines_until(now);
        lines.push(format!("{now}\t{pid}\t{description}"));
        self.write_record(&lines);
    }

    fn write_record(&self, lines: &[String]) {
        let keep = lines.len().saturating_sub(KEPT_LINES);
        let _ = fs::create_dir_all(&self.dir);
        let text = lines[keep..].iter().map(|line| format!("{line}\n")).collect::<String>();
        let _ = fs::write(self.record_path(), text);
    }

    /// The marker names this process by pid and start time. Without a start time (no
    /// such process), the time the guard started stands in.
    fn write_marker(&self, now: SystemTime, pid: u32) {
        let started = process::start_time(pid).unwrap_or_else(|| unix_seconds(now) * 1_000_000);
        let _ = fs::create_dir_all(&self.dir);
        let _ = fs::write(self.marker_path(), format!("pid {pid} started {started}\n"));
    }
}

/// The process a marker names: "pid <pid> started <microseconds since 1970>".
struct Owner {
    pid: u32,
    started: u64,
}

impl Owner {
    fn parse(marker: &str) -> Option<Self> {
        match marker.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["pid", pid, "started", started] => Some(Self {
                pid: pid.parse().ok()?,
                started: started.parse().ok()?,
            }),
            _ => None,
        }
    }

    /// The named process still runs: a process has the pid and started at that time. A
    /// reused pid belongs to a process that started later.
    fn is_running(&self) -> bool { process::start_time(self.pid) == Some(self.started) }

    /// The marker is process `pid`'s. A process whose start time cannot be read is
    /// matched by pid alone.
    fn is(&self, pid: u32) -> bool {
        self.pid == pid && process::start_time(pid).is_none_or(|started| started == self.started)
    }
}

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
        assert_eq!(guard.lines_until(u64::MAX).len(), KEPT_LINES);
    }

    /// Some process that is not the app and holds a stale marker's pid.
    struct Unrelated(std::process::Child);

    impl Drop for Unrelated {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn unrelated_process() -> Unrelated {
        Unrelated(std::process::Command::new("sleep").arg("120").spawn().unwrap())
    }

    /// A marker left by a run that died; its pid now names `pid`.
    fn stale_marker(guard: &CrashGuard, pid: u32) {
        fs::create_dir_all(guard.marker_path().parent().unwrap()).unwrap();
        fs::write(guard.marker_path(), format!("pid {pid} started 900\n")).unwrap();
    }

    const DEAD: [u32; 4] = [9_000_011, 9_000_012, 9_000_013, 9_000_014];

    #[test]
    fn a_reused_pid_does_not_hide_the_previous_crash() {
        let (_dir, guard) = guard();
        let other = unrelated_process();
        stale_marker(&guard, other.0.id());
        assert_eq!(guard.start(at(1_000), DEAD[0]), Startup::Normal);
        assert_eq!(
            guard.recent_crashes(at(1_000)),
            1,
            "the leftover marker is a crash"
        );
        let marker = fs::read_to_string(guard.marker_path()).unwrap();
        assert!(
            marker.starts_with(&format!("pid {} ", DEAD[0])),
            "this run owns the marker: {marker:?}"
        );
    }

    #[test]
    fn a_crash_loop_after_a_reused_pid_still_reaches_safe_mode() {
        let (_dir, guard) = guard();
        let other = unrelated_process();
        stale_marker(&guard, other.0.id());
        // The run that left the stale marker crashed, then two runs that die: the third
        // start has seen three crashes.
        assert_eq!(guard.start(at(1_000), DEAD[0]), Startup::Normal);
        assert_eq!(guard.start(at(1_010), DEAD[1]), Startup::Normal);
        assert_eq!(
            guard.start(at(1_020), DEAD[2]),
            Startup::SafeMode { recent_crashes: 3 }
        );
    }

    #[test]
    fn a_marker_naming_pid_1_does_not_switch_the_guard_off() {
        let (_dir, guard) = guard();
        stale_marker(&guard, 1);
        for (i, pid) in DEAD.iter().enumerate() {
            guard.start(at(1_000 + 10 * i as u64), *pid);
        }
        assert!(guard.recent_crashes(at(1_030)) >= 3, "four runs died");
    }

    #[test]
    fn a_second_instance_neither_owns_nor_removes_the_first_instances_marker() {
        let (_dir, guard) = guard();
        let first = std::process::id();
        assert_eq!(guard.start(at(1_000), first), Startup::Normal);
        assert!(guard.owns_marker(first));
        assert_eq!(guard.start(at(1_010), NEXT), Startup::Normal);
        // rift.rs installs the SIGTERM and SIGINT handler only for the marker's owner.
        assert!(
            !guard.owns_marker(NEXT),
            "the second instance must not get the handler"
        );
        guard.record_panic(at(1_020), NEXT, "src/x.rs:1: boom");
        assert!(
            guard.marker_path().exists(),
            "its panic keeps the first instance's marker"
        );
        guard.clean_shutdown(NEXT);
        assert!(guard.marker_path().exists());
    }

    #[test]
    fn future_lines_do_not_count_once_the_clock_catches_up() {
        let (_dir, guard) = guard();
        fs::create_dir_all(guard.record_path().parent().unwrap()).unwrap();
        fs::write(guard.record_path(), "5000\t1\tx\n5001\t1\tx\n5002\t1\tx\n").unwrap();
        let mut pid = NEXT;
        for now in [1_000, 2_000, 3_000, 4_000] {
            assert_eq!(guard.start(at(now), pid), Startup::Normal, "start at {now}");
            guard.clean_shutdown(pid);
            pid += 1;
        }
        assert_eq!(guard.start(at(5_100), pid), Startup::Normal);
        assert_eq!(guard.recent_crashes(at(5_100)), 0);
    }
}
