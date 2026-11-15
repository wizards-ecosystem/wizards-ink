//! The shared spine of the two foreign boundaries: evidence, the dirty entry's check and the declaration contract.

pub mod binding;
#[cfg(not(target_family = "wasm"))]
pub mod component;
pub mod contract;
pub mod declaration;
pub mod dirty;
pub mod evidence;
#[cfg(any(windows, all(unix, not(target_family = "wasm"))))]
pub mod native;
pub mod sources;
