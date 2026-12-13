//! Target 3: any CGEvent data blob the space switcher decodes.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(error) = rift_wm::sys::space_switch::cgevent_data_round_trip(data) {
        panic!("{error}");
    }
});
