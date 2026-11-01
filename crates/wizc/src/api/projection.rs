mod authority;
mod callables;
pub(super) mod context;
mod definitions;
mod holes;
mod hover;
mod members;
mod symbols;
mod texts;

pub(super) use members::{finish_members, finish_qualifier_members, sort_member_names};
pub(super) use symbols::append_symbol;

use crate::api::positions::{Columns, Index};
use crate::api::{FnEffects, HoleAt, HoleContext, Hover, Location, ProgramView, Session, Symbol};
use crate::ast::{self, ExprId};
use crate::check::CallTarget;
use crate::check::types::{StructId, Ty, TypeNames, display_for_parent_in as materialize_display};
use crate::check::world::ReceiverUse;
use crate::compiler_control::materialize::{
    AGGREGATE_RETIREMENT_WORK, Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, RetirementPermit,
    TEXT_RETIREMENT_WORK, admit_aggregate_owner, copy_owned_text, finish_collection, push_prepaid,
    retire_collection,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::span::Span;

pub(super) struct Projection<'session, 'request> {
    view: ProgramView<'session>,
    request: &'request CompilerRequest,
    positions: Vec<(usize, Index)>,
    positions_capacity: u64,
    admitted: std::cell::Cell<bool>,
}

impl<'session, 'request> Projection<'session, 'request> {
    pub(super) fn run<T>(
        session: &'session Session,
        request: &'request CompilerRequest,
        work: impl FnOnce(&mut Self) -> Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        Self::run_view(session.view(), request, work)
    }

    pub(super) fn run_view<T>(
        view: ProgramView<'session>,
        request: &'request CompilerRequest,
        work: impl FnOnce(&mut Self) -> Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        let mut projection = Self::new(view, request);
        let result = projection
            .admit_program()
            .and_then(|()| work(&mut projection));
        projection.finish(result)
    }

    pub(super) fn meter(&self) -> &crate::compiler_control::CompilerControl {
        self.request.control()
    }

    pub(super) fn finish<T>(
        mut self,
        result: Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        let meter = self.request.control();
        let allocated = self.positions_capacity != 0;
        let positions = std::mem::take(&mut self.positions);
        let retirement = meter.poll().and_then(|()| {
            retire_collection(
                meter,
                positions.into_iter(),
                allocated,
                |budget, (_, positions)| positions.retire(budget),
            )
        });
        drop(self);
        retirement?;
        result
    }

    pub(super) fn index_of(&self, file: &str) -> Result<Option<usize>, CompilerError> {
        let index = self.view.index_of_with_request(self.request, file)?;
        if index.is_some() {
            self.admit_program()?;
        }
        Ok(index)
    }

    pub(super) fn expr_at(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<ExprId>, CompilerError> {
        let meter = self.meter();
        let module = &self.view.modules[index].lowered.module;
        if let Some(indices) = self.view.indices {
            let admitted = indices
                .get(index)
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            self.admit_program()?;
            return admitted
                .expressions
                .at(meter, offset)
                .map(|item| item.map(ExprId));
        }
        let item = narrowest_at(meter, module.exprs.iter().map(|expr| expr.span), offset)?;
        Ok(item.map(ExprId))
    }

    fn new(view: ProgramView<'session>, request: &'request CompilerRequest) -> Self {
        Self {
            view,
            request,
            positions: Vec::new(),
            positions_capacity: 0,
            admitted: std::cell::Cell::new(false),
        }
    }

    fn admit_program(&self) -> Result<(), CompilerError> {
        self.meter().work(1)?;
        if !self.admitted.get() {
            self.view.validate_snapshot(self.request)?;
            self.admitted.set(true);
        }
        Ok(())
    }

    fn pat_at(&self, index: usize, offset: u32) -> Result<Option<ast::PatId>, CompilerError> {
        let meter = self.meter();
        let module = &self.view.modules[index].lowered.module;
        if let Some(indices) = self.view.indices {
            let admitted = indices
                .get(index)
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            self.admit_program()?;
            return admitted
                .patterns
                .at(meter, offset)
                .map(|item| item.map(ast::PatId));
        }
        let item = narrowest_at(meter, module.pats.iter().map(|pat| pat.span), offset)?;
        Ok(item.map(ast::PatId))
    }

    fn callee_at(&self, index: usize, offset: u32) -> Result<Option<CallTarget>, CompilerError> {
        let meter = self.meter();
        let module = &self.view.modules[index].lowered.module;
        let tables = &self.view.checked.module_tables[index];
        let mut best: Option<(ExprId, u32)> = None;
        for (item, expr) in module.exprs.iter().enumerate() {
            meter.work(1)?;
            let named = match &expr.kind {
                ast::ExprKind::Call { callee, .. } => module.expr(*callee).span,
                ast::ExprKind::MethodCall { name, .. } => name.span,
                _ => continue,
            };
            if named.start > offset || named.end < offset {
                continue;
            }
            let width = named.end - named.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
                best = Some((ExprId(item), width));
            }
        }
        let Some((call, _)) = best else {
            meter.poll()?;
            return Ok(None);
        };
        meter.lookup(4)?;
        let found = tables
            .call_resolutions
            .get(&call)
            .map(|resolution| resolution.target);
        meter.poll()?;
        Ok(found)
    }

    fn callable_field_at(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<(StructId, u32, Ty)>, CompilerError> {
        let meter = self.meter();
        let module = &self.view.modules[index].lowered.module;
        let tables = &self.view.checked.module_tables[index];
        let mut best: Option<(ExprId, ExprId, u32)> = None;
        for (item, expr) in module.exprs.iter().enumerate() {
            meter.work(1)?;
            let ast::ExprKind::MethodCall { base, name, .. } = &expr.kind else {
                continue;
            };
            if name.span.start > offset || name.span.end < offset {
                continue;
            }
            let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
            let call = ExprId(item);
            meter.lookup(4)?;
            if !tables
                .call_resolutions
                .get(&call)
                .is_some_and(|resolution| matches!(resolution.target, CallTarget::Value))
            {
                continue;
            }
            let width = name.span.end - name.span.start;
            if best.is_none_or(|(_, _, best_width)| width <= best_width) {
                best = Some((call, *base, width));
            }
        }
        let Some((call, base, _)) = best else {
            meter.poll()?;
            return Ok(None);
        };
        meter.lookup(4)?;
        let Some(receiver) = tables.expr_tys.get(&base) else {
            return Ok(None);
        };
        let (id, args) = match receiver {
            Ty::Struct(id, args) => (*id, args.as_slice()),
            Ty::Enum(id, option_args) if *id == self.view.checked.world.option => {
                meter.work(1)?;
                match option_args.first() {
                    Some(Ty::Struct(id, args)) => (*id, args.as_slice()),
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        meter.lookup(4)?;
        let Some(field) = tables.field_resolutions.get(&call).copied() else {
            return Ok(None);
        };
        let Some((_, field_ty)) = self
            .view
            .checked
            .world
            .struct_info(id)
            .fields
            .get(field as usize)
        else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let ty = instantiate_owned_ty(meter, field_ty, args)?;
        meter.poll()?;
        Ok(Some((id, field, ty)))
    }
}

#[derive(Clone, Copy)]
pub(super) struct DotReceiver<'ty> {
    pub(super) ty: &'ty Ty,
    pub(super) usage: ReceiverUse,
}

impl Session {
    pub(crate) fn authority_manifest_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<crate::authority::Manifest, CompilerError> {
        Projection::run(self, request, Projection::authority_manifest)
    }

    pub(crate) fn authority_unsoundness_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Option<String>, CompilerError> {
        Projection::run(self, request, |projection| {
            projection.authority_unsoundness()
        })
    }

    pub fn type_at_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<String>, CompilerError> {
        Projection::run(self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(None);
            };
            if let Some((_, _, ty)) = projection.callable_field_at(index, offset)? {
                let shown = projection.show(&ty)?;
                retire_ty(projection.meter(), &ty)?;
                return Ok(Some(shown));
            }
            if let Some(target) = projection.callee_at(index, offset)?
                && let Some(ty) = projection.show_target(target)?
            {
                return Ok(Some(ty));
            }
            let tables = &self.checked.module_tables[index];
            let module = &self.modules[index].lowered.module;
            let from_pattern = match projection.pat_at(index, offset)? {
                Some(pattern) => {
                    projection.meter().lookup(4)?;
                    tables
                        .pat_tys
                        .get(&pattern)
                        .map(|ty| (module.pat(pattern).span, ty))
                }
                None => None,
            };
            let mut from_expression = None;
            let widening = projection.widening(index, offset)?;
            for expression in &widening {
                projection.meter().lookup(4)?;
                if let Some(ty) = tables.expr_tys.get(expression)
                    && !matches!(ty, Ty::Error)
                {
                    from_expression = Some((module.expr(*expression).span, ty));
                    break;
                }
            }
            retire_scalar_collection(projection.meter(), &widening)?;
            let ty = match (from_pattern, from_expression) {
                (Some((pattern_span, pattern_ty)), Some((expression_span, expression_ty))) => {
                    if pattern_span.end - pattern_span.start
                        <= expression_span.end - expression_span.start
                    {
                        pattern_ty
                    } else {
                        expression_ty
                    }
                }
                (Some((_, ty)), None) | (None, Some((_, ty))) => ty,
                (None, None) => return Ok(None),
            };
            projection.show_at(index, offset, ty).map(Some)
        })
    }

    pub fn allowed_effects_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<Vec<String>>, CompilerError> {
        Projection::run(self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(None);
            };
            projection.allowed_effects_at(index, offset)
        })
    }

    pub fn symbols_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Vec<Symbol>, CompilerError> {
        Projection::run(self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(Vec::new());
            };
            projection.symbols_at(index, offset)
        })
    }

    pub fn definition_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<Location>, CompilerError> {
        Projection::run(self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(None);
            };
            projection.definition_at(index, offset)
        })
    }

    pub fn hover_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<Hover>, CompilerError> {
        Projection::run(self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(None);
            };
            projection.hover_at(index, offset)
        })
    }

    pub fn holes_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<HoleAt>, CompilerError> {
        Projection::run(self, request, |projection| {
            let meter = projection.request.control();
            if self.checked.module_tables.len() < self.modules.len() {
                return Err(meter.stop_error(CompilerError::Invalidated));
            }
            let mut output = Vec::new();
            let mut capacity = 0;
            for index in 0..self.modules.len() {
                meter.work(1)?;
                for hole in &self.checked.module_tables[index].holes {
                    meter.work(1)?;
                    let value = projection.describe_hole(index, hole)?;
                    push_prepaid(meter, &mut output, &mut capacity, value)?;
                }
            }
            meter.poll()?;
            Ok(output)
        })
    }

    pub(super) fn written_hole_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<(HoleAt, Ty)>, CompilerError> {
        Projection::run(self, request, |projection| projection.hole_at(file, offset))
    }

    pub(super) fn written_context_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        revision: u64,
    ) -> Result<Option<HoleContext>, CompilerError> {
        Projection::run(self, request, |projection| {
            projection.context_at(file, offset, revision)
        })
    }

    pub fn effects_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<FnEffects>, CompilerError> {
        Projection::run(self, request, Projection::effects)
    }
}

