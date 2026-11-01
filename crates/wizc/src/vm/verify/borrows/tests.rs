mod calls;
mod cells;
mod dependencies;
mod owners;

use crate::check::types::FnId;
use crate::span::Span;
use crate::vm::code::{CleanupDrop, CleanupPlan, Mode, Operand, Place, PlanKind, Writeback};
use crate::vm::verify::tests::fixture_body;
use crate::vm::verify::*;

pub(super) const STALE: &str = "a borrowed slot retains its original live owner";
pub(super) const OWNED: &str = "an owning operation has an owned slot";
pub(super) const ESCAPE: &str = "a returned borrow outlives its frame";

pub(super) fn body(registers: u32, params: u32, code: Vec<Op>) -> Body {
    fixture_body("borrow fixture", registers, params, code)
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
                    mode: Mode::Borrow,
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
                    mode: Mode::Copy,
                },
            ),
            Op::Return(3),
        ],
    )
}
