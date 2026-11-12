use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::ast::{ExprKind, UnOp};
use crate::check::traits::Trait;
use crate::check::types::MAX_TYPE_NODES;
use crate::check::world::UfcsCandidates;
use crate::check::{ArgSource, CallRes, IndexKind, InoutMode, InoutSource, PatRes};
use crate::compiler_control::materialize::doubles::InjectedStop;
use crate::compiler_control::materialize::doubles::sampled_stops;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage};

use super::obligations::Demand;
use super::resources::TableStorage;
use super::transactions::InferenceTransaction;
use super::walk::calls;

#[derive(Clone, Copy)]
enum MemberFit {
    Struct,
    Variant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MemberStopAt {
    Charge(usize),
    Admission(usize),
    Poll(usize),
}

struct MemberStopBudget {
    control: CompilerControl,
    target: Cell<Option<(MemberStopAt, InjectedStop)>>,
    charges: Cell<usize>,
    admissions: Cell<usize>,
    polls: Cell<usize>,
    admitted: RefCell<Vec<u64>>,
    usage_at_stop: Cell<Option<CompilerUsage>>,
}

impl MemberStopBudget {
    fn new() -> Self {
        Self {
            control: CompilerControl::new(CompilerProfile::default()),
            target: Cell::new(None),
            charges: Cell::new(0),
            admissions: Cell::new(0),
            polls: Cell::new(0),
            admitted: RefCell::new(Vec::new()),
            usage_at_stop: Cell::new(None),
        }
    }

    fn arm(&self, target: Option<(MemberStopAt, InjectedStop)>) {
        self.target.set(target);
        self.charges.set(0);
        self.admissions.set(0);
        self.polls.set(0);
        self.admitted.borrow_mut().clear();
        self.usage_at_stop.set(None);
    }

    fn stop(&self, at: MemberStopAt) -> Result<(), CompilerError> {
        let Some((target, stop)) = self.target.get() else {
            return Ok(());
        };
        if target != at {
            return Ok(());
        }
        self.usage_at_stop.set(Some(self.control.usage()));
        match stop {
            InjectedStop::Error => Err(self.control.stop_error(CompilerError::Invalidated)),
            InjectedStop::Cancel => {
                self.control.cancel_handle().cancel();
                self.control.poll()
            }
            InjectedStop::Panic => panic!("injected member fit stop"),
        }
    }
}

impl Budget for MemberStopBudget {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.control.charge(usage)?;
        let charge = self.charges.get() + 1;
        self.charges.set(charge);
        self.stop(MemberStopAt::Charge(charge))
    }

    fn poll(&self) -> Result<(), CompilerError> {
        let poll = self.polls.get() + 1;
        self.polls.set(poll);
        self.stop(MemberStopAt::Poll(poll))?;
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.overflow_error()
    }

    fn admit_retirement(&self, work: u64) -> Result<(), CompilerError> {
        self.control.admit_retirement(work)?;
        self.admitted.borrow_mut().push(work);
        let admission = self.admissions.get() + 1;
        self.admissions.set(admission);
        self.stop(MemberStopAt::Admission(admission))
    }

    fn speculation(&self) -> Option<&crate::compiler_control::budget::SpeculationDepth> {
        self.control.speculation()
    }
}

pub(super) fn append_expr(ast: &mut ast::Module, kind: ExprKind) -> ExprId {
    let expr = ExprId(ast.exprs.len() as u32);
    ast.exprs.push(ast::Expr {
        kind,
        span: Span::new(expr.0, expr.0 + 1),
    });
    expr
}

pub(super) fn with_pair(
    test: impl for<'checker> FnOnce(&mut Checker<'checker>, &mut Checker<'checker>),
) {
    let world = World::new();
    let mut ast = ast::Module::default();
    ast.exprs.push(ast::Expr {
        kind: ExprKind::Tuple(Vec::new()),
        span: Span::new(0, 30),
    });
    let control = CompilerControl::new(CompilerProfile::default());
    let left_storage = TableStorage::default();
    let right_storage = TableStorage::default();
    let make = |storage| {
        let mut checker = Checker::new(CheckerInput {
            budget: &control,
            world: &world,
            module_id: ModuleId(0),
            ast: &ast,
            const_tys: &[],
            tables: ModuleTables::default(),
            table_storage: storage,
            generic_names: vec![],
            param_bounds: vec![],
        })
        .unwrap();
        checker.push_body(ExprId(0), Ty::unit(), false).unwrap();
        let ty = checker.fresh().unwrap();
        checker
            .declare("outer", true, false, ty, Span::new(1, 6))
            .unwrap();
        checker
    };
    let mut left = make(&left_storage);
    let mut right = make(&right_storage);
    test(&mut left, &mut right);
    left.assert_settled();
    right.assert_settled();
}

