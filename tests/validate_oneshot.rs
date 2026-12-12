//! `rift --validate` is a one-shot check: it never starts the crash guard or safe mode,
//! so it leaves no running marker or crash record and always exits.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Runs `rift --validate` with `home` as HOME; its exit code, or None if it ran for
/// 30 s and had to be killed.
fn validate(home: &Path, config: &Path) -> Option<i32> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rift"))
        .arg("--validate")
        .arg("--config")
        .arg(config)
        .env("HOME", home)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[test]
fn validate_leaves_no_marker_and_always_exits() {
    let home = tempfile::tempdir().unwrap();
    let state = home
        .path()
        .join("Library/Application Support")
        .join(rift_wm::common::PRODUCT_NAME);

    let bad = home.path().join("bad.toml");
    std::fs::write(&bad, "not = [toml").unwrap();
    assert_eq!(
        validate(home.path(), &bad),
        Some(1),
        "a bad config prints its error and exits 1"
    );

    let good = home.path().join("good.toml");
    std::fs::write(&good, "").unwrap();
    for run in 1..=4 {
        let code = validate(home.path(), &good);
        assert!(code.is_some(), "run {run} never exited");
    }
    // No running marker, crash record or anything else of the crash guard's.
    let left: Vec<_> = std::fs::read_dir(&state)
        .map(|entries| {
            entries.filter_map(|entry| entry.ok()).map(|entry| entry.file_name()).collect()
        })
        .unwrap_or_default();
    assert!(
        left.is_empty(),
        "--validate left {left:?} in {}",
        state.display()
    );
}