impl ProgramView<'_> {
    pub(super) fn written_hole_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<(HoleAt, Ty)>, CompilerError> {
        Projection::run_view(*self, request, |projection| {
            projection.hole_at(file, offset)
        })
    }
    pub(super) fn written_context_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        revision: u64,
    ) -> Result<Option<HoleContext>, CompilerError> {
        Projection::run_view(*self, request, |projection| {
            projection.context_at(file, offset, revision)
        })
    }
}

pub(super) fn retire_ty(budget: &dyn Budget, ty: &Ty) -> Result<(), CompilerError> {
    let work = type_retirement_work(budget, ty, None)?;
    budget.work(work)
}

pub(super) fn push_slot<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    push_prepaid(budget, values, capacity, value)
}

pub(super) fn finish_scalar_buffer<T, U>(
    budget: &dyn Budget,
    values: Vec<U>,
    capacity: u64,
    result: Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    finish_collection(budget, values, capacity != 0, result, |_, _| Ok(()))
}

fn narrowest_at(
    budget: &dyn Budget,
    spans: impl Iterator<Item = Span>,
    offset: u32,
) -> Result<Option<u32>, CompilerError> {
    let mut best: Option<(u32, u32)> = None;
    for (item, span) in spans.enumerate() {
        budget.work(1)?;
        if span.start > offset || span.end < offset || span.end == span.start {
            continue;
        }
        let width = span.end - span.start;
        if best.is_none_or(|(_, best_width)| width <= best_width) {
            let item = u32::try_from(item).map_err(|_| budget.overflow_error())?;
            best = Some((item, width));
        }
    }
    budget.poll()?;
    Ok(best.map(|(item, _)| item))
}

