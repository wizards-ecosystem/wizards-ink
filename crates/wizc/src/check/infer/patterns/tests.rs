use super::*;

use crate::ast::{ExprId, ExprKind};
use crate::check::ModuleTables;
use crate::check::infer::transactions::InferenceTransaction;
use crate::check::infer::{CheckerInput, resources};
use crate::check::world::World;

impl Patterns<'_, '_> {
    fn current_scope_bindings(
        &self,
    ) -> CheckResult<Vec<(String, crate::check::infer::resources::ScopeBinding)>> {
        self.checker.budget.work(1)?;
        match self.checker.body().scopes.last() {
            Some(scope) => materialize::sequence(self.checker.budget, scope, |(name, slot)| {
                self.checker.budget.nodes(1)?;
                Ok((copy_text(self.checker.budget, name)?, *slot))
            }),
            None => Ok(Vec::new()),
        }
    }
}

impl Checker<'_> {
    pub(in crate::check::infer) fn mark_pattern(
        &mut self,
        pat: PatId,
        shared: Option<&[(String, u32)]>,
    ) -> CheckResult<()> {
        Patterns::new(self, Mode::Match).mark_pattern(pat, shared)?;
        Ok(())
    }

    pub(in crate::check::infer) fn current_scope_bindings(
        &mut self,
    ) -> CheckResult<Vec<(String, crate::check::infer::resources::ScopeBinding)>> {
        Patterns::new(self, Mode::Match).current_scope_bindings()
    }
}

fn module() -> ast::Module {
    let mut ast = ast::Module::default();
    ast.exprs.push(ast::Expr {
        kind: ExprKind::Int(crate::numeric::Exact::from_i64(0)),
        span: Span::new(0, 100),
    });
    ast
}

fn pattern(ast: &mut ast::Module, kind: ast::PatKind) -> PatId {
    let id = PatId(ast.pats.len() as u32);
    ast.pats.push(ast::Pat {
        kind,
        span: Span::new(id.0 * 2 + 1, id.0 * 2 + 2),
    });
    id
}

fn name(ast: &mut ast::Module, text: &str) -> PatId {
    let span = Span::new(ast.pats.len() as u32 * 2 + 1, ast.pats.len() as u32 * 2 + 2);
    pattern(
        ast,
        ast::PatKind::Path {
            segments: vec![ast::Name {
                text: text.to_owned(),
                span,
            }],
            args: None,
        },
    )
}

fn with_pair(ast: &ast::Module, test: impl FnOnce(&mut Checker<'_>, &mut Checker<'_>)) {
    let mut world = World::new();
    let module = world.register_module("main", ast, &mut Vec::new());
    let control = crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    );
    let left_storage = crate::check::infer::resources::TableStorage::default();
    let right_storage = crate::check::infer::resources::TableStorage::default();
    let mut left = Checker::new(CheckerInput {
        budget: &control,
        world: &world,
        module_id: module,
        ast,
        const_tys: &[],
        tables: ModuleTables::default(),
        table_storage: &left_storage,
        generic_names: vec![],
        param_bounds: vec![],
    })
    .unwrap();
    let mut right = Checker::new(CheckerInput {
        budget: &control,
        world: &world,
        module_id: module,
        ast,
        const_tys: &[],
        tables: ModuleTables::default(),
        table_storage: &right_storage,
        generic_names: vec![],
        param_bounds: vec![],
    })
    .unwrap();
    left.push_body(ExprId(0), Ty::Int, false).unwrap();
    right.push_body(ExprId(0), Ty::Int, false).unwrap();
    test(&mut left, &mut right);
    left.assert_settled();
    right.assert_settled();
}

