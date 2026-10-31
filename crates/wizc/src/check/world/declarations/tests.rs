use super::*;

use crate::check::traits::Trait;
use crate::check::types::materialize::Controlled;
use crate::compiler_control::materialize::Budget;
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

fn ty(module: &mut ast::Module, kind: ast::TypeRefKind, span: Span) -> ast::TypeId {
    let id = ast::TypeId(module.types.len() as u32);
    module.types.push(ast::TypeRef { kind, span });
    id
}

fn path(module: &mut ast::Module, text: &str, start: u32) -> ast::TypeId {
    let kind = ast::TypeRefKind::Path {
        segments: vec![name(text, start)],
        args: Vec::new(),
    };
    ty(module, kind, Span::new(start, start))
}

fn param(module: &mut ast::Module, bounds: &[(&str, u32)]) -> ast::GenericParam {
    ast::GenericParam {
        name: name("T", 0),
        bounds: bounds
            .iter()
            .map(|(text, start)| path(module, text, *start))
            .collect(),
    }
}

fn resolve_controlled(
    budget: &dyn Budget,
    module: &ast::Module,
    params: &[ast::GenericParam],
) -> Result<Vec<TraitSet>, CompilerError> {
    resolve_bounds_with(&Controlled(budget), module, params)
}

#[test]
fn declaration_keys_pay_before_text_copy_or_numeric_conversion() {
    for (name, expected, work, storage) in [
        (name("abc", 0), "abc", 5, 4),
        (name("", 12), "\u{0}12", 6, 4),
        (name("", 1234), "\u{0}1234", 9, 8),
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
    let mut module = ast::Module::default();
    let unbounded = vec![param(&mut module, &[])];
    let ordered = vec![param(&mut module, &[("Ord", 3)])];
    for (params, expected, work, storage) in [
        (Vec::new(), Vec::new(), 2, 64),
        (unbounded, vec![TraitSet::new()], 9, 224),
        (
            ordered,
            vec![TraitSet::from([Trait::Eq, Trait::Ord])],
            33,
            448,
        ),
    ] {
        let budget = control(work, storage);
        let actual = resolve_controlled(&budget, &module, &params).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(
            ordinary(resolve_bounds_with(&Ordinary, &module, &params)),
            expected
        );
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
                resolve_controlled(&control(work, storage), &module, &params),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }
    }
}

/// A bound that names no derived trait, with a path or arguments or under
/// another name, is an interface bound that signature lowering reads once
/// imports resolve; a bound the parser already refused says nothing more.
#[test]
fn bounds_other_than_derived_traits_are_left_to_signature_lowering() {
    let mut module = ast::Module::default();
    let int = path(&mut module, "Int", 13);
    let iterator = ty(
        &mut module,
        ast::TypeRefKind::Path {
            segments: vec![name("Iterator", 4)],
            args: vec![int],
        },
        Span::new(4, 17),
    );
    let qualified = ty(
        &mut module,
        ast::TypeRefKind::Path {
            segments: vec![name("shapes", 20), name("Describe", 27)],
            args: Vec::new(),
        },
        Span::new(20, 35),
    );
    let missing = ty(&mut module, ast::TypeRefKind::Missing, Span::new(38, 38));
    let ord = path(&mut module, "Ord", 40);
    let describe = path(&mut module, "Describe", 45);
    let params = [ast::GenericParam {
        name: name("T", 0),
        bounds: vec![iterator, qualified, missing, ord, describe],
    }];
    let budget = control(1024, 4096);
    let actual = resolve_controlled(&budget, &module, &params).unwrap();
    assert_eq!(actual, [TraitSet::from([Trait::Eq, Trait::Ord])]);
    assert_eq!(
        ordinary(resolve_bounds_with(&Ordinary, &module, &params)),
        actual
    );
}