fn instantiate_owned_ty(
    budget: &dyn Budget,
    ty: &Ty,
    arguments: &[Ty],
) -> Result<Ty, CompilerError> {
    let retirement = type_retirement_work(budget, ty, Some(arguments))?;
    budget.work(retirement)?;
    ty.instantiate_in(arguments, budget)
}

fn retire_scalar_collection<T>(budget: &dyn Budget, values: &[T]) -> Result<(), CompilerError> {
    retire_collection(budget, values.iter(), !values.is_empty(), |_, _| Ok(()))
}

fn type_retirement_work(
    budget: &dyn Budget,
    ty: &Ty,
    arguments: Option<&[Ty]>,
) -> Result<u64, CompilerError> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    push_slot(
        budget,
        &mut pending,
        &mut capacity,
        (ty, arguments.is_some()),
    )?;
    let mut retirement = 0u64;
    while let Some((ty, substitute)) = pop_slot(budget, &mut pending)? {
        budget.work(1)?;
        if substitute && let Ty::Param(index) = ty {
            if let Some(argument) = arguments.and_then(|values| values.get(*index as usize)) {
                push_slot(budget, &mut pending, &mut capacity, (argument, false))?;
            } else {
                retirement = retirement
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
            }
            continue;
        }
        let containers = ty_containers(ty);
        retirement = retirement
            .checked_add(1 + containers)
            .ok_or_else(|| budget.overflow_error())?;
        push_ty_children(budget, ty, substitute, &mut pending, &mut capacity)?;
    }
    retire_empty_collection(budget, capacity)?;
    Ok(retirement)
}

