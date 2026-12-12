//! The runtime half of the foreign boundaries: native libraries and where component artifacts are read from.

use crate::execution::FailureCause;
use crate::interp::Panic;
use crate::runtime::observations::ForeignOutcome;

#[cfg(any(windows, all(unix, not(target_family = "wasm"))))]
pub mod native;
pub mod sources;

/// The reported outcome of a foreign call or a dirty entry.
pub fn foreign_outcome<T>(result: &Result<T, Box<Panic>>) -> ForeignOutcome {
    match result {
        Ok(_) => ForeignOutcome::Returned,
        Err(panic) => match panic.cause {
            FailureCause::ResourceLimit(_) => ForeignOutcome::ResourceLimit,
            FailureCause::ComponentTrap(_) => ForeignOutcome::Trap,
            _ => ForeignOutcome::Panic,
        },
    }
}
