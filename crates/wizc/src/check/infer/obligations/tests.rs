use super::super::resources::TableStorage;
use super::super::{Checker, ExprId, ExprKind, ModuleTables, ProbeViability};
use super::*;
use crate::compiler_control::{CompilerControl, CompilerProfile};

fn module() -> ast::Module {
    let mut module = ast::Module::default();
    module.exprs.push(ast::Expr {
        kind: ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 200),
    });
    module
}

#[test]
fn obligation_settlement_retires_only_the_owned_suffix() {
    let setup = CompilerControl::new(CompilerProfile::default());
    let meter = CompilerControl::new(CompilerProfile::default());
    let mut value = Obligations::default();
    let mut capacity = 0;
    value
        .push(
            Ty::Int,
            Span::new(0, 1),
            Requirement::Discarded,
            &setup,
            &mut capacity,
        )
        .unwrap();
    let saved = Appended::save(&mut value);
    value
        .push(
            Ty::Bool,
            Span::new(1, 2),
            Requirement::Bound {
                wanted: Trait::Copy,
                why: "ordinary bound".into(),
            },
            &setup,
            &mut capacity,
        )
        .unwrap();
    value
        .push(
            Ty::Int,
            Span::new(2, 3),
            Requirement::Interpolation(None),
            &setup,
            &mut capacity,
        )
        .unwrap();
    assert_eq!(
        Appended::settlement_work(&value, &saved, true, &meter).unwrap(),
        9
    );
    assert_eq!(
        Appended::settlement_work(&value, &saved, false, &meter).unwrap(),
        2
    );
    assert_eq!(value.len(), 3);
    Appended::restore(&mut value, saved);
    assert_eq!(value.len(), 1);
    assert!(matches!(value.0[0].requirement, Requirement::Discarded));
}

#[test]
fn call_lookup_preserves_mixed_obligations_and_discards_only_its_new_bounds() {
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "fn bounded<T: Hash + Copy>(value: T) -> T { value }\nfn main() {}".into(),
    )
    .unwrap();
    assert!(module.syntax_diagnostics().is_empty());
    let ast = &module.lowered.module;
    let checked = crate::check::check_program(&[("main".into(), ast)], 0).unwrap();
    assert!(checked.tables(checked.entry).diagnostics.is_empty());
    let main = checked
        .world
        .fn_info(checked.main_entry().unwrap().function);
    let value_tables = ModuleTables::default();
    let control = CompilerControl::new(CompilerProfile::default());
    let first_storage = TableStorage::default();
    let second_storage = TableStorage::default();
    let call_tables = ModuleTables::default();
    let make = |tables, storage| {
        let mut checker = Checker::new(
            &control,
            &checked.world,
            checked.entry,
            ast,
            &checked.const_tys,
            tables,
            storage,
            vec![],
            vec![],
        )
        .unwrap();
        checker.push_body(main.body, Ty::unit(), false).unwrap();
        for (index, requirement) in [
            Requirement::Interpolation(None),
            Requirement::Bound {
                wanted: Trait::Eq,
                why: "an existing requirement".into(),
            },
            Requirement::MapKey,
            Requirement::Discarded,
            Requirement::SetElement,
        ]
        .into_iter()
        .enumerate()
        {
            let start = 10 + index as u32;
            checker
                .push_obligation(Ty::Int, Span::new(start, start + 1), requirement)
                .unwrap();
        }
        checker.span_hint = Span::new(50, 60);
        checker
    };
    let mut value = make(value_tables, &first_storage);
    let mut call = make(call_tables, &second_storage);
    let prefix = call.obligations.0.clone();
    assert_eq!(prefix.len(), 5);
    let super::super::Resolved::Value(value_name, value_ty) =
        value.resolve_name("bounded").unwrap()
    else {
        panic!("generic function value")
    };
    let expected_bounds: Vec<_> = [Trait::Eq, Trait::Hash, Trait::Copy]
        .into_iter()
        .map(|wanted| Obligation {
            ty: Ty::Var(0),
            span: Span::new(50, 60),
            requirement: Requirement::Bound {
                wanted,
                why: "`bounded` needs it".into(),
            },
        })
        .collect();
    assert_eq!(&value.obligations.0[..prefix.len()], &prefix[..]);
    assert_eq!(&value.obligations.0[prefix.len()..], &expected_bounds);
    let super::super::Resolved::Value(call_name, call_ty) =
        call.resolve_call_name("bounded").unwrap()
    else {
        panic!("generic call target")
    };
    assert_eq!(call_name, value_name);
    assert_eq!(call_ty, value_ty);
    assert_eq!(call.obligations.len(), prefix.len());
    assert_eq!(call.obligations.0, prefix);
    call.assert_settled();
    value.assert_settled();
}

