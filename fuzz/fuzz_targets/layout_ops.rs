//! Target 4: random sequences of layout operations on each kept layout.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(violation) = rift_wm::layout_engine::property::run(data) {
        panic!("{violation}");
    }
});
