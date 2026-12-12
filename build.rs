// Modified in the Hajarat/rift fork, December 2026: the crate licence list for Settings >
// Licenses; git runs without optional locks.
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    // No optional locks: `git diff` would otherwise refresh the index, which this build
    // script watches, and every later cargo run would build the crate again.
    let output = Command::new("git").env("GIT_OPTIONAL_LOCKS", "0").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Settings > Licenses lists the crates in the build. `RIFT_LICENSES_JSON` names the
/// report `cargo about generate --format json` wrote; this keeps the licence texts and
/// the crates that use each. Without a report the list is empty, unless
/// `RIFT_REQUIRE_LICENSES=1`, which the release build sets, makes that an error.
fn licences(out_dir: &std::path::Path) -> Result<(), String> {
    println!("cargo:rerun-if-env-changed=RIFT_LICENSES_JSON");
    println!("cargo:rerun-if-env-changed=RIFT_REQUIRE_LICENSES");
    let required = std::env::var("RIFT_REQUIRE_LICENSES").is_ok_and(|value| value == "1");
    let mut list = Vec::new();
    if let Some(path) = std::env::var_os("RIFT_LICENSES_JSON").map(std::path::PathBuf::from) {
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        let report: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| format!("{} is not JSON: {error}", path.display()))?;
        for licence in report["licenses"].as_array().into_iter().flatten() {
            let mut crates: Vec<String> = licence["used_by"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|used| {
                    let krate = &used["crate"];
                    Some(format!(
                        "{} {}",
                        krate["name"].as_str()?,
                        krate["version"].as_str()?
                    ))
                })
                .collect();
            crates.sort();
            crates.dedup();
            list.push(serde_json::json!({
                "name": licence["name"],
                "text": licence["text"],
                "crates": crates,
            }));
        }
        list.sort_by_key(|licence| (licence["name"].to_string(), licence["crates"].to_string()));
    }
    if required && list.is_empty() {
        return Err("RIFT_REQUIRE_LICENSES=1, but RIFT_LICENSES_JSON gave no licences".into());
    }
    let json = serde_json::to_string(&list).map_err(|error| error.to_string())?;
    std::fs::write(out_dir.join("licenses.json"), json).map_err(|error| error.to_string())
}

fn main() {
    for path in ["--git-dir", "--git-common-dir"] {
        if let Some(dir) = git(&["rev-parse", path]) {
            for entry in ["HEAD", "refs", "packed-refs", "index"] {
                println!("cargo:rerun-if-changed={dir}/{entry}");
            }
        }
    }
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=Cargo.lock");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=crates");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();

    let plist = std::fs::read_to_string("assets/Info.plist")
        .unwrap()
        .replace("@VERSION@", &version);
    std::fs::write(
        std::path::Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("Info.plist"),
        plist,
    )
    .unwrap();

    let release_tag = format!("v{version}");
    let tagged = git(&["tag", "--points-at", "HEAD"])
        .is_some_and(|tags| tags.lines().any(|tag| tag == release_tag || tag == version));
    let dirty = git(&["diff", "HEAD", "--quiet"]).is_none();
    let display_version = if (tagged && !dirty)
        || git(&["rev-parse", "--is-inside-work-tree"]).is_none()
    {
        version
    } else {
        let commit = git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_else(|| "unknown".into());
        format!("{version}+{commit}{}", if dirty { ".dirty" } else { "" })
    };
    println!("cargo:rustc-env=RIFT_VERSION={display_version}");
    if let Some(out_dir) = std::env::var_os("OUT_DIR")
        && let Err(error) = licences(std::path::Path::new(&out_dir))
    {
        println!("cargo::error={error}");
    }
    println!("cargo:rustc-link-search=framework=/System/Library/PrivateFrameworks");

    println!("cargo:rustc-link-lib=framework=SkyLight");
    println!("cargo:rustc-link-lib=framework=CoreFoundation");
    println!("cargo:rustc-link-lib=framework=IOKit");
    println!("cargo:rustc-link-lib=framework=MultitouchSupport");
    println!("cargo:rustc-link-lib=framework=Carbon");
}
