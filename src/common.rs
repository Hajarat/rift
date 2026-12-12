// Modified in the Hajarat/rift fork, December 2026: the crash guard module and the product constants.
pub mod collections;
pub mod config;
pub mod crash_guard;
pub mod log;
pub mod util;

pub use rift_protocol::{BUNDLE_ID, PRODUCT_NAME};
