// Modified in the Hajarat/rift fork, December 2026: start_time for the crash guard; reasons on
// its allow attributes, for the lint gates.
use objc2_core_graphics::CGError;

use super::app::pid_t;
use crate::sys::cg_ok;

/// When process `pid` started, in microseconds since 1970, or None when no process has
/// that pid or its information cannot be read. A pid and its start time name one
/// process: a pid alone may since belong to another.
pub fn start_time(pid: u32) -> Option<u64> {
    use nix::libc::{PROC_PIDTBSDINFO, c_int, proc_bsdinfo, proc_pidinfo};
    let pid = c_int::try_from(pid).ok()?;
    let size = c_int::try_from(size_of::<proc_bsdinfo>()).ok()?;
    let mut info = std::mem::MaybeUninit::<proc_bsdinfo>::zeroed();
    // SAFETY: the buffer is one proc_bsdinfo of `size` bytes, which PROC_PIDTBSDINFO fills.
    let read = unsafe { proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    if read != size {
        return None;
    }
    // SAFETY: proc_pidinfo wrote all `size` bytes, and zeroed memory is a valid value too.
    let info = unsafe { info.assume_init() };
    info.pbi_start_tvsec.checked_mul(1_000_000)?.checked_add(info.pbi_start_tvusec)
}

pub struct ProcessInfo {
    pub is_xpc: bool,
}

impl ProcessInfo {
    pub fn for_pid(pid: pid_t) -> Result<Self, CGError> {
        let psn = ProcessSerialNumber::for_pid(pid)?;

        let mut info = ProcessInfoRec::default();
        info.processInfoLength = size_of::<ProcessInfoRec>() as _;
        cg_ok(unsafe { GetProcessInformation(&psn, &mut info) })?;

        Ok(Self {
            is_xpc: info.processType.to_be_bytes() == *b"XPC!",
        })
    }
}

type FourCharCode = u32;
type OSType = FourCharCode;

#[allow(dead_code, reason = "fields mirror the system structure")]
#[allow(non_snake_case, reason = "mirrors the Carbon field names")]
#[repr(C, packed(2))]
#[derive(Default)]
struct ProcessInfoRec {
    processInfoLength: u32,
    processName: *const u8,
    processNumber: ProcessSerialNumber,
    processType: u32,
    processSignature: OSType,
    processMode: u32,
    processLocation: *const u8,
    processSize: u32,
    processFreeMem: u32,
    processLauncher: ProcessSerialNumber,
    processLaunchDate: u32,
    processActiveTime: u32,
    processAppRef: *const u8,
}
const _: () = if size_of::<ProcessInfoRec>() != 72 {
    panic!("unexpected size")
};

#[repr(C)]
#[derive(Default)]
pub struct ProcessSerialNumber {
    high: u32,
    low: u32,
}

impl ProcessSerialNumber {
    pub(super) fn for_pid(pid: pid_t) -> Result<Self, CGError> {
        let mut psn = ProcessSerialNumber::default();
        cg_ok(unsafe { GetProcessForPID(pid, &mut psn) })?;
        Ok(psn)
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    // Deprecated in macOS 10.9.
    fn GetProcessForPID(pid: pid_t, psn: *mut ProcessSerialNumber) -> CGError;

    // Deprecated in macOS 10.9.
    fn GetProcessInformation(psn: *const ProcessSerialNumber, info: *mut ProcessInfoRec)
    -> CGError;
}
