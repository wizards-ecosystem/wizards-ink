use super::*;
use crate::check::infer::TableStorage;
use crate::check::traits::Trait;
use crate::check::types::materialize::Controlled;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerUsage};
use crate::span::Span;

fn control(work: u64, storage: u64) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn name(text: &str, start: u32) -> ast::Name {
    ast::Name {
        text: text.into(),
        span: Span::new(start, start),
    }
}

#[test]
fn declaration_keys_pay_before_text_copy_or_numeric_conversion() {
    for (name, expected, work, storage) in [
        (name("abc", 0), "abc", 4, 4),
        (name("", 12), "\u{0}12", 5, 4),
        (name("", 1234), "\u{0}1234", 8, 8),
    ] {
        let budget = control(work, storage);
        assert_eq!(key_of_with(&Controlled(&budget), &name).unwrap(), expected);
        assert_eq!(key_of(&name), expected);
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        for (work, storage) in [(work - 1, storage), (work, storage - 1)] {
            assert!(matches!(
                key_of_with(&Controlled(&control(work, storage)), &name),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }
    let cancelled = control(4, 4);
    cancelled.cancel_handle().cancel();
    assert!(matches!(
        key_of_with(&Controlled(&cancelled), &name("abc", 0)),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn generic_bound_resolution_owns_output_scratch_and_closed_members() {
    for (params, expected, work, storage) in [
        (Vec::new(), Vec::new(), 1, 64),
        (
            vec![ast::GenericParam {
                name: name("T", 0),
                bounds: Vec::new(),
            }],
            vec![TraitSet::new()],
            6,
            224,
        ),
        (
            vec![ast::GenericParam {
                name: name("T", 0),
                bounds: vec![name("Ord", 3)],
            }],
            vec![TraitSet::from([Trait::Eq, Trait::Ord])],
            27,
            448,
        ),
    ] {
        let bank = TableStorage::default();
        let budget = control(work, storage);
        let mut diagnostics = Vec::new();
        assert_eq!(
            resolve_bounds_with(&Controlled(&budget), &params, &mut diagnostics, &bank).unwrap(),
            expected
        );
        assert_eq!(
            ordinary(resolve_bounds_with(
                &Ordinary,
                &params,
                &mut diagnostics,
                &()
            )),
            expected
        );
        assert!(diagnostics.is_empty());
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work,
                storage,
                ..CompilerUsage::default()
            }
        );
        for (work, storage) in [(work - 1, storage), (work, storage - 1)] {
            assert!(matches!(
                resolve_bounds_with(
                    &Controlled(&control(work, storage)),
                    &params,
                    &mut diagnostics,
                    &bank,
                ),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }
}

#[test]
fn rejected_bound_keeps_diagnostic_order_and_later_valid_bounds() {
    let params = [ast::GenericParam {
        name: name("T", 0),
        bounds: vec![name("Missing", 3), name("Ord", 12), name("Other", 18)],
    }];
    let budget = control(1024, 4096);
    let mut diagnostics = Vec::new();
    let actual = resolve_bounds_with(
        &Controlled(&budget),
        &params,
        &mut diagnostics,
        &TableStorage::default(),
    )
    .unwrap();
    assert_eq!(actual, [TraitSet::from([Trait::Eq, Trait::Ord])]);
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[0].span, Span::new(3, 3));
    assert_eq!(diagnostics[1].span, Span::new(18, 18));
    assert_eq!(
        diagnostics[0].message,
        "no trait `Missing` — v0.2 derives Show, Eq, Ord, Hash, and Data structurally"
    );
    let mut ordinary_diagnostics = Vec::new();
    assert_eq!(
        ordinary(resolve_bounds_with(
            &Ordinary,
            &params,
            &mut ordinary_diagnostics,
            &()
        )),
        actual
    );
    assert_eq!(diagnostics, ordinary_diagnostics);
}
