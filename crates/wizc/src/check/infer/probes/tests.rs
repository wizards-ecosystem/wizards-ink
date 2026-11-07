use super::*;

use crate::check::infer::obligations::{CallParam, Demand};
use crate::check::traits::Trait;

struct Fixture {
    control: crate::compiler_control::CompilerControl,
    storage: UnifierStorage,
    obligation_capacity: u64,
    world: World,
    unifier: Unifier,
    diagnostics: Vec<Diagnostic>,
    audit: Vec<(Span, Ty)>,
    holes: Vec<(ExprId, Ty)>,
    roots: Vec<Ty>,
    obligations: Obligations,
    expressions: Vec<(ExprId, Ty)>,
}

impl Fixture {
    fn fresh(&mut self) -> Ty {
        self.unifier.fresh_in(&self.control, &self.storage).unwrap()
    }
    fn obligation(&mut self, ty: Ty, span: Span, requirement: Demand) {
        let result = match requirement {
            Demand::Discarded => self.obligations.push_discarded(
                ty,
                span,
                &self.control,
                &mut self.obligation_capacity,
            ),
            Demand::Interpolation(format) => self.obligations.push_interpolation(
                ty,
                span,
                format,
                &self.control,
                &mut self.obligation_capacity,
            ),
            Demand::MapKey => self.obligations.push_map_key(
                ty,
                span,
                &self.control,
                &mut self.obligation_capacity,
            ),
            Demand::SetElement => self.obligations.push_set_element(
                ty,
                span,
                &self.control,
                &mut self.obligation_capacity,
            ),
            Demand::Bound { wanted, why } => self.obligations.push_bound(
                ty,
                span,
                wanted,
                &why,
                &self.control,
                &mut self.obligation_capacity,
            ),
            Demand::Copyable { param, why, help } => self.obligations.push_copyable(
                ty,
                CallParam { span, param },
                &why,
                &help,
                &self.control,
                &mut self.obligation_capacity,
            ),
            Demand::Interface {
                interface,
                param,
                why,
            } => self.obligations.push_interface(
                ty,
                CallParam { span, param },
                interface,
                &why,
                &self.control,
                &mut self.obligation_capacity,
            ),
            Demand::Operator(operator) => self.obligations.push_operator(
                ty,
                span,
                operator,
                &self.control,
                &mut self.obligation_capacity,
            ),
            Demand::Unreached(message) => self.obligations.push_unreached(
                ty,
                span,
                &message,
                &self.control,
                &mut self.obligation_capacity,
            ),
        };
        result.unwrap();
    }

    fn inputs(&self) -> Inputs<'_> {
        Inputs {
            diagnostics: &self.diagnostics,
            audit: &self.audit,
            holes_found: &self.holes,
            hole_roots: &self.roots,
            obligations: &self.obligations,
            expr_tys: &self.expressions,
        }
    }

    fn finish(&mut self, probes: &mut Harness, context: ProbeContext) -> ProbeOutcome {
        probes
            .inner
            .finish(
                context,
                Inputs {
                    diagnostics: &self.diagnostics,
                    audit: &self.audit,
                    holes_found: &self.holes,
                    hole_roots: &self.roots,
                    obligations: &self.obligations,
                    expr_tys: &self.expressions,
                },
                ProbeChecking {
                    lookups: None,
                    budget: &probes.control,
                    unifier_storage: &self.storage,
                    world: &self.world,
                    module: ModuleId(0),
                    unifier: &mut self.unifier,
                    bounds: &[],
                    witnesses: &[],
                    names: &[],
                },
            )
            .unwrap()
    }
}

impl Default for Fixture {
    fn default() -> Self {
        let unifier = Unifier::default();
        let storage = UnifierStorage::new(&unifier);
        Self {
            control: control(),
            storage,
            unifier,
            obligation_capacity: 0,
            world: World::default(),
            diagnostics: Vec::new(),
            audit: Vec::new(),
            holes: Vec::new(),
            roots: Vec::new(),
            obligations: Obligations::default(),
            expressions: Vec::new(),
        }
    }
}

