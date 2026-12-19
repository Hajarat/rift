//! The private CGS, SLS, SLPS, CoreDock and _AX functions, looked up by name on
//! first use instead of linked. A macOS release that drops one of them no longer
//! stops the app from launching: the first call logs the missing function and the
//! feature that needs it, and every call returns the failure value listed beside
//! the function, so that feature switches off.

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{CGError, CGImage, CGWindowID};
use objc2_foundation::NSArray;
use tracing::error;

use super::process::ProcessSerialNumber;
use super::skylight::cid_t;

/// `kCGErrorFailure`, for the functions that return their status as a plain integer.
const K_CG_ERROR_FAILURE: i32 = 1000;

const SKYLIGHT: &str = "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight\0";
/// `RTLD_DEFAULT` on macOS: search every image loaded in the process.
const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
const RTLD_LAZY: c_int = 0x1;
const RTLD_GLOBAL: c_int = 0x8;

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

/// One private function: its C name, the feature that needs it, and its address
/// once looked up (0 when this macOS does not have it).
pub struct Symbol {
    name: &'static str,
    feature: &'static str,
    address: OnceLock<usize>,
}

impl Symbol {
    /// `name` ends in a NUL byte.
    const fn new(name: &'static str, feature: &'static str) -> Self {
        Self {
            name,
            feature,
            address: OnceLock::new(),
        }
    }

    pub fn name(&self) -> &'static str { self.name.trim_end_matches('\0') }

    /// The function's address, or 0. The first call looks it up and logs a miss.
    pub fn address(&self) -> usize {
        #[cfg(test)]
        if tests::MISSING.with(|missing| missing.borrow().contains(&self.name())) {
            return 0;
        }
        *self.address.get_or_init(|| {
            let address = lookup(self.name);
            if address == 0 {
                error!(
                    symbol = self.name(),
                    feature = self.feature,
                    "this macOS lacks a private function; its feature is switched off"
                );
            }
            address
        })
    }
}

fn lookup(name: &'static str) -> usize {
    static LOADED: OnceLock<()> = OnceLock::new();
    LOADED.get_or_init(|| {
        // SAFETY: the path is a NUL-terminated constant. SkyLight is already linked
        // for the `cgs` crate, so this only makes sure it is loaded before the lookup.
        unsafe { dlopen(SKYLIGHT.as_ptr().cast(), RTLD_LAZY | RTLD_GLOBAL) };
    });
    // SAFETY: every `Symbol` name is a NUL-terminated constant.
    unsafe { dlsym(RTLD_DEFAULT, name.as_ptr().cast()) as usize }
}

/// Whether this macOS has every function of `group`. Some functions only mean
/// something together: a window iterator is read through all of the iterator
/// functions, and a missing one would read as a real answer (level 0 is an ordinary
/// window, parent 0 a top-level one). Callers check the whole group at the entry
/// point and switch the feature off when any member is missing.
pub fn has_all(group: &[&Symbol]) -> bool { group.iter().all(|symbol| symbol.address() != 0) }

/// The functions that read a window iterator.
pub static WINDOW_ITERATOR: &[&Symbol] = &[
    &symbols::SLSWindowIteratorAdvance,
    &symbols::SLSWindowIteratorGetParentID,
    &symbols::SLSWindowIteratorGetWindowID,
    &symbols::SLSWindowIteratorGetTags,
    &symbols::SLSWindowIteratorGetAttributes,
    &symbols::SLSWindowIteratorGetLevel,
    &symbols::SLSWindowIteratorGetCount,
    &symbols::SLSWindowIteratorGetAttachedWindowCount,
    &symbols::SLSWindowIteratorGetPID,
    &symbols::SLSWindowIteratorGetBounds,
    &symbols::SLSWindowIteratorCopyTitle,
    &symbols::SLSWindowIteratorGetAlpha,
    &symbols::SLSWindowIteratorGetConstraints,
];

/// Read on its own, outside [`WINDOW_ITERATOR`]: a macOS without it only loses exact
/// window corners, and the overlay falls back to its fixed corner shape.
pub static WINDOW_CORNERS: &Symbol = &symbols::SLSWindowIteratorGetCornerRadii;

/// The functions that build and run a filtered window query. Without
/// `SLSWindowQuerySetValue` a query would run with no owner, Space or tag filter.
pub static WINDOW_QUERY: &[&Symbol] = &[
    &symbols::SLSWindowQueryCreate,
    &symbols::SLSWindowQuerySetValue,
    &symbols::SLSWindowQueryRun,
    &symbols::SLSWindowQueryResultCopyWindows,
];

