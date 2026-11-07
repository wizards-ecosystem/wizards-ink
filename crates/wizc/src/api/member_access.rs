use crate::RootDatabase;
use crate::ast::{self, ExprId};
use crate::check::types::{EnumId, ModuleId, Ty};
use crate::check::world::{ReceiverUse, TypeDef};
use crate::check::{Binding, CaptureSource, NameRes};
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    admit_aggregate_owner, copy_prepaid_text, finish_owned, retire_aggregate_owner, retire_text,
    text_eq, u64_len,
};
use crate::compiler_control::{CompilerControl, CompilerError, CompilerRequest};
use crate::db::{AnalysisRole, SourceFile};
use crate::project::ModuleData;
use crate::span::Span;
use crate::syntax::token::TokenKind;

use super::{
    ProgramView, Session, Symbol, copy_prepaid_source_inputs, module_id, projection,
    publish_default,
};

pub(super) struct MemberAccess {
    receiver_start: u32,
    receiver_end: u32,
    operator: Span,
    optional: bool,
    pub(super) qualifier: Option<MemberQualifier>,
}

pub(super) struct MemberQualifier {
    pub(super) module: Option<(String, u32)>,
    pub(super) name: String,
    pub(super) at: u32,
}

pub(super) struct MapPlaceProjection {
    pub(super) ty: Ty,
    pub(super) direct: bool,
    pub(super) mutable: bool,
}

struct MemberSite<'site> {
    request: &'site CompilerRequest,
    index: usize,
    offset: u32,
    access: &'site MemberAccess,
}

impl Session {
    /// What can follow a member or path access: public module items, accessible fields or
    /// variants, and legal receiver-callable functions.
    pub fn members(&self, file: &str, offset: u32) -> Result<Vec<Symbol>, CompilerError> {
        publish_default(|request| self.members_with_request(request, file, offset))
    }

    pub fn members_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Vec<Symbol>, CompilerError> {
        Ok(self
            .member_context_with_request(request, file, offset)?
            .unwrap_or_default())
    }

    /// A member position and its legal candidates, including an empty set.
    pub fn member_context(
        &self,
        file: &str,
        offset: u32,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        publish_default(|request| self.member_context_with_request(request, file, offset))
    }

    pub fn member_context_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        let role = self.speculation_role_with_request(request, index, offset, "member-access")?;
        self.view()
            .member_context_in(request, file, offset, &self.db, &role, || {
                self.probe_member_context(request, file, offset, &role)
            })
    }

    fn probe_member_context(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        role: &AnalysisRole,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        self.with_inserted(request, file, offset, "member_probe", |probe, file, at| {
            probe.member_context_in(request, file, at, &self.db, role, || Ok(None))
        })
    }
}