#[test]
fn inferred_inputs_record_the_same_requirements_when_probed_and_committed() {
    for (expression, expected) in [
        ("{ 7\n () }", Some("unused-result")),
        ("{ ()\n () }", None),
        (r#""{fn() {}}""#, Some("not-displayable")),
        (r#""{fn() {}:x}""#, Some("not-displayable")),
        (r#""{true:x}""#, Some("bad-format-for-type")),
        (r#""{7:x}""#, None),
        ("Map<Float, Int>()", Some("map-key-type")),
        ("Map<Int, Int>()", None),
        ("Set<Float>()", Some("set-element-type")),
        ("Set<Int>()", None),
        ("hashed(1.5)", Some("missing-bound")),
        ("hashed(1)", None),
        ("hashed(???)", None),
        (r#""{???:x}""#, None),
    ] {
        let source = format!(
            "fn hashed<T: Hash>(value: T) -> T {{ value }}\nfn main() {{ let _ = {expression} }}"
        );
        let module = crate::project::analyze_source("main", "main.wzi", source).unwrap();
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{:?}",
            module.syntax_diagnostics()
        );
        let ast = &module.lowered.module;
        let checked = crate::check::check_program(&[("main".into(), ast)], 0).unwrap();
        let main = checked
            .world
            .fn_info(checked.main_entry().unwrap().function);
        let ExprKind::Block(block) = &ast.expr(main.body).kind else {
            panic!("main block")
        };
        let ast::StmtKind::Let { value, .. } = block.stmts[0].kind else {
            panic!("input binding")
        };
        let probed_tables = ModuleTables::default();
        let control = CompilerControl::new(CompilerProfile::default());
        let first_storage = TableStorage::default();
        let second_storage = TableStorage::default();
        let fresh_tables = ModuleTables::default();
        let make = |tables, storage| {
            let mut checker = Checker::new(
                &control,
                &checked.world,
                checked.entry,
                ast,
                &checked.const_tys,
                tables,
                storage,
                vec![],
                vec![],
            )
            .unwrap();
            checker.push_body(main.body, Ty::unit(), false).unwrap();
            checker
        };
        let infer = |checker: &mut Checker<'_>| -> super::super::CheckResult<()> {
            checker.infer_expr(value, None)?;
            assert!(checker.obligations.len() > 0, "{expression}");
            Ok(())
        };
        let mut checker = make(probed_tables, &first_storage);
        let mut fresh = make(fresh_tables, &second_storage);
        let outcome = checker.probe_call(infer).unwrap();
        assert_eq!(outcome.is_possible(), expected.is_none(), "{expression}");
        checker.assert_same(&fresh);
        infer(&mut checker).unwrap();
        infer(&mut fresh).unwrap();
        checker.pop_body().unwrap();
        fresh.pop_body().unwrap();
        let probed_tables = checker.finish().unwrap();
        let fresh_tables = fresh.finish().unwrap();
        assert_eq!(probed_tables, fresh_tables, "{expression}");
        let codes: Vec<_> = probed_tables
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.code)
            .collect();
        match expected {
            Some(code) => assert!(codes.contains(&code), "{expression}: {codes:?}"),
            None => assert!(codes.is_empty(), "{expression}: {codes:?}"),
        }
        if expression.contains("???") {
            assert_eq!(
                probed_tables
                    .diagnostics
                    .iter()
                    .map(|d| d.code)
                    .collect::<Vec<_>>(),
                ["hole"]
            );
        }
        if expression == r#""{fn() {}:x}""# {
            assert_eq!(codes, ["not-displayable", "bad-format-for-type"]);
        }
    }
}

#[test]
fn deferred_requirements_agree_inside_and_outside_a_probe() {
    let hex = ast::FormatSpec {
        kind: Some(ast::FmtKind::HexLower),
        ..Default::default()
    };
    let cases = [
        (Requirement::Discarded, Ty::unit(), vec![], None),
        (Requirement::Discarded, Ty::Never, vec![], None),
        (Requirement::Discarded, Ty::Error, vec![], None),
        (
            Requirement::Discarded,
            Ty::Int,
            vec![],
            Some("unused-result"),
        ),
        (Requirement::Interpolation(None), Ty::Int, vec![], None),
        (
            Requirement::Interpolation(None),
            Ty::Fn(vec![], Box::new(Ty::Int)),
            vec![],
            Some("not-displayable"),
        ),
        (Requirement::Interpolation(Some(hex)), Ty::Int, vec![], None),
        (
            Requirement::Interpolation(Some(hex)),
            Ty::Float,
            vec![],
            Some("bad-format-for-type"),
        ),
        (
            Requirement::Interpolation(None),
            Ty::Param(0),
            vec![],
            Some("not-displayable"),
        ),
        (
            Requirement::Interpolation(None),
            Ty::Param(0),
            vec![Trait::Show],
            None,
        ),
        (Requirement::MapKey, Ty::Int, vec![], None),
        (Requirement::MapKey, Ty::Float, vec![], Some("map-key-type")),
        (
            Requirement::SetElement,
            Ty::Float,
            vec![],
            Some("set-element-type"),
        ),
        (
            Requirement::MapKey,
            Ty::Param(0),
            vec![Trait::Hash],
            Some("map-key-type"),
        ),
        (
            Requirement::SetElement,
            Ty::Param(0),
            vec![Trait::Hash],
            Some("set-element-type"),
        ),
        (
            Requirement::MapKey,
            Ty::Param(0),
            vec![Trait::Hash, Trait::Copy],
            None,
        ),
        (
            Requirement::SetElement,
            Ty::Param(0),
            vec![Trait::Hash, Trait::Copy],
            None,
        ),
        (
            Requirement::Bound {
                wanted: Trait::Hash,
                why: "the caller needs it".into(),
            },
            Ty::Float,
            vec![],
            Some("missing-bound"),
        ),
        (
            Requirement::Bound {
                wanted: Trait::Ord,
                why: "the caller needs it".into(),
            },
            Ty::Float,
            vec![],
            None,
        ),
        (
            Requirement::Bound {
                wanted: Trait::Hash,
                why: "the caller needs it".into(),
            },
            Ty::Error,
            vec![],
            None,
        ),
    ];
    let world = World::new();
    let ast = module();
    let span = Span::new(10, 20);
    for (requirement, ty, bounds, expected) in cases {
        let probed_tables = ModuleTables::default();
        let control = CompilerControl::new(CompilerProfile::default());
        let first_storage = TableStorage::default();
        let second_storage = TableStorage::default();
        let fresh_tables = ModuleTables::default();
        let make = |tables, storage| {
            let mut checker = Checker::new(
                &control,
                &world,
                ModuleId(0),
                &ast,
                &[],
                tables,
                storage,
                vec!["T".into()],
                vec![traits::close(bounds.iter().copied())],
            )
            .unwrap();
            checker.push_body(ExprId(0), Ty::unit(), false).unwrap();
            checker
        };
        let register = |checker: &mut Checker<'_>| -> super::super::CheckResult<()> {
            let deferred = checker.fresh()?;
            checker
                .push_obligation(deferred.clone(), span, requirement.clone())
                .unwrap();
            checker.unify(&deferred, &ty)?.unwrap();
            Ok(())
        };
        let mut checker = make(probed_tables, &first_storage);
        let mut fresh = make(fresh_tables, &second_storage);
        let outcome = checker.probe_call(register).unwrap();
        assert_eq!(
            outcome.is_possible(),
            expected.is_none(),
            "{requirement:?}: {ty:?}"
        );
        checker.assert_same(&fresh);
        register(&mut checker).unwrap();
        register(&mut fresh).unwrap();
        checker.pop_body().unwrap();
        fresh.pop_body().unwrap();
        let probed_tables = checker.finish().unwrap();
        let fresh_tables = fresh.finish().unwrap();
        assert_eq!(probed_tables, fresh_tables, "{requirement:?}: {ty:?}");
        assert_eq!(
            probed_tables
                .diagnostics
                .iter()
                .map(|d| d.code)
                .collect::<Vec<_>>(),
            expected.into_iter().collect::<Vec<_>>(),
            "{requirement:?}: {ty:?}"
        );
        assert!(probed_tables.diagnostics.iter().all(|d| d.span == span));
    }
}

