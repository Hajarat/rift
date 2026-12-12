//! SIGTERM and SIGINT end the app cleanly: launchd sends SIGTERM to stop the agent and
//! at logout. The handler removes the crash guard's running marker so the next start
//! does not count the stop as a crash, then exits.

use std::ffi::{CString, c_char, c_int};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicPtr, Ordering};

const SIGINT: c_int = 2;
const SIGTERM: c_int = 15;

unsafe extern "C" {
    fn signal(signum: c_int, handler: extern "C" fn(c_int)) -> usize;
    fn unlink(path: *const c_char) -> c_int;
    fn _exit(status: c_int) -> !;
}

/// The marker path, leaked so the handler can read it without allocating.
static MARKER: AtomicPtr<c_char> = AtomicPtr::new(std::ptr::null_mut());

extern "C" fn on_terminate(_signum: c_int) {
    let marker = MARKER.load(Ordering::Acquire);
    if !marker.is_null() {
        // SAFETY: `marker` is a leaked, NUL-terminated CString that is never freed, and
        // unlink is async-signal-safe.
        unsafe { unlink(marker) };
    }
    // SAFETY: _exit is async-signal-safe and ends the process without running Rust code.
    unsafe { _exit(0) }
}

/// Installs the handlers. `marker` is the crash guard's running marker.
pub fn remove_marker_on_terminate(marker: &Path) {
    let Ok(path) = CString::new(marker.as_os_str().as_bytes()) else {
        return;
    };
    MARKER.store(path.into_raw(), Ordering::Release);
    for signum in [SIGTERM, SIGINT] {
        // SAFETY: the handler only calls async-signal-safe functions.
        unsafe { signal(signum, on_terminate) };
    }
}
