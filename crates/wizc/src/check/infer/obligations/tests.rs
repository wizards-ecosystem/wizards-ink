use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ast::{ExprId, ExprKind};
use crate::check::ModuleTables;
use crate::check::infer::CheckerInput;
use crate::check::infer::probes::ProbeViability;
use crate::check::infer::resources::TableStorage;
use crate::check::infer::{CheckResult, Checker};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::{CompilerControl, CompilerError, CompilerProfile, CompilerUsage};
use crate::diagnostics::Applicability;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AdmissionBoundary {
    Admission(usize),
    Poll(usize),
}

struct AdmissionBudget {
    control: CompilerControl,
    target: Cell<Option<(AdmissionBoundary, InjectedStop)>>,
    admissions: RefCell<Vec<u64>>,
    polls: Cell<usize>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl AdmissionBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: Cell::new(None),
            admissions: RefCell::new(Vec::new()),
            polls: Cell::new(0),
            usage_at_stop: Cell::new(None),
        }
    }

    fn arm(&self, boundary: AdmissionBoundary, stop: InjectedStop) {
        self.target.set(Some((boundary, stop)));
    }

    fn stop_at(&self, boundary: AdmissionBoundary) -> Result<(), CompilerError> {
        let Some((target, stop)) = self.target.get() else {
            return Ok(());
        };
        if target != boundary {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                assert!(self.control.cancel_handle().cancel());
                self.control.poll()
            }
            InjectedStop::Panic => panic!("obligation stop at {boundary:?}"),
        }
    }
}

impl Budget for AdmissionBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        self.stop_at(AdmissionBoundary::Poll(poll))?;
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        Budget::admit_retirement(&self.control, work)?;
        self.admissions.borrow_mut().push(work);
        let admission = self.admissions.borrow().len();
        self.stop_at(AdmissionBoundary::Admission(admission))
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

impl Checker<'_> {
    pub(in crate::check::infer) fn push_obligation(
        &mut self,
        ty: Ty,
        span: Span,
        requirement: Demand,
    ) -> CheckResult<()> {
        match requirement {
            Demand::Discarded => self.push_discarded_obligation(ty, span),
            Demand::Interpolation(format) => self.push_interpolation_obligation(ty, span, format),
            Demand::MapKey => self.push_map_key_obligation(ty, span),
            Demand::SetElement => self.push_set_element_obligation(ty, span),
            Demand::Bound { wanted, why } => self.push_bound_obligation(ty, span, wanted, &why),
            Demand::Interface { interface, why } => self.obligations.push_interface(
                ty,
                span,
                interface,
                &why,
                self.budget,
                &mut self.resources.obligations,
            ),
            Demand::Operator(operator) => self.obligations.push_operator(
                ty,
                span,
                operator,
                self.budget,
                &mut self.resources.obligations,
            ),
            Demand::Unreached(message) => self.obligations.push_unreached(
                ty,
                span,
                &message,
                self.budget,
                &mut self.resources.obligations,
            ),
        }
    }
}

fn module() -> ast::Module {
    let mut module = ast::Module::default();
    module.exprs.push(ast::Expr {
        kind: ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 200),
    });
    module
}

#[test]
fn bound_obligation_admits_its_record_and_reason_exactly_once() {
    let budget = AdmissionBudget::new();
    let ty = crate::check::infer::materialize::int_type(&budget).unwrap();
    let mut obligations = Obligations::default();
    let mut capacity = 0;
    obligations
        .push_bound(
            ty,
            Span::new(2, 5),
            Trait::Copy,
            "why",
            &budget,
            &mut capacity,
        )
        .unwrap();

    assert_eq!(budget.admissions.borrow().as_slice(), [1, 2, 1]);
    assert_eq!(budget.polls.get(), 8);
    assert_eq!(
        budget.control.usage(),
        CompilerUsage {
            work: 9,
            storage: 228,
            ..CompilerUsage::default()
        }
    );
    assert!(matches!(
        &obligations.0[0],
        Obligation {
            ty: Ty::Int,
            span,
            demand: Demand::Bound {
                wanted: Trait::Copy,
                why,
            },
        } if *span == Span::new(2, 5) && why == "why"
    ));

    finish(&budget, obligations.0, Ok(())).unwrap();
}