impl ProgramView<'_> {
    pub(super) fn mutable_place(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        mut expr: ExprId,
    ) -> Result<bool, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        loop {
            meter.work(1)?;
            match &module.expr(expr).kind {
                ast::ExprKind::Name(name) => {
                    return self.mutable_name(projection, index, expr, name);
                }
                ast::ExprKind::Field {
                    base,
                    optional: false,
                    ..
                }
                | ast::ExprKind::Index { base, .. } => expr = *base,
                _ => return Ok(false),
            }
        }
    }

    pub(super) fn binding_at(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        name: &str,
        at: u32,
    ) -> Result<Option<&Binding>, CompilerError> {
        let meter = projection.meter();
        let found = innermost_binding(
            meter,
            &self.checked.module_tables[index].bindings,
            name,
            at,
            None,
        )?;
        meter.poll()?;
        Ok(found)
    }

    fn mutable_name(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        expr: ExprId,
        name: &str,
    ) -> Result<bool, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        let at = module.expr(expr).span.start;
        meter.lookup(4)?;
        let result = match tables.name_resolutions.get(&expr) {
            Some(NameRes::Local(_)) => self.binding_assignable(projection, index, name, at)?,
            Some(NameRes::Capture(capture)) => {
                self.mutable_capture(projection, index, name, at, *capture)?
            }
            None => {
                !enclosed_by_closure(meter, module, tables, at)?
                    && self.binding_assignable(projection, index, name, at)?
            }
            _ => false,
        };
        meter.poll()?;
        Ok(result)
    }

    fn binding_assignable(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        name: &str,
        at: u32,
    ) -> Result<bool, CompilerError> {
        Ok(self
            .binding_at(projection, index, name, at)?
            .is_some_and(|binding| binding.assignable))
    }

    fn mutable_capture(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        name: &str,
        at: u32,
        capture: u32,
    ) -> Result<bool, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        let mut closures = Vec::new();
        let mut closures_capacity = 0;
        let result = (|| {
            for closure in tables.closures.keys().copied() {
                meter.work(1)?;
                let span = module.expr(closure).span;
                if span.start <= at && at <= span.end {
                    projection::push_slot(meter, &mut closures, &mut closures_capacity, closure)?;
                }
            }
            let closure_count =
                u64::try_from(closures.len()).map_err(|_| meter.overflow_error())?;
            meter.sort(
                closure_count,
                closure_count
                    .checked_mul(4)
                    .ok_or_else(|| meter.overflow_error())?,
            )?;
            closures.sort_by_key(|closure| {
                let span = module.expr(*closure).span;
                span.end.saturating_sub(span.start)
            });

            let mut source = CaptureSource::Capture(capture);
            for closure in &closures {
                meter.work(1)?;
                let CaptureSource::Capture(capture) = source else {
                    break;
                };
                meter.lookup(4)?;
                let Some(info) = tables.closures.get(closure) else {
                    return Ok(false);
                };
                if info.escaping {
                    return Ok(false);
                }
                meter.work(1)?;
                let Some(next) = info.captures.get(capture as usize) else {
                    return Ok(false);
                };
                source = *next;
            }
            let result = matches!(source, CaptureSource::Local(_))
                && self.binding_assignable(projection, index, name, at)?;
            meter.poll()?;
            Ok(result)
        })();
        projection::finish_scalar_buffer(meter, closures, closures_capacity, result)
    }

    fn member_context_in(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
        db: &RootDatabase,
        role: &AnalysisRole,
        fallback: impl Fn() -> Result<Option<Vec<Symbol>>, CompilerError>,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        request.poll()?;
        projection::Projection::run_view(*self, request, |projection| {
            let Some(index) = projection.index_of(file)? else {
                return Ok(None);
            };
            let source = &self.modules[index].source;
            let Some(head) = source.get(..offset as usize) else {
                return Ok(None);
            };
            let (path, input_head) =
                copy_prepaid_source_inputs(request.control(), &self.modules[index].path, head)?;
            let lexed = request.control().speculate(|| {
                db.with_database(|database| {
                    let input = SourceFile::new(request, database, &path, &input_head)?;
                    request.lex_for_role(database, input, role)
                })
            })?;
            let Some(access) = member_access_with_request(request, head, &lexed)? else {
                return Ok(None);
            };
            let site = MemberSite {
                request,
                index,
                offset,
                access: &access,
            };
            let result = self.access_members(projection, &site, &fallback);
            finish_member_access(request.control(), access, result)
        })
    }

    fn access_members(
        &self,
        projection: &mut projection::Projection<'_, '_>,
        site: &MemberSite<'_>,
        fallback: &impl Fn() -> Result<Option<Vec<Symbol>>, CompilerError>,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        let MemberSite {
            request,
            index,
            offset,
            access,
        } = *site;
        let mut symbols = Vec::new();
        let mut capacity = 0;
        let mut enum_qualifier = false;
        if !access.optional
            && let Some(qualifier) = &access.qualifier
            && let Some(target) = self.member_module_qualifier(projection, index, qualifier)?
        {
            return Ok(Some(projection.module_members(
                target,
                self.type_position(projection, index, access.operator.start)?,
            )?));
        }
        if !access.optional
            && let Some(qualifier) = &access.qualifier
            && let Some(enum_id) = self.member_enum_qualifier(projection, index, qualifier)?
        {
            enum_qualifier = true;
            self.append_enum_variants(projection, request, enum_id, &mut symbols, &mut capacity)?;
        }
        if let Some(qualifier) = access.qualifier.as_ref()
            && projection.append_qualifier_candidates(
                index,
                qualifier,
                offset,
                &mut symbols,
                &mut capacity,
            )?
        {
            return projection::finish_qualifier_members(request, symbols).map(Some);
        }
        if enum_qualifier {
            return projection::sort_member_names(request, symbols).map(Some);
        }
        let receiver = self.member_receiver(projection, index, access)?;
        let Some(receiver) = receiver else {
            if symbols.is_empty() {
                return fallback();
            }
            return projection::sort_member_names(request, symbols).map(Some);
        };
        self.receiver_members(projection, site, receiver, symbols, capacity, fallback)
    }

    fn append_enum_variants(
        &self,
        projection: &mut projection::Projection<'_, '_>,
        request: &CompilerRequest,
        enum_id: EnumId,
        symbols: &mut Vec<Symbol>,
        capacity: &mut u64,
    ) -> Result<(), CompilerError> {
        let info = self.checked.world.enum_info(enum_id);
        for (variant, (name, _)) in info.variants.iter().enumerate() {
            request.control().charge_work(1)?;
            let variant = u32::try_from(variant)
                .map_err(|_| request.control().stop_error(CompilerError::Invalidated))?;
            let symbol = projection.variant_symbol(name, enum_id, variant)?;
            projection::append_symbol(request, symbols, capacity, symbol)?;
        }
        Ok(())
    }

    fn receiver_members(
        &self,
        projection: &mut projection::Projection<'_, '_>,
        site: &MemberSite<'_>,
        receiver: ExprId,
        mut symbols: Vec<Symbol>,
        mut capacity: u64,
        fallback: &impl Fn() -> Result<Option<Vec<Symbol>>, CompilerError>,
    ) -> Result<Option<Vec<Symbol>>, CompilerError> {
        let MemberSite {
            request,
            index,
            offset,
            access,
        } = *site;
        let map_place = if access.optional {
            None
        } else {
            projection.map_place_projection_type(index, receiver)?
        };
        let meter = request.control();
        let Some(mut ty) = self.receiver_ty(projection, index, receiver, map_place.as_ref())?
        else {
            return fallback();
        };
        if access.optional {
            let Some(unwrapped) = self.unwrapped_option(projection, ty)? else {
                return Ok(Some(Vec::new()));
            };
            ty = unwrapped;
        }
        let place_only = map_place.as_ref().is_some_and(|place| !place.direct);
        if map_place
            .as_ref()
            .is_some_and(|place| !place.direct && !place.mutable)
        {
            projection::retire_ty(meter, &ty)?;
            if let Some(place) = map_place {
                projection.retire_map_place_projection(place)?;
            }
            return Ok(Some(symbols));
        }
        if place_only {
            let place = map_place
                .as_ref()
                .ok_or_else(|| meter.stop_error(CompilerError::Invalidated))?;
            let replacement = projection.copy_ty(&place.ty)?;
            projection::retire_ty(meter, &ty)?;
            ty = replacement;
        }
        projection.append_fields(module_id(index), &ty, &mut symbols, &mut capacity)?;
        let receiver_use = if place_only {
            ReceiverUse::Inout
        } else if access.optional || map_place.is_some() {
            ReceiverUse::Read
        } else if self.mutable_place(projection, index, receiver)? {
            ReceiverUse::Any
        } else {
            ReceiverUse::Read
        };
        let caller_bounds = match projection.fn_at(index, offset)? {
            Some(id) => {
                request.work(1)?;
                self.checked.world.fn_info(id).bounds.as_slice()
            }
            None => &[],
        };
        projection.append_ufcs_candidates(
            module_id(index),
            projection::DotReceiver {
                ty: &ty,
                usage: receiver_use,
            },
            caller_bounds,
            &mut symbols,
            &mut capacity,
        )?;
        if let Some(place) = map_place
            .as_ref()
            .filter(|place| place.direct && place.mutable)
        {
            projection.append_fields(module_id(index), &place.ty, &mut symbols, &mut capacity)?;
            projection.append_ufcs_candidates(
                module_id(index),
                projection::DotReceiver {
                    ty: &place.ty,
                    usage: ReceiverUse::Inout,
                },
                caller_bounds,
                &mut symbols,
                &mut capacity,
            )?;
        }
        projection::retire_ty(meter, &ty)?;
        if let Some(place) = map_place {
            projection.retire_map_place_projection(place)?;
        }
        projection::finish_members(request, symbols).map(Some)
    }

    fn receiver_ty(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        receiver: ExprId,
        map_place: Option<&MapPlaceProjection>,
    ) -> Result<Option<Ty>, CompilerError> {
        projection.meter().lookup(4)?;
        let tables = &self.checked.module_tables[index];
        let direct_ty = tables
            .expr_tys
            .get(&receiver)
            .map(|ty| projection.copy_ty(ty))
            .transpose()?;
        let inferred_ty = match direct_ty {
            Some(ty) => Some(ty),
            None => projection
                .place_projection_type(index, receiver)?
                .map(|(ty, _)| ty),
        };
        Ok(match inferred_ty {
            Some(ty) => Some(ty),
            None => match map_place {
                Some(place) if place.direct => Some(projection.option_ty(&place.ty)?),
                Some(place) => Some(projection.copy_ty(&place.ty)?),
                None => None,
            },
        })
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "the type passed in is retired here"
    )]
    fn unwrapped_option(
        &self,
        projection: &projection::Projection<'_, '_>,
        ty: Ty,
    ) -> Result<Option<Ty>, CompilerError> {
        let meter = projection.meter();
        let Ty::Enum(id, args) = &ty else {
            projection::retire_ty(meter, &ty)?;
            return Ok(None);
        };
        if *id != self.checked.world.option || args.len() != 1 {
            projection::retire_ty(meter, &ty)?;
            return Ok(None);
        }
        let unwrapped = projection.copy_ty(&args[0])?;
        projection::retire_ty(meter, &ty)?;
        Ok(Some(unwrapped))
    }

    fn member_module_qualifier(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        qualifier: &MemberQualifier,
    ) -> Result<Option<ModuleId>, CompilerError> {
        if qualifier.module.is_some()
            || projection.visible_binding(index, &qualifier.name, qualifier.at)?
        {
            return Ok(None);
        }
        let meter = projection.meter();
        let current = self.checked.world.module(module_id(index));
        charge_name_lookup(meter, &qualifier.name)?;
        if current.values.contains_key(&qualifier.name) {
            return Ok(None);
        }
        charge_name_lookup(meter, &qualifier.name)?;
        let found = current.imports.get(&qualifier.name).copied();
        meter.poll()?;
        Ok(found)
    }

    fn type_position(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        at: u32,
    ) -> Result<bool, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        for ty in &module.types {
            meter.work(1)?;
            if ty.span.start <= at && at <= ty.span.end {
                return Ok(true);
            }
        }
        for pat in &module.pats {
            meter.work(1)?;
            if pat.span.start <= at && at <= pat.span.end {
                return Ok(true);
            }
        }
        meter.poll()?;
        Ok(false)
    }

    fn member_enum_qualifier(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        qualifier: &MemberQualifier,
    ) -> Result<Option<EnumId>, CompilerError> {
        let meter = projection.meter();
        let current = module_id(index);
        let id = match &qualifier.module {
            None => self.unqualified_enum(projection, index, qualifier)?,
            Some((alias, alias_at)) => {
                self.aliased_enum(projection, index, alias, *alias_at, qualifier)?
            }
        };
        let Some(id) = id else {
            return Ok(None);
        };
        let info = self.checked.world.enum_info(id);
        meter.poll()?;
        Ok((info.module == current || info.public && !info.opaque).then_some(id))
    }

    fn unqualified_enum(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        qualifier: &MemberQualifier,
    ) -> Result<Option<EnumId>, CompilerError> {
        let meter = projection.meter();
        if projection.visible_binding(index, &qualifier.name, qualifier.at)? {
            return Ok(None);
        }
        let info = self.checked.world.module(module_id(index));
        charge_name_lookup(meter, &qualifier.name)?;
        let definition = if let Some(definition) = info.types.get(&qualifier.name).copied() {
            Some(definition)
        } else {
            charge_name_lookup(meter, &qualifier.name)?;
            if info.values.contains_key(&qualifier.name) {
                return Ok(None);
            }
            charge_name_lookup(meter, &qualifier.name)?;
            if info.imports.contains_key(&qualifier.name) {
                return Ok(None);
            }
            self.prelude_enum(meter, &qualifier.name)?
        };
        Ok(match definition {
            Some(TypeDef::Enum(id)) => Some(id),
            Some(TypeDef::Struct(_)) | None => None,
        })
    }

    fn prelude_enum(
        &self,
        meter: &CompilerControl,
        name: &str,
    ) -> Result<Option<TypeDef>, CompilerError> {
        for (enum_index, info) in self
            .checked
            .world
            .enums
            .iter()
            .take(crate::check::world::PRELUDE_ENUMS)
            .enumerate()
        {
            meter.work(1)?;
            if info.module == ModuleId(0) && text_eq(meter, &info.name, name)? {
                let enum_index = u32::try_from(enum_index).map_err(|_| meter.overflow_error())?;
                return Ok(Some(TypeDef::Enum(EnumId(enum_index))));
            }
        }
        Ok(None)
    }

    fn aliased_enum(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        alias: &str,
        alias_at: u32,
        qualifier: &MemberQualifier,
    ) -> Result<Option<EnumId>, CompilerError> {
        let meter = projection.meter();
        let info = self.checked.world.module(module_id(index));
        if projection.visible_binding(index, alias, alias_at)? {
            return Ok(None);
        }
        charge_name_lookup(meter, alias)?;
        if info.values.contains_key(alias) {
            return Ok(None);
        }
        charge_name_lookup(meter, alias)?;
        let Some(target) = info.imports.get(alias).copied() else {
            return Ok(None);
        };
        let target_info = self.checked.world.module(target);
        charge_name_lookup(meter, &qualifier.name)?;
        Ok(match target_info.types.get(&qualifier.name).copied() {
            Some(TypeDef::Enum(id)) if self.checked.world.enum_info(id).module == target => {
                Some(id)
            }
            _ => None,
        })
    }

    fn member_receiver(
        &self,
        projection: &projection::Projection<'_, '_>,
        index: usize,
        access: &MemberAccess,
    ) -> Result<Option<ExprId>, CompilerError> {
        let meter = projection.meter();
        let module = &self.modules[index].lowered.module;
        if let Some(base) = method_call_receiver(meter, module, access)? {
            return Ok(Some(base));
        }
        if let Some(base_span) = field_base_span(meter, &self.modules[index], access)?
            && let Some(best) = widest_expr_within(meter, module, base_span)?
        {
            return Ok(Some(best));
        }
        if let Some(exact) = widest_expr_ending_at(meter, module, access.receiver_end)? {
            return Ok(Some(exact));
        }
        if let Some(expr) = projection.expr_at(index, access.receiver_start)? {
            meter.work(1)?;
            if !matches!(module.expr(expr).kind, ast::ExprKind::Missing(_)) {
                return Ok(Some(expr));
            }
        }
        if let Some(expr) = projection.first_non_missing_widening(index, access.receiver_start)? {
            return Ok(Some(expr));
        }
        meter.poll()?;
        Ok(None)
    }
}

