use std::collections::{BTreeSet, HashMap, HashSet};

use super::obligations::{self, Obligations, Phase};
use super::recovery::Recovered;
use crate::ast::ExprId;
use crate::check::traits::Trait;
use crate::check::transaction::{Append, Appended, Journal, JournalCheckpoint, Snapshot};
use crate::check::types::{ModuleId, Ty, Unifier};
use crate::check::world::World;
use crate::diagnostics::{Diagnostic, Severity};
use crate::span::Span;

#[cfg(test)]
mod tests;

#[derive(Default, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(super) struct Probes {
    candidate: Option<CandidateProbe>,
    recovered_inputs: Journal<HashMap<ExprId, bool>>,
    recovered_binding_uses: Journal<HashSet<Span>>,
    observed_uses: Append<(usize, usize)>,
}

pub(super) struct ProbeContext {
    start: ProbeStart,
    uses_start: usize,
    locals: Vec<usize>,
}

#[derive(Clone, Copy)]
struct ProbeStart {
    diagnostics: usize,
    audit: usize,
    holes_found: usize,
    obligations: usize,
    expr_tys: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProbeViability {
    Invalid,
    Viable,
    Potential,
}

#[derive(Debug, PartialEq)]
pub(super) struct ProbeOutcome {
    pub(super) viability: ProbeViability,
    pub(super) missing: bool,
    pub(super) used: Vec<(usize, usize)>,
}

impl ProbeOutcome {
    pub(super) fn is_possible(&self) -> bool {
        self.viability != ProbeViability::Invalid
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
pub(super) struct CandidateProbe {
    pub(super) potential: bool,
    pub(super) potential_events: u32,
    pub(super) missing: bool,
    pub(super) tainted_audit: Vec<usize>,
    pub(super) tainted_expr_tys: Vec<usize>,
}

struct CandidateCheckpoint {
    potential: bool,
    potential_events: u32,
    missing: bool,
    tainted_audit: usize,
    tainted_expr_tys: usize,
}

impl CandidateProbe {
    fn checkpoint(&self) -> CandidateCheckpoint {
        let Self {
            potential,
            potential_events,
            missing,
            tainted_audit,
            tainted_expr_tys,
        } = self;
        CandidateCheckpoint {
            potential: *potential,
            potential_events: *potential_events,
            missing: *missing,
            tainted_audit: tainted_audit.len(),
            tainted_expr_tys: tainted_expr_tys.len(),
        }
    }

    fn restore(&mut self, saved: CandidateCheckpoint) {
        self.potential = saved.potential;
        self.potential_events = saved.potential_events;
        self.missing = saved.missing;
        assert!(self.tainted_audit.len() >= saved.tainted_audit);
        assert!(self.tainted_expr_tys.len() >= saved.tainted_expr_tys);
        self.tainted_audit.truncate(saved.tainted_audit);
        self.tainted_expr_tys.truncate(saved.tainted_expr_tys);
    }
}

pub(super) struct ProbeCheckpoint {
    candidate: Option<CandidateCheckpoint>,
    recovered_inputs: JournalCheckpoint,
    recovered_binding_uses: JournalCheckpoint,
    observed_uses: usize,
}

pub(super) struct Probed;

impl Snapshot<Probes> for Probed {
    type Saved = ProbeCheckpoint;

    fn save(value: &mut Probes) -> Self::Saved {
        let Probes {
            candidate,
            recovered_inputs,
            recovered_binding_uses,
            observed_uses,
        } = value;
        ProbeCheckpoint {
            candidate: candidate.as_ref().map(CandidateProbe::checkpoint),
            recovered_inputs: recovered_inputs.save(),
            recovered_binding_uses: recovered_binding_uses.save(),
            observed_uses: Appended::save(observed_uses),
        }
    }

    fn restore(value: &mut Probes, saved: Self::Saved) {
        let Probes {
            candidate,
            recovered_inputs,
            recovered_binding_uses,
            observed_uses,
        } = value;
        if let Some(saved) = saved.candidate {
            candidate
                .as_mut()
                .expect("the enclosing candidate probe")
                .restore(saved);
        } else {
            *candidate = None;
        }
        recovered_inputs.restore(saved.recovered_inputs);
        recovered_binding_uses.restore(saved.recovered_binding_uses);
        Appended::restore(observed_uses, saved.observed_uses);
    }

    fn commit(value: &mut Probes, saved: Self::Saved) {
        value.recovered_inputs.commit(saved.recovered_inputs);
        value
            .recovered_binding_uses
            .commit(saved.recovered_binding_uses);
    }

    fn settled(value: &Probes) -> bool {
        value.recovered_inputs.settled() && value.recovered_binding_uses.settled()
    }
}

pub(super) struct SuspendedCandidate(Option<CandidateProbe>);

pub(super) struct Inputs<'a> {
    pub(super) diagnostics: &'a [Diagnostic],
    pub(super) audit: &'a [(Span, Ty)],
    pub(super) holes_found: &'a [(ExprId, Ty)],
    pub(super) obligations: &'a Obligations,
    pub(super) expr_tys: &'a [(ExprId, Ty)],
}

pub(super) struct Context<'a> {
    pub(super) world: &'a World,
    pub(super) module: ModuleId,
    pub(super) unifier: &'a mut Unifier,
    pub(super) bounds: &'a [BTreeSet<Trait>],
    pub(super) names: &'a [String],
}

impl Context<'_> {
    fn obligations(&self) -> obligations::Context<'_> {
        obligations::Context {
            world: self.world,
            module: self.module,
            unifier: self.unifier,
            bounds: self.bounds,
            names: self.names,
        }
    }
}

