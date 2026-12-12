//! The product's name and bundle identifier. New code takes every name, path and
//! identifier it shows or registers from these two constants, so that renaming the
//! product means changing them and nothing else.

/// The product's name, as the user sees it.
pub const PRODUCT_NAME: &str = "rift";

/// The bundle identifier: the app bundle, the launch agent label and the Mach service.
pub const BUNDLE_ID: &str = "git.acsandmann.rift";