fn pop_slot<T>(budget: &dyn Budget, values: &mut Vec<T>) -> Result<Option<T>, CompilerError> {
    if values.is_empty() {
        return Ok(None);
    }
    budget.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    Ok(values.pop())
}

fn ty_containers(ty: &Ty) -> u64 {
    match ty {
        Ty::Tuple(_)
        | Ty::Struct(_, _)
        | Ty::Enum(_, _)
        | Ty::List(_)
        | Ty::Set(_)
        | Ty::Deque(_)
        | Ty::Heap(_)
        | Ty::Task(_)
        | Ty::Chan(_) => 1,
        Ty::Map(_, _) => 2,
        Ty::Fn(_, _, row) => 2 + row.retirement_work() as u64,
        Ty::Error
        | Ty::Never
        | Ty::Int
        | Ty::Float
        | Ty::Fixed(_)
        | Ty::Raw(_)
        | Ty::Bool
        | Ty::Str
        | Ty::Bytes
        | Ty::Param(_)
        | Ty::Var(_) => 0,
    }
}

fn push_ty_children<'ty>(
    budget: &dyn Budget,
    ty: &'ty Ty,
    substitute: bool,
    pending: &mut Vec<(&'ty Ty, bool)>,
    capacity: &mut u64,
) -> Result<(), CompilerError> {
    match ty {
        Ty::Tuple(values) | Ty::Struct(_, values) | Ty::Enum(_, values) => {
            for value in values.iter().rev() {
                budget.work(1)?;
                push_slot(budget, pending, capacity, (value, substitute))?;
            }
        }
        Ty::List(value)
        | Ty::Set(value)
        | Ty::Deque(value)
        | Ty::Heap(value)
        | Ty::Task(value)
        | Ty::Chan(value) => {
            push_slot(budget, pending, capacity, (value.as_ref(), substitute))?;
        }
        Ty::Map(key, value) => {
            push_slot(budget, pending, capacity, (value.as_ref(), substitute))?;
            push_slot(budget, pending, capacity, (key.as_ref(), substitute))?;
        }
        Ty::Fn(parameters, result, _) => {
            push_slot(budget, pending, capacity, (result.as_ref(), substitute))?;
            for parameter in parameters.iter().rev() {
                budget.work(1)?;
                push_slot(budget, pending, capacity, (parameter, substitute))?;
            }
        }
        Ty::Error
        | Ty::Never
        | Ty::Int
        | Ty::Float
        | Ty::Fixed(_)
        | Ty::Raw(_)
        | Ty::Bool
        | Ty::Str
        | Ty::Bytes
        | Ty::Param(_)
        | Ty::Var(_) => {}
    }
    Ok(())
}