struct Harness {
    inner: Probes,
    storage: ProbeStorage,
    control: crate::compiler_control::CompilerControl,
}

impl Harness {
    fn for_fixture(fixture: &Fixture) -> Self {
        Self {
            control: fixture.control.clone(),
            ..Self::default()
        }
    }
    fn enter_candidate(&mut self) -> SuspendedCandidate {
        let prepared = Probes::prepare_candidate(&self.control, &mut self.storage).unwrap();
        self.inner.enter_candidate(prepared)
    }
    fn missing(&mut self) {
        self.inner.missing(&self.control).unwrap();
    }
    fn potential(&mut self) -> bool {
        self.inner.potential(&self.control).unwrap()
    }
    fn record(&mut self, audit: usize, expr_ty: usize, previous: u32) {
        self.inner
            .record(audit, expr_ty, previous, &self.control, &mut self.storage)
            .unwrap();
    }
    fn observe_use(&mut self, body: usize, local: usize) {
        self.inner
            .observe_use(body, local, &self.control, &mut self.storage)
            .unwrap();
    }
    fn recover(&mut self, report: Recovered) {
        self.inner
            .recover(report, &self.control, &mut self.storage)
            .unwrap();
    }
    fn recovered_use(&self, span: Span) -> bool {
        self.inner.recovered_use(span, &self.control).unwrap()
    }
    fn recovered_input(&self, expr: ExprId) -> Option<bool> {
        self.inner.recovered_input(expr, &self.control).unwrap()
    }
    fn begin(&self, inputs: Inputs<'_>, locals: Vec<usize>) -> ProbeContext {
        self.inner.begin(inputs, locals, &self.control).unwrap()
    }
}

impl Default for Harness {
    fn default() -> Self {
        let inner = Probes::default();
        let storage = ProbeStorage::new(&inner);
        Self {
            inner,
            storage,
            control: control(),
        }
    }
}

impl std::ops::Deref for Harness {
    type Target = Probes;
    fn deref(&self) -> &Probes {
        &self.inner
    }
}

impl std::ops::DerefMut for Harness {
    fn deref_mut(&mut self) -> &mut Probes {
        &mut self.inner
    }
}

fn control() -> crate::compiler_control::CompilerControl {
    crate::compiler_control::CompilerControl::new(
        crate::compiler_control::CompilerProfile::default(),
    )
}

fn recovered(expr: u32, missing: bool, declaration: Span) -> Recovered {
    Recovered {
        missing,
        inputs: vec![(ExprId(expr), missing)],
        uses: HashSet::from([declaration]),
    }
}

#[test]
fn prefixes_are_outside_the_probe_and_only_existing_local_uses_escape() {
    let mut fixture = Fixture::default();
    let span = Span::new(0, 1);
    fixture
        .diagnostics
        .push(Diagnostic::error("prefix", span, "earlier error"));
    let fresh = fixture.fresh();
    fixture.audit.push((span, fresh));
    let fresh = fixture.fresh();
    fixture.holes.push((ExprId(0), fresh));
    fixture.obligation(Ty::Int, span, Demand::Discarded);
    fixture.expressions.push((ExprId(0), Ty::Error));
    let mut probes = Harness::for_fixture(&fixture);
    probes.enter_candidate();
    probes.observe_use(0, 0);
    let context = probes.begin(fixture.inputs(), vec![2, 1]);
    for (body, local) in [(1, 0), (0, 1), (1, 0), (0, 2), (2, 0)] {
        probes.observe_use(body, local);
    }
    fixture.expressions.push((ExprId(1), Ty::Int));
    fixture.audit.push((span, Ty::Int));
    fixture.obligation(Ty::unit(), span, Demand::Discarded);
    let outcome = fixture.finish(&mut probes, context);
    assert_eq!(
        outcome,
        ProbeOutcome {
            viability: ProbeViability::Viable,
            missing: false,
            used: vec![(0, 1), (1, 0)],
        }
    );
    assert!(!fixture.unifier.is_resolved(&fixture.holes[0].1));
}

