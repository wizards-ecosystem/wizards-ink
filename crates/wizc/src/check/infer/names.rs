use crate::ast;
use crate::check::NameRes;
use crate::check::types::Row;
use crate::check::world::{TypeDef, ValueDef};
use crate::compiler_control::materialize::{reserve_next, reserve_vec, text_eq};
use wizir::ids::FnId;

use super::obligations::widenable;
use super::{CheckResult, Checker, Resolved, materialize};

pub(super) enum FirstLabel<'args> {
    None,
    One(&'args ast::Arg),
    Several,
}

impl Checker<'_> {
    /// What the name expression `expr`, spelled `name`, stands for: a local first, unless the compiler wrote it to resolve in the module's scope.
    pub(super) fn resolve_name(
        &mut self,
        expr: wizir::ids::ExprId,
        name: &str,
    ) -> CheckResult<Resolved> {
        if self.ast.is_prelude(expr) {
            return self.resolve_prelude_name(name);
        }
        if let Some(local) = self.resolve_local_at(expr, name)? {
            return Ok(local);
        }
        self.resolve_nonlocal_name(name)
    }

    pub(super) fn resolve_field_base_name(
        &mut self,
        expr: wizir::ids::ExprId,
        name: &str,
        member: &str,
    ) -> CheckResult<Resolved> {
        if let Some(local) = self.resolve_local_at(expr, name)? {
            return Ok(local);
        }
        if let Some(lookups) = self.lookup_dependencies {
            lookups.qualifier(self.budget, self.module_id, name, member)?;
        }
        self.budget.lookup(name.len() as u64)?;
        self.budget.lookup(member.len() as u64)?;
        if let Some(def) = self
            .world
            .field_type_qualifier_for_member(self.module_id, name, member)
        {
            return Ok(match def {
                TypeDef::Enum(id) => Resolved::EnumType(id),
                TypeDef::Struct(id) => Resolved::StructType(id),
            });
        }
        self.resolve_nonlocal_name(name)
    }

    pub(super) fn resolve_call_name(
        &mut self,
        expr: wizir::ids::ExprId,
        name: &str,
    ) -> CheckResult<Resolved> {
        let bounds = self.obligations.len();
        let resolved = self.resolve_name(expr, name)?;
        self.obligations
            .discard_lookup_bounds(bounds, self.budget)?;
        Ok(resolved)
    }

    pub(super) fn value_def_to_resolved(&mut self, def: ValueDef) -> CheckResult<Resolved> {
        self.budget.work(1)?;
        let world = self.world;
        Ok(match def {
            ValueDef::Fns(set) if set.len() != 1 => Resolved::Ambiguous,
            ValueDef::Fns(set) => {
                let id = set[0];
                let info = world.fn_info(id);
                let args = self.instantiate(&info.bounds, &info.name, widenable(world, info))?;
                let params = materialize::sequence(self.budget, &info.params, |param| {
                    self.instantiate_ty(&param.ty, &args)
                })?;
                let return_type = self.instantiate_ty(&info.return_type, &args)?;
                let row = Row::Uses(world.declared_row_in(self.budget, &info.declared_effects)?);
                Resolved::Value(
                    NameRes::Fn(id),
                    self.function_type(params, return_type, row)?,
                )
            }
            ValueDef::Const(id) => {
                let ty = match self.const_tys.get(id.0 as usize) {
                    Some(ty) => self.copy_ty(ty)?,
                    None => materialize::error_type(self.budget)?,
                };
                Resolved::Value(NameRes::Const(id), ty)
            }
            ValueDef::Builtins(set) => {
                if set.len() == 1 {
                    let signature = world.builtin(set[0]);
                    let bounds = self.builtin_bounds(set[0])?;
                    let args = self.instantiate(&bounds, &signature.written.name, None)?;
                    let params = materialize::sequence(self.budget, &signature.params, |param| {
                        self.instantiate_ty(param, &args)
                    })?;
                    let return_type = self.instantiate_ty(&signature.return_type, &args)?;
                    let row = Row::Uses(world.builtin_row_in(self.budget, signature)?);
                    Resolved::Value(
                        NameRes::Builtin(set[0]),
                        self.function_type(params, return_type, row)?,
                    )
                } else {
                    Resolved::Ambiguous
                }
            }
            ValueDef::Variant(enumeration, index) => {
                let info = world.enum_info(enumeration);
                let args = self.instantiate(&info.bounds, &info.name, None)?;
                let ty =
                    materialize::variant_value_type(self.budget, world, enumeration, index, &args)?;
                Resolved::Value(NameRes::Variant(enumeration, index), ty)
            }
        })
    }

    /// Whether the prelude has another function by the name of `id`.
    pub(super) fn shares_name_with_prelude(&self, name: &str, id: FnId) -> CheckResult<bool> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.value(self.budget, self.module_id, name)?;
        }
        self.budget.lookup(name.len() as u64)?;
        if let Some(prelude) = self.world.prelude_fns.get(name) {
            for known in prelude {
                self.budget.work(1)?;
                if *known != id {
                    return Ok(true);
                }
            }
        }
        self.budget.lookup(name.len() as u64)?;
        Ok(
            matches!(self.world.prelude_values.get(name), Some(ValueDef::Builtins(set)) if !set.is_empty()),
        )
    }

    pub(super) fn labeled_first<'args>(
        &self,
        name: &str,
        args: &'args [ast::Arg],
    ) -> CheckResult<FirstLabel<'args>> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.value(self.budget, self.module_id, name)?;
        }
        self.budget.lookup(name.len() as u64)?;
        let own = self
            .world
            .module(self.module_id)
            .values
            .get(name)
            .map_or(&[][..], ValueDef::fns);
        let mut ids = materialize::sequence(self.budget, own, |id| {
            self.budget.work(1)?;
            self.budget.nodes(1)?;
            Ok(*id)
        })?;
        let mut ids_capacity =
            crate::compiler_control::logical_capacity_growth(0, ids.len() as u64)
                .ok_or_else(|| self.budget.overflow_error())?;
        self.budget.lookup(name.len() as u64)?;
        if let Some(prelude) = self.world.prelude_fns.get(name) {
            let required = ids
                .len()
                .checked_add(prelude.len())
                .ok_or_else(|| self.budget.overflow_error())?;
            reserve_vec(self.budget, &mut ids, &mut ids_capacity, required)?;
            for id in prelude {
                self.budget.work(1)?;
                self.budget.nodes(1)?;
                ids.push(*id);
            }
        }
        let firsts = self.first_labels(ids, name)?;
        let mut named = Vec::new();
        let mut named_capacity = 0;
        let mut seen: Vec<&str> = Vec::new();
        let mut seen_capacity = 0;
        for arg in args {
            self.budget.work(1)?;
            let Some(label) = &arg.label else {
                continue;
            };
            let mut found = false;
            for first in &firsts {
                if text_eq(self.budget, first, &label.text)? {
                    found = true;
                    break;
                }
            }
            if !found {
                continue;
            }
            let mut duplicate = false;
            for previous in &seen {
                if text_eq(self.budget, previous, &label.text)? {
                    duplicate = true;
                    break;
                }
            }
            if !duplicate {
                let required = seen
                    .len()
                    .checked_add(1)
                    .ok_or_else(|| self.budget.overflow_error())?;
                reserve_vec(self.budget, &mut seen, &mut seen_capacity, required)?;
                reserve_vec(self.budget, &mut named, &mut named_capacity, required)?;
                seen.push(&label.text);
                named.push(arg);
            }
        }
        Ok(match named.as_slice() {
            [] => FirstLabel::None,
            [one] => FirstLabel::One(one),
            _ => FirstLabel::Several,
        })
    }

    fn resolve_local_at(
        &mut self,
        expr: wizir::ids::ExprId,
        name: &str,
    ) -> CheckResult<Option<Resolved>> {
        if self.ast.is_scoped(expr) {
            return Ok(None);
        }
        if let Some(marked) = self.resolve_marked_local(name)? {
            return Ok(Some(marked));
        }
        Ok(self
            .lookup_local(name)?
            .map(|(resolution, ty)| Resolved::Value(resolution, ty)))
    }

    fn resolve_nonlocal_name(&mut self, name: &str) -> CheckResult<Resolved> {
        if let Some(lookups) = self.lookup_dependencies {
            lookups.value(self.budget, self.module_id, name)?;
        }
        let world = self.world;
        let module = world.module(self.module_id);
        self.budget.lookup(name.len() as u64)?;
        if let Some(def) = module.values.get(name) {
            return self.value_def_to_resolved(materialize::copy_value_def(self.budget, def)?);
        }
        self.budget.lookup(name.len() as u64)?;
        if let Some(&id) = module.imports.get(name) {
            return Ok(Resolved::Module(id));
        }
        self.budget.lookup(name.len() as u64)?;
        if module.marked_imports.contains(name) {
            return Ok(Resolved::MarkedImport);
        }
        let variants = world.bare_variants_in(self.budget, self.module_id, name)?;
        if !variants.is_empty() {
            self.budget.lookup(name.len() as u64)?;
            return Ok(match module.types.get(name).copied() {
                Some(TypeDef::Struct(id)) => Resolved::StructVariants(id, variants),
                _ => Resolved::BareVariants(variants),
            });
        }
        if let Some(resolved) = self.prelude_value(name)? {
            return Ok(resolved);
        }
        self.budget.lookup(name.len() as u64)?;
        if let Some(def) = module.types.get(name) {
            return Ok(match *def {
                TypeDef::Enum(id) => Resolved::EnumType(id),
                TypeDef::Struct(id) => Resolved::StructType(id),
            });
        }
        self.budget.lookup(name.len() as u64)?;
        if let Some(TypeDef::Struct(id)) = world.public_prelude_type(name) {
            return Ok(Resolved::StructType(id));
        }
        Ok(world
            .prelude_enum(name)
            .map_or(Resolved::Unknown, Resolved::EnumType))
    }

    /// A name the compiler wrote to reach the prelude: a primitive or a prelude variant, never a module item.
    fn resolve_prelude_name(&mut self, name: &str) -> CheckResult<Resolved> {
        self.budget.lookup(name.len() as u64)?;
        if let Some(&ValueDef::Variant(enumeration, index)) = self.world.prelude_values.get(name) {
            return Ok(Resolved::BareVariants(vec![(enumeration, index)]));
        }
        Ok(self.prelude_value(name)?.unwrap_or(Resolved::Unknown))
    }

    fn prelude_value(&mut self, name: &str) -> CheckResult<Option<Resolved>> {
        let world = self.world;
        self.budget.lookup(name.len() as u64)?;
        if let Some(def) = world.prelude_values.get(name) {
            self.budget.lookup(name.len() as u64)?;
            if world.prelude_fns.contains_key(name)
                && !matches!(def, ValueDef::Builtins(set) if set.is_empty())
            {
                return Ok(Some(Resolved::Ambiguous));
            }
            return self
                .value_def_to_resolved(materialize::copy_value_def(self.budget, def)?)
                .map(Some);
        }
        self.budget.lookup(name.len() as u64)?;
        if let Some(set) = world.prelude_fns.get(name) {
            let value = materialize::copy_function_value(self.budget, set)?;
            return self.value_def_to_resolved(value).map(Some);
        }
        Ok(None)
    }

    fn first_labels(&self, ids: Vec<FnId>, name: &str) -> CheckResult<Vec<&str>> {
        let mut firsts = Vec::new();
        let mut capacity = 0;
        for id in ids {
            self.budget.work(1)?;
            if let Some(label) = self
                .world
                .fn_info(id)
                .params
                .first()
                .and_then(|param| param.label.as_deref())
            {
                reserve_next(self.budget, &mut firsts, &mut capacity)?;
                firsts.push(label);
            }
        }
        for witness in self.active_witnesses() {
            self.budget.work(1)?;
            for requirement in &self.world.interface_info(witness.interface).requirements {
                self.budget.work(1)?;
                if !text_eq(self.budget, &requirement.name, name)? {
                    continue;
                }
                if let Some(label) = requirement
                    .params
                    .first()
                    .and_then(|param| param.label.as_deref())
                {
                    reserve_next(self.budget, &mut firsts, &mut capacity)?;
                    firsts.push(label);
                }
            }
        }

        Ok(firsts)
    }
}