pub(super) fn mutate(checker: &mut Checker<'_>, step: usize) {
    let span = Span::new(10, 20);
    match step {
        0 => {
            checker.unify(&Ty::Var(0), &Ty::Str).unwrap().unwrap();
            checker.fresh().unwrap();
            checker.mark_used(0, 0).unwrap();
            checker.insert_cell(0, 0).unwrap();
            checker.insert_capture_cell(0, 0).unwrap();
        }
        1 => {
            checker.push_scope(span).unwrap();
            checker
                .declare("temporary", false, false, Ty::Int, span)
                .unwrap();
            checker
                .bodies
                .modify_in(
                    |bodies| &mut bodies[0].loop_depth,
                    |depth| {
                        *depth += 1;
                        Ok(())
                    },
                    checker.budget,
                    &mut checker.resources.bodies,
                )
                .unwrap();
        }
        2 => {
            checker.push_body(ExprId(0), Ty::unit(), false).unwrap();
            checker.lookup_local("outer").unwrap().unwrap();
            let param = checker.reserve_param(false, Ty::Bool).unwrap();
            checker.attach_param_name(param, "argument", span).unwrap();
        }
        3 => {
            checker
                .insert_name_resolution(ExprId(0), NameRes::Local(0))
                .unwrap();
            checker
                .insert_call_resolution(
                    ExprId(0),
                    CallRes {
                        inout_sources: Vec::new(),
                        target: CallTarget::Value,
                        args: vec![ArgSource::Given(0)],
                    },
                )
                .unwrap();
            checker.insert_field_resolution(ExprId(0), 3).unwrap();
            checker
                .insert_index_kind(ExprId(0), IndexKind::MapKey)
                .unwrap();
            checker
                .insert_pattern_resolution(PatId(0), PatRes::Binding(0))
                .unwrap();
            checker.insert_opt_flatten(ExprId(0), true).unwrap();
            checker
                .tables
                .insert_in(
                    |tables| &mut tables.iter_slots,
                    ExprId(0),
                    9,
                    checker.budget,
                    &mut checker.resources.tables,
                    &checker.table_storage.iter_slots,
                )
                .unwrap();
            checker.pop_body().unwrap();
        }
        4 => {
            checker
                .error("injected", span, "speculative diagnostic")
                .unwrap();
            resources::capacity(&checker.table_storage.holes, |capacity| {
                let budget = checker.budget;
                checker
                    .tables
                    .prepare_push_in(
                        budget,
                        |tables| &mut tables.holes,
                        &mut checker.resources.tables,
                        capacity,
                    )?
                    .producer()?
                    .try_publish(|| {
                        Ok(crate::check::Hole {
                            expr: ExprId(0),
                            span,
                            ty: materialize::int_type(budget)?,
                            expected: None,
                        })
                    })
            })
            .unwrap();
            checker
                .push_bound_obligation(Ty::Bool, span, Trait::Hash, "candidate")
                .unwrap();
            checker.push_audit(span, Ty::Bool).unwrap();
            checker.push_expr_ty(ExprId(0), Ty::Bool).unwrap();
            checker.push_pat_ty(PatId(0), Ty::Bool).unwrap();
            checker.push_hole(ExprId(0), Ty::Bool).unwrap();
            checker
                .push_obligation(Ty::Bool, span, Demand::Interpolation(None))
                .unwrap();
            checker
                .push_obligation(Ty::Bool, span, Demand::Discarded)
                .unwrap();
            checker
                .push_obligation(Ty::Bool, span, Demand::SetElement)
                .unwrap();
            checker
                .push_call_type_args(ExprId(0), vec![Ty::Bool])
                .unwrap();
            checker.push_inout_type(ExprId(0), 0, Ty::Bool).unwrap();
        }
        5 => {
            checker
                .probes
                .recover(
                    recovery::Recovered {
                        missing: true,
                        inputs: vec![(ExprId(0), true)],
                        uses: HashSet::from([Span::new(1, 6)]),
                    },
                    checker.budget,
                    &mut checker.resources.probes,
                )
                .unwrap();
            if !checker.probes.active() {
                let prepared = probes::Probes::prepare_candidate(
                    checker.budget,
                    &mut checker.resources.probes,
                )
                .unwrap();
                checker.probes.enter_candidate(prepared);
            }
            checker.probes.potential(checker.budget).unwrap();
            checker.probes.potential(checker.budget).unwrap();
            checker.probes.missing(checker.budget).unwrap();
            checker
                .probes
                .record(0, 0, 0, checker.budget, &mut checker.resources.probes)
                .unwrap();
            checker.module_id = ModuleId(1);
            checker.generic_names.push("T".to_owned());
            checker.param_bounds.push(TraitSet::from([Trait::Hash]));
            checker.span_hint = span;
            checker.reported_type_size = true;
            checker.visible_from = Some(20);
            checker.bindings_start = 1;
            checker.const_mode = true;
            checker.scope_depth = 1;
        }
        _ => unreachable!(),
    }
}

