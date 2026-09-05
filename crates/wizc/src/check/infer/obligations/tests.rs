use super::super::{CandidateProbe, Checker, ExprId, ExprKind, ModuleTables, ProbeViability};
use super::*;

fn module() -> ast::Module {
    let mut module = ast::Module::default();
    module.exprs.push(ast::Expr {
        kind: ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 200),
    });
    module
}

#[test]
fn call_lookup_preserves_mixed_obligations_and_discards_only_its_new_bounds() {
    let module = crate::project::analyze_source(
        "main",
        "main.wzi",
        "fn bounded<T: Hash + Copy>(value: T) -> T { value }\nfn main() {}".into(),
    );
    assert!(module.syntax_diagnostics().is_empty());
    let ast = &module.lowered.module;
    let checked = crate::check::check_program(&[("main".into(), ast)], 0);
    assert!(checked.tables(checked.entry).diagnostics.is_empty());
    let main = checked
        .world
        .fn_info(checked.main_entry().unwrap().function);
    let mut value_tables = ModuleTables::default();
    let mut call_tables = ModuleTables::default();
    let make = |tables| {
        let mut checker = Checker::new(
            &checked.world,
            checked.entry,
            ast,
            &checked.const_tys,
            tables,
            vec![],
            vec![],
        );
        checker.push_body(main.body, Ty::unit(), false);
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
                .obligations
                .push(Ty::Int, Span::new(start, start + 1), requirement);
        }
        checker.span_hint = Span::new(50, 60);
        checker
    };
    let mut value = make(&mut value_tables);
    let mut call = make(&mut call_tables);
    let prefix = call.obligations.0.clone();
    assert_eq!(prefix.len(), 5);
    let super::super::Resolved::Value(value_name, value_ty) = value.resolve_name("bounded") else {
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
    let super::super::Resolved::Value(call_name, call_ty) = call.resolve_call_name("bounded")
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
        let module = crate::project::analyze_source("main", "main.wzi", source);
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{:?}",
            module.syntax_diagnostics()
        );
        let ast = &module.lowered.module;
        let checked = crate::check::check_program(&[("main".into(), ast)], 0);
        let main = checked
            .world
            .fn_info(checked.main_entry().unwrap().function);
        let ExprKind::Block(block) = &ast.expr(main.body).kind else {
            panic!("main block")
        };
        let ast::StmtKind::Let { value, .. } = block.stmts[0].kind else {
            panic!("input binding")
        };
        let mut probed_tables = ModuleTables::default();
        let mut fresh_tables = ModuleTables::default();
        let make = |tables| {
            let mut checker = Checker::new(
                &checked.world,
                checked.entry,
                ast,
                &checked.const_tys,
                tables,
                vec![],
                vec![],
            );
            checker.push_body(main.body, Ty::unit(), false);
            checker
        };
        let infer = |checker: &mut Checker<'_>| {
            checker.infer_expr(value, None);
            assert!(checker.obligations.len() > 0, "{expression}");
        };
        let mut checker = make(&mut probed_tables);
        let mut fresh = make(&mut fresh_tables);
        let outcome = checker.probe_call(infer);
        assert_eq!(outcome.is_possible(), expected.is_none(), "{expression}");
        checker.assert_same(&fresh);
        infer(&mut checker);
        infer(&mut fresh);
        checker.pop_body();
        fresh.pop_body();
        checker.finish();
        fresh.finish();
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
        let mut probed_tables = ModuleTables::default();
        let mut fresh_tables = ModuleTables::default();
        let make = |tables| {
            let mut checker = Checker::new(
                &world,
                ModuleId(0),
                &ast,
                &[],
                tables,
                vec!["T".into()],
                vec![traits::close(bounds.iter().copied())],
            );
            checker.push_body(ExprId(0), Ty::unit(), false);
            checker
        };
        let register = |checker: &mut Checker<'_>| {
            let deferred = checker.u.fresh();
            checker
                .obligations
                .push(deferred.clone(), span, requirement.clone());
            checker.u.unify(&deferred, &ty).unwrap();
        };
        let mut checker = make(&mut probed_tables);
        let mut fresh = make(&mut fresh_tables);
        let outcome = checker.probe_call(register);
        assert_eq!(
            outcome.is_possible(),
            expected.is_none(),
            "{requirement:?}: {ty:?}"
        );
        checker.assert_same(&fresh);
        register(&mut checker);
        register(&mut fresh);
        checker.pop_body();
        fresh.pop_body();
        checker.finish();
        fresh.finish();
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
                .obligations
                .push(Ty::Float, Span::new(1, 3), Requirement::MapKey);
        }
        let outcome = checker.probe_call(|candidate| {
            candidate
                .obligations
                .push(Ty::Int, Span::new(5, 7), Requirement::MapKey);
            candidate.u.unify(&Ty::Var(0), &Ty::Bool).unwrap();
        });
        assert!(matches!(outcome.viability, ProbeViability::Viable));
        checker.assert_same(fresh);
        let outcome = checker.probe_call(|candidate| {
            candidate
                .obligations
                .push(Ty::Var(0), Span::new(5, 7), Requirement::MapKey);
            candidate.u.unify(&Ty::Var(0), &Ty::Float).unwrap();
        });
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
    let mut tables = ModuleTables::default();
    let mut checker = Checker::new(&world, ModuleId(0), &ast, &[], &mut tables, vec![], vec![]);
    checker.holes_found.push((ExprId(1), Ty::Int));
    checker.audit.push((Span::new(6, 8), checker.u.fresh()));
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
            checker.obligations.push(
                Ty::Float,
                Span::new(start + offset, start + offset + 1),
                requirement,
            );
        }
    }
    checker.finish();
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
        let outcome = checker.probe_call(|candidate| {
            *candidate.probes.test_candidate_mut().as_mut().unwrap() = CandidateProbe {
                potential: true,
                ..Default::default()
            };
            candidate
                .obligations
                .push(Ty::Float, Span::new(10, 20), Requirement::MapKey);
        });
        assert!(matches!(outcome.viability, ProbeViability::Invalid));
        checker.assert_same(fresh);
        let outcome = checker.probe_call(|candidate| {
            *candidate.probes.test_candidate_mut().as_mut().unwrap() = CandidateProbe {
                potential: true,
                missing: true,
                ..Default::default()
            };
            candidate
                .obligations
                .push(Ty::Int, Span::new(10, 20), Requirement::MapKey);
        });
        assert!(outcome.missing);
        assert!(matches!(outcome.viability, ProbeViability::Invalid));
        checker.assert_same(fresh);
    });
}
