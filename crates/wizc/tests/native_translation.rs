#![cfg(not(target_family = "wasm"))]

mod native_reference;

use wizc::execution::{ExecutionOptions, ExecutionProfile, FailureSite, TaskKey};
use wizc::native::{NativeOutcome, NativeProgram, NativeTrapKind, NativeValue};
use wizc::vm::code::{BodyId, Op, Program};
use wizc::{project, vm};

use native_reference::{Answer, Binary, Trap, Value};

struct Domain {
    program: Program,
    native: NativeProgram,
    cases: usize,
}

impl Domain {
    fn new() -> Self {
        let program = vm_program(include_str!("fixtures/g023/native-translation.wzi"));
        let native = NativeProgram::compile(&program).unwrap();
        Self {
            program,
            native,
            cases: 0,
        }
    }

    fn check(&mut self, name: &str, args: &[NativeValue], expected: Answer, failure_body: &str) {
        self.cases += 1;
        let id = body(&self.program, name);
        assert!(
            self.native.supports(id),
            "{name} must have complete native lowering: {:?}",
            self.program.body(id)
        );
        let actual = self
            .native
            .run_scalar_with_profile(id, args, ExecutionProfile::default())
            .unwrap_or_else(|error| panic!("{name} {args:?}: incomplete native exit: {error}"));
        match (actual, expected) {
            (NativeOutcome::Returned(actual), Ok(expected)) => {
                assert_eq!(value(actual), expected, "{name} {args:?}");
            }
            (NativeOutcome::Trapped(actual), Err(expected)) => {
                assert_eq!(actual.kind, trap(expected), "{name} {args:?}");
                assert_eq!(
                    actual.body,
                    body(&self.program, failure_body),
                    "{name} {args:?}"
                );
                let failed = self.program.body(actual.body);
                assert!(
                    owns_trap(failed.code[actual.pc as usize], actual.kind),
                    "{name} {args:?}"
                );
                assert!(!failed.spans[actual.pc as usize].is_empty());
            }
            (actual, expected) => panic!("{name} {args:?}: {actual:?} != {expected:?}"),
        }
    }
}

fn vm_program(source: &str) -> Program {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "native_translation.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked
            .module_tables()
            .iter()
            .flat_map(|table| &table.diagnostics)
            .collect::<Vec<_>>()
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    vm::compile(&checked, &units).unwrap()
}

fn body(program: &Program, name: &str) -> BodyId {
    let ids: Vec<_> = program
        .bodies()
        .iter()
        .enumerate()
        .filter(|(_, body)| body.name == name)
        .map(|(index, _)| BodyId(index as u32))
        .collect();
    assert_eq!(ids.len(), 1, "{name}");
    ids[0]
}

fn value(value: NativeValue) -> Value {
    match value {
        NativeValue::Int(n) => Value::Int(n),
        NativeValue::Float(n) => Value::Float(n.to_bits()),
        NativeValue::Bool(b) => Value::Bool(b),
        NativeValue::Unit => Value::Unit,
        NativeValue::Fixed(_) | NativeValue::Raw(_) => {
            unreachable!("the translated scalar subset is Int, Float, Bool and unit")
        }
    }
}

fn trap(trap: Trap) -> NativeTrapKind {
    match trap {
        Trap::Add => NativeTrapKind::AddOverflow,
        Trap::Sub => NativeTrapKind::SubOverflow,
        Trap::Mul => NativeTrapKind::MulOverflow,
        Trap::DivZero => NativeTrapKind::DivByZero,
        Trap::DivOverflow => NativeTrapKind::DivOverflow,
        Trap::RemZero => NativeTrapKind::RemByZero,
        Trap::Neg => NativeTrapKind::NegOverflow,
        Trap::FloatAdd => NativeTrapKind::FloatAddOverflow,
        Trap::FloatSub => NativeTrapKind::FloatSubOverflow,
        Trap::FloatMul => NativeTrapKind::FloatMulOverflow,
        Trap::FloatDiv => NativeTrapKind::FloatDivOverflow,
    }
}

