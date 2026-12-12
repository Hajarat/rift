// Modified in the Hajarat/rift fork, December 2026: reasons on its allow attributes, for the lint gates.
#![allow(stable_features, reason = "older toolchains need the feature gates")]
#![allow(non_upper_case_globals, reason = "mirrors Apple constant names")]

pub mod actor;
pub mod common;
pub mod ipc;
pub mod layout_engine;
pub mod model;
pub mod sys;
pub mod ui;
