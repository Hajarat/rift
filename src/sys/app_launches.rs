//! Tells the dictation glow when an app starts or quits, and which apps are running, so its
//! log reader runs only while a ticked app does.
//!
//! Observes `NSWorkspace.runningApplications` via KVO rather than `didLaunchApplication` /
//! `didTerminateApplication`, because Apple documents that those notifications are not posted
//! for background or `LSUIElement` (menu bar) apps.

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, define_class, exception, msg_send};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, ns_string};

fn running_applications_key() -> &'static NSString { ns_string!("runningApplications") }

/// Bundle identifiers of the running apps.
pub fn running_bundle_ids() -> Vec<String> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter_map(|app| app.bundleIdentifier())
        .map(|id| id.to_string())
        .collect()
}

struct RunningAppsObserverIvars {
    on_change: Box<dyn Fn() + Send + Sync>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = RunningAppsObserverIvars]
    struct RunningAppsObserver;

    impl RunningAppsObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&AnyObject>,
            _context: *mut c_void,
        ) {
            (self.ivars().on_change)();
        }
    }

    unsafe impl NSObjectProtocol for RunningAppsObserver {}
);

/// Calls back whenever `NSWorkspace.runningApplications` changes (including `LSUIElement` and
/// background apps), until dropped.
pub struct AppLaunchWatch {
    workspace: Retained<NSWorkspace>,
    observer: Retained<RunningAppsObserver>,
}

impl AppLaunchWatch {
    pub fn start(on_change: impl Fn() + Send + Sync + 'static) -> Self {
        let workspace = NSWorkspace::sharedWorkspace();
        let observer = RunningAppsObserver::alloc()
            .set_ivars(RunningAppsObserverIvars { on_change: Box::new(on_change) });
        // SAFETY: `RunningAppsObserver` inherits from `NSObject` and its ivars are initialized.
        let observer: Retained<RunningAppsObserver> = unsafe { msg_send![super(observer), init] };
        // SAFETY: `observer` implements `observeValueForKeyPath:ofObject:change:context:` and
        // stays alive until `Drop` removes it from `workspace`.
        unsafe {
            let _: () = msg_send![
                &*workspace,
                addObserver: &*observer,
                forKeyPath: running_applications_key(),
                options: 0usize,
                context: std::ptr::null_mut::<c_void>()
            ];
        }
        Self { workspace, observer }
    }
}

impl Drop for AppLaunchWatch {
    fn drop(&mut self) {
        let _ = exception::catch(AssertUnwindSafe(|| {
            // SAFETY: `self.observer` was registered on `self.workspace` for this key path and
            // null context in `start`.
            unsafe {
                let _: () = msg_send![
                    &*self.workspace,
                    removeObserver: &*self.observer,
                    forKeyPath: running_applications_key(),
                    context: std::ptr::null_mut::<c_void>()
                ];
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn kvo_watch_delivers_running_applications_changes_until_dropped() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let watch = AppLaunchWatch::start(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        let workspace = NSWorkspace::sharedWorkspace();
        let key = running_applications_key();

        let notify = || {
            // SAFETY: `willChangeValueForKey:` is a standard NSObject KVO method on `workspace`.
            unsafe {
                let _: () = msg_send![&*workspace, willChangeValueForKey: key];
            }
            // SAFETY: `didChangeValueForKey:` pairs with `willChangeValueForKey:` to notify KVO observers.
            unsafe {
                let _: () = msg_send![&*workspace, didChangeValueForKey: key];
            }
        };

        notify();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        notify();
        assert_eq!(calls.load(Ordering::Relaxed), 2);

        drop(watch);
        notify();
        assert_eq!(
            calls.load(Ordering::Relaxed),
            2,
            "dropping the watch must unregister it from further KVO notifications"
        );
    }
}