pub(super) fn member_access_with_request(
    request: &CompilerRequest,
    head: &str,
    lexed: &crate::syntax::lexer::Lexed,
) -> Result<Option<MemberAccess>, CompilerError> {
    let meter = request.control();
    let Some(mut index) = member_operator_end(meter, lexed)? else {
        return Ok(None);
    };
    let Some(operator_index) = index.checked_sub(1) else {
        return Ok(None);
    };
    meter.work(1)?;
    let Some(operator) = lexed.tokens.get(operator_index) else {
        return Ok(None);
    };
    let optional = match operator.kind {
        TokenKind::Dot => false,
        TokenKind::QuestionDot => true,
        _ => return Ok(None),
    };
    index -= 1;
    index = skip_member_trivia(meter, lexed, index)?;
    let Some(receiver_index) = index.checked_sub(1) else {
        return Ok(None);
    };
    meter.work(1)?;
    let Some(receiver) = lexed.tokens.get(receiver_index) else {
        return Ok(None);
    };
    let qualifier = if receiver.kind == TokenKind::Ident {
        member_qualifier(meter, head, lexed, receiver_index)?
    } else {
        None
    };
    admit_aggregate_owner(meter)?;
    let access = MemberAccess {
        receiver_start: receiver.span.start,
        receiver_end: receiver.span.end,
        operator: operator.span,
        optional,
        qualifier,
    };
    meter.poll()?;
    Ok(Some(access))
}

