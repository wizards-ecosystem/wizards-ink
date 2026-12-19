//! Wizzy Core (`docs/formal/core.md`) as an abstract machine that runs: one named rule per step,
//! with the ghost tags of `docs/formal/arguments.md` law 3 watched as it goes. It shares nothing
//! with the compiler; an elaborator outside this crate turns a checked program into its terms.

#![forbid(unsafe_code)]

pub mod files;
pub mod foreign;
pub mod host;
pub mod machine;
mod prim;
mod render;
pub mod rule;
pub mod seq;
pub mod table;
pub mod term;
pub mod value;

pub use machine::{
    Budget, Driver, HostError, HostErrorKind, HostSignal, Input, Monitor, Run, SLICE, Schedule,
    Stop, Stream, Stuck, run,
};
pub use rule::{IMPLEMENTED, Rule};