fn retire_empty_collection(budget: &dyn Budget, capacity: u64) -> Result<(), CompilerError> {
    retire_collection(budget, std::iter::empty::<()>(), capacity != 0, |_, ()| {
        Ok(())
    })
}

fn display_owned_type(
    ty: &Ty,
    names: &dyn TypeNames,
    budget: &dyn Budget,
) -> Result<String, CompilerError> {
    materialize_display(
        ty,
        names,
        budget,
        RetirementPermit::new(budget, TEXT_RETIREMENT_WORK)?,
    )
}

fn admit_ty_container_owner(budget: &dyn Budget, containers: u64) -> Result<(), CompilerError> {
    let retirement = AGGREGATE_RETIREMENT_WORK
        .checked_add(containers)
        .ok_or_else(|| budget.overflow_error())?;
    budget.work(retirement)?;
    budget.nodes(1)
}

fn admit_ty_vector_owner<T>(budget: &dyn Budget, values: &[T]) -> Result<(), CompilerError> {
    admit_ty_container_owner(budget, u64::from(values.is_empty()))
}

fn copy_owned_ty(budget: &dyn Budget, ty: &Ty) -> Result<Ty, CompilerError> {
    let retirement = type_retirement_work(budget, ty, None)?;
    budget.work(retirement)?;
    ty.copy_in(budget)
}

fn push_node<T>(
    budget: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    budget.nodes(1)?;
    push_prepaid(budget, values, capacity, value)
}

fn retire_hash_set_structure(
    budget: &dyn Budget,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    retire_collection(budget, 0..length, capacity != 0, |_, _| Ok(()))
}

#[cfg(test)]
mod tests;

impl Projection<'_, '_> {
    pub(in crate::api) fn locate(
        &mut self,
        index: usize,
        span: Span,
    ) -> Result<Location, CompilerError> {
        let meter = self.request.control();
        meter.work(1)?;
        if span.start > span.end {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let (start, end) = if let Some(indices) = self.view.indices {
            let admitted = indices
                .get(index)
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            self.admit_program()?;
            let start = admitted
                .positions
                .at(meter, span.start, Columns::Scalar)?
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            let end = admitted
                .positions
                .at(meter, span.end, Columns::Scalar)?
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            (start, end)
        } else {
            let slot = self.positions_slot(index)?;
            let positions = &self.positions[slot].1;
            let start = positions
                .at(meter, span.start, Columns::Scalar)?
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            let end = positions
                .at(meter, span.end, Columns::Scalar)?
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            (start, end)
        };
        admit_aggregate_owner(meter)?;
        let file = copy_owned_text(meter, &self.view.modules[index].path)?;
        meter.poll()?;
        Ok(Location {
            file,
            span,
            start,
            end,
        })
    }

    fn positions_slot(&mut self, index: usize) -> Result<usize, CompilerError> {
        let meter = self.request.control();
        for (slot, (module, _)) in self.positions.iter().enumerate() {
            meter.work(1)?;
            if *module == index {
                return Ok(slot);
            }
        }
        meter.work(1)?;
        let source = self
            .view
            .modules
            .get(index)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?
            .source
            .as_str();
        let positions = Index::new(meter, source)?;
        let slot = self.positions.len();
        push_prepaid(
            meter,
            &mut self.positions,
            &mut self.positions_capacity,
            (index, positions),
        )?;
        Ok(slot)
    }
}
