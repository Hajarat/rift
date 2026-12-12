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

/// Fuzz target 2's invariant: a request that decodes encodes to one that decodes to the
/// same request.
fn round_trips(payload: &[u8]) -> Result<(), serde_json::Error> {
    let Ok(request) = decode_request(payload) else {
        return Ok(());
    };
    let encoded = serde_json::to_vec(&request)?;
    let again = decode_request(&encoded).map_err(|error| error.to_string());
    assert_eq!(
        Ok(request),
        again,
        "{} re-encoded does not decode to itself",
        String::from_utf8_lossy(payload)
    );
    Ok(())
}

fn legacy_config_set(depth: usize) -> String {
    let value = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let inner = format!(r#"{{"config":{{"set":{{"key":"k","value":{value}}}}}}}"#);
    serde_json::json!({ "execute_command": { "command": inner } }).to_string()
}

#[test]
fn deeply_nested_legacy_commands_round_trip_or_are_refused() -> Result<(), serde_json::Error> {
    for depth in [1, 50, 90, 93, 94, 95, 96, 97, 110, 123, 125, 126] {
        round_trips(legacy_config_set(depth).as_bytes())?;
    }
    // A 329-byte request nested 123 deep, which used to break the re-encode.
    assert!(decode_request(legacy_config_set(123).as_bytes()).is_err());
    assert!(decode_request(legacy_config_set(50).as_bytes()).is_ok());
    Ok(())
}

#[test]
fn brackets_inside_strings_do_not_count_as_nesting() -> Result<(), serde_json::Error> {
    let key = "[".repeat(200);
    let inner = format!(r#"{{"config":{{"set":{{"key":"{key}","value":1}}}}}}"#);
    let payload = serde_json::json!({ "execute_command": { "command": inner } }).to_string();
    round_trips(payload.as_bytes())
}
