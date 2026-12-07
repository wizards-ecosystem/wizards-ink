//! The shared spine of the two foreign boundaries: evidence and the declaration contract.

pub mod binding;
#[cfg(not(target_family = "wasm"))]
pub mod component;
pub mod contract;
pub mod declaration;
pub mod evidence;
#[cfg(any(windows, all(unix, not(target_family = "wasm"))))]
pub use wizexec::foreign::native;
pub use wizexec::foreign::sources;
