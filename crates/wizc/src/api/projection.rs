use std::collections::HashSet;

use super::positions::{Columns, Index};
#[cfg(test)]
use super::retirement::retire_location;
use super::retirement::{retire_callable, retire_definition, retire_symbol};
use super::*;
use crate::check::effects::EffectSet;
use crate::check::types::{
    Row, TypeNames, WithParams, display_for_parent_in as materialize_display,
};
use crate::check::world::RequirementNames;
use crate::compiler_control::materialize::{
    AGGREGATE_RETIREMENT_WORK, Budget, COLLECTION_ELEMENT_RETIREMENT_WORK, RetirementPermit,
    TEXT_RETIREMENT_WORK, admit_aggregate_owner, admit_collection_growth, append_owned_text,
    copy_owned_text, finish_collection, format_owned_text, push_prepaid, reserve_set,
    retire_collection, retire_text, text_eq, u64_len,
};

pub(super) mod context;
#[cfg(test)]
mod tests;

pub(super) struct Projection<'session, 'request> {
    session: ProgramView<'session>,
    request: &'request CompilerRequest,
    positions: Vec<(usize, Index)>,
    positions_capacity: u64,
    admitted: std::cell::Cell<bool>,
}

#[derive(Clone, Copy)]
enum ManifestKind {
    Program,
    Package,
    Tests,
}

enum VariantMatch {
    None,
    One(EnumId, u32),
    Many,
}

pub(super) struct DotReceiver<'a> {
    pub(super) ty: &'a Ty,
    pub(super) usage: ReceiverUse,
}

impl<'session, 'request> Projection<'session, 'request> {
    pub(super) fn new(session: &'session Session, request: &'request CompilerRequest) -> Self {
        Self {
            session: session.view(),
            request,
            positions: Vec::new(),
            positions_capacity: 0,
            admitted: std::cell::Cell::new(false),
        }
    }

    pub(super) fn run<T>(
        session: &'session Session,
        request: &'request CompilerRequest,
        work: impl FnOnce(&mut Self) -> Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        let mut projection = Self::new(session, request);
        let result = projection
            .admit_program()
            .and_then(|()| work(&mut projection));
        projection.finish(result)
    }

    pub(super) fn run_view<T>(
        view: ProgramView<'session>,
        request: &'request CompilerRequest,
        work: impl FnOnce(&mut Self) -> Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        let mut projection = Self {
            session: view,
            request,
            positions: Vec::new(),
            positions_capacity: 0,
            admitted: std::cell::Cell::new(false),
        };
        let result = projection
            .admit_program()
            .and_then(|()| work(&mut projection));
        projection.finish(result)
    }

    fn admit_program(&self) -> Result<(), CompilerError> {
        self.meter().work(1)?;
        if !self.admitted.get() {
            self.session.validate_snapshot(self.request)?;
            self.admitted.set(true);
        }
        Ok(())
    }

    pub(super) fn meter(&self) -> &crate::compiler_control::CompilerControl {
        self.request.control()
    }

    pub(super) fn finish<T>(
        mut self,
        result: Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        let meter = self.request.control();
        let has_shell = self.positions_capacity != 0;
        let positions = std::mem::take(&mut self.positions);
        let retirement = meter.poll().and_then(|()| {
            retire_collection(
                meter,
                positions.into_iter(),
                has_shell,
                |meter, (_, positions)| positions.retire(meter),
            )
        });
        drop(self);
        retirement?;
        result
    }

    pub(super) fn index_of(&self, file: &str) -> Result<Option<usize>, CompilerError> {
        let index = self.session.index_of_with_request(self.request, file)?;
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
        let module = &self.session.modules[index].lowered.module;
        if let Some(indices) = self.session.indices {
            let admitted = indices
                .get(index)
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            self.admit_program()?;
            return admitted
                .expressions
                .at(meter, offset)
                .map(|item| item.map(ExprId));
        }
        let mut best: Option<(ExprId, u32)> = None;
        for (item, expr) in module.exprs.iter().enumerate() {
            meter.work(1)?;
            let span = expr.span;
            if span.start > offset || span.end < offset || span.end == span.start {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
                best = Some((ExprId(item), width));
            }
        }
        meter.poll()?;
        Ok(best.map(|(id, _)| id))
    }

    fn pat_at(&self, index: usize, offset: u32) -> Result<Option<ast::PatId>, CompilerError> {
        let meter = self.meter();
        let module = &self.session.modules[index].lowered.module;
        if let Some(indices) = self.session.indices {
            let admitted = indices
                .get(index)
                .ok_or_else(|| self.request.fail(CompilerError::Invalidated))?;
            self.admit_program()?;
            return admitted
                .patterns
                .at(meter, offset)
                .map(|item| item.map(ast::PatId));
        }
        let mut best: Option<(ast::PatId, u32)> = None;
        for (item, pat) in module.pats.iter().enumerate() {
            meter.work(1)?;
            let span = pat.span;
            if span.start > offset || span.end < offset || span.end == span.start {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
                best = Some((ast::PatId(item), width));
            }
        }
        meter.poll()?;
        Ok(best.map(|(id, _)| id))
    }

    fn callee_at(&self, index: usize, offset: u32) -> Result<Option<CallTarget>, CompilerError> {
        let meter = self.meter();
        let module = &self.session.modules[index].lowered.module;
        let tables = &self.session.checked.module_tables[index];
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
            .call_res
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
        let module = &self.session.modules[index].lowered.module;
        let tables = &self.session.checked.module_tables[index];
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
                .call_res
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
            Ty::Enum(id, option_args) if *id == self.session.checked.world.option => {
                meter.work(1)?;
                match option_args.first() {
                    Some(Ty::Struct(id, args)) => (*id, args.as_slice()),
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        meter.lookup(4)?;
        let Some(field) = tables.field_res.get(&call).copied() else {
            return Ok(None);
        };
        let Some((_, field_ty)) = self
            .session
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

    pub(super) fn widening(&self, index: usize, offset: u32) -> Result<Vec<ExprId>, CompilerError> {
        let meter = self.meter();
        let module = &self.session.modules[index].lowered.module;
        let mut found = Vec::new();
        let mut capacity = 0;
        for (item, expr) in module.exprs.iter().enumerate() {
            meter.work(1)?;
            if expr.span.start <= offset
                && offset <= expr.span.end
                && expr.span.end > expr.span.start
            {
                let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
                push_slot(
                    meter,
                    &mut found,
                    &mut capacity,
                    (ExprId(item), expr.span.end - expr.span.start),
                )?;
            }
        }
        let count = u64_len(meter, found.len())?;
        meter.sort(
            count,
            count.checked_mul(4).ok_or_else(|| meter.overflow_error())?,
        )?;
        found.sort_by_key(|(_, width)| *width);
        let mut output = Vec::new();
        let mut output_capacity = 0;
        for (id, _) in &found {
            push_slot(meter, &mut output, &mut output_capacity, *id)?;
        }
        retire_scalar_collection(meter, &found)?;
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn first_non_missing_widening(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<ExprId>, CompilerError> {
        let meter = self.meter();
        let widening = self.widening(index, offset)?;
        let result = (|| {
            for expression in &widening {
                meter.work(1)?;
                if !matches!(
                    self.session.modules[index]
                        .lowered
                        .module
                        .expr(*expression)
                        .kind,
                    ast::ExprKind::Missing(_)
                ) {
                    return Ok(Some(*expression));
                }
            }
            meter.poll()?;
            Ok(None)
        })();
        let has_shell = !widening.is_empty();
        finish_collection(meter, widening, has_shell, result, |_, _| Ok(()))
    }

    pub(super) fn map_place_projection_type(
        &self,
        index: usize,
        expr: ExprId,
    ) -> Result<Option<MapPlaceProjection>, CompilerError> {
        let meter = self.meter();
        let module = &self.session.modules[index].lowered.module;
        let tables = &self.session.checked.module_tables[index];
        let Some((ty, derived)) = self.place_projection_type(index, expr)? else {
            return Ok(None);
        };
        if !derived {
            retire_ty(meter, &ty)?;
            return Ok(None);
        }
        let mutable = self.session.mutable_place(self, index, expr)?;
        let direct = match module.expr(expr).kind {
            ast::ExprKind::Index { base, .. } => {
                let base = self.place_projection_type(index, base)?;
                meter.work(1)?;
                meter.lookup(4)?;
                match base {
                    Some((base, derived)) => {
                        let direct = !derived
                            && matches!(base, Ty::Map(_, _))
                            && tables.index_kind.get(&expr) == Some(&IndexKind::MapKey);
                        retire_ty(meter, &base)?;
                        direct
                    }
                    None => false,
                }
            }
            _ => false,
        };
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(Some(MapPlaceProjection {
            ty,
            direct,
            mutable,
        }))
    }

    pub(super) fn place_projection_type(
        &self,
        index: usize,
        mut expression: ExprId,
    ) -> Result<Option<(Ty, bool)>, CompilerError> {
        let meter = self.meter();
        let module = &self.session.modules[index].lowered.module;
        let tables = &self.session.checked.module_tables[index];
        let mut projections = Vec::new();
        let mut capacity = 0;
        let result = (|| {
            let mut ty = loop {
                meter.work(1)?;
                match &module.expr(expression).kind {
                    ast::ExprKind::Name(name) => {
                        let at = module.expr(expression).span.start;
                        meter.lookup(4)?;
                        if let Some(ty) = tables.expr_tys.get(&expression) {
                            break copy_owned_ty(meter, ty)?;
                        }
                        let Some(binding) = self.session.binding_at(self, index, name, at)? else {
                            return Ok(None);
                        };
                        break copy_owned_ty(meter, &binding.ty)?;
                    }
                    ast::ExprKind::Field {
                        base,
                        optional: false,
                        ..
                    }
                    | ast::ExprKind::Index { base, .. } => {
                        push_slot(meter, &mut projections, &mut capacity, expression)?;
                        expression = *base;
                    }
                    _ => {
                        meter.lookup(4)?;
                        let Some(ty) = tables.expr_tys.get(&expression) else {
                            return Ok(None);
                        };
                        break copy_owned_ty(meter, ty)?;
                    }
                }
            };
            let mut derived = false;
            while let Some(expression) = pop_slot(meter, &mut projections)? {
                meter.work(1)?;
                let next = match &module.expr(expression).kind {
                    ast::ExprKind::Field { name, .. } => {
                        let Ty::Struct(id, args) = &ty else {
                            retire_ty(meter, &ty)?;
                            return Ok(None);
                        };
                        let mut found = None;
                        for (field, field_ty) in &self.session.checked.world.struct_info(*id).fields
                        {
                            meter.work(1)?;
                            if text_eq(meter, field, &name.text)? {
                                found = Some(field_ty);
                                break;
                            }
                        }
                        let Some(field) = found else {
                            retire_ty(meter, &ty)?;
                            return Ok(None);
                        };
                        instantiate_owned_ty(meter, field, args)?
                    }
                    ast::ExprKind::Index { .. } => {
                        meter.lookup(4)?;
                        let kind = tables.index_kind.get(&expression).copied();
                        let Some((next, through_map)) = index_projection_in(meter, &ty, kind)?
                        else {
                            retire_ty(meter, &ty)?;
                            return Ok(None);
                        };
                        derived |= through_map;
                        next
                    }
                    _ => unreachable!("only field and index projections are queued"),
                };
                retire_ty(meter, &ty)?;
                ty = next;
            }
            meter.poll()?;
            Ok(Some((ty, derived)))
        })();
        finish_scalar_buffer(meter, projections, capacity, result)
    }

    pub(super) fn copy_ty(&self, ty: &Ty) -> Result<Ty, CompilerError> {
        copy_owned_ty(self.meter(), ty)
    }

    pub(super) fn option_ty(&self, ty: &Ty) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let mut arguments = Vec::new();
        let mut capacity = 0;
        let ty = copy_owned_ty(meter, ty)?;
        push_prepaid(meter, &mut arguments, &mut capacity, ty)?;
        admit_ty_vector_owner(meter, &arguments)?;
        meter.poll()?;
        Ok(Ty::Enum(self.session.checked.world.option, arguments))
    }

    pub(super) fn retire_map_place_projection(
        &self,
        projection: MapPlaceProjection,
    ) -> Result<(), CompilerError> {
        let meter = self.meter();
        let retirement = meter
            .poll()
            .and_then(|()| meter.work(AGGREGATE_RETIREMENT_WORK))
            .and_then(|()| retire_ty(meter, &projection.ty));
        drop(projection);
        retirement
    }

    pub(super) fn fn_at(&self, index: usize, offset: u32) -> Result<Option<FnId>, CompilerError> {
        let meter = self.meter();
        let module = module_id(index);
        let mut best: Option<(FnId, u32)> = None;
        for (item, info) in self.session.checked.world.fns.iter().enumerate() {
            meter.work(1)?;
            if info.module != module {
                continue;
            }
            let span = info.span;
            if span.start > offset || span.end < offset {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                let item = u32::try_from(item).map_err(|_| meter.overflow_error())?;
                best = Some((FnId(item), width));
            }
        }
        meter.poll()?;
        Ok(best.map(|(id, _)| id))
    }

    pub(super) fn show(&self, ty: &Ty) -> Result<String, CompilerError> {
        display_owned_type(ty, &self.session.checked.world, self.meter())
    }

    fn show_at(&self, index: usize, offset: u32, ty: &Ty) -> Result<String, CompilerError> {
        match self.fn_at(index, offset)? {
            Some(id) => self.show_fn(id, ty),
            None => self.show(ty),
        }
    }

    fn show_fn(&self, id: FnId, ty: &Ty) -> Result<String, CompilerError> {
        let info = self.session.checked.world.fn_info(id);
        display_owned_type(
            ty,
            &WithParams {
                names: &self.session.checked.world,
                params: &info.generic_names,
            },
            self.meter(),
        )
    }

    fn show_signature<'a>(
        &self,
        params: impl IntoIterator<Item = &'a Ty>,
        ret: &Ty,
        names: &dyn TypeNames,
    ) -> Result<String, CompilerError> {
        let meter = self.meter();
        let mut output = String::new();
        let mut capacity = 0;
        append_owned_text(meter, &mut output, &mut capacity, "fn(")?;
        for (index, ty) in params.into_iter().enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_owned_text(meter, &mut output, &mut capacity, ", ")?;
            }
            let shown = display_owned_type(ty, names, meter)?;
            append_temporary_text(meter, &mut output, &mut capacity, shown)?;
        }
        append_owned_text(meter, &mut output, &mut capacity, ")")?;
        meter.work(1)?;
        if !ret.is_unit() {
            append_owned_text(meter, &mut output, &mut capacity, " -> ")?;
            let shown = display_owned_type(ret, names, meter)?;
            append_temporary_text(meter, &mut output, &mut capacity, shown)?;
        }
        meter.poll()?;
        Ok(output)
    }

    fn show_target(&self, target: CallTarget) -> Result<Option<String>, CompilerError> {
        let world = &self.session.checked.world;
        let shown = match target {
            CallTarget::Fn(id) => {
                let info = world.fn_info(id);
                let names = WithParams {
                    names: world,
                    params: &info.generic_names,
                };
                self.show_signature(info.params.iter().map(|param| &param.ty), &info.ret, &names)?
            }
            CallTarget::StructCtor(id) | CallTarget::StructUpdate(id) => {
                let info = world.struct_info(id);
                admit_ty_container_owner(self.meter(), 1)?;
                let result = Ty::Struct(id, Vec::new());
                let shown =
                    self.show_signature(info.fields.iter().map(|(_, ty)| ty), &result, world)?;
                retire_ty(self.meter(), &result)?;
                shown
            }
            CallTarget::Variant(id, variant) => {
                let info = world.enum_info(id);
                self.meter().work(1)?;
                let Some((_, payload)) = info.variants.get(variant as usize) else {
                    return Err(self.meter().stop_error(CompilerError::Invalidated));
                };
                admit_ty_container_owner(self.meter(), 1)?;
                let result = Ty::Enum(id, Vec::new());
                let shown = self.show_signature(payload, &result, world)?;
                retire_ty(self.meter(), &result)?;
                shown
            }
            CallTarget::Builtin(id) => {
                let signature = world.builtin(id);
                self.show_signature(&signature.params, &signature.ret, world)?
            }
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => {
                let info = world.interface_info(interface);
                let requirement = &info.requirements[requirement as usize];
                let names = RequirementNames {
                    world,
                    interface: info,
                };
                self.show_signature(
                    requirement.params.iter().map(|param| &param.ty),
                    &requirement.ret,
                    &names,
                )?
            }
            CallTarget::Value => return Ok(None),
        };
        Ok(Some(shown))
    }

    pub(super) fn locate(&mut self, index: usize, span: Span) -> Result<Location, CompilerError> {
        let meter = self.request.control();
        meter.work(1)?;
        if span.start > span.end {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let (start, end) = if let Some(indices) = self.session.indices {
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
            let mut found = None;
            for (slot, (module, _)) in self.positions.iter().enumerate() {
                meter.work(1)?;
                if *module == index {
                    found = Some(slot);
                    break;
                }
            }
            let slot = match found {
                Some(slot) => slot,
                None => {
                    meter.work(1)?;
                    let source = self
                        .session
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
                    slot
                }
            };
            {
                let positions = &self.positions[slot].1;
                let start = positions
                    .at(meter, span.start, Columns::Scalar)?
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                let end = positions
                    .at(meter, span.end, Columns::Scalar)?
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                (start, end)
            }
        };
        admit_aggregate_owner(meter)?;
        let file = copy_owned_text(meter, &self.session.modules[index].path)?;
        meter.poll()?;
        Ok(Location {
            file,
            span,
            start,
            end,
        })
    }

    fn openable(
        &mut self,
        module: ModuleId,
        span: Span,
    ) -> Result<Option<Location>, CompilerError> {
        let Some(index) = self.session.module_index(module) else {
            return Ok(None);
        };
        self.request.control().work(1)?;
        if self.session.modules[index].is_standard() {
            return Ok(None);
        }
        self.locate(index, span).map(Some)
    }

    fn field_location(
        &mut self,
        id: StructId,
        field: u32,
    ) -> Result<Option<Location>, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.struct_info(id);
        let Some(index) = self.session.module_index(info.module) else {
            return Ok(None);
        };
        let module = &self.session.modules[index].lowered.module;
        for item in &module.items {
            meter.work(1)?;
            let ast::Item::Struct(definition) = item else {
                continue;
            };
            if !text_eq(meter, &definition.name.text, &info.name)? {
                continue;
            }
            meter.work(1)?;
            let Some(field) = definition.fields.get(field as usize) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            return self.locate(index, field.name.span).map(Some);
        }
        meter.poll()?;
        Ok(None)
    }

    fn render_effects(&self, set: &EffectSet) -> Result<Vec<String>, CompilerError> {
        let meter = self.meter();
        let mut names = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        for id in set.iter() {
            meter.work(1)?;
            let path = self.session.checked.world.effects.path(id);
            key_bytes = key_bytes
                .checked_add(u64_len(meter, path.len())?)
                .ok_or_else(|| meter.overflow_error())?;
            let name = copy_owned_text(meter, path)?;
            push_node(meter, &mut names, &mut capacity, name)?;
        }
        meter.sort(u64_len(meter, names.len())?, key_bytes)?;
        names.sort();
        dedup_sorted_texts(meter, names)
    }

    fn allowed_effects_at(
        &self,
        index: usize,
        offset: u32,
    ) -> Result<Option<Vec<String>>, CompilerError> {
        if let Some(id) = self.fn_at(index, offset)? {
            return self
                .render_effects(&self.session.checked.world.fn_info(id).declared_effects)
                .map(Some);
        }
        let module_id = module_id(index);
        let module = &self.session.modules[index].lowered.module;
        let meter = self.meter();
        let mut in_test = false;
        for info in &self.session.checked.world.tests {
            meter.work(1)?;
            if info.module == module_id {
                let span = module.expr(info.body).span;
                if span.start <= offset && offset <= span.end {
                    in_test = true;
                    break;
                }
            }
        }
        if !in_test {
            meter.poll()?;
            return Ok(None);
        }
        let mut all = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        for id in self.session.checked.world.effects.all() {
            meter.work(1)?;
            if !self.session.checked.world.effects.is_declared(id) {
                continue;
            }
            let path = self.session.checked.world.effects.path(id);
            key_bytes = key_bytes
                .checked_add(u64_len(meter, path.len())?)
                .ok_or_else(|| meter.overflow_error())?;
            let path = copy_owned_text(meter, path)?;
            push_node(meter, &mut all, &mut capacity, path)?;
        }
        meter.sort(u64_len(meter, all.len())?, key_bytes)?;
        all.sort();
        meter.poll()?;
        Ok(Some(all))
    }

    fn bare_variant_match(
        &self,
        module: ModuleId,
        name: &str,
    ) -> Result<VariantMatch, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let info = world.module(module);
        let mut found = None;
        meter.lookup(u64_len(meter, name.len())?)?;
        if let Some(candidates) = info.variants.get(name) {
            for candidate in candidates {
                meter.work(1)?;
                if found.is_some_and(|current| current != *candidate) {
                    return Ok(VariantMatch::Many);
                }
                found = Some(*candidate);
            }
        }
        for definition in info.types.values() {
            meter.work(1)?;
            let TypeDef::Enum(id) = definition else {
                continue;
            };
            let enum_info = world.enum_info(*id);
            if enum_info.module == module || enum_info.is_opaque {
                continue;
            }
            for (variant, (candidate, _)) in enum_info.variants.iter().enumerate() {
                meter.work(1)?;
                if !text_eq(meter, candidate, name)? {
                    continue;
                }
                let variant = u32::try_from(variant).map_err(|_| meter.overflow_error())?;
                let candidate = (*id, variant);
                if found.is_some_and(|current| current != candidate) {
                    return Ok(VariantMatch::Many);
                }
                found = Some(candidate);
                break;
            }
        }
        meter.lookup(u64_len(meter, name.len())?)?;
        if let Some(ValueDef::Variant(id, variant)) = world.prelude_values.get(name) {
            let enum_info = world.enum_info(*id);
            if !enum_info.is_opaque || enum_info.module == module {
                let candidate = (*id, *variant);
                if found.is_some_and(|current| current != candidate) {
                    return Ok(VariantMatch::Many);
                }
                found = Some(candidate);
            }
        }
        meter.poll()?;
        Ok(match found {
            Some((id, variant)) => VariantMatch::One(id, variant),
            None => VariantMatch::None,
        })
    }

