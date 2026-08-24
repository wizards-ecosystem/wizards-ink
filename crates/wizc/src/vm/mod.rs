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
use crate::check::world::ValueDef;
use crate::interp::{ModuleUnit, TestOutcome, render_panic};

pub use code::Program;
pub use compile::compile;
pub use exec::Vm;

/// Runs `fn main()` on the VM. `Err` is a rendered panic report.
pub fn run_main(
    checked: &Checked,
    units: &[ModuleUnit],
    args: Vec<String>,
    out: &mut dyn Write,
) -> Result<(), String> {
    let entry = checked.entry;
    let Some(ValueDef::Fn(main)) = checked.world.module(entry).values.get("main").cloned() else {
        return Err(format!(
            "error: `{}` has no `fn main()`",
            units[entry.0 as usize - crate::check::world::STD_MODULES].path
        ));
    };
    let program = compile(checked, units);
    let mut vm = Vm::new(&program, checked, args, out);
    match vm.call_named_fn(main) {
        Ok(_) => Ok(()),
        Err(panic) => Err(render_panic(&panic, units)),
    }
}

/// Runs every `test` block on the VM.
pub fn run_tests(checked: &Checked, units: &[ModuleUnit], out: &mut dyn Write) -> TestOutcome {
    let program = compile(checked, units);
    let mut outcome = TestOutcome {
        passed: Vec::new(),
        failed: Vec::new(),
    };
    for index in 0..checked.world.tests.len() {
        let name = checked.world.tests[index].name.clone();
        let mut vm = Vm::new(&program, checked, Vec::new(), out);
        match vm.call_test(index) {
            Ok(()) => outcome.passed.push(name),
            Err(panic) => outcome.failed.push((name, render_panic(&panic, units))),
        }
    }
    outcome
}
