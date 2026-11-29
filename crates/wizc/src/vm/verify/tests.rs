use super::*;

use crate::check::types::ModuleId;
use crate::project;
use crate::span::Span;
use crate::vm::code::CleanupDrop;

const DEFAULTS: &str = "fn pick<T>(xs: List<T>, extra: T? = None) -> Int {\n\
     let count = fn(ys: List<T>) -> Int { ys.len() }\n\
     count(xs)\n\
     }\n\
     fn wrap<U>(xs: List<U>) -> Int {\n pick(xs)\n}\n\
     fn main() {\n let _ = pick([1])\n let _ = wrap([2])\n}\n";

fn program(code: Vec<Op>) -> Program {
    Program {
        bodies: vec![Body {
            failure_metadata: None,
            name: "main".into(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            params: vec![
                crate::vm::code::ParamDecl {
                    mode: crate::vm::code::ParamMode::ByValue,
                    ownership: crate::vm::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers: 1,
            scalar: vec![false],
            scalar_types: vec![None],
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
            retires_argument: false,
            shadows: Vec::new(),
            shadow_start: 0,
            shadow_end: 0,
            shadow_cleanups: Vec::new(),
            holds_copies: false,
            holds_channels: false,
            cells: Vec::new(),
            spans: vec![Span::new(0, 0); code.len()],
            code,
        }],
        fns: vec![BodyId(0)],
        ..Program::default()
    }
}

fn compile_source(source: &str) -> Program {
    let module = project::analyze_source("main", "main.wzi", source.into()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let modules = project::with_prelude(vec![module]).unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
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
    crate::vm::compile(&checked, &units).expect("checked source has structural bytecode")
}

fn verify_program(program: &Program) -> Result<(), ExecutionError> {
    verify(program)
}

fn scope_plan(slot: Reg) -> CleanupPlan {
    CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop {
            slot,
            moved: Vec::new(),
        }],
        kind: PlanKind::Scope,
    }
}

fn pending_plan(resume: u32) -> CleanupPlan {
    CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: Vec::new(),
        kind: PlanKind::PendingCall { resume },
    }
}

fn refused(program: &Program) -> &'static str {
    match verify_program(program) {
        Err(ExecutionError::InvalidBytecode { invariant, .. }) => invariant,
        other => panic!("{other:?}"),
    }
}

#[test]
fn refuses_malformed_plan_tables_beside_valid_plans() {
    type Change = fn(&mut Program);
    let cases: &[(Change, &str, Option<u32>, Option<u32>)] = &[
        (
            |program| program.bodies[0].unwind.clear(),
            "instruction plans align with code",
            Some(0),
            None,
        ),
        (
            |program| program.bodies[0].unwind[1] = 2,
            "an instruction names an existing plan",
            Some(0),
            Some(1),
        ),
        (
            |program| program.cleanups[0] = scope_plan(0),
            "plan entry zero is the empty scope plan",
            None,
            None,
        ),
        (
            |program| program.cleanups[0] = pending_plan(0),
            "plan entry zero is the empty scope plan",
            None,
            None,
        ),
        (
            |program| program.cleanups[1] = pending_plan(1),
            "a resume plan is a scope plan",
            Some(0),
            Some(0),
        ),
        (
            |program| program.cleanups[1] = pending_plan(2),
            "a resume plan names an existing plan",
            Some(0),
            Some(0),
        ),
        (
            |program| program.cleanups[1] = scope_plan(1),
            "a plan slot lies within its frame",
            Some(0),
            Some(0),
        ),
        (
            |program| {
                program.cleanups.push(scope_plan(1));
                program.cleanups[1] = pending_plan(2);
            },
            "a plan slot lies within its frame",
            Some(0),
            Some(0),
        ),
    ];
    for &(change, invariant, body, pc) in cases {
        let mut program = program(vec![Op::Unit(0), Op::Return(0)]);
        program.cleanups.push(pending_plan(0));
        program.bodies[0].unwind[0] = 1;
        assert_eq!(verify_program(&program), Ok(()));
        change(&mut program);
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body,
                pc,
                invariant,
            })
        );
    }
}