    fn bare_variant(
        &self,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<(EnumId, u32)>, CompilerError> {
        Ok(match self.bare_variant_match(module, name)? {
            VariantMatch::One(id, variant) => Some((id, variant)),
            VariantMatch::None | VariantMatch::Many => None,
        })
    }

    /// `Enum.Variant`, with its labeled fields when the variant has labels.
    fn variant_heading(&self, id: EnumId, variant: u32) -> Result<String, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let info = world.enum_info(id);
        meter.work(1)?;
        let Some((name, payload)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let mut heading = format_owned_text(meter, format_args!("{}.{name}", info.name))?;
        let labels = info.variant_labels(variant);
        if labels.is_empty() {
            return Ok(heading);
        }
        let mut capacity = 0;
        append_owned_text(meter, &mut heading, &mut capacity, "(")?;
        for (index, (label, ty)) in labels.iter().zip(payload).enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_owned_text(meter, &mut heading, &mut capacity, ", ")?;
            }
            append_owned_text(meter, &mut heading, &mut capacity, label)?;
            append_owned_text(meter, &mut heading, &mut capacity, ": ")?;
            let shown = display_owned_type(ty, world, meter)?;
            append_temporary_text(meter, &mut heading, &mut capacity, shown)?;
        }
        append_owned_text(meter, &mut heading, &mut capacity, ")")?;
        meter.poll()?;
        Ok(heading)
    }

    fn show_variant(
        &self,
        id: EnumId,
        variant: u32,
        generic_result: bool,
    ) -> Result<String, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let info = world.enum_info(id);
        meter.work(1)?;
        let Some((_, payload)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let mut result = String::new();
        let mut result_capacity = 0;
        append_owned_text(meter, &mut result, &mut result_capacity, &info.name)?;
        if generic_result && info.generics != 0 {
            append_owned_text(meter, &mut result, &mut result_capacity, "<")?;
            for index in 0..info.generics {
                meter.work(1)?;
                if index != 0 {
                    append_owned_text(meter, &mut result, &mut result_capacity, ", ")?;
                }
                if let Some(name) = ["T", "U", "V", "W", "X", "Y", "Z"].get(index as usize) {
                    append_owned_text(meter, &mut result, &mut result_capacity, name)?;
                } else {
                    let name = format_owned_text(meter, format_args!("T{index}"))?;
                    append_temporary_text(meter, &mut result, &mut result_capacity, name)?;
                }
            }
            append_owned_text(meter, &mut result, &mut result_capacity, ">")?;
        }
        if payload.is_empty() {
            return Ok(result);
        }
        let mut output = String::new();
        let mut capacity = 0;
        append_owned_text(meter, &mut output, &mut capacity, "fn(")?;
        for (index, ty) in payload.iter().enumerate() {
            meter.work(1)?;
            if index != 0 {
                append_owned_text(meter, &mut output, &mut capacity, ", ")?;
            }
            let shown = display_owned_type(ty, world, meter)?;
            append_temporary_text(meter, &mut output, &mut capacity, shown)?;
        }
        append_owned_text(meter, &mut output, &mut capacity, ") -> ")?;
        append_temporary_text(meter, &mut output, &mut capacity, result)?;
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn variant_symbol(
        &mut self,
        name: &str,
        id: EnumId,
        variant: u32,
    ) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.enum_info(id);
        let ty = self.show_variant(id, variant, true)?;
        let callable = if info
            .variants
            .get(variant as usize)
            .is_some_and(|(_, payload)| !payload.is_empty())
        {
            Some(self.empty_callable(false, None)?)
        } else {
            None
        };
        let declared_at = self.openable(info.module, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_owned_text(meter, name)?,
            kind: SymbolKind::Variant,
            ty: Some(ty),
            assignable: false,
            required: Vec::new(),
            callable,
            declared_at,
        })
    }

    pub(super) fn value_symbol(
        &mut self,
        name: &str,
        definition: &ValueDef,
    ) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let (kind, ty, mut effects) = match definition {
            ValueDef::Fns(functions) if !functions.is_empty() => {
                meter.work(1)?;
                let id = functions[0];
                let info = world.fn_info(id);
                let names = WithParams {
                    names: world,
                    params: &info.generic_names,
                };
                (
                    SymbolKind::Function,
                    Some(self.show_signature(
                        info.params.iter().map(|parameter| &parameter.ty),
                        &info.ret,
                        &names,
                    )?),
                    self.render_effects(&info.declared_effects)?,
                )
            }
            ValueDef::Fns(_) => (SymbolKind::Function, None, Vec::new()),
            ValueDef::Const(id) => (
                SymbolKind::Constant,
                Some({
                    meter.work(1)?;
                    let ty = self
                        .session
                        .checked
                        .const_tys
                        .get(id.0 as usize)
                        .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                    self.show(ty)?
                }),
                Vec::new(),
            ),
            ValueDef::Variant(id, variant) => return self.variant_symbol(name, *id, *variant),
            ValueDef::Builtins(ids) => {
                meter.work(1)?;
                let shown = match ids.first() {
                    Some(id) => {
                        let signature = world.builtin(*id);
                        Some(self.show_signature(&signature.params, &signature.ret, world)?)
                    }
                    None => None,
                };
                (SymbolKind::Builtin, shown, Vec::new())
            }
        };
        let callable = match definition {
            ValueDef::Fns(functions) if functions.len() == 1 => {
                Some(self.function_facts(functions[0])?)
            }
            ValueDef::Fns(_) => Some(self.empty_callable(true, None)?),
            ValueDef::Builtins(ids) if ids.len() == 1 => {
                let facts = self.builtin_facts(ids[0])?;
                effects = copy_selected_texts(meter, facts.inferred.iter().map(String::as_str))?;
                Some(facts)
            }
            ValueDef::Builtins(_) => Some(self.empty_callable(true, None)?),
            ValueDef::Const(id) => {
                let ty = self
                    .session
                    .checked
                    .const_tys
                    .get(id.0 as usize)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                self.type_callable(ty)?
            }
            ValueDef::Variant(..) => return Err(meter.stop_error(CompilerError::Invalidated)),
        };
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_owned_text(meter, name)?,
            kind,
            ty,
            assignable: false,
            required: effects,
            callable,
            declared_at: None,
        })
    }

    fn function_value_symbol(
        &mut self,
        name: &str,
        functions: &[FnId],
    ) -> Result<Symbol, CompilerError> {
        self.request.control().work(1)?;
        let Some(id) = functions.first().copied() else {
            let meter = self.request.control();
            admit_aggregate_owner(meter)?;
            return Ok(Symbol {
                name: copy_owned_text(meter, name)?,
                kind: SymbolKind::Function,
                ty: None,
                assignable: false,
                required: Vec::new(),
                callable: Some(self.empty_callable(true, None)?),
                declared_at: None,
            });
        };
        let meter = self.request.control();
        let info = self.session.checked.world.fn_info(id);
        let names = WithParams {
            names: &self.session.checked.world,
            params: &info.generic_names,
        };
        let ty = self.show_signature(
            info.params.iter().map(|parameter| &parameter.ty),
            &info.ret,
            &names,
        )?;
        let effects = self.render_effects(&info.declared_effects)?;
        let callable = if functions.len() == 1 {
            self.function_facts(id)?
        } else {
            self.empty_callable(true, None)?
        };
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_owned_text(meter, name)?,
            kind: SymbolKind::Function,
            ty: Some(ty),
            assignable: false,
            required: effects,
            callable: Some(callable),
            declared_at: None,
        })
    }

    pub(super) fn type_symbol(
        &mut self,
        name: &str,
        definition: TypeDef,
    ) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let (kind, module, span) = match definition {
            TypeDef::Struct(id) => {
                let info = world.struct_info(id);
                (SymbolKind::Struct, info.module, info.span)
            }
            TypeDef::Enum(id) => {
                let info = world.enum_info(id);
                (SymbolKind::Enum, info.module, info.span)
            }
        };
        let declared_at = self.openable(module, span)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_owned_text(meter, name)?,
            kind,
            ty: None,
            assignable: false,
            required: Vec::new(),
            callable: None,
            declared_at,
        })
    }

    pub(super) fn function_member(&mut self, id: FnId) -> Result<Symbol, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.fn_info(id);
        let names = WithParams {
            names: &self.session.checked.world,
            params: &info.generic_names,
        };
        let ty = self.show_signature(
            info.params.iter().map(|parameter| &parameter.ty),
            &info.ret,
            &names,
        )?;
        let effects = self.render_effects(&info.declared_effects)?;
        let callable = self.function_facts(id)?;
        let declared_at = self.openable(info.module, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(Symbol {
            name: copy_owned_text(meter, &info.name)?,
            kind: SymbolKind::Function,
            ty: Some(ty),
            assignable: false,
            required: effects,
            callable: Some(callable),
            declared_at,
        })
    }

    pub(super) fn append_fields(
        &mut self,
        module: ModuleId,
        receiver: &Ty,
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let Ty::Struct(id, args) = receiver else {
            return Ok(());
        };
        let meter = self.request.control();
        let info = self.session.checked.world.struct_info(*id);
        if info.is_opaque && info.module != module {
            return Ok(());
        }
        for (name, field) in &info.fields {
            meter.work(1)?;
            let ty = instantiate_owned_ty(meter, field, args)?;
            let callable = self.type_callable(&ty)?;
            let shown = self.show(&ty)?;
            retire_ty(meter, &ty)?;
            admit_aggregate_owner(meter)?;
            let symbol = Symbol {
                name: copy_owned_text(meter, name)?,
                kind: SymbolKind::Binding,
                ty: Some(shown),
                assignable: false,
                required: Vec::new(),
                callable,
                declared_at: None,
            };
            push_prepaid(meter, output, capacity, symbol)?;
        }
        meter.poll()
    }

    pub(super) fn visible_binding(
        &self,
        index: usize,
        name: &str,
        at: u32,
    ) -> Result<bool, CompilerError> {
        let meter = self.meter();
        for binding in &self.session.checked.module_tables[index].bindings {
            meter.work(1)?;
            if text_eq(meter, &binding.name, name)?
                && binding.visible_from <= at
                && binding.over.start <= at
                && at <= binding.over.end
            {
                return Ok(true);
            }
        }
        meter.poll()?;
        Ok(false)
    }

    fn declared_type(
        &self,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<TypeDef>, CompilerError> {
        let meter = self.meter();
        let info = self.session.checked.world.module(module);
        meter.lookup(u64_len(meter, name.len())?)?;
        let Some(definition) = info.types.get(name).copied() else {
            return Ok(None);
        };
        meter.work(2)?;
        let owner = match definition {
            TypeDef::Struct(id) => self.session.checked.world.struct_info(id).module,
            TypeDef::Enum(id) => self.session.checked.world.enum_info(id).module,
        };
        meter.poll()?;
        Ok((owner == module).then_some(definition))
    }

    fn generic_args(&self, count: u32) -> Result<Vec<Ty>, CompilerError> {
        let meter = self.meter();
        let mut args = Vec::new();
        let mut capacity = 0;
        for index in 0..count {
            meter.work(1)?;
            admit_ty_container_owner(meter, 0)?;
            push_prepaid(meter, &mut args, &mut capacity, Ty::Var(index))?;
        }
        meter.poll()?;
        Ok(args)
    }

    fn boxed_ty(&self, value: Ty) -> Result<Box<Ty>, CompilerError> {
        let meter = self.meter();
        meter.work(AGGREGATE_RETIREMENT_WORK)?;
        meter.storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        crate::compiler_control::allocation::prepare_box(meter).map(|slot| slot.write(value))
    }

    fn struct_value_ty(&self, id: StructId) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let info = self.session.checked.world.struct_info(id);
        let args = self.generic_args(info.generics)?;
        let mut fields = Vec::new();
        let mut capacity = 0;
        for (_, field) in &info.fields {
            meter.work(1)?;
            let field = instantiate_owned_ty(meter, field, &args)?;
            push_prepaid(meter, &mut fields, &mut capacity, field)?;
        }
        admit_ty_vector_owner(meter, &args)?;
        let result = Ty::Struct(id, args);
        let result = self.boxed_ty(result)?;
        admit_ty_vector_owner(meter, &fields)?;
        meter.poll()?;
        Ok(Ty::Fn(fields, result, Row::free()))
    }

    fn variant_value_ty(&self, id: EnumId, variant: u32) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let info = self.session.checked.world.enum_info(id);
        let args = self.generic_args(info.generics)?;
        meter.work(1)?;
        let Some((_, source)) = info.variants.get(variant as usize) else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        let mut payload = Vec::new();
        let mut capacity = 0;
        for ty in source {
            meter.work(1)?;
            let ty = instantiate_owned_ty(meter, ty, &args)?;
            push_prepaid(meter, &mut payload, &mut capacity, ty)?;
        }
        admit_ty_vector_owner(meter, &args)?;
        let result = Ty::Enum(id, args);
        if payload.is_empty() {
            meter.poll()?;
            return Ok(result);
        }
        let result = self.boxed_ty(result)?;
        admit_ty_vector_owner(meter, &payload)?;
        meter.poll()?;
        Ok(Ty::Fn(payload, result, Row::free()))
    }

    pub(super) fn qualifier_value_types(
        &self,
        index: usize,
        qualifier: &MemberQualifier,
    ) -> Result<Vec<Ty>, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let current = module_id(index);
        let mut output = Vec::new();
        let mut capacity = 0;
        match &qualifier.module {
            None => {
                if self.visible_binding(index, &qualifier.name, qualifier.at)? {
                    return Ok(output);
                }
                let variant = self.bare_variant_match(current, &qualifier.name)?;
                if matches!(variant, VariantMatch::Many) {
                    return Ok(output);
                }
                meter.lookup(u64_len(meter, qualifier.name.len())?)?;
                if let Some(TypeDef::Struct(id)) = world.module(current).types.get(&qualifier.name)
                {
                    let info = world.struct_info(*id);
                    if info.module == current || info.is_pub && !info.is_opaque {
                        let ty = self.struct_value_ty(*id)?;
                        push_prepaid(meter, &mut output, &mut capacity, ty)?;
                    }
                }
                if let VariantMatch::One(id, variant) = variant {
                    let info = world.enum_info(id);
                    if info.module == current || info.is_pub && !info.is_opaque {
                        let ty = self.variant_value_ty(id, variant)?;
                        push_prepaid(meter, &mut output, &mut capacity, ty)?;
                    }
                }
            }
            Some(alias) => {
                let module = world.module(current);
                meter.lookup(u64_len(meter, alias.len())?)?;
                if self.visible_binding(index, alias, qualifier.module_at)?
                    || module.values.contains_key(alias)
                {
                    return Ok(output);
                }
                meter.lookup(u64_len(meter, alias.len())?)?;
                let Some(target) = module.imports.get(alias) else {
                    return Ok(output);
                };
                let Some(TypeDef::Struct(id)) = self.declared_type(*target, &qualifier.name)?
                else {
                    return Ok(output);
                };
                let info = world.struct_info(id);
                if info.is_pub && !info.is_opaque {
                    let ty = self.struct_value_ty(id)?;
                    push_prepaid(meter, &mut output, &mut capacity, ty)?;
                }
            }
        }
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn append_qualifier_candidates(
        &mut self,
        index: usize,
        qualifier: &MemberQualifier,
        offset: u32,
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<bool, CompilerError> {
        let meter = self.request.control();
        let types = self.qualifier_value_types(index, qualifier)?;
        let result = (|| {
            if types.is_empty() {
                return Ok(false);
            }
            let caller_bounds = match self.fn_at(index, offset)? {
                Some(id) => {
                    meter.work(1)?;
                    self.session.checked.world.fn_info(id).bounds.as_slice()
                }
                None => &[],
            };
            for ty in &types {
                meter.work(1)?;
                self.append_ufcs_candidates(
                    module_id(index),
                    DotReceiver {
                        ty,
                        usage: ReceiverUse::Read,
                    },
                    caller_bounds,
                    output,
                    capacity,
                )?;
            }
            Ok(true)
        })();
        let has_shell = !types.is_empty();
        finish_collection(meter, types, has_shell, result, retire_ty)
    }

    pub(super) fn ufcs_names(
        &self,
        module: ModuleId,
        receiver: &Ty,
    ) -> Result<Vec<String>, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let mut names = HashSet::new();
        let mut names_capacity = 0;
        for (name, definition) in &world.module(module).values {
            meter.work(1)?;
            if !definition.fns().is_empty() {
                insert_text(meter, &mut names, &mut names_capacity, name)?;
            }
        }
        let home = match receiver {
            Ty::Struct(id, _) => Some(world.struct_info(*id).module),
            Ty::Enum(id, _) => Some(world.enum_info(*id).module),
            _ => None,
        };
        if let Some(home) = home
            && home != module
        {
            for (name, definition) in &world.module(home).values {
                meter.work(1)?;
                let mut visible = false;
                for id in definition.fns() {
                    meter.work(1)?;
                    if world.fn_info(*id).is_pub {
                        visible = true;
                        break;
                    }
                }
                if visible {
                    insert_text(meter, &mut names, &mut names_capacity, name)?;
                }
            }
        }
        for name in world.prelude_fns.keys() {
            meter.work(1)?;
            insert_text(meter, &mut names, &mut names_capacity, name)?;
        }
        for (name, definition) in &world.prelude_values {
            meter.work(1)?;
            if matches!(definition, ValueDef::Builtins(functions) if !functions.is_empty()) {
                insert_text(meter, &mut names, &mut names_capacity, name)?;
            }
        }
        let mut output = Vec::new();
        let mut capacity = 0;
        let mut key_bytes = 0u64;
        retire_collection(
            meter,
            names.into_iter(),
            names_capacity != 0,
            |meter, name| {
                meter.work(1)?;
                key_bytes = key_bytes
                    .checked_add(u64_len(meter, name.len())?)
                    .ok_or_else(|| meter.overflow_error())?;
                push_prepaid(meter, &mut output, &mut capacity, name)
            },
        )?;
        meter.sort(u64_len(meter, output.len())?, key_bytes)?;
        output.sort();
        meter.poll()?;
        Ok(output)
    }

    pub(super) fn module_members(
        &mut self,
        target: ModuleId,
        types_only: bool,
    ) -> Result<Vec<Symbol>, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let module = world.module(target);
        let mut output = Vec::new();
        let mut capacity = 0;
        for (name, definition) in &module.types {
            meter.work(1)?;
            if self.declared_type(target, name)? != Some(*definition) {
                continue;
            }
            let visible = match definition {
                TypeDef::Struct(id) => world.struct_info(*id).is_pub,
                TypeDef::Enum(id) => world.enum_info(*id).is_pub,
            };
            if visible && !crate::check::world::is_anonymous(name) {
                let symbol = self.type_symbol(name, *definition)?;
                push_prepaid(meter, &mut output, &mut capacity, symbol)?;
            }
        }
        if !types_only {
            for (name, definition) in &module.values {
                meter.work(1)?;
                if crate::check::world::is_anonymous(name) {
                    continue;
                }
                let symbol = match definition {
                    ValueDef::Fns(functions) => {
                        let mut visible = None;
                        for id in functions {
                            meter.work(1)?;
                            if world.fn_info(*id).is_pub {
                                visible = Some(*id);
                                break;
                            }
                        }
                        visible
                            .map(|id| -> Result<Symbol, CompilerError> {
                                let mut symbol = self.function_member(id)?;
                                if functions.len() != 1 {
                                    let facts = symbol.callable.take().ok_or_else(|| {
                                        meter.stop_error(CompilerError::Invalidated)
                                    })?;
                                    super::retirement::retire_callable(meter, &facts)?;
                                    symbol.callable = Some(self.empty_callable(true, None)?);
                                }
                                Ok(symbol)
                            })
                            .transpose()?
                    }
                    ValueDef::Const(id) if world.const_info(*id).is_pub => {
                        Some(self.value_symbol(name, definition)?)
                    }
                    ValueDef::Variant(id, _)
                        if {
                            let info = world.enum_info(*id);
                            info.is_pub && !info.is_opaque
                        } =>
                    {
                        Some(self.value_symbol(name, definition)?)
                    }
                    ValueDef::Builtins(_) | ValueDef::Const(_) | ValueDef::Variant(_, _) => None,
                };
                if let Some(symbol) = symbol {
                    push_prepaid(meter, &mut output, &mut capacity, symbol)?;
                }
            }
        }
        let output = dedup_symbols(meter, output)?;
        sort_symbols(meter, output)
    }

    pub(super) fn append_dot_candidates(
        &mut self,
        module: ModuleId,
        name: &str,
        receiver: DotReceiver<'_>,
        caller_bounds: &[TraitSet],
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let found = world.ufcs_candidates_for_use_in(
            module,
            name,
            receiver.ty,
            receiver.usage,
            caller_bounds,
            meter,
        )?;
        found.use_in(meter, |found| {
            if !found.functions().is_empty() {
                for &id in found.functions() {
                    meter.work(1)?;
                    let symbol = self.function_member(id)?;
                    push_prepaid(meter, output, capacity, symbol)?;
                }
                return Ok(());
            }
            for &id in found.builtins() {
                meter.work(1)?;
                let signature = world.builtin(id);
                let ty = self.show_signature(&signature.params, &signature.ret, world)?;
                let callable = self.builtin_facts(id)?;
                let required =
                    copy_selected_texts(meter, callable.inferred.iter().map(String::as_str))?;
                admit_aggregate_owner(meter)?;
                let symbol = Symbol {
                    name: copy_owned_text(meter, name)?,
                    kind: SymbolKind::Builtin,
                    ty: Some(ty),
                    assignable: false,
                    required,
                    callable: Some(callable),
                    declared_at: None,
                };
                push_prepaid(meter, output, capacity, symbol)?;
            }
            meter.poll()
        })
    }

    pub(super) fn append_ufcs_candidates(
        &mut self,
        module: ModuleId,
        receiver: DotReceiver<'_>,
        caller_bounds: &[TraitSet],
        output: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let names = self.ufcs_names(module, receiver.ty)?;
        let result = (|| {
            for name in &names {
                meter.work(1)?;
                self.append_dot_candidates(
                    module,
                    name,
                    DotReceiver {
                        ty: receiver.ty,
                        usage: receiver.usage,
                    },
                    caller_bounds,
                    output,
                    capacity,
                )?;
            }
            meter.poll()
        })();
        let has_shell = !names.is_empty();
        finish_collection(meter, names, has_shell, result, |meter, text| {
            retire_text(meter, text)
        })
    }

    fn symbols_at(&mut self, index: usize, offset: u32) -> Result<Vec<Symbol>, CompilerError> {
        let meter = self.request.control();
        let module = module_id(index);
        let tables = &self.session.checked.module_tables[index];
        let mut visible = Vec::new();
        let mut visible_capacity = 0;
        for binding in &tables.bindings {
            meter.work(1)?;
            if binding.name != "_"
                && binding.over.start <= offset
                && offset <= binding.over.end
                && binding.visible_from <= offset
            {
                push_slot(meter, &mut visible, &mut visible_capacity, binding)?;
            }
        }
        meter.sort(
            u64_len(meter, visible.len())?,
            u64_len(meter, visible.len())?
                .checked_mul(4)
                .ok_or_else(|| meter.overflow_error())?,
        )?;
        visible.sort_by_key(|binding| binding.over.end - binding.over.start);

        let mut output = Vec::new();
        let mut output_capacity = 0;
        for binding in &visible {
            meter.work(1)?;
            let callable = self.type_callable(&binding.ty)?;
            let ty = self.show(&binding.ty)?;
            let declared_at = self.locate(index, binding.decl)?;
            admit_aggregate_owner(meter)?;
            let symbol = Symbol {
                name: copy_owned_text(meter, &binding.name)?,
                kind: if binding.is_param {
                    SymbolKind::Parameter
                } else {
                    SymbolKind::Binding
                },
                ty: Some(ty),
                assignable: binding.assignable,
                required: Vec::new(),
                callable,
                declared_at: Some(declared_at),
            };
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        retire_scalar_collection(meter, &visible)?;
        let info = self.session.checked.world.module(module);
        for (name, definition) in &info.values {
            meter.work(1)?;
            if crate::check::world::is_anonymous(name) {
                continue;
            }
            let symbol = self.value_symbol(name, definition)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }

        let mut variant_names = Vec::new();
        let mut variant_capacity = 0;
        let mut variant_key_bytes = 0u64;
        for name in info.variants.keys() {
            meter.work(1)?;
            variant_key_bytes = variant_key_bytes
                .checked_add(u64_len(meter, name.len())?)
                .ok_or_else(|| meter.overflow_error())?;
            push_slot(
                meter,
                &mut variant_names,
                &mut variant_capacity,
                name.as_str(),
            )?;
        }
        for (name, definition) in &self.session.checked.world.prelude_values {
            meter.work(1)?;
            if matches!(definition, ValueDef::Variant(_, _)) {
                variant_key_bytes = variant_key_bytes
                    .checked_add(u64_len(meter, name.len())?)
                    .ok_or_else(|| meter.overflow_error())?;
                push_slot(
                    meter,
                    &mut variant_names,
                    &mut variant_capacity,
                    name.as_str(),
                )?;
            }
        }
        meter.sort(u64_len(meter, variant_names.len())?, variant_key_bytes)?;
        variant_names.sort();
        let mut previous = None;
        for name in &variant_names {
            meter.work(1)?;
            if let Some(previous) = previous
                && text_eq(meter, previous, name)?
            {
                continue;
            }
            previous = Some(*name);
            let symbol = match self.bare_variant(module, name)? {
                Some((id, variant)) => self.variant_symbol(name, id, variant)?,
                None => {
                    admit_aggregate_owner(meter)?;
                    Symbol {
                        name: copy_owned_text(meter, name)?,
                        kind: SymbolKind::Variant,
                        ty: None,
                        assignable: false,
                        required: Vec::new(),
                        callable: None,
                        declared_at: None,
                    }
                }
            };
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        retire_scalar_collection(meter, &variant_names)?;
        for (name, definition) in &self.session.checked.world.prelude_values {
            meter.work(1)?;
            if matches!(definition, ValueDef::Variant(_, _)) {
                continue;
            }
            let symbol = self.value_symbol(name, definition)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for (name, functions) in &self.session.checked.world.prelude_fns {
            meter.work(1)?;
            let symbol = self.function_value_symbol(name, functions)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for (name, definition) in &info.types {
            meter.work(1)?;
            if crate::check::world::is_anonymous(name) {
                continue;
            }
            let symbol = self.type_symbol(name, *definition)?;
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for name in crate::check::world::RESERVED_TYPE_NAMES {
            meter.work(1)?;
            admit_aggregate_owner(meter)?;
            let symbol = Symbol {
                name: copy_owned_text(meter, name)?,
                kind: if matches!(*name, "Option" | "Result" | "ParseError" | "Desc") {
                    SymbolKind::Enum
                } else {
                    SymbolKind::Struct
                },
                ty: None,
                assignable: false,
                required: Vec::new(),
                callable: None,
                declared_at: None,
            };
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        for name in info.imports.keys() {
            meter.work(1)?;
            admit_aggregate_owner(meter)?;
            let symbol = Symbol {
                name: copy_owned_text(meter, name)?,
                kind: SymbolKind::Module,
                ty: None,
                assignable: false,
                required: Vec::new(),
                callable: None,
                declared_at: None,
            };
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)?;
        }
        let output = dedup_symbols(meter, output)?;
        sort_symbols(meter, output)
    }

    fn function_ty<'a>(
        &self,
        params: impl IntoIterator<Item = &'a Ty>,
        ret: &Ty,
        row: Row,
    ) -> Result<Ty, CompilerError> {
        let meter = self.meter();
        let mut copied = Vec::new();
        let mut capacity = 0;
        for parameter in params {
            meter.work(1)?;
            let parameter = copy_owned_ty(meter, parameter)?;
            push_prepaid(meter, &mut copied, &mut capacity, parameter)?;
        }
        let ret = copy_owned_ty(meter, ret)?;
        let ret = self.boxed_ty(ret)?;
        admit_ty_vector_owner(meter, &copied)?;
        meter.poll()?;
        Ok(Ty::Fn(copied, ret, row))
    }

    fn lookup_ty(&self, index: usize, symbol: &Symbol) -> Result<Option<Ty>, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let found = match symbol.kind {
            SymbolKind::Binding | SymbolKind::Parameter => {
                let Some(at) = symbol.declared_at.as_ref() else {
                    return Ok(None);
                };
                let Some(module) = self.index_of(&at.file)? else {
                    return Ok(None);
                };
                let mut found = None;
                for binding in &self.session.checked.module_tables[module].bindings {
                    meter.work(1)?;
                    if binding.decl == at.span {
                        found = Some(copy_owned_ty(meter, &binding.ty)?);
                        break;
                    }
                }
                found
            }
            SymbolKind::Function => {
                let mut found = None;
                for function in &world.fns {
                    meter.work(1)?;
                    if text_eq(meter, &function.name, &symbol.name)? {
                        found = Some(self.function_ty(
                            function.params.iter().map(|parameter| &parameter.ty),
                            &function.ret,
                            Row::Uses(world.declared_row_in(meter, &function.declared_effects)?),
                        )?);
                        break;
                    }
                }
                found
            }
            SymbolKind::Constant => {
                let mut found = None;
                for (position, constant) in world.consts.iter().enumerate() {
                    meter.work(1)?;
                    if text_eq(meter, &constant.name, &symbol.name)? {
                        meter.work(1)?;
                        let Some(ty) = self.session.checked.const_tys.get(position) else {
                            return Err(meter.stop_error(CompilerError::Invalidated));
                        };
                        found = Some(copy_owned_ty(meter, ty)?);
                        break;
                    }
                }
                found
            }
            SymbolKind::Variant => {
                let Some((id, variant)) = self.bare_variant(module_id(index), &symbol.name)? else {
                    return Ok(None);
                };
                let info = world.enum_info(id);
                let mut args = Vec::new();
                let mut args_capacity = 0;
                for parameter in 0..info.generics {
                    meter.work(1)?;
                    admit_ty_container_owner(meter, 0)?;
                    push_prepaid(meter, &mut args, &mut args_capacity, Ty::Param(parameter))?;
                }
                admit_ty_vector_owner(meter, &args)?;
                let result = Ty::Enum(id, args);
                meter.work(1)?;
                let Some((_, payload)) = info.variants.get(variant as usize) else {
                    return Err(meter.stop_error(CompilerError::Invalidated));
                };
                if payload.is_empty() {
                    Some(result)
                } else {
                    let function = self.function_ty(payload, &result, Row::free())?;
                    retire_ty(meter, &result)?;
                    Some(function)
                }
            }
            SymbolKind::Builtin | SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Module => {
                None
            }
        };
        meter.poll()?;
        Ok(found)
    }

    fn rank_fits(
        &self,
        index: usize,
        expected: &Ty,
        in_scope: &[Symbol],
        allowed: &[String],
        enclosing: Option<FnId>,
    ) -> Result<Vec<Fit>, CompilerError> {
        use crate::check::hole_fits::{Candidate, HoleFits, Kind};

        let meter = self.meter();
        let itself = enclosing.map(|id| self.session.checked.world.fn_info(id).name.as_str());
        let mut ranked = HoleFits::new_in(meter, expected, allowed, itself)?;
        for (candidate, symbol) in in_scope.iter().enumerate() {
            meter.work(1)?;
            if symbol.ty.is_none() || !ranked.accepts_in(meter, &symbol.name, &symbol.required)? {
                continue;
            }
            let Some(ty) = self.lookup_ty(index, symbol)? else {
                continue;
            };
            let retirement = type_retirement_work(meter, &ty, None)?;
            ranked.consider_in(
                meter,
                Candidate {
                    index: candidate,
                    name: &symbol.name,
                    ty,
                    effects: &symbol.required,
                },
            )?;
            meter.work(retirement)?;
        }
        let choices = ranked.finish_in(meter)?;
        let mut choices = crate::check::hole_fits::prepare_choice_text_transfer(meter, choices)?;
        let mut output = Vec::new();
        let mut capacity = 0;
        while choices.len() != 0 {
            meter.work(1)?;
            let choice = choices
                .next()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            let Some(symbol) = in_scope.get(choice.candidate) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            let Some(ty) = symbol.ty.as_deref() else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            admit_aggregate_owner(meter)?;
            let fit = Fit {
                text: choice.text,
                kind: match choice.kind {
                    Kind::Exact => "exact",
                    Kind::Refine => "refine",
                },
                ty: copy_owned_text(meter, ty)?,
                required: copy_selected_texts(meter, symbol.required.iter().map(String::as_str))?,
                callable: symbol
                    .callable
                    .as_ref()
                    .map(|facts| copy_callable_facts(meter, facts))
                    .transpose()?,
            };
            push_prepaid(meter, &mut output, &mut capacity, fit)?;
        }
        drop(choices);
        meter.poll()?;
        Ok(output)
    }

    fn describe_hole(
        &mut self,
        index: usize,
        hole: &crate::check::Hole,
    ) -> Result<HoleAt, CompilerError> {
        let meter = self.request.control();
        let offset = hole.span.start;
        let allowed_effects = self.allowed_effects_at(index, offset)?.unwrap_or_default();
        let in_scope = self.symbols_at(index, offset)?;
        let enclosing = self.fn_at(index, offset)?;
        let fits = self.rank_fits(index, &hole.ty, &in_scope, &allowed_effects, enclosing)?;
        let at = self.locate(index, hole.span)?;
        let expected = self.hole_text(hole)?;
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(HoleAt {
            at,
            expected,
            allowed_effects,
            in_scope,
            fits,
        })
    }

    fn hole_text(&self, hole: &crate::check::Hole) -> Result<String, CompilerError> {
        copy_owned_text(self.meter(), hole.expected.as_deref().unwrap_or("_"))
    }

    /// The expected type of the hole at `offset`, without ranking its fits.
    pub(super) fn written_hole_type(
        &mut self,
        file: &str,
        offset: u32,
    ) -> Result<Option<String>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        for hole in &self.session.checked.module_tables[index].holes {
            meter.work(1)?;
            if hole.span.start <= offset && offset <= hole.span.end {
                return self.hole_text(hole).map(Some);
            }
        }
        meter.poll()?;
        Ok(None)
    }

    pub(super) fn written_hole(
        &mut self,
        file: &str,
        offset: u32,
    ) -> Result<Option<(HoleAt, Ty)>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        let mut found = None;
        for hole in &self.session.checked.module_tables[index].holes {
            meter.work(1)?;
            if hole.span.start <= offset && offset <= hole.span.end {
                found = Some(hole);
                break;
            }
        }
        let Some(hole) = found else {
            meter.poll()?;
            return Ok(None);
        };
        let ty = copy_owned_ty(meter, &hole.ty)?;
        let described = self.describe_hole(index, hole)?;
        meter.poll()?;
        Ok(Some((described, ty)))
    }

    fn fn_definition(&mut self, id: FnId) -> Result<Definition, CompilerError> {
        let meter = self.request.control();
        let info = self.session.checked.world.fn_info(id);
        let names = WithParams {
            names: &self.session.checked.world,
            params: &info.generic_names,
        };
        let what = format_owned_text(meter, format_args!("fn {}", info.name))?;
        let signature = self.show_signature(
            info.params.iter().map(|parameter| &parameter.ty),
            &info.ret,
            &names,
        )?;
        let docs = copy_owned_text(meter, &info.docs)?;
        let at = self.openable(info.module, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(Definition {
            what,
            signature,
            docs,
            at,
        })
    }

    fn named_definition(
        &mut self,
        index: usize,
        name: &str,
    ) -> Result<Option<Definition>, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let module = world.module(module_id(index));
        meter.lookup(u64_len(meter, name.len())?)?;
        let definition = match module.values.get(name) {
            Some(definition) => definition,
            None => {
                meter.lookup(u64_len(meter, name.len())?)?;
                let Some(definition) = world.prelude_values.get(name) else {
                    return Ok(None);
                };
                definition
            }
        };
        meter.work(1)?;
        let Some(id) = definition
            .sole_fn()
            .or_else(|| definition.fns().first().copied())
        else {
            return Ok(None);
        };
        self.fn_definition(id).map(Some)
    }

    fn referenced_types(&self, ty: &Ty) -> Result<Vec<StructId>, CompilerError> {
        let meter = self.meter();
        let mut output = Vec::new();
        let mut output_capacity = 0;
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        let mut seen = HashSet::new();
        let mut seen_capacity = 0;
        push_slot(meter, &mut pending, &mut pending_capacity, ty)?;
        while let Some(ty) = pop_slot(meter, &mut pending)? {
            meter.work(1)?;
            match ty {
                Ty::Struct(id, args) => {
                    meter.lookup(4)?;
                    if !seen.contains(&id.0) {
                        let required = seen
                            .len()
                            .checked_add(1)
                            .ok_or_else(|| meter.overflow_error())?;
                        admit_collection_growth(meter, seen_capacity, required)?;
                        meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
                        reserve_set(meter, &mut seen, &mut seen_capacity, required)?;
                        meter.nodes(1)?;
                        meter.work(1)?;
                        seen.insert(id.0);
                        push_slot(meter, &mut output, &mut output_capacity, *id)?;
                    }
                    for argument in args.iter().rev() {
                        push_slot(meter, &mut pending, &mut pending_capacity, argument)?;
                    }
                }
                Ty::List(inner)
                | Ty::Set(inner)
                | Ty::Deque(inner)
                | Ty::Heap(inner)
                | Ty::Task(inner)
                | Ty::Chan(inner) => {
                    push_slot(meter, &mut pending, &mut pending_capacity, inner.as_ref())?;
                }
                Ty::Map(key, value) => {
                    push_slot(meter, &mut pending, &mut pending_capacity, value.as_ref())?;
                    push_slot(meter, &mut pending, &mut pending_capacity, key.as_ref())?;
                }
                Ty::Tuple(items) | Ty::Enum(_, items) => {
                    for item in items.iter().rev() {
                        push_slot(meter, &mut pending, &mut pending_capacity, item)?;
                    }
                }
                Ty::Fn(params, ret, _) => {
                    push_slot(meter, &mut pending, &mut pending_capacity, ret.as_ref())?;
                    for parameter in params.iter().rev() {
                        push_slot(meter, &mut pending, &mut pending_capacity, parameter)?;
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
        }
        retire_collection(
            meter,
            std::iter::empty::<()>(),
            pending_capacity != 0,
            |_, _| Ok(()),
        )?;
        retire_hash_set_structure(meter, seen_capacity, seen.len())?;
        meter.poll()?;
        Ok(output)
    }

    fn push_type_definitions(
        &mut self,
        observer: ModuleId,
        root: StructId,
        output: &mut Vec<Definition>,
        output_capacity: &mut u64,
        seen: &mut HashSet<u32>,
        seen_capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let meter = self.request.control();
        let mut pending = Vec::new();
        let mut pending_capacity = 0;
        push_slot(meter, &mut pending, &mut pending_capacity, root)?;
        while let Some(id) = pop_slot(meter, &mut pending)? {
            meter.work(1)?;
            meter.lookup(4)?;
            if seen.contains(&id.0) {
                continue;
            }
            let required = seen
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, *seen_capacity, required)?;
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(meter, seen, seen_capacity, required)?;
            meter.nodes(1)?;
            meter.work(1)?;
            seen.insert(id.0);
            let info = self.session.checked.world.struct_info(id);
            let sealed = info.is_opaque && info.module != observer;
            let what = format_owned_text(
                meter,
                format_args!(
                    "{}{} {}",
                    if info.is_opaque { "opaque " } else { "" },
                    if info.is_resource {
                        "resource"
                    } else {
                        "struct"
                    },
                    info.name
                ),
            )?;
            let mut signature = String::new();
            let mut signature_capacity = 0;
            let mut nested = Vec::new();
            let mut nested_capacity = 0;
            if !sealed {
                append_owned_text(meter, &mut signature, &mut signature_capacity, "{\n")?;
                for (index, (name, ty)) in info.fields.iter().enumerate() {
                    meter.work(1)?;
                    if index != 0 {
                        append_owned_text(meter, &mut signature, &mut signature_capacity, "\n")?;
                    }
                    append_owned_text(meter, &mut signature, &mut signature_capacity, "    ")?;
                    append_owned_text(meter, &mut signature, &mut signature_capacity, name)?;
                    append_owned_text(meter, &mut signature, &mut signature_capacity, ": ")?;
                    let shown = self.show(ty)?;
                    append_temporary_text(meter, &mut signature, &mut signature_capacity, shown)?;
                    let referenced = self.referenced_types(ty)?;
                    for nested_id in &referenced {
                        push_slot(meter, &mut nested, &mut nested_capacity, *nested_id)?;
                    }
                    retire_scalar_collection(meter, &referenced)?;
                }
                append_owned_text(meter, &mut signature, &mut signature_capacity, "\n}")?;
            }
            let docs = copy_owned_text(meter, &info.docs)?;
            let at = self.openable(info.module, info.name_span)?;
            admit_aggregate_owner(meter)?;
            push_prepaid(
                meter,
                output,
                output_capacity,
                Definition {
                    what,
                    signature,
                    docs,
                    at,
                },
            )?;
            for nested in nested.iter().rev() {
                push_slot(meter, &mut pending, &mut pending_capacity, *nested)?;
            }
            retire_scalar_collection(meter, &nested)?;
        }
        retire_collection(
            meter,
            std::iter::empty::<()>(),
            pending_capacity != 0,
            |_, _| Ok(()),
        )?;
        meter.poll()
    }

    fn written_context(
        &mut self,
        file: &str,
        offset: u32,
        revision: u64,
    ) -> Result<Option<HoleContext>, CompilerError> {
        let meter = self.request.control();
        let Some(index) = self.index_of(file)? else {
            return Ok(None);
        };
        let Some((hole, ty)) = self.written_hole(file, offset)? else {
            return Ok(None);
        };
        let enclosing = match self.fn_at(index, offset)? {
            Some(id) => Some(self.fn_definition(id)?),
            None => None,
        };
        let mut related = Vec::new();
        let mut related_capacity = 0;
        let mut seen_types = HashSet::new();
        let mut seen_types_capacity = 0;
        let referenced = self.referenced_types(&ty)?;
        for id in &referenced {
            meter.work(1)?;
            self.push_type_definitions(
                module_id(index),
                *id,
                &mut related,
                &mut related_capacity,
                &mut seen_types,
                &mut seen_types_capacity,
            )?;
        }
        retire_scalar_collection(meter, &referenced)?;
        let mut seen = HashSet::new();
        let mut seen_capacity = 0;
        for definition in &related {
            meter.work(1)?;
            insert_text(meter, &mut seen, &mut seen_capacity, &definition.what)?;
        }
        for fit in &hole.fits {
            meter.work(1)?;
            let name = fit_name(meter, &fit.text)?;
            let Some(definition) = self.named_definition(index, name)? else {
                continue;
            };
            meter.lookup(u64_len(meter, definition.what.len())?)?;
            if seen.contains(&definition.what) {
                retire_definition(meter, &definition)?;
                continue;
            }
            insert_text(meter, &mut seen, &mut seen_capacity, &definition.what)?;
            push_prepaid(meter, &mut related, &mut related_capacity, definition)?;
        }
        retire_hash_set_structure(meter, seen_types_capacity, seen_types.len())?;
        drop(seen_types);
        retire_string_set(meter, &seen, seen_capacity)?;
        drop(seen);
        retire_ty(meter, &ty)?;
        let facts = self.position_facts(index, hole.at.span.start)?;
        admit_aggregate_owner(meter)?;
        meter.poll()?;
        Ok(Some(HoleContext {
            hole,
            enclosing,
            related,
            revision,
            authority: facts.authority,
            cleanup: facts.cleanup,
            ownership: facts.ownership,
            suspension: facts.suspension,
        }))
    }

    fn target_location(&mut self, target: CallTarget) -> Result<Option<Location>, CompilerError> {
        let world = &self.session.checked.world;
        let (module, span) = match target {
            CallTarget::Fn(id) => {
                let info = world.fn_info(id);
                (info.module, info.name_span)
            }
            CallTarget::StructCtor(id) | CallTarget::StructUpdate(id) => {
                let info = world.struct_info(id);
                (info.module, info.name_span)
            }
            CallTarget::Variant(id, _) => {
                let info = world.enum_info(id);
                (info.module, info.name_span)
            }
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => {
                let info = world.interface_info(interface);
                (
                    info.module,
                    info.requirements[requirement as usize].name_span,
                )
            }
            CallTarget::Builtin(_) | CallTarget::Value => return Ok(None),
        };
        self.openable(module, span)
    }

    fn definition_at(
        &mut self,
        index: usize,
        offset: u32,
    ) -> Result<Option<Location>, CompilerError> {
        let meter = self.request.control();
        if let Some((id, field, ty)) = self.callable_field_at(index, offset)? {
            let location = self.field_location(id, field)?;
            retire_ty(meter, &ty)?;
            return Ok(location);
        }
        if let Some(target) = self.callee_at(index, offset)?
            && let Some(location) = self.target_location(target)?
        {
            return Ok(Some(location));
        }
        let tables = &self.session.checked.module_tables[index];
        if let Some(expression) = self.expr_at(index, offset)? {
            meter.lookup(4)?;
            if let Some(marked) = tables.marked_names.get(&expression) {
                return self.locate(index, marked.declaration).map(Some);
            }
        }
        if let Some(pattern) = self.pat_at(index, offset)? {
            meter.lookup(4)?;
            let (module, span) = match tables.pat_res.get(&pattern) {
                Some(PatRes::Variant { enm, .. }) => {
                    let info = self.session.checked.world.enum_info(*enm);
                    (info.module, info.name_span)
                }
                Some(PatRes::Struct { id, .. }) => {
                    let info = self.session.checked.world.struct_info(*id);
                    (info.module, info.name_span)
                }
                _ => return Ok(None),
            };
            let Some(module) = self.session.module_index(module) else {
                return Ok(None);
            };
            return self.locate(module, span).map(Some);
        }
        let Some(expression) = self.expr_at(index, offset)? else {
            return Ok(None);
        };
        meter.lookup(4)?;
        let Some(resolution) = tables.name_res.get(&expression) else {
            return Ok(None);
        };
        let result = match resolution {
            NameRes::Local(_) => {
                let ast::ExprKind::Name(name) = &self.session.modules[index]
                    .lowered
                    .module
                    .expr(expression)
                    .kind
                else {
                    return Ok(None);
                };
                let mut span = None;
                for binding in &tables.bindings {
                    meter.work(1)?;
                    if text_eq(meter, &binding.name, name)?
                        && binding.decl.start <= offset
                        && binding.over.end >= offset
                    {
                        span = Some(binding.decl);
                    }
                }
                match span {
                    Some(span) => Some(self.locate(index, span)?),
                    None => None,
                }
            }
            NameRes::Fn(id) => {
                let info = self.session.checked.world.fn_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Const(id) => {
                let info = self.session.checked.world.const_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::StructCtor(id) => {
                let info = self.session.checked.world.struct_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Variant(id, _) => {
                let info = self.session.checked.world.enum_info(*id);
                self.openable(info.module, info.name_span)?
            }
            NameRes::Capture(_) | NameRes::Builtin(_) => None,
        };
        meter.poll()?;
        Ok(result)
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

    fn hover_at(&mut self, index: usize, offset: u32) -> Result<Option<Hover>, CompilerError> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("query.hover");
        let meter = self.request.control();
        if let Some((id, field, ty)) = self.callable_field_at(index, offset)? {
            let info = self.session.checked.world.struct_info(id);
            meter.work(1)?;
            let Some((name, _)) = info.fields.get(field as usize) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            let what = format_owned_text(meter, format_args!("field {}.{name}", info.name))?;
            let shown = self.show(&ty)?;
            let callable = self.type_callable(&ty)?;
            retire_ty(meter, &ty)?;
            let ty = Some(shown);
            let span = self.field_location(id, field)?;
            return self
                .hover_value(what, ty, callable, String::new(), span)
                .map(Some);
        }
        let callee = self.callee_at(index, offset)?;
        match callee {
            Some(CallTarget::Fn(id)) => {
                let info = self.session.checked.world.fn_info(id);
                let names = WithParams {
                    names: &self.session.checked.world,
                    params: &info.generic_names,
                };
                let what = format_owned_text(meter, format_args!("fn {}", info.name))?;
                let ty = Some(self.show_signature(
                    info.params.iter().map(|parameter| &parameter.ty),
                    &info.ret,
                    &names,
                )?);
                let callable = Some(self.function_facts(id)?);
                let docs = copy_owned_text(meter, &info.docs)?;
                let span = self.openable(info.module, info.span)?;
                return self.hover_value(what, ty, callable, docs, span).map(Some);
            }
            Some(CallTarget::StructCtor(id)) => {
                let info = self.session.checked.world.struct_info(id);
                admit_ty_container_owner(meter, 1)?;
                let result = Ty::Struct(id, Vec::new());
                let what = format_owned_text(meter, format_args!("struct {}", info.name))?;
                let ty = Some(self.show_signature(
                    info.fields.iter().map(|(_, ty)| ty),
                    &result,
                    &self.session.checked.world,
                )?);
                retire_ty(meter, &result)?;
                let docs = copy_owned_text(meter, &info.docs)?;
                let span = self.openable(info.module, info.span)?;
                return self
                    .hover_value(
                        what,
                        ty,
                        Some(self.empty_callable(false, None)?),
                        docs,
                        span,
                    )
                    .map(Some);
            }
            Some(CallTarget::Variant(id, variant)) => {
                let info = self.session.checked.world.enum_info(id);
                let what = self.variant_heading(id, variant)?;
                let ty = Some(self.show_variant(id, variant, false)?);
                let docs = copy_owned_text(meter, &info.docs)?;
                let span = self.openable(info.module, info.span)?;
                return self
                    .hover_value(
                        what,
                        ty,
                        Some(self.empty_callable(false, None)?),
                        docs,
                        span,
                    )
                    .map(Some);
            }
            Some(CallTarget::Requirement {
                interface,
                requirement,
                ..
            }) => {
                let world = &self.session.checked.world;
                let info = world.interface_info(interface);
                let requirement = &info.requirements[requirement as usize];
                let names = RequirementNames {
                    world,
                    interface: info,
                };
                let what = format_owned_text(
                    meter,
                    format_args!("fn {}.{}", info.name, requirement.name),
                )?;
                let ty = Some(self.show_signature(
                    requirement.params.iter().map(|parameter| &parameter.ty),
                    &requirement.ret,
                    &names,
                )?);
                let declared = if requirement.uses_span.is_some() {
                    Some(self.render_effects(&requirement.declared_effects)?)
                } else {
                    None
                };
                let callable = Some(self.empty_callable(true, declared)?);
                let docs = copy_owned_text(meter, &requirement.docs)?;
                let span = self.openable(info.module, requirement.span)?;
                return self.hover_value(what, ty, callable, docs, span).map(Some);
            }
            _ => {}
        }

        let tables = &self.session.checked.module_tables[index];
        let module = &self.session.modules[index].lowered.module;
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
                let (what, docs, span) = match tables.pat_res.get(&pattern) {
                    Some(PatRes::Variant { enm, variant, .. }) => {
                        let info = self.session.checked.world.enum_info(*enm);
                        (
                            self.variant_heading(*enm, *variant)?,
                            copy_owned_text(meter, &info.docs)?,
                            self.openable(info.module, info.name_span)?,
                        )
                    }
                    Some(PatRes::Struct { id, .. }) => {
                        let info = self.session.checked.world.struct_info(*id);
                        (
                            format_owned_text(meter, format_args!("struct {}", info.name))?,
                            copy_owned_text(meter, &info.docs)?,
                            self.openable(info.module, info.name_span)?,
                        )
                    }
                    _ => (
                        copy_owned_text(meter, "binding")?,
                        String::new(),
                        Some(self.locate(index, module.pat(pattern).span)?),
                    ),
                };
                let callable = self.type_callable(ty)?;
                let ty = Some(self.show(ty)?);
                return self.hover_value(what, ty, callable, docs, span).map(Some);
            }
        }
        let Some(expression) = self.expr_at(index, offset)? else {
            return Ok(None);
        };
        meter.lookup(4)?;
        if let Some(marked) = tables.marked_names.get(&expression) {
            meter.lookup(4)?;
            let ty = self.show_at(
                index,
                offset,
                tables.expr_tys.get(&expression).unwrap_or(&Ty::Error),
            )?;
            let what = copy_owned_text(meter, "marked name")?;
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
        let (what, callable, docs) = match tables.name_res.get(&expression) {
            Some(NameRes::Fn(id)) => {
                let info = self.session.checked.world.fn_info(*id);
                (
                    format_owned_text(meter, format_args!("fn {}", info.name))?,
                    Some(self.function_facts(*id)?),
                    copy_owned_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::Builtin(id)) => (
                format_owned_text(
                    meter,
                    format_args!("fn {}", self.session.checked.world.builtin(*id).name),
                )?,
                Some(self.builtin_facts(*id)?),
                String::new(),
            ),
            Some(NameRes::Local(_)) => (
                copy_owned_text(meter, "binding")?,
                self.expression_callable(index, expression, offset)?,
                String::new(),
            ),
            Some(NameRes::Capture(_)) => (
                copy_owned_text(meter, "capture")?,
                self.expression_callable(index, expression, offset)?,
                String::new(),
            ),
            Some(NameRes::Const(id)) => {
                let info = self.session.checked.world.const_info(*id);
                let ty = self
                    .session
                    .checked
                    .const_tys
                    .get(id.0 as usize)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                (
                    format_owned_text(meter, format_args!("const {}", info.name))?,
                    self.type_callable(ty)?,
                    copy_owned_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::StructCtor(id)) => {
                let info = self.session.checked.world.struct_info(*id);
                (
                    copy_owned_text(meter, &info.name)?,
                    Some(self.empty_callable(false, None)?),
                    copy_owned_text(meter, &info.docs)?,
                )
            }
            Some(NameRes::Variant(id, variant)) => {
                let info = self.session.checked.world.enum_info(*id);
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
                    copy_owned_text(meter, &info.docs)?,
                )
            }
            _ => (
                copy_owned_text(meter, "expression")?,
                match callee {
                    Some(CallTarget::Builtin(id)) => Some(self.builtin_facts(id)?),
                    _ => self.expression_callable(index, expression, offset)?,
                },
                String::new(),
            ),
        };
        let span = Some(self.locate(index, module.expr(expression).span)?);
        self.hover_value(what, ty, callable, docs, span).map(Some)
    }

    fn expression_callable(
        &self,
        index: usize,
        expression: ast::ExprId,
        offset: u32,
    ) -> Result<Option<CallableFacts>, CompilerError> {
        let meter = self.meter();
        let tables = &self.session.checked.module_tables[index];
        meter.lookup(4)?;
        if let Some(ty) = tables.expr_tys.get(&expression)
            && !matches!(ty, Ty::Error)
        {
            return self.type_callable(ty);
        }
        let module = &self.session.modules[index].lowered.module;
        if let ast::ExprKind::Name(name) = &module.expr(expression).kind {
            let world = &self.session.checked.world;
            meter.lookup(u64_len(meter, name.len())?)?;
            let local = world.module(module_id(index)).values.get(name);
            meter.lookup(u64_len(meter, name.len())?)?;
            let prelude = world.prelude_values.get(name);
            meter.lookup(u64_len(meter, name.len())?)?;
            if matches!(
                local.or(prelude),
                Some(ValueDef::Fns(_) | ValueDef::Builtins(_))
            ) || world.prelude_fns.contains_key(name)
            {
                return self.empty_callable(true, None).map(Some);
            }
        }
        for candidate in &module.exprs {
            meter.work(1)?;
            let span = match &candidate.kind {
                ast::ExprKind::Call { callee, .. } => module.expr(*callee).span,
                ast::ExprKind::MethodCall { name, .. } => name.span,
                _ => continue,
            };
            if span.start <= offset && offset <= span.end {
                return self.empty_callable(true, None).map(Some);
            }
        }
        Ok(None)
    }

    fn empty_callable(
        &self,
        unknown: bool,
        declared: Option<Vec<String>>,
    ) -> Result<CallableFacts, CompilerError> {
        admit_aggregate_owner(self.meter())?;
        Ok(CallableFacts {
            inferred: Vec::new(),
            declared,
            behavior: Vec::new(),
            unknown,
            origins: Vec::new(),
            reserved: Vec::new(),
            forwards: Vec::new(),
            cleanup_forwards: Vec::new(),
            row: None,
        })
    }

    /// What a value of function type is known to do: its type's row bounds a
    /// call, and the value it holds is not known, so neither is what it
    /// captured.
    fn type_callable(&self, ty: &Ty) -> Result<Option<CallableFacts>, CompilerError> {
        let meter = self.meter();
        meter.work(1)?;
        let Ty::Fn(_, _, row) = ty else {
            return Ok(None);
        };
        let world = &self.session.checked.world;
        let (declared, rule) = match row {
            Row::Forwarded => (
                None,
                copy_owned_text(
                    meter,
                    "a bare parameter: a call does whatever the function it is passed does",
                )?,
            ),
            Row::Var(_) => (
                None,
                copy_owned_text(
                    meter,
                    "inferred: a call does whatever the function values that reach it do",
                )?,
            ),
            Row::Uses(row) if row.is_free() => (
                Some(Vec::new()),
                copy_owned_text(
                    meter,
                    "authority-free: a bare function type outside a parameter has the empty row",
                )?,
            ),
            Row::Uses(row) => {
                let declared = copy_sorted_texts(
                    meter,
                    row.effects().iter().map(|&id| world.effects.path(id)),
                )?;
                let rule = copy_owned_text(
                    meter,
                    "written: a call exercises at most the row's authority",
                )?;
                (Some(declared), rule)
            }
        };
        let mut facts = self.empty_callable(true, declared)?;
        facts.row = Some(rule);
        Ok(Some(facts))
    }

    fn builtin_facts(
        &self,
        id: crate::check::types::BuiltinId,
    ) -> Result<CallableFacts, CompilerError> {
        use crate::check::world::{builtin_behavior, builtin_cleanup_params, builtin_effects};

        let meter = self.meter();
        let world = &self.session.checked.world;
        meter.work(1)?;
        let kind = world.builtin(id).kind;
        let mut facts = self.empty_callable(false, None)?;
        facts.inferred = copy_sorted_texts(meter, builtin_effects(kind).iter().copied())?;
        let behavior = builtin_behavior(kind);
        facts.behavior = copy_sorted_texts(
            meter,
            [
                (behavior.state, "state"),
                (behavior.suspend, "suspend"),
                (behavior.nondeterministic, "nondeterministic"),
                (behavior.terminate, "terminate"),
                (behavior.nonportable, "nonportable"),
            ]
            .into_iter()
            .filter_map(|(enabled, name)| enabled.then_some(name)),
        )?;
        let mut origins_capacity = 0;
        for path in &facts.inferred {
            meter.work(1)?;
            let effect = world
                .effects
                .lookup_with_budget(meter, path)?
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            let module = world
                .effects
                .owner(effect)
                .map(|owner| world.module(owner).name.as_str())
                .unwrap_or("std");
            admit_aggregate_owner(meter)?;
            let origin = CaptureOrigin {
                module: copy_owned_text(meter, module)?,
                effect: copy_owned_text(meter, world.effects.path(effect))?,
                provenance: copy_owned_text(meter, "ambient")?,
            };
            push_prepaid(meter, &mut facts.origins, &mut origins_capacity, origin)?;
        }
        let mut cleanup_capacity = 0;
        for parameter in builtin_cleanup_params(kind) {
            meter.work(1)?;
            let name = format_owned_text(meter, format_args!("T{parameter}"))?;
            push_node(
                meter,
                &mut facts.cleanup_forwards,
                &mut cleanup_capacity,
                name,
            )?;
        }
        meter.poll()?;
        Ok(facts)
    }

    pub(super) fn function_facts(&self, id: FnId) -> Result<CallableFacts, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let index = id.0 as usize;
        meter.work(1)?;
        let info = world
            .fns
            .get(index)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let found = self
            .session
            .checked
            .effects
            .fns
            .get(index)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        self.summary_facts(found, Some(info))
    }

    fn summary_facts(
        &self,
        found: &crate::check::effect_check::FnEffects,
        info: Option<&crate::check::world::FnInfo>,
    ) -> Result<CallableFacts, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let canonical = world.effects.canonical_in(meter, &found.ground)?;
        let inferred = self.render_effects(&canonical)?;
        canonical.retire_in(meter)?;
        let declared = match info {
            Some(info) => self.render_effects(&info.declared_effects)?,
            None => Vec::new(),
        };
        let behavior = copy_sorted_texts(meter, found.facets.iter().map(|facet| facet.name()))?;
        let mut origins = Vec::new();
        let mut origins_capacity = 0;
        let mut origin_key_bytes = 0u64;
        for origin in &found.origins {
            meter.work(1)?;
            let module = world
                .effects
                .owner(origin.effect)
                .map(|owner| world.module(owner).name.as_str())
                .unwrap_or("std");
            let effect = world.effects.path(origin.effect);
            let provenance = origin.provenance.name();
            add_len(meter, &mut origin_key_bytes, module.len())?;
            add_len(meter, &mut origin_key_bytes, effect.len())?;
            add_len(meter, &mut origin_key_bytes, provenance.len())?;
            admit_aggregate_owner(meter)?;
            let row = CaptureOrigin {
                module: copy_owned_text(meter, module)?,
                effect: copy_owned_text(meter, effect)?,
                provenance: copy_owned_text(meter, provenance)?,
            };
            push_prepaid(meter, &mut origins, &mut origins_capacity, row)?;
        }
        meter.sort(u64_len(meter, origins.len())?, origin_key_bytes)?;
        origins.sort_by(|left, right| {
            (&left.module, &left.effect, &left.provenance).cmp(&(
                &right.module,
                &right.effect,
                &right.provenance,
            ))
        });
        let reserved = difference_texts(meter, &declared, &inferred)?;
        let mut forwards = Vec::new();
        let mut forwards_capacity = 0;
        for parameter in &found.params {
            meter.work(1)?;
            let Some(parameter) = info.and_then(|info| info.params.get(*parameter as usize)) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            meter.work(1)?;
            let Some(label) = parameter.label.as_deref() else {
                continue;
            };
            let label = copy_owned_text(meter, label)?;
            push_node(meter, &mut forwards, &mut forwards_capacity, label)?;
        }
        let mut cleanup_forwards = Vec::new();
        let mut cleanup_capacity = 0;
        for parameter in &found.cleanup_params {
            meter.work(1)?;
            let Some(name) = info.and_then(|info| info.generic_names.get(*parameter as usize))
            else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            let name = copy_owned_text(meter, name)?;
            push_node(meter, &mut cleanup_forwards, &mut cleanup_capacity, name)?;
        }
        let declared = if info.is_some_and(|info| info.uses_span.is_some()) {
            Some(declared)
        } else {
            retire_text_collection(meter, &declared)?;
            None
        };
        admit_aggregate_owner(meter)?;
        Ok(CallableFacts {
            inferred,
            declared,
            behavior,
            unknown: found.unknown,
            origins,
            reserved,
            forwards,
            cleanup_forwards,
            row: None,
        })
    }

    fn authority_unsoundness(&self) -> Result<Option<String>, CompilerError> {
        let meter = self.meter();
        let diagnostics = self.session.diagnostics_with_request(self.request)?;
        let mut first = None;
        let mut count = 0u64;
        for entry in &diagnostics {
            meter.work(1)?;
            if entry.diagnostic.severity == crate::diagnostics::Severity::Error
                && !crate::authority::leaves_inference_complete(entry.diagnostic.code)
            {
                first.get_or_insert(entry.diagnostic.code);
                count = count.checked_add(1).ok_or_else(|| meter.overflow_error())?;
            }
        }
        diagnostics.retire_with_request(self.request)?;
        if let Some(first) = first {
            let tail = if count > 1 {
                format_owned_text(meter, format_args!(" and {} more", count - 1))?
            } else {
                copy_owned_text(meter, "")?
            };
            let reason = format_owned_text(
                meter,
                format_args!(
                    "this program does not check ({first}{tail}), so a call the compiler could not resolve may reach an effect that is not listed here"
                ),
            )?;
            retire_text(meter, &tail)?;
            return Ok(Some(reason));
        }
        let world = &self.session.checked.world;
        let main = world
            .module(self.session.checked.entry)
            .values
            .get("main")
            .and_then(|def| def.sole_fn());
        for (index, info) in world.fns.iter().enumerate() {
            meter.work(1)?;
            if info.is_pub || main.is_some_and(|id| id.0 as usize == index) {
                let found = self
                    .session
                    .checked
                    .effects
                    .fns
                    .get(index)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                if found.unknown {
                    return copy_owned_text(meter, "the capture summary is incomplete (a hole or unresolved call), so code past it may reach an effect that is not listed here").map(Some);
                }
            }
        }
        for found in &self.session.checked.effects.tests {
            meter.work(1)?;
            if found.unknown {
                return copy_owned_text(meter, "the capture summary is incomplete (a hole or unresolved call), so code past it may reach an effect that is not listed here").map(Some);
            }
        }
        Ok(None)
    }

    fn authority_declaration(
        &mut self,
        id: FnId,
    ) -> Result<crate::authority::ManifestDeclaration, CompilerError> {
        let meter = self.request.control();
        let info = self
            .session
            .checked
            .world
            .fns
            .get(id.0 as usize)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let index = self
            .session
            .module_index(info.module)
            .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
        let declared_at = self.locate(index, info.name_span)?;
        admit_aggregate_owner(meter)?;
        Ok(crate::authority::ManifestDeclaration {
            module: copy_owned_text(meter, &self.session.checked.world.module(info.module).name)?,
            name: copy_owned_text(meter, &info.name)?,
            declared_at,
            callable: self.function_facts(id)?,
        })
    }

    fn authority_requirements(
        &self,
        ground: &EffectSet,
        tests: bool,
    ) -> Result<Vec<crate::authority::Requirement>, CompilerError> {
        let meter = self.meter();
        let world = &self.session.checked.world;
        let canonical = world.effects.canonical_in(meter, ground)?;
        let mut rows = Vec::new();
        let mut capacity = 0;
        for id in canonical.iter() {
            meter.work(1)?;
            let mut reached_by: Vec<String> = Vec::new();
            let mut reached_capacity = 0;
            let count = if tests {
                world.tests.len()
            } else {
                world.fns.len()
            };
            for index in 0..count {
                meter.work(1)?;
                if !tests && !world.fns[index].is_pub {
                    continue;
                }
                let found = if tests {
                    self.session.checked.effects.tests.get(index)
                } else {
                    self.session.checked.effects.fns.get(index)
                }
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                let mut reached = false;
                for effect in found.ground.iter() {
                    meter.work(1)?;
                    if world.effects.covers_with_budget(meter, id, effect)? {
                        reached = true;
                        break;
                    }
                }
                if !reached {
                    continue;
                }
                let name = if tests {
                    format_owned_text(meter, format_args!("test \"{}\"", world.tests[index].name))?
                } else {
                    let info = &world.fns[index];
                    format_owned_text(
                        meter,
                        format_args!("{}.{}", world.module(info.module).name, info.name),
                    )?
                };
                let mut duplicate = false;
                for existing in &reached_by {
                    meter.work(1)?;
                    if text_eq(meter, existing, &name)? {
                        duplicate = true;
                        break;
                    }
                }
                if duplicate {
                    retire_text(meter, &name)?;
                } else {
                    push_node(meter, &mut reached_by, &mut reached_capacity, name)?;
                }
            }
            let mut key_bytes = 0;
            for name in &reached_by {
                meter.work(1)?;
                add_len(meter, &mut key_bytes, name.len())?;
            }
            meter.sort(u64_len(meter, reached_by.len())?, key_bytes)?;
            reached_by.sort();
            let path = world.effects.path(id);
            meter.work(u64_len(meter, path.len())?)?;
            admit_aggregate_owner(meter)?;
            let row = crate::authority::Requirement {
                effect: copy_owned_text(meter, path)?,
                full_authority: crate::authority::is_full_authority(path),
                reached_by,
            };
            push_prepaid(meter, &mut rows, &mut capacity, row)?;
        }
        canonical.retire_in(meter)?;
        let mut bytes = 0;
        for row in &rows {
            meter.work(1)?;
            add_len(meter, &mut bytes, row.effect.len())?;
        }
        meter.sort(u64_len(meter, rows.len())?, bytes)?;
        rows.sort_by(|a, b| a.effect.cmp(&b.effect));
        Ok(rows)
    }

    fn authority_category(
        &mut self,
        kind: ManifestKind,
    ) -> Result<crate::authority::ManifestCategory, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        let main = world
            .module(self.session.checked.entry)
            .values
            .get("main")
            .and_then(|def| def.sole_fn());
        let mut ground = EffectSet::new_in(meter)?;
        let mut declarations = Vec::new();
        let mut capacity = 0;
        if matches!(kind, ManifestKind::Tests) {
            for (index, info) in world.tests.iter().enumerate() {
                meter.work(1)?;
                let summary = self
                    .session
                    .checked
                    .effects
                    .tests
                    .get(index)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                ground.extend_in(meter, &summary.ground)?;
                let source = self
                    .session
                    .module_index(info.module)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                let declared_at = self.locate(source, info.span)?;
                admit_aggregate_owner(meter)?;
                let row = crate::authority::ManifestDeclaration {
                    module: copy_owned_text(meter, &world.module(info.module).name)?,
                    name: copy_owned_text(meter, &info.name)?,
                    declared_at,
                    callable: self.summary_facts(summary, None)?,
                };
                push_prepaid(meter, &mut declarations, &mut capacity, row)?;
            }
        } else {
            for (index, info) in world.fns.iter().enumerate() {
                meter.work(1)?;
                if if matches!(kind, ManifestKind::Program) {
                    !main.is_some_and(|id| id.0 as usize == index)
                } else {
                    !info.is_pub
                } {
                    continue;
                }
                let summary = self
                    .session
                    .checked
                    .effects
                    .fns
                    .get(index)
                    .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
                ground.extend_in(meter, &summary.ground)?;
                let row = self.authority_declaration(FnId(
                    u32::try_from(index).map_err(|_| meter.overflow_error())?,
                ))?;
                push_prepaid(meter, &mut declarations, &mut capacity, row)?;
            }
        }
        let inferred = self.authority_requirements(&ground, matches!(kind, ManifestKind::Tests))?;
        ground.retire_in(meter)?;
        let mut bytes = 0;
        for row in &declarations {
            meter.work(1)?;
            for text in [&row.module, &row.name, &row.declared_at.file] {
                add_len(meter, &mut bytes, text.len())?;
            }
            add_len(meter, &mut bytes, 8)?;
        }
        meter.sort(u64_len(meter, declarations.len())?, bytes)?;
        declarations.sort_by(|a, b| {
            (
                &a.module,
                &a.declared_at.file,
                a.declared_at.span.start,
                a.declared_at.span.end,
                &a.name,
            )
                .cmp(&(
                    &b.module,
                    &b.declared_at.file,
                    b.declared_at.span.start,
                    b.declared_at.span.end,
                    &b.name,
                ))
        });
        admit_aggregate_owner(meter)?;
        Ok(crate::authority::ManifestCategory {
            inferred,
            declarations,
        })
    }

    fn authority_manifest(&mut self) -> Result<crate::authority::Manifest, CompilerError> {
        let unsound = self.authority_unsoundness()?;
        let program = self.authority_category(ManifestKind::Program)?;
        let package = self.authority_category(ManifestKind::Package)?;
        let tests = self.authority_category(ManifestKind::Tests)?;
        let mut full_authority = false;
        for row in program
            .inferred
            .iter()
            .chain(&package.inferred)
            .chain(&tests.inferred)
        {
            self.meter().work(1)?;
            full_authority |= row.full_authority;
        }
        admit_aggregate_owner(self.meter())?;
        Ok(crate::authority::Manifest {
            program,
            package,
            tests,
            full_authority,
            unsound,
        })
    }

    fn effects(&mut self) -> Result<Vec<FnEffects>, CompilerError> {
        let meter = self.request.control();
        let world = &self.session.checked.world;
        if world.fns.len() > self.session.checked.effects.fns.len() {
            return Err(meter.stop_error(CompilerError::Invalidated));
        }
        let mut rows = Vec::new();
        let mut rows_capacity = 0;
        for (index, info) in world.fns.iter().enumerate() {
            meter.work(1)?;
            let id = FnId(u32::try_from(index).map_err(|_| meter.overflow_error())?);
            if world.is_standard_module(info.module) || world.is_derived(id) {
                continue;
            }
            let CallableFacts {
                inferred,
                declared,
                behavior,
                unknown,
                origins,
                reserved,
                forwards,
                cleanup_forwards,
                row: _,
            } = self.function_facts(FnId(
                u32::try_from(index).map_err(|_| meter.overflow_error())?,
            ))?;
            retire_aggregate_owner(meter)?;
            admit_aggregate_owner(meter)?;
            let row = FnEffects {
                module: copy_owned_text(meter, &world.module(info.module).name)?,
                function: copy_owned_text(meter, &info.name)?,
                is_pub: info.is_pub,
                inferred,
                declared,
                behavior,
                unknown,
                origins,
                reserved,
                forwards,
                cleanup_forwards,
            };
            push_prepaid(meter, &mut rows, &mut rows_capacity, row)?;
        }
        let mut key_bytes = 0u64;
        for row in &rows {
            meter.work(1)?;
            add_len(meter, &mut key_bytes, row.module.len())?;
            add_len(meter, &mut key_bytes, row.function.len())?;
        }
        meter.sort(u64_len(meter, rows.len())?, key_bytes)?;
        rows.sort_by(|left, right| {
            (&left.module, &left.function, left.inferred.len()).cmp(&(
                &right.module,
                &right.function,
                right.inferred.len(),
            ))
        });
        meter.poll()?;
        Ok(rows)
    }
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

    pub(crate) fn written_hole_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<(HoleAt, Ty)>, CompilerError> {
        Projection::run(self, request, |projection| {
            projection.written_hole(file, offset)
        })
    }

    pub(crate) fn written_context_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        revision: u64,
    ) -> Result<Option<HoleContext>, CompilerError> {
        Projection::run(self, request, |projection| {
            projection.written_context(file, offset, revision)
        })
    }

    pub fn effects_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<Vec<FnEffects>, CompilerError> {
        Projection::run(self, request, Projection::effects)
    }
}

fn add_len(meter: &dyn Budget, total: &mut u64, value: usize) -> Result<(), CompilerError> {
    *total = total
        .checked_add(u64_len(meter, value)?)
        .ok_or_else(|| meter.overflow_error())?;
    Ok(())
}

fn fit_name<'a>(meter: &dyn Budget, text: &'a str) -> Result<&'a str, CompilerError> {
    let mut index = 0;
    while index < text.len() {
        meter.work(1)?;
        if text.as_bytes()[index] == b'(' {
            return Ok(&text[..index]);
        }
        index += 1;
    }
    meter.poll()?;
    Ok(text)
}

