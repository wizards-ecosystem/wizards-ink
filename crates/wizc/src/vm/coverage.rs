use serde::Serialize;

use super::code::{BodyId, Op, Program};
use crate::interp::ModuleUnit;
use crate::span::Span;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub executions: u64,
    pub taken: u64,
    pub not_taken: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstructionSite {
    pub program: u32,
    pub body: u32,
    pub pc: u32,
    pub module: u32,
    pub span: Span,
    pub branch: bool,
    pub counts: Counts,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceIdentity {
    pub module: u32,
    pub name: String,
    pub path: String,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub program: u32,
    pub sources: Vec<SourceIdentity>,
    pub sites: Vec<InstructionSite>,
    pub executed_instructions: usize,
    pub total_instructions: usize,
    pub exercised_branch_outcomes: usize,
    pub total_branch_outcomes: usize,
}

impl Report {
    pub(crate) fn merge(&mut self, other: Self) {
        for (site, other) in self.sites.iter_mut().zip(other.sites) {
            site.counts.executions = site
                .counts
                .executions
                .saturating_add(other.counts.executions);
            site.counts.taken = site.counts.taken.saturating_add(other.counts.taken);
            site.counts.not_taken = site.counts.not_taken.saturating_add(other.counts.not_taken);
        }
        self.executed_instructions = self
            .sites
            .iter()
            .filter(|site| site.counts.executions > 0)
            .count();
        self.exercised_branch_outcomes = self
            .sites
            .iter()
            .filter(|site| site.branch)
            .map(|site| usize::from(site.counts.taken > 0) + usize::from(site.counts.not_taken > 0))
            .sum();
    }
}

pub(crate) struct Collector {
    counts: Vec<Vec<Counts>>,
}

impl Collector {
    pub(crate) fn new(program: &Program) -> Self {
        Self {
            counts: program
                .bodies()
                .iter()
                .map(|body| vec![Counts::default(); body.code.len()])
                .collect(),
        }
    }

    pub(crate) fn instruction(&mut self, body: BodyId, pc: usize) {
        let counts = &mut self.counts[body.0 as usize][pc];
        counts.executions = counts.executions.saturating_add(1);
    }

    pub(crate) fn branch(&mut self, body: BodyId, pc: usize, taken: bool) {
        let counts = &mut self.counts[body.0 as usize][pc];
        if taken {
            counts.taken = counts.taken.saturating_add(1);
        } else {
            counts.not_taken = counts.not_taken.saturating_add(1);
        }
    }

    pub(crate) fn report(self, program: &Program, units: &[ModuleUnit<'_>]) -> Report {
        let mut sites = Vec::new();
        for (body_index, (body, counts)) in program.bodies().iter().zip(self.counts).enumerate() {
            for (pc, counts) in counts.into_iter().enumerate() {
                sites.push(InstructionSite {
                    program: 0,
                    body: body_index as u32,
                    pc: pc as u32,
                    module: body.module.0,
                    span: body.spans[pc],
                    branch: matches!(
                        body.code[pc],
                        Op::JumpIfFalse(..) | Op::JumpIfTrue(..) | Op::JumpIfIntGe(..)
                    ),
                    counts,
                });
            }
        }
        Report {
            program: 0,
            sources: units
                .iter()
                .enumerate()
                .map(|(index, unit)| SourceIdentity {
                    module: (index + crate::check::world::STD_MODULES) as u32,
                    name: unit.name.clone(),
                    path: unit.path.clone(),
                    source: unit.source.to_string(),
                })
                .collect(),
            executed_instructions: sites
                .iter()
                .filter(|site| site.counts.executions > 0)
                .count(),
            total_instructions: sites.len(),
            exercised_branch_outcomes: sites
                .iter()
                .filter(|site| site.branch)
                .map(|site| {
                    usize::from(site.counts.taken > 0) + usize::from(site.counts.not_taken > 0)
                })
                .sum(),
            total_branch_outcomes: sites.iter().filter(|site| site.branch).count() * 2,
            sites,
        }
    }
}
