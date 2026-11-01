use std::sync::Arc;

use crate::compiler_control::materialize::Budget;
use crate::compiler_control::{CompilerError, CompilerUsage};

use super::{
    CompletedPhase, Ledger, MAX_PHASE_NODES, PhaseDependencies, PhaseKey, RoleEntry, invalid,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlanState {
    Visiting,
    Finished,
}

#[derive(Clone, Copy)]
pub(super) enum PlanTarget {
    New,
    Incomplete { index: usize },
    Complete { index: usize },
}

pub(super) struct PlanNode<'node> {
    pub(super) node: &'node Arc<CompletedPhase>,
    state: PlanState,
    pub(super) target: PlanTarget,
    remaining: CompilerUsage,
}

#[derive(Clone, Copy)]
enum Visit<'phase> {
    Enter(&'phase Arc<CompletedPhase>),
    Finish(usize),
}

pub(super) struct GraphPlan<'nodes> {
    nodes: [Option<PlanNode<'nodes>>; MAX_PHASE_NODES],
    node_len: usize,
    stack: [Option<Visit<'nodes>>; MAX_PHASE_NODES],
    stack_len: usize,
    commits: [Option<usize>; MAX_PHASE_NODES],
    pub(super) commit_len: usize,
    pub(super) remaining: CompilerUsage,
}

impl<'nodes> GraphPlan<'nodes> {
    pub(super) fn node(&self, index: usize) -> &PlanNode<'nodes> {
        self.nodes[index]
            .as_ref()
            .expect("a planned node at every planned index")
    }

    pub(super) fn committed(&self) -> impl Iterator<Item = &PlanNode<'nodes>> {
        self.commits
            .iter()
            .take(self.commit_len)
            .map(|index| self.node(index.expect("a commit below the commit count")))
    }

    fn new(root: &'nodes Arc<CompletedPhase>) -> Self {
        let mut plan = Self {
            nodes: std::array::from_fn(|_| None),
            node_len: 0,
            stack: std::array::from_fn(|_| None),
            stack_len: 0,
            commits: [None; MAX_PHASE_NODES],
            commit_len: 0,
            remaining: CompilerUsage::default(),
        };
        plan.stack[0] = Some(Visit::Enter(root));
        plan.stack_len = 1;
        plan
    }

    fn push(&mut self, budget: &dyn Budget, visit: Visit<'nodes>) -> Result<(), CompilerError> {
        if self.stack_len == MAX_PHASE_NODES {
            return invalid(budget);
        }
        self.stack[self.stack_len] = Some(visit);
        self.stack_len += 1;
        Ok(())
    }

    fn pop(&mut self) -> Option<Visit<'nodes>> {
        self.stack_len = self.stack_len.checked_sub(1)?;
        self.stack[self.stack_len].take()
    }

    fn repeats(
        &self,
        budget: &dyn Budget,
        node: &Arc<CompletedPhase>,
    ) -> Result<bool, CompilerError> {
        for previous in self.nodes.iter().take(self.node_len) {
            let previous = previous
                .as_ref()
                .expect("a planned node below the node count");
            if !same_scalar(budget, previous.node.key(), node.key())? {
                continue;
            }
            if previous.state == PlanState::Visiting {
                return invalid(budget);
            }
            if !Arc::ptr_eq(previous.node, node) && !same_summary(budget, previous.node, node)? {
                return invalid(budget);
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn push_dependencies(
        &mut self,
        budget: &dyn Budget,
        node: &'nodes Arc<CompletedPhase>,
    ) -> Result<(), CompilerError> {
        match &node.dependencies {
            PhaseDependencies::Lex => Ok(()),
            PhaseDependencies::Parse { lex } => self.push(budget, Visit::Enter(lex)),
            PhaseDependencies::Lower { lex, parse } => {
                self.push(budget, Visit::Enter(parse))?;
                self.push(budget, Visit::Enter(lex))
            }
            PhaseDependencies::Analyze { lower } => self.push(budget, Visit::Enter(lower)),
        }
    }

    fn finish_node(&mut self, budget: &dyn Budget, index: usize) -> Result<(), CompilerError> {
        let planned = self.nodes[index]
            .as_mut()
            .expect("a planned node for the finished visit");
        planned.state = PlanState::Finished;
        if matches!(
            planned.target,
            PlanTarget::New | PlanTarget::Incomplete { .. }
        ) {
            self.append_commit(budget, index)?;
        }
        Ok(())
    }

    fn append_node(
        &mut self,
        budget: &dyn Budget,
        node: PlanNode<'nodes>,
    ) -> Result<usize, CompilerError> {
        if self.node_len == MAX_PHASE_NODES {
            return invalid(budget);
        }
        let index = self.node_len;
        self.nodes[index] = Some(node);
        self.node_len += 1;
        Ok(index)
    }

    fn append_commit(&mut self, budget: &dyn Budget, index: usize) -> Result<(), CompilerError> {
        if self.commit_len == MAX_PHASE_NODES {
            return invalid(budget);
        }
        self.commits[self.commit_len] = Some(index);
        self.commit_len += 1;
        self.remaining = self
            .remaining
            .checked_add(self.node(index).remaining)
            .ok_or_else(|| budget.overflow_error())?;
        Ok(())
    }
}

impl Ledger {
    pub(super) fn prepare_graph<'root>(
        &self,
        budget: &dyn Budget,
        role: Option<&RoleEntry>,
        root: &'root Arc<CompletedPhase>,
    ) -> Result<GraphPlan<'root>, CompilerError> {
        let mut plan = GraphPlan::new(root);
        while let Some(visit) = plan.pop() {
            budget.poll()?;
            match visit {
                Visit::Enter(node) => self.enter_node(budget, role, &mut plan, node)?,
                Visit::Finish(index) => plan.finish_node(budget, index)?,
            }
        }
        budget.poll()?;
        Ok(plan)
    }

    fn enter_node<'root>(
        &self,
        budget: &dyn Budget,
        role: Option<&RoleEntry>,
        plan: &mut GraphPlan<'root>,
        node: &'root Arc<CompletedPhase>,
    ) -> Result<(), CompilerError> {
        validate_node(budget, node)?;
        if plan.repeats(budget, node)? {
            return Ok(());
        }
        let planned = self.planned_node(budget, role, node)?;
        let recurse = planned.state == PlanState::Visiting;
        let index = plan.append_node(budget, planned)?;
        if recurse {
            plan.push(budget, Visit::Finish(index))?;
            plan.push_dependencies(budget, node)?;
        }
        Ok(())
    }

    fn planned_node<'root>(
        &self,
        budget: &dyn Budget,
        role: Option<&RoleEntry>,
        node: &'root Arc<CompletedPhase>,
    ) -> Result<PlanNode<'root>, CompilerError> {
        let existing = match role {
            Some(role) => Self::phase_index(budget, role, node.key())?,
            None => None,
        };
        let Some(index) = existing else {
            return Ok(PlanNode {
                node,
                state: PlanState::Visiting,
                target: PlanTarget::New,
                remaining: node.exclusive,
            });
        };
        budget.work(1)?;
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| budget.stop_error(CompilerError::Invalidated))?;
        let Some(completed) = &entry.completed else {
            let Some(remaining) = node.exclusive.checked_sub(entry.charged) else {
                return invalid(budget);
            };
            return Ok(PlanNode {
                node,
                state: PlanState::Visiting,
                target: PlanTarget::Incomplete { index },
                remaining,
            });
        };
        let state = if Arc::ptr_eq(completed, node) {
            PlanState::Finished
        } else if same_summary(budget, completed, node)? {
            PlanState::Visiting
        } else {
            return invalid(budget);
        };
        Ok(PlanNode {
            node,
            state,
            target: PlanTarget::Complete { index },
            remaining: CompilerUsage::default(),
        })
    }
}