fn display_owned_type(
    ty: &Ty,
    names: &dyn TypeNames,
    meter: &dyn Budget,
) -> Result<String, CompilerError> {
    materialize_display(
        ty,
        names,
        meter,
        RetirementPermit::new(meter, TEXT_RETIREMENT_WORK)?,
    )
}

fn admit_ty_container_owner(meter: &dyn Budget, containers: u64) -> Result<(), CompilerError> {
    let retirement = AGGREGATE_RETIREMENT_WORK
        .checked_add(containers)
        .ok_or_else(|| meter.overflow_error())?;
    meter.work(retirement)?;
    meter.nodes(1)
}

fn admit_ty_vector_owner<T>(meter: &dyn Budget, values: &[T]) -> Result<(), CompilerError> {
    admit_ty_container_owner(meter, u64::from(values.is_empty()))
}

fn append_temporary_text(
    meter: &dyn Budget,
    output: &mut String,
    capacity: &mut u64,
    text: String,
) -> Result<(), CompilerError> {
    let appended = append_owned_text(meter, output, capacity, &text);
    if appended.is_ok() || meter.poll().is_ok() {
        retire_text(meter, &text)?;
    }
    drop(text);
    appended
}

pub(super) fn retire_ty(meter: &dyn Budget, ty: &Ty) -> Result<(), CompilerError> {
    let work = type_retirement_work(meter, ty, None)?;
    meter.work(work)
}

