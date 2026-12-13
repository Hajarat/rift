//! Target 2: any bytes a client sends the Mach IPC server. Whatever decodes must
//! encode back to a request that decodes the same.
#![no_main]

use libfuzzer_sys::fuzz_target;
use rift_protocol::decode_request;

fuzz_target!(|data: &[u8]| {
    let Ok(request) = decode_request(data) else { return };
    let encoded = serde_json::to_vec(&request).expect("a decoded request encodes");
    let again = decode_request(&encoded).expect("an encoded request decodes");
    assert_eq!(request, again);
});
