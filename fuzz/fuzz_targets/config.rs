//! Target 1: any text loaded as config.toml, at startup, on reload and in Settings.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        rift_wm::common::config::load_any(text);
    }
});