fn leave_early(checker: &mut Checker<'_>, after: usize) -> Result<(), ()> {
    let mut transaction = InferenceTransaction::new(checker, true).unwrap();
    for step in 0..6 {
        mutate(&mut transaction, step);
        if step == after {
            return Err(());
        }
    }
    transaction.commit().unwrap();
    Ok(())
}

fn run_member_fit(
    world: &World,
    ast: &ast::Module,
    storage: &TableStorage,
    budget: &MemberStopBudget,
    target: Option<(MemberStopAt, InjectedStop)>,
    fit: MemberFit,
    compatible: bool,
) -> CheckResult<bool> {
    let checker = Checker::new(CheckerInput {
        budget,
        world,
        module_id: ModuleId(0),
        ast,
        const_tys: &[],
        tables: ModuleTables::default(),
        table_storage: storage,
        generic_names: vec![],
        param_bounds: vec![],
    })?;
    budget.arm(target);
    match fit {
        MemberFit::Struct => {
            let expected = if compatible {
                world.struct_value_type(world.range, &[])
            } else {
                Ty::Bool
            };
            checker.struct_constructor_fits(world.range, &expected)
        }
        MemberFit::Variant => {
            let expected = if compatible {
                world.variant_value_type(world.option, 0, &[Ty::Int])
            } else {
                Ty::Bool
            };
            checker.variant_value_fits((world.option, 0), &expected)
        }
    }
}

fn member_targets(admissions: usize, polls: usize) -> Vec<MemberStopAt> {
    sampled_stops(admissions)
        .map(MemberStopAt::Admission)
        .chain(sampled_stops(polls).map(MemberStopAt::Poll))
        .collect()
}

fn body_checker<'budget>(
    budget: &'budget dyn Budget,
    world: &'budget World,
    ast: &'budget ast::Module,
    storage: &'budget TableStorage,
) -> Checker<'budget> {
    Checker::new(CheckerInput {
        budget,
        world,
        module_id: ModuleId(0),
        ast,
        const_tys: &[],
        tables: ModuleTables::default(),
        table_storage: storage,
        generic_names: vec![],
        param_bounds: vec![],
    })
    .unwrap()
}

fn assert_member_stopped(
    budget: &MemberStopBudget,
    stop: InjectedStop,
    run: impl FnOnce() -> CheckResult<bool>,
) {
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("injected stop usage")
    );
}

fn run_call_targets(
    budget: &MemberStopBudget,
    target: Option<(MemberStopAt, InjectedStop)>,
) -> CheckResult<Vec<CallTarget>> {
    let found = UfcsCandidates::one_function_in(budget, FnId(7))?;
    budget.arm(target);
    calls::call_targets(budget, found)
}

fn assert_call_targets_stopped(
    budget: &MemberStopBudget,
    stop: InjectedStop,
    run: impl FnOnce() -> CheckResult<Vec<CallTarget>>,
) {
    match stop {
        InjectedStop::Error => assert!(matches!(run(), Err(CompilerError::Invalidated))),
        InjectedStop::Cancel => assert!(matches!(run(), Err(CompilerError::Cancelled))),
        InjectedStop::Panic => assert!(catch_unwind(AssertUnwindSafe(run)).is_err()),
    }
    assert_eq!(
        budget.control.usage(),
        budget.usage_at_stop.get().expect("injected stop usage")
    );
}

fn source_fact_transaction(
    budget: &MemberStopBudget,
    target: Option<(MemberStopAt, InjectedStop)>,
    source_ty: &Ty,
) -> (CheckResult<()>, bool) {
    use crate::check::transaction::copy::BeforeImage;
    let world = World::new();
    let ast = ast::Module::default();
    let storage = TableStorage::default();
    let mut checker = body_checker(budget, &world, &ast, &storage);
    checker.param_bounds = vec![TraitSet::from([Trait::Copy])];
    checker
        .insert_call_resolution(
            ExprId(0),
            CallRes {
                target: CallTarget::Value,
                args: vec![ArgSource::Given(0)],
                inout_sources: Vec::new(),
            },
        )
        .unwrap();
    let mut transaction = InferenceTransaction::new(&mut checker, true).unwrap();
    budget.arm(target);
    let result = catch_unwind(AssertUnwindSafe(|| -> CheckResult<()> {
        transaction.push_inout_type(ExprId(0), 0, source_ty.copy_in(budget)?)?;
        let pending = transaction.inout_types[0].copy_in(budget)?;
        transaction.publish_inout_source(pending)?;
        assert_eq!(
            transaction.tables.call_resolutions[&ExprId(0)].inout_sources,
            [InoutSource {
                param: 0,
                mode: InoutMode::Copy,
                ty: source_ty.clone(),
            }]
        );
        transaction.rollback()
    }));
    drop(transaction);
    checker.assert_settled();
    assert!(checker.inout_types.is_empty());
    assert!(
        checker.tables.call_resolutions[&ExprId(0)]
            .inout_sources
            .is_empty()
    );
    assert!(checker.tables.expr_tys.is_empty());
    assert!(checker.tables.linear_exprs.is_empty());
    match result {
        Ok(result) => (result, false),
        Err(_) => (Ok(()), true),
    }
}