pub(super) fn validate_node(
    budget: &dyn Budget,
    node: &CompletedPhase,
) -> Result<(), CompilerError> {
    if !same_scalar(budget, node.key().kind(), node.value.kind())? {
        return invalid(budget);
    }
    if !same_scalar(budget, node.key().kind(), node.dependencies.kind())? {
        return invalid(budget);
    }
    match node.key() {
        PhaseKey::Lex(_) => {}
        PhaseKey::Parse(source) => {
            let PhaseDependencies::Parse { lex } = &node.dependencies else {
                unreachable!("validated parser dependency topology")
            };
            if !same_scalar(budget, lex.key(), PhaseKey::Lex(source))? {
                return invalid(budget);
            }
        }
        PhaseKey::Lower(source) => {
            let PhaseDependencies::Lower { lex, parse } = &node.dependencies else {
                unreachable!("validated lowering dependency topology")
            };
            if !same_scalar(budget, lex.key(), PhaseKey::Lex(source))?
                || !same_scalar(budget, parse.key(), PhaseKey::Parse(source))?
            {
                return invalid(budget);
            }
        }
        PhaseKey::Analyze { source, .. } => {
            let PhaseDependencies::Analyze { lower } = &node.dependencies else {
                unreachable!("validated analysis dependency topology")
            };
            if !same_scalar(budget, lower.key(), PhaseKey::Lower(source))? {
                return invalid(budget);
            }
        }
    }
    Ok(())
}

fn same_scalar<T: Copy + Eq>(
    budget: &dyn Budget,
    left: T,
    right: T,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    Ok(left == right)
}

fn same_summary(
    budget: &dyn Budget,
    left: &CompletedPhase,
    right: &CompletedPhase,
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, left.key(), right.key())?
        || !same_scalar(budget, left.value.kind(), right.value.kind())?
        || !same_usage(budget, left.exclusive, right.exclusive)?
    {
        return Ok(false);
    }
    same_dependencies(budget, &left.dependencies, &right.dependencies)
}

fn same_usage(
    budget: &dyn Budget,
    left: CompilerUsage,
    right: CompilerUsage,
) -> Result<bool, CompilerError> {
    budget.work(8)?;
    Ok(left == right)
}

fn same_dependencies(
    budget: &dyn Budget,
    left: &PhaseDependencies,
    right: &PhaseDependencies,
) -> Result<bool, CompilerError> {
    if !same_scalar(budget, left.kind(), right.kind())? {
        return Ok(false);
    }
    match (left, right) {
        (PhaseDependencies::Lex, PhaseDependencies::Lex) => Ok(true),
        (PhaseDependencies::Parse { lex: left }, PhaseDependencies::Parse { lex: right })
        | (
            PhaseDependencies::Analyze { lower: left },
            PhaseDependencies::Analyze { lower: right },
        ) => same_dependency(budget, left, right),
        (
            PhaseDependencies::Lower {
                lex: left_lex,
                parse: left_parse,
            },
            PhaseDependencies::Lower {
                lex: right_lex,
                parse: right_parse,
            },
        ) => {
            if !same_dependency(budget, left_lex, right_lex)? {
                return Ok(false);
            }
            same_dependency(budget, left_parse, right_parse)
        }
        _ => Ok(false),
    }
}

fn same_dependency(
    budget: &dyn Budget,
    left: &CompletedPhase,
    right: &CompletedPhase,
) -> Result<bool, CompilerError> {
    budget.work(1)?;
    same_scalar(budget, left.key(), right.key())
}