#[test]
fn a_probe_marks_the_hole_roots_it_added() {
    let mut fixture = Fixture::default();
    let before = fixture.fresh();
    fixture.roots.push(before.clone());
    let mut probes = Harness::for_fixture(&fixture);
    probes.enter_candidate();
    let context = probes.begin(fixture.inputs(), Vec::new());
    let added = fixture.fresh();
    fixture.roots.push(added.clone());
    let outcome = fixture.finish(&mut probes, context);
    assert_eq!(outcome.viability, ProbeViability::Viable);
    assert!(fixture.unifier.is_resolved(&added));
    assert!(!fixture.unifier.is_resolved(&before));
}

#[test]
fn potentiality_keeps_independent_failures_and_missing_input_precedence() {
    for failure in [
        "none",
        "expression",
        "audit",
        "diagnostic",
        "format",
        "discard",
        "hash",
        "bound",
        "missing",
    ] {
        let mut fixture = Fixture::default();
        let mut probes = Harness::for_fixture(&fixture);
        probes.enter_candidate();
        let context = probes.begin(fixture.inputs(), Vec::new());
        let events = probes.potential_events();
        assert!(probes.potential());
        let span = Span::new(0, 1);
        fixture.expressions.push((ExprId(0), Ty::Error));
        let fresh = fixture.fresh();
        fixture.audit.push((span, fresh));
        probes.record(0, 0, events);
        let hole = fixture.fresh();
        fixture.holes.push((ExprId(1), hole.clone()));
        match failure {
            "none" => {}
            "expression" => fixture.expressions.push((ExprId(2), Ty::Error)),
            "audit" => {
                let fresh = fixture.fresh();
                fixture.audit.push((span, fresh));
            }
            "diagnostic" => {
                fixture
                    .diagnostics
                    .push(Diagnostic::error("independent", span, "sibling error"));
            }
            "format" => fixture.obligation(
                Ty::Fn(vec![], Box::new(Ty::Int), crate::check::types::Row::free()),
                span,
                Demand::Interpolation(None),
            ),
            "discard" => fixture.obligation(Ty::Int, span, Demand::Discarded),
            "hash" => fixture.obligation(Ty::Float, span, Demand::MapKey),
            "bound" => fixture.obligation(
                Ty::Float,
                span,
                Demand::Bound {
                    wanted: Trait::Hash,
                    why: "input".to_owned(),
                },
            ),
            "missing" => probes.missing(),
            _ => unreachable!(),
        }
        let outcome = fixture.finish(&mut probes, context);
        assert_eq!(
            outcome.viability,
            if failure == "none" {
                ProbeViability::Potential
            } else {
                ProbeViability::Invalid
            },
            "{failure}"
        );
        assert_eq!(outcome.missing, failure == "missing");
        assert_eq!(
            fixture.unifier.is_resolved(&hole),
            !matches!(failure, "missing" | "expression"),
            "{failure}"
        );
    }
}

