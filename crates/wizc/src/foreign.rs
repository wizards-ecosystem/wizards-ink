//! The shared spine of the two foreign boundaries: evidence, the dirty entry's check and the declaration contract.

#[cfg(not(target_family = "wasm"))]
pub mod component;
pub mod contract;
pub mod declaration;
pub mod dirty;
pub mod evidence;
