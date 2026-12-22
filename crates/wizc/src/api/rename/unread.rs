use crate::api::Session;
use crate::api::retirement::charge_collection_retirement_walk;
use crate::ast::{self, ExprKind};
use crate::check::{CallTarget, NameRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::u64_len;
use crate::diagnostics::Severity;
use crate::syntax::token::TokenKind;
use wizir::ids::{ExprId, FnId};

use super::identities::plain_name;
use super::retirement::push_slot;
use super::{Identity, Occurrence, SPAN_KEY_BYTES};

/// The names the errors of a program leave with no meaning, by name, then by where they stand.
pub(super) struct Unread<'session> {
    names: Vec<(&'session str, usize, u32)>,
    /// Where each function's parameters stand, whose names other modules may write at a call.
    parameters: Vec<(usize, u32)>,
}

impl Unread<'_> {
    /// Where a rename from `old` to `new` cannot tell whether a name is one it changes or one it would take over.
    pub(super) fn first(
        &self,
        budget: &dyn Budget,
        identity: Identity,
        old: &str,
        new: &str,
    ) -> Result<Option<(&str, usize, u32)>, CompilerError> {
        budget.lookup(SPAN_KEY_BYTES)?;
        let only = match identity {
            Identity::Binding(module, span)
                if self.parameters.binary_search(&(module, span.start)).is_ok() =>
            {
                None
            }
            Identity::Binding(module, _)
            | Identity::Generic(module, _)
            | Identity::ImportBinding(module, _) => Some(module),
            _ => None,
        };
        let mut first: Option<(&str, usize, u32)> = None;
        for name in [old, new] {
            budget.work(u64::from(usize::BITS - self.names.len().leading_zeros()) + 1)?;
            let from = (name, only.unwrap_or(0), 0);
            let at = self.names.partition_point(|entry| *entry < from);
            if let Some(&found) = self.names.get(at)
                && found.0 == name
                && only.is_none_or(|module| module == found.1)
                && first.is_none_or(|known| (found.1, found.2) < (known.1, known.2))
            {
                first = Some(found);
            }
        }
        budget.poll()?;
        Ok(first)
    }
}

impl Session {
    pub(super) fn unread_names(
        &self,
        budget: &dyn Budget,
        occurrences: &[Occurrence],
    ) -> Result<Unread<'_>, CompilerError> {
        let mut names = Vec::new();
        let mut parameters = Vec::new();
        if !self.shows_errors(budget)? {
            return Ok(Unread { names, parameters });
        }
        let mut parameters_capacity = 0;
        for (position, info) in self.checked.world.fns.iter().enumerate() {
            let function = FnId(u32::try_from(position).map_err(|_| budget.overflow_error())?);
            for parameter in 0..info.params.len() {
                if let Some(Identity::Binding(module, span)) =
                    self.parameter_identity(budget, function, parameter)?
                {
                    push_slot(
                        budget,
                        &mut parameters,
                        &mut parameters_capacity,
                        (module, span.start),
                    )?;
                }
            }
        }
        sort(budget, &mut parameters)?;
        charge_collection_retirement_walk(budget, parameters_capacity, parameters.len())?;
        let mut known = Vec::new();
        let mut known_capacity = 0;
        for occurrence in occurrences {
            push_slot(
                budget,
                &mut known,
                &mut known_capacity,
                (occurrence.module, occurrence.span.start),
            )?;
        }
        for index in 0..self.modules.len() {
            self.collect_unindexed(budget, index, &mut known, &mut known_capacity)?;
        }
        sort(budget, &mut known)?;
        let mut capacity = 0;
        for (index, module) in self.modules.iter().enumerate() {
            budget.work(1)?;
            if !module.in_root_package() {
                continue;
            }
            for token in &module.lexed.tokens {
                budget.work(1)?;
                if token.kind != TokenKind::Ident {
                    continue;
                }
                budget.lookup(SPAN_KEY_BYTES)?;
                let start = token.span.start;
                if known.binary_search(&(index, start)).is_err() {
                    let name = token.span.text(&module.source);
                    push_slot(budget, &mut names, &mut capacity, (name, index, start))?;
                }
            }
        }
        charge_collection_retirement_walk(budget, known_capacity, known.len())?;
        sort(budget, &mut names)?;
        charge_collection_retirement_walk(budget, capacity, names.len())?;
        budget.poll()?;
        Ok(Unread { names, parameters })
    }

    fn shows_errors(&self, budget: &dyn Budget) -> Result<bool, CompilerError> {
        let mut found = false;
        for (module, tables) in self.modules.iter().zip(&self.checked.module_tables) {
            module.visit_shown_diagnostics_in(budget, &tables.diagnostics, |diagnostic| {
                found |= diagnostic.severity == Severity::Error;
                Ok(())
            })?;
        }
        Ok(found)
    }

    /// The names of built-in functions and of requirements' parameters, which no occurrence records.
    fn collect_unindexed(
        &self,
        budget: &dyn Budget,
        index: usize,
        known: &mut Vec<(usize, u32)>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        for at in 0..module.exprs.len() {
            budget.work(1)?;
            let id = ExprId(u32::try_from(at).map_err(|_| budget.overflow_error())?);
            if module.is_generated_expr(id) {
                continue;
            }
            budget.lookup(8)?;
            let named = matches!(tables.name_resolutions.get(&id), Some(NameRes::Builtin(_)));
            let called = tables
                .call_resolutions
                .get(&id)
                .is_some_and(|call| matches!(call.target, CallTarget::Builtin(_)));
            if let Some(start) = (named || called)
                .then(|| written_name(module, id))
                .flatten()
            {
                push_slot(budget, known, capacity, (index, start))?;
            }
            if let Some(call) = tables.call_resolutions.get(&id)
                && matches!(
                    call.target,
                    CallTarget::Builtin(_) | CallTarget::Requirement { .. }
                )
                && let ExprKind::Call { args, .. } | ExprKind::MethodCall { args, .. } =
                    &module.expr(id).kind
            {
                for arg in args {
                    budget.work(1)?;
                    if let Some(label) = &arg.label {
                        push_slot(budget, known, capacity, (index, label.span.start))?;
                    }
                }
            }
        }
        for item in module.written_items() {
            budget.work(1)?;
            let ast::Item::Interface(interface) = item else {
                continue;
            };
            for param in interface
                .requirements
                .iter()
                .flat_map(|found| &found.params)
            {
                budget.work(1)?;
                if let Some(name) = plain_name(module, param.pat) {
                    push_slot(budget, known, capacity, (index, name.span.start))?;
                }
            }
        }
        Ok(())
    }
}

fn written_name(module: &ast::Module, id: ExprId) -> Option<u32> {
    let expr = module.expr(id);
    match &expr.kind {
        ExprKind::Name(_) => Some(expr.span.start),
        ExprKind::Field { name, .. } | ExprKind::MethodCall { name, .. } => Some(name.span.start),
        ExprKind::Call { callee, .. } => match &module.expr(*callee).kind {
            ExprKind::Call { .. } => None,
            _ => written_name(module, *callee),
        },
        _ => None,
    }
}

pub(super) fn sort<T: Ord>(budget: &dyn Budget, values: &mut [T]) -> Result<(), CompilerError> {
    let count = u64_len(budget, values.len())?;
    budget.sort(
        count,
        count
            .checked_mul(SPAN_KEY_BYTES)
            .ok_or_else(|| budget.overflow_error())?,
    )?;
    values.sort_unstable();
    Ok(())
}
