// Modified in the Hajarat/rift fork, December 2026: the private API table, the termination handler and the dictation glow's audio modules; unsafe code is allowed here.
//! Utilities for interfacing with OS-specific APIs.
#![allow(unsafe_code, reason = "FFI lives here and nowhere else in the crate")]

use objc2_core_graphics::CGError;

pub mod accessibility;
pub mod app;
pub mod app_launches;
pub mod audio_log;
pub mod audio_process;
pub mod axuielement;
pub mod border_controls;
pub mod carbon;
#[cfg(feature = "custom-event-loop")]
mod cocoa;
pub mod core_animation;

pub mod dispatch;
pub mod display_link;
pub mod enhanced_ui;
pub mod event;
pub mod event_tap;
pub mod executor;
pub(crate) mod finder_installer;
pub mod geometry;
pub mod gesture;
pub mod haptics;
pub mod hotkey;
pub mod installed_apps;
pub mod mach;
pub mod macos_defaults;
pub mod mic_meter;
pub mod observer;
pub mod overlay_panel;
pub mod power;
pub mod private_api;
pub mod process;
pub mod run_loop;
pub mod screen;
pub mod service;
pub mod skylight;
pub mod space_switch;
pub mod termination;
pub mod timer;
pub mod window_notify;
pub mod window_recovery;
pub mod window_server;

#[inline(always)]
pub fn cg_ok(err: CGError) -> Result<(), CGError> {
    if err == CGError::Success {
        Ok(())
    } else {
        Err(err)
    }
}