#[test]
fn a_probe_checks_its_own_obligations_and_restores_inferred_types() {
    super::super::tests::with_pair(|checker, fresh| {
        for current in [&mut *checker, &mut *fresh] {
            current
                .push_obligation(Ty::Float, Span::new(1, 3), Requirement::MapKey)
                .unwrap();
        }
        let outcome = checker
            .probe_call(|candidate| {
                candidate
                    .push_obligation(Ty::Int, Span::new(5, 7), Requirement::MapKey)
                    .unwrap();
                candidate.unify(&Ty::Var(0), &Ty::Bool)?.unwrap();
                Ok(())
            })
            .unwrap();
        assert!(matches!(outcome.viability, ProbeViability::Viable));
        checker.assert_same(fresh);
        let outcome = checker
            .probe_call(|candidate| {
                candidate
                    .push_obligation(Ty::Var(0), Span::new(5, 7), Requirement::MapKey)
                    .unwrap();
                candidate.unify(&Ty::Var(0), &Ty::Float)?.unwrap();
                Ok(())
            })
            .unwrap();
        assert!(matches!(outcome.viability, ProbeViability::Invalid));
        checker.assert_same(fresh);
    });
}

#[test]
fn finalization_keeps_phase_order_and_order_within_each_phase() {
    let world = World::new();
    let mut ast = module();
    ast.exprs.push(ast::Expr {
        kind: ExprKind::Hole,
        span: Span::new(1, 4),
    });
    let tables = ModuleTables::default();
    let control = CompilerControl::new(CompilerProfile::default());
    let storage = TableStorage::default();
    let mut checker = Checker::new(
        &control,
        &world,
        ModuleId(0),
        &ast,
        &[],
        tables,
        &storage,
        vec![],
        vec![],
    )
    .unwrap();
    checker.push_hole(ExprId(1), Ty::Int).unwrap();
    let fresh = checker.fresh().unwrap();
    checker.push_audit(Span::new(6, 8), fresh).unwrap();
    for start in [10, 20] {
        for (offset, requirement) in [
            Requirement::Bound {
                wanted: Trait::Hash,
                why: "needed".into(),
            },
            Requirement::MapKey,
            Requirement::Interpolation(Some(ast::FormatSpec {
                kind: Some(ast::FmtKind::HexLower),
                ..Default::default()
            })),
            Requirement::Discarded,
        ]
        .into_iter()
        .enumerate()
        {
            let offset = offset as u32;
            checker
                .push_obligation(
                    Ty::Float,
                    Span::new(start + offset, start + offset + 1),
                    requirement,
                )
                .unwrap();
        }
    }
    let tables = checker.finish().unwrap();
    assert_eq!(
        tables
            .diagnostics
            .iter()
            .map(|d| (d.code, d.span.start))
            .collect::<Vec<_>>(),
        [
            ("hole", 1),
            ("cannot-infer", 6),
            ("unused-result", 13),
            ("unused-result", 23),
            ("bad-format-for-type", 12),
            ("bad-format-for-type", 22),
            ("map-key-type", 11),
            ("map-key-type", 21),
            ("missing-bound", 10),
            ("missing-bound", 20),
        ]
    );
}

#[test]
fn missing_and_potential_inputs_keep_their_existing_precedence() {
    super::super::tests::with_pair(|checker, fresh| {
        let outcome = checker
            .probe_call(|candidate| {
                candidate.probes.potential(candidate.budget)?;
                candidate.push_obligation(Ty::Float, Span::new(10, 20), Requirement::MapKey)?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(outcome.viability, ProbeViability::Invalid));
        checker.assert_same(fresh);
        let outcome = checker
            .probe_call(|candidate| {
                candidate.probes.potential(candidate.budget)?;
                candidate.probes.missing(candidate.budget)?;
                candidate.push_obligation(Ty::Int, Span::new(10, 20), Requirement::MapKey)?;
                Ok(())
            })
            .unwrap();
        assert!(outcome.missing);
        assert!(matches!(outcome.viability, ProbeViability::Invalid));
        checker.assert_same(fresh);
    });
}
