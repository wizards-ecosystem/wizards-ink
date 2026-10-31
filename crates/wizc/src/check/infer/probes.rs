use std::collections::{HashMap, HashSet};

use crate::ast::ExprId;
use crate::check::traits::TraitSet;
use crate::check::transaction::retire::{Retirement, add};
use crate::check::transaction::{
    Append, Appended, ControlledSnapshot, Journal, JournalCheckpoint, JournalStorage, MapStorage,
    Snapshot,
};
use crate::check::types::{ModuleId, Ty, Unifier, UnifierStorage};
use crate::check::world::{BoundWitness, World};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, reserve_vec};
use crate::diagnostics::{Diagnostic, Severity};
use crate::span::Span;

use super::obligations::{self, Obligations, Phase};
use super::recovery::Recovered;

#[derive(Default, Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(super) struct Probes {
    candidate: Option<CandidateProbe>,
    recovered_inputs: Journal<HashMap<ExprId, bool>>,
    recovered_binding_uses: Journal<HashSet<Span>>,
    observed_uses: Append<(usize, usize)>,
}

impl Probes {
    pub(super) fn active(&self) -> bool {
        self.candidate.is_some()
    }

    pub(super) fn prepare_candidate(
        &self,
        budget: &dyn Budget,
        storage: &mut ProbeStorage,
    ) -> Result<PreparedCandidate, CompilerError> {
        budget.work(1)?;
        budget.nodes(2)?;
        let index = storage.candidates.len();
        let required = index
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        reserve_vec(
            budget,
            &mut storage.candidates,
            &mut storage.candidates_capacity,
            required,
        )?;
        storage.candidates.push(CandidateStorage::default());
        Ok(PreparedCandidate(CandidateProbe {
            storage: index,
            ..CandidateProbe::default()
        }))
    }

    pub(super) fn enter_candidate(&mut self, prepared: PreparedCandidate) -> SuspendedCandidate {
        SuspendedCandidate(self.candidate.replace(prepared.0))
    }

    pub(super) fn restore_candidate(&mut self, candidate: SuspendedCandidate) {
        self.candidate = candidate.0;
    }

    pub(super) fn committed(&mut self, nested: bool) {
        if !nested {
            self.observed_uses = Append::default();
        }
    }

