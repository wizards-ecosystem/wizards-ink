use crate::check::transaction::retire;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{
    Context, DCtor, DPat, FiniteDomain, PatternSeqId, Render, Segment, TypeRef, TypeSeqId,
    UsefulResult, WitnessId, Workspace,
};

pub(super) struct UsefulSearch<'search, 'world> {
    pub(super) context: &'search Context<'world>,
    pub(super) workspace: &'search mut Workspace<'world>,
    pub(super) budget: &'search dyn Budget,
}

impl<'world> UsefulSearch<'_, 'world> {
    pub(super) fn run_task(
        &mut self,
        task: &UsefulTask<'world>,
        result: &mut UsefulResult,
    ) -> Result<(), CompilerError> {
        match *task {
            UsefulTask::Eval {
                rows,
                patterns,
                types,
            } => self.eval(rows, patterns, types, result),
            UsefulTask::Prefix(render) => {
                if let Some(tail) = *result {
                    let witness =
                        self.workspace
                            .prefix_witness(self.context, self.budget, render, tail)?;
                    *result = Some(witness);
                }
                Ok(())
            }
            UsefulTask::Missing { ty, ctor, arity } => {
                if let Some(tail) = *result {
                    *result = Some(self.missing_witness(ty, ctor, arity, tail)?);
                }
                Ok(())
            }
            UsefulTask::Wrap { ty, ctor, arity } => {
                if let Some(fields) = *result {
                    let witness = self.workspace.wrap_witness(
                        self.context,
                        self.budget,
                        ty,
                        ctor,
                        arity,
                        fields,
                    )?;
                    *result = Some(witness);
                }
                Ok(())
            }
            UsefulTask::TryOr {
                rows,
                patterns,
                types,
                alternatives,
                next,
            } => {
                if result.is_some() || next == alternatives.len {
                    return Ok(());
                }
                self.try_alternative(rows, patterns, types, alternatives, next)
            }
            UsefulTask::TryFinite {
                rows,
                tail_patterns,
                tail_types,
                ty,
                domain,
                next,
            } => {
                if result.is_some() || next == domain.len() {
                    return Ok(());
                }
                self.try_constructor(rows, tail_patterns, tail_types, ty, domain, next)
            }
            UsefulTask::TryRanges {
                rows,
                tail_patterns,
                tail_types,
                atoms,
                next,
            } => {
                if result.is_some() || next == atoms.len {
                    return Ok(());
                }
                self.try_range(rows, tail_patterns, tail_types, atoms, next)
            }
        }
    }

    fn eval(
        &mut self,
        rows: Segment,
        patterns: PatternSeqId,
        types: TypeSeqId,
        result: &mut UsefulResult,
    ) -> Result<(), CompilerError> {
        let (context, budget) = (self.context, self.budget);
        let workspace = &mut *self.workspace;
        *result = None;
        let Some(pattern_head) = workspace.pattern_seq(patterns).copied() else {
            if rows.len == 0 {
                budget.work(1)?;
                budget.poll()?;
                *result = Some(None);
            }
            return Ok(());
        };
        let type_head = workspace
            .type_seq(types)
            .copied()
            .expect("a type for every pattern column");
        let rows = context.expand_heads(workspace, rows, budget)?;
        match *workspace.pattern(pattern_head.head) {
            DPat::Or(alternatives) => workspace.push_task(budget, || UsefulTask::TryOr {
                rows,
                patterns,
                types,
                alternatives,
                next: 0,
            }),
            DPat::Ctor(DCtor::Range(lo, hi), _) => {
                let ranges = context.head_ranges(workspace, rows, budget)?;
                let atoms = context.atoms(workspace, ranges, (lo, hi), budget)?;
                workspace.push_task(budget, || UsefulTask::TryRanges {
                    rows,
                    tail_patterns: pattern_head.tail,
                    tail_types: type_head.tail,
                    atoms,
                    next: 0,
                })
            }
            DPat::Ctor(ctor, args) => {
                let sub = context.sub_types(workspace, type_head.head, ctor, budget)?;
                let spec = context.specialize_matrix(workspace, rows, ctor, sub.len, budget)?;
                let patterns =
                    workspace.prepend_pattern_segment(budget, args, pattern_head.tail, sub.len)?;
                let types = workspace.prepend_stored_types(budget, sub, type_head.tail)?;
                workspace.push_task(budget, || UsefulTask::Wrap {
                    ty: type_head.head,
                    ctor,
                    arity: sub.len,
                })?;
                workspace.push_task(budget, || UsefulTask::Eval {
                    rows: spec,
                    patterns,
                    types,
                })
            }
            DPat::Wild => context.run_wild(workspace, rows, pattern_head, type_head, budget),
        }
    }

    fn missing_witness(
        &mut self,
        ty: TypeRef<'world>,
        ctor: DCtor<'world>,
        arity: usize,
        tail: WitnessId,
    ) -> Result<WitnessId, CompilerError> {
        let mut fields = tail;
        for _ in 0..arity {
            self.budget.work(1)?;
            fields = self.workspace.prefix_witness(
                self.context,
                self.budget,
                Render::Static("_"),
                fields,
            )?;
        }
        self.workspace
            .wrap_witness(self.context, self.budget, ty, ctor, arity, fields)
    }

    fn try_alternative(
        &mut self,
        rows: Segment,
        patterns: PatternSeqId,
        types: TypeSeqId,
        alternatives: Segment,
        next: usize,
    ) -> Result<(), CompilerError> {
        let budget = self.budget;
        let alternative = self.workspace.pattern_edge(alternatives, next);
        self.workspace.push_task(budget, || UsefulTask::TryOr {
            rows,
            patterns,
            types,
            alternatives,
            next: next + 1,
        })?;
        let tail = self
            .workspace
            .pattern_seq(patterns)
            .expect("an or-pattern head")
            .tail;
        let patterns = self.workspace.prepend_pattern(budget, alternative, tail)?;
        self.workspace.push_task(budget, || UsefulTask::Eval {
            rows,
            patterns,
            types,
        })
    }

    fn try_constructor(
        &mut self,
        rows: Segment,
        tail_patterns: PatternSeqId,
        tail_types: TypeSeqId,
        ty: TypeRef<'world>,
        domain: FiniteDomain,
        next: usize,
    ) -> Result<(), CompilerError> {
        let (context, budget) = (self.context, self.budget);
        let workspace = &mut *self.workspace;
        let ctor = domain.ctor(next, budget)?;
        let sub = context.sub_types(workspace, ty, ctor, budget)?;
        let spec = context.specialize_matrix(workspace, rows, ctor, sub.len, budget)?;
        workspace.push_task(budget, || UsefulTask::TryFinite {
            rows,
            tail_patterns,
            tail_types,
            ty,
            domain,
            next: next + 1,
        })?;
        workspace.push_task(budget, || UsefulTask::Wrap {
            ty,
            ctor,
            arity: sub.len,
        })?;
        let patterns = workspace.prepend_wild_patterns(budget, sub.len, tail_patterns)?;
        let types = workspace.prepend_stored_types(budget, sub, tail_types)?;
        workspace.push_task(budget, || UsefulTask::Eval {
            rows: spec,
            patterns,
            types,
        })
    }

    fn try_range(
        &mut self,
        rows: Segment,
        tail_patterns: PatternSeqId,
        tail_types: TypeSeqId,
        atoms: Segment,
        next: usize,
    ) -> Result<(), CompilerError> {
        let (context, budget) = (self.context, self.budget);
        let workspace = &mut *self.workspace;
        let atom = workspace.range_values.values[atoms.start + next];
        let ctor = DCtor::Range(atom.0, atom.1);
        let spec = context.specialize_matrix(workspace, rows, ctor, 0, budget)?;
        workspace.push_task(budget, || UsefulTask::TryRanges {
            rows,
            tail_patterns,
            tail_types,
            atoms,
            next: next + 1,
        })?;
        workspace.push_task(budget, || UsefulTask::Prefix(Render::Int(atom.0)))?;
        workspace.push_task(budget, || UsefulTask::Eval {
            rows: spec,
            patterns: tail_patterns,
            types: tail_types,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum UsefulTask<'render> {
    Eval {
        rows: Segment,
        patterns: PatternSeqId,
        types: TypeSeqId,
    },
    Prefix(Render<'render>),
    Missing {
        ty: TypeRef<'render>,
        ctor: DCtor<'render>,
        arity: usize,
    },
    Wrap {
        ty: TypeRef<'render>,
        ctor: DCtor<'render>,
        arity: usize,
    },
    TryOr {
        rows: Segment,
        patterns: PatternSeqId,
        types: TypeSeqId,
        alternatives: Segment,
        next: usize,
    },
    TryFinite {
        rows: Segment,
        tail_patterns: PatternSeqId,
        tail_types: TypeSeqId,
        ty: TypeRef<'render>,
        domain: FiniteDomain,
        next: usize,
    },
    TryRanges {
        rows: Segment,
        tail_patterns: PatternSeqId,
        tail_types: TypeSeqId,
        atoms: Segment,
        next: usize,
    },
}

impl retire::Retirement for UsefulTask<'_> {
    fn retirement_work_in(&self, budget: &dyn Budget) -> Result<u64, CompilerError> {
        budget.work(1)?;
        Ok(1)
    }
}
