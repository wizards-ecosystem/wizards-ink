use super::super::*;
use crate::vm::code::{Mode as OperandMode, Operand, Place};

use crate::ast::{ClosureId, ItemId};
use crate::check::types::{FnId, ModuleId};
use crate::span::Span;

use super::super::super::code::{CleanupDrop, CleanupPlan, PlanKind, Writeback};

mod borrows;
mod calls;
mod cleanup;
mod flow;
mod places;

pub(super) fn body(registers: u32, params: u32, code: Vec<Op>) -> Body {
    Body {
        failure_metadata: None,
        name: "fixture".into(),
        module: ModuleId(0),
        span: Span::new(0, 0),
        site: None,
        params: vec![
            crate::vm::code::ParamDecl {
                mode: crate::vm::code::ParamMode::ByValue,
                ownership: crate::vm::code::OwnershipClass::Counted
            };
            params as usize
        ],
        captures: Vec::new(),
        registers,
        scalar: vec![false; registers as usize],
        scalar_types: vec![None; registers as usize],
        scalar_results: vec![None; code.len()],
        result_ownership: code
            .iter()
            .map(|op| {
                if op.assigned_reg().is_some() && !matches!(op, Op::Store(..)) {
                    crate::vm::code::OwnershipClass::Counted
                } else {
                    crate::vm::code::OwnershipClass::None
                }
            })
            .collect(),
        result_scalar: None,

        unwind: vec![0; code.len()],
        reuse_capacity: 0,
        copy_calls: Vec::new(),
        retires_argument: false,
        cells: Vec::new(),
        spans: vec![Span::new(0, 0); code.len()],
        code,
    }
}

pub(super) fn program(registers: u32, params: u32, code: Vec<Op>) -> Program {
    Program {
        bodies: vec![body(registers, params, code)],
        fns: vec![BodyId(0)],
        ..Program::default()
    }
}

pub(super) fn check(program: &Program) -> Result<(), ExecutionError> {
    verify(program)
}

pub(super) fn refuses(program: &Program, pc: u32) {
    assert_eq!(
        check(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(pc),
            invariant: "a register read is definitely initialized",
        })
    );
}

pub(super) fn initialized_storage_has_no_payload(program: &Program, pc: u32) {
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

pub(super) fn with_empty_path(registers: u32, params: u32, code: Vec<Op>) -> Program {
    program(registers, params, code)
}