pub(super) fn finish_member_access<T>(
    budget: &dyn Budget,
    access: MemberAccess,
    result: Result<T, CompilerError>,
) -> Result<T, CompilerError> {
    finish_owned(budget, access, result, retire_member_access)
}

pub(super) fn innermost_binding<'tables>(
    budget: &dyn Budget,
    bindings: &'tables [Binding],
    name: &str,
    at: u32,
    declared: Option<Span>,
) -> Result<Option<&'tables Binding>, CompilerError> {
    let mut best: Option<(&Binding, (u32, u32))> = None;
    for binding in bindings {
        budget.work(1)?;
        if !text_eq(budget, &binding.name, name)?
            || binding.over.start > at
            || at > binding.over.end
            || binding.visible_from > at && declared != Some(binding.declaration)
        {
            continue;
        }
        let key = (binding.over.len(), u32::MAX - binding.declaration.start);
        if best.is_none_or(|(_, best_key)| key < best_key) {
            best = Some((binding, key));
        }
    }
    Ok(best.map(|(binding, _)| binding))
}

fn enclosed_by_closure(
    meter: &CompilerControl,
    module: &ast::Module,
    tables: &crate::check::ModuleTables,
    at: u32,
) -> Result<bool, CompilerError> {
    // Every key is charged: stopping early would tie the bill to hash order.
    let mut enclosed = false;
    for closure in tables.closures.keys() {
        meter.work(1)?;
        let span = module.expr(*closure).span;
        enclosed |= span.start <= at && at <= span.end;
    }
    Ok(enclosed)
}

