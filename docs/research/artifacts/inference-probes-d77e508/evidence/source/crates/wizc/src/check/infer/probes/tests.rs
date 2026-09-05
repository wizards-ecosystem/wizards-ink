use super::super::obligations::Requirement;
use super::*;

#[derive(Default)]
struct Fixture {
    world: World,
    unifier: Unifier,
    diagnostics: Vec<Diagnostic>,
    audit: Vec<(Span, Ty)>,
    holes: Vec<(ExprId, Ty)>,
    obligations: Obligations,
    expressions: Vec<(ExprId, Ty)>,
}

impl Fixture {
    fn inputs(&self) -> Inputs<'_> {
        Inputs {
            diagnostics: &self.diagnostics,
            audit: &self.audit,
            holes_found: &self.holes,
            obligations: &self.obligations,
            expr_tys: &self.expressions,
        }
    }

    fn finish(&mut self, probes: &mut Probes, context: ProbeContext) -> ProbeOutcome {
        probes.finish(
            context,
            Inputs {
                diagnostics: &self.diagnostics,
                audit: &self.audit,
                holes_found: &self.holes,
                obligations: &self.obligations,
                expr_tys: &self.expressions,
            },
            Context {
                world: &self.world,
                module: ModuleId(0),
                unifier: &mut self.unifier,
                bounds: &[],
                names: &[],
            },
        )
    }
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
    fixture.audit.push((span, fixture.unifier.fresh()));
    fixture.holes.push((ExprId(0), fixture.unifier.fresh()));
    fixture
        .obligations
        .push(Ty::Int, span, Requirement::Discarded);
    fixture.expressions.push((ExprId(0), Ty::Error));
    let mut probes = Probes::default();
    probes.enter_candidate();
    probes.observe_use(0, 0);
    let context = probes.begin(fixture.inputs(), vec![2, 1]);
    for (body, local) in [(1, 0), (0, 1), (1, 0), (0, 2), (2, 0)] {
        probes.observe_use(body, local);
    }
    fixture.expressions.push((ExprId(1), Ty::Int));
    fixture.audit.push((span, Ty::Int));
    fixture
        .obligations
        .push(Ty::unit(), span, Requirement::Discarded);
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
        let mut probes = Probes::default();
        probes.enter_candidate();
        let context = probes.begin(fixture.inputs(), Vec::new());
        let events = probes.potential_events();
        assert!(probes.potential());
        let span = Span::new(0, 1);
        fixture.expressions.push((ExprId(0), Ty::Error));
        fixture.audit.push((span, fixture.unifier.fresh()));
        probes.record(0, 0, events);
        let hole = fixture.unifier.fresh();
        fixture.holes.push((ExprId(1), hole.clone()));
        match failure {
            "none" => {}
            "expression" => fixture.expressions.push((ExprId(2), Ty::Error)),
            "audit" => fixture.audit.push((span, fixture.unifier.fresh())),
            "diagnostic" => {
                fixture
                    .diagnostics
                    .push(Diagnostic::error("independent", span, "sibling error"))
            }
            "format" => fixture.obligations.push(
                Ty::Fn(vec![], Box::new(Ty::Int)),
                span,
                Requirement::Interpolation(None),
            ),
            "discard" => fixture
                .obligations
                .push(Ty::Int, span, Requirement::Discarded),
            "hash" => fixture
                .obligations
                .push(Ty::Float, span, Requirement::MapKey),
            "bound" => fixture.obligations.push(
                Ty::Float,
                span,
                Requirement::Bound {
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
    let mut probes = Probes::default();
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
    let mut probes = Probes::default();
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
