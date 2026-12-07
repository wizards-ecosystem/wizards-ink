//! The runtime half of the foreign boundaries: native libraries and where component artifacts are read from.

#[cfg(any(windows, all(unix, not(target_family = "wasm"))))]
pub mod native;
pub mod sources;
