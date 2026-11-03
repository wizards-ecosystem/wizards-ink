use super::*;

const LOOP_FORMS: &str = "\
fn exclusive(n: Int) -> Int {
    var total = 0
    for i in 0..n {
        total = total + i
    }
    total
}

fn over_list(xs: List<Int>) -> Int {
    var total = 0
    for x in xs {
        total = total + x
    }
    total
}

fn over_map(m: Map<Int, Int>) -> Int {
    var total = 0
    for (k, v) in m {
        total = total + k + v
    }
    total
}

fn with_continue(n: Int) -> Int {
    var total = 0
    for i in 0..n {
        if i % 2 == 0 {
            continue
        }
        total = total + i
    }
    total
}

fn with_break(n: Int) -> Int {
    var total = 0
    for i in 0..n {
        if i > 5 {
            break
        }
        total = total + i
    }
    total
}

fn double_all(xs: inout List<Int>) {
    for i in 0..xs.len() {
        xs[i] *= 2
    }
}

fn main() uses io {
    var xs = [1, 2, 3]
    double_all(&xs)
    let m = [1: 2, 3: 4]
    print(\"{exclusive(4)} {over_list(xs)} {over_map(m)} {with_continue(5)} {with_break(9)}\")
}
";

fn compile(source: &str) -> (crate::check::Checked, Program) {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string())
            .expect("the fixture analyzes"),
    ])
    .expect("the prelude loads");
    let checked = crate::project::check_modules(&modules, 0).expect("the fixture checks");
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty()),
        "the fixture checks cleanly"
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("the fixture compiles");
    (checked, program)
}

fn native(program: &Program) -> NativeProgram {
    NativeProgram::compile(program).expect("the integer subset lowers natively")
}

#[test]
fn every_compiled_loop_form_licenses_its_step() {
    let (_, program) = compile(LOOP_FORMS);
    for name in [
        "exclusive",
        "over_list",
        "over_map",
        "with_continue",
        "with_break",
        "double_all",
    ] {
        let body = program
            .bodies()
            .iter()
            .find(|body| body.name == name)
            .unwrap_or_else(|| panic!("{name} has a body"));
        let guards = RangeGuards::analyze(body, &program);
        let steps: Vec<_> = body
            .code
            .iter()
            .enumerate()
            .filter_map(|(pc, op)| match *op {
                Op::IncrementInt(reg, _) => Some((pc, reg)),
                _ => None,
            })
            .collect();
        assert!(
            !steps.is_empty(),
            "{name} has no range step:\n{:?}",
            body.code
        );
        for (pc, reg) in steps {
            assert!(
                guards.step_fits(pc, reg),
                "{name}: the step at {pc} is not licensed:\n{:?}",
                body.code
            );
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn dominics_overflow_example_traps_at_the_addition() {
    let program = integer_program(
        vec![
            Op::Int(1, i64::MAX),
            Op::Int(2, 7),
            Op::AddInt(3, 1, 2),
            Op::RemIntImm(4, 3, 8),
            Op::Return(4),
        ],
        5,
        0,
        &[],
    );
    assert!(facts(&program).nonnegative_at(3, 3));
    assert_eq!(
        native(&program).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Trapped(NativeTrap {
            body: BodyId(0),
            pc: 2,
            kind: NativeTrapKind::AddOverflow,
        }))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn an_unguarded_increment_traps_where_the_vm_does() {
    let program = integer_program(
        vec![Op::Int(0, i64::MAX), Op::IncrementInt(0, 2), Op::Return(0)],
        1,
        0,
        &[],
    );
    assert!(!guards(&program).step_fits(1, 0));
    assert_eq!(
        native(&program).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Trapped(NativeTrap {
            body: BodyId(0),
            pc: 1,
            kind: NativeTrapKind::AddOverflow,
        }))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_guarded_increment_keeps_the_unchecked_step_up_to_the_largest_int() {
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, 0),
            Op::Int(2, 10),
            Op::JumpIfIntGe(1, 2, 6),
            Op::AddInt(0, 0, 1),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        3,
        0,
        &[],
    );
    assert!(guards(&program).step_fits(5, 1));
    assert_eq!(
        native(&program).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Returned(NativeValue::Int(45)))
    );
    let program = integer_program(
        vec![
            Op::Int(0, 0),
            Op::Int(1, i64::MAX - 2),
            Op::Int(2, i64::MAX),
            Op::JumpIfIntGe(1, 2, 6),
            Op::AddIntImm(0, 0, 1),
            Op::IncrementInt(1, 3),
            Op::Return(0),
        ],
        3,
        0,
        &[],
    );
    assert!(guards(&program).step_fits(5, 1));
    assert_eq!(
        native(&program).run_scalar(BodyId(0), &[]),
        Ok(NativeOutcome::Returned(NativeValue::Int(2)))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn the_loop_review_program_returns_its_negative_variant_natively() {
    assert_eq!(
        native(&loop_review()).run_scalar(BodyId(0), &[NativeValue::Bool(false)]),
        Ok(NativeOutcome::Returned(NativeValue::Int(1)))
    );
    let mut negative = loop_review();
    negative.bodies[0].code[8] = Op::Int(2, -1);
    assert_eq!(
        native(&negative).run_scalar(BodyId(0), &[NativeValue::Bool(false)]),
        Ok(NativeOutcome::Returned(NativeValue::Int(-1)))
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn an_inout_writeback_followed_by_a_remainder_agrees_between_the_vm_and_native() {
    let (checked, program) = compile(
        "fn negate(x: inout Int) {
    x = 0 - x - 1
}

fn main() uses io {
    var x = 5
    negate(&x)
    var total = 0
    for _ in 0..3 {
        total = total + x % 8
    }
    print(\"{total}\")
}
",
    );
    let native = NativeProgram::compile(&program).expect("the fixture lowers");
    let main = checked.main_fn().expect("main");
    let main_body = program.fn_body(main).expect("main body");
    assert_eq!(native.require_native_hot_paths(&program, main_body), Ok(()));
    let code = &program.body(main_body).code;
    let call = code
        .iter()
        .position(
            |op| matches!(op, Op::Call(_, Callee::Fn(_), _, _, writebacks) if *writebacks != 0),
        )
        .expect("the writeback call");
    let remainder = code
        .iter()
        .position(|op| matches!(op, Op::RemIntImm(_, _, 8)))
        .expect("the remainder");
    assert!(call < remainder);
    assert!(!native.supports_region(main_body, call));
    let run = |use_native: bool| {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let mut driver = crate::runtime::ProductionDriver::new(
            Vec::new(),
            crate::interp::eval::TEST_SEED,
            &mut stdout,
            &mut stderr,
        );
        let result = if use_native {
            crate::vm::Vm::new_native(&program, &checked, &mut driver, &native)
                .expect("native vm")
                .call_named_fn(main)
        } else {
            crate::vm::Vm::new(&program, &checked, &mut driver)
                .expect("vm")
                .call_named_fn(main)
        };
        assert!(result.is_ok());
        drop(driver);
        String::from_utf8(stdout).expect("utf-8")
    };
    let vm = run(false);
    assert_eq!(vm.trim(), "-18");
    assert_eq!(run(true), vm);
}
