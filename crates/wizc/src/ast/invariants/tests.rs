use super::*;

use crate::ast::ClosureId;
use crate::compiler_control::CompilerLimits;
use crate::db::phase::with_test_meter;

const VALID: &str = include_str!("../../../../../examples/v0.2/resources.wzi");
const CLOSURE: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/check/a_closure_escapes_exactly_when_the_callee_can_keep_it-01.wzi"
);
const RECOVERED: &str = include_str!(
    "../../../tests/fixtures/embedded/syntax-errors/type-syntax/opaque_is_a_keyword_not_a_name-01.wzi"
);

fn valid(source: &str, module: &Module) -> bool {
    with_test_meter(CompilerLimits::V1, source, |meter, _| {
        check(source, module, meter)
    })
    .0
    .unwrap()
}

#[test]
fn valid_and_recovered_arenas_have_bounded_source_and_acyclic_references() {
    for source in ["", VALID, CLOSURE, RECOVERED] {
        let lowered = crate::lower::lower(source).unwrap();
        assert!(valid(source, &lowered.module));
    }
}

#[test]
fn checked_in_acceptance_and_library_sources_retain_arena_integrity() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut pending = vec![
        root.join("examples/v0.1"),
        root.join("examples/v0.2"),
        root.join("crates/wizc/src/prelude.wzi"),
    ];
    let mut checked = 0;
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            pending.extend(
                std::fs::read_dir(path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
        } else if path.extension().is_some_and(|extension| extension == "wzi") {
            let source = std::fs::read_to_string(&path).unwrap();
            let lowered = crate::lower::lower(&source).unwrap();
            assert!(valid(&source, &lowered.module), "{}", path.display());
            checked += 1;
        }
    }
    assert!(
        checked >= 18,
        "acceptance and library source set: {checked}"
    );
}

#[test]
fn invalid_spans_item_roots_and_expression_pattern_type_cycles_are_refused() {
    let original = crate::lower::lower(VALID).unwrap().module.clone();
    assert!(!original.exprs.is_empty() && !original.pats.is_empty() && !original.types.is_empty());
    for corruption in 0..7 {
        let mut module = original.clone();
        match corruption {
            0 => module.exprs[0].span.end = VALID.len() as u32 + 1,
            1 => module.exprs[0].kind = ExprKind::Try(ExprId(u32::MAX)),
            2 => module.exprs[0].kind = ExprKind::Try(ExprId(0)),
            3 => module.pats[0].kind = PatKind::Tuple(vec![PatId(0)]),
            4 => module.types[0].kind = TypeRefKind::Optional(TypeId(0)),
            5 => {
                let function = module
                    .items
                    .iter_mut()
                    .find_map(|item| match item {
                        Item::Fn(function) => Some(function),
                        _ => None,
                    })
                    .unwrap();
                function.body = ExprId(u32::MAX);
            }
            _ => module.truncated.push(ExprId(u32::MAX)),
        }
        assert!(!valid(VALID, &module), "corruption {corruption}");
    }
}

#[test]
fn external_names_and_payload_labels_are_checked() {
    let source = "struct Point {\n    x: Int as \"left\"\n}\n\nenum Shape {\n    Disc(radius: Float as \"r\", at: Int)\n}\n";
    let original = crate::lower::lower(source).unwrap().module.clone();
    assert!(valid(source, &original));
    let past_the_end = crate::span::Span::new(source.len() as u32, source.len() as u32 + 1);
    for corruption in 0..4 {
        let mut module = original.clone();
        let [Item::Struct(point), Item::Enum(shape)] = module.items.as_mut_slice() else {
            panic!("a struct and an enum");
        };
        let disc = &mut shape.variants[0];
        match corruption {
            0 => point.fields[0].external.as_mut().unwrap().span = past_the_end,
            1 => disc.externals[0].as_mut().unwrap().span = past_the_end,
            2 => {
                disc.externals.pop();
            }
            _ => {
                disc.labels.pop();
                disc.externals.pop();
            }
        }
        assert!(!valid(source, &module), "corruption {corruption}");
    }
}