#[test]
fn deep_expression_continuations_restore_context_on_a_default_thread() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut ast = ast::Module::default();
        let literal = append_expr(&mut ast, ExprKind::Bool(true));
        let mut root = literal;
        let mut visits = 1;
        for depth in 0..20_000 {
            let kind = match depth % 4 {
                0 => ExprKind::Unary {
                    op: UnOp::Not,
                    operand: root,
                },
                1 => ExprKind::Block(ast::Block {
                    statements: Vec::new(),
                    tail: Some(root),
                }),
                2 => {
                    visits += 2;
                    ExprKind::If {
                        condition: literal,
                        then_branch: root,
                        else_branch: Some(literal),
                    }
                }
                _ => ExprKind::Scope { body: root },
            };
            root = append_expr(&mut ast, kind);
            visits += 1;
        }
        let control = CompilerControl::new(CompilerProfile::default());
        let storage = TableStorage::default();
        let mut checker = Checker::new(CheckerInput {
            budget: &control,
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
        checker.push_body(root, Ty::Bool, false).unwrap();
        let span_hint = checker.span_hint;
        assert_eq!(checker.infer_expr(root, Some(&Ty::Bool)).unwrap(), Ty::Bool);
        assert_eq!(checker.audit.len(), visits);
        assert_eq!(checker.expr_tys.len(), visits);
        assert_eq!(checker.span_hint, span_hint);
        assert_eq!(checker.scope_depth, 0);
        assert_eq!(checker.body().scopes.len(), 1);
        assert_eq!(checker.scope_spans.len(), 1);
        assert!(checker.tables.diagnostics.is_empty());
        checker.pop_body().unwrap();
        let tables = checker.finish().unwrap();
        assert_eq!(tables.expr_tys.len(), ast.exprs.len());
    })
    .join()
    .unwrap();
}

#[test]
fn nested_closure_bodies_use_the_expression_worklist_on_a_default_thread() {
    std::thread::spawn(|| {
        let world = World::new();
        let mut ast = ast::Module::default();
        let literal = append_expr(&mut ast, ExprKind::Int(crate::numeric::Exact::from_i64(1)));
        let mut previous = None;
        for _ in 0..8_192 {
            let statements = previous
                .into_iter()
                .map(|expr| ast::Stmt {
                    kind: ast::StmtKind::Expr(expr),
                    span: ast.expr(expr).span,
                })
                .collect();
            let body = append_expr(
                &mut ast,
                ExprKind::Block(ast::Block {
                    statements,
                    tail: Some(literal),
                }),
            );
            previous = Some(append_expr(
                &mut ast,
                ExprKind::Closure {
                    params: Vec::new(),
                    return_type: None,
                    body,
                },
            ));
        }
        let control = CompilerControl::new(CompilerProfile::default());
        let storage = TableStorage::default();
        let mut checker = Checker::new(CheckerInput {
            budget: &control,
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
        checker.push_body(literal, Ty::Int, false).unwrap();
        checker.scope_depth = 3;
        let ty = checker.infer_expr(previous.unwrap(), None).unwrap();
        let resolved = checker.resolve(&ty).unwrap();
        let Ty::Fn(params, return_type, crate::check::types::Row::Var(_)) = &resolved else {
            panic!("a closure type with an inferred row: {resolved:?}")
        };
        assert!(params.is_empty());
        assert_eq!(**return_type, Ty::Int);
        assert_eq!(checker.tables.closures.len(), 8_192);
        assert_eq!(checker.tables.bodies.len(), 8_192);
        assert_eq!(checker.bodies.len(), 1);
        assert_eq!(checker.body().scopes.len(), 1);
        assert_eq!(checker.scope_spans.len(), 1);
        assert_eq!(checker.scope_depth, 3);
        assert!(checker.tables.diagnostics.is_empty());
        checker.assert_settled();
    })
    .join()
    .unwrap();
}

#[test]
fn every_early_exit_restores_every_checker_field() {
    with_pair(|checker, untouched| {
        for after in 0..6 {
            assert_eq!(leave_early(checker, after), Err(()));
            checker.assert_same(untouched);
        }
    });
}

#[test]
fn unwinding_a_transaction_restores_open_bodies_and_scopes() {
    with_pair(|checker, untouched| {
        for after in 0..6 {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut transaction = InferenceTransaction::new(checker, true).unwrap();
                for step in 0..=after {
                    mutate(&mut transaction, step);
                }
                panic!("injected inference exit");
            }));
            assert!(result.is_err());
            checker.assert_same(untouched);
        }
    });
}

