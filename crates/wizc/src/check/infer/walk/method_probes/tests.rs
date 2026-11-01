use super::*;

use crate::ast::StrPart;
use crate::check::infer::CheckerInput;
use crate::check::infer::resources::TableStorage;
use crate::check::infer::tests::append_expr;
use crate::check::world::{TypeDef, World};
use crate::check::{ModuleId, ModuleTables};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerLimits, CompilerUsage};
use crate::span::Span;

fn name(text: &str) -> ast::Name {
    ast::Name {
        text: text.to_owned(),
        span: Span::new(0, 1),
    }
}

fn field(ast: &mut ast::Module, base: ExprId, optional: bool) -> ExprId {
    append_expr(
        ast,
        ExprKind::Field {
            base,
            name: name("items"),
            optional,
        },
    )
}

fn no_diagnostics() -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn map_place_shape_charges_each_spine_read_and_preserves_typed_stops() {
    let mut ast = ast::Module::default();
    let local = append_expr(&mut ast, ExprKind::Name("map".to_owned()));
    let literal = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    let direct = append_expr(
        &mut ast,
        ExprKind::Index {
            base: local,
            index: literal,
        },
    );
    let plain_field = field(&mut ast, local, false);
    let derived = field(&mut ast, direct, false);
    let nested = append_expr(
        &mut ast,
        ExprKind::Index {
            base: derived,
            index: literal,
        },
    );
    let optional = field(&mut ast, direct, true);
    let optional_index = append_expr(
        &mut ast,
        ExprKind::Index {
            base: optional,
            index: literal,
        },
    );
    let call = append_expr(
        &mut ast,
        ExprKind::Call {
            callee: local,
            type_args: vec![],
            args: vec![],
        },
    );
    let call_field = field(&mut ast, call, false);
    for (expr, expected, work) in [
        (local, false, 1),
        (literal, false, 1),
        (direct, true, 2),
        (plain_field, false, 2),
        (derived, true, 3),
        (nested, true, 4),
        (optional, false, 1),
        (optional_index, false, 2),
        (call, false, 1),
        (call_field, false, 2),
    ] {
        for limit in [work - 1, work] {
            let budget = CompilerControl::new(
                CompilerLimits {
                    work: limit,
                    storage: 0,
                    diagnostics: 0,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let result = map_place_shape(&budget, &ast, expr);
            if limit == work {
                assert_eq!(result.unwrap(), expected);
            } else {
                let error = result.unwrap_err();
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(budget.poll(), Err(error));
            }
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: limit,
                    ..CompilerUsage::default()
                }
            );
        }
    }

    let stopped = no_diagnostics();
    assert!(stopped.cancel_handle().cancel());
    assert_eq!(
        map_place_shape(&stopped, &ast, ExprId(u32::MAX)),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(stopped.usage(), CompilerUsage::default());
}

#[test]
fn ordinary_method_receivers_need_no_speculative_diagnostics() {
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "fn identity(value: Int) -> Int { value }\nfn main() {}".to_owned(),
    )
    .unwrap();
    let checked =
        crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0).unwrap();
    assert!(!checked.has_errors());
    let target = checked.world.module(checked.entry).values["identity"].fns()[0];
    let mut ast = module.lowered.module.clone();
    let function = append_expr(&mut ast, ExprKind::Name("identity".to_owned()));
    let literal = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    let call = append_expr(
        &mut ast,
        ExprKind::Call {
            callee: function,
            type_args: vec![],
            args: vec![ast::Arg {
                label: None,
                value: literal,
                by_ref: false,
                base: false,
            }],
        },
    );
    let roots = [literal, call].map(|base| {
        append_expr(
            &mut ast,
            ExprKind::MethodCall {
                base,
                name: name("identity"),
                type_args: vec![],
                args: vec![],
                optional: false,
                access_span: None,
                open_paren_span: None,
            },
        )
    });
    let budget = no_diagnostics();
    let storage = TableStorage::default();
    let mut checker = Checker::new(CheckerInput {
        budget: &budget,
        world: &checked.world,
        module_id: checked.entry,
        ast: &ast,
        const_tys: &checked.const_tys,
        tables: ModuleTables::default(),
        table_storage: &storage,
        generic_names: vec![],
        param_bounds: vec![],
    })
    .unwrap();
    checker.push_body(roots[0], Ty::Int, false).unwrap();
    for root in roots {
        assert_eq!(checker.infer_expr(root, None).unwrap(), Ty::Int);
        assert_eq!(
            checker.tables.call_resolutions[&root].target,
            CallTarget::Fn(target)
        );
        checker.assert_settled();
    }
    assert_eq!(checker.tables.call_resolutions.len(), 3);
    assert!(checker.tables.diagnostics.is_empty());
    assert_eq!(budget.usage().diagnostics, 0);
}

