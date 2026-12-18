//! Tells the dictation glow when an app starts or quits, and which apps are running, so its
//! log reader runs only while a ticked app does.

use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidLaunchApplicationNotification,
    NSWorkspaceDidTerminateApplicationNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue};

/// Bundle identifiers of the running apps.
pub fn running_bundle_ids() -> Vec<String> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter_map(|app| app.bundleIdentifier())
        .map(|id| id.to_string())
        .collect()
}

/// Calls back on the main thread whenever an app launches or quits, until dropped.
pub struct AppLaunchWatch {
    center: Retained<NSNotificationCenter>,
    observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

impl AppLaunchWatch {
    pub fn start(on_change: impl Fn() + 'static) -> Self {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        let on_change = Rc::new(on_change);
        let queue = NSOperationQueue::mainQueue();
        // SAFETY: AppKit's notification names are immutable constants.
        let launched = unsafe { NSWorkspaceDidLaunchApplicationNotification };
        // SAFETY: as above.
        let terminated = unsafe { NSWorkspaceDidTerminateApplicationNotification };
        let observers = [launched, terminated]
            .into_iter()
            .map(|name| {
                let on_change = on_change.clone();
                let block = RcBlock::new(move |_: NonNull<NSNotification>| on_change());
                // SAFETY: the block runs on the main queue only, which is the thread that
                // owns `on_change`; AppKit copies the block and keeps it until the observer
                // is removed.
                unsafe {
                    center.addObserverForName_object_queue_usingBlock(
                        Some(name),
                        None,
                        Some(&queue),
                        &block,
                    )
                }
            })
            .collect();
        Self { center, observers }
    }
}

impl Drop for AppLaunchWatch {
    fn drop(&mut self) {
        for observer in &self.observers {
            // SAFETY: each observer was returned by this centre's block registration.
            unsafe { self.center.removeObserver(observer.as_ref()) };
        }
    }
}