#[test]
fn nested_commits_remain_owned_by_the_outer_transaction() {
    with_pair(|checker, untouched| {
        {
            let mut outer = InferenceTransaction::new(checker, true).unwrap();
            mutate(&mut outer, 0);
            for step in 1..6 {
                let mut inner = InferenceTransaction::new(&mut outer, true).unwrap();
                mutate(&mut inner, step);
                inner.commit().unwrap();
            }
        }
        checker.assert_same(untouched);
    });
}

#[test]
fn an_inner_rollback_preserves_the_committed_parent() {
    with_pair(|checker, expected| {
        {
            let mut outer = InferenceTransaction::new(checker, true).unwrap();
            mutate(&mut outer, 0);
            {
                let mut inner = InferenceTransaction::new(&mut outer, true).unwrap();
                for step in 1..6 {
                    mutate(&mut inner, step);
                }
            }
            outer.commit().unwrap();
        }
        mutate(expected, 0);
        checker.assert_same(expected);
    });
}

#[test]
fn a_rejected_probe_cannot_suppress_the_real_type_size_diagnostic() {
    with_pair(|checker, expected| {
        let oversized = Ty::Tuple(vec![Ty::Int; MAX_TYPE_NODES]);
        checker
            .probe_call(|checker| {
                let copied = checker.copy_ty(&oversized)?;
                checker.bounded_binding_type(copied, Span::new(10, 20))?;
                Ok(())
            })
            .unwrap();
        checker.assert_same(expected);
        for current in [checker, expected] {
            current
                .bounded_binding_type(current.copy_ty(&oversized).unwrap(), Span::new(10, 20))
                .unwrap();
            assert_eq!(current.tables.diagnostics.len(), 1);
            assert_eq!(current.tables.diagnostics[0].code, "type-size-limit");
        }
    });
}

#[test]
fn nested_candidate_probes_restore_the_enclosing_probe() {
    with_pair(|checker, untouched| {
        checker
            .probe_call(|outer| {
                let before = outer.probes.test_candidate().cloned();
                outer.probe_call(|inner| {
                    inner.probes.missing(inner.budget)?;
                    inner.push_scope(Span::new(10, 20))?;
                    inner.mark_used(0, 0)?;
                    Ok(())
                })?;
                assert_eq!(outer.probes.test_candidate(), before.as_ref());
                Ok(())
            })
            .unwrap();
        checker.assert_same(untouched);
    });
}

#[test]
fn nested_transactions_retain_the_enclosing_candidate_history_without_copying() {
    with_pair(|checker, untouched| {
        checker
            .probe_call(|outer| {
                outer.probes.potential(outer.budget)?;
                for index in 0..4096 {
                    outer.probes.record(
                        index,
                        index,
                        0,
                        outer.budget,
                        &mut outer.resources.probes,
                    )?;
                }
                let probe = outer.probes.test_candidate_mut().as_mut().unwrap();
                probe.potential = false;
                probe.potential_events = 0;
                let audit = probe.tainted_audit.as_ptr();
                let types = probe.tainted_expr_tys.as_ptr();
                for _ in 0..64 {
                    {
                        let mut inner = InferenceTransaction::new(outer, true).unwrap();
                        let budget = inner.budget;
                        inner.probes.potential(budget)?;
                    }
                    outer.probe_call(|inner| {
                        inner.probes.missing(inner.budget)?;
                        Ok(())
                    })?;
                    let probe = outer.probes.test_candidate().unwrap();
                    assert_eq!(probe.tainted_audit.as_ptr(), audit);
                    assert_eq!(probe.tainted_expr_tys.as_ptr(), types);
                }
                Ok(())
            })
            .unwrap();
        checker.assert_same(untouched);
    });
}

#[test]
fn body_publication_has_exact_resources_and_one_under_refusals() {
    let world = World::new();
    let mut ast = ast::Module::default();
    let body = append_expr(&mut ast, ExprKind::Missing(Vec::new()));
    for (work, storage, succeeds) in [
        (20, 672, true),
        (21, 673, true),
        (19, 672, false),
        (20, 671, false),
    ] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let table_storage = TableStorage::default();
        let mut checker = body_checker(&budget, &world, &ast, &table_storage);
        let return_type = materialize::int_type(&budget).unwrap();
        let result = checker.push_body(body, return_type, false);
        if succeeds {
            result.unwrap();
            assert_eq!(checker.bodies.len(), 1);
            assert_eq!(checker.body().scopes.len(), 1);
            assert_eq!(checker.scope_spans, [ast.expr(body).span]);
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 20,
                    storage: 672,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert!(checker.bodies.is_empty());
            assert!(checker.scope_spans.is_empty());
        }
        checker.assert_settled();
    }
}

