//! The IPC fuzz target's seeds are requests the server accepts, so fuzzing starts from
//! the real format rather than from noise.

use rift_protocol::decode_request;

#[test]
fn every_ipc_seed_decodes() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/corpus/ipc_request");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        if let Err(error) = decode_request(&bytes) {
            panic!("{}: {error}", path.display());
        }
        seen += 1;
    }
    assert!(seen >= 4, "only {seen} seeds in {dir}");
}