#[test]
fn destructuring_preserves_reserved_parameter_slots_and_binding_order() {
    let mut ast = module();
    let left = name(&mut ast, "left");
    let ignored = pattern(&mut ast, ast::PatKind::Wildcard(vec![]));
    let right = name(&mut ast, "right");
    let tuple = pattern(&mut ast, ast::PatKind::Tuple(vec![left, ignored, right]));
    let direct = name(&mut ast, "direct");
    with_pair(&ast, |checker, _| {
        let ty = Ty::Tuple(vec![Ty::Int, Ty::Bool, Ty::Str]);
        let tuple_slot = checker.reserve_param(false, ty.clone()).unwrap();
        let direct_slot = checker.reserve_param(true, Ty::Bool).unwrap();
        checker
            .bind_binder_pattern(tuple, &ty, false, true, Some(tuple_slot))
            .unwrap();
        checker
            .bind_binder_pattern(direct, &Ty::Bool, true, true, Some(direct_slot))
            .unwrap();
        assert_eq!(checker.body().locals.len(), 5);
        for (pat, slot) in [(left, 2), (ignored, 3), (right, 4), (direct, 1)] {
            assert_eq!(
                checker.tables.pattern_resolutions[&pat],
                PatRes::Binding(slot)
            );
        }
        assert_eq!(
            checker
                .tables
                .bindings
                .iter()
                .map(|binding| (binding.name.as_str(), binding.assignable, binding.parameter))
                .collect::<Vec<_>>(),
            [
                ("left", false, true),
                ("right", false, true),
                ("direct", true, true)
            ]
        );
        assert!(checker.body().locals.iter().all(|local| local.used));
        assert!(checker.tables.diagnostics.is_empty());
    });
}

#[test]
fn binder_mode_is_local_to_each_pattern_operation() {
    let mut ast = module();
    let mutable = name(&mut ast, "mutable");
    let ordinary = name(&mut ast, "ordinary");
    let literal = pattern(
        &mut ast,
        ast::PatKind::LitInt(crate::numeric::Exact::from_i64(0)),
    );
    with_pair(&ast, |checker, _| {
        checker
            .bind_binder_pattern(mutable, &Ty::Int, true, false, None)
            .unwrap();
        checker.bind_pattern(ordinary, &Ty::Int, None).unwrap();
        checker.bind_pattern(literal, &Ty::Int, None).unwrap();
        assert!(checker.tables.bindings[0].assignable);
        assert!(!checker.tables.bindings[1].assignable);
        assert!(checker.tables.diagnostics.is_empty());
        checker
            .bind_binder_pattern(literal, &Ty::Int, false, false, None)
            .unwrap();
        checker.bind_pattern(literal, &Ty::Int, None).unwrap();
        assert_eq!(checker.tables.diagnostics.len(), 1);
        assert_eq!(checker.tables.diagnostics[0].code, "refutable-binder");
    });
}

#[test]
fn alternatives_share_new_slots_and_preserve_outer_bindings() {
    let mut ast = module();
    let first = name(&mut ast, "value");
    let second = name(&mut ast, "value");
    let either = pattern(&mut ast, ast::PatKind::Or(vec![first, second]));
    with_pair(&ast, |checker, _| {
        checker
            .declare("outer", false, false, Ty::Bool, Span::new(0, 1))
            .unwrap();
        checker.bind_pattern(either, &Ty::Int, None).unwrap();
        assert_eq!(checker.body().locals.len(), 2);
        assert_eq!(
            checker.tables.pattern_resolutions[&first],
            PatRes::Binding(1)
        );
        assert_eq!(
            checker.tables.pattern_resolutions[&second],
            PatRes::Binding(1)
        );
        assert_eq!(
            checker.body().scopes[0].as_slice(),
            [
                ("outer".to_owned(), resources::ScopeBinding::Local(0)),
                ("value".to_owned(), resources::ScopeBinding::Local(1)),
            ]
        );
        assert!(checker.tables.diagnostics.is_empty());
    });
}

#[test]
fn partial_pattern_work_rolls_back_on_exit_and_unwind() {
    let mut ast = module();
    let first = name(&mut ast, "first");
    let ignored = pattern(&mut ast, ast::PatKind::Wildcard(vec![]));
    let literal = pattern(
        &mut ast,
        ast::PatKind::LitInt(crate::numeric::Exact::from_i64(0)),
    );
    let last = name(&mut ast, "last");
    let tuple = pattern(
        &mut ast,
        ast::PatKind::Tuple(vec![first, ignored, literal, last]),
    );
    with_pair(&ast, |checker, untouched| {
        for unwind in [false, true] {
            for after in 1..=5 {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut transaction = InferenceTransaction::new(checker, true).unwrap();
                    let mut owner = Patterns::new(
                        &mut transaction,
                        Mode::Binder {
                            mutable: true,
                            parameter: false,
                        },
                    );
                    owner
                        .pattern(
                            tuple,
                            Ty::Tuple(vec![Ty::Int, Ty::Bool, Ty::Bool, Ty::Str]),
                            None,
                        )
                        .unwrap();
                    for _ in 0..after {
                        assert!(owner.step().unwrap());
                    }
                    assert!(!unwind, "interrupted pattern operation");
                }));
                assert_eq!(result.is_err(), unwind);
                checker.assert_same(untouched);
            }
        }
        {
            let mut outer = InferenceTransaction::new(checker, true).unwrap();
            {
                let mut inner = InferenceTransaction::new(&mut outer, true).unwrap();
                Patterns::new(&mut inner, Mode::Match)
                    .bind(
                        tuple,
                        &Ty::Tuple(vec![Ty::Int, Ty::Bool, Ty::Int, Ty::Str]),
                        None,
                    )
                    .unwrap();
                inner.commit().unwrap();
            }
            assert_eq!(outer.body().locals.len(), 3);
        }
        checker.assert_same(untouched);
    });
}

