// Modified in the Hajarat/rift fork, December 2026: load_any, the entry point of the config fuzz target.
// Also three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
//! Source documents are editable; runtime configs contain expanded hotkeys.
mod document;
mod legacy;
mod parse;
mod schema;
mod types;
pub use document::ConfigDocument;
pub use parse::removed_layout_warnings;
pub use schema::*;
pub use types::*;

/// Loads `text` as a config file the ways the app does: at startup and on reload
/// (`Config::parse` and `validate`), and in Settings (`ConfigDocument::load`). Fuzz
/// target 1: none of these may panic, whatever the text.
#[doc(hidden)]
pub fn load_any(text: &str) {
    if let Ok(config) = Config::parse(text) {
        let _ = config.validate();
    }
    let _ = ConfigDocument::load(text);
}
#[cfg(test)]
mod roundtrip_tests;
#[cfg(test)]
mod tests;
