//! The bytecode backend: compile the typed AST once, then run it.
//!
//! The VM and the tree-walker are two backends over one meaning. The spec plus
//! the decided designs define what a program does; a backend only changes how
//! fast it does it ([docs/design/compiler-architecture.md]). That pledge is
//! kept by a differential gate, not by hope: every corpus program and every
//! semantics probe must produce byte-identical output on both.

pub mod code;
mod compile;
pub mod exec;

use std::io::Write;

use crate::check::Checked;
use crate::interp::{ModuleUnit, TestOutcome, render_panic};

pub use code::Program;
pub use compile::compile;
pub use exec::Vm;

/// Runs `fn main()` on the VM. `Err` is a rendered panic report.
///
/// `seed` fixes every draw `std.random` makes; scheduling is deterministic
/// already, so a seeded program is reproducible from it
/// ([ADR-0030](../../../../docs/decisions/0030-deterministic-simulation.md)).
pub fn run_main(
    checked: &Checked,
    units: &[ModuleUnit],
    args: Vec<String>,
    seed: u64,
    out: &mut dyn Write,
) -> Result<(), String> {
    let entry = checked.entry;
    let Some(main) = checked.main_fn() else {
        return Err(format!(
            "error: `{}` has no `fn main()`",
            units[entry.0 as usize - crate::check::world::STD_MODULES].path
        ));
    };
    let program = compile(checked, units);
    let mut vm = Vm::new(&program, checked, args, seed, out);
    match vm.call_named_fn(main) {
        Ok(_) => Ok(()),
        Err(panic) => Err(render_panic(&panic, units)),
    }
}

/// Runs the selected `test` blocks on the VM.
pub fn run_tests(
    checked: &Checked,
    units: &[ModuleUnit],
    seed: u64,
    filter: Option<&str>,
) -> TestOutcome {
    let program = compile(checked, units);
    let mut tests = Vec::new();
    for index in crate::interp::selected(checked, filter) {
        let name = checked.world.tests[index].name.clone();
        let mut captured = Vec::new();
        let mut vm = Vm::new(&program, checked, Vec::new(), seed, &mut captured);
        let failure = match vm.call_test(index) {
            Ok(()) => None,
            Err(panic) => Some(render_panic(&panic, units)),
        };
        tests.push(crate::interp::TestRun {
            name,
            output: String::from_utf8_lossy(&captured).into_owned(),
            failure,
        });
    }
    TestOutcome { tests }
}