#[test]
fn each_alternative_has_exactly_the_same_name_set() {
    for first_mask in 0u32..8 {
        for second_mask in 0u32..8 {
            let mut ast = module();
            let mut alternatives = Vec::new();
            for mask in [first_mask, second_mask] {
                let parts = ["a", "b", "c"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, text)| {
                        if mask & (1 << index) == 0 {
                            pattern(&mut ast, ast::PatKind::Wildcard(vec![]))
                        } else {
                            name(&mut ast, text)
                        }
                    })
                    .collect();
                alternatives.push(pattern(&mut ast, ast::PatKind::Tuple(parts)));
            }
            let either = pattern(&mut ast, ast::PatKind::Or(alternatives));
            with_pair(&ast, |checker, _| {
                checker
                    .bind_pattern(either, &Ty::Tuple(vec![Ty::Int; 3]), None)
                    .unwrap();
                let diagnostics = &checker.tables.diagnostics;
                assert_eq!(
                    diagnostics.len(),
                    (first_mask ^ second_mask).count_ones() as usize,
                    "{first_mask:b}, {second_mask:b}: {diagnostics:?}"
                );
                assert!(
                    diagnostics
                        .iter()
                        .all(|diagnostic| diagnostic.code == "or-pattern-bindings")
                );
                for (index, name) in ["a", "b", "c"].into_iter().enumerate() {
                    assert_eq!(
                        diagnostics.iter().any(|diagnostic| diagnostic.message
                            == format!(
                                "`{name}` is not bound by every alternative of this or-pattern"
                            )),
                        (first_mask ^ second_mask) & (1 << index) != 0,
                    );
                }
            });
        }
    }
}

#[test]
fn nested_alternatives_reuse_inherited_slots_on_both_backends() {
    const SOURCE: &str = include_str!(
        "../../../../tests/fixtures/embedded/programs/pattern_owner/nested_alternatives_reuse_inherited_slots_on_both_backends-01.wzi"
    );
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", SOURCE.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty()),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let ast = modules[0].ast();
    let names: Vec<_> = ast.pats.iter().enumerate().filter_map(|(index, pat)| {
        matches!(&pat.kind, ast::PatKind::Path { segments, args: None } if matches!(segments.as_slice(), [name] if name.text == "n")).then_some(PatId(index as u32))
    }).collect();
    assert_eq!(names.len(), 6);
    for name in names {
        assert_eq!(
            checked.module_tables()[0].pattern_resolutions[&name],
            PatRes::Binding(1)
        );
    }
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let mut tree = Vec::new();
    let mut vm = Vec::new();
    assert_eq!(
        crate::interp::run_main(
            &checked,
            &units,
            vec![],
            crate::interp::eval::TEST_SEED,
            &mut tree
        ),
        Ok(())
    );
    assert_eq!(
        crate::vm::run_main(
            &checked,
            &units,
            vec![],
            crate::interp::eval::TEST_SEED,
            &mut vm
        ),
        Ok(())
    );
    assert!(tree.is_empty() && vm.is_empty());
}

#[test]
fn omitted_added_and_substituted_bindings_are_rejected() {
    const SOURCE: &str = include_str!(
        "../../../../tests/fixtures/embedded/programs/pattern_owner/omitted_added_and_substituted_bindings_are_rejected-01.wzi"
    );
    let module = crate::project::analyze_source("main", "main.wzi", SOURCE.to_owned()).unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let checked = crate::project::check_modules(&[module], 0).unwrap();
    let diagnostics = &checked.module_tables()[0].diagnostics;
    assert_eq!(diagnostics.len(), 5, "{diagnostics:?}");
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code == "or-pattern-bindings")
    );
    assert_eq!(
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.message.starts_with("`n`"))
            .count(),
        4
    );
    assert_eq!(
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.message.starts_with("`m`"))
            .count(),
        1
    );
}

