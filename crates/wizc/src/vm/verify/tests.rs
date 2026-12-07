use super::{InvalidBytecode, verify};

use crate::check::MainAbi;
use crate::check::types::ModuleId;
use crate::check::world::Close;
use crate::project;
use crate::span::Span;
use crate::vm::code::{Body, BodyId, Callee, CleanupDrop, CleanupPlan, Op, PlanKind, Program, Reg};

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
            persistent: 0,
            scalar: vec![false],
            scalar_types: vec![None],
            scalar_results: vec![None; code.len()],
            block_fields: vec![false; code.len()],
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

fn verify_program(program: &Program) -> Result<(), InvalidBytecode> {
    verify(program)
}

fn scope_plan(slot: Reg) -> CleanupPlan {
    CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop::intact(slot, true)],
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
        Err(InvalidBytecode { invariant, .. }) => invariant,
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
            Err(InvalidBytecode {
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
            Err(InvalidBytecode {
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

const BOUND: &str = "interface Area {\n fn area(value: Self) -> Int\n}\n\
     struct Square {\n side: Int\n}\n\
     struct Rect {\n width: Int\n height: Int\n}\n\
     conform Square to Area {\n fn area(value: Square) -> Int {\n value.side * value.side\n }\n}\n\
     conform Rect to Area {\n fn area(value: Rect) -> Int {\n value.width * value.height\n }\n}\n\
     fn total<T: Area>(value: T) -> Int {\n value.area()\n}\n\
     fn main() uses io {\n print(\"{total(Square(side: 2)) + total(Rect(width: 2, height: 3))}\")\n}\n";

const SUPERVISED: &str = "fn flaky() -> Int {\n panic(\"always\")\n}\n\
     fn five(n: Int) -> Int {\n n + 3\n}\n\
     fn main() uses io {\n print(\"{five(2)}\")\n match supervise restart(limit: 2) {\n flaky()\n } {\n\
     Ok(value) => print(\"{value}\")\n Err(fault) => print(fault.summary())\n }\n}\n";

const RESOURCE: &str = "resource Handle {\n id: Int\n}\n\
     fn close(h: Handle) uses io {\n match h {\n Handle(id: id) => print(\"closed {id}\")\n }\n}\n\
     fn main() uses io {\n let h = Handle(id: 1)\n print(\"{h.id}\")\n}\n";

type Change = fn(&mut Program);

/// The images an image seed holds: each is refused by the verifier, or, where the verifier
/// cannot see a register's type, verifies and traps with the named message.
fn malformed_images() -> Vec<(&'static str, Vec<u8>, Option<&'static str>)> {
    const DICTIONARY: Option<&str> = Some("invalid WIR dictionary for a bound call");
    const SUPERVISE: Option<&str> = Some("invalid WIR operand for `supervise`");
    let changes: [(&str, &str, Change, Option<&str>); 12] = [
        (
            "bound_conformance_negative",
            BOUND,
            |program| dictionary_ints(program, -1),
            DICTIONARY,
        ),
        (
            "bound_slots_out_of_range",
            BOUND,
            |program| program.conformance_slots.fill(99),
            DICTIONARY,
        ),
        ("bound_dictionary_int", BOUND, dictionary_int, DICTIONARY),
        (
            "supervise_closure_read_after",
            SUPERVISED,
            |program| read_after(program, false),
            None,
        ),
        (
            "supervise_policy_read_after",
            SUPERVISED,
            |program| read_after(program, true),
            None,
        ),
        (
            "supervise_policy_int",
            SUPERVISED,
            |program| policy_as(program, Policy::Int),
            None,
        ),
        (
            "supervise_policy_without_fields",
            SUPERVISED,
            |program| policy_as(program, Policy::WithoutFields),
            None,
        ),
        (
            "supervise_policy_negative",
            SUPERVISED,
            |program| policy_as(program, Policy::Limit(-1)),
            SUPERVISE,
        ),
        ("supervise_closure_int", SUPERVISED, closure_int, None),
        ("cleanup_skips_a_resource", RESOURCE, skip_resources, None),
        (
            "main_passes_caps_to_no_parameter",
            RESOURCE,
            |program| program.main.as_mut().unwrap().abi = MainAbi::RootCaps,
            None,
        ),
        ("close_takes_no_parameter", RESOURCE, close_main, None),
    ];
    changes
        .into_iter()
        .map(|(name, source, change, trap)| {
            let mut program = compile_source(source);
            change(&mut program);
            (name, crate::vm::image::encode(&program).unwrap(), trap)
        })
        .collect()
}

fn dictionary_ints(program: &mut Program, value: i64) {
    for body in &mut program.bodies {
        let tuples: Vec<Reg> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Tuple(_, start, 1) => Some(*start),
                _ => None,
            })
            .collect();
        for op in &mut body.code {
            if let Op::Int(reg, _) = *op
                && tuples.contains(&reg)
            {
                *op = Op::Int(reg, value);
            }
        }
    }
}

fn dictionary_int(program: &mut Program) {
    for body in &mut program.bodies {
        let dictionaries: Vec<Reg> = body
            .code
            .iter()
            .filter_map(|op| match op {
                Op::Call(_, Callee::Bound(dictionary, _), ..) => Some(*dictionary),
                _ => None,
            })
            .collect();
        for op in &mut body.code {
            if let Op::Load(reg, _) = *op
                && dictionaries.contains(&reg)
            {
                *op = Op::Int(reg, 7);
            }
        }
    }
}

/// `main`'s supervise instruction, its pc and its closure and policy registers.
fn supervised(program: &mut Program) -> (&mut Body, usize, Reg, Reg) {
    let body = program
        .bodies
        .iter_mut()
        .find(|body| &*body.name == "main")
        .unwrap();
    let (pc, closure, policy) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Supervise(_, closure, Some(policy)) => Some((pc, closure, policy)),
            _ => None,
        })
        .unwrap();
    (body, pc, closure, policy)
}