#[test]
fn refuses_misaligned_body_metadata_without_execution() {
    type Change = fn(&mut Body);
    let cases: &[(Change, &str, Option<u32>)] = &[
        (
            |body| {
                body.params.resize(
                    2,
                    crate::vm::code::ParamDecl {
                        mode: crate::vm::code::ParamMode::ByValue,
                        ownership: crate::vm::code::OwnershipClass::Counted,
                    },
                );
            },
            "parameters fit the register frame",
            None,
        ),
        (
            |body| body.scalar.clear(),
            "register metadata covers the frame",
            None,
        ),
        (
            |body| body.scalar_types.clear(),
            "register metadata covers the frame",
            None,
        ),
        (
            |body| body.spans.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.scalar_results.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.result_ownership.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.result_ownership[1] = crate::vm::code::OwnershipClass::Linear,
            "non-results and scalar results have no ownership",
            Some(1),
        ),
        (
            |body| body.cells.push(1),
            "a register lies within its frame",
            None,
        ),
    ];
    for &(change, invariant, pc) in cases {
        let mut program = program(vec![Op::Unit(0), Op::Return(0)]);
        assert_eq!(verify_program(&program), Ok(()));
        change(&mut program.bodies[0]);
        assert_eq!(
            verify_program(&program),
            Err(ExecutionError::InvalidBytecode {
                body: Some(0),
                pc,
                invariant,
            })
        );
    }
}

#[test]
fn a_call_window_past_the_register_range_is_refused() {
    let mut changed = compile_source(DEFAULTS);
    let main = (0..changed.bodies().len())
        .find(|index| changed.bodies[*index].name == "main")
        .unwrap();
    let call = changed.bodies[main]
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(..)))
        .expect("main calls with a default");
    let Op::Call(dst, callee, _, _, writebacks) = changed.bodies[main].code[call] else {
        unreachable!()
    };
    changed.bodies[main].code[call] = Op::Call(dst, callee, u32::MAX, 2, writebacks);
    assert_eq!(
        refused(&changed),
        "an operand window fits the register frame"
    );
}

#[test]
fn refuses_what_an_engine_would_trust() {
    const SOURCE: &str = "struct P {\n    a: Int\n    b: Int\n}\n\nfn main() uses io {\n    let p = P(a: 1, b: 2)\n    var x = 1.5\n    while x < 3.0 {\n        x = x + 1.0\n    }\n    print(\"{p.a} {x}\")\n}\n";
    type Change = fn(&mut Body);
    let cases: &[(Change, &str)] = &[
        (
            |body| {
                for op in &mut body.code {
                    if let Op::Float(dst, _) = *op {
                        *op = Op::Float(dst, f64::NAN);
                    }
                }
            },
            "a Float literal is finite",
        ),
        (
            |body| {
                let end = body.code.len() as u32;
                for op in &mut body.code {
                    if let Op::Jump(_) = *op {
                        *op = Op::Jump(end);
                    }
                }
            },
            "a branch names an instruction",
        ),
        (
            |body| {
                for op in &mut body.code {
                    if let Op::Call(dst, callee @ Callee::Builtin(_), start, count, writebacks) =
                        *op
                    {
                        *op = Op::Call(dst, callee, start, count - 1, writebacks);
                    }
                }
            },
            "a builtin call supplies every parameter",
        ),
        (
            |body| {
                for op in &mut body.code {
                    if let Op::Call(dst, callee @ Callee::Struct(_), start, count, writebacks) = *op
                    {
                        *op = Op::Call(dst, callee, start, count - 1, writebacks);
                    }
                }
            },
            "a struct constructor supplies every field",
        ),
    ];
    for &(change, invariant) in cases {
        let mut changed = compile_source(SOURCE);
        assert_eq!(verify_program(&changed), Ok(()));
        let main = (0..changed.bodies().len())
            .find(|index| changed.bodies[*index].name == "main")
            .unwrap();
        change(&mut changed.bodies[main]);
        assert_eq!(refused(&changed), invariant);
    }
}
