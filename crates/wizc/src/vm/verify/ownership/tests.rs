mod calls;
mod cleanup;
mod dictionaries;
mod holes;
mod moves;
mod source;

use crate::check::types::ModuleId;
use crate::span::Span;
use crate::vm::code::{CleanupDrop, Mode, Operand, OwnershipClass as Class, ParamDecl, Place};
use crate::vm::verify::*;

pub(super) fn fixture(
    code: Vec<Op>,
    classes: Vec<Class>,
    parameters: Vec<ParamDecl>,
    registers: u32,
) -> Program {
    Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "ownership".into(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: parameters,
            captures: Vec::new(),
            registers,
            scalar: vec![false; registers as usize],
            scalar_types: vec![None; registers as usize],
            scalar_results: vec![None; code.len()],
            result_scalar: None,
            result_ownership: classes,
            unwind: vec![0; code.len()],
            reuse_capacity: 0,
            copy_calls: Vec::new(),
            retires_argument: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        fns: vec![BodyId(0)],
        ..Program::default()
    }
}

pub(super) fn owner_plan(program: &mut Program, owners: &[(u32, Vec<Vec<u32>>)]) -> u32 {
    let index = program.cleanups.len() as u32;
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: owners
            .iter()
            .map(|(slot, moved)| CleanupDrop {
                slot: *slot,
                moved: moved.clone(),
            })
            .collect(),
        kind: PlanKind::Scope,
    });
    index
}

pub(super) fn linear_parameter() -> Vec<ParamDecl> {
    vec![ParamDecl {
        mode: ParamMode::ByValue,
        ownership: Class::Linear,
    }]
}

pub(super) fn pending_plan(program: &mut Program, active: u32, resume: u32) -> u32 {
    let mut plan = program.cleanups[active as usize].clone();
    plan.kind = PlanKind::PendingCall { resume };
    let index = program.cleanups.len() as u32;
    program.cleanups.push(plan);
    index
}

pub(super) fn refusal(program: &Program, pc: u32, invariant: &'static str) {
    assert_eq!(
        ownership::verify(program),
        Err(ExecutionError::InvalidBytecode {
            body: Some(0),
            pc: Some(pc),
            invariant
        })
    );
}

pub(super) fn source_program(source: &str) -> Program {
    let module = crate::project::analyze_source("main", "main.wzi", source.into()).unwrap();
    let modules = crate::project::with_prelude(vec![module]).unwrap();
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    crate::vm::compile(&checked, &units).unwrap()
}