    pub(super) fn committed_work(
        &self,
        nested: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        budget.poll()?;
        if nested {
            return Ok(0);
        }
        budget.work(1)?;
        add(
            budget,
            1,
            Retirement::retirement_work_in(&*self.observed_uses, budget)?,
        )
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

    pub(super) fn missing(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        budget.work(1)?;
        if let Some(probe) = &mut self.candidate {
            probe.missing = true;
        }
        Ok(())
    }

    pub(super) fn potential(&mut self, budget: &dyn Budget) -> Result<bool, CompilerError> {
        budget.work(1)?;
        if let Some(probe) = &mut self.candidate {
            let next = probe
                .potential_events
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            probe.potential = true;
            probe.potential_events = next;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(super) fn record(
        &mut self,
        audit: usize,
        expr_ty: usize,
        previous_events: u32,
        budget: &dyn Budget,
        storage: &mut ProbeStorage,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        if let Some(probe) = &mut self.candidate
            && probe.potential_events > previous_events
        {
            let capacities = &mut storage.candidates[probe.storage];
            budget.nodes(2)?;
            let required = probe
                .tainted_audit
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(
                budget,
                &mut probe.tainted_audit,
                &mut capacities.audit,
                required,
            )?;
            let required = probe
                .tainted_expr_tys
                .len()
                .checked_add(1)
                .ok_or_else(|| budget.overflow_error())?;
            reserve_vec(
                budget,
                &mut probe.tainted_expr_tys,
                &mut capacities.expressions,
                required,
            )?;
            probe.tainted_audit.push(audit);
            probe.tainted_expr_tys.push(expr_ty);
        }
        Ok(())
    }

    pub(super) fn observe_use(
        &mut self,
        body: usize,
        local: usize,
        budget: &dyn Budget,
        storage: &mut ProbeStorage,
    ) -> Result<(), CompilerError> {
        self.observed_uses
            .prepare_push_in(budget, &mut storage.observed)?
            .producer()?
            .publish(|| (body, local))?;
        Ok(())
    }

    pub(super) fn recovered_use(
        &self,
        declaration: Span,
        budget: &dyn Budget,
    ) -> Result<bool, CompilerError> {
        budget.lookup(0)?;
        Ok(self.recovered_binding_uses.contains(&declaration))
    }

    pub(super) fn recovered_input(
        &self,
        expr: ExprId,
        budget: &dyn Budget,
    ) -> Result<Option<bool>, CompilerError> {
        budget.lookup(0)?;
        Ok(self.recovered_inputs.get(&expr).copied())
    }

    pub(super) fn recover(
        &mut self,
        report: Recovered,
        budget: &dyn Budget,
        storage: &mut ProbeStorage,
    ) -> Result<(), CompilerError> {
        for (expr, missing) in report.inputs {
            budget.work(1)?;
            self.recovered_inputs.insert_in(
                |inputs| inputs,
                expr,
                missing,
                budget,
                &mut storage.input_journal,
                &storage.inputs,
            )?;
        }
        for declaration in report.uses {
            budget.work(1)?;
            self.recovered_binding_uses.include_in(
                |uses| uses,
                declaration,
                budget,
                &mut storage.use_journal,
                &mut storage.uses,
            )?;
        }
        Ok(())
    }

    pub(super) fn begin(
        &self,
        inputs: Inputs<'_>,
        locals: Vec<usize>,
        budget: &dyn Budget,
    ) -> Result<ProbeContext, CompilerError> {
        budget.work(1)?;
        budget.nodes(2)?;
        Ok(ProbeContext {
            start: ProbeStart {
                diagnostics: inputs.diagnostics.len(),
                audit: inputs.audit.len(),
                holes_found: inputs.holes_found.len(),
                hole_roots: inputs.hole_roots.len(),
                obligations: inputs.obligations.len(),
                expr_tys: inputs.expr_tys.len(),
            },
            uses_start: self.observed_uses.len(),
            locals,
        })
    }

    pub(super) fn finish(
        &mut self,
        context: ProbeContext,
        inputs: Inputs<'_>,
        mut checking: Context<'_>,
    ) -> Result<ProbeOutcome, CompilerError> {
        let ProbeContext {
            start,
            uses_start,
            locals,
        } = context;
        checking.budget.work(1)?;
        let probe = self.candidate.as_ref().expect("an open candidate probe");
        let viability = if probe.missing {
            ProbeViability::Invalid
        } else if probe.is_viable(start, inputs, &mut checking)? {
            if probe.potential {
                ProbeViability::Potential
            } else {
                ProbeViability::Viable
            }
        } else {
            ProbeViability::Invalid
        };
        let mut used = Vec::new();
        let mut capacity = 0;
        for &(body, local) in &self.observed_uses[uses_start..] {
            checking.budget.work(1)?;
            if locals.get(body).is_some_and(|length| local < *length) {
                checking.budget.nodes(1)?;
                let required = used
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| checking.budget.overflow_error())?;
                reserve_vec(checking.budget, &mut used, &mut capacity, required)?;
                used.push((body, local));
            }
        }
        checking.budget.sort(used.len() as u64, 0)?;
        used.sort_unstable();
        checking.budget.work(used.len() as u64)?;
        used.dedup();
        checking.budget.nodes(1)?;
        let missing = probe.missing;
        checking.budget.work(1)?;
        let retirement = add(
            checking.budget,
            1,
            locals.retirement_work_in(checking.budget)?,
        )?;
        let retirement = add(
            checking.budget,
            retirement,
            self.candidate.retirement_work_in(checking.budget)?,
        )?;
        checking.budget.work(retirement)?;
        self.candidate.take();
        Ok(ProbeOutcome {
            viability,
            missing,
            used,
        })
    }

    #[cfg(test)]
    pub(super) fn test_candidate(&self) -> Option<&CandidateProbe> {
        self.candidate.as_ref()
    }

    #[cfg(test)]
    pub(super) fn test_candidate_mut(&mut self) -> &mut Option<CandidateProbe> {
        &mut self.candidate
    }
}

pub(super) struct ProbeStorage {
    candidates: Vec<CandidateStorage>,
    candidates_capacity: u64,
    observed: u64,
    inputs: MapStorage,
    uses: u64,
    input_journal: JournalStorage,
    use_journal: JournalStorage,
}

impl ProbeStorage {
    pub(super) fn new(probes: &Probes) -> Self {
        assert!(
            probes.candidate.is_none() && probes.observed_uses.is_empty(),
            "a probe context opened inside a running candidate"
        );
        assert!(
            probes.recovered_inputs.is_empty() && probes.recovered_binding_uses.is_empty(),
            "a probe context opened over unconsumed recovery"
        );
        Self {
            candidates: Vec::new(),
            candidates_capacity: 0,
            observed: 0,
            inputs: MapStorage::default(),
            uses: 0,
            input_journal: JournalStorage::new(&probes.recovered_inputs),
            use_journal: JournalStorage::new(&probes.recovered_binding_uses),
        }
    }
}

#[derive(Default)]
struct CandidateStorage {
    audit: u64,
    expressions: u64,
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
    hole_roots: usize,
    obligations: usize,
    expr_tys: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ProbeViability {
    Invalid,
    Viable,
    Potential,
}

#[derive(PartialEq, Eq, Debug)]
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

#[derive(Clone, Default, Debug)]
pub(super) struct CandidateProbe {
    storage: usize,
    pub(super) potential: bool,
    pub(super) potential_events: u32,
    pub(super) missing: bool,
    pub(super) tainted_audit: Vec<usize>,
    pub(super) tainted_expr_tys: Vec<usize>,
}

impl CandidateProbe {
    fn checkpoint(&self) -> CandidateCheckpoint {
        let Self {
            storage: _,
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
        assert!(
            self.tainted_audit.len() >= saved.tainted_audit,
            "a restored audit taint longer than the current one"
        );
        assert!(
            self.tainted_expr_tys.len() >= saved.tainted_expr_tys,
            "a restored expression taint longer than the current one"
        );
        self.tainted_audit.truncate(saved.tainted_audit);
        self.tainted_expr_tys.truncate(saved.tainted_expr_tys);
    }
}

impl CandidateProbe {
    fn is_viable(
        &self,
        start: ProbeStart,
        inputs: Inputs<'_>,
        checking: &mut Context<'_>,
    ) -> Result<bool, CompilerError> {
        for (offset, (_, ty)) in inputs.expr_tys[start.expr_tys..].iter().enumerate() {
            checking.budget.work(1)?;
            if matches!(checking.unifier.shallow_in(ty, checking.budget)?, Ty::Error)
                && !tainted(
                    &self.tainted_expr_tys,
                    start.expr_tys + offset,
                    checking.budget,
                )?
            {
                return Ok(false);
            }
        }
        let roots = &inputs.hole_roots[start.hole_roots..];
        for ty in inputs.holes_found[start.holes_found..]
            .iter()
            .map(|(_, ty)| ty)
            .chain(roots)
        {
            checking.budget.work(1)?;
            checking
                .unifier
                .mark_in(ty, checking.budget, checking.unifier_storage)?;
        }
        if !inputs.obligations.accepts(
            checking.obligations(),
            start.obligations,
            Phase::Interpolation,
        )? {
            return Ok(false);
        }
        for diagnostic in &inputs.diagnostics[start.diagnostics..] {
            checking.budget.work(1)?;
            if diagnostic.severity == Severity::Error {
                return Ok(false);
            }
        }
        for (offset, (_, ty)) in inputs.audit[start.audit..].iter().enumerate() {
            checking.budget.work(1)?;
            if !checking.unifier.is_resolved_in(ty, checking.budget)?
                && !tainted(&self.tainted_audit, start.audit + offset, checking.budget)?
            {
                return Ok(false);
            }
        }
        for phase in [Phase::Discarded, Phase::HashMembership, Phase::Bounds] {
            checking.budget.work(1)?;
            if !inputs
                .obligations
                .accepts(checking.obligations(), start.obligations, phase)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl PartialEq for CandidateProbe {
    fn eq(&self, other: &Self) -> bool {
        self.potential == other.potential
            && self.potential_events == other.potential_events
            && self.missing == other.missing
            && self.tainted_audit == other.tainted_audit
            && self.tainted_expr_tys == other.tainted_expr_tys
    }
}

impl Retirement for CandidateProbe {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let work = add(budget, 1, self.tainted_audit.retirement_work_in(budget)?)?;
        add(
            budget,
            work,
            self.tainted_expr_tys.retirement_work_in(budget)?,
        )
    }
}

#[derive(PartialEq, Eq, Debug)]
struct CandidateCheckpoint {
    potential: bool,
    potential_events: u32,
    missing: bool,
    tainted_audit: usize,
    tainted_expr_tys: usize,
}

impl Retirement for CandidateCheckpoint {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}

pub(super) struct ProbeCheckpoint {
    candidate: Option<CandidateCheckpoint>,
    recovered_inputs: JournalCheckpoint,
    recovered_binding_uses: JournalCheckpoint,
    observed_uses: usize,
}

pub(super) struct Probed;

impl Probed {
    pub(super) fn settlement_work_with_candidate(
        value: &Probes,
        saved: &ProbeCheckpoint,
        rollback: bool,
        budget: &dyn Budget,
        enclosing: Option<&SuspendedCandidate>,
    ) -> Result<u64, CompilerError> {
        budget.work(1)?;
        let mut work = add(budget, 1, saved.candidate.retirement_work_in(budget)?)?;
        let effective = match enclosing {
            Some(enclosing) => {
                budget.work(1)?;
                work = add(budget, work, 1)?;
                work = add(budget, work, value.candidate.retirement_work_in(budget)?)?;
                &enclosing.0
            }
            None => &value.candidate,
        };
        if rollback {
            if let Some(saved) = &saved.candidate {
                let candidate = effective.as_ref().expect("the enclosing candidate probe");
                for value in &candidate.tainted_audit[saved.tainted_audit..] {
                    work = add(budget, work, value.retirement_work_in(budget)?)?;
                }
                for value in &candidate.tainted_expr_tys[saved.tainted_expr_tys..] {
                    work = add(budget, work, value.retirement_work_in(budget)?)?;
                }
            } else {
                work = add(budget, work, effective.retirement_work_in(budget)?)?;
            }
        }
        work = add(
            budget,
            work,
            value
                .recovered_inputs
                .settlement_work(&saved.recovered_inputs, rollback, budget)?,
        )?;
        work = add(
            budget,
            work,
            value.recovered_binding_uses.settlement_work(
                &saved.recovered_binding_uses,
                rollback,
                budget,
            )?,
        )?;
        add(
            budget,
            work,
            Appended::settlement_work(
                &value.observed_uses,
                &saved.observed_uses,
                rollback,
                budget,
            )?,
        )
    }
}

impl Snapshot<Probes> for Probed {
    type Prepared = ProbeCheckpoint;
    type Saved = ProbeCheckpoint;

    fn prepare(value: &Probes) -> Self::Prepared {
        ProbeCheckpoint {
            candidate: value.candidate.as_ref().map(CandidateProbe::checkpoint),
            recovered_inputs: value.recovered_inputs.prepare(),
            recovered_binding_uses: value.recovered_binding_uses.prepare(),
            observed_uses: Appended::prepare(&value.observed_uses),
        }
    }

    fn open(value: &mut Probes, prepared: Self::Prepared) -> Self::Saved {
        assert_eq!(
            value.candidate.as_ref().map(CandidateProbe::checkpoint),
            prepared.candidate,
            "changed prepared candidate checkpoint"
        );
        ProbeCheckpoint {
            candidate: prepared.candidate,
            recovered_inputs: value.recovered_inputs.open(prepared.recovered_inputs),
            recovered_binding_uses: value
                .recovered_binding_uses
                .open(prepared.recovered_binding_uses),
            observed_uses: Appended::open(&mut value.observed_uses, prepared.observed_uses),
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

impl ControlledSnapshot<Probes> for Probed {
    fn prepare_in(value: &Probes, budget: &dyn Budget) -> Result<Self::Prepared, CompilerError> {
        crate::check::transaction::copy::record(budget)?;
        let candidate = if let Some(candidate) = &value.candidate {
            crate::check::transaction::copy::record(budget)?;
            Some(candidate.checkpoint())
        } else {
            None
        };
        Ok(ProbeCheckpoint {
            candidate,
            recovered_inputs: value.recovered_inputs.prepare_in(budget)?,
            recovered_binding_uses: value.recovered_binding_uses.prepare_in(budget)?,
            observed_uses: Appended::prepare_in(&value.observed_uses, budget)?,
        })
    }

    fn settlement_work(
        value: &Probes,
        saved: &ProbeCheckpoint,
        rollback: bool,
        budget: &dyn Budget,
    ) -> Result<u64, CompilerError> {
        Self::settlement_work_with_candidate(value, saved, rollback, budget, None)
    }
}

pub(super) struct SuspendedCandidate(Option<CandidateProbe>);

pub(super) struct PreparedCandidate(CandidateProbe);

pub(super) struct Inputs<'diagnostics> {
    pub(super) diagnostics: &'diagnostics [Diagnostic],
    pub(super) audit: &'diagnostics [(Span, Ty)],
    pub(super) holes_found: &'diagnostics [(ExprId, Ty)],
    pub(super) hole_roots: &'diagnostics [Ty],
    pub(super) obligations: &'diagnostics Obligations,
    pub(super) expr_tys: &'diagnostics [(ExprId, Ty)],
}

pub(super) struct Context<'lookups> {
    pub(super) lookups: Option<&'lookups crate::check::definitions::LookupRecorder>,
    pub(super) budget: &'lookups dyn Budget,
    pub(super) unifier_storage: &'lookups UnifierStorage,
    pub(super) world: &'lookups World,
    pub(super) module: ModuleId,
    pub(super) unifier: &'lookups mut Unifier,
    pub(super) bounds: &'lookups [TraitSet],
    pub(super) witnesses: &'lookups [BoundWitness],
    pub(super) names: &'lookups [String],
}

impl Context<'_> {
    fn obligations(&self) -> obligations::Context<'_> {
        obligations::Context {
            lookups: self.lookups,
            budget: self.budget,
            world: self.world,
            module: self.module,
            unifier: self.unifier,
            bounds: self.bounds,
            witnesses: self.witnesses,
            names: self.names,
        }
    }
}

fn tainted(values: &[usize], wanted: usize, budget: &dyn Budget) -> Result<bool, CompilerError> {
    let mut low = 0;
    let mut high = values.len();
    while low < high {
        budget.work(1)?;
        let middle = low + (high - low) / 2;
        match values[middle].cmp(&wanted) {
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
            std::cmp::Ordering::Equal => return Ok(true),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