fn copy_owned_ty(meter: &dyn Budget, ty: &Ty) -> Result<Ty, CompilerError> {
    let retirement = type_retirement_work(meter, ty, None)?;
    meter.work(retirement)?;
    ty.copy_in(meter)
}

fn instantiate_owned_ty(
    meter: &dyn Budget,
    ty: &Ty,
    arguments: &[Ty],
) -> Result<Ty, CompilerError> {
    let retirement = type_retirement_work(meter, ty, Some(arguments))?;
    meter.work(retirement)?;
    ty.instantiate_in(arguments, meter)
}

fn type_retirement_work(
    meter: &dyn Budget,
    ty: &Ty,
    arguments: Option<&[Ty]>,
) -> Result<u64, CompilerError> {
    let mut pending = Vec::new();
    let mut capacity = 0;
    push_slot(
        meter,
        &mut pending,
        &mut capacity,
        (ty, arguments.is_some()),
    )?;
    let mut retirement = 0u64;
    while let Some((ty, substitute)) = pop_slot(meter, &mut pending)? {
        meter.work(1)?;
        if substitute && let Ty::Param(index) = ty {
            match arguments.and_then(|values| values.get(*index as usize)) {
                Some(argument) => {
                    push_slot(meter, &mut pending, &mut capacity, (argument, false))?;
                    continue;
                }
                None => {
                    retirement = retirement
                        .checked_add(1)
                        .ok_or_else(|| meter.overflow_error())?;
                    continue;
                }
            }
        }
        let containers = match ty {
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
        };
        retirement = retirement
            .checked_add(1 + containers)
            .ok_or_else(|| meter.overflow_error())?;
        match ty {
            Ty::Tuple(values) | Ty::Struct(_, values) | Ty::Enum(_, values) => {
                for value in values.iter().rev() {
                    meter.work(1)?;
                    push_slot(meter, &mut pending, &mut capacity, (value, substitute))?;
                }
            }
            Ty::List(value)
            | Ty::Set(value)
            | Ty::Deque(value)
            | Ty::Heap(value)
            | Ty::Task(value)
            | Ty::Chan(value) => {
                push_slot(
                    meter,
                    &mut pending,
                    &mut capacity,
                    (value.as_ref(), substitute),
                )?;
            }
            Ty::Map(key, value) => {
                push_slot(
                    meter,
                    &mut pending,
                    &mut capacity,
                    (value.as_ref(), substitute),
                )?;
                push_slot(
                    meter,
                    &mut pending,
                    &mut capacity,
                    (key.as_ref(), substitute),
                )?;
            }
            Ty::Fn(parameters, result, _) => {
                push_slot(
                    meter,
                    &mut pending,
                    &mut capacity,
                    (result.as_ref(), substitute),
                )?;
                for parameter in parameters.iter().rev() {
                    meter.work(1)?;
                    push_slot(meter, &mut pending, &mut capacity, (parameter, substitute))?;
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
    }
    retire_collection(
        meter,
        std::iter::empty::<()>(),
        capacity != 0,
        |_, _| Ok(()),
    )?;
    Ok(retirement)
}

pub(super) fn push_slot<T>(
    meter: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    push_prepaid(meter, values, capacity, value)
}

fn pop_slot<T>(meter: &dyn Budget, values: &mut Vec<T>) -> Result<Option<T>, CompilerError> {
    if values.is_empty() {
        return Ok(None);
    }
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    Ok(values.pop())
}

fn push_node<T>(
    meter: &dyn Budget,
    values: &mut Vec<T>,
    capacity: &mut u64,
    value: T,
) -> Result<(), CompilerError> {
    meter.nodes(1)?;
    push_prepaid(meter, values, capacity, value)
}

fn retire_scalar_collection<T>(meter: &dyn Budget, values: &[T]) -> Result<(), CompilerError> {
    retire_collection(meter, values.iter(), !values.is_empty(), |_, _| Ok(()))
}

pub(super) fn finish_scalar_buffer<T, U>(
    meter: &dyn Budget,
    values: Vec<U>,
    capacity: u64,
    result: Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    finish_collection(meter, values, capacity != 0, result, |_, _| Ok(()))
}

fn retire_hash_set_structure(
    meter: &dyn Budget,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    retire_collection(meter, 0..length, capacity != 0, |_, _| Ok(()))
}

fn retire_string_set(
    meter: &dyn Budget,
    values: &HashSet<String>,
    capacity: u64,
) -> Result<(), CompilerError> {
    retire_collection(meter, values.iter(), capacity != 0, |meter, value| {
        retire_text(meter, value)
    })
}

pub(super) fn retire_text_collection(
    meter: &dyn Budget,
    values: &[String],
) -> Result<(), CompilerError> {
    retire_collection(meter, values.iter(), !values.is_empty(), |meter, text| {
        retire_text(meter, text)
    })
}

type MemberKey = (
    String,
    SymbolKind,
    Option<String>,
    Vec<String>,
    Option<(String, u32, u32)>,
);

fn retire_member_key(meter: &dyn Budget, key: &MemberKey) -> Result<(), CompilerError> {
    retire_text(meter, &key.0)?;
    if let Some(ty) = &key.2 {
        retire_text(meter, ty)?;
    }
    retire_text_collection(meter, &key.3)?;
    if let Some((file, _, _)) = &key.4 {
        retire_text(meter, file)?;
    }
    meter.poll()
}

fn dedup_sorted_texts(
    meter: &dyn Budget,
    values: Vec<String>,
) -> Result<Vec<String>, CompilerError> {
    let values_owned = !values.is_empty();
    let mut output: Vec<String> = Vec::new();
    let mut capacity = 0;
    retire_collection(meter, values.into_iter(), values_owned, |meter, value| {
        if let Some(previous) = output.last()
            && text_eq(meter, previous, &value)?
        {
            retire_text(meter, &value)?;
            return Ok(());
        }
        push_prepaid(meter, &mut output, &mut capacity, value)
    })?;
    Ok(output)
}

fn insert_text(
    meter: &dyn Budget,
    values: &mut HashSet<String>,
    capacity: &mut u64,
    value: &str,
) -> Result<(), CompilerError> {
    meter.lookup(u64_len(meter, value.len())?)?;
    if values.contains(value) {
        return Ok(());
    }
    let required = values
        .len()
        .checked_add(1)
        .ok_or_else(|| meter.overflow_error())?;
    admit_collection_growth(meter, *capacity, required)?;
    meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
    reserve_set(meter, values, capacity, required)?;
    meter.nodes(1)?;
    let value = copy_owned_text(meter, value)?;
    meter.work(1)?;
    values.insert(value);
    meter.poll()
}

fn dedup_symbols(meter: &dyn Budget, symbols: Vec<Symbol>) -> Result<Vec<Symbol>, CompilerError> {
    let symbols_owned = !symbols.is_empty();
    let mut seen = HashSet::new();
    let mut seen_capacity = 0;
    let mut output = Vec::new();
    let mut output_capacity = 0;
    retire_collection(
        meter,
        symbols.into_iter(),
        symbols_owned,
        |meter, symbol| {
            meter.lookup(u64_len(meter, symbol.name.len())?)?;
            let key = (copy_owned_text(meter, &symbol.name)?, symbol.kind);
            if seen.contains(&key) {
                retire_text(meter, &key.0)?;
                retire_symbol(meter, &symbol)?;
                return Ok(());
            }
            let required = seen
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, seen_capacity, required)?;
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(meter, &mut seen, &mut seen_capacity, required)?;
            meter.nodes(1)?;
            meter.work(1)?;
            seen.insert(key);
            push_prepaid(meter, &mut output, &mut output_capacity, symbol)
        },
    )?;
    retire_collection(
        meter,
        seen.iter(),
        seen_capacity != 0,
        |meter, (name, _)| {
            retire_text(meter, name)?;
            Ok(())
        },
    )?;
    drop(seen);
    Ok(output)
}

fn sort_symbols(
    meter: &dyn Budget,
    mut symbols: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let mut key_bytes = 0u64;
    for symbol in &symbols {
        meter.work(1)?;
        key_bytes = key_bytes
            .checked_add(u64_len(meter, symbol.name.len())?)
            .ok_or_else(|| meter.overflow_error())?;
    }
    meter.sort(u64_len(meter, symbols.len())?, key_bytes)?;
    symbols.sort_by(|left, right| left.name.cmp(&right.name));
    meter.poll()?;
    Ok(symbols)
}

fn copy_sorted_texts<'a>(
    meter: &dyn Budget,
    values: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<String>, CompilerError> {
    let mut output = Vec::new();
    let mut capacity = 0;
    let mut key_bytes = 0u64;
    for value in values {
        meter.work(1)?;
        key_bytes = key_bytes
            .checked_add(u64_len(meter, value.len())?)
            .ok_or_else(|| meter.overflow_error())?;
        let value = copy_owned_text(meter, value)?;
        push_node(meter, &mut output, &mut capacity, value)?;
    }
    meter.sort(u64_len(meter, output.len())?, key_bytes)?;
    output.sort();
    meter.poll()?;
    Ok(output)
}

fn copy_selected_texts<'a>(
    meter: &dyn Budget,
    values: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<String>, CompilerError> {
    let mut output = Vec::new();
    let mut capacity = 0;
    for value in values {
        meter.work(1)?;
        let value = copy_owned_text(meter, value)?;
        push_node(meter, &mut output, &mut capacity, value)?;
    }
    meter.poll()?;
    Ok(output)
}

fn copy_callable_facts(
    meter: &dyn Budget,
    facts: &CallableFacts,
) -> Result<CallableFacts, CompilerError> {
    admit_aggregate_owner(meter)?;
    let inferred = copy_selected_texts(meter, facts.inferred.iter().map(String::as_str))?;
    let declared = facts
        .declared
        .as_ref()
        .map(|names| copy_selected_texts(meter, names.iter().map(String::as_str)))
        .transpose()?;
    let behavior = copy_selected_texts(meter, facts.behavior.iter().map(String::as_str))?;
    let mut origins = Vec::new();
    let mut capacity = 0;
    for origin in &facts.origins {
        meter.work(1)?;
        admit_aggregate_owner(meter)?;
        let copied = CaptureOrigin {
            module: copy_owned_text(meter, &origin.module)?,
            effect: copy_owned_text(meter, &origin.effect)?,
            provenance: copy_owned_text(meter, &origin.provenance)?,
        };
        push_prepaid(meter, &mut origins, &mut capacity, copied)?;
    }
    Ok(CallableFacts {
        inferred,
        declared,
        behavior,
        unknown: facts.unknown,
        origins,
        reserved: copy_selected_texts(meter, facts.reserved.iter().map(String::as_str))?,
        forwards: copy_selected_texts(meter, facts.forwards.iter().map(String::as_str))?,
        cleanup_forwards: copy_selected_texts(
            meter,
            facts.cleanup_forwards.iter().map(String::as_str),
        )?,
        row: match &facts.row {
            Some(row) => Some(copy_owned_text(meter, row)?),
            None => None,
        },
    })
}

fn difference_texts(
    meter: &dyn Budget,
    left: &[String],
    right: &[String],
) -> Result<Vec<String>, CompilerError> {
    let mut output = Vec::new();
    let mut capacity = 0;
    for value in left {
        meter.work(1)?;
        let mut present = false;
        for candidate in right {
            meter.work(1)?;
            if text_eq(meter, value, candidate)? {
                present = true;
                break;
            }
        }
        if !present {
            let value = copy_owned_text(meter, value)?;
            push_node(meter, &mut output, &mut capacity, value)?;
        }
    }
    meter.poll()?;
    Ok(output)
}

pub(super) fn append_symbol(
    request: &CompilerRequest,
    output: &mut Vec<Symbol>,
    capacity: &mut u64,
    symbol: Symbol,
) -> Result<(), CompilerError> {
    push_prepaid(request.control(), output, capacity, symbol)
}

pub(super) fn sort_member_names(
    request: &CompilerRequest,
    mut output: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let meter = request.control();
    let key_bytes = symbol_key_bytes(meter, &output, false)?;
    meter.sort(u64_len(meter, output.len())?, key_bytes)?;
    output.sort_by(|left, right| left.name.cmp(&right.name));
    meter.poll()?;
    Ok(output)
}

pub(super) fn finish_qualifier_members(
    request: &CompilerRequest,
    output: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let meter = request.control();
    let filtered = prefer_variants(meter, output)?;
    let filtered_owned = !filtered.is_empty();
    let mut seen = HashSet::new();
    let mut seen_capacity = 0;
    let mut unique = Vec::new();
    let mut unique_capacity = 0;
    retire_collection(
        meter,
        filtered.into_iter(),
        filtered_owned,
        |meter, symbol| {
            let ty = symbol
                .ty
                .as_deref()
                .map(|value| copy_owned_text(meter, value))
                .transpose()?;
            let key = (copy_owned_text(meter, &symbol.name)?, symbol.kind, ty);
            meter.lookup(symbol_hash_bytes(meter, &symbol)?)?;
            if seen.contains(&key) {
                retire_text(meter, &key.0)?;
                if let Some(ty) = &key.2 {
                    retire_text(meter, ty)?;
                }
                retire_symbol(meter, &symbol)?;
                return Ok(());
            }
            let required = seen
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, seen_capacity, required)?;
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(meter, &mut seen, &mut seen_capacity, required)?;
            meter.nodes(1)?;
            meter.work(1)?;
            seen.insert(key);
            push_prepaid(meter, &mut unique, &mut unique_capacity, symbol)
        },
    )?;
    let key_bytes = symbol_key_bytes(meter, &unique, true)?;
    meter.sort(u64_len(meter, unique.len())?, key_bytes)?;
    unique.sort_by(|left, right| left.name.cmp(&right.name).then(left.ty.cmp(&right.ty)));
    retire_collection(
        meter,
        seen.iter(),
        seen_capacity != 0,
        |meter, (name, _, ty)| {
            retire_text(meter, name)?;
            if let Some(ty) = ty {
                retire_text(meter, ty)?;
            }
            Ok(())
        },
    )?;
    drop(seen);
    Ok(unique)
}

pub(super) fn finish_members(
    request: &CompilerRequest,
    output: Vec<Symbol>,
) -> Result<Vec<Symbol>, CompilerError> {
    let meter = request.control();
    let filtered = prefer_variants(meter, output)?;
    let filtered_owned = !filtered.is_empty();
    let mut seen = HashSet::new();
    let mut seen_capacity = 0;
    let mut unique = Vec::new();
    let mut unique_capacity = 0;
    retire_collection(
        meter,
        filtered.into_iter(),
        filtered_owned,
        |meter, symbol| {
            let declared_at = match symbol.declared_at.as_ref() {
                Some(location) => Some((
                    copy_owned_text(meter, &location.file)?,
                    location.span.start,
                    location.span.end,
                )),
                None => None,
            };
            let effects = copy_selected_texts(meter, symbol.required.iter().map(String::as_str))?;
            let ty = symbol
                .ty
                .as_deref()
                .map(|value| copy_owned_text(meter, value))
                .transpose()?;
            let key = (
                copy_owned_text(meter, &symbol.name)?,
                symbol.kind,
                ty,
                effects,
                declared_at,
            );
            meter.lookup(symbol_hash_bytes(meter, &symbol)?)?;
            if seen.contains(&key) {
                retire_member_key(meter, &key)?;
                retire_symbol(meter, &symbol)?;
                return Ok(());
            }
            let required = seen
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.overflow_error())?;
            admit_collection_growth(meter, seen_capacity, required)?;
            meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
            reserve_set(meter, &mut seen, &mut seen_capacity, required)?;
            meter.nodes(1)?;
            meter.work(1)?;
            seen.insert(key);
            push_prepaid(meter, &mut unique, &mut unique_capacity, symbol)
        },
    )?;
    let key_bytes = symbol_key_bytes(meter, &unique, true)?;
    meter.sort(u64_len(meter, unique.len())?, key_bytes)?;
    unique.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.ty.cmp(&right.ty))
    });
    retire_collection(meter, seen.iter(), seen_capacity != 0, |meter, key| {
        retire_member_key(meter, key)
    })?;
    drop(seen);
    Ok(unique)
}

