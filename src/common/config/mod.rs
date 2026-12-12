// Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag.
//! Source documents are editable; runtime configs contain expanded hotkeys.
mod document;
mod parse;
mod schema;
mod types;
pub use document::ConfigDocument;
pub use parse::removed_layout_warnings;
pub use schema::*;
pub use types::*;
#[cfg(test)]
mod tests;