/// The functions that query windows by ID.
pub static WINDOW_QUERY_BY_ID: &[&Symbol] = &[
    &symbols::SLSWindowQueryWindows,
    &symbols::SLSWindowQueryResultCopyWindows,
];

/// The functions that place the menu bar and the Dock on a display. Without one of
/// them a display's usable frame would be computed with no menu bar or Dock.
pub static SCREEN_GEOMETRY: &[&Symbol] = &[
    &symbols::SLSGetMenuBarAutohideEnabled,
    &symbols::SLSGetDisplayMenubarHeight,
    &symbols::CoreDockGetAutoHideEnabled,
    &symbols::CoreDockGetOrientationAndPinning,
    &symbols::SLSGetDockRectWithReason,
    &symbols::CGSCopyBestManagedDisplayForRect,
];

/// Looks up every private function now, so that each one missing is logged once at
/// startup. Returns the missing ones.
pub fn check_all() -> Vec<&'static Symbol> {
    PRIVATE_SYMBOLS.iter().copied().filter(|symbol| symbol.address() == 0).collect()
}

macro_rules! private_functions {
    ($(
        $(#[$doc:meta])*
        [$feature:literal, $missing:expr]
        $safety:ident fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)?;
    )*) => {
        /// Every private function the app calls.
        pub static PRIVATE_SYMBOLS: &[&Symbol] = &[$(&symbols::$name),*];

        mod symbols {
            use super::Symbol;
            $(
                pub(super) static $name: Symbol =
                    Symbol::new(concat!(stringify!($name), "\0"), $feature);
            )*
        }

        $(
            private_function!($safety $(#[$doc])* [$missing] $name($($arg: $ty),*) $(-> $ret)?);
        )*
    };
}

macro_rules! private_function {
    (unsafe $(#[$doc:meta])* [$missing:expr] $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?) => {
        $(#[$doc])*
        ///
        /// # Safety
        ///
        /// The same as calling the macOS function directly.
        #[allow(non_snake_case, reason = "keeps the macOS name")]
        #[allow(clippy::too_many_arguments, reason = "keeps the macOS signature")]
        pub unsafe fn $name($($arg: $ty),*) $(-> $ret)? {
            let address = symbols::$name.address();
            if address == 0 {
                return $missing;
            }
            // SAFETY: the address was looked up by this function's exact name, and the
            // pointer type is the signature macOS gives it.
            let function = unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn($($ty),*) $(-> $ret)?>(address)
            };
            // SAFETY: the caller upholds the function's contract, as with a linked call.
            unsafe { function($($arg),*) }
        }
    };
    (safe $(#[$doc:meta])* [$missing:expr] $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?) => {
        $(#[$doc])*
        #[allow(non_snake_case, reason = "keeps the macOS name")]
        #[allow(clippy::too_many_arguments, reason = "keeps the macOS signature")]
        pub fn $name($($arg: $ty),*) $(-> $ret)? {
            let address = symbols::$name.address();
            if address == 0 {
                return $missing;
            }
            // SAFETY: the address was looked up by this function's exact name, and the
            // pointer type is the signature macOS gives it.
            let function = unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn($($ty),*) $(-> $ret)?>(address)
            };
            // SAFETY: the function takes plain values and has no preconditions.
            unsafe { function($($arg),*) }
        }
    };
}

// Each entry: [the feature that needs it, what a call returns when it is missing].
// The window iterator and query functions are only called once their whole group
// is present (`has_all`), so their values here are never read.
private_functions! {
    ["window queries", AXError::Failure]
    unsafe fn _AXUIElementGetWindow(elem: *mut AXUIElement, wid: *mut CGWindowID) -> AXError;
    ["window queries", K_CG_ERROR_FAILURE]
    unsafe fn CGSGetWindowBounds(cid: cid_t, wid: u32, frame: *mut CGRect) -> i32;
    ["WindowServer setup", CGError::Failure]
    unsafe fn CGSSetConnectionProperty(
        cid: cid_t,
        target_cid: cid_t,
        key: *mut CFString,
        value: *mut CFType,
    ) -> CGError;
    /// this does not work and we should not rely on it
    /// 0 is no Space: `key_focused_window` finds no window in it.
    ["spaces", 0]
    unsafe fn CGSGetActiveSpace(cid: c_int) -> u64;
    ["spaces", std::ptr::null_mut()]
    unsafe fn CGSCopyManagedDisplaySpaces(cid: c_int) -> *mut NSArray;
    ["spaces", 1]
    unsafe fn SLSGetSpaceManagementMode(cid: cid_t) -> c_int;
    ["spaces", 0]
    unsafe fn CGSManagedDisplayGetCurrentSpace(cid: c_int, uuid: *mut CFString) -> u64;
    ["spaces", std::ptr::null_mut()]
    unsafe fn CGSCopyBestManagedDisplayForRect(cid: c_int, rect: CGRect) -> *mut CFString;
    ["WindowServer setup", 0]
    unsafe fn SLSServerPort(zero: *mut c_void) -> u32;
    ["WindowServer setup", CGError::Failure]
    unsafe fn SLSWindowManagementBridgeSetDelegate(delegate: *mut c_void) -> CGError;
    ["batched screen updates", K_CG_ERROR_FAILURE]
    safe fn SLSDisableUpdate(cid: cid_t) -> i32;
    ["batched screen updates", K_CG_ERROR_FAILURE]
    safe fn SLSReenableUpdate(cid: cid_t) -> i32;
    ["focus", CGError::Failure]
    unsafe fn _SLPSSetFrontProcessWithOptions(
        psn: *const ProcessSerialNumber,
        wid: u32,
        mode: u32,
    ) -> CGError;
    ["focus", CGError::Failure]
    unsafe fn _SLPSGetFrontProcess(psn: *mut ProcessSerialNumber) -> CGError;
    ["focus", CGError::Failure]
    unsafe fn SLPSGetKeyFocusProcess(
        psn: *mut ProcessSerialNumber,
        fallback_flag: *mut u8,
    ) -> CGError;
    ["focus", CGError::Failure]
    unsafe fn SLPSPostEventRecordTo(psn: *const ProcessSerialNumber, bytes: *const u8) -> CGError;
    ["window queries", K_CG_ERROR_FAILURE]
    unsafe fn SLSFindWindowAndOwner(
        cid: c_int,
        zero: c_int,
        one: c_int,
        zero_again: c_int,
        screen_point: *mut CGPoint,
        window_point: *mut CGPoint,
        wid: *mut u32,
        wcid: *mut c_int,
    ) -> i32;
    ["cursor tracking", CGError::Failure]
    unsafe fn SLSGetCurrentCursorLocation(cid: cid_t, point: *mut CGPoint) -> CGError;
    ["window queries", CGError::Failure]
    unsafe fn SLSWindowIsOrderedIn(cid: cid_t, wid: u32, ordered: *mut u8) -> CGError;
    ["window notifications", K_CG_ERROR_FAILURE]
    unsafe fn SLSRegisterConnectionNotifyProc(
        cid: cid_t,
        callback: extern "C" fn(u32,
        *mut c_void,
        usize,
        *mut c_void,
        cid_t),
        event: u32,
        data: *mut c_void,
    ) -> i32;
    ["window notifications", K_CG_ERROR_FAILURE]
    unsafe fn SLSRegisterNotifyProc(
        callback: extern "C" fn(u32,
        *mut c_void,
        usize,
        *mut c_void,
        cid_t),
        event: u32,
        data: *mut c_void,
    ) -> i32;
    /// window_count must be below 1024
    ["window notifications", K_CG_ERROR_FAILURE]
    unsafe fn SLSRequestNotificationsForWindows(
        cid: cid_t,
        window_list: *const u32,
        window_count: i32,
    ) -> i32;
    ["window queries", std::ptr::null_mut()]
    unsafe fn SLSCopyWindowsWithOptionsAndTags(
        cid: c_int,
        owner: c_uint,
        spaces: *mut CFArray<CFNumber>,
        options: c_uint,
        set_tags: *mut u64,
        clear_tags: *mut u64,
    ) -> *mut CFArray<CFNumber>;
    ["spaces", std::ptr::null_mut()]
    unsafe fn SLSManagedDisplaysCopyRoleWindows(
        cid: c_int,
        display_uuids: *mut CFArray<CFString>,
        role: u64,
    ) -> *mut CFArray<CFNumber>;
    ["window queries", std::ptr::null_mut()]
    unsafe fn SLSCopyAssociatedWindows(cid: cid_t, wid: u32) -> *mut CFArray<CFNumber>;
    ["spaces", 0]
    unsafe fn SLSManagedDisplayGetCurrentSpace(cid: cid_t, uuid: *mut CFString) -> u64;
    ["menu bar and Dock geometry", std::ptr::null_mut()]
    unsafe fn SLSCopyActiveMenuBarDisplayIdentifier(cid: cid_t) -> *mut CFString;
    ["menu bar and Dock geometry", CGError::Failure]
    unsafe fn SLSSetActiveMenuBarDisplayIdentifier(
        cid: cid_t,
        uuid: *mut CFString,
        repeat_uuid: *mut CFString,
    ) -> CGError;
    /// 0 is a user desktop and 4 a fullscreen Space, so a miss returns neither: every
    /// Space then reads as unknown, and the app manages none.
    ["spaces", -1]
    unsafe fn SLSSpaceGetType(cid: cid_t, sid: u64) -> c_int;
    ["menu bar and Dock geometry", K_CG_ERROR_FAILURE]
    unsafe fn SLSGetMenuBarAutohideEnabled(cid: cid_t, enabled: *mut i32) -> i32;
    ["menu bar and Dock geometry", K_CG_ERROR_FAILURE]
    unsafe fn SLSGetDisplayMenubarHeight(did: u32, height: *mut u32) -> i32;
    ["menu bar and Dock geometry", false]
    unsafe fn CoreDockGetAutoHideEnabled() -> bool;
    ["menu bar and Dock geometry", false]
    unsafe fn CoreDockGetOrientationAndPinning(orientation: *mut i32, pinning: *mut i32) -> bool;
    /// `argument` is unused: 0.
    ["merging desktops", Default::default()]
    unsafe fn CoreDockSendNotification(notification: *mut CFString, argument: c_int);
    ["menu bar and Dock geometry", false]
    unsafe fn SLSGetDockRectWithReason(cid: cid_t, rect: *mut CGRect, reason: *mut i32) -> bool;
    ["window queries", std::ptr::null_mut()]
    unsafe fn SLSWindowQueryWindows(
        cid: c_int,
        windows: *mut CFArray<CFNumber>,
        flags: c_int,
    ) -> *mut CFType;
    ["window queries", std::ptr::null_mut()]
    unsafe fn SLSWindowQueryCreate(initial_values: *mut CFDictionary) -> *mut CFType;
    ["window queries", Default::default()]
    unsafe fn SLSWindowQuerySetValue(query: *mut CFType, key: *mut CFString, value: *mut CFType);
    ["window queries", std::ptr::null_mut()]
    unsafe fn SLSWindowQueryRun(cid: c_int, query: *mut CFType, flags: c_int) -> *mut CFType;
    ["window queries", std::ptr::null_mut()]
    unsafe fn SLSWindowQueryResultCopyWindows(query: *mut CFType) -> *mut CFType;
    ["window queries", CGError::Failure]
    unsafe fn SLSGetWindowLevel(cid: cid_t, wid: u32, level: *mut i32) -> CGError;
    ["window queries", false]
    unsafe fn SLSWindowIteratorAdvance(iterator: *mut CFType) -> bool;
    ["window queries", 0]
    unsafe fn SLSWindowIteratorGetParentID(iterator: *mut CFType) -> u32;
    ["window queries", 0]
    unsafe fn SLSWindowIteratorGetWindowID(iterator: *mut CFType) -> u32;
    ["window queries", 0]
    unsafe fn SLSWindowIteratorGetTags(iterator: *mut CFType) -> u64;
    ["window queries", 0]
    unsafe fn SLSWindowIteratorGetAttributes(iterator: *mut CFType) -> u64;
    ["window queries", 0]
    unsafe fn SLSWindowIteratorGetLevel(iterator: *mut CFType) -> c_int;
    ["window queries", 0]
    unsafe fn SLSWindowIteratorGetCount(iterator: *mut CFType) -> c_int;
    ["window queries", 0]
    unsafe fn SLSWindowIteratorGetAttachedWindowCount(iterator: *mut CFType) -> c_int;
    ["window queries", -1]
    unsafe fn SLSWindowIteratorGetPID(iterator: *mut CFType) -> c_int;
    ["window queries", CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0))]
    unsafe fn SLSWindowIteratorGetBounds(iterator: *mut CFType) -> CGRect;
    ["window queries", std::ptr::null_mut()]
    unsafe fn SLSWindowIteratorCopyTitle(iterator: *mut CFType) -> *mut CFString;
    ["window queries", 1.0]
    unsafe fn SLSWindowIteratorGetAlpha(iterator: *mut CFType) -> f32;
    /// A CFArray of four CFNumbers, one radius per corner, owned by the iterator (probe 2,
    /// macOS 27.2.1). Not in [`WINDOW_ITERATOR`]: see [`WINDOW_CORNERS`].
    ["exact window corners", std::ptr::null_mut()]
    unsafe fn SLSWindowIteratorGetCornerRadii(iterator: *mut CFType) -> *mut CFArray<CFNumber>;
    ["window queries", CGError::Failure]
    unsafe fn SLSWindowIteratorGetConstraints(
        iterator: *mut CFType,
        min: *mut CGSize,
        max: *mut CGSize,
        cur: *mut CGSize,
    ) -> CGError;
    ["window queries", CGError::Failure]
    unsafe fn SLSPackagesGetWindowConstraints(
        cid: cid_t,
        wid: u32,
        min: *mut CGSize,
        max: *mut CGSize,
        cur: *mut CGSize,
    ) -> CGError;
    ["spaces", std::ptr::null_mut()]
    unsafe fn SLSCopySpacesForWindows(
        cid: cid_t,
        selector: u32,
        windows: *mut CFArray<CFNumber>,
    ) -> *mut CFArray<CFNumber>;
    ["focus", K_CG_ERROR_FAILURE]
    unsafe fn SLSGetConnectionIDForPSN(
        cid: cid_t,
        psn: *const ProcessSerialNumber,
        out_cid: *mut c_int,
    ) -> c_int;
    ["window previews", std::ptr::null_mut()]
    unsafe fn SLSHWCaptureWindowList(
        cid: cid_t,
        window_list: *const u32,
        window_count: c_int,
        options: u32,
    ) -> *mut CFArray<CGImage>;
    ["window shadows", CGError::Failure]
    unsafe fn SLSSetWindowShadowParameters(
        cid: cid_t,
        wid: u32,
        std: f64,
        density: f64,
        x_offset: u32,
        y_offset: u32,
    ) -> CGError;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_private_function_exists_on_this_macos() {
        let missing: Vec<_> = check_all().iter().map(|symbol| symbol.name()).collect();
        assert!(missing.is_empty(), "missing private functions: {missing:?}");
    }

    thread_local! {
        /// Functions this test thread treats as missing from macOS.
        pub(super) static MISSING: std::cell::RefCell<Vec<&'static str>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    #[test]
    fn a_missing_space_type_function_reads_as_neither_kind_of_space() {
        MISSING.with(|missing| missing.borrow_mut().push("SLSSpaceGetType"));
        // A user desktop's id, a native-fullscreen Space's, and one that is no Space.
        for sid in [1, 0x4_0000_0001_u64, u64::MAX] {
            // SAFETY: the function is missing, so nothing is called.
            let kind = unsafe { SLSSpaceGetType(0, sid) };
            assert_ne!(kind, 0, "Space {sid:#x} reads as a user desktop");
            assert_ne!(kind, 4, "Space {sid:#x} reads as a fullscreen Space");
        }
        MISSING.with(|missing| missing.borrow_mut().clear());
    }

    #[test]
    fn the_corner_function_stays_outside_the_iterator_group() {
        assert!(!WINDOW_ITERATOR.iter().any(|s| s.name() == WINDOW_CORNERS.name()));
        MISSING.with(|missing| missing.borrow_mut().push(WINDOW_CORNERS.name()));
        assert!(
            has_all(WINDOW_ITERATOR),
            "the iterator still works without exact corners"
        );
        assert_eq!(WINDOW_CORNERS.address(), 0);
        MISSING.with(|missing| missing.borrow_mut().clear());
    }

    #[test]
    fn one_missing_member_switches_its_whole_group_off() {
        for group in [
            WINDOW_ITERATOR,
            WINDOW_QUERY,
            WINDOW_QUERY_BY_ID,
            SCREEN_GEOMETRY,
        ] {
            assert!(has_all(group), "this macOS has every function of the group");
            for member in group {
                MISSING.with(|missing| missing.borrow_mut().push(member.name()));
                assert!(!has_all(group), "{} is missing", member.name());
                MISSING.with(|missing| missing.borrow_mut().clear());
            }
        }
    }

    #[test]
    fn every_window_iterator_and_query_function_is_in_its_group() {
        let grouped = |name: &str, group: &[&Symbol]| group.iter().any(|s| s.name() == name);
        for symbol in PRIVATE_SYMBOLS {
            let name = symbol.name();
            if name.starts_with("SLSWindowIterator") && name != WINDOW_CORNERS.name() {
                assert!(grouped(name, WINDOW_ITERATOR), "{name}");
            }
            if name.starts_with("SLSWindowQuery") {
                assert!(
                    grouped(name, WINDOW_QUERY) || grouped(name, WINDOW_QUERY_BY_ID),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn a_missing_function_reads_as_zero() {
        static ABSENT: Symbol = Symbol::new("KerfNoSuchPrivateFunction\0", "test");
        assert_eq!(ABSENT.address(), 0);
        assert_eq!(ABSENT.address(), 0);
    }
}