fn prefer_variants(meter: &dyn Budget, output: Vec<Symbol>) -> Result<Vec<Symbol>, CompilerError> {
    let output_owned = !output.is_empty();
    let mut variant_names = HashSet::new();
    let mut variant_capacity = 0;
    for symbol in &output {
        meter.work(1)?;
        if symbol.kind != SymbolKind::Variant {
            continue;
        }
        let key = copy_owned_text(meter, &symbol.name)?;
        meter.lookup(u64_len(meter, key.len())?)?;
        if variant_names.contains(&key) {
            retire_text(meter, &key)?;
            continue;
        }
        let required = variant_names
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        admit_collection_growth(meter, variant_capacity, required)?;
        meter.work(COLLECTION_ELEMENT_RETIREMENT_WORK)?;
        reserve_set(meter, &mut variant_names, &mut variant_capacity, required)?;
        meter.nodes(1)?;
        meter.work(1)?;
        variant_names.insert(key);
    }
    let mut filtered = Vec::new();
    let mut capacity = 0;
    retire_collection(meter, output.into_iter(), output_owned, |meter, symbol| {
        let keep = if symbol.kind == SymbolKind::Variant {
            true
        } else {
            meter.lookup(u64_len(meter, symbol.name.len())?)?;
            !variant_names.contains(&symbol.name)
        };
        if keep {
            push_prepaid(meter, &mut filtered, &mut capacity, symbol)?;
        } else {
            retire_symbol(meter, &symbol)?;
        }
        Ok(())
    })?;
    retire_string_set(meter, &variant_names, variant_capacity)?;
    drop(variant_names);
    Ok(filtered)
}