fn charge_name_lookup(meter: &CompilerControl, name: &str) -> Result<(), CompilerError> {
    meter.lookup(u64_len(meter, name.len())?)
}

fn method_call_receiver(
    meter: &CompilerControl,
    module: &ast::Module,
    access: &MemberAccess,
) -> Result<Option<ExprId>, CompilerError> {
    for expr in &module.exprs {
        meter.work(1)?;
        if let ast::ExprKind::MethodCall {
            base,
            access_span: Some(span),
            ..
        } = &expr.kind
            && *span == access.operator
        {
            return Ok(Some(*base));
        }
    }
    Ok(None)
}

fn field_base_span(
    meter: &CompilerControl,
    data: &ModuleData,
    access: &MemberAccess,
) -> Result<Option<Span>, CompilerError> {
    let tree = &data.parsed.tree;
    let operator_kind = if access.optional {
        TokenKind::QuestionDot
    } else {
        TokenKind::Dot
    };
    let mut field = None;
    let mut field_width = u32::MAX;
    for (node_index, node) in tree.nodes.iter().enumerate() {
        meter.work(1)?;
        if node.kind != crate::syntax::kind::NodeKind::FieldExpr {
            continue;
        }
        let mut matched = false;
        for child in &node.children {
            meter.work(1)?;
            let crate::syntax::tree::Child::Token(token) = child else {
                continue;
            };
            let Some(token) = data.lexed.tokens.get(*token as usize) else {
                return Err(meter.stop_error(CompilerError::Invalidated));
            };
            if crate::syntax::tree::is_trivia(token.kind) {
                continue;
            }
            if token.kind == operator_kind {
                matched = token.span == access.operator;
                break;
            }
        }
        if !matched {
            continue;
        }
        let width = node.span.end.saturating_sub(node.span.start);
        if width < field_width {
            let node_index = u32::try_from(node_index).map_err(|_| meter.overflow_error())?;
            field = Some(crate::syntax::tree::NodeId(node_index));
            field_width = width;
        }
    }
    let mut base = None;
    let mut base_end = 0;
    if let Some(field) = field {
        for child in &tree.node(field).children {
            meter.work(1)?;
            let crate::syntax::tree::Child::Node(child) = child else {
                continue;
            };
            let span = tree.node(*child).span;
            if span.end <= access.operator.start && (base.is_none() || span.end >= base_end) {
                base = Some(*child);
                base_end = span.end;
            }
        }
    }
    Ok(base.map(|base| tree.node(base).span))
}