#[test]
fn nested_alternative_progress_stays_inside_the_enclosing_transaction() {
    let mut ast = module();
    let first = name(&mut ast, "value");
    let inner_first = name(&mut ast, "value");
    let inner_second = name(&mut ast, "value");
    let inner = pattern(&mut ast, ast::PatKind::Or(vec![inner_first, inner_second]));
    let outer = pattern(&mut ast, ast::PatKind::Or(vec![first, inner]));
    with_pair(&ast, |checker, untouched| {
        for after in 1..=9 {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut transaction = InferenceTransaction::new(checker, true).unwrap();
                let mut owner = Patterns::new(&mut transaction, Mode::Match);
                owner.pattern(outer, Ty::Int, None).unwrap();
                for _ in 0..after {
                    assert!(owner.step().unwrap());
                }
                panic!("interrupted nested alternative");
            }));
            assert_eq!(
                result.unwrap_err().downcast_ref::<&str>().copied(),
                Some("interrupted nested alternative")
            );
            checker.assert_same(untouched);
        }
    });
}

#[test]
fn equal_name_sets_still_require_compatible_binding_types() {
    let mut ast = module();
    let left = name(&mut ast, "value");
    let left_ignored = pattern(&mut ast, ast::PatKind::Wildcard(vec![]));
    let first = pattern(&mut ast, ast::PatKind::Tuple(vec![left, left_ignored]));
    let right_ignored = pattern(&mut ast, ast::PatKind::Wildcard(vec![]));
    let right = name(&mut ast, "value");
    let second = pattern(&mut ast, ast::PatKind::Tuple(vec![right_ignored, right]));
    let either = pattern(&mut ast, ast::PatKind::Or(vec![first, second]));
    with_pair(&ast, |checker, _| {
        checker
            .bind_pattern(either, &Ty::Tuple(vec![Ty::Int, Ty::Bool]), None)
            .unwrap();
        assert_eq!(checker.tables.diagnostics.len(), 1);
        assert_eq!(checker.tables.diagnostics[0].code, "type-mismatch");
        assert_eq!(
            checker.tables.pattern_resolutions[&left],
            checker.tables.pattern_resolutions[&right]
        );
    });
}

#[test]
fn struct_field_diagnostics_follow_child_then_field_then_completion_order() {
    for (source, expected) in [
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/pattern_owner/struct_field_diagnostics_follow_child_then_field_then_completion_order-01.wzi"
            ),
            &[
                "refutable-binder",
                "type-mismatch",
                "unknown-field",
                "duplicate-field",
            ][..],
        ),
        (
            include_str!(
                "../../../../tests/fixtures/embedded/programs/pattern_owner/struct_field_diagnostics_follow_child_then_field_then_completion_order-02.wzi"
            ),
            &[
                "refutable-binder",
                "type-mismatch",
                "duplicate-field",
                "missing-fields",
            ][..],
        ),
    ] {
        let module = crate::project::analyze_source("main", "main.wzi", source.to_owned()).unwrap();
        assert!(module.syntax_diagnostics().is_empty());
        let checked = crate::project::check_modules(&[module], 0).unwrap();
        let diagnostics = &checked.module_tables()[0].diagnostics;
        assert_eq!(
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code)
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn deep_right_nested_alternatives_keep_inherited_slots_on_an_ordinary_thread() {
    std::thread::spawn(|| {
        let mut ast = module();
        let mut root = name(&mut ast, "value");
        for _ in 0..8_192 {
            let first = name(&mut ast, "value");
            root = pattern(&mut ast, ast::PatKind::Or(vec![first, root]));
        }
        with_pair(&ast, |checker, _| {
            checker.bind_pattern(root, &Ty::Int, None).unwrap();
            assert_eq!(checker.body().locals.len(), 1);
            assert_eq!(checker.pat_tys.len(), 16_385);
            assert!(
                checker
                    .tables
                    .pattern_resolutions
                    .values()
                    .all(|value| *value == PatRes::Binding(0))
            );
            assert!(checker.tables.diagnostics.is_empty());
        });
    })
    .join()
    .expect("nested alternative bindings fit the ordinary thread stack");
}