#[test]
fn bound_obligation_admission_stops_leave_the_target_empty_and_usage_frozen() {
    for (boundary, expected_admissions, expected_usage) in [
        (
            AdmissionBoundary::Admission(2),
            &[1, 2][..],
            CompilerUsage {
                work: 5,
                storage: 224,
                ..CompilerUsage::default()
            },
        ),
        (
            AdmissionBoundary::Poll(3),
            &[1, 2][..],
            CompilerUsage {
                work: 5,
                storage: 224,
                ..CompilerUsage::default()
            },
        ),
        (
            AdmissionBoundary::Admission(3),
            &[1, 2, 1][..],
            CompilerUsage {
                work: 6,
                storage: 224,
                ..CompilerUsage::default()
            },
        ),
        (
            AdmissionBoundary::Poll(4),
            &[1, 2, 1][..],
            CompilerUsage {
                work: 6,
                storage: 224,
                ..CompilerUsage::default()
            },
        ),
    ] {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = AdmissionBudget::new();
            let ty = crate::check::infer::materialize::int_type(&budget).unwrap();
            budget.arm(boundary, stop);
            let mut obligations = Obligations::default();
            let mut capacity = 0;
            let run = || {
                obligations.push_bound(
                    ty,
                    Span::new(2, 5),
                    Trait::Copy,
                    "why",
                    &budget,
                    &mut capacity,
                )
            };
            match stop {
                InjectedStop::Error => {
                    assert_eq!(run(), Err(CompilerError::Invalidated));
                }
                InjectedStop::Cancel => {
                    assert_eq!(run(), Err(CompilerError::Cancelled));
                }
                InjectedStop::Panic => {
                    assert!(catch_unwind(AssertUnwindSafe(run)).is_err());
                }
            }
            assert!(obligations.0.is_empty(), "{boundary:?} {stop:?}");
            assert_eq!(
                budget.admissions.borrow().as_slice(),
                expected_admissions,
                "{boundary:?} {stop:?}"
            );
            assert_eq!(
                budget.usage_at_stop.get(),
                Some(expected_usage),
                "{boundary:?} {stop:?}"
            );
            assert_eq!(
                budget.control.usage(),
                expected_usage,
                "{boundary:?} {stop:?}"
            );
        }
    }
}

