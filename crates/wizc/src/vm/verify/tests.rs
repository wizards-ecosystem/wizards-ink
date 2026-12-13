use wizir::verify::{InvalidBytecode, verify};

use wizir::code::{
    Body, BodyId, Callee, CleanupDrop, CleanupPlan, Op, OwnershipClass, PlanKind, Program, Reg,
    Root, Type, TypeId, Types, Typing,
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
    let mut types = Types::default();
    let any = types.any();
    Program {
        types,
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
            result: any,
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
            |body| body.entry.push(Type::Owned(TypeId(0))),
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
    let mut changed = crate::vm::seeds::compile_source(DEFAULTS);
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
    for (name, image, trap) in crate::vm::seeds::malformed_image_seeds() {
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
    let mut inout = crate::vm::seeds::compile_source(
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
        "a call's argument has its parameter's type"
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
        "a return restores each inout parameter's type"
    );
}

fn body_named<'program>(program: &'program mut Program, name: &str) -> &'program mut Body {
    program
        .bodies
        .iter_mut()
        .find(|body| body.name == name)
        .unwrap_or_else(|| panic!("no body {name}"))
}

/// The integer literal `value` becomes a Float: a value of another type in the same register.
fn float_for(body: &mut Body, value: i64) {
    let op = body
        .code
        .iter_mut()
        .find(|op| matches!(op, Op::Int(_, written) if *written == value))
        .unwrap_or_else(|| panic!("no literal {value}"));
    let Op::Int(reg, _) = *op else { unreachable!() };
    *op = Op::Float(reg, 0.5);
}

type Mutation = fn(&mut Program);

#[test]
fn every_route_to_a_mistyped_register_is_refused() {
    let rows: &[(&str, &str, Mutation, Option<&str>)] = &[
        (
            "A: a function value's parameter is covariant",
            "fn apply<T>(f: fn(T) -> Int, x: T) -> Int {\n f(x)\n}\n\
             fn main() uses io {\n let k = 2\n print(\"{apply(fn(n: Int) -> Int { n + k }, 3)}\")\n}\n",
            |program| float_for(body_named(program, "main"), 3),
            None,
        ),
        (
            "B: a channel is covariant",
            "fn feed<T: Transfer>(c: Channel<T>, v: T) {\n c.send(v)\n}\n\
             fn main() uses io {\n let c: Channel<Int> = channel(1)\n feed(c, 2)\n print(\"{c.receive()}\")\n}\n",
            |program| float_for(body_named(program, "main"), 2),
            None,
        ),
        (
            "C: an inout place takes back another type",
            "fn reset<T>(x: inout T, y: T) {\n x = y\n}\n\
             fn main() uses io {\n var n = 1\n reset(&n, 5)\n print(\"{n}\")\n}\n",
            |program| float_for(body_named(program, "main"), 5),
            None,
        ),
        (
            "D: a path write is untyped",
            "fn main() uses io {\n var xs = [1, 2]\n xs[0] = 5\n print(\"{xs[0]}\")\n}\n",
            |program| float_for(body_named(program, "main"), 5),
            None,
        ),
        (
            "D: a capture store is untyped",
            "fn call_now(f: fn()) {\n f()\n}\n\
             fn main() uses io {\n var n = 1\n call_now(fn() { n = 2 })\n print(\"{n}\")\n}\n",
            |program| float_for(body_named(program, "fn(..)"), 2),
            None,
        ),
        (
            "D: a map key is untyped",
            "fn main() uses io {\n var m = [1: 10]\n m[2] = 20\n print(\"{m.len()}\")\n}\n",
            |program| float_for(body_named(program, "main"), 2),
            None,
        ),
        (
            "E: a narrowing is a downcast",
            "fn id<T>(x: T) -> T {\n x\n}\n\
             fn main() uses io {\n let s = id(5)\n print(\"{s}\")\n}\n",
            |program| {
                let float = program.types.intern(wizir::code::Shape::Float);
                let main = body_named(program, "main");
                let call = main
                    .code
                    .iter()
                    .position(|op| matches!(op, Op::Call(_, Callee::Fn(_), ..)))
                    .expect("the call of id");
                main.narrowings[call] = Some(float);
            },
            None,
        ),
        (
            "F: a bound call's arm takes another conformance's type",
            crate::vm::seeds::BOUND,
            |program| {
                let main = body_named(program, "main");
                let conformances: Vec<usize> = main
                    .code
                    .iter()
                    .enumerate()
                    .filter_map(|(pc, op)| match op {
                        Op::Tuple(_, start, 1) => main.code[..pc]
                            .iter()
                            .rposition(|op| matches!(op, Op::Int(reg, _) if reg == start)),
                        _ => None,
                    })
                    .collect();
                let [square, rect] = conformances[..] else {
                    panic!("two dictionaries")
                };
                let (Op::Int(reg, _), Op::Int(_, other)) = (main.code[square], main.code[rect])
                else {
                    unreachable!()
                };
                main.code[square] = Op::Int(reg, other);
            },
            None,
        ),
    ];
    for &(name, source, mutate, refusal) in rows {
        let mut program = crate::vm::seeds::compile_source(source);
        assert_eq!(verify_program(&program), Ok(()), "{name} before");
        mutate(&mut program);
        let outcome = verify_program(&program).err().map(|error| error.invariant);
        assert_eq!(outcome, refusal, "{name}");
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
    let mut program = crate::vm::seeds::compile_source(include_str!(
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
        let mut changed = crate::vm::seeds::compile_source(SOURCE);
        assert_eq!(verify_program(&changed), Ok(()));
        let main = (0..changed.bodies().len())
            .find(|index| changed.bodies[*index].name == "main")
            .unwrap();
        change(&mut changed.bodies[main]);
        assert_eq!(refused(&changed), invariant);
    }
}
