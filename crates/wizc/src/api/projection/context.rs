//! The revision-bound position facts `contextFor` carries beside the hole.

use crate::api::retirement::retire_callable;
use crate::api::{
    AuthorityInScope, BindingOwnership, CleanupInScope, CleanupKind, CleanupObligation, FactState,
    OwnedBinding, OwnershipInScope, ProgramView, SuspensionAt, SuspensionState, module_id,
};
use crate::ast::{self, ExprId};
use crate::check::linear::{self, ObservedOwnership};
use crate::check::types::{FnId, Ty};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::push_admitting_shell;
use crate::compiler_control::materialize::{admit_aggregate_owner, copy_prepaid_text};
use crate::span::Span;

use super::Projection;

const OUTSIDE_BODY: &str = "the position is not inside a function or test body";
const PROGRAM_ERRORS: &str = "a mark in the program leaves linear checking incomplete";
const UNREACHED: &str = "the enclosing body never reaches the position";
const SUMMARY_UNKNOWN: &str =
    "a hole or unresolved code leaves the enclosing summary a known lower bound";
const MAYBE_MOVED: &str = "a binding is moved on some paths only";
const SUSPENSION_FREE: &str = "no enclosing context requires non-suspension";
const SUSPENSION_DETERMINISTIC: &str =
    "inside `scope deterministic`, suspension comes only from deterministic operations";

#[derive(Clone, Copy)]
pub(super) struct Owner {
    definition: linear::Definition,
    function: Option<FnId>,
    item: Span,
    span: Span,
}

pub(super) struct PositionFacts {
    pub(super) authority: AuthorityInScope,
    pub(super) cleanup: CleanupInScope,
    pub(super) ownership: OwnershipInScope,
    pub(super) suspension: SuspensionAt,
}