#[test]
fn obligation_settlement_retires_only_the_owned_suffix() {
    let setup = CompilerControl::new(CompilerProfile::default());
    let meter = CompilerControl::new(CompilerProfile::default());
    let mut value = Obligations::default();
    let mut capacity = 0;
    value
        .push_discarded(
            crate::check::infer::materialize::int_type(&setup).unwrap(),
            Span::new(0, 1),
            &setup,
            &mut capacity,
        )
        .unwrap();
    let saved = Appended::save(&mut value);
    value
        .push_bound(
            crate::check::infer::materialize::bool_type(&setup).unwrap(),
            Span::new(1, 2),
            Trait::Copy,
            "ordinary bound",
            &setup,
            &mut capacity,
        )
        .unwrap();
    value
        .push_interpolation(
            crate::check::infer::materialize::int_type(&setup).unwrap(),
            Span::new(2, 3),
            None,
            &setup,
            &mut capacity,
        )
        .unwrap();
    assert_eq!(
        Appended::settlement_work(&meter, &value, &saved, true).unwrap(),
        9
    );
    assert_eq!(
        Appended::settlement_work(&meter, &value, &saved, false).unwrap(),
        2
    );
    assert_eq!(value.len(), 3);
    Appended::restore(&mut value, saved);
    assert_eq!(value.len(), 1);
    assert!(matches!(value.0[0].demand, Demand::Discarded));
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
        let mut checker = Checker::new(CheckerInput {
            budget: &control,
            world: &checked.world,
            module_id: checked.entry,
            ast,
            const_tys: &checked.const_tys,
            tables,
            table_storage: storage,
            generic_names: vec![],
            param_bounds: vec![],
        })
        .unwrap();
        checker.push_body(main.body, Ty::unit(), false).unwrap();
        for (index, demand) in [
            Demand::Interpolation(None),
            Demand::Bound {
                wanted: Trait::Eq,
                why: "an existing demand".into(),
            },
            Demand::MapKey,
            Demand::Discarded,
            Demand::SetElement,
        ]
        .into_iter()
        .enumerate()
        {
            let start = 10 + index as u32;
            checker
                .push_obligation(Ty::Int, Span::new(start, start + 1), demand)
                .unwrap();
        }
        checker.span_hint = Span::new(50, 60);
        checker
    };
    let mut value = make(value_tables, &first_storage);
    let mut call = make(call_tables, &second_storage);
    let prefix = call.obligations.0.clone();
    assert_eq!(prefix.len(), 5);
    let crate::check::infer::Resolved::Value(value_name, value_ty) =
        value.resolve_name("bounded").unwrap()
    else {
        panic!("generic function value")
    };
    let expected_bounds: Vec<_> = [Trait::Eq, Trait::Hash, Trait::Copy]
        .into_iter()
        .map(|wanted| Obligation {
            ty: Ty::Var(0),
            span: Span::new(50, 60),
            demand: Demand::Bound {
                wanted,
                why: "`bounded` needs it".into(),
            },
        })
        .collect();
    assert_eq!(&value.obligations.0[..prefix.len()], &prefix[..]);
    assert_eq!(&value.obligations.0[prefix.len()..], &expected_bounds);
    let crate::check::infer::Resolved::Value(call_name, call_ty) =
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
        let ast::StmtKind::Let { value, .. } = block.statements[0].kind else {
            panic!("input binding")
        };
        let probed_tables = ModuleTables::default();
        let control = CompilerControl::new(CompilerProfile::default());
        let first_storage = TableStorage::default();
        let second_storage = TableStorage::default();
        let fresh_tables = ModuleTables::default();
        let make = |tables, storage| {
            let mut checker = Checker::new(CheckerInput {
                budget: &control,
                world: &checked.world,
                module_id: checked.entry,
                ast,
                const_tys: &checked.const_tys,
                tables,
                table_storage: storage,
                generic_names: vec![],
                param_bounds: vec![],
            })
            .unwrap();
            checker.push_body(main.body, Ty::unit(), false).unwrap();
            checker
        };
        let infer = |checker: &mut Checker<'_>| -> crate::check::infer::CheckResult<()> {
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
        (Demand::Discarded, Ty::unit(), vec![], None),
        (Demand::Discarded, Ty::Never, vec![], None),
        (Demand::Discarded, Ty::Error, vec![], None),
        (Demand::Discarded, Ty::Int, vec![], Some("unused-result")),
        (Demand::Interpolation(None), Ty::Int, vec![], None),
        (
            Demand::Interpolation(None),
            Ty::Fn(vec![], Box::new(Ty::Int), crate::check::types::Row::free()),
            vec![],
            Some("not-displayable"),
        ),
        (Demand::Interpolation(Some(hex)), Ty::Int, vec![], None),
        (
            Demand::Interpolation(Some(hex)),
            Ty::Float,
            vec![],
            Some("bad-format-for-type"),
        ),
        (
            Demand::Interpolation(None),
            Ty::Param(0),
            vec![],
            Some("not-displayable"),
        ),
        (
            Demand::Interpolation(None),
            Ty::Param(0),
            vec![Trait::Show],
            None,
        ),
        (Demand::MapKey, Ty::Int, vec![], None),
        (Demand::MapKey, Ty::Float, vec![], Some("map-key-type")),
        (
            Demand::SetElement,
            Ty::Float,
            vec![],
            Some("set-element-type"),
        ),
        (
            Demand::MapKey,
            Ty::Param(0),
            vec![Trait::Hash],
            Some("map-key-type"),
        ),
        (
            Demand::SetElement,
            Ty::Param(0),
            vec![Trait::Hash],
            Some("set-element-type"),
        ),
        (
            Demand::MapKey,
            Ty::Param(0),
            vec![Trait::Hash, Trait::Copy],
            None,
        ),
        (
            Demand::SetElement,
            Ty::Param(0),
            vec![Trait::Hash, Trait::Copy],
            None,
        ),
        (
            Demand::Bound {
                wanted: Trait::Hash,
                why: "the caller needs it".into(),
            },
            Ty::Float,
            vec![],
            Some("missing-bound"),
        ),
        (
            Demand::Bound {
                wanted: Trait::Ord,
                why: "the caller needs it".into(),
            },
            Ty::Float,
            vec![],
            None,
        ),
        (
            Demand::Bound {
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
    for (demand, ty, bounds, expected) in cases {
        let probed_tables = ModuleTables::default();
        let control = CompilerControl::new(CompilerProfile::default());
        let first_storage = TableStorage::default();
        let second_storage = TableStorage::default();
        let fresh_tables = ModuleTables::default();
        let make = |tables, storage| {
            let mut checker = Checker::new(CheckerInput {
                budget: &control,
                world: &world,
                module_id: ModuleId(0),
                ast: &ast,
                const_tys: &[],
                tables,
                table_storage: storage,
                generic_names: vec!["T".into()],
                param_bounds: vec![traits::close(bounds.iter().copied())],
            })
            .unwrap();
            checker.push_body(ExprId(0), Ty::unit(), false).unwrap();
            checker
        };
        let register = |checker: &mut Checker<'_>| -> crate::check::infer::CheckResult<()> {
            let deferred = checker.fresh()?;
            checker
                .push_obligation(deferred.clone(), span, demand.clone())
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
            "{demand:?}: {ty:?}"
        );
        checker.assert_same(&fresh);
        register(&mut checker).unwrap();
        register(&mut fresh).unwrap();
        checker.pop_body().unwrap();
        fresh.pop_body().unwrap();
        let probed_tables = checker.finish().unwrap();
        let fresh_tables = fresh.finish().unwrap();
        assert_eq!(probed_tables, fresh_tables, "{demand:?}: {ty:?}");
        assert_eq!(
            probed_tables
                .diagnostics
                .iter()
                .map(|d| d.code)
                .collect::<Vec<_>>(),
            expected.into_iter().collect::<Vec<_>>(),
            "{demand:?}: {ty:?}"
        );
        assert!(probed_tables.diagnostics.iter().all(|d| d.span == span));
    }
}

