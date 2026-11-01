mod borrows;
mod calls;
mod cleanup;
mod flow;
mod places;

use crate::ast::{ClosureId, ItemId};
use crate::check::types::{FnId, ModuleId};
use crate::span::Span;
use crate::vm::code::{CleanupDrop, CleanupPlan, Mode, Operand, Place, PlanKind, Writeback};
use crate::vm::verify::tests::fixture_body;
use crate::vm::verify::*;

fn body(registers: u32, params: u32, code: Vec<Op>) -> Body {
    fixture_body("fixture", registers, params, code)
}

fn program(registers: u32, params: u32, code: Vec<Op>) -> Program {
    Program {
        bodies: vec![body(registers, params, code)],
        fns: vec![BodyId(0)],
        ..Program::default()
    }
}

fn check(program: &Program) -> Result<(), ExecutionError> {
    verify(program)
}

fn refuses(program: &Program, pc: u32) {
    assert_eq!(
        check(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(pc),
            invariant: "a register read is definitely initialized",
        })
    );
}

fn initialized_storage_has_no_payload(program: &Program, pc: u32) {
    assert_eq!(initialization::verify(program), Ok(()));
    assert_eq!(
        check(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(pc),
            invariant: "ownership reads an available place",
        })
    );
}

fn with_empty_path(registers: u32, params: u32, code: Vec<Op>) -> Program {
    program(registers, params, code)
}