impl Projection<'_, '_> {
    pub(super) fn body_owner_at(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<Owner>, CompilerError> {
        body_owner(self.meter(), self.view, index, offset)
    }

    pub(super) fn position_facts(
        &mut self,
        index: usize,
        offset: u32,
    ) -> Result<PositionFacts, CompilerError> {
        let Some(owner) = self.body_owner_at(index, offset)? else {
            let meter = self.meter();
            admit_aggregate_owner(meter)?;
            admit_aggregate_owner(meter)?;
            admit_aggregate_owner(meter)?;
            admit_aggregate_owner(meter)?;
            return Ok(PositionFacts {
                authority: AuthorityInScope {
                    state: FactState::Unknown,
                    reason: Some(OUTSIDE_BODY),
                    origins: Vec::new(),
                },
                cleanup: CleanupInScope {
                    state: FactState::Unknown,
                    reason: Some(OUTSIDE_BODY),
                    obligations: Vec::new(),
                },
                ownership: OwnershipInScope {
                    state: FactState::Unknown,
                    reason: Some(OUTSIDE_BODY),
                    bindings: Vec::new(),
                },
                suspension: SuspensionAt {
                    state: SuspensionState::Unknown,
                    reason: OUTSIDE_BODY,
                },
            });
        };
        let authority = self.authority_in_scope(owner)?;
        let (ownership, cleanup) = self.ownership_in_scope(index, owner, offset)?;
        let suspension = self.suspension_at(index, offset)?;
        Ok(PositionFacts {
            authority,
            cleanup,
            ownership,
            suspension,
        })
    }

    fn authority_in_scope(&self, owner: Owner) -> Result<AuthorityInScope, CompilerError> {
        let meter = self.meter();
        let effects = &self.view.checked.effects;
        let world = &self.view.checked.world;
        meter.work(1)?;
        let (found, info) = match owner.definition {
            linear::Definition::Function(id) => {
                (effects.fns.get(id.0 as usize), world.fns.get(id.0 as usize))
            }
            linear::Definition::Test(item) => (effects.tests.get(item), None),
        };
        let found = found.ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let mut facts = self.summary_facts(found, info)?;
        let origins = std::mem::take(&mut facts.origins);
        let unknown = facts.unknown;
        retire_callable(meter, &facts)?;
        drop(facts);
        admit_aggregate_owner(meter)?;
        Ok(AuthorityInScope {
            state: if unknown {
                FactState::Unknown
            } else {
                FactState::Known
            },
            reason: unknown.then_some(SUMMARY_UNKNOWN),
            origins,
        })
    }

    fn ownership_in_scope(
        &mut self,
        index: usize,
        owner: Owner,
        offset: u32,
    ) -> Result<(OwnershipInScope, CleanupInScope), CompilerError> {
        let meter = self.request.control();
        let reason = if self.program_has_marks(index, owner)? {
            Some(PROGRAM_ERRORS)
        } else {
            None
        };
        let observed = match reason {
            Some(_) => None,
            None => linear::observe(
                meter,
                self.view.checked,
                self.view
                    .modules
                    .iter()
                    .map(|module| (module.name.as_str(), module.ast())),
                owner.definition,
                offset,
            )?,
        };
        let reason = reason.or(observed.is_none().then_some(UNREACHED));
        let mut bindings = Vec::new();
        let mut binding_capacity = 0;
        let mut obligations = Vec::new();
        let mut obligation_capacity = 0;
        let mut conditional = false;
        let built = (|| -> Result<(), CompilerError> {
            for observed in observed.iter().flatten() {
                meter.work(1)?;
                let source = &self.view.modules[index].source;
                let name = source
                    .get(observed.name.start as usize..observed.name.end as usize)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                let ty = match owner.function {
                    Some(id) => self.show_fn(id, &observed.ty)?,
                    None => self.show(&observed.ty)?,
                };
                let ownership = binding_ownership(observed.ownership);
                let cleanup = self.cleanup_kind(observed);
                if let Some(cleanup) = cleanup {
                    conditional |= cleanup == CleanupKind::Conditional;
                    admit_aggregate_owner(meter)?;
                    let obligation = CleanupObligation {
                        name: copy_prepaid_text(meter, name)?,
                        ty: copy_prepaid_text(meter, &ty)?,
                        cleanup,
                    };
                    push_admitting_shell(
                        meter,
                        &mut obligations,
                        &mut obligation_capacity,
                        obligation,
                    )?;
                }
                let declared_at = self.locate(index, observed.name)?;
                admit_aggregate_owner(meter)?;
                let binding = OwnedBinding {
                    name: copy_prepaid_text(meter, name)?,
                    ty,
                    ownership,
                    declared_at,
                };
                push_admitting_shell(meter, &mut bindings, &mut binding_capacity, binding)?;
            }
            Ok(())
        })();
        if let Some(observed) = observed {
            linear::retire_observation(meter, observed)?;
        }
        built?;
        let state = |reason: Option<&'static str>| {
            if reason.is_some() {
                FactState::Unknown
            } else {
                FactState::Known
            }
        };
        let cleanup_reason = reason.or(conditional.then_some(MAYBE_MOVED));
        admit_aggregate_owner(meter)?;
        admit_aggregate_owner(meter)?;
        Ok((
            OwnershipInScope {
                state: state(reason),
                reason,
                bindings,
            },
            CleanupInScope {
                state: state(cleanup_reason),
                reason: cleanup_reason,
                obligations,
            },
        ))
    }

    fn suspension_at(&self, index: usize, offset: u32) -> Result<SuspensionAt, CompilerError> {
        let meter = self.meter();
        let mut deterministic = false;
        for expr in &self.view.modules[index].ast().exprs {
            meter.work(1)?;
            if let ast::ExprKind::Scope {
                deterministic: true,
                ..
            } = expr.kind
                && expr.span.start < offset
                && offset < expr.span.end
            {
                deterministic = true;
                break;
            }
        }
        admit_aggregate_owner(meter)?;
        Ok(SuspensionAt {
            state: SuspensionState::Admissible,
            reason: if deterministic {
                SUSPENSION_DETERMINISTIC
            } else {
                SUSPENSION_FREE
            },
        })
    }

