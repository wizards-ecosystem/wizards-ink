use std::path::Path;

use wizir::verify::{InvalidBytecode, verify};

use wizir::code::{
    Body, BodyId, Callee, CleanupDrop, CleanupPlan, Op, OwnershipClass, PlanKind, Program, Reg,
    Rep, Root, Type, Typing,
};
use wizir::ids::ModuleId;
use wizir::span::Span;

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
                wizir::code::ParamDecl {
                    mode: wizir::code::ParamMode::ByValue,
                    ownership: wizir::code::OwnershipClass::Counted
                };
                0
            ],
            captures: Vec::new(),
            registers: 1,
            persistent: 0,
            entry: Vec::new(),
            result: Rep::Any,
            narrowings: vec![None; code.len()],
            frames: Vec::new(),
            typing: Typing::default(),
            result_ownership: vec![OwnershipClass::None; code.len()],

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

fn verify_program(program: &Program) -> Result<(), InvalidBytecode> {
    verify(program).map(drop)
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
                    wizir::code::ParamDecl {
                        mode: wizir::code::ParamMode::ByValue,
                        ownership: wizir::code::OwnershipClass::Counted,
                    },
                );
            },
            "parameters fit the register frame",
            None,
        ),
        (
            |body| body.entry.push(Type::Owned(Rep::Int)),
            "entry types cover the parameters and persistent locals",
            None,
        ),
        (
            |body| body.spans.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.narrowings.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.result_ownership.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.result_ownership[1] = wizir::code::OwnershipClass::Linear,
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
    let mut changed = crate::vm::compile_source(DEFAULTS);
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

/// A malformed image never panics the VM: the verifier refuses it, or the VM traps where the
/// verifier cannot see a register's type.
#[test]
fn a_malformed_image_is_refused_or_traps() {
    let seeds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/wirm_image");
    for (name, image, trap) in crate::vm::malformed_image_seeds() {
        let saved = std::fs::read(seeds.join(format!("{name}.wzm"))).expect("the malformed seed");
        assert!(
            saved == image,
            "stale {name}.wzm, run cargo run -p wizc --example image_seeds"
        );
        let decoded = wizir::image::decode(&image);
        let Some(trap) = trap else {
            assert!(decoded.is_err(), "{name} verifies");
            continue;
        };
        let program = decoded.unwrap_or_else(|error| panic!("{name} is refused: {error:?}"));
        let launch = wizexec::authority::Launch::unflagged_for(&program);
        let mut driver = wizexec::runtime::SimulationDriver::with_profile(
            crate::interp::eval::TEST_SEED,
            wizexec::execution::ExecutionProfile::default(),
        );
        let outcome = crate::vm::run_compiled_main(
            &program,
            &launch,
            &mut driver,
            wizexec::execution::ExecutionProfile::default(),
        );
        assert!(outcome.failure.unwrap_or_default().contains(trap), "{name}");
    }
}

#[test]
fn inout_representation_must_match_on_entry_and_return() {
    let mut inout = crate::vm::compile_source(
        "fn reset(x: inout Int) { x = 5 }\n\
         fn main() uses io {\n var x = 1\n let y = true\n reset(&x)\n print(\"{x} {y}\")\n}\n",
    );
    assert_eq!(verify_program(&inout), Ok(()));
    let main = inout
        .bodies
        .iter()
        .find(|body| body.name == "main")
        .unwrap();
    let boolean = main
        .code
        .iter()
        .find_map(|op| match *op {
            Op::Bool(reg, true) => Some(reg),
            _ => None,
        })
        .expect("the live Boolean");
    let writebacks = main
        .code
        .iter()
        .find_map(|op| match *op {
            Op::Call(_, Callee::Fn(_), _, _, id) if id != 0 => Some(id),
            _ => None,
        })
        .expect("the inout call");
    let index = writebacks as usize;
    let original = inout.writebacks[index][0].source.place.root;
    inout.writebacks[index][0].source.place.root = Root::Local(boolean);
    assert_eq!(
        refused(&inout),
        "a writeback's source has its parameter's type"
    );
    inout.writebacks[index][0].source.place.root = original;

    let reset = inout
        .bodies
        .iter_mut()
        .find(|body| body.name == "reset")
        .unwrap();
    let (pc, reg) = reset
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Int(reg, 5) => Some((pc, reg)),
            _ => None,
        })
        .expect("the assigned integer");
    reset.code[pc] = Op::Bool(reg, true);
    assert_eq!(
        refused(&inout),
        "a return restores each inout parameter's representation"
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
    let mut program = crate::vm::compile_source(include_str!(
        "../../../tests/programs/core/a_failing_close_never_closes_its_own_argument_again.wzi"
    ));
    let close = program
        .bodies
        .iter_mut()
        .find(|body| body.retires_argument)
        .expect("a closer");
    close.retires_argument = false;
    assert_eq!(
        verify(&program)
            .expect_err("otherwise failure re-enters close")
            .invariant,
        "a resource's close retires its own argument",
    );

    for &(change, invariant) in cases {
        let mut changed = crate::vm::compile_source(SOURCE);
        assert_eq!(verify_program(&changed), Ok(()));
        let main = (0..changed.bodies().len())
            .find(|index| changed.bodies[*index].name == "main")
            .unwrap();
        change(&mut changed.bodies[main]);
        assert_eq!(refused(&changed), invariant);
    }
}
