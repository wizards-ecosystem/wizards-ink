use std::rc::Rc;

use crate::check::infer::CheckResult;
use crate::check::types::Ty;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{copy_text, format_text, text_eq};
use wizir::ids::PatId;
use wizir::span::Span;

use super::{Patterns, SharedBindings, Step, push_node};

struct NamedBinding {
    name: String,
    span: Span,
    slot: Option<u32>,
}

pub(super) struct Frame {
    remaining: std::vec::IntoIter<PatId>,
    expected: Ty,
    current_pat: PatId,
    current: Vec<NamedBinding>,
    current_capacity: u64,
    first: Option<Vec<NamedBinding>>,
    shared: SharedBindings,
}

impl Patterns<'_, '_> {
    pub(super) fn start_alternatives(
        &mut self,
        alts: Vec<PatId>,
        expected: Ty,
        shared: SharedBindings,
    ) -> CheckResult<()> {
        self.checker.budget.work(1)?;
        let mut remaining = alts.into_iter();
        let Some(first) = remaining.next() else {
            return Ok(());
        };
        let frame = Frame {
            remaining,
            expected: self.checker.copy_ty(&expected)?,
            current_pat: first,
            current: Vec::new(),
            current_capacity: 0,
            first: None,
            shared: None,
        };
        push_node(
            self.checker.budget,
            &mut self.alternatives,
            &mut self.alternatives_capacity,
            frame,
        )?;
        self.push_step(Step::Alternative)?;
        self.pattern(first, expected, shared)
    }

    pub(super) fn finish_alternative(&mut self) -> CheckResult<()> {
        self.checker.budget.work(1)?;
        let mut frame = self.alternatives.pop().expect("an active or-pattern");
        if let Some(first) = &frame.first {
            for binding in &frame.current {
                self.checker.budget.work(1)?;
                if !contains(self.checker.budget, first, &binding.name)? {
                    self.binding_mismatch(&binding.name, binding.span)?;
                }
            }
            for binding in first {
                self.checker.budget.work(1)?;
                if !contains(self.checker.budget, &frame.current, &binding.name)? {
                    self.binding_mismatch(
                        &binding.name,
                        self.checker.ast.pat(frame.current_pat).span,
                    )?;
                }
            }
            self.checker.budget.work(frame.current.len() as u64)?;
            frame.current.clear();
        } else {
            let mut bindings = Vec::new();
            let mut capacity = 0;
            for binding in &frame.current {
                self.checker.budget.work(1)?;
                if let Some(slot) = binding.slot {
                    let name = copy_text(self.checker.budget, &binding.name)?;
                    push_node(
                        self.checker.budget,
                        &mut bindings,
                        &mut capacity,
                        (name, slot),
                    )?;
                }
            }
            self.checker.budget.nodes(1)?;
            frame.shared = Some(Rc::new(bindings));
            frame.first = Some(std::mem::take(&mut frame.current));
            frame.current_capacity = 0;
        }
        self.checker.budget.work(1)?;
        if let Some(next) = frame.remaining.next() {
            let expected = self.checker.copy_ty(&frame.expected)?;
            let shared = frame.shared.clone();
            frame.current_pat = next;
            push_node(
                self.checker.budget,
                &mut self.alternatives,
                &mut self.alternatives_capacity,
                frame,
            )?;
            self.push_step(Step::Alternative)?;
            self.pattern(next, expected, shared)?;
        } else if let Some(parent) = self.alternatives.last_mut() {
            for binding in frame.first.expect("a completed first alternative") {
                self.checker.budget.work(1)?;
                if let Some(previous) = find(self.checker.budget, &parent.current, &binding.name)? {
                    if previous.slot == binding.slot {
                        self.checker
                            .report_duplicate_binding(&binding.name, binding.span)?;
                    }
                } else {
                    push_node(
                        self.checker.budget,
                        &mut parent.current,
                        &mut parent.current_capacity,
                        binding,
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn record_name(
        &mut self,
        name: &str,
        span: Span,
        slot: Option<u32>,
    ) -> CheckResult<(bool, bool)> {
        self.checker.budget.work(1)?;
        let Some(frame) = self.alternatives.last_mut() else {
            return Ok((false, false));
        };
        let duplicate = contains(self.checker.budget, &frame.current, name)?;
        if !duplicate {
            let name = copy_text(self.checker.budget, name)?;
            push_node(
                self.checker.budget,
                &mut frame.current,
                &mut frame.current_capacity,
                NamedBinding { name, span, slot },
            )?;
        }
        Ok((true, duplicate))
    }

    pub(super) fn binding_mismatch(&mut self, name: &str, span: Span) -> CheckResult<()> {
        self.checker.error(
            "or-pattern-bindings",
            span,
            format_text(
                self.checker.budget,
                format_args!("`{name}` is not bound by every alternative of this or-pattern"),
            )?,
        )
    }
}

fn contains(budget: &dyn Budget, bindings: &[NamedBinding], name: &str) -> CheckResult<bool> {
    Ok(find(budget, bindings, name)?.is_some())
}

fn find<'bindings>(
    budget: &dyn Budget,
    bindings: &'bindings [NamedBinding],
    name: &str,
) -> CheckResult<Option<&'bindings NamedBinding>> {
    for binding in bindings {
        budget.work(1)?;
        if text_eq(budget, &binding.name, name)? {
            return Ok(Some(binding));
        }
    }
    Ok(None)
}