fn symbol_key_bytes(
    meter: &dyn Budget,
    output: &[Symbol],
    include_type: bool,
) -> Result<u64, CompilerError> {
    let mut total = 0u64;
    for symbol in output {
        meter.work(1)?;
        total = total
            .checked_add(u64_len(meter, symbol.name.len())?)
            .ok_or_else(|| meter.overflow_error())?;
        if include_type && let Some(ty) = &symbol.ty {
            total = total
                .checked_add(u64_len(meter, ty.len())?)
                .ok_or_else(|| meter.overflow_error())?;
        }
    }
    Ok(total)
}

fn symbol_hash_bytes(meter: &dyn Budget, symbol: &Symbol) -> Result<u64, CompilerError> {
    let mut total = u64_len(meter, symbol.name.len())?;
    if let Some(ty) = &symbol.ty {
        total = total
            .checked_add(u64_len(meter, ty.len())?)
            .ok_or_else(|| meter.overflow_error())?;
    }
    for effect in &symbol.required {
        total = total
            .checked_add(u64_len(meter, effect.len())?)
            .ok_or_else(|| meter.overflow_error())?;
    }
    if let Some(location) = &symbol.declared_at {
        total = total
            .checked_add(u64_len(meter, location.file.len())?)
            .ok_or_else(|| meter.overflow_error())?;
    }
    Ok(total)
}

impl ProgramView<'_> {
    pub(super) fn written_hole_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<(HoleAt, Ty)>, CompilerError> {
        Projection::run_view(*self, request, |projection| {
            projection.written_hole(file, offset)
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
            projection.written_context(file, offset, revision)
        })
    }
}