impl Probes {
    pub(super) fn active(&self) -> bool {
        self.candidate.is_some()
    }

    pub(super) fn enter_candidate(&mut self) -> SuspendedCandidate {
        SuspendedCandidate(self.candidate.replace(CandidateProbe::default()))
    }

    pub(super) fn restore_candidate(&mut self, candidate: SuspendedCandidate) {
        self.candidate = candidate.0;
    }

    pub(super) fn committed(&mut self, nested: bool) {
        if !nested {
            self.observed_uses = Append::default();
        }
    }

    pub(super) fn assert_finished(&self) {
        assert!(
            self.observed_uses.is_empty(),
            "unowned inference use history"
        );
        assert!(self.candidate.is_none(), "a candidate probe was left open");
    }

    pub(super) fn potential_events(&self) -> u32 {
        self.candidate
            .as_ref()
            .map_or(0, |probe| probe.potential_events)
    }

    pub(super) fn missing(&mut self) {
        if let Some(probe) = &mut self.candidate {
            probe.missing = true;
        }
    }

    pub(super) fn potential(&mut self) -> bool {
        if let Some(probe) = &mut self.candidate {
            probe.potential = true;
            probe.potential_events += 1;
            true
        } else {
            false
        }
    }

    pub(super) fn record(&mut self, audit: usize, expr_ty: usize, previous_events: u32) {
        if let Some(probe) = &mut self.candidate
            && probe.potential_events > previous_events
        {
            probe.tainted_audit.push(audit);
            probe.tainted_expr_tys.push(expr_ty);
        }
    }

    pub(super) fn observe_use(&mut self, body: usize, local: usize) {
        self.observed_uses.push((body, local));
    }

    pub(super) fn recovered_use(&self, declaration: Span) -> bool {
        self.recovered_binding_uses.contains(&declaration)
    }

    pub(super) fn recovered_input(&self, expr: ExprId) -> Option<bool> {
        self.recovered_inputs.get(&expr).copied()
    }

    pub(super) fn recover(&mut self, report: Recovered) {
        for (expr, missing) in report.inputs {
            self.recovered_inputs.insert(|inputs| inputs, expr, missing);
        }
        for declaration in report.uses {
            self.recovered_binding_uses
                .include(|uses| uses, declaration);
        }
    }

    pub(super) fn begin(&self, inputs: Inputs<'_>, locals: Vec<usize>) -> ProbeContext {
        ProbeContext {
            start: ProbeStart {
                diagnostics: inputs.diagnostics.len(),
                audit: inputs.audit.len(),
                holes_found: inputs.holes_found.len(),
                obligations: inputs.obligations.len(),
                expr_tys: inputs.expr_tys.len(),
            },
            uses_start: self.observed_uses.len(),
            locals,
        }
    }

    pub(super) fn finish(
        &mut self,
        context: ProbeContext,
        inputs: Inputs<'_>,
        mut checking: Context<'_>,
    ) -> ProbeOutcome {
        let ProbeContext {
            start,
            uses_start,
            locals,
        } = context;
        let probe = self.candidate.take().expect("an open candidate probe");
        let viability = if probe.missing {
            ProbeViability::Invalid
        } else if probe.is_viable(start, inputs, &mut checking) {
            if probe.potential {
                ProbeViability::Potential
            } else {
                ProbeViability::Viable
            }
        } else {
            ProbeViability::Invalid
        };
        let mut used: Vec<_> = self.observed_uses[uses_start..]
            .iter()
            .copied()
            .filter(|&(body, local)| locals.get(body).is_some_and(|length| local < *length))
            .collect();
        used.sort_unstable();
        used.dedup();
        ProbeOutcome {
            viability,
            missing: probe.missing,
            used,
        }
    }

    #[cfg(test)]
    pub(super) fn test_candidate(&self) -> &Option<CandidateProbe> {
        &self.candidate
    }

    #[cfg(test)]
    pub(super) fn test_candidate_mut(&mut self) -> &mut Option<CandidateProbe> {
        &mut self.candidate
    }
}

impl CandidateProbe {
    fn is_viable(&self, start: ProbeStart, inputs: Inputs<'_>, checking: &mut Context<'_>) -> bool {
        if inputs.expr_tys[start.expr_tys..]
            .iter()
            .enumerate()
            .any(|(offset, (_, ty))| {
                matches!(checking.unifier.shallow(ty), Ty::Error)
                    && self
                        .tainted_expr_tys
                        .binary_search(&(start.expr_tys + offset))
                        .is_err()
            })
        {
            return false;
        }
        let found_holes: Vec<Ty> = inputs.holes_found[start.holes_found..]
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect();
        for ty in &found_holes {
            checking.unifier.mark(ty);
        }
        if !inputs.obligations.accepts(
            checking.obligations(),
            start.obligations,
            Phase::Interpolation,
        ) {
            return false;
        }
        if inputs.diagnostics[start.diagnostics..]
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            return false;
        }
        if inputs.audit[start.audit..]
            .iter()
            .enumerate()
            .any(|(offset, (_, ty))| {
                !checking.unifier.is_resolved(ty)
                    && self
                        .tainted_audit
                        .binary_search(&(start.audit + offset))
                        .is_err()
            })
        {
            return false;
        }
        [Phase::Discarded, Phase::HashMembership, Phase::Bounds]
            .into_iter()
            .all(|phase| {
                inputs
                    .obligations
                    .accepts(checking.obligations(), start.obligations, phase)
            })
    }
}