#[test]
fn marked_pattern_children_cannot_form_cross_arena_cycles() {
    let source = "fn main() { match value { \"{nested}\" => 0 } }\n";
    let original = crate::lower::lower(source).unwrap().module.clone();
    assert!(valid(source, &original));
    let owner = original
        .exprs
        .iter()
        .position(|expr| matches!(expr.kind, ExprKind::Match { .. }))
        .unwrap();
    let pattern = original
        .pats
        .iter()
        .position(|pat| matches!(pat.kind, PatKind::Missing(_)))
        .unwrap();
    for child in [ExprId(owner as u32), ExprId(u32::MAX)] {
        let mut module = original.clone();
        module.pats[pattern].kind = PatKind::Missing(vec![child]);
        assert!(!valid(source, &module));
    }
}

#[test]
fn closure_indexes_are_bijective_and_source_owned() {
    let original = crate::lower::lower(CLOSURE).unwrap().module.clone();
    let (&expr, &id) = original.closure_ids.iter().next().unwrap();
    for corruption in 0..4 {
        let mut module = original.clone();
        match corruption {
            0 => {
                module.closure_exprs.remove(&id);
            }
            1 => {
                module.closure_exprs.insert(id, ExprId(u32::MAX));
            }
            2 => {
                module.exprs[expr.0 as usize].kind =
                    ExprKind::Int(crate::numeric::Exact::from_i64(0));
            }
            _ => {
                let bad = ClosureId::new(ItemId::Item(u32::MAX), 0);
                module.closure_ids.insert(expr, bad);
                module.closure_exprs.remove(&id);
                module.closure_exprs.insert(bad, expr);
            }
        }
        assert!(!valid(CLOSURE, &module), "corruption {corruption}");
    }
}

#[test]
fn arena_inspection_exact_work_refusal_cancellation_and_panic_are_unpublished() {
    let module = crate::lower::lower(CLOSURE).unwrap().module.clone();
    let run = |limits| with_test_meter(limits, CLOSURE, |meter, _| check(CLOSURE, &module, meter));
    let (baseline, usage) = run(CompilerLimits::V1);
    assert!(baseline.unwrap());
    assert!(usage.work > 0 && usage.storage > 0);
    assert_eq!(
        run(CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }),
        (Ok(true), usage)
    );
    for limits in [
        CompilerLimits {
            work: usage.work - 1,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            storage: usage.storage - 1,
            ..CompilerLimits::V1
        },
    ] {
        assert!(matches!(
            run(limits).0,
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let (result, _) = with_test_meter(CompilerLimits::V1, CLOSURE, |meter, control| {
        control.cancel_handle().cancel();
        check(CLOSURE, &module, meter)
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    let mut wrong = module.clone();
    wrong.exprs[0].kind = ExprKind::Try(ExprId(0));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_test_meter(CompilerLimits::V1, CLOSURE, |meter, _| {
                assert!(check(CLOSURE, &wrong, meter)?);
                Ok(())
            })
        }))
        .is_err()
    );
    assert!(valid(
        CLOSURE,
        &crate::lower::lower(CLOSURE).unwrap().module
    ));
}

#[test]
fn recovery_marks_validate_retained_operand_references() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/syntax-errors/faucet/recovery_operands-01.wzi"
    );
    let original = crate::lower::lower(source).unwrap();
    assert!(valid(source, &original.module));
    let mark = original
        .module
        .exprs
        .iter()
        .position(|expr| matches!(expr.kind, ExprKind::Missing(_)))
        .unwrap();
    for child in [ExprId(u32::MAX), ExprId(mark as u32)] {
        let mut corrupted = original.module.clone();
        corrupted.exprs[mark].kind = ExprKind::Missing(vec![child]);
        assert!(!valid(source, &corrupted));
    }
}