#[test]
fn a_probe_checks_its_own_obligations_and_restores_inferred_types() {
    crate::check::infer::tests::with_pair(|checker, fresh| {
        for current in [&mut *checker, &mut *fresh] {
            current
                .push_obligation(Ty::Float, Span::new(1, 3), Demand::MapKey)
                .unwrap();
        }
        let outcome = checker
            .probe_call(|candidate| {
                candidate
                    .push_obligation(Ty::Int, Span::new(5, 7), Demand::MapKey)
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
                    .push_obligation(Ty::Var(0), Span::new(5, 7), Demand::MapKey)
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
    let mut checker = Checker::new(CheckerInput {
        budget: &control,
        world: &world,
        module_id: ModuleId(0),
        ast: &ast,
        const_tys: &[],
        tables,
        table_storage: &storage,
        generic_names: vec![],
        param_bounds: vec![],
    })
    .unwrap();
    checker.push_hole(ExprId(1), Ty::Int).unwrap();
    let fresh = checker.fresh().unwrap();
    checker.push_audit(Span::new(6, 8), fresh).unwrap();
    for start in [10, 20] {
        for (offset, demand) in [
            Demand::Bound {
                wanted: Trait::Hash,
                why: "needed".into(),
            },
            Demand::MapKey,
            Demand::Interpolation(Some(ast::FormatSpec {
                kind: Some(ast::FmtKind::HexLower),
                ..Default::default()
            })),
            Demand::Discarded,
        ]
        .into_iter()
        .enumerate()
        {
            let offset = offset as u32;
            checker
                .push_obligation(
                    Ty::Float,
                    Span::new(start + offset, start + offset + 1),
                    demand,
                )
                .unwrap();
        }
    }
    let tables = checker.finish().unwrap();
    let hole = &tables.diagnostics[0];
    assert_eq!(hole.code, "hole");
    assert_eq!(hole.severity, Severity::Warning);
    assert_eq!(hole.message, "`???` here is Int");
    assert_eq!(hole.fixits.len(), 1);
    assert_eq!(
        hole.fixits[0].message,
        "`wzi serve` and `wzi mcp` answer `fits` with what would go here"
    );
    assert_eq!(hole.fixits[0].applicability, Applicability::MaybeIncorrect);
    assert!(hole.fixits[0].edits.is_empty());
    assert_eq!(
        tables
            .diagnostics
            .iter()
            .map(|d| (d.code, d.span.start))
            .collect::<Vec<_>>(),
        [
            ("hole", 1),
            ("unused-result", 13),
            ("unused-result", 23),
            ("bad-format-for-type", 12),
            ("bad-format-for-type", 22),
            ("map-key-type", 11),
            ("map-key-type", 21),
            ("missing-bound", 10),
            ("missing-bound", 20),
            ("cannot-infer", 6),
        ]
    );
}

#[test]
fn missing_and_potential_inputs_keep_their_existing_precedence() {
    crate::check::infer::tests::with_pair(|checker, fresh| {
        let outcome = checker
            .probe_call(|candidate| {
                candidate.probes.potential(candidate.budget)?;
                candidate.push_obligation(Ty::Float, Span::new(10, 20), Demand::MapKey)?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(outcome.viability, ProbeViability::Invalid));
        checker.assert_same(fresh);
        let outcome = checker
            .probe_call(|candidate| {
                candidate.probes.potential(candidate.budget)?;
                candidate.probes.missing(candidate.budget)?;
                candidate.push_obligation(Ty::Int, Span::new(10, 20), Demand::MapKey)?;
                Ok(())
            })
            .unwrap();
        assert!(outcome.missing);
        assert!(matches!(outcome.viability, ProbeViability::Invalid));
        checker.assert_same(fresh);
    });
}