    fn program_has_marks(&self, index: usize, owner: Owner) -> Result<bool, CompilerError> {
        let meter = self.meter();
        for table in &self.view.checked.module_tables {
            meter.work(1)?;
            for diagnostic in &table.diagnostics {
                meter.work(1)?;
                if diagnostic.severity == crate::diagnostics::Severity::Error {
                    return Ok(true);
                }
            }
        }
        let module = &self.view.modules[index];
        let mut marked = false;
        crate::syntax::visit_in(meter, &module.lexed, &module.parsed, |diagnostic| {
            meter.work(1)?;
            marked |= diagnostic.severity == crate::diagnostics::Severity::Error
                && diagnostic.span.start < owner.span.end
                && owner.span.start < diagnostic.span.end;
            Ok(())
        })?;
        Ok(marked)
    }

    fn cleanup_kind(&self, observed: &linear::ObservedBinding) -> Option<CleanupKind> {
        match observed.ownership {
            ObservedOwnership::Live => Some(match &observed.ty {
                Ty::Struct(id, _) if self.view.checked.world.struct_info(*id).resource => {
                    CleanupKind::Close
                }
                _ => CleanupKind::Structural,
            }),
            ObservedOwnership::PartiallyMoved => Some(CleanupKind::Structural),
            ObservedOwnership::MaybeMoved => Some(CleanupKind::Conditional),
            ObservedOwnership::Moved | ObservedOwnership::Borrowed => None,
        }
    }
}

/// The item and body spans of the function or test around `offset`.
pub(in crate::api) fn body_spans_at(
    budget: &dyn Budget,
    view: ProgramView<'_>,
    index: usize,
    offset: u32,
) -> Result<Option<(Span, Span)>, CompilerError> {
    Ok(body_owner(budget, view, index, offset)?.map(|owner| (owner.item, owner.span)))
}

/// The function or test whose body contains `offset`, inside its braces.
fn body_owner(
    budget: &dyn Budget,
    view: ProgramView<'_>,
    index: usize,
    offset: u32,
) -> Result<Option<Owner>, CompilerError> {
    let world = &view.checked.world;
    let module = module_id(index);
    let ast = view.modules[index].ast();
    let source = view.modules[index].source.as_bytes();
    let mut best: Option<Owner> = None;
    let mut consider =
        |definition, function, item: Span, body: ExprId| -> Result<(), CompilerError> {
            budget.work(1)?;
            let span = ast.expr(body).span;
            let unclosed = span.end as usize == source.len()
                && source.get(span.end.saturating_sub(1) as usize) != Some(&b'}');
            if span.start < offset
                && (offset < span.end || unclosed && offset == span.end)
                && best.is_none_or(|best| span.end - span.start < best.span.end - best.span.start)
            {
                best = Some(Owner {
                    definition,
                    function,
                    item,
                    span,
                });
            }
            Ok(())
        };
    for (item, info) in world.fns.iter().enumerate() {
        budget.work(1)?;
        if info.module == module {
            let id = FnId(u32::try_from(item).map_err(|_| budget.overflow_error())?);
            consider(
                linear::Definition::Function(id),
                Some(id),
                info.span,
                info.body,
            )?;
        }
    }
    for (item, info) in world.tests.iter().enumerate() {
        budget.work(1)?;
        if info.module == module {
            consider(linear::Definition::Test(item), None, info.span, info.body)?;
        }
    }
    budget.poll()?;
    Ok(best)
}

fn binding_ownership(observed: ObservedOwnership) -> BindingOwnership {
    match observed {
        ObservedOwnership::Live => BindingOwnership::Live,
        ObservedOwnership::PartiallyMoved => BindingOwnership::PartiallyMoved,
        ObservedOwnership::Moved => BindingOwnership::Moved,
        ObservedOwnership::MaybeMoved => BindingOwnership::MaybeMoved,
        ObservedOwnership::Borrowed => BindingOwnership::Borrowed,
    }
}

#[cfg(test)]
mod tests;
