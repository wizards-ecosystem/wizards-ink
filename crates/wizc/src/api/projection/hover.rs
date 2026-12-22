use crate::api::{CallableFacts, Hover, Location};
use crate::ast::{ExprKind, PatKind};
use crate::check::types::{InterfaceId, Ty, WithParams};
use crate::check::world::RequirementNames;
use crate::check::{CallTarget, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, copy_prepaid_text, format_prepaid_text,
};
use wizir::ids::ExprId;
use wizir::ids::{EnumId, FnId, StructId};
use wizir::span::Span;

use super::{Projection, admit_ty_container_owner, retire_scalar_collection, retire_ty};

const OWNED_RESOURCE: &str = "Owns a resource. Unless it is moved or taken apart first, it is closed at the end of its block, and on every other exit, a panic or a cancellation included.";
const OWNED_PARTS: &str = "Owns the resources inside it. Those not moved or taken apart first are closed at the end of its block, the last one first, and on every other exit, a panic or a cancellation included.";
const BORROWED: &str = "Borrows what it holds. The caller has it back when this function returns; if this function panics or is cancelled instead, it closes the resources itself.";
const READ: &str = "Reads what the caller keeps and closes.";
const DISCARDED: &str = "A resource taken here is closed here, not at the end of the block.";

impl Projection<'_, '_> {
    pub(super) fn hover_at(
        &mut self,
        index: usize,
        offset: u32,
    ) -> Result<Option<Hover>, CompilerError> {
        if let Some((id, field, ty)) = self.callable_field_at(index, offset)? {
            return self.hover_callable_field(id, field, ty).map(Some);
        }
        let callee = self.callee_at(index, offset)?;
        match callee {
            Some(CallTarget::Fn(id)) => return self.hover_function_call(id).map(Some),
            Some(CallTarget::StructCtor(id)) => return self.hover_struct_call(id).map(Some),
            Some(CallTarget::Variant(id, variant)) => {
                return self.hover_variant_call(id, variant).map(Some);
            }
            Some(CallTarget::Requirement {
                interface,
                requirement,
                ..
            }) => {
                return self
                    .hover_requirement_call(interface, requirement)
                    .map(Some);
            }
            _ => {}
        }
        if let Some(hover) = self.hover_pattern(index, offset)? {
            return Ok(Some(hover));
        }
        let Some(expression) = self.expr_at(index, offset)? else {
            return Ok(None);
        };
        self.hover_expression(index, offset, expression, callee)
            .map(Some)
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "the type passed in is retired here"
    )]
    fn hover_callable_field(
        &mut self,
        id: StructId,
        field: u32,
        ty: Ty,
    ) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.struct_info(id);
        meter.work(1)?;
        let Some((name, _)) = info.fields.get(field as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let what = format_prepaid_text(meter, format_args!("field {}.{name}", info.name))?;
        let shown = self.show(&ty)?;
        let callable = self.type_callable(&ty)?;
        retire_ty(meter, &ty)?;
        let ty = Some(shown);
        let span = self.field_location(id, field)?;
        self.hover_value(what, ty, callable, String::new(), span)
    }

    fn hover_function_call(&mut self, id: FnId) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.fn_info(id);
        let what = format_prepaid_text(meter, format_args!("fn {}", info.name))?;
        let ty = Some(self.show_fn_signature(info)?);
        let callable = Some(self.function_facts(id)?);
        let docs = copy_prepaid_text(meter, &info.docs)?;
        let span = self.openable(info.module, info.name_span)?;
        self.hover_value(what, ty, callable, docs, span)
    }

    fn hover_struct_call(&mut self, id: StructId) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.struct_info(id);
        admit_ty_container_owner(meter, 1)?;
        let result = Ty::Struct(id, Vec::new());
        let what = format_prepaid_text(meter, format_args!("struct {}", info.name))?;
        let names = WithParams {
            names: &self.view.checked.world,
            params: &info.generic_names,
        };
        let ty =
            Some(self.show_signature(info.fields.iter().map(|(_, ty)| ty), &result, &names)?);
        retire_ty(meter, &result)?;
        let docs = copy_prepaid_text(meter, &info.docs)?;
        let span = self.openable(info.module, info.name_span)?;
        self.hover_value(
            what,
            ty,
            Some(self.empty_callable(false, None)?),
            docs,
            span,
        )
    }

    fn hover_variant_call(&mut self, id: EnumId, variant: u32) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let info = self.view.checked.world.enum_info(id);
        let what = self.variant_heading(id, variant)?;
        let ty = Some(self.show_variant(id, variant, false)?);
        let docs = copy_prepaid_text(meter, &info.docs)?;
        let span = self.openable(info.module, info.name_span)?;
        self.hover_value(
            what,
            ty,
            Some(self.empty_callable(false, None)?),
            docs,
            span,
        )
    }

    fn hover_requirement_call(
        &mut self,
        interface: InterfaceId,
        requirement: u32,
    ) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let world = &self.view.checked.world;
        let info = world.interface_info(interface);
        let requirement = &info.requirements[requirement as usize];
        let names = RequirementNames {
            world,
            interface: info,
        };
        let what =
            format_prepaid_text(meter, format_args!("fn {}.{}", info.name, requirement.name))?;
        let ty = Some(self.show_signature(
            requirement.params.iter().map(|parameter| &parameter.ty),
            &requirement.return_type,
            &names,
        )?);
        let declared = if requirement.uses_span.is_some() {
            Some(self.render_effects(&requirement.declared_effects)?)
        } else {
            None
        };
        let callable = Some(self.empty_callable(true, declared)?);
        let docs = copy_prepaid_text(meter, &requirement.docs)?;
        let span = self.openable(info.module, requirement.name_span)?;
        self.hover_value(what, ty, callable, docs, span)
    }

    fn hover_pattern(&mut self, index: usize, offset: u32) -> Result<Option<Hover>, CompilerError> {
        let meter = self.request.control();
        let tables = &self.view.checked.module_tables[index];
        let module = &self.view.modules[index].lowered.module;
        if let Some(pattern) = self.pat_at(index, offset)? {
            meter.lookup(4)?;
            let pattern_ty = tables.pat_tys.get(&pattern);
            let narrower_than_expression = self.expr_at(index, offset)?.is_none_or(|expression| {
                narrower(module.pat(pattern).span, module.expr(expression).span)
            });
            if let Some(ty) = pattern_ty
                && narrower_than_expression
            {
                meter.lookup(4)?;
                let (what, docs, span) = match tables.pattern_resolutions.get(&pattern) {
                    Some(PatRes::Variant {
                        enumeration,
                        variant,
                        ..
                    }) => {
                        let info = self.view.checked.world.enum_info(*enumeration);
                        (
                            self.variant_heading(*enumeration, *variant)?,
                            copy_prepaid_text(meter, &info.docs)?,
                            self.openable(info.module, info.name_span)?,
                        )
                    }
                    Some(PatRes::Struct { id, .. }) => {
                        let info = self.view.checked.world.struct_info(*id);
                        (
                            format_prepaid_text(meter, format_args!("struct {}", info.name))?,
                            copy_prepaid_text(meter, &info.docs)?,
                            self.openable(info.module, info.name_span)?,
                        )
                    }
                    _ => {
                        let owned = self.holds_resource(index, offset, ty)?;
                        let (what, docs) = match module.pat(pattern).kind {
                            PatKind::Wildcard(_) if owned => ("discard", DISCARDED),
                            PatKind::Wildcard(_) => ("discard", ""),
                            _ if owned => ("binding", self.owned(ty)),
                            _ => ("binding", ""),
                        };
                        (
                            copy_prepaid_text(meter, what)?,
                            copy_prepaid_text(meter, docs)?,
                            Some(self.locate(index, module.pat(pattern).span)?),
                        )
                    }
                };
                let callable = self.type_callable(ty)?;
                let ty = Some(self.show_at(index, offset, ty)?);
                return self.hover_value(what, ty, callable, docs, span).map(Some);
            }
        }
        Ok(None)
    }

    fn hover_expression(
        &mut self,
        index: usize,
        offset: u32,
        expression: ExprId,
        callee: Option<CallTarget>,
    ) -> Result<Hover, CompilerError> {
        let meter = self.request.control();
        let tables = &self.view.checked.module_tables[index];
        let module = &self.view.modules[index].lowered.module;
        meter.lookup(4)?;
        if let Some(marked) = tables.marked_names.get(&expression) {
            meter.lookup(4)?;
            let ty = self.show_at(
                index,
                offset,
                tables.expr_tys.get(&expression).unwrap_or(&Ty::Error),
            )?;
            let what = copy_prepaid_text(meter, "marked name")?;
            let declaration = Some(self.locate(index, marked.declaration)?);
            return self.hover_value(what, Some(ty), None, String::new(), declaration);
        }
        let mut ty = None;
        let widening = self.widening(index, offset)?;
        for widened in &widening {
            meter.lookup(4)?;
            if let Some(found) = tables.expr_tys.get(widened)
                && !matches!(found, Ty::Error)
            {
                ty = Some(self.show_at(index, offset, found)?);
                break;
            }
        }
        retire_scalar_collection(meter, &widening)?;
        meter.lookup(4)?;
        let (what, callable, docs) = self.expression_summary(index, offset, expression, callee)?;
        let span = Some(self.locate(index, module.expr(expression).span)?);
        self.hover_value(what, ty, callable, docs, span)
    }

    fn hover_value(
        &self,
        what: String,
        ty: Option<String>,
        callable: Option<CallableFacts>,
        docs: String,
        span: Option<Location>,
    ) -> Result<Hover, CompilerError> {
        admit_aggregate_owner(self.meter())?;
        Ok(Hover {
            what,
            ty,
            callable,
            docs,
            span,
        })
    }

    fn owned(&self, ty: &Ty) -> &'static str {
        if self.view.checked.world.is_resource(ty) {
            OWNED_RESOURCE
        } else {
            OWNED_PARTS
        }
    }

    fn holds_resource(&self, index: usize, offset: u32, ty: &Ty) -> Result<bool, CompilerError> {
        let world = &self.view.checked.world;
        let bounds = self
            .fn_at(index, offset)?
            .map_or(&[][..], |id| world.fn_info(id).bounds.as_slice());
        world.holds_resource_with_bounds_in(self.meter(), ty, bounds)
    }

    /// Who closes what the local `expression` names holds; nothing inside a closure, whose slots are its own.
    fn local_ownership(
        &self,
        index: usize,
        offset: u32,
        expression: ExprId,
        slot: u32,
    ) -> Result<&'static str, CompilerError> {
        let meter = self.meter();
        let module = &self.view.modules[index].lowered.module;
        meter.lookup(4)?;
        let Some(ty) = self.view.checked.module_tables[index]
            .expr_tys
            .get(&expression)
        else {
            return Ok("");
        };
        if !self.holds_resource(index, offset, ty)? {
            return Ok("");
        }
        let named = module.expr(expression).span;
        for expr in &module.exprs {
            meter.work(1)?;
            if matches!(expr.kind, ExprKind::Closure { .. })
                && expr.span.start <= named.start
                && named.end <= expr.span.end
            {
                return Ok("");
            }
        }
        let parameter = self.fn_at(index, offset)?.and_then(|id| {
            let info = self.view.checked.world.fn_info(id);
            info.params.get(slot as usize)
        });
        Ok(match parameter {
            Some(parameter) if parameter.inout => BORROWED,
            Some(parameter) if parameter.read => READ,
            _ => self.owned(ty),
        })
    }

    fn expression_summary(
        &mut self,
        index: usize,
        offset: u32,
        expression: ExprId,
        callee: Option<CallTarget>,
    ) -> Result<(String, Option<CallableFacts>, String), CompilerError> {
        let meter = self.request.control();
        let tables = &self.view.checked.module_tables[index];
        Ok(match tables.name_resolutions.get(&expression) {
            Some(NameRes::Fn(id)) => {
                let info = self.view.checked.world.fn_info(*id);
                (
                    format_prepaid_text(meter, format_args!("fn {}", info.name))?,
                    Some(self.function_facts(*id)?),
                    copy_prepaid_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::Builtin(id)) => (
                format_prepaid_text(
                    meter,
                    format_args!("fn {}", self.view.checked.world.builtin(*id).written.name),
                )?,
                Some(self.builtin_facts(*id)?),
                String::new(),
            ),
            Some(NameRes::Local(slot)) => (
                copy_prepaid_text(meter, "binding")?,
                self.expression_callable(index, expression, offset)?,
                copy_prepaid_text(
                    meter,
                    self.local_ownership(index, offset, expression, *slot)?,
                )?,
            ),
            Some(NameRes::Capture(_)) => (
                copy_prepaid_text(meter, "capture")?,
                self.expression_callable(index, expression, offset)?,
                String::new(),
            ),
            Some(NameRes::Const(id)) => {
                let info = self.view.checked.world.const_info(*id);
                let ty = self
                    .view
                    .checked
                    .const_tys
                    .get(id.0 as usize)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                (
                    format_prepaid_text(meter, format_args!("const {}", info.name))?,
                    self.type_callable(ty)?,
                    copy_prepaid_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::StructCtor(id)) => {
                let info = self.view.checked.world.struct_info(*id);
                (
                    format_prepaid_text(meter, format_args!("struct {}", info.name))?,
                    Some(self.empty_callable(false, None)?),
                    copy_prepaid_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::Variant(id, variant)) => {
                let info = self.view.checked.world.enum_info(*id);
                meter.work(1)?;
                let Some((_, payload)) = info.variants.get(*variant as usize) else {
                    return Err(meter.stop_error(CompilerError::Invalidated));
                };
                (
                    self.variant_heading(*id, *variant)?,
                    if payload.is_empty() {
                        None
                    } else {
                        Some(self.empty_callable(false, None)?)
                    },
                    copy_prepaid_text(meter, &info.docs)?,
                )
            }
            _ => (
                copy_prepaid_text(meter, "expression")?,
                match callee {
                    Some(CallTarget::Builtin(id)) => Some(self.builtin_facts(id)?),
                    _ => self.expression_callable(index, expression, offset)?,
                },
                String::new(),
            ),
        })
    }
}

fn narrower(left: Span, right: Span) -> bool {
    left.end - left.start <= right.end - right.start
}
