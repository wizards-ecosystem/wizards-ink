use super::super::*;
use crate::vm::code::{Mode as OperandMode, Operand, Place};

use crate::check::types::{FnId, ModuleId};
use crate::span::Span;

use super::super::super::code::{CleanupDrop, CleanupPlan, PlanKind, Writeback};

mod calls;
mod cells;
mod dependencies;
mod owners;

pub(super) const STALE: &str = "a borrowed slot retains its original live owner";
pub(super) const OWNED: &str = "an owning operation has an owned slot";
pub(super) const ESCAPE: &str = "a returned borrow outlives its frame";

pub(super) fn body(registers: u32, params: u32, code: Vec<Op>) -> Body {
    Body {
        failure_metadata: None,
        name: "borrow fixture".into(),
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

pub(super) fn program(bodies: Vec<Body>) -> Program {
    Program {
        fns: (0..bodies.len() as u32).map(BodyId).collect(),
        bodies,
        ..Program::default()
    }
}

pub(super) fn check(program: &Program) -> Result<(), ExecutionError> {
    verify(program)
}

pub(super) fn refuses(program: &Program, body: u32, pc: u32, invariant: &'static str) {
    assert_eq!(
        check(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(body),
            pc: Some(pc),
            invariant,
        })
    );
}

pub(super) fn drop_slot(slot: Reg) -> CleanupDrop {
    CleanupDrop {
        slot,
        moved: Vec::new(),
    }
}

pub(super) fn scope(entries: Vec<CleanupDrop>) -> CleanupPlan {
    CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries,
        kind: PlanKind::Scope,
    }
}

pub(super) fn returning_caller(target: u32) -> Body {
    body(
        4,
        0,
        vec![
            Op::Int(0, 1),
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Call(2, Callee::Fn(FnId(target)), 1, 1, 0),
            Op::Unit(3),
            Op::Assign(
                3,
                Operand {
                    place: Place {
                        root: Root::Local(2),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Return(3),
        ],
    )
}