#[test]
fn nested_snapshots_restore_recovery_and_candidate_histories_without_copying() {
    let mut probes = Harness::default();
    let old = Span::new(1, 2);
    let inner = Span::new(3, 4);
    probes.recover(recovered(0, false, old));
    let outer_checkpoint = Probed::save(&mut probes);
    let suspended = probes.enter_candidate();
    let probe = probes.candidate.as_mut().unwrap();
    probe.tainted_audit.extend(0..4096);
    probe.tainted_expr_tys.extend(0..4096);
    probe.tainted_audit.reserve(1);
    probe.tainted_expr_tys.reserve(1);
    let audit_pointer = probe.tainted_audit.as_ptr();
    let expression_pointer = probe.tainted_expr_tys.as_ptr();
    let checkpoint = Probed::save(&mut probes);
    probes.potential();
    probes.missing();
    probes.record(4096, 4096, 0);
    probes.recover(recovered(0, true, inner));
    probes.recover(recovered(1, true, inner));
    probes.observe_use(0, 0);
    Probed::restore(&mut probes, checkpoint);
    assert_eq!(probes.recovered_input(ExprId(0)), Some(false));
    assert_eq!(probes.recovered_input(ExprId(1)), None);
    assert!(probes.recovered_use(old));
    assert!(!probes.recovered_use(inner));
    assert!(probes.observed_uses.is_empty());
    let probe = probes.candidate.as_ref().unwrap();
    assert!(!probe.potential && !probe.missing);
    assert_eq!(probe.tainted_audit.len(), 4096);
    assert_eq!(probe.tainted_expr_tys.len(), 4096);
    assert_eq!(probe.tainted_audit.as_ptr(), audit_pointer);
    assert_eq!(probe.tainted_expr_tys.as_ptr(), expression_pointer);
    let checkpoint = Probed::save(&mut probes);
    let enclosing = probes.enter_candidate();
    probes.missing();
    probes.restore_candidate(enclosing);
    Probed::restore(&mut probes, checkpoint);
    assert_eq!(
        probes.candidate.as_ref().unwrap().tainted_audit.as_ptr(),
        audit_pointer
    );
    probes.restore_candidate(suspended);
    Probed::restore(&mut probes, outer_checkpoint);
    assert!(Probed::settled(&probes));
    probes.assert_finished();
}

#[test]
fn committed_recovery_survives_while_only_top_level_commit_clears_use_history() {
    let mut probes = Harness::default();
    let declaration = Span::new(1, 2);
    let outer = Probed::save(&mut probes);
    probes.observe_use(0, 0);
    let inner = Probed::save(&mut probes);
    probes.observe_use(0, 1);
    probes.recover(recovered(0, true, declaration));
    Probed::commit(&mut probes, inner);
    probes.committed(true);
    assert_eq!(probes.observed_uses.as_slice(), [(0, 0), (0, 1)]);
    Probed::commit(&mut probes, outer);
    probes.committed(false);
    assert_eq!(probes.recovered_input(ExprId(0)), Some(true));
    assert!(probes.recovered_use(declaration));
    assert!(Probed::settled(&probes));
    probes.assert_finished();
}

