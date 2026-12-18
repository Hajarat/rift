//! CoreAudio's view of processes and input devices, for the dictation glow: which device a
//! process records from, whether it still runs input, and which app a process belongs to.
//! Nothing here reads sound.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{CFRetained, CFString};

pub type AudioObjectId = u32;
pub type OsStatus = i32;

const SYSTEM_OBJECT: AudioObjectId = 1;
const UNKNOWN_OBJECT: AudioObjectId = 0;
const NO_ERR: OsStatus = 0;

const fn code(tag: &[u8; 4]) -> u32 { u32::from_be_bytes(*tag) }

const SCOPE_GLOBAL: u32 = code(b"glob");
const SCOPE_INPUT: u32 = code(b"inpt");
const ELEMENT_MAIN: u32 = 0;

const PROCESS_OBJECT_LIST: u32 = code(b"prs#");
const PID_TO_PROCESS: u32 = code(b"id2p");
const UID_TO_DEVICE: u32 = code(b"uidd");
const DEFAULT_INPUT_DEVICE: u32 = code(b"dIn ");
const PROCESS_DEVICES: u32 = code(b"pdv#");
const PROCESS_IS_RUNNING_INPUT: u32 = code(b"piri");
const DEVICE_UID: u32 = code(b"uid ");
const DEVICE_IS_ALIVE: u32 = code(b"livn");
const DEVICE_NOMINAL_SAMPLE_RATE: u32 = code(b"nsrt");

#[repr(C)]
pub(crate) struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

impl PropertyAddress {
    const fn new(selector: u32, scope: u32) -> Self {
        Self {
            selector,
            scope,
            element: ELEMENT_MAIN,
        }
    }
}

#[repr(C)]
pub(crate) struct AudioBuffer {
    pub channels: u32,
    pub byte_size: u32,
    pub data: *mut c_void,
}

#[repr(C)]
pub(crate) struct AudioBufferList {
    pub count: u32,
    pub buffers: [AudioBuffer; 1],
}

/// `AudioDeviceIOProc`.
pub(crate) type IoProc = unsafe extern "C" fn(
    device: AudioObjectId,
    now: *const c_void,
    input: *const AudioBufferList,
    input_time: *const c_void,
    output: *mut AudioBufferList,
    output_time: *const c_void,
    client: *mut c_void,
) -> OsStatus;

pub(crate) type IoProcId = Option<IoProc>;

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object: AudioObjectId,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        data_size: *mut u32,
    ) -> OsStatus;
    fn AudioObjectGetPropertyData(
        object: AudioObjectId,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        data_size: *mut u32,
        data: *mut c_void,
    ) -> OsStatus;
    pub(crate) fn AudioDeviceCreateIOProcID(
        device: AudioObjectId,
        proc_: IoProc,
        client: *mut c_void,
        id: *mut IoProcId,
    ) -> OsStatus;
    pub(crate) fn AudioDeviceDestroyIOProcID(device: AudioObjectId, id: IoProcId) -> OsStatus;
    pub(crate) fn AudioDeviceStart(device: AudioObjectId, id: IoProcId) -> OsStatus;
    pub(crate) fn AudioDeviceStop(device: AudioObjectId, id: IoProcId) -> OsStatus;
}

/// Reads one fixed-size property value.
fn read_value<T: Copy + Default>(
    object: AudioObjectId,
    address: PropertyAddress,
    qualifier: Option<(*const c_void, u32)>,
) -> Option<T> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    let (qualifier, qualifier_size) = qualifier.unwrap_or((std::ptr::null(), 0));
    // SAFETY: `value` is a live `T` of `size` bytes, and the qualifier, when given, points to
    // `qualifier_size` readable bytes for the duration of the call.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            qualifier_size,
            qualifier,
            &mut size,
            (&raw mut value).cast(),
        )
    };
    (status == NO_ERR && size as usize == size_of::<T>()).then_some(value)
}

/// Reads a property holding an array of object IDs.
fn read_ids(object: AudioObjectId, address: PropertyAddress) -> Option<Vec<AudioObjectId>> {
    let mut size = 0u32;
    // SAFETY: no qualifier, and `size` is a live `u32`.
    let status =
        unsafe { AudioObjectGetPropertyDataSize(object, &address, 0, std::ptr::null(), &mut size) };
    if status != NO_ERR {
        return None;
    }
    let mut ids = vec![UNKNOWN_OBJECT; size as usize / size_of::<AudioObjectId>()];
    let mut size = (ids.len() * size_of::<AudioObjectId>()) as u32;
    if size == 0 {
        return Some(ids);
    }
    // SAFETY: `ids` has room for `size` bytes, and no qualifier is passed.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            ids.as_mut_ptr().cast(),
        )
    };
    if status != NO_ERR {
        return None;
    }
    ids.truncate(size as usize / size_of::<AudioObjectId>());
    Some(ids)
}

/// Whether this macOS lists audio processes at all. Without it the glow still works from the
/// audio log, but loses the extra "stopped" signal and the process's own device.
pub fn process_list_available() -> bool {
    read_ids(
        SYSTEM_OBJECT,
        PropertyAddress::new(PROCESS_OBJECT_LIST, SCOPE_GLOBAL),
    )
    .is_some()
}

/// The CoreAudio process object of `pid`, if it has one.
fn process_object(pid: i32) -> Option<AudioObjectId> {
    let qualifier = (&raw const pid).cast::<c_void>();
    let object: AudioObjectId = read_value(
        SYSTEM_OBJECT,
        PropertyAddress::new(PID_TO_PROCESS, SCOPE_GLOBAL),
        Some((qualifier, size_of::<i32>() as u32)),
    )?;
    (object != UNKNOWN_OBJECT).then_some(object)
}

