use crate::check::transaction::retire;
use crate::check::types::Ty;
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::Budget;

use super::{
    ColumnType, Constructor, Context, FiniteDomain, Pattern, PatternSeqId, Render, Segment,
    TypeSeqId, Usefulness, WitnessId, Workspace,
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
        usefulness: &mut Usefulness,
    ) -> Result<(), CompilerError> {
        match *task {
            UsefulTask::Eval {
                rows,
                patterns,
                types,
            } => self.eval(rows, patterns, types, usefulness),
            UsefulTask::Prefix(render) => {
                if let Usefulness::Useful(tail) = *usefulness {
                    let witness =
                        self.workspace
                            .prefix_witness(self.context, self.budget, render, tail)?;
                    *usefulness = Usefulness::Useful(witness);
                }
                Ok(())
            }
            UsefulTask::Missing { ty, ctor, arity } => {
                if let Usefulness::Useful(tail) = *usefulness {
                    *usefulness = Usefulness::Useful(self.missing_witness(ty, ctor, arity, tail)?);
                }
                Ok(())
            }
            UsefulTask::Wrap { ty, ctor, arity } => {
                if let Usefulness::Useful(fields) = *usefulness {
                    let witness = self.workspace.wrap_witness(
                        self.context,
                        self.budget,
                        ty,
                        ctor,
                        arity,
                        fields,
                    )?;
                    *usefulness = Usefulness::Useful(witness);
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
                if usefulness.is_useful() || next == alternatives.len {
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
                if usefulness.is_useful() || next == domain.len() {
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
                if usefulness.is_useful() || next == atoms.len {
                    return Ok(());
                }
                self.try_range(rows, tail_patterns, tail_types, atoms, next)
            }
        }
    }

    fn eval(
        &mut self,
        rows: Segment,
        patterns: Option<PatternSeqId>,
        types: Option<TypeSeqId>,
        usefulness: &mut Usefulness,
    ) -> Result<(), CompilerError> {
        let (context, budget) = (self.context, self.budget);
        let workspace = &mut *self.workspace;
        *usefulness = Usefulness::Useless;
        let Some(pattern_head) = workspace.pattern_seq(patterns).copied() else {
            if rows.len == 0 {
                budget.work(1)?;
                budget.poll()?;
                *usefulness = Usefulness::Useful(None);
            }
            return Ok(());
        };
        let type_head = workspace
            .type_seq(types)
            .copied()
            .expect("a type for every pattern column");
        let rows = workspace.expand_heads(budget, rows)?;
        match *workspace.pattern(pattern_head.head) {
            Pattern::Ctor(..) if matches!(workspace.ty(type_head.head), Ty::Error | Ty::Never) => {
                workspace.undecided = true;
                Ok(())
            }
            Pattern::Or(alternatives) => workspace.push_task(budget, || UsefulTask::TryOr {
                rows,
                patterns,
                types,
                alternatives,
                next: 0,
            }),
            Pattern::Ctor(Constructor::Range(lo, hi), _) => {
                let ranges = workspace.head_ranges(budget, rows)?;
                let atoms = workspace.atoms(budget, ranges, (lo, hi))?;
                workspace.push_task(budget, || UsefulTask::TryRanges {
                    rows,
                    tail_patterns: pattern_head.tail,
                    tail_types: type_head.tail,
                    atoms,
                    next: 0,
                })
            }
            Pattern::Ctor(ctor, args) => {
                let field_types = context.field_types(budget, workspace, type_head.head, ctor)?;
                let specialized =
                    workspace.specialize_matrix(budget, rows, ctor, field_types.len)?;
                let patterns = workspace.prepend_pattern_segment(
                    budget,
                    args,
                    pattern_head.tail,
                    field_types.len,
                )?;
                let types = workspace.prepend_stored_types(budget, field_types, type_head.tail)?;
                workspace.push_task(budget, || UsefulTask::Wrap {
                    ty: type_head.head,
                    ctor,
                    arity: field_types.len,
                })?;
                workspace.push_task(budget, || UsefulTask::Eval {
                    rows: specialized,
                    patterns,
                    types,
                })
            }
            Pattern::Wild => context.run_wild(budget, workspace, rows, pattern_head, type_head),
        }
    }

    fn missing_witness(
        &mut self,
        ty: ColumnType<'world>,
        ctor: Constructor<'world>,
        arity: usize,
        tail: Option<WitnessId>,
    ) -> Result<Option<WitnessId>, CompilerError> {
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
        patterns: Option<PatternSeqId>,
        types: Option<TypeSeqId>,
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
        tail_patterns: Option<PatternSeqId>,
        tail_types: Option<TypeSeqId>,
        ty: ColumnType<'world>,
        domain: FiniteDomain,
        next: usize,
    ) -> Result<(), CompilerError> {
        let (context, budget) = (self.context, self.budget);
        let workspace = &mut *self.workspace;
        let ctor = domain.ctor(budget, next)?;
        let field_types = context.field_types(budget, workspace, ty, ctor)?;
        let specialized = workspace.specialize_matrix(budget, rows, ctor, field_types.len)?;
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
            arity: field_types.len,
        })?;
        let patterns = workspace.prepend_wild_patterns(budget, field_types.len, tail_patterns)?;
        let types = workspace.prepend_stored_types(budget, field_types, tail_types)?;
        workspace.push_task(budget, || UsefulTask::Eval {
            rows: specialized,
            patterns,
            types,
        })
    }

    fn try_range(
        &mut self,
        rows: Segment,
        tail_patterns: Option<PatternSeqId>,
        tail_types: Option<TypeSeqId>,
        atoms: Segment,
        next: usize,
    ) -> Result<(), CompilerError> {
        let budget = self.budget;
        let workspace = &mut *self.workspace;
        let atom = workspace.range_values.values[atoms.start + next];
        let ctor = Constructor::Range(atom.0, atom.1);
        let specialized = workspace.specialize_matrix(budget, rows, ctor, 0)?;
        workspace.push_task(budget, || UsefulTask::TryRanges {
            rows,
            tail_patterns,
            tail_types,
            atoms,
            next: next + 1,
        })?;
        workspace.push_task(budget, || UsefulTask::Prefix(Render::Int(atom.0)))?;
        workspace.push_task(budget, || UsefulTask::Eval {
            rows: specialized,
            patterns: tail_patterns,
            types: tail_types,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum UsefulTask<'render> {
    Eval {
        rows: Segment,
        patterns: Option<PatternSeqId>,
        types: Option<TypeSeqId>,
    },
    Prefix(Render<'render>),
    Missing {
        ty: ColumnType<'render>,
        ctor: Constructor<'render>,
        arity: usize,
    },
    Wrap {
        ty: ColumnType<'render>,
        ctor: Constructor<'render>,
        arity: usize,
    },
    TryOr {
        rows: Segment,
        patterns: Option<PatternSeqId>,
        types: Option<TypeSeqId>,
        alternatives: Segment,
        next: usize,
    },
    TryFinite {
        rows: Segment,
        tail_patterns: Option<PatternSeqId>,
        tail_types: Option<TypeSeqId>,
        ty: ColumnType<'render>,
        domain: FiniteDomain,
        next: usize,
    },
    TryRanges {
        rows: Segment,
        tail_patterns: Option<PatternSeqId>,
        tail_types: Option<TypeSeqId>,
        atoms: Segment,
        next: usize,
    },
}

retire::scalars!(UsefulTask<'_>);