#[test]
fn candidate_finish_includes_typed_pair_admission_and_retains_on_refusal() {
    use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
    for (work, bytes, accepted) in [(24, 544, true), (23, 544, false), (24, 543, false)] {
        let budget = CompilerControl::new(
            CompilerLimits {
                work,
                storage: bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let world = World::new();
        let mut unifier = Unifier::default();
        let unifier_storage = UnifierStorage::new(&unifier);
        let obligations = Obligations::default();
        let inputs = || Inputs {
            diagnostics: &[],
            audit: &[],
            holes_found: &[],
            hole_roots: &[],
            obligations: &obligations,
            expr_tys: &[],
        };
        let mut probes = Probes::default();
        let mut storage = ProbeStorage::new(&probes);
        let prepared = Probes::prepare_candidate(&budget, &mut storage).unwrap();
        probes.enter_candidate(prepared);
        let context = probes.begin(inputs(), vec![1], &budget).unwrap();
        probes.missing(&budget).unwrap();
        probes.observe_use(0, 0, &budget, &mut storage).unwrap();
        let outcome = probes.finish(
            context,
            inputs(),
            ProbeChecking {
                lookups: None,
                budget: &budget,
                unifier_storage: &unifier_storage,
                world: &world,
                module: ModuleId(0),
                unifier: &mut unifier,
                bounds: &[],
                witnesses: &[],
                names: &[],
            },
        );
        if accepted {
            assert_eq!(
                outcome.unwrap(),
                ProbeOutcome {
                    viability: ProbeViability::Invalid,
                    missing: true,
                    used: vec![(0, 0)]
                }
            );
            assert!(probes.candidate.is_none());
            assert_eq!(
                budget.usage(),
                CompilerUsage {
                    work: 24,
                    storage: 544,
                    ..CompilerUsage::default()
                }
            );
        } else {
            assert!(matches!(outcome, Err(CompilerError::BudgetExceeded { .. })));
            assert!(probes.candidate.as_ref().unwrap().missing);
            assert_eq!(probes.observed_uses.as_slice(), [(0, 0)]);
        }
    }
}

#[test]
fn candidate_storage_refusal_precedes_semantic_entry() {
    use crate::compiler_control::{CompilerControl, CompilerLimits};
    let budget = CompilerControl::new(
        CompilerLimits {
            storage: 159,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let probes = Probes::default();
    let mut storage = ProbeStorage::new(&probes);
    assert!(matches!(
        Probes::prepare_candidate(&budget, &mut storage),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(probes.candidate.is_none());
    assert!(storage.candidates.is_empty());
    assert!(Probed::settled(&probes));
}

#[test]
fn settlement_counts_only_retired_probe_tails() {
    let mut probes = Harness::default();
    let outer = probes.enter_candidate();
    let saved = Probed::save(&mut probes.inner);
    let meter = control();
    assert_eq!(
        Probed::settlement_work(&meter, &probes, &saved, true).unwrap(),
        9
    );
    probes.candidate.as_mut().unwrap().tainted_audit.push(0);
    probes.candidate.as_mut().unwrap().tainted_expr_tys.push(0);
    probes.observed_uses.push((0, 0));
    assert_eq!(
        Probed::settlement_work(&meter, &probes, &saved, true).unwrap(),
        14
    );
    assert_eq!(
        Probed::settlement_work(&meter, &probes, &saved, false).unwrap(),
        9
    );
    assert_eq!(probes.committed_work(false, &meter).unwrap(), 5);
    assert_eq!(probes.committed_work(true, &meter).unwrap(), 0);
    assert_eq!(probes.candidate.as_ref().unwrap().tainted_audit, [0]);
    assert_eq!(probes.observed_uses.as_slice(), [(0, 0)]);
    Probed::restore(&mut probes.inner, saved);
    assert!(probes.candidate.as_ref().unwrap().tainted_audit.is_empty());
    assert!(probes.observed_uses.is_empty());
    probes.restore_candidate(outer);
}

#[test]
fn selected_candidate_settlement_inspects_the_suspended_owner_before_mutation() {
    let mut probes = Harness::default();
    let outer = probes.enter_candidate();
    probes.candidate.as_mut().unwrap().tainted_audit.push(7);
    let saved = Probed::save(&mut probes.inner);
    let enclosing = probes.enter_candidate();
    probes
        .candidate
        .as_mut()
        .unwrap()
        .tainted_audit
        .extend([2, 3]);
    let meter = control();
    for rollback in [false, true] {
        assert_eq!(
            Probed::settlement_work_with_candidate(
                &meter,
                &probes,
                &saved,
                rollback,
                Some(&enclosing)
            )
            .unwrap(),
            16,
        );
    }
    let stopped = control();
    assert!(stopped.cancel_handle().cancel());
    assert!(matches!(
        Probed::settlement_work_with_candidate(&stopped, &probes, &saved, true, Some(&enclosing)),
        Err(CompilerError::Cancelled),
    ));
    assert_eq!(probes.candidate.as_ref().unwrap().tainted_audit, [2, 3]);
    assert_eq!(enclosing.0.as_ref().unwrap().tainted_audit, [7]);
    probes.restore_candidate(enclosing);
    Probed::restore(&mut probes.inner, saved);
    assert_eq!(probes.candidate.as_ref().unwrap().tainted_audit, [7]);
    probes.restore_candidate(outer);
}