#[test]
fn admitted_map_receivers_preserve_direct_and_derived_place_results() {
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "struct Bucket { items: List<Int> }\nfn main() {}".to_owned(),
    )
    .unwrap();
    let checked =
        crate::check::check_program(&[("main".to_owned(), &module.lowered.module)], 0).unwrap();
    assert!(!checked.has_errors());
    let Some(TypeDef::Struct(bucket)) = checked.world.declared_type(checked.entry, "Bucket") else {
        panic!("the fixture declares Bucket");
    };
    for shape in 0..3 {
        let mut ast = module.lowered.module.clone();
        let local = append_expr(&mut ast, ExprKind::Name("map".to_owned()));
        let key = append_expr(&mut ast, ExprKind::Str(vec![StrPart::Text("k".to_owned())]));
        let direct = append_expr(
            &mut ast,
            ExprKind::Index {
                base: local,
                index: key,
            },
        );
        let list = Ty::List(Box::new(Ty::Int));
        let (root, value) = match shape {
            0 => (direct, list.clone()),
            1 => (
                append_expr(
                    &mut ast,
                    ExprKind::Index {
                        base: direct,
                        index: key,
                    },
                ),
                Ty::Map(Box::new(Ty::Str), Box::new(list.clone())),
            ),
            _ => (field(&mut ast, direct, false), Ty::Struct(bucket, vec![])),
        };
        let budget = no_diagnostics();
        let storage = TableStorage::default();
        let mut checker = Checker::new(CheckerInput {
            budget: &budget,
            world: &checked.world,
            module_id: checked.entry,
            ast: &ast,
            const_tys: &checked.const_tys,
            tables: ModuleTables::default(),
            table_storage: &storage,
            generic_names: vec![],
            param_bounds: vec![],
        })
        .unwrap();
        checker.push_body(root, Ty::unit(), false).unwrap();
        checker
            .declare(
                "map",
                true,
                false,
                Ty::Map(Box::new(Ty::Str), Box::new(value)),
                Span::new(0, 1),
            )
            .unwrap();
        let result = Walk::run(&mut checker, |walk| {
            walk.map_place_receiver(root, move |_, walk, result| {
                let (ty, is_direct) = result.expect("a map place receiver");
                assert_eq!(is_direct, shape == 0);
                walk.result(ty)
            })
        })
        .unwrap();
        assert_eq!(result, list);
        assert_eq!(
            checker.tables.index_kind.get(&direct),
            (shape != 0).then_some(&IndexKind::MapKey)
        );
        if shape == 1 {
            assert_eq!(
                checker.tables.index_kind.get(&root),
                Some(&IndexKind::MapKey)
            );
        } else if shape == 2 {
            assert_eq!(checker.tables.field_resolutions.get(&root), Some(&0));
        }
        assert!(checker.tables.diagnostics.is_empty());
        assert_eq!(budget.usage().diagnostics, 0);
        checker.assert_settled();
    }
}

#[test]
fn invalid_assignment_still_requires_diagnostic_admission() {
    let world = World::new();
    let mut ast = ast::Module::default();
    let target = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
    for diagnostics in [0, 1] {
        let budget = CompilerControl::new(
            CompilerLimits {
                diagnostics,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let storage = TableStorage::default();
        let mut checker = Checker::new(CheckerInput {
            budget: &budget,
            world: &world,
            module_id: ModuleId(0),
            ast: &ast,
            const_tys: &[],
            tables: ModuleTables::default(),
            table_storage: &storage,
            generic_names: vec![],
            param_bounds: vec![],
        })
        .unwrap();
        checker.push_body(target, Ty::Int, false).unwrap();
        let result = Walk::run(&mut checker, |walk| walk.assignment_target(target, false));
        if diagnostics == 0 {
            let error = result.unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.poll(), Err(error));
            assert!(checker.tables.diagnostics.is_empty());
        } else {
            assert_eq!(result.unwrap(), Ty::Error);
            assert_eq!(checker.tables.diagnostics.len(), 1);
            assert_eq!(checker.tables.diagnostics[0].code, "invalid-assign-target");
        }
        assert_eq!(budget.usage().diagnostics, diagnostics);
        checker.assert_settled();
    }
}