fn read_after(program: &mut Program, policy_read: bool) {
    let (body, pc, closure, policy) = supervised(program);
    let Op::IsVariant(dst, _, id, variant) = body.code[pc + 1] else {
        panic!("a supervise result is matched next");
    };
    let read = if policy_read { policy } else { closure };
    body.code[pc + 1] = Op::IsVariant(dst, read, id, variant);
}

/// Each change keeps the instruction's kind, so its failure probes still match.
#[derive(Clone, Copy)]
enum Policy {
    Int,
    WithoutFields,
    Limit(i64),
}

fn policy_as(program: &mut Program, policy: Policy) {
    if let Policy::Int = policy {
        let five = program
            .bodies
            .iter()
            .position(|body| &*body.name == "five")
            .unwrap();
        let five = crate::check::types::FnId(
            program
                .fns
                .iter()
                .position(|body| body.0 as usize == five)
                .unwrap() as u32,
        );
        let (body, pc, _, policy) = supervised(program);
        let at = body.code[..pc]
            .iter()
            .rposition(|op| matches!(*op, Op::Call(dst, Callee::Fn(_), ..) if dst == policy))
            .unwrap();
        let Op::Call(dst, _, start, count, writebacks) = body.code[at] else {
            unreachable!("matched as a call")
        };
        body.code[at] = Op::Call(dst, Callee::Fn(five), start, count, writebacks);
        return;
    }
    let body = program
        .bodies
        .iter_mut()
        .find(|body| &*body.name == "restart")
        .unwrap();
    let at = body
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Struct(_), ..)))
        .unwrap();
    let Op::Call(dst, callee, start, _, writebacks) = body.code[at] else {
        unreachable!("matched as a call")
    };
    match policy {
        Policy::Int => unreachable!("handled above"),
        Policy::WithoutFields => body.code[at] = Op::Call(dst, callee, start, 0, writebacks),
        Policy::Limit(limit) => {
            let writer = body.code[..at]
                .iter()
                .rposition(|op| op.assigned_reg() == Some(start))
                .unwrap();
            body.code[writer] = Op::Int(start, limit);
        }
    }
}

fn closure_int(program: &mut Program) {
    let (body, pc, closure, _) = supervised(program);
    let at = body.code[..pc]
        .iter()
        .rposition(|op| matches!(*op, Op::Closure(dst, ..) if dst == closure))
        .unwrap();
    body.code[at] = Op::Int(closure, 1);
}

fn skip_resources(program: &mut Program) {
    for drop in program
        .cleanups
        .iter_mut()
        .flat_map(|plan| &mut plan.entries)
    {
        drop.holds_resource = false;
    }
}

fn close_main(program: &mut Program) {
    let main = program.main.unwrap().function;
    for info in &mut program.world.structs {
        if let Some(Close::Fn(_)) = info.close {
            info.close = Some(Close::Fn(main));
        }
    }
}

/// A malformed image never panics the VM: the verifier refuses it, or the VM traps where the
/// verifier cannot see a register's type.
#[test]
fn a_malformed_image_is_refused_or_traps() {
    for (name, image, trap) in malformed_images() {
        let decoded = crate::vm::image::decode(&image);
        let Some(trap) = trap else {
            assert!(decoded.is_err(), "{name} verifies");
            continue;
        };
        let program = decoded.unwrap_or_else(|error| panic!("{name} is refused: {error:?}"));
        let launch = crate::authority::Launch::unflagged_for(&program);
        let mut driver = crate::runtime::SimulationDriver::with_profile(
            crate::interp::eval::TEST_SEED,
            crate::execution::ExecutionProfile::default(),
        );
        let outcome = crate::vm::run_compiled_main(
            &program,
            &launch,
            &mut driver,
            crate::execution::ExecutionProfile::default(),
        );
        assert!(outcome.failure.unwrap_or_default().contains(trap), "{name}");
    }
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