fn owns_trap(op: Op, kind: NativeTrapKind) -> bool {
    use NativeTrapKind::*;
    match kind {
        AddOverflow => matches!(op, Op::AddInt(..) | Op::AddIntImm(..)),
        SubOverflow => matches!(op, Op::SubInt(..) | Op::SubIntImm(..)),
        MulOverflow => matches!(op, Op::MulInt(..) | Op::MulIntImm(..)),
        DivByZero => matches!(op, Op::DivInt(..) | Op::DivIntImm(..) | Op::DivFloat(..)),
        DivOverflow => matches!(op, Op::DivInt(..) | Op::DivIntImm(..)),
        RemByZero => matches!(op, Op::RemInt(..) | Op::RemIntImm(..) | Op::RemFloat(..)),
        NegOverflow => matches!(op, Op::NegInt(..)),
        FloatAddOverflow => matches!(op, Op::AddFloat(..)),
        FloatSubOverflow => matches!(op, Op::SubFloat(..)),
        FloatMulOverflow => matches!(op, Op::MulFloat(..)),
        FloatDivOverflow => matches!(op, Op::DivFloat(..)),
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn complete_native_arithmetic_exhausts_the_named_finite_integer_and_float_domain() {
    let mut domain = Domain::new();
    for op in Binary::ALL {
        let name = format!("int_{}", op.name());
        for a in native_reference::INTS {
            for b in native_reference::INTS {
                domain.check(
                    &name,
                    &[NativeValue::Int(a), NativeValue::Int(b)],
                    native_reference::integer(op, a, b),
                    &name,
                );
            }
        }
        if matches!(op, Binary::Rem) {
            continue;
        }
        let name = format!("float_{}", op.name());
        for a in native_reference::FLOATS {
            for b in native_reference::FLOATS {
                domain.check(
                    &name,
                    &[NativeValue::Float(a), NativeValue::Float(b)],
                    native_reference::float(op, a, b),
                    &name,
                );
            }
        }
    }
    for a in native_reference::INTS {
        domain.check(
            "int_neg",
            &[NativeValue::Int(a)],
            native_reference::integer_neg(a),
            "int_neg",
        );
    }
    for a in native_reference::FLOATS {
        domain.check(
            "float_neg",
            &[NativeValue::Float(a)],
            Ok(Value::Float((-a).to_bits())),
            "float_neg",
        );
    }
    assert_eq!(domain.cases, 1_767);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn complete_native_control_immediates_calls_and_short_circuit_failures_match_the_reference() {
    let mut domain = Domain::new();
    for flag in [false, true] {
        for a in native_reference::INTS {
            for b in native_reference::INTS {
                domain.check(
                    "int_select",
                    &[
                        NativeValue::Bool(flag),
                        NativeValue::Int(a),
                        NativeValue::Int(b),
                    ],
                    Ok(Value::Int(if flag { a } else { b })),
                    "int_select",
                );
                let divided = native_reference::integer(Binary::Div, a, b);
                let args = [
                    NativeValue::Bool(flag),
                    NativeValue::Int(a),
                    NativeValue::Int(b),
                ];
                domain.check(
                    "int_guarded_div",
                    &args,
                    if flag { divided } else { Ok(Value::Int(a)) },
                    "int_guarded_div",
                );
                for (name, skip) in [("bool_guarded_and", !flag), ("bool_guarded_or", flag)] {
                    let expected = if skip {
                        Ok(Value::Bool(flag))
                    } else {
                        divided.map(|answer| {
                            let Value::Int(n) = answer else {
                                unreachable!()
                            };
                            Value::Bool(n > 0)
                        })
                    };
                    domain.check(name, &args, expected, name);
                }
            }
        }
        for a in native_reference::FLOATS {
            for b in native_reference::FLOATS {
                domain.check(
                    "float_select",
                    &[
                        NativeValue::Bool(flag),
                        NativeValue::Float(a),
                        NativeValue::Float(b),
                    ],
                    Ok(Value::Float(if flag { a } else { b }.to_bits())),
                    "float_select",
                );
            }
        }
        for b in [false, true] {
            for (name, expected) in [
                ("bool_and", flag && b),
                ("bool_or", flag || b),
                ("bool_eq", flag == b),
                ("bool_ne", flag != b),
            ] {
                domain.check(
                    name,
                    &[NativeValue::Bool(flag), NativeValue::Bool(b)],
                    Ok(Value::Bool(expected)),
                    name,
                );
            }
        }
        domain.check(
            "bool_not",
            &[NativeValue::Bool(flag)],
            Ok(Value::Bool(!flag)),
            "bool_not",
        );
    }
    for a in native_reference::INTS {
        for op in [
            Binary::Add,
            Binary::Sub,
            Binary::Mul,
            Binary::Div,
            Binary::Rem,
        ] {
            let name = format!("int_{}_immediate", op.name());
            domain.check(
                &name,
                &[NativeValue::Int(a)],
                native_reference::integer(op, a, 2),
                &name,
            );
        }
        for b in native_reference::INTS {
            domain.check(
                "int_nested",
                &[NativeValue::Int(a), NativeValue::Int(b)],
                native_reference::integer(Binary::Add, a, b),
                "int_add",
            );
        }
    }
    for limit in 0..=7 {
        for (name, breaks) in [("sum_while", false), ("sum_break_continue", true)] {
            domain.check(
                name,
                &[NativeValue::Int(limit)],
                Ok(native_reference::sum(limit, breaks)),
                name,
            );
        }
    }
    domain.check("unit_value", &[], Ok(Value::Unit), "unit_value");
    domain.check("unit_equal", &[], Ok(Value::Bool(true)), "unit_equal");
    assert_eq!(domain.cases, 754);

    let root = body(&domain.program, "int_nested");
    for maximum in [0, 1, 2] {
        let profile = ExecutionOptions {
            max_call_depth: maximum,
        }
        .validate()
        .unwrap();
        let result = domain
            .native
            .run_scalar_with_profile(root, &[NativeValue::Int(2), NativeValue::Int(1)], profile)
            .unwrap();
        if maximum == 2 {
            assert_eq!(result, NativeOutcome::Returned(NativeValue::Int(3)));
        } else {
            let NativeOutcome::ResourceLimit(refusal) = result else {
                panic!("{result:?}")
            };
            assert_eq!(refusal.limit, maximum);
            assert_eq!(refusal.attempted, u64::from(maximum) + 1);
            assert_eq!(refusal.task, TaskKey::ROOT);
            assert_eq!(
                refusal.callee.name,
                if maximum == 0 {
                    "int_nested"
                } else {
                    "int_add"
                }
            );
            assert_eq!(matches!(refusal.site, FailureSite::HostEntry), maximum == 0);
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn native_validation_refuses_an_incomplete_body_instead_of_claiming_vm_fallback() {
    let program = vm_program(include_str!("fixtures/g023/mutating-depth.wzi"));
    let native = NativeProgram::compile(&program).unwrap();
    let scalar = vm_program(include_str!("fixtures/g023/native-translation.wzi"));
    let scalar_native = NativeProgram::compile(&scalar).unwrap();
    let remainder = body(&scalar, "float_rem");
    assert!(!scalar_native.supports(remainder));
    assert!(
        scalar_native
            .run_scalar(
                remainder,
                &[NativeValue::Float(1.0), NativeValue::Float(2.0)]
            )
            .is_err()
    );
    let root = body(&program, "main");
    assert!(!native.supports(root));
    assert!(native.run_scalar(root, &[]).is_err());
}
