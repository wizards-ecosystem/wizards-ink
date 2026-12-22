use std::collections::HashSet;

use crate::api::{CallableFacts, Hover, Location};
use crate::ast::{ExprKind, PatKind, StmtKind};
use crate::check::types::{InterfaceId, Ty, WithParams};
use crate::check::world::RequirementNames;
use crate::check::{CallTarget, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, copy_prepaid_text, format_prepaid_text,
};
use wizir::ids::{BuiltinId, Close, EnumId, ExprId, FnId, StructId};
use wizir::span::Span;

use super::{Projection, admit_ty_container_owner, retire_scalar_collection, retire_ty};

const OWNED_RESOURCE: &str = "Owns a resource. Unless it is moved or taken apart first, it is closed at the end of its block, and on every other exit, a panic or a cancellation included.";
const OWNED_PARTS: &str = "Owns the resources inside it. Those not moved or taken apart first are closed at the end of its block, the last one first, and on every other exit, a panic or a cancellation included.";
const BORROWED: &str = "Borrows what it holds. The caller gets it back when this function returns. If a panic or a cancellation ends this function instead, the caller does not: the resources are closed on the way out.";
const READ: &str = "Reads what the caller keeps and closes.";
const DISCARDED: &str = "A resource taken here is closed here, not at the end of the block.";
const CLOSING: &str = "The resource this `close` ends. It is taken apart here, and nothing closes it again, not even if this function panics.";
const TASK: &str = "A task. If no `join` takes its result, the scope closes the resources in it once every task it started has finished.";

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
            Some(CallTarget::StructCtor(id) | CallTarget::StructUpdate(id)) => {
                return self.hover_struct_call(id).map(Some);
            }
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
            Some(CallTarget::Builtin(id)) => return self.hover_builtin_call(id).map(Some),
            _ => {}
        }
        if let Some(hover) = self.hover_pattern(index, offset)? {
            return Ok(Some(hover));
        }
        let Some(expression) = self.expr_at(index, offset)? else {
            return Ok(None);
        };
        self.hover_expression(index, offset, expression, callee)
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

    fn hover_builtin_call(&mut self, id: BuiltinId) -> Result<Hover, CompilerError> {
        let name = &self.view.checked.world.builtin(id).written.name;
        let what = format_prepaid_text(self.meter(), format_args!("fn {name}"))?;
        let ty = self.show_target(CallTarget::Builtin(id))?;
        let callable = Some(self.builtin_facts(id)?);
        self.hover_value(what, ty, callable, String::new(), None)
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
        let callable = Some(self.requirement_facts(requirement)?);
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
                    Some(PatRes::Binding(slot)) => {
                        let taken = module.pat(pattern);
                        let discards = matches!(taken.kind, PatKind::Wildcard(_));
                        let docs = self.ownership(index, taken.span, *slot, ty, discards)?;
                        let what = if discards { "discard" } else { "binding" };
                        (
                            copy_prepaid_text(meter, what)?,
                            copy_prepaid_text(meter, docs)?,
                            Some(self.locate(index, taken.span)?),
                        )
                    }
                    None => (
                        copy_prepaid_text(meter, "pattern")?,
                        String::new(),
                        Some(self.locate(index, module.pat(pattern).span)?),
                    ),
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
    ) -> Result<Option<Hover>, CompilerError> {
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
            return self
                .hover_value(what, Some(ty), None, String::new(), declaration)
                .map(Some);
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
        if ty.is_none() && callee.is_none() && !tables.name_resolutions.contains_key(&expression) {
            return Ok(None);
        }
        let (what, callable, docs) = self.expression_summary(index, offset, expression)?;
        let span = Some(self.locate(index, module.expr(expression).span)?);
        self.hover_value(what, ty, callable, docs, span).map(Some)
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

    /// Who closes what the name or `_` at `named` holds, where the types settle it; nothing inside a closure or a refused nested function, whose slots are their own.
    fn ownership(
        &self,
        index: usize,
        named: Span,
        slot: u32,
        ty: &Ty,
        discards: bool,
    ) -> Result<&'static str, CompilerError> {
        let world = &self.view.checked.world;
        let module = &self.view.modules[index].lowered.module;
        let around = |span: Span| span.start <= named.start && named.end <= span.end;
        for expr in &module.exprs {
            self.meter().work(1)?;
            let within = match &expr.kind {
                // One without parameters may be a `supervise` body, whose policy is outside it.
                ExprKind::Closure { params, body, .. } if params.is_empty() => {
                    around(module.expr(*body).span)
                }
                ExprKind::Closure { .. } => around(expr.span),
                ExprKind::Block(block) => {
                    self.meter().work(block.statements.len() as u64)?;
                    block.statements.iter().any(|statement| {
                        matches!(statement.kind, StmtKind::RejectedFunction(_))
                            && around(statement.span)
                    })
                }
                _ => false,
            };
            if within {
                return Ok("");
            }
        }
        if let Ty::Task(result) = ty {
            return Ok(if self.closed_by_block(result)? {
                TASK
            } else {
                ""
            });
        }
        let resource = world.resource_of(ty);
        if resource.is_none() && !self.closed_by_block(ty)? {
            return Ok("");
        }
        let owner = self.fn_at(index, named.start)?;
        let parameter = owner.and_then(|id| world.fn_info(id).params.get(slot as usize));
        Ok(match (parameter, resource) {
            (Some(_), _) if discards => "",
            (None, _) if discards => DISCARDED,
            (Some(parameter), _) if parameter.inout => BORROWED,
            (Some(parameter), _) if parameter.read => READ,
            (Some(_), Some(id)) if world.struct_info(id).close == owner.map(Close::Fn) => CLOSING,
            (_, Some(_)) => OWNED_RESOURCE,
            _ => OWNED_PARTS,
        })
    }

    /// Whether `ty` holds a resource and each one it holds is closed with it: a task's result is closed by its scope, and what a type parameter holds is not known here.
    fn closed_by_block(&self, ty: &Ty) -> Result<bool, CompilerError> {
        let meter = self.meter();
        let world = &self.view.checked.world;
        if !world.holds_resource_with_bounds_in(meter, ty, &[])? {
            return Ok(false);
        }
        let mut seen = HashSet::new();
        let mut pending = vec![(ty, true)];
        while let Some((ty, written)) = pending.pop() {
            meter.work(1)?;
            let parts: Vec<&Ty> = match ty {
                Ty::Task(_) => return Ok(false),
                Ty::Param(_) if written => return Ok(false),
                Ty::Struct(id, _) if world.struct_info(*id).resource => continue,
                Ty::Struct(id, _) if seen.insert((true, id.0)) => {
                    let fields = &world.struct_info(*id).fields;
                    fields.iter().map(|(_, field)| field).collect()
                }
                Ty::Enum(id, _) if seen.insert((false, id.0)) => {
                    let variants = &world.enum_info(*id).variants;
                    variants.iter().flat_map(|(_, payload)| payload).collect()
                }
                _ => Vec::new(),
            };
            meter.work(parts.len() as u64)?;
            pending.extend(parts.into_iter().map(|part| (part, false)));
            if !matches!(ty, Ty::Fn(..) | Ty::Chan(_)) {
                pending.extend(ty.children().map(|part| (part, written)));
            }
        }
        Ok(true)
    }

    fn expression_summary(
        &mut self,
        index: usize,
        offset: u32,
        expression: ExprId,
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
            Some(NameRes::Local(slot)) => {
                meter.lookup(4)?;
                let named = self.view.modules[index].lowered.module.expr(expression);
                let docs = match tables.expr_tys.get(&expression) {
                    Some(ty) => self.ownership(index, named.span, *slot, ty, false)?,
                    None => "",
                };
                (
                    copy_prepaid_text(meter, "binding")?,
                    self.expression_callable(index, expression, offset)?,
                    copy_prepaid_text(meter, docs)?,
                )
            }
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
                self.expression_callable(index, expression, offset)?,
                String::new(),
            ),
        })
    }
}

fn narrower(left: Span, right: Span) -> bool {
    left.end - left.start <= right.end - right.start
}