fn widest_expr_within(
    meter: &CompilerControl,
    module: &ast::Module,
    base_span: Span,
) -> Result<Option<ExprId>, CompilerError> {
    let mut best = None;
    let mut best_width = 0;
    for (expr_index, expr) in module.exprs.iter().enumerate() {
        meter.work(1)?;
        if base_span.start <= expr.span.start
            && expr.span.end <= base_span.end
            && expr.span.end > expr.span.start
        {
            let width = expr.span.end - expr.span.start;
            if width >= best_width {
                let expr_index = u32::try_from(expr_index).map_err(|_| meter.overflow_error())?;
                best = Some(ExprId(expr_index));
                best_width = width;
            }
        }
    }
    Ok(best)
}

fn widest_expr_ending_at(
    meter: &CompilerControl,
    module: &ast::Module,
    receiver_end: u32,
) -> Result<Option<ExprId>, CompilerError> {
    let mut exact = None;
    let mut exact_width = 0;
    for (expr_index, expr) in module.exprs.iter().enumerate() {
        meter.work(1)?;
        if expr.span.end == receiver_end
            && expr.span.end > expr.span.start
            && !matches!(expr.kind, ast::ExprKind::Missing(_))
        {
            let width = expr.span.end - expr.span.start;
            if width >= exact_width {
                let expr_index = u32::try_from(expr_index).map_err(|_| meter.overflow_error())?;
                exact = Some(ExprId(expr_index));
                exact_width = width;
            }
        }
    }
    Ok(exact)
}