/// Whether `pid` is running audio input now. `None` when CoreAudio cannot say. Once a process
/// has recorded this can stay `true` after it stops, so only `false` means anything.
pub fn is_running_input(pid: i32) -> Option<bool> {
    let object = process_object(pid)?;
    let running: u32 = read_value(
        object,
        PropertyAddress::new(PROCESS_IS_RUNNING_INPUT, SCOPE_GLOBAL),
        None,
    )?;
    Some(running != 0)
}

/// The input devices `pid` uses, as CoreAudio reports them.
pub fn process_input_devices(pid: i32) -> Vec<AudioObjectId> {
    process_object(pid)
        .and_then(|object| read_ids(object, PropertyAddress::new(PROCESS_DEVICES, SCOPE_INPUT)))
        .unwrap_or_default()
}

/// The device with this UID, if it is connected.
pub fn device_for_uid(uid: &str) -> Option<AudioObjectId> {
    let uid = CFString::from_str(uid);
    let pointer: *const CFString = CFRetained::as_ptr(&uid).as_ptr();
    let qualifier = (&raw const pointer).cast::<c_void>();
    let device: AudioObjectId = read_value(
        SYSTEM_OBJECT,
        PropertyAddress::new(UID_TO_DEVICE, SCOPE_GLOBAL),
        Some((qualifier, size_of::<*const CFString>() as u32)),
    )?;
    (device != UNKNOWN_OBJECT).then_some(device)
}

/// The system's default input device.
pub fn default_input_device() -> Option<AudioObjectId> {
    let device: AudioObjectId = read_value(
        SYSTEM_OBJECT,
        PropertyAddress::new(DEFAULT_INPUT_DEVICE, SCOPE_GLOBAL),
        None,
    )?;
    (device != UNKNOWN_OBJECT).then_some(device)
}

/// A device's CoreAudio UID, used to key per-microphone calibration independently of the log.
pub fn device_uid(device: AudioObjectId) -> Option<String> {
    let pointer: usize = read_value(device, PropertyAddress::new(DEVICE_UID, SCOPE_GLOBAL), None)?;
    let pointer = NonNull::new(pointer as *mut CFString)?;
    // SAFETY: CoreAudio returns a +1 CFString for this property; the caller releases it.
    let uid = unsafe { CFRetained::from_raw(pointer) };
    Some(uid.to_string())
}

/// Whether the device is still connected and working.
pub fn device_is_alive(device: AudioObjectId) -> bool {
    read_value::<u32>(device, PropertyAddress::new(DEVICE_IS_ALIVE, SCOPE_GLOBAL), None)
        .is_some_and(|alive| alive != 0)
}

/// The device's sample rate, in Hz.
pub fn nominal_sample_rate(device: AudioObjectId) -> Option<f64> {
    read_value::<f64>(
        device,
        PropertyAddress::new(DEVICE_NOMINAL_SAMPLE_RATE, SCOPE_GLOBAL),
        None,
    )
    .filter(|rate| rate.is_finite() && *rate > 0.0)
}

/// Whether the process still exists.
pub fn process_exists(pid: i32) -> bool {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    matches!(kill(Pid::from_raw(pid), None), Ok(()) | Err(Errno::EPERM))
}

/// The bundle identifier a process counts as: its own, or, when it has none, that of the
/// outermost app bundle containing its executable.
pub fn bundle_id_for_pid(pid: i32) -> Option<String> {
    let own = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .and_then(|app| app.bundleIdentifier())
        .map(|id| id.to_string())
        .filter(|id| !id.trim().is_empty());
    own.or_else(|| {
        let executable = executable_path(pid)?;
        let bundle = outermost_app_bundle(&executable)?;
        super::installed_apps::bundle_identifier(&bundle)
    })
}

fn executable_path(pid: i32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0u8; nix::libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buffer` has room for the `len` bytes the call may write.
    let len =
        unsafe { nix::libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let len = usize::try_from(len).ok().filter(|len| *len > 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(
        &buffer[..len.min(buffer.len())],
    )))
}

/// The outermost `*.app` folder on the path, so a helper inside an app counts as the app.
pub(crate) fn outermost_app_bundle(executable: &Path) -> Option<PathBuf> {
    let mut found = None;
    let mut current = PathBuf::new();
    for component in executable.components() {
        current.push(component);
        if found.is_none()
            && component
                .as_os_str()
                .to_str()
                .is_some_and(|name| name.len() > 4 && name.to_ascii_lowercase().ends_with(".app"))
        {
            found = Some(current.clone());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_match_apples_four_character_codes() {
        assert_eq!(PROCESS_IS_RUNNING_INPUT, 0x7069_7269); // 'piri'
        assert_eq!(DEFAULT_INPUT_DEVICE, 0x6449_6e20); // 'dIn '
        assert_eq!(SCOPE_INPUT, 0x696e_7074); // 'inpt'
    }

    #[test]
    fn a_helper_counts_as_the_outermost_app_containing_it() {
        let helper = Path::new(
            "/Applications/Example.app/Contents/Frameworks/Example Helper.app/Contents/MacOS/Example Helper",
        );
        assert_eq!(
            outermost_app_bundle(helper),
            Some(PathBuf::from("/Applications/Example.app"))
        );
        assert_eq!(outermost_app_bundle(Path::new("/usr/bin/say")), None);
        assert_eq!(outermost_app_bundle(Path::new("/opt/.app/bin/tool")), None);
    }
}
