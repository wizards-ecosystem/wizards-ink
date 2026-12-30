use wizir::verify::{InvalidBytecode, verify};

use wizir::builtin::Builtin;
use wizir::code::{
    Body, BodyId, Callee, CaptureSrc, CleanupDrop, CleanupPlan, FailureProbe, FailureProbePhase,
    FailureSiteKind, Frame, Mode, Op, Operand, OwnershipClass, ParamMode, Place, PlanKind, Program,
    Proj, Reg, Root, Shape, Type, TypeId, Types, Typing, local_operand, local_place,
};
use wizir::ids::{BuiltinId, Close, FnId, ModuleId};
use wizir::image::{Field, ImageError, Site};
use wizir::span::Span;

const DEFAULTS: &str = "fn pick<T>(xs: List<T>, extra: T? = None) -> Int {\n\
     let count = fn(ys: List<T>) -> Int { ys.len() }\n\
     count(xs)\n\
     }\n\
     fn wrap<U>(xs: List<U>) -> Int {\n pick(xs)\n}\n\
     fn main() {\n let _ = pick([1])\n let _ = wrap([2])\n}\n";

fn program(code: Vec<Op>) -> Program {
    let mut types = Types::default();
    let unit = types.intern(Shape::Unit);
    Program {
        types,
        bodies: vec![Body {
            failure_metadata: None,
            name: "main".into(),
            module: ModuleId(0),
            span: Span::new(0, 0),
            site: None,
            generics: 0,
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
            result: unit,
            annotations: vec![None; code.len()],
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
            holds_channels: false,
            cells: Vec::new(),
            cell_types: Vec::new(),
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
            |body| {
                body.params.push(wizir::code::ParamDecl {
                    mode: wizir::code::ParamMode::ByValue,
                    ownership: OwnershipClass::None,
                });
                body.entry.push(Type::Owned(body.result));
                body.shadow_end = 1;
            },
            "shadow registers are disjoint from entry values",
            None,
        ),
        (
            |body| {
                body.persistent = 1;
                body.entry.push(Type::Owned(body.result));
            },
            "only a session main can have persistent locals",
            None,
        ),
        (
            |body| body.spans.clear(),
            "instruction metadata aligns with code",
            None,
        ),
        (
            |body| body.annotations.clear(),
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
fn shadow_mappings_keep_distinct_source_bindings() {
    let mut checked = program(vec![Op::Unit(0), Op::Return(0)]);
    assert_eq!(verify_program(&checked), Ok(()));
    let body = &mut checked.bodies[0];
    body.registers = 5;
    body.shadow_start = 3;
    body.shadow_end = 5;
    body.shadows = vec![3, Reg::MAX, 4, Reg::MAX, Reg::MAX];
    assert_eq!(verify_program(&checked), Ok(()));

    checked.bodies[0].shadows[2] = 3;
    assert_eq!(refused(&checked), "each shadow keeps one source binding");

    checked.bodies[0].shadows[2] = Reg::MAX;
    checked.bodies[0].shadows[4] = 4;
    assert_eq!(refused(&checked), "only source bindings have shadows");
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

#[test]
fn a_callee_that_only_counts_takes_no_resource() {
    let mut program = crate::vm::seeds::compile_source(
        "resource Token {\n name: String\n}\n\
         fn main() uses io {\n take(Token(name: \"a\"))\n}\n\
         fn take(token: Token) uses io {\n print(token.name)\n}\n\
         fn close(token: Token) {\n let Token(name: _) = token\n}\n",
    );
    assert_eq!(verify_program(&program), Ok(()));
    body_named(&mut program, "take").params[0].ownership = OwnershipClass::Counted;
    assert_eq!(
        refused(&program),
        "ownership declarations agree with transferred payloads"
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
            crate::interp::TEST_SEED,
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

/// Each path step `from` becomes what `into` makes of it.
fn rewrite_paths(program: &mut Program, into: fn(Proj) -> Option<Proj>) {
    let mut changed = false;
    for step in program.paths.iter_mut().flatten() {
        if let Some(new) = into(*step) {
            *step = new;
            changed = true;
        }
    }
    assert!(changed, "a path step to rewrite");
}

/// The first frame of a body control reaches by falling into it.
fn fallen_frame(body: &mut Body) -> &mut Frame {
    let code = body.code.clone();
    body.frames
        .iter_mut()
        .find(|frame| {
            frame.pc > 0
                && wizir::types::falls_through(code[frame.pc as usize - 1])
                && frame
                    .registers
                    .as_ref()
                    .is_some_and(|types| !types.is_empty())
        })
        .expect("a frame control falls into")
}

/// The first frame of a body control reaches only by a branch.
fn branched_frame(body: &mut Body) -> &mut Frame {
    let code = body.code.clone();
    body.frames
        .iter_mut()
        .find(|frame| {
            frame.pc > 0
                && !wizir::types::falls_through(code[frame.pc as usize - 1])
                && frame.registers.is_some()
        })
        .expect("a frame only a branch reaches")
}

/// The image's type table entries: each one's tag offset.
fn type_entries(bytes: &[u8], fields: &[Field]) -> Vec<usize> {
    let count_at = fields
        .iter()
        .find(|field| field.site == Site::Count("types"))
        .expect("the type table")
        .offset;
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let mut at = count_at + 4;
    (0..word(count_at))
        .map(|_| {
            let entry = at;
            at += 1 + match bytes[entry] {
                3 | 4 => 1,
                9 | 11 | 12 | 13 | 19 | 20 | 21 => 4,
                10 => 8,
                14 => 4 + 4 * word(entry + 1),
                15 | 16 | 22 => 8 + 4 * word(entry + 5),
                17 | 18 => 8 + 4 * word(entry + 1),
                _ => 0,
            };
            entry
        })
        .collect()
}

/// A register no instruction writes, past the body's frame.
fn fresh(body: &mut Body) -> Reg {
    let reg = body.registers;
    body.registers += 1;
    if !body.shadows.is_empty() {
        body.shadows.push(Reg::MAX);
    }
    reg
}

/// `op` runs just before instruction `pc` of body `name`, under `plan`, with `annotation`,
/// declaring the failure boundaries it has.
fn insert(
    program: &mut Program,
    (name, pc): (&str, usize),
    op: Op,
    plan: u32,
    annotation: Option<TypeId>,
) {
    let index = index_of(program, name);
    let body = &mut program.bodies[index];
    for op in &mut body.code {
        if let Op::Jump(target)
        | Op::BackEdge(target)
        | Op::IncrementInt(_, target)
        | Op::JumpIfFalse(_, target)
        | Op::JumpIfTrue(_, target)
        | Op::JumpIfIntGe(_, _, target) = op
            && *target > pc as u32
        {
            *target += 1;
        }
    }
    for frame in &mut body.frames {
        if frame.pc > pc as u32 {
            frame.pc += 1;
        }
    }
    body.code.insert(pc, op);
    body.spans.insert(pc, body.spans[pc]);
    body.annotations.insert(pc, annotation);
    body.result_ownership.insert(pc, OwnershipClass::None);
    body.unwind.insert(pc, plan);
    body.failure_metadata
        .as_mut()
        .expect("source failure metadata")
        .instructions
        .insert(pc, Vec::new());
    declare_boundaries(program, index, pc);
}

/// Instruction `pc` of body `name` becomes `op`, with the failure boundaries `op` has.
fn replace(program: &mut Program, (name, pc): (&str, usize), op: Op) {
    let index = index_of(program, name);
    let body = &mut program.bodies[index];
    body.code[pc] = op;
    let metadata = body
        .failure_metadata
        .as_mut()
        .expect("source failure metadata");
    let mut gone: Vec<u32> = metadata.instructions[pc]
        .drain(..)
        .map(|probe| probe.site.0)
        .collect();
    gone.sort_unstable();
    for &site in gone.iter().rev() {
        metadata.sites.remove(site as usize);
    }
    let renumber = |probe: &mut FailureProbe| {
        probe.site.0 -= gone.iter().filter(|&&site| site < probe.site.0).count() as u32;
    };
    metadata.entry_probes.iter_mut().for_each(renumber);
    metadata
        .instructions
        .iter_mut()
        .flatten()
        .for_each(renumber);
    declare_boundaries(program, index, pc);
}

fn index_of(program: &Program, name: &str) -> usize {
    (0..program.bodies.len())
        .find(|&index| program.bodies[index].name == name)
        .unwrap_or_else(|| panic!("no body {name}"))
}

fn declare_boundaries(program: &mut Program, index: usize, pc: usize) {
    let op = program.bodies[index].code[pc];
    let cleanup = wizir::code::cleanup_boundaries(program, &program.bodies[index]);
    let kinds = [
        (FailureSiteKind::Cancellation, true),
        (FailureSiteKind::ChildTaskFailure, true),
        (FailureSiteKind::Cleanup, cleanup[pc]),
        (
            FailureSiteKind::ResourceLimit,
            wizir::code::can_reach_resource_limit(program, op),
        ),
        (
            FailureSiteKind::HostError,
            wizir::code::can_raise_host_error(program, op),
        ),
        (FailureSiteKind::Panic, wizir::code::is_panic_boundary(op)),
    ];
    let body = &mut program.bodies[index];
    let (module, span) = (body.module, body.spans[pc]);
    let metadata = body
        .failure_metadata
        .as_mut()
        .expect("source failure metadata");
    for (kind, declared) in kinds {
        if declared {
            let site = metadata.source(kind, module, span);
            metadata.instructions[pc].push(FailureProbe {
                site,
                phase: FailureProbePhase::Boundary,
            });
        }
    }
}

/// The task body a `supervise` would run once is passed instead to a function that calls it twice,
/// through a function value whose parameter the image declares counted.
fn run_twice(program: &mut Program) {
    let twice = FnId(
        program
            .fns
            .iter()
            .position(|&body| program.bodies[body.0 as usize].name == "twice")
            .expect("twice") as u32,
    );
    let main = body_named(program, "main");
    let at = main
        .code
        .iter()
        .position(|op| matches!(op, Op::Supervise(..)))
        .expect("the supervise");
    let Op::Supervise(result, closure, None) = main.code[at] else {
        unreachable!()
    };
    let unwind = main.unwind[at];
    let value = fresh(main);
    main.result_ownership[at] = OwnershipClass::None;
    let plan = CleanupPlan {
        kind: PlanKind::Scope,
        ..program.cleanups[unwind as usize].clone()
    };
    program.cleanups.push(plan);
    let plan = program.cleanups.len() as u32 - 1;
    insert(program, ("main", at), Op::FnRef(value, twice), plan, None);
    replace(
        program,
        ("main", at + 1),
        Op::Call(result, Callee::Value(value), closure, 1, 0),
    );
}

/// The wrapper that makes a native call first jumps from each instruction to the next, filling the
/// body to the format's instruction limit.
fn padded(program: &mut Program) {
    let native = builtin_of(program, Builtin::NativeCall);
    let body = program
        .bodies
        .iter_mut()
        .find(|body| {
            body.code
                .iter()
                .any(|op| matches!(op, Op::Call(_, Callee::Builtin(id), ..) if *id == native))
        })
        .expect("the wrapper");
    let pad = wizir::image::MAX_BODY_INSTRUCTIONS - body.code.len() as u32;
    for op in &mut body.code {
        if let Op::Jump(target)
        | Op::BackEdge(target)
        | Op::IncrementInt(_, target)
        | Op::JumpIfFalse(_, target)
        | Op::JumpIfTrue(_, target)
        | Op::JumpIfIntGe(_, _, target) = op
        {
            *target += pad;
        }
    }
    let entry: Vec<(Reg, Type)> = (0..).zip(body.entry.iter().copied()).collect();
    let mut frames: Vec<Frame> = (1..=pad)
        .map(|pc| Frame {
            pc,
            registers: Some(entry.clone()),
        })
        .collect();
    for mut frame in std::mem::take(&mut body.frames) {
        frame.pc += pad;
        if frame.pc != pad {
            frames.push(frame);
        }
    }
    body.frames = frames;
    let pad = pad as usize;
    body.code.splice(0..0, (1..=pad as u32).map(Op::Jump));
    body.spans.splice(0..0, std::iter::repeat_n(body.span, pad));
    body.annotations
        .splice(0..0, std::iter::repeat_n(None, pad));
    body.result_ownership
        .splice(0..0, std::iter::repeat_n(OwnershipClass::None, pad));
    body.unwind.splice(0..0, std::iter::repeat_n(0, pad));
    let (module, span) = (body.module, body.span);
    let metadata = body
        .failure_metadata
        .as_mut()
        .expect("source failure metadata");
    let probes = [
        FailureSiteKind::Cancellation,
        FailureSiteKind::ChildTaskFailure,
    ]
    .map(|kind| FailureProbe {
        site: metadata.source(kind, module, span),
        phase: FailureProbePhase::Boundary,
    });
    metadata
        .instructions
        .splice(0..0, std::iter::repeat_n(probes.to_vec(), pad));
}

/// The task body `make` would supervise is returned instead, and `main` calls the returned value
/// twice, its class stated counted.
fn returned_task(program: &mut Program) {
    let unit = program.types.intern(Shape::Unit);
    let callable = program.types.intern(Shape::Callable(Vec::new(), unit));
    let made = FnId(
        program
            .fns
            .iter()
            .position(|&body| program.bodies[body.0 as usize].name == "make")
            .expect("make") as u32,
    );
    let make = body_named(program, "make");
    let at = make
        .code
        .iter()
        .position(|op| matches!(op, Op::Supervise(..)))
        .expect("the supervise");
    let Op::Supervise(_, closure, None) = make.code[at] else {
        unreachable!()
    };
    make.result = callable;
    make.result_ownership[at] = OwnershipClass::None;
    if at + 1 < make.code.len() && !make.frames.iter().any(|frame| frame.pc == at as u32 + 1) {
        let after = make
            .frames
            .partition_point(|frame| frame.pc < at as u32 + 1);
        make.frames.insert(
            after,
            Frame {
                pc: at as u32 + 1,
                registers: None,
            },
        );
    }
    replace(program, ("make", at), Op::Return(closure));
    let main = body_named(program, "main");
    let call = main
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Fn(id), ..) if *id == made))
        .expect("the call of make");
    let Op::Call(value, ..) = main.code[call] else {
        unreachable!()
    };
    main.result_ownership[call] = OwnershipClass::Counted;
    let plan = main.unwind[call + 1];
    let result = fresh(main);
    for _ in 0..2 {
        let again = Op::Call(result, Callee::Value(value), result, 0, 0);
        insert(program, ("main", call + 1), again, plan, None);
    }
}

/// The task body `main` would supervise is stored instead into the cell a sharing closure calls
/// through, and that closure runs twice.
fn stored_task(program: &mut Program) {
    let main = body_named(program, "main");
    let at = main
        .code
        .iter()
        .position(|op| matches!(op, Op::Supervise(..)))
        .expect("the supervise");
    let Op::Supervise(_, closure, None) = main.code[at] else {
        unreachable!()
    };
    let cell = main.cells[0];
    main.result_ownership[at] = OwnershipClass::None;
    let store = Op::Store(
        Place {
            root: Root::Local(cell),
            path: 0,
        },
        Operand {
            place: Place {
                root: Root::Local(closure),
                path: 0,
            },
            mode: Mode::Move,
        },
    );
    replace(program, ("main", at), store);
}

/// A component declaration whose two functions answer to one member number.
fn repeated_member(program: &mut Program) {
    use wizir::foreign::declaration::{Declaration, Function, Wit};
    let module = body_named(program, "main").module;
    let function = |name: &str, result| Function {
        member: 0,
        name: name.to_string(),
        params: Vec::new(),
        result,
    };
    program.components.push(wizir::code::ComponentSite {
        module,
        item: 0,
        declaration: std::sync::Arc::new(Declaration {
            name: "twin".to_string(),
            artifact: "twin.wasm".to_string(),
            world: "twin".to_string(),
            imports: Vec::new(),
            functions: vec![
                function("count", Wit::Int(wizir::numeric::IntKind::I32)),
                function("label", Wit::Text),
            ],
            resources: Vec::new(),
        }),
    });
}

/// The first instruction of `main` unwinds by a plan naming one slot many times.
fn repeated_slot(program: &mut Program) {
    program.cleanups.push(CleanupPlan {
        retiring: None,
        vacancies: Vec::new(),
        entries: vec![CleanupDrop::intact(0, true); 1 << 16],
        kind: PlanKind::Scope,
    });
    let plan = program.cleanups.len() as u32 - 1;
    body_named(program, "main").unwind[0] = plan;
}

/// The builtin an image's code names for `kind`.
fn builtin_of(program: &Program, kind: Builtin) -> BuiltinId {
    let index = program
        .world
        .builtins
        .iter()
        .position(|builtin| builtin.row.kind == kind)
        .expect("the builtin");
    BuiltinId(index as u32)
}

/// A host call's operand tuple built straight into a cell, rewritten by a closure the next call
/// runs, then read and passed to `native_call` as if it still named the first binding.
fn stale_cell(program: &mut Program) {
    let item = |program: &Program, name: &str| {
        let site = program
            .bindings
            .iter()
            .find(|site| site.binding.name == name)
            .expect("the binding");
        i64::from(site.item)
    };
    let (first, second) = (item(program, "lib"), item(program, "spare"));
    for body in &mut program.bodies {
        for op in &mut body.code {
            match op {
                Op::Int(_, value @ 1001) => *value = first,
                Op::Int(_, value @ 1002) => *value = second,
                _ => {}
            }
        }
    }
    let native = builtin_of(program, Builtin::NativeCall);
    let int = program.types.intern(Shape::Int);
    let main = body_named(program, "main");
    let cell = main.cells[0];
    let store = main
        .code
        .iter()
        .position(|op| matches!(op, Op::Store(local_place!(slot), _) if *slot == cell))
        .expect("the cell's first write");
    let Op::Store(_, local_operand!(tuple, _)) = main.code[store] else {
        unreachable!()
    };
    let built = main.code[..store]
        .iter()
        .rposition(|op| matches!(op, Op::Tuple(dst, ..) if *dst == tuple))
        .expect("the operand tuple");
    let Op::Tuple(_, start, count) = main.code[built] else {
        unreachable!()
    };
    let (read, answer) = (fresh(main), fresh(main));
    main.code[built] = Op::Tuple(cell, start, count);
    main.code[store] = Op::Unit(read);
    let end = main
        .code
        .iter()
        .rposition(|op| matches!(op, Op::Return(_)))
        .expect("main returns");
    let plan = main.unwind[end];
    insert(
        program,
        ("main", end),
        Op::Call(answer, Callee::Builtin(native), read, 1, 0),
        plan,
        Some(int),
    );
    insert(
        program,
        ("main", end),
        Op::Load(
            read,
            Operand {
                place: Place {
                    root: Root::Local(cell),
                    path: 0,
                },
                mode: Mode::Copy,
            },
        ),
        plan,
        None,
    );
    body_named(program, "main").result_ownership[end] = OwnershipClass::Counted;
}

const HOST: &str = "pub enum BindError {\n Failed(Int64)\n}\n\
     pub fn from_code(code: Int64) -> BindError {\n BindError.Failed(code)\n}\n\
     binding lib from \"libx\" {\n abi c\n trust trusted-native\n affinity any\n twin none\n error BindError\n\n\
     fn count(text: read String) -> Int\n symbol \"lib_count\"\n returns value\n callbacks none\n reentrancy none\n}\n\
     fn main() uses io {\n print(\"{lib.count(\"hi\")}\")\n}\n";
const HOSTS: &str = "pub enum BindError {\n Failed(Int64)\n}\n\
     pub fn from_code(code: Int64) -> BindError {\n BindError.Failed(code)\n}\n\
     binding lib from \"libx\" {\n abi c\n trust trusted-native\n affinity any\n twin none\n error BindError\n\n\
     fn count(text: read String) -> Int\n symbol \"lib_count\"\n returns value\n callbacks none\n reentrancy none\n}\n\
     binding spare from \"liby\" {\n abi c\n trust trusted-native\n affinity any\n twin none\n error BindError\n\n\
     fn ready(text: read String) -> Bool\n symbol \"spare_ready\"\n returns value\n callbacks none\n reentrancy none\n}\n\
     fn call_now(f: fn()) {\n f()\n}\n\
     fn main() uses io {\n var t = (1001, 0, \"hi\")\n call_now(fn() { t = (1002, 0, \"hi\") })\n\
     let (item, _, _) = t\n print(\"{item} {lib.count(\"hi\")} {spare.ready(\"hi\")}\")\n}\n";
const TWICE: &str = "resource Token {\n name: String\n}\n\
     fn close(t: Token) uses io {\n match t {\n Token(name: name) => print(\"closed {name}\")\n }\n}\n\
     fn hold(t: Token) uses io {\n print(\"task has {t.name}\")\n}\n\
     fn twice(f: fn() uses io) uses io {\n f()\n f()\n}\n\
     fn main() uses io {\n twice(fn() { print(\"warm\") })\n let t = Token(name: \"a\")\n\
     let _ = supervise { hold(t) }\n print(\"after\")\n}\n";
const MAKE: &str = "resource Token {\n name: String\n}\n\
     fn close(t: Token) uses io {\n match t {\n Token(name: name) => print(\"closed {name}\")\n }\n}\n\
     fn hold(t: Token) uses io {\n print(\"task has {t.name}\")\n}\n\
     fn make(t: Token) uses io {\n let _ = supervise { hold(t) }\n}\n\
     fn main() uses io {\n make(Token(name: \"a\"))\n print(\"after\")\n}\n";
const CELLED: &str = "resource Token {\n name: String\n}\n\
     fn close(t: Token) uses io {\n match t {\n Token(name: name) => print(\"closed {name}\")\n }\n}\n\
     fn hold(t: Token) uses io {\n print(\"task has {t.name}\")\n}\n\
     fn call_now(f: fn() uses io) uses io {\n f()\n}\n\
     fn main() uses io {\n var g = fn() { print(\"plain\") }\n\
     call_now(fn() { g = fn() { print(\"other\") } })\n let k = fn() { g() }\n\
     let t = Token(name: \"a\")\n let _ = supervise { hold(t) }\n k()\n k()\n}\n";
const LAMBDA: &str = "fn apply(f: fn(Int) -> Int, x: Int) -> Int {\n f(x)\n}\n\
     fn main() uses io {\n print(\"{apply(fn(n: Int) -> Int { n + 1 }, 3)}\")\n}\n";
const SPAWNED: &str = "resource Token {\n name: String\n}\n\
     fn close(t: Token) uses io {\n match t {\n Token(name: name) => print(\"closed {name}\")\n }\n}\n\
     fn hold(t: Token) uses io {\n print(\"task has {t.name}\")\n}\n\
     fn main() uses io {\n let t = Token(name: \"a\")\n scope {\n let _ = spawn hold(t)\n }\n print(\"after\")\n}\n";
const SCOPED: &str = "fn work() -> Int {\n 7\n}\n\
     fn main() uses io {\n scope {\n let _ = spawn work()\n }\n print(\"after\")\n}\n";

const TWO_PLACES: &str = "fn both(a: inout List<Int>, b: inout Int) {\n a.push(1)\n b = 2\n}\n\
     fn main() uses io {\n var xs = [1]\n var ys = [1]\n both(&xs, &ys[0])\n print(\"{xs} {ys}\")\n}\n";
const SHARED_CALL: &str = "fn bump(x: inout Int, f: fn()) {\n f()\n x = 5\n}\n\
     fn main() uses io {\n var xs = [1]\n var ys = [1]\n bump(&ys[0], fn() { xs.push(2) })\n\
     print(\"{xs} {ys}\")\n}\n";
const SHARED_READ: &str = "fn total(xs: read List<Int>) -> Int {\n xs.len()\n}\n\
     fn twice(f: fn() uses io) uses io {\n f()\n f()\n}\n\
     fn main() uses io {\n var xs = [1, 2]\n twice(fn() { print(\"{total(xs)}\") })\n\
     twice(fn() { xs.push(3) })\n print(\"{total(xs)}\")\n}\n";
const TWICE_SHARED: &str = "fn twice(f: fn()) {\n f()\n f()\n}\n\
     fn keep(f: fn()) {\n let kept = [f]\n let _ = kept.len()\n}\n\
     fn main() uses io {\n var n = 0\n twice(fn() { n = n + 1 })\n keep(fn() { let _ = 1 })\n print(\"{n}\")\n}\n";
const CALLBACK: &str = "pub enum BindError {\n Failed(Int64)\n}\n\
     pub fn from_code(code: Int64) -> BindError {\n BindError.Failed(code)\n}\n\
     binding lib from \"libx\" {\n abi c\n trust trusted-native\n affinity any\n twin none\n error BindError\n\n\
     fn each(visit: fn(Int) -> Int) -> Int\n symbol \"lib_each\"\n returns value\n callbacks visit via 1 abort 1\n reentrancy none\n}\n\
     fn main() uses io {\n print(\"{lib.each(fn(n: Int) -> Int { n + 1 })}\")\n}\n";
const METER: &str = "resource Meter {\n counts: List<Int>\n}\n\
     fn close(m: Meter) uses io {\n match m {\n Meter(counts: counts) => print(\"closed {counts.len()}\")\n }\n}\n\
     fn bump(n: inout Int) {\n n = n + 1\n}\n\
     fn boom(n: Int) -> Int {\n 10 / n\n}\n\
     fn main() uses io {\n var m = Meter(counts: [1, 2])\n bump(&m.counts[0])\n m.counts.push(3)\n\
     print(\"{boom(0)}\")\n}\n";
const LABELLED: &str = "struct Label {\n text: String\n}\n\
     fn label(limit: Int) -> Label {\n Label(text: \"at {limit}\")\n}\n\
     fn main() uses io {\n print(label(1).text)\n match supervise restart(limit: 2) {\n 7\n } {\n\
     Ok(value) => print(\"{value}\")\n Err(fault) => print(fault.summary())\n }\n}\n";
const COMPARED: &str = "fn noop(n: Int) -> Int {\n n\n}\n\
     fn same<T: Eq>(a: T, b: T) -> Bool {\n a == b\n}\n\
     fn main() uses io {\n print(\"{noop(1)} {same(7, 8)}\")\n let xs = [17, 18]\n print(\"{xs.sorted().len()}\")\n}\n";
const SIBLINGS: &str = "struct Pair {\n left: List<Int>\n right: List<Int>\n}\n\
     fn both(a: inout List<Int>, b: inout Int, f: fn()) {\n f()\n a.push(1)\n b = 2\n}\n\
     fn main() uses io {\n var p = Pair(left: [1], right: [2])\n var ys = [5]\n\
     both(&p.left, &ys[0], fn() { p.right.push(p.right.len()) })\n print(\"{p.left} {p.right} {ys}\")\n}\n";
const ENTRIES: &str = "let entries = [1]\n\nfn table() -> List<Int> {\n var out: List<Int> = []\n for i in 0..5000 {\n out.push(i)\n }\n out\n}\n\
     fn size() -> Int {\n entries.len()\n}\n\
     fn main() uses io {\n print(\"{table().len()}\")\n scope {\n let a = spawn size()\n let b = spawn size()\n\
     print(\"{a.join()} {b.join()}\")\n }\n}\n";

const EACH: &str = "interface Each {\n fn each(value: Self, f: fn(Int))\n}\n\
     conform Int to Each {\n fn each(value: Int, f: fn(Int)) {\n f(value)\n }\n}\n\
     fn total<T: Each>(x: T) -> Int {\n var xs = [1]\n x.each(fn(k: Int) { xs = [k, k] })\n xs.len()\n}\n\
     fn main() uses io {\n print(\"{total(3)}\")\n}\n";

/// `total` borrows the cell its closure replaces, calls the requirement, and reads the borrow.
fn borrow_across_a_requirement(program: &mut Program) {
    let total = body_named(program, "total");
    let cell = total
        .cells
        .iter()
        .copied()
        .find(|&reg| reg >= total.param_count())
        .expect("the local list captured by the callback");
    let bound = |op: &Op| matches!(op, Op::Call(_, Callee::Bound(..), ..));
    let at = total.code.iter().position(bound).expect("a bound call");
    let (borrowed, same) = (fresh(total), fresh(total));
    let (before, after) = (total.unwind[at], total.unwind[at + 1]);
    let read = Op::Assign(same, Operand::local(borrowed, Mode::Copy));
    insert(program, ("total", at + 1), read, after, None);
    let cell = Operand::local(cell, Mode::Borrow);
    insert(
        program,
        ("total", at),
        Op::Load(borrowed, cell),
        before,
        None,
    );
}

/// The function an image's code calls by `name`.
fn function_of(program: &Program, name: &str) -> FnId {
    let named = |&body: &BodyId| program.bodies[body.0 as usize].name == name;
    let index = program.fns.iter().position(named);
    FnId(index.unwrap_or_else(|| panic!("no function {name}")) as u32)
}

/// `main`'s call of `from` calls `to` instead.
fn call_instead(program: &mut Program, from: &str, to: &str) {
    let (from, to) = (function_of(program, from), function_of(program, to));
    for op in &mut body_named(program, "main").code {
        if let Op::Call(_, Callee::Fn(id), ..) = op
            && *id == from
        {
            *id = to;
        }
    }
}

/// The first whole counted value the first closure body loads from a capture, or `main` from a
/// cell, is loaded by `mode`.
fn load_cell(program: &mut Program, captured: bool, mode: Mode) {
    let whole = |body: &Body, operand: Operand| {
        operand.has_empty_path()
            && match operand.place.root {
                Root::Capture(_) => captured,
                Root::Local(reg) => !captured && body.cells.contains(&reg),
            }
    };
    for body in &mut program.bodies {
        for pc in 0..body.code.len() {
            if let Op::Load(dst, mut operand) = body.code[pc]
                && whole(body, operand)
                && body.result_ownership[pc] == OwnershipClass::Counted
            {
                operand.mode = mode;
                body.code[pc] = Op::Load(dst, operand);
                return;
            }
        }
    }
    panic!("no load of a cell");
}

/// Each integer literal of `from` in `main` is a function value instead.
fn functions_for(program: &mut Program, from: [i64; 2]) {
    let function = function_of(program, "noop");
    let main = body_named(program, "main");
    for (op, class) in main.code.iter_mut().zip(&mut main.result_ownership) {
        if let Op::Int(dst, value) = *op
            && from.contains(&value)
        {
            *op = Op::FnRef(dst, function);
            *class = OwnershipClass::Counted;
        }
    }
}

/// Where `main` calls `name`, and that call's inout places.
fn lent_to(program: &mut Program, name: &str) -> (usize, usize) {
    let id = function_of(program, name);
    let mut calls = body_named(program, "main").code.iter().enumerate();
    calls
        .find_map(|(at, op)| match *op {
            Op::Call(_, Callee::Fn(callee), _, _, places) if callee == id => {
                Some((at, places as usize))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no call of {name}"))
}

/// The `Int` element `bump` was lent moves out once `push` has freed the buffer it was in, and the
/// next call, which fails, names the vacancy.
fn scalar_vacancy(program: &mut Program) {
    let (_, places) = lent_to(program, "bump");
    let (at, _) = lent_to(program, "boom");
    let place = program.writebacks[places][0].source.place;
    let main = body_named(program, "main");
    let (index, moved, plan) = (fresh(main), fresh(main), main.unwind[at]);
    *program.paths[place.path as usize]
        .last_mut()
        .expect("an element's place") = Proj::Index(index);
    let mut vacant = program.cleanups[plan as usize].clone();
    vacant.vacancies.push(place);
    program.cleanups.push(vacant);
    body_named(program, "main").unwind[at] = program.cleanups.len() as u32 - 1;
    let back = Op::WritePath(place, Operand::new(Root::Local(moved), Mode::Copy));
    insert(program, ("main", at + 1), back, plan, None);
    let mode = Mode::Move;
    let load = Op::Load(moved, Operand { place, mode });
    insert(program, ("main", at), load, plan, None);
    insert(program, ("main", 0), Op::Int(index, 0), 0, None);
}

enum Change {
    Program(fn(&mut Program)),
    Bytes(fn(&mut Vec<u8>, &[Field])),
}

/// What the mutated image comes to: refused by the reader or the verifier, or run.
enum Outcome {
    Refused(&'static str),
    Malformed(&'static str),
    UnknownVersion(u32),
    Traps(&'static str),
    Prints(&'static str),
    Verifies,
}

const GENERIC_CALLS: &str = "fn apply<T>(f: fn(T) -> Int, x: T) -> Int {\n f(x)\n}\n\
     fn main() uses io {\n let k = 2\n print(\"{apply(fn(n: Int) -> Int { n + k }, 3)}\")\n}\n";
const MAP: &str = "fn main() uses io {\n var m = [1: 10]\n m[2] = 20\n print(\"{m.len()}\")\n}\n";
const BRANCHES: &str = "fn main() uses io {\n var n = 0\n while n < 3 {\n n = n + 1\n }\n\
     if n > 2 {\n print(\"big\")\n } else {\n print(\"small\")\n }\n}\n";
const LOOP: &str = "fn main() uses io {\n for x in [1, 2] {\n print(\"{x}\")\n }\n}\n";
const VARIANTS: &str = "enum E {\n A(Int)\n B(Int)\n}\n\
     fn main() uses io {\n let e = E.A(1)\n match e {\n E.A(v) => print(\"{v}\")\n E.B(v) => print(\"b {v}\")\n }\n}\n";
const BOXED: &str = "struct Holder<T> {\n v: T\n}\n\
     fn show(b: Holder<Int>) uses io {\n print(\"{b.v}\")\n}\n\
     fn main() uses io {\n show(Holder(v: 1))\n}\n";

fn advance_start(program: &mut Program, value: i64) {
    let main = body_named(program, "main");
    let cursor = main
        .code
        .iter()
        .find_map(|op| match *op {
            Op::IterAdvance(cursor, _) => Some(cursor),
            _ => None,
        })
        .expect("table iteration");
    let start = main
        .code
        .iter_mut()
        .find(|op| matches!(op, Op::Int(reg, 0) if *reg == cursor))
        .expect("the iteration's start");
    *start = Op::Int(cursor, value);
}

/// Each way an image could make a register hold a value of another type than its typing says, and
/// each malformed image a reader or engine once let through, is refused, or traps where only a run
/// knows ([ADR-0236] item 2).
#[test]
#[expect(clippy::too_many_lines, reason = "one row per refusal")]
fn every_route_to_a_mistyped_register_is_refused() {
    use Change::{Bytes, Program as Changes};
    use Outcome::{Malformed, Prints, Refused, Traps, UnknownVersion, Verifies};
    const ARGUMENT: &str = "a call's argument has its parameter's type";
    const WRITTEN: &str = "a written value has its place's type";
    const PROJECTION: &str = "a projection matches its input type and fields";
    const SPAWNED_AT_ONCE: &str = "a closure that holds a linear capture is spawned, or supervised without a restart, before any instruction but another register's release";
    let rows: &[(&str, &str, Change, Outcome)] = &[
        (
            "A: a function value's parameter fixes its type variable",
            GENERIC_CALLS,
            Changes(|program| float_for(body_named(program, "main"), 3)),
            Refused(ARGUMENT),
        ),
        (
            "B: a channel's element is its own",
            "fn feed<T: Transfer>(c: Channel<T>, v: T) {\n c.send(v)\n}\n\
             fn main() uses io {\n let c: Channel<Int> = channel(1)\n feed(c, 2)\n print(\"{c.receive()}\")\n}\n",
            Changes(|program| float_for(body_named(program, "main"), 2)),
            Refused(ARGUMENT),
        ),
        (
            "C: an inout place takes back its own type",
            "fn reset<T>(x: inout T, y: T) {\n x = y\n}\n\
             fn main() uses io {\n var n = 1\n reset(&n, 5)\n print(\"{n}\")\n}\n",
            Changes(|program| float_for(body_named(program, "main"), 5)),
            Refused(ARGUMENT),
        ),
        (
            "D: a path write is typed",
            "fn main() uses io {\n var xs = [1, 2]\n xs[0] = 5\n print(\"{xs[0]}\")\n}\n",
            Changes(|program| float_for(body_named(program, "main"), 5)),
            Refused(WRITTEN),
        ),
        (
            "D: a capture store is typed",
            "fn call_now(f: fn()) {\n f()\n}\n\
             fn main() uses io {\n var n = 1\n call_now(fn() { n = 2 })\n print(\"{n}\")\n}\n",
            Changes(|program| float_for(body_named(program, "fn(..)"), 2)),
            Refused(WRITTEN),
        ),
        (
            "D: a map key is typed",
            MAP,
            Changes(|program| float_for(body_named(program, "main"), 2)),
            Refused("a map key has the map's key type"),
        ),
        (
            "E: an annotation only instantiates",
            "fn id<T>(x: T) -> T {\n x\n}\n\
             fn main() uses io {\n let s = id(5)\n print(\"{s}\")\n}\n",
            Changes(|program| {
                let float = program.types.intern(Shape::Float);
                let main = body_named(program, "main");
                let call = main
                    .code
                    .iter()
                    .position(|op| matches!(op, Op::Call(_, Callee::Fn(_), ..)))
                    .expect("the call of id");
                main.annotations[call] = Some(float);
            }),
            Refused("an annotation instantiates only a result its operands leave unbound"),
        ),
        (
            "F: a dictionary is its conformance's",
            crate::vm::seeds::BOUND,
            Changes(|program| {
                let main = body_named(program, "main");
                let dictionaries: Vec<usize> = (0..main.code.len())
                    .filter(|&pc| matches!(main.code[pc], Op::Dictionary(..)))
                    .collect();
                let [square, rect] = dictionaries[..] else {
                    panic!("two dictionaries")
                };
                let (Op::Dictionary(dst, _, start, count), Op::Dictionary(_, other, ..)) =
                    (main.code[square], main.code[rect])
                else {
                    unreachable!()
                };
                main.code[square] = Op::Dictionary(dst, other, start, count);
            }),
            Refused(ARGUMENT),
        ),
        (
            "a type parameter outside the body that declares it",
            BOXED,
            Changes(|program| {
                let param = program.types.intern(Shape::Param(0));
                body_named(program, "main").result = param;
            }),
            Refused("a body's types name only its own type parameters"),
        ),
        (
            "a type at another count of arguments than its declaration's",
            BOXED,
            Changes(|program| {
                let holder = program
                    .world
                    .structs
                    .iter_mut()
                    .find(|info| info.name == "Holder")
                    .expect("the declaration");
                holder.generics = 2;
            }),
            Malformed("a type names an existing declaration at its type parameters"),
        ),
        (
            "type parameters past the format's limit",
            BOXED,
            Changes(|program| {
                let holder = program
                    .world
                    .structs
                    .iter_mut()
                    .find(|info| info.name == "Holder")
                    .expect("the declaration");
                holder.generics = u32::MAX;
            }),
            Malformed("type parameters are within the format's limit"),
        ),
        (
            "a built-in declaration with other field types",
            BOXED,
            Changes(|program| {
                let boolean = program.types.intern(Shape::Bool);
                let built = program
                    .world
                    .structs
                    .iter_mut()
                    .find(|info| !info.field_types.is_empty())
                    .expect("a built-in struct with fields");
                built.field_types[0] = boolean;
            }),
            Malformed(
                "a declaration's field types name only its type parameters, and the built-in ones are this toolchain's",
            ),
        ),
        (
            "a type nested past the format's limit",
            BOXED,
            Changes(|program| {
                let mut deep = program.types.intern(Shape::Int);
                for _ in 0..200 {
                    deep = program.types.intern(Shape::List(deep));
                }
                body_named(program, "main").annotations[0] = Some(deep);
            }),
            Malformed("a type nests within the format's limit"),
        ),
        (
            "a type twice in the table",
            BOXED,
            Bytes(|bytes, fields| {
                let leaves: Vec<usize> = type_entries(bytes, fields)
                    .into_iter()
                    .filter(|&at| matches!(bytes[at], 1 | 2 | 5 | 6 | 7 | 8))
                    .collect();
                bytes[leaves[1]] = bytes[leaves[0]];
            }),
            Malformed("each type is in the table once"),
        ),
        (
            "a type naming a later one",
            BOXED,
            Bytes(|bytes, fields| {
                let entries = type_entries(bytes, fields);
                let (index, &at) = entries
                    .iter()
                    .enumerate()
                    .find(|&(_, &at)| bytes[at] == 9)
                    .expect("a list type");
                bytes[at + 1..at + 5].copy_from_slice(&(index as u32).to_le_bytes());
            }),
            Malformed("a type's components precede it in the table"),
        ),
        (
            "a Void register type",
            GENERIC_CALLS,
            Bytes(|bytes, fields| {
                let entry = fields
                    .iter()
                    .find(|field| field.site == Site::Data("body entry") && field.width == 1)
                    .expect("an entry type");
                bytes[entry.offset] = 0;
            }),
            Malformed("a register's type is owned or lent"),
        ),
        (
            "an older format version",
            BOXED,
            Bytes(|bytes, _| bytes[8..12].copy_from_slice(&11_u32.to_le_bytes())),
            UnknownVersion(11),
        ),
        (
            "falling into an unreachable frame",
            BRANCHES,
            Changes(|program| fallen_frame(body_named(program, "main")).registers = None),
            Refused("the types that fall into a frame are within it"),
        ),
        (
            "branching into an unreachable frame",
            BRANCHES,
            Changes(|program| branched_frame(body_named(program, "main")).registers = None),
            Refused("a branch reaches a frame its types are within"),
        ),
        (
            "a join at another type",
            BRANCHES,
            Changes(|program| {
                let boolean = program.types.intern(Shape::Bool);
                let int = program.types.intern(Shape::Int);
                let frame = fallen_frame(body_named(program, "main"));
                let registers = frame.registers.as_mut().expect("a typed frame");
                let (_, ty) = &mut registers[0];
                *ty = Type::Owned(if ty.id() == Some(boolean) {
                    int
                } else {
                    boolean
                });
            }),
            Refused("the types that fall into a frame are within it"),
        ),
        (
            "a missing frame",
            BRANCHES,
            Changes(|program| {
                body_named(program, "main").frames.pop();
            }),
            Refused("frames name every branch target and instruction after an end"),
        ),
        (
            "an Index selector on a map",
            MAP,
            Changes(|program| {
                rewrite_paths(program, |step| match step {
                    Proj::Key(reg) => Some(Proj::Index(reg)),
                    _ => None,
                });
            }),
            Refused(PROJECTION),
        ),
        (
            "a payload field its variant lacks",
            VARIANTS,
            Changes(|program| {
                rewrite_paths(program, |step| match step {
                    Proj::Payload(variant, _) => Some(Proj::Payload(variant, 5)),
                    _ => None,
                });
            }),
            Refused(PROJECTION),
        ),
        (
            "a loop element from a value no collection",
            LOOP,
            Changes(|program| {
                let main = body_named(program, "main");
                let at = main
                    .code
                    .iter()
                    .position(|op| matches!(op, Op::IterElem(..)))
                    .expect("a loop element");
                let Op::IterElem(dst, source, index) = main.code[at] else {
                    unreachable!()
                };
                main.code[at] = Op::IterElem(
                    dst,
                    Operand {
                        place: Place {
                            root: Root::Local(index),
                            path: 0,
                        },
                        ..source
                    },
                    index,
                );
            }),
            Refused("an iteration element reads a collection"),
        ),
        (
            "print given an Int",
            "fn main() uses io {\n print(\"hi\")\n}\n",
            Changes(|program| {
                let main = body_named(program, "main");
                let op = main
                    .code
                    .iter_mut()
                    .find(|op| matches!(op, Op::Str(..)))
                    .expect("the printed text");
                let Op::Str(reg, _) = *op else { unreachable!() };
                *op = Op::Int(reg, 1);
            }),
            Refused(ARGUMENT),
        ),
        (
            "a push written back into another root",
            "fn main() uses io {\n var xs = [1]\n var flag = true\n xs.push(2)\n print(\"{xs.len()} {flag}\")\n}\n",
            Changes(|program| {
                let main = body_named(program, "main");
                let written = main
                    .code
                    .iter()
                    .find_map(|op| match *op {
                        Op::Bool(reg, true) => Some(reg),
                        _ => None,
                    })
                    .expect("the flag");
                let flag = main
                    .code
                    .iter()
                    .find_map(|op| match *op {
                        Op::Store(local_place!(slot), local_operand!(source, _))
                            if source == written =>
                        {
                            Some(slot)
                        }
                        _ => None,
                    })
                    .unwrap_or(written);
                let table = main
                    .code
                    .iter()
                    .find_map(|op| match *op {
                        Op::Call(.., writebacks) if writebacks != 0 => Some(writebacks),
                        _ => None,
                    })
                    .expect("the push's writeback");
                program.writebacks[table as usize][0].source.place.root = Root::Local(flag);
            }),
            Refused(ARGUMENT),
        ),
        (
            "a builtin close swapped for another builtin",
            "fn main() uses io {\n print(\"hi\")\n}\n",
            Changes(|program| {
                let print = program
                    .bodies
                    .iter()
                    .flat_map(|body| &body.code)
                    .find_map(|op| match *op {
                        Op::Call(_, Callee::Builtin(id), ..) => Some(id),
                        _ => None,
                    })
                    .expect("the print");
                let info = program
                    .world
                    .structs
                    .iter_mut()
                    .find(|info| matches!(info.close, Some(Close::Builtin(_))))
                    .expect("a built-in resource");
                info.close = Some(Close::Builtin(print));
            }),
            Refused("a builtin close takes its resource by value and returns Unit"),
        ),
        (
            "a loop element at an invalid position, which the VM traps at its site",
            LOOP,
            Changes(|program| {
                let main = body_named(program, "main");
                let index = main
                    .code
                    .iter()
                    .find_map(|op| match *op {
                        Op::IterElem(_, _, index) => Some(index),
                        _ => None,
                    })
                    .expect("a loop element");
                let start = main
                    .code
                    .iter()
                    .position(|op| matches!(op, Op::Int(reg, 0) if *reg == index))
                    .expect("the loop's start");
                main.code[start] = Op::Int(index, -1);
            }),
            Traps("invalid WIR iterator position"),
        ),
        (
            "a map iteration before its first position",
            "fn main() uses io {\n for (key, value) in [1: 10, 2: 20] {\n print(\"{key} {value}\")\n }\n}\n",
            Changes(|program| advance_start(program, -1)),
            Traps("invalid WIR iterator position"),
        ),
        (
            "a set iteration beyond its end position",
            "fn main() uses io {\n for value in [1, 2].to_set() {\n print(\"{value}\")\n }\n}\n",
            Changes(|program| advance_start(program, 3)),
            Traps("invalid WIR iterator position"),
        ),
        (
            "a map iteration at its end position",
            "fn main() uses io {\n for (key, value) in [1: 10, 2: 20] {\n print(\"{key} {value}\")\n }\n}\n",
            Changes(|program| advance_start(program, 2)),
            Prints(""),
        ),
        (
            "a payload of another variant, which the VM traps",
            VARIANTS,
            Changes(|program| {
                rewrite_paths(program, |step| match step {
                    Proj::Payload(0, field) => Some(Proj::Payload(1, field)),
                    _ => None,
                });
            }),
            Traps("invalid WIR variant"),
        ),
        (
            "a host call's result at another type than its binding member returns",
            HOST,
            Changes(|program| {
                let text = program.types.intern(Shape::Str);
                let builtins = &program.world.builtins;
                let (body, pc) = program
                    .bodies
                    .iter()
                    .enumerate()
                    .find_map(|(index, body)| {
                        body.code
                            .iter()
                            .position(|op| {
                                matches!(op, Op::Call(_, Callee::Builtin(id), ..)
                                if builtins[id.0 as usize].row.kind == Builtin::NativeCall)
                            })
                            .map(|pc| (index, pc))
                    })
                    .expect("the wrapper's native call");
                program.bodies[body].annotations[pc] = Some(text);
                program.bodies[body].result = text;
            }),
            Refused("a host call's result is what its declaration member returns"),
        ),
        (
            "a closure body with an inout parameter, which a function value passes by value",
            LAMBDA,
            Changes(|program| {
                let module = body_named(program, "main").module;
                let closure = program
                    .bodies
                    .iter_mut()
                    .find(|body| body.site.is_some() && body.module == module)
                    .expect("the closure body");
                closure.params[0].mode = ParamMode::Inout;
            }),
            Refused("a closure body takes each parameter by value"),
        ),
        (
            "a task body called before it is spawned, which runs its linear capture twice",
            SPAWNED,
            Changes(|program| {
                let main = body_named(program, "main");
                let at = main
                    .code
                    .iter()
                    .position(|op| matches!(op, Op::Spawn(..)))
                    .expect("the spawn");
                let Op::Spawn(_, closure) = main.code[at] else {
                    unreachable!()
                };
                let unwind = main.unwind[at];
                let result = fresh(main);
                let plan = CleanupPlan {
                    kind: PlanKind::Scope,
                    ..program.cleanups[unwind as usize].clone()
                };
                program.cleanups.push(plan);
                let plan = program.cleanups.len() as u32 - 1;
                let call = Op::Call(result, Callee::Value(closure), result, 0, 0);
                insert(program, ("main", at), call, plan, None);
            }),
            Refused(SPAWNED_AT_ONCE),
        ),
        (
            "a function value's call of a task body twice, through a parameter declared counted",
            TWICE,
            Changes(run_twice),
            Refused(SPAWNED_AT_ONCE),
        ),
        (
            "a host call's operands read from a cell a closure rewrote",
            HOSTS,
            Changes(stale_cell),
            Refused("a host call names a member of its declaration by constants"),
        ),
        (
            "a native wrapper behind a million jumps, which verifies in linear time",
            HOST,
            Changes(padded),
            Verifies,
        ),
        (
            "a task body returned instead of supervised, then called twice",
            MAKE,
            Changes(returned_task),
            Refused(SPAWNED_AT_ONCE),
        ),
        (
            "a task body stored into a cell a sharing closure calls through",
            CELLED,
            Changes(stored_task),
            Refused(SPAWNED_AT_ONCE),
        ),
        (
            "a component declaration with two functions at one member number",
            HOST,
            Changes(repeated_member),
            Malformed("a component declaration names each function and resource member once"),
        ),
        (
            "a cleanup plan retiring a register past its frame",
            METER,
            Changes(|program| {
                let retiring = program
                    .cleanups
                    .iter_mut()
                    .find_map(|plan| plan.retiring.as_mut());
                *retiring.expect("the close's plan") = Reg::MAX;
            }),
            Refused("a plan slot lies within its frame"),
        ),
        (
            "a cleanup plan naming one slot many times",
            HOST,
            Changes(repeated_slot),
            Refused("a plan names each slot once"),
        ),
        (
            "a function value naming a function with a read parameter",
            "fn total(xs: read List<Int>) -> Int {\n xs.len()\n}\n\
             fn main() uses io {\n print(\"{total([1])}\")\n}\n",
            Changes(|program| {
                let total = FnId(
                    program
                        .fns
                        .iter()
                        .position(|&body| program.bodies[body.0 as usize].name == "total")
                        .expect("total") as u32,
                );
                let main = body_named(program, "main");
                let (value, plan) = (fresh(main), main.unwind[0]);
                insert(program, ("main", 0), Op::FnRef(value, total), plan, None);
            }),
            Refused("a function value names a function that takes every parameter by value"),
        ),
        (
            "a spawn outside the scope its body entered",
            SCOPED,
            Changes(|program| {
                let main = body_named(program, "main");
                let unit = fresh(main);
                let enter = main
                    .code
                    .iter_mut()
                    .find(|op| matches!(op, Op::ScopeEnter))
                    .expect("the scope");
                *enter = Op::Unit(unit);
            }),
            Refused("a spawn runs inside a scope its body entered"),
        ),
        (
            "a borrow of a whole shared capture",
            SHARED_READ,
            Changes(|program| load_cell(program, true, Mode::Borrow)),
            Refused("a borrow names a local place"),
        ),
        (
            "a borrow of a cell read after a requirement's call that replaces its value",
            EACH,
            Changes(borrow_across_a_requirement),
            Refused("a borrowed slot retains its original live owner"),
        ),
        (
            "a shared capture moved out by a closure that runs twice",
            SHARED_READ,
            Changes(|program| load_cell(program, true, Mode::Move)),
            Refused("a move never takes a whole shared cell"),
        ),
        (
            "a shared cell moved out by the body that made it",
            SHARED_READ,
            Changes(|program| load_cell(program, false, Mode::Move)),
            Refused("a move never takes a whole shared cell"),
        ),
        (
            "two inout places of one call, one inside the other",
            TWO_PLACES,
            Changes(|program| {
                let (_, places) = lent_to(program, "both");
                let pair = &mut program.writebacks[places];
                pair[1].source.place.root = pair[0].source.place.root;
            }),
            Refused("the inout places of one call do not overlap"),
        ),
        (
            "an inout place in a cell the call's closure writes",
            SHARED_CALL,
            Changes(|program| {
                let cell = body_named(program, "main").cells[0];
                let (_, places) = lent_to(program, "bump");
                program.writebacks[places][0].source.place.root = Root::Local(cell);
            }),
            Refused("no closure a call takes reaches one of the call's inout places"),
        ),
        (
            "a closure that shares a cell passed to a function that keeps it",
            TWICE_SHARED,
            Changes(|program| call_instead(program, "twice", "keep")),
            Refused(
                "a closure that shares a cell is only called, or passed to a function that only calls it, while the cell lives",
            ),
        ),
        (
            "a closure that writes its own copy of a cell",
            SHARED_CALL,
            Changes(|program| {
                for source in program.captures.iter_mut().flatten() {
                    if let CaptureSrc::Shared(root) = *source {
                        *source = CaptureSrc::Boxed(root);
                    }
                }
            }),
            Refused("a closure never writes a cell that holds its own copy"),
        ),
        (
            "a callback whose declaration passes another type",
            CALLBACK,
            Changes(|program| {
                use wizir::foreign::binding::{Cross, Scalar};
                let binding = std::sync::Arc::make_mut(&mut program.bindings[0].binding);
                let Cross::Callback(callback) = &mut binding.functions[0].params[0] else {
                    panic!("a callback");
                };
                callback.params[0] = Scalar::Float;
            }),
            Refused("a host call's operands are what its declaration member takes"),
        ),
        (
            "a user struct named as the prelude's arena",
            BOXED,
            Changes(|program| {
                let holder = |info: &wizir::run_world::RunStruct| info.name.ends_with("Holder");
                let holder = program.world.structs.iter().position(holder);
                let id = wizir::ids::StructId(holder.expect("the struct") as u32);
                program
                    .world
                    .domains
                    .as_mut()
                    .expect("the prelude's domains")
                    .arena = id;
            }),
            Malformed("the image's domains are the prelude's Arena and Graph"),
        ),
        (
            "a vacancy left by an element that owns nothing",
            METER,
            Changes(scalar_vacancy),
            Refused("a move out of a list takes an element that owns something"),
        ),
        (
            "a restart policy that is another struct",
            LABELLED,
            Changes(|program| call_instead(program, "restart", "label")),
            Refused("a restart policy is one Int limit"),
        ),
        (
            "function values compared by generic code",
            COMPARED,
            Changes(|program| functions_for(program, [7, 8])),
            Refused("a value that is compared, ordered, hashed or shown has the trait for it"),
        ),
        (
            "function values sorted by a builtin",
            COMPARED,
            Changes(|program| functions_for(program, [17, 18])),
            Refused("a value that is compared, ordered, hashed or shown has the trait for it"),
        ),
        (
            "a format wider than the source allows",
            LABELLED,
            Changes(|program| {
                program.specs.push(wizir::expr::FormatSpec {
                    align: None,
                    plus: false,
                    zero: false,
                    width: None,
                    comma: false,
                    precision: Some(65_536),
                    kind: None,
                });
            }),
            Malformed("a format's width and precision are at most 65535"),
        ),
        (
            "a call's closure reaches a sibling of its inout place",
            SIBLINGS,
            Changes(|_| {}),
            Prints("[1, 1] [2, 1] [2]\n"),
        ),
        (
            "a constant two tasks fill, whose first value is freed",
            ENTRIES,
            Changes(|program| {
                let table = function_of(program, "table");
                program.consts[0] = program.fns[table.0 as usize];
            }),
            Prints("5000\n5000 5000\n"),
        ),
        (
            "an image runs to its output",
            "fn main() uses io {\n print(\"hello\")\n}\n",
            Changes(|_| {}),
            Prints("hello\n"),
        ),
    ];
    let failures: Vec<String> = rows
        .iter()
        .filter_map(|(name, source, change, outcome)| {
            let wrong = outcome_differs(source, change, outcome)?;
            Some(format!("{name}: {wrong}"))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// How the mutated image fares other than `outcome` says; one that runs does so on the VM and as
/// native code.
fn outcome_differs(source: &str, change: &Change, outcome: &Outcome) -> Option<String> {
    let mutated = |mut program: Program| {
        assert_eq!(verify_program(&program), Ok(()), "{source}");
        let bytes = match change {
            Change::Program(mutate) => {
                mutate(&mut program);
                wizir::image::encode(&program).unwrap_or_else(|error| panic!("{error}: {source}"))
            }
            Change::Bytes(corrupt) => {
                let (mut bytes, fields) = wizir::image::encode_fields(&program).unwrap();
                corrupt(&mut bytes, &fields);
                bytes
            }
        };
        wizir::image::decode(&bytes)
    };
    let decoded = mutated(crate::vm::seeds::compile_source(source));
    let expected = match (outcome, &decoded) {
        (Outcome::Refused(expected), Err(ImageError::Unverified(error))) => {
            return (error.invariant != *expected).then(|| error.to_string());
        }
        (Outcome::Malformed(expected), Err(ImageError::Malformed { reason, .. })) => {
            return (reason != expected).then(|| (*reason).to_string());
        }
        (Outcome::UnknownVersion(expected), Err(ImageError::UnknownVersion(version))) => {
            return (version != expected).then(|| format!("version {version}"));
        }
        (Outcome::Verifies, Ok(_)) => return None,
        (Outcome::Traps(_) | Outcome::Prints(_), Ok(_)) => outcome,
        (_, Ok(_)) => return Some("accepted".to_string()),
        (_, Err(error)) => return Some(format!("{error:?}")),
    };
    let vm = on_vm(decoded.as_ref().expect("an accepted image"));
    let as_expected = match expected {
        Outcome::Traps(message) => vm.1.as_ref().is_some_and(|end| end.contains(*message)),
        Outcome::Prints(printed) => vm.1.is_none() && vm.0 == *printed,
        _ => unreachable!("a run outcome"),
    };
    if !as_expected {
        return Some(format!("the VM {vm:?}"));
    }
    #[cfg(not(target_family = "wasm"))]
    {
        let native = on_native(
            &mutated(crate::vm::seeds::compile_mono_source(source))
                .expect("an accepted monomorphized image"),
        );
        if native != vm {
            return Some(format!("the VM {vm:?}, native code {native:?}"));
        }
    }
    None
}

/// Every place and capture body `index` names, with the mode it is read by.
#[cfg(not(target_family = "wasm"))]
fn operands(program: &mut Program, index: usize) -> Vec<(&mut Root, Option<&mut Mode>)> {
    let body = &mut program.bodies[index];
    let mut calls = std::collections::HashSet::new();
    let mut closures = std::collections::HashSet::new();
    let mut found: Vec<(&mut Root, Option<&mut Mode>)> = Vec::new();
    for op in &mut body.code {
        match op {
            Op::Load(_, source) | Op::Decompose(_, source, _) => {
                found.push((&mut source.place.root, Some(&mut source.mode)));
            }
            Op::Store(place, source) | Op::WritePath(place, source) => {
                found.push((&mut place.root, None));
                found.push((&mut source.place.root, Some(&mut source.mode)));
            }
            Op::TupleWrite(root, ..) | Op::CheckPlace(root, _) => found.push((root, None)),
            Op::Call(.., writebacks) => {
                calls.insert(*writebacks as usize);
            }
            Op::Closure(_, _, captures) => {
                closures.insert(*captures as usize);
            }
            _ => {}
        }
    }
    for (at, writebacks) in program.writebacks.iter_mut().enumerate() {
        if calls.contains(&at) {
            for writeback in writebacks {
                let source = &mut writeback.source;
                found.push((&mut source.place.root, Some(&mut source.mode)));
            }
        }
    }
    for (at, captures) in program.captures.iter_mut().enumerate() {
        if closures.contains(&at) {
            for capture in captures {
                found.push(match capture {
                    CaptureSrc::Shared(root) | CaptureSrc::Boxed(root) => (root, None),
                    CaptureSrc::Snapshot(source) => {
                        (&mut source.place.root, Some(&mut source.mode))
                    }
                });
            }
        }
    }
    found
}

/// Each place a body names is given each other root and mode in turn: the verifier refuses the
/// image, or the VM and native code run it alike.
#[cfg(not(target_family = "wasm"))]
#[test]
fn an_image_with_one_place_changed_is_refused_or_runs_alike() {
    let sources = [
        // A lent closure's two inout places, in cells it shares.
        "fn both(a: inout List<Int>, b: inout Int) {\n a.push(4)\n b = 9\n}\n\
         fn run(f: fn()) {\n f()\n}\n\
         fn main() uses io {\n var xs = [1]\n var ys = [2]\n\
         run(fn() { both(&xs, &ys[0]) })\n print(\"{xs} {ys}\")\n}\n",
        // A kept closure run twice, which changes its own copy of a snapshot.
        "fn grow(xs: inout List<Int>) {\n xs.push(4)\n}\n\
         fn main() uses io {\n let xs = [1]\n\
         let size = fn() -> Int {\n var own = xs\n own[0] = 3\n grow(&own)\n own = [own.len()]\n own[0]\n }\n\
         let sizes = [size(), size()]\n print(\"{xs} {sizes}\")\n}\n",
    ];
    let mut failures = Vec::new();
    for source in sources {
        let mut program = crate::vm::seeds::compile_mono_source(source);
        let module = body_named(&mut program, "main").module;
        let written: Vec<usize> = (0..program.bodies.len())
            .filter(|&index| program.bodies[index].module == module)
            .collect();
        let mut ran = 0;
        for index in written {
            let body = &program.bodies[index];
            let roots: Vec<Root> = (0..body.registers)
                .map(Root::Local)
                .chain((0..body.captures.len() as u32).map(Root::Capture))
                .collect();
            for at in 0..operands(&mut program, index).len() {
                let (root, mode) = operands(&mut program, index).swap_remove(at);
                let original = (*root, mode.map(|mode| *mode));
                let modes = match original.1 {
                    Some(_) => vec![Some(Mode::Copy), Some(Mode::Move), Some(Mode::Borrow)],
                    None => vec![None],
                };
                let set = |program: &mut Program, to: (Root, Option<Mode>)| {
                    let (root, mode) = operands(program, index).swap_remove(at);
                    *root = to.0;
                    if let (Some(mode), Some(to)) = (mode, to.1) {
                        *mode = to;
                    }
                };
                for &root in &roots {
                    for &mode in &modes {
                        set(&mut program, (root, mode));
                        if let Ok(bytes) = wizir::image::encode(&program)
                            && let Ok(changed) = wizir::image::decode(&bytes)
                        {
                            let place = format!(
                                "{} place {at} as {root:?} {mode:?}",
                                program.bodies[index].name
                            );
                            ran += 1;
                            let (vm, native) = (on_vm(&changed), on_native(&changed));
                            if vm != native {
                                failures.push(format!(
                                    "{place}: the VM {vm:?}, native code {native:?}"
                                ));
                            }
                        }
                    }
                }
                set(&mut program, original);
            }
        }
        assert!(ran > 0, "no changed image runs: {source}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn on_vm(program: &Program) -> (String, Option<String>) {
    let launch = wizexec::authority::Launch::unflagged_for(program);
    ran(|driver, profile| crate::vm::run_compiled_main(program, &launch, driver, profile))
}

#[cfg(not(target_family = "wasm"))]
fn on_native(program: &Program) -> (String, Option<String>) {
    ran(|driver, profile| {
        let record = wizexec::authority::record::LaunchRecord {
            launch: wizexec::authority::Launch::unflagged_for(program),
            profile,
        };
        let loaded = wizgen::load(program, &record).expect("native code");
        loaded.run(driver)
    })
}

fn ran(
    run: impl FnOnce(
        &mut wizexec::runtime::SimulationDriver,
        wizexec::execution::ExecutionProfile,
    ) -> wizexec::interp::RunOutcome,
) -> (String, Option<String>) {
    let profile = wizexec::execution::ExecutionProfile::default();
    let mut driver =
        wizexec::runtime::SimulationDriver::with_profile(crate::interp::TEST_SEED, profile);
    driver.strategy = wizexec::runtime::ScheduleStrategy::Fifo;
    wizexec::interp::heap::reset_counters();
    let outcome = run(&mut driver, profile);
    let counted = wizexec::interp::heap::counters();
    let kept = counted.allocations - counted.logical_frees;
    let leak = (kept != 0).then(|| format!("{kept} objects never freed"));
    (
        driver.stdout_text(),
        leak.or(outcome.failure).or(outcome.entry_error),
    )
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