fn member_operator_end(
    meter: &CompilerControl,
    lexed: &crate::syntax::lexer::Lexed,
) -> Result<Option<usize>, CompilerError> {
    let mut index = lexed.tokens.len();
    let mut trailing_trivia = false;
    let mut newline_after = false;
    while index > 0 {
        meter.work(1)?;
        match lexed.tokens[index - 1].kind {
            TokenKind::Eof | TokenKind::StringRejected | TokenKind::HoleRejected => index -= 1,
            TokenKind::Newline => {
                trailing_trivia = true;
                newline_after = true;
                index -= 1;
            }
            TokenKind::Whitespace => {
                trailing_trivia = true;
                index -= 1;
            }
            TokenKind::Comment | TokenKind::DocComment => {
                if !newline_after {
                    return Ok(None);
                }
                trailing_trivia = true;
                index -= 1;
            }
            _ => break,
        }
    }
    if !trailing_trivia && index > 0 && lexed.tokens[index - 1].kind == TokenKind::Ident {
        index = skip_member_trivia(meter, lexed, index - 1)?;
    }
    Ok(Some(index))
}

fn skip_member_trivia(
    meter: &CompilerControl,
    lexed: &crate::syntax::lexer::Lexed,
    mut index: usize,
) -> Result<usize, CompilerError> {
    while index > 0 && member_trivia(lexed.tokens[index - 1].kind) {
        meter.work(1)?;
        index -= 1;
    }
    Ok(index)
}

fn member_qualifier(
    meter: &CompilerControl,
    head: &str,
    lexed: &crate::syntax::lexer::Lexed,
    receiver_index: usize,
) -> Result<Option<MemberQualifier>, CompilerError> {
    let receiver = &lexed.tokens[receiver_index];
    let Some(name) = head.get(receiver.span.start as usize..receiver.span.end as usize) else {
        return Ok(None);
    };
    let mut before = skip_member_trivia(meter, lexed, receiver_index)?;
    let module = if before > 0 && is_member_operator(lexed.tokens[before - 1].kind) {
        if lexed.tokens[before - 1].kind == TokenKind::QuestionDot {
            return Ok(None);
        }
        before = skip_member_trivia(meter, lexed, before - 1)?;
        let Some(alias_index) = before.checked_sub(1) else {
            return Ok(None);
        };
        meter.work(1)?;
        let Some(alias) = lexed.tokens.get(alias_index) else {
            return Ok(None);
        };
        if alias.kind != TokenKind::Ident {
            return Ok(None);
        }
        let before_alias = skip_member_trivia(meter, lexed, alias_index)?;
        if before_alias > 0 && is_member_operator(lexed.tokens[before_alias - 1].kind) {
            return Ok(None);
        }
        let Some(text) = head.get(alias.span.start as usize..alias.span.end as usize) else {
            return Ok(None);
        };
        Some((text, alias.span.start))
    } else {
        None
    };
    let name = copy_prepaid_text(meter, name)?;
    let module = match module {
        Some((text, at)) => Some((copy_prepaid_text(meter, text)?, at)),
        None => None,
    };
    admit_aggregate_owner(meter)?;
    Ok(Some(MemberQualifier {
        module,
        name,
        at: receiver.span.start,
    }))
}

fn retire_member_access(budget: &dyn Budget, access: &MemberAccess) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    if let Some(qualifier) = &access.qualifier {
        retire_aggregate_owner(budget)?;
        if let Some((module, _)) = &qualifier.module {
            retire_text(budget, module)?;
        }
        retire_text(budget, &qualifier.name)?;
    }
    budget.poll()
}

fn member_trivia(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Whitespace | TokenKind::Newline | TokenKind::Comment | TokenKind::DocComment
    )
}

fn is_member_operator(kind: TokenKind) -> bool {
    matches!(kind, TokenKind::Dot | TokenKind::QuestionDot)
}