#[test]
fn body_publication_is_atomic_at_every_admission_and_poll() {
    let world = World::new();
    let mut ast = ast::Module::default();
    let body = append_expr(&mut ast, ExprKind::Missing(Vec::new()));
    let table_storage = TableStorage::default();
    let trace = MemberStopBudget::new();
    let mut checker = body_checker(&trace, &world, &ast, &table_storage);
    let return_type = materialize::int_type(&trace).unwrap();
    let before = trace.control.usage();
    trace.arm(None);
    checker.push_body(body, return_type, false).unwrap();
    let after = trace.control.usage();
    assert_eq!(trace.admitted.borrow().as_slice(), &[1, 5, 2]);
    assert_eq!(trace.polls.get(), 11);
    assert_eq!(after.work - before.work, 12);
    assert_eq!(after.storage - before.storage, 480);
    assert_eq!(checker.bodies.len(), 1);
    assert_eq!(checker.scope_spans, [ast.expr(body).span]);
    checker.assert_settled();
    let targets = member_targets(trace.admissions.get(), trace.polls.get());

    for target in targets {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = MemberStopBudget::new();
            let table_storage = TableStorage::default();
            let mut checker = body_checker(&budget, &world, &ast, &table_storage);
            let return_type = materialize::int_type(&budget).unwrap();
            budget.arm(Some((target, stop)));
            let result = catch_unwind(AssertUnwindSafe(|| {
                checker.push_body(body, return_type, false)
            }));
            match (stop, result) {
                (InjectedStop::Error, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Invalidated);
                }
                (InjectedStop::Cancel, Ok(Err(error))) => {
                    assert_eq!(error, CompilerError::Cancelled);
                }
                (InjectedStop::Panic, Err(_)) => {}
                _ => panic!("unexpected body publication outcome"),
            }
            assert_eq!(
                budget.control.usage(),
                budget.usage_at_stop.get().expect("injected stop usage")
            );
            assert!(checker.bodies.is_empty());
            assert!(checker.scope_spans.is_empty());
            checker.assert_settled();
        }
    }
}

#[test]
fn call_targets_keeps_its_exact_prepaid_output_through_candidate_cleanup() {
    let trace = MemberStopBudget::new();
    assert_eq!(
        run_call_targets(&trace, None),
        Ok(vec![CallTarget::Fn(FnId(7))])
    );
    assert_eq!(trace.admitted.borrow().as_slice(), &[1, 1]);
    let targets = member_targets(trace.admissions.get(), trace.polls.get());

    for target in targets {
        for stop in [
            InjectedStop::Error,
            InjectedStop::Cancel,
            InjectedStop::Panic,
        ] {
            let budget = MemberStopBudget::new();
            assert_call_targets_stopped(&budget, stop, || {
                run_call_targets(&budget, Some((target, stop)))
            });
        }
    }
}

#[test]
fn member_fit_candidates_finish_match_and_mismatch_on_every_abnormal_exit() {
    let world = World::new();
    let ast = ast::Module::default();
    let storage = TableStorage::default();
    for fit in [MemberFit::Struct, MemberFit::Variant] {
        for compatible in [true, false] {
            let trace = MemberStopBudget::new();
            assert_eq!(
                run_member_fit(&world, &ast, &storage, &trace, None, fit, compatible,),
                Ok(compatible)
            );
            assert_eq!(trace.admitted.borrow().first(), Some(&4));
            let targets = member_targets(trace.admissions.get(), trace.polls.get());

            for target in targets {
                for stop in [
                    InjectedStop::Error,
                    InjectedStop::Cancel,
                    InjectedStop::Panic,
                ] {
                    let budget = MemberStopBudget::new();
                    assert_member_stopped(&budget, stop, || {
                        run_member_fit(
                            &world,
                            &ast,
                            &storage,
                            &budget,
                            Some((target, stop)),
                            fit,
                            compatible,
                        )
                    });
                }
            }
        }
    }
}

