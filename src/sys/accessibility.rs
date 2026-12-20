// Modified in the Hajarat/rift fork, December 2026: returns instead of exiting directly so the
// binary can run clean shutdown; cgs 0.5.10 menu wiring and documented unsafe blocks.
use std::cell::Cell;
use std::ffi::{CStr, c_void};
use std::rc::Rc;
use std::time::{Duration, Instant};

use cgs::Ui;
use cgs::menu::{Menu, MenuItem, StatusItem};
use nix::libc::{RTLD_DEFAULT, dlsym};
use objc2::rc::autoreleasepool;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, class, msg_send};
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSEventMask, NSWorkspace};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSProcessInfo, NSString, NSURL};
use once_cell::sync::Lazy;
use tracing::info;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;

    static kAXTrustedCheckOptionPrompt: *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: *const c_void;
    static kCFBooleanFalse: *const c_void;
}

const AX_POLL_INTERVAL: Duration = Duration::from_secs(1);
const ACCESSIBILITY_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

static IS_MACOS_27_3_OR_NEWER: Lazy<bool> = Lazy::new(|| {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    version_is_at_least(version.majorVersion, version.minorVersion, 27, 3)
});

#[derive(Clone, Copy)]
struct TargetAllAppsOption {
    key: usize,
    value: usize,
}

// Resolve the macOS 27.3 constants at runtime so builds made with older SDKs
// compile and run cleanly on earlier macOS versions.
static TARGET_ALL_APPS_OPTION: Lazy<Option<TargetAllAppsOption>> = Lazy::new(|| {
    if !*IS_MACOS_27_3_OR_NEWER {
        return None;
    }
    Some(TargetAllAppsOption {
        key: resolve_ax_string_constant(c"kAXTrustedCheckOptionTargetBundleIdentifier")?,
        value: resolve_ax_string_constant(c"kAXTrustedCheckTargetAllApplications")?,
    })
});

fn version_is_at_least(major: isize, minor: isize, req_major: isize, req_minor: isize) -> bool {
    (major, minor) >= (req_major, req_minor)
}

fn resolve_ax_string_constant(name: &CStr) -> Option<usize> {
    // SAFETY: `name` is NUL-terminated; `ApplicationServices` is linked directly
    // into this binary so `dlsym(RTLD_DEFAULT, ...)` locates its exported
    // `const CFStringRef` symbol if available on the running macOS version.
    let slot = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
    if slot.is_null() {
        return None;
    }
    // SAFETY: `slot` is a non-null address returned by `dlsym` for an exported `const CFStringRef`.
    let value = unsafe { *(slot.cast::<*const c_void>()) };
    (!value.is_null()).then_some(value as usize)
}

fn ax_is_trusted_with_options(prompt: bool) -> bool {
    // SAFETY: `ApplicationServices` exports `kAXTrustedCheckOptionPrompt` for the process lifetime.
    let prompt_key = unsafe { kAXTrustedCheckOptionPrompt };
    let prompt_val = if prompt {
        // SAFETY: `CoreFoundation` exports `kCFBooleanTrue` for the process lifetime.
        unsafe { kCFBooleanTrue }
    } else {
        // SAFETY: `CoreFoundation` exports `kCFBooleanFalse` for the process lifetime.
        unsafe { kCFBooleanFalse }
    };

    autoreleasepool(|_| {
        let mut keys: [*mut AnyObject; 2] = [prompt_key as *mut AnyObject, std::ptr::null_mut()];
        let mut vals: [*mut AnyObject; 2] = [prompt_val as *mut AnyObject, std::ptr::null_mut()];
        let mut count = 1usize;

        if let Some(target_all) = TARGET_ALL_APPS_OPTION.as_ref() {
            keys[1] = target_all.key as *mut AnyObject;
            vals[1] = target_all.value as *mut AnyObject;
            count = 2;
        }

        // SAFETY: `keys` and `vals` hold `count` valid Core Foundation object pointers for this call.
        let dict: *mut AnyObject = unsafe {
            msg_send![
                class!(NSDictionary),
                dictionaryWithObjects: vals.as_ptr(),
                forKeys:              keys.as_ptr(),
                count:                count
            ]
        };

        // SAFETY: `dict` is a valid `CFDictionaryRef` created in the surrounding autorelease pool.
        unsafe { AXIsProcessTrustedWithOptions(dict.cast()) }
    })
}

#[inline]
fn ax_is_trusted() -> bool { ax_is_trusted_with_options(false) }

fn permission_instructions(is_macos_27_3: bool) -> &'static str {
    if is_macos_27_3 {
        "Rift needs macOS permission to move windows. Add Rift in System Settings > Privacy & Security > System & App Protection Override."
    } else {
        "Rift needs accessibility permission. Enable it in System Settings > Privacy & Security > Accessibility."
    }
}