#[test]
fn inout_sources_finalize_actual_places_in_parameter_order_and_lexical_bounds() {
    let source = r"
resource Token { value: Int }
fn close(value: Token) { match value { Token(value: _) => {} } }
resource Vault { xs: List<Int> }
fn close(value: Vault) { match value { Vault(xs: _) => {} } }
fn mutate<resource T>(value: inout T) {}
fn ordered(first: inout Int, second: inout Token, extra: Int = 3) {}
fn generic_copy<T>(value: inout T) { mutate(&value) }
fn generic_move<resource T>(value: inout T) { mutate(&value) }
fn nested_copy<T>(value: T) {
    let nested = fn(input: T) {
        var own = input
        mutate(&own)
    }
    nested(value)
}
fn nested_move<resource T>(value: T) {
    let nested = fn(input: T) {
        var own = input
        mutate(&own)
    }
    nested(value)
}
fn main() {
    var number = 1
    var token = Token(value: 2)
    ordered(second: &token, first: &number)
    number.ordered(second: &token)
    var late = []
    mutate(&late)
    late.push(1)
    push(&late, 2)
    mutate(&late[0])
    var values = [1: 2]
    mutate(&values[1])
    var tokens = [Token(value: 4)]
    mutate(&tokens)
    var vault = Vault(xs: [1, 2])
    mutate(&vault.xs)
    mutate(&vault.xs[0..1])
    vault.xs.push(3)
    close(token)
}
";
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.into()).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{:?}",
            module.syntax_diagnostics()
        );
    }
    let checked = crate::project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    let tables = &checked.module_tables()[0];
    let mut observed = Vec::new();
    for (expr, resolution) in &tables.call_resolutions {
        let span = modules[0].ast().expr(*expr).span;
        let text = &source[span.start as usize..span.end as usize];
        if !resolution.inout_sources.is_empty() {
            observed.push((text, resolution.inout_sources.clone()));
        }
        if let ExprKind::Call { args, .. } = &modules[0].ast().expr(*expr).kind {
            for arg in args.iter().filter(|arg| arg.by_ref) {
                assert!(!tables.expr_tys.contains_key(&arg.value), "{text}");
                assert!(!tables.linear_exprs.contains_key(&arg.value), "{text}");
            }
        }
    }
    let token = Ty::Struct(
        StructId(
            checked
                .world
                .structs
                .iter()
                .position(|info| info.name == "Token")
                .unwrap() as u32,
        ),
        Vec::new(),
    );
    let copy = |param, ty| InoutSource {
        param,
        mode: InoutMode::Copy,
        ty,
    };
    let moved = |param, ty| InoutSource {
        param,
        mode: InoutMode::Move,
        ty,
    };
    assert!(
        observed.contains(&(
            "number.ordered(second: &token)",
            vec![copy(0, Ty::Int), moved(1, token.clone())]
        )),
        "{observed:?}"
    );
    assert!(
        observed.contains(&("push(&late, 2)", vec![copy(0, Ty::List(Box::new(Ty::Int)))])),
        "{observed:?}"
    );
    assert_eq!(
        observed
            .iter()
            .filter(|(text, sources)| *text == "mutate(&own)"
                && *sources == vec![copy(0, Ty::Param(0))])
            .count(),
        1,
        "{observed:?}"
    );
    assert_eq!(
        observed
            .iter()
            .filter(|(text, sources)| *text == "mutate(&own)"
                && *sources == vec![moved(0, Ty::Param(0))])
            .count(),
        1,
        "{observed:?}"
    );
    assert!(
        observed.contains(&(
            "ordered(second: &token, first: &number)",
            vec![copy(0, Ty::Int), moved(1, token.clone())]
        )),
        "{observed:?}"
    );
    assert!(
        observed.contains(&("mutate(&late)", vec![copy(0, Ty::List(Box::new(Ty::Int)))])),
        "{observed:?}"
    );
    assert!(
        observed.contains(&("mutate(&late[0])", vec![copy(0, Ty::Int)])),
        "{observed:?}"
    );
    assert_eq!(
        observed
            .iter()
            .filter(|(text, sources)| *text == "mutate(&value)"
                && *sources == vec![copy(0, Ty::Param(0))])
            .count(),
        1,
        "{observed:?}"
    );
    assert_eq!(
        observed
            .iter()
            .filter(|(text, sources)| *text == "mutate(&value)"
                && *sources == vec![moved(0, Ty::Param(0))])
            .count(),
        1,
        "{observed:?}"
    );
    assert!(
        observed.contains(&("late.push(1)", vec![copy(0, Ty::List(Box::new(Ty::Int)))])),
        "{observed:?}"
    );
    assert!(
        observed.contains(&("mutate(&values[1])", vec![copy(0, Ty::Int)])),
        "{observed:?}"
    );
    assert!(
        observed.contains(&("mutate(&tokens)", vec![moved(0, Ty::List(Box::new(token)))])),
        "{observed:?}"
    );
    for call in [
        "mutate(&vault.xs)",
        "mutate(&vault.xs[0..1])",
        "vault.xs.push(3)",
    ] {
        assert!(
            observed.contains(&(call, vec![copy(0, Ty::List(Box::new(Ty::Int)))])),
            "{observed:?}"
        );
    }
}

#[test]
fn inout_source_staging_and_publication_rollback_at_every_stop() {
    for source_ty in [
        Ty::Param(0),
        Ty::Tuple(vec![Ty::List(Box::new(Ty::Param(0))), Ty::Int]),
    ] {
        let trace = MemberStopBudget::new();
        assert_eq!(
            source_fact_transaction(&trace, None, &source_ty),
            (Ok(()), false)
        );
        let targets = sampled_stops(trace.charges.get())
            .map(MemberStopAt::Charge)
            .chain(member_targets(trace.admissions.get(), trace.polls.get()))
            .collect::<Vec<_>>();
        assert!(!targets.is_empty());
        for target in targets {
            for stop in [
                InjectedStop::Error,
                InjectedStop::Cancel,
                InjectedStop::Panic,
            ] {
                let budget = MemberStopBudget::new();
                let (result, panicked) =
                    source_fact_transaction(&budget, Some((target, stop)), &source_ty);
                match stop {
                    InjectedStop::Error => assert_eq!(result, Err(CompilerError::Invalidated)),
                    InjectedStop::Cancel => assert_eq!(result, Err(CompilerError::Cancelled)),
                    InjectedStop::Panic => assert!(panicked),
                }
                assert_eq!(budget.control.usage(), budget.usage_at_stop.get().unwrap());
            }
        }
    }
}

#[test]
fn inout_source_transaction_has_exact_and_one_under_resource_limits() {
    for source_ty in [
        Ty::Param(0),
        Ty::Tuple(vec![Ty::List(Box::new(Ty::Param(0))), Ty::Int]),
    ] {
        let trace = MemberStopBudget::new();
        assert_eq!(
            source_fact_transaction(&trace, None, &source_ty),
            (Ok(()), false)
        );
        let measured = trace.control.usage();
        for (work, storage, succeeds) in [
            (measured.work, measured.storage, true),
            (measured.work - 1, measured.storage, false),
            (measured.work, measured.storage - 1, false),
        ] {
            let mut budget = MemberStopBudget::new();
            budget.control = CompilerControl::new(
                CompilerLimits {
                    work,
                    storage,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let (result, panicked) = source_fact_transaction(&budget, None, &source_ty);
            assert!(!panicked);
            if succeeds {
                result.unwrap();
                assert_eq!(budget.control.usage(), measured);
            } else {
                assert!(
                    matches!(result, Err(CompilerError::BudgetExceeded { .. })),
                    "{result:?}"
                );
            }
        }
    }
}

#[test]
fn invalid_inout_arguments_remain_normal_source_diagnostics() {
    for (call, code) in [
        ("plain(&number)", "ref-not-inout"),
        ("mutating(number)", "inout-needs-ref"),
        ("mutating()", "missing-arg"),
    ] {
        let source = format!(
            "fn plain(value: Int) {{}}\nfn mutating(value: inout Int) {{}}\nfn main() {{\n var number = 1\n {call}\n}}"
        );
        let modules = crate::project::with_prelude(vec![
            crate::project::analyze_source("main", "main.wzi", source).unwrap(),
        ])
        .unwrap();
        for module in &modules {
            assert!(
                module.syntax_diagnostics().is_empty(),
                "{:?}",
                module.syntax_diagnostics()
            );
        }
        let checked = crate::project::check_modules(&modules, 0)
            .expect("source errors remain diagnostic answers");
        assert!(checked.has_errors());
        assert!(
            checked.module_tables()[0]
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code),
            "{call}: {:?}",
            checked.module_tables()[0].diagnostics
        );
    }
}

#[test]
fn ordinary_failure_after_inout_fact_publication_restores_the_original_call() {
    use crate::check::transaction::copy::BeforeImage;
    let world = World::new();
    let ast = ast::Module::default();
    let storage = TableStorage::default();
    let budget = CompilerControl::new(CompilerProfile::default());
    let mut checker = body_checker(&budget, &world, &ast, &storage);
    checker
        .insert_call_resolution(
            ExprId(0),
            CallRes {
                target: CallTarget::Value,
                args: vec![ArgSource::Given(0)],
                inout_sources: Vec::new(),
            },
        )
        .unwrap();
    let result = (|| -> CheckResult<()> {
        let mut transaction = InferenceTransaction::new(&mut checker, true)?;
        transaction.push_inout_type(ExprId(0), 0, materialize::int_type(&budget)?)?;
        let pending = transaction.inout_types[0].copy_in(&budget)?;
        transaction.publish_inout_source(pending)?;
        Err(CompilerError::Invalidated)
    })();
    assert_eq!(result, Err(CompilerError::Invalidated));
    checker.assert_settled();
    assert!(checker.inout_types.is_empty());
    assert!(
        checker.tables.call_resolutions[&ExprId(0)]
            .inout_sources
            .is_empty()
    );
}