fn show_accessibility_permission_prompt(mtm: MainThreadMarker) {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(
        "Rift needs macOS permission to move windows.",
    ));
    alert.setInformativeText(&NSString::from_str(
        "Please add 'Rift' to the list in 'System & App Protection Override'.\n\n\
         NOTE: Rift will effectively be able to control the computer on your behalf. \
         macOS will rightfully warn you that this is a powerful permission.\n\n\
         Rift does not read or transmit your personal data — it only uses this permission \
         to manage windows. It is up to you to decide whether you trust Rift.",
    ));
    alert.addButtonWithTitle(&NSString::from_str("Open System Settings"));
    alert.addButtonWithTitle(&NSString::from_str("Close"));

    NSApplication::sharedApplication(mtm).activate();

    if alert.runModal() == NSAlertFirstButtonReturn
        && let Some(url) = NSURL::URLWithString(&NSString::from_str(ACCESSIBILITY_SETTINGS_URL))
    {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// Prompts for the Accessibility permission if it is missing and waits while pumping
/// AppKit events until granted (`true`) or the user quits from the menu bar item (`false`).
pub fn ensure_accessibility_permission(mtm: MainThreadMarker) -> bool {
    if ax_is_trusted() {
        return true;
    }

    let is_macos_27_3 = *IS_MACOS_27_3_OR_NEWER;
    info!("Accessibility permission is not granted; prompting user for permission now.");
    println!("{}", permission_instructions(is_macos_27_3));

    let ui = Ui::new(mtm);
    let prompt_requested = Rc::new(Cell::new(true));
    let quit_requested = Rc::new(Cell::new(false));
    let prompt_flag = prompt_requested.clone();
    let quit_flag = quit_requested.clone();
    let menu = Menu::new(&ui)
        .item(
            MenuItem::new(&ui, "Rift needs macOS permission to move windows").on_click(move || {
                prompt_flag.set(true);
            }),
        )
        .separator()
        .item(MenuItem::new(&ui, "Quit Rift").on_click(move || {
            quit_flag.set(true);
        }));

    let status_item = StatusItem::new(&ui);
    status_item.set_title("Rift");
    status_item.ns_status_item().setMenu(Some(menu.ns_menu()));
    status_item.ns_status_item().setVisible(true);

    let app = NSApplication::sharedApplication(mtm);
    let mut next_poll = Instant::now();
    loop {
        if quit_requested.get() {
            drop(status_item);
            drop(menu);
            return false;
        }

        let prompt = prompt_requested.replace(false);
        if prompt || Instant::now() >= next_poll {
            if ax_is_trusted_with_options(prompt) {
                info!("Accessibility permission granted");
                return true;
            }
            // macOS 27.3 no longer shows the system accessibility prompt itself.
            if prompt && is_macos_27_3 {
                show_accessibility_permission_prompt(mtm);
                if ax_is_trusted() {
                    info!("Accessibility permission granted");
                    return true;
                }
            }
            next_poll = Instant::now() + AX_POLL_INTERVAL;
        }

        let wait_secs = next_poll.saturating_duration_since(Instant::now()).as_secs_f64();
        autoreleasepool(|_| {
            let deadline = NSDate::dateWithTimeIntervalSinceNow(wait_secs);
            // SAFETY: Called on the main thread (`mtm` guarantees main-thread execution) with valid
            // AppKit event mask, run loop mode, and deadline objects.
            let event = unsafe {
                app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&deadline),
                    NSDefaultRunLoopMode,
                    true,
                )
            };
            if let Some(event) = event {
                app.sendEvent(&event);
                app.updateWindows();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::CFString;

    use super::*;

    #[test]
    fn macos_27_3_version_check() {
        assert!(!version_is_at_least(15, 6, 27, 3));
        assert!(!version_is_at_least(26, 4, 27, 3));
        assert!(!version_is_at_least(27, 0, 27, 3));
        assert!(!version_is_at_least(27, 2, 27, 3));
        assert!(version_is_at_least(27, 3, 27, 3));
        assert!(version_is_at_least(27, 4, 27, 3));
        assert!(version_is_at_least(28, 0, 27, 3));
    }

    #[test]
    fn resolves_target_all_apps_constants_on_macos_27_3() {
        if *IS_MACOS_27_3_OR_NEWER {
            let option = TARGET_ALL_APPS_OPTION
                .as_ref()
                .expect("macOS 27.3+ should export target-all-applications AX constants");
            // SAFETY: `option.key` was loaded from the exported `CFStringRef` symbol on macOS 27.3+.
            let key = unsafe { &*(option.key as *const CFString) };
            // SAFETY: `option.value` was loaded from the exported `CFStringRef` symbol on macOS 27.3+.
            let value = unsafe { &*(option.value as *const CFString) };
            assert_eq!(key.to_string(), "AXTrustedCheckOptionTargetBundleIdentifier");
            assert_eq!(value.to_string(), "*");
        } else {
            assert!(TARGET_ALL_APPS_OPTION.is_none());
        }
    }

    #[test]
    fn ax_trusted_poll_succeeds() { let _ = ax_is_trusted(); }

    #[test]
    fn permission_instructions_reflect_macos_version() {
        assert!(permission_instructions(true).contains("System & App Protection Override"));
        assert!(permission_instructions(false).contains("Accessibility"));
    }
}
