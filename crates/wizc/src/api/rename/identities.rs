use std::collections::HashMap;

use super::edits::insert_change;
use super::occurrences::{module_id, nest};
use super::{IDENTITY_KEY_BYTES, Identity, Occurrence, Role, module_index};
use crate::api::Session;
use crate::ast::{self, ExprId};
use crate::check::effects::EffectId;
use crate::check::types::{FnId, InterfaceId, ModuleId, StructId, Ty};
use crate::check::world::TypeDef;
use crate::check::{CallTarget, NameRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{
    Budget, append_owned_text, copy_owned_text, finish_owned, format_owned_text, retire_text,
    text_eq, u64_len,
};
use crate::naming::{NameClass, is_canonical_in};
use crate::span::Span;

impl Session {
    pub(super) fn identity_name<'a>(
        &'a self,
        meter: &dyn Budget,
        identity: Identity,
    ) -> Result<Option<(&'a str, NameClass)>, CompilerError> {
        let world = &self.checked.world;
        meter.work(1)?;
        let value = match identity {
            Identity::Module(index) => self
                .modules
                .get(index)
                .map(|module| (module.name.as_str(), NameClass::Snake)),
            Identity::ImportBinding(index, span) => Some((
                span.text(&self.modules[index].source),
                self.import_binding_class(meter, index, span)?,
            )),
            Identity::Function(id) => Some((world.fn_info(id).name.as_str(), NameClass::Snake)),
            Identity::Constant(id) => Some((world.const_info(id).name.as_str(), NameClass::Snake)),
            Identity::Struct(id) => {
                Some((world.struct_info(id).name.as_str(), NameClass::UpperCamel))
            }
            Identity::Enum(id) => Some((world.enum_info(id).name.as_str(), NameClass::UpperCamel)),
            Identity::Variant(id, variant) => world
                .enum_info(id)
                .variants
                .get(variant as usize)
                .map(|(name, _)| (name.as_str(), NameClass::UpperCamel)),
            Identity::Field(id, field) => world
                .struct_info(id)
                .fields
                .get(field as usize)
                .map(|(name, _)| (name.as_str(), NameClass::Snake)),
            Identity::VariantField(id, variant, field) => world
                .enum_info(id)
                .variant_labels(variant)
                .get(field as usize)
                .map(|name| (name.as_str(), NameClass::Snake)),
            Identity::Generic(index, span) => Some((
                span.text(&self.modules[index].source),
                NameClass::UpperCamel,
            )),
            Identity::Binding(index, span) => {
                Some((span.text(&self.modules[index].source), NameClass::Binder))
            }
            Identity::Interface(index, span) => Some((
                span.text(&self.modules[index].source),
                NameClass::UpperCamel,
            )),
            Identity::Requirement(interface, requirement) => world
                .interface_info(interface)
                .requirements
                .get(requirement as usize)
                .map(|requirement| (requirement.name.as_str(), NameClass::Snake)),
            Identity::Effect(id) => {
                let path = world.effects.path(id);
                meter.work(
                    u64_len(meter, path.len())?
                        .checked_add(1)
                        .ok_or_else(|| meter.overflow_error())?,
                )?;
                path.rsplit('.').next().map(|name| (name, NameClass::Snake))
            }
        };
        meter.poll()?;
        Ok(value)
    }

    pub(super) fn name_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        resolution: NameRes,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        meter.work(1)?;
        let identity = match resolution {
            NameRes::Local(_) | NameRes::Capture(_) => {
                let Some(expr) = self.rename_expr_at(meter, index, offset)? else {
                    return Ok(None);
                };
                let ast::ExprKind::Name(name) = &self.modules[index].lowered.module.expr(expr).kind
                else {
                    return Ok(None);
                };
                self.binding_identity(meter, index, name, offset)?
            }
            NameRes::Const(id) => Some(Identity::Constant(id)),
            NameRes::Fn(id) => Some(self.function_identity(meter, id)?),
            NameRes::Variant(id, variant) => Some(Identity::Variant(id, variant)),
            NameRes::StructCtor(id) => Some(Identity::Struct(id)),
            NameRes::Builtin(_) => None,
        };
        meter.poll()?;
        Ok(identity)
    }

    /// What a call names: an implementation is renamed with its requirement.
    pub(super) fn target_identity(
        &self,
        meter: &dyn Budget,
        target: CallTarget,
    ) -> Result<Option<Identity>, CompilerError> {
        Ok(match target {
            CallTarget::Fn(id) => Some(self.function_identity(meter, id)?),
            CallTarget::StructCtor(id) | CallTarget::StructUpdate(id) => Some(Identity::Struct(id)),
            CallTarget::Variant(id, variant) => Some(Identity::Variant(id, variant)),
            CallTarget::Requirement {
                interface,
                requirement,
                ..
            } => Some(Identity::Requirement(interface, requirement)),
            CallTarget::Builtin(_) | CallTarget::Value => None,
        })
    }

    /// A function, or the requirement it implements.
    pub(super) fn function_identity(
        &self,
        meter: &dyn Budget,
        id: FnId,
    ) -> Result<Identity, CompilerError> {
        let world = &self.checked.world;
        meter.work(1)?;
        let Some(conformance) = world.fn_info(id).conformance else {
            return Ok(Identity::Function(id));
        };
        let info = world.conformance_info(conformance);
        let Some(interface) = info.interface else {
            return Ok(Identity::Function(id));
        };
        for (position, implementation) in info.implementations.iter().enumerate() {
            meter.work(1)?;
            if *implementation == Some(id) {
                let requirement = u32::try_from(position).map_err(|_| meter.overflow_error())?;
                return Ok(Identity::Requirement(interface, requirement));
            }
        }
        Ok(Identity::Function(id))
    }

    /// The registered interface an `interface` item of `module` declares.
    pub(super) fn declared_interface(
        &self,
        meter: &dyn Budget,
        module: ModuleId,
        def: &ast::InterfaceDef,
    ) -> Result<Option<InterfaceId>, CompilerError> {
        let world = &self.checked.world;
        meter.lookup(u64_len(meter, def.name.text.len())?)?;
        Ok(world
            .module(module)
            .interfaces
            .get(&def.name.text)
            .copied()
            .filter(|id| {
                let info = world.interface_info(*id);
                info.module == module && info.span == def.span
            }))
    }

    pub(super) fn binding_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        let name_len = u32::try_from(name.len()).map_err(|_| meter.overflow_error())?;
        let declaration = Span::new(
            offset,
            offset
                .checked_add(name_len)
                .ok_or_else(|| meter.overflow_error())?,
        );
        let mut best: Option<(Span, (u32, u32))> = None;
        for binding in &self.checked.module_tables[index].bindings {
            meter.work(1)?;
            if !text_eq(meter, &binding.name, name)?
                || binding.over.start > offset
                || offset > binding.over.end
                || binding.decl != declaration && binding.visible_from > offset
            {
                continue;
            }
            let key = (binding.over.len(), u32::MAX - binding.decl.start);
            if best.is_none_or(|(_, best_key)| key < best_key) {
                best = Some((binding.decl, key));
            }
        }
        meter.poll()?;
        Ok(best.map(|(span, _)| Identity::Binding(index, span)))
    }

    pub(super) fn generic_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        let module = &self.modules[index].lowered.module;
        let contains = |span: Span| span.start <= offset && offset <= span.end;
        // A conformance's parameters are in scope in its functions, and an
        // interface's in its requirements: the innermost scope comes first.
        let mut scopes: [Option<(Span, &[ast::GenericParam])>; 2] = [None, None];
        for item in module.written_items() {
            meter.work(1)?;
            let candidate = match item {
                ast::Item::Struct(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Enum(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Fn(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Conform(def) if contains(def.span) => {
                    Some((def.span, &def.generics[..]))
                }
                ast::Item::Interface(def) if contains(def.span) => {
                    for requirement in &def.requirements {
                        meter.work(1)?;
                        if contains(requirement.span) {
                            nest(&mut scopes, (requirement.span, &requirement.generics));
                        }
                    }
                    Some((def.span, &def.generics[..]))
                }
                _ => None,
            };
            if let Some(scope) = candidate {
                nest(&mut scopes, scope);
            }
        }
        for (_, generics) in scopes.into_iter().flatten() {
            for generic in generics {
                meter.work(1)?;
                if text_eq(meter, &generic.name.text, name)? {
                    return Ok(Some(Identity::Generic(index, generic.name.span)));
                }
            }
        }
        meter.poll()?;
        Ok(None)
    }

    pub(super) fn local_type_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        let definition = map_get(
            meter,
            &self.checked.world.module(module_id(meter, index)?).types,
            name,
        )?;
        Ok(definition.map(|definition| type_identity(*definition)))
    }

    pub(super) fn module_type_identity(
        &self,
        meter: &dyn Budget,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        meter.lookup(u64_len(meter, name.len())?)?;
        let result = self
            .checked
            .world
            .declared_type(module, name)
            .map(type_identity);
        meter.poll()?;
        Ok(result)
    }

    pub(super) fn import_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            let Some(binding) = import.bound_name() else {
                continue;
            };
            if text_eq(meter, &binding.text, name)? {
                return Ok(Some(Identity::ImportBinding(index, binding.span)));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    /// Interfaces are not registered until their checker lands, so this
    /// reads the declaration.
    pub(super) fn local_interface(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            if let ast::Item::Interface(def) = item
                && !def.name.text.is_empty()
                && text_eq(meter, &def.name.text, name)?
            {
                return Ok(Some(Identity::Interface(index, def.name.span)));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    /// The project module a path's first segment names.
    pub(super) fn project_module(
        &self,
        meter: &dyn Budget,
        name: &str,
    ) -> Result<Option<usize>, CompilerError> {
        for (index, data) in self.modules.iter().enumerate() {
            meter.work(1)?;
            if !data.is_standard() && text_eq(meter, &data.name, name)? {
                return Ok(Some(index));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    /// `import shapes.Describe`, where `shapes` declares the interface.
    pub(super) fn imported_interface(
        &self,
        meter: &dyn Budget,
        import: &ast::Import,
    ) -> Result<Option<Identity>, CompilerError> {
        let [module, name] = import.path.as_slice() else {
            return Ok(None);
        };
        for (target, data) in self.modules.iter().enumerate() {
            meter.work(1)?;
            if !data.is_standard() && text_eq(meter, &data.name, &module.text)? {
                return self.local_interface(meter, target, &name.text);
            }
        }
        meter.poll()?;
        Ok(None)
    }

    /// The import binding a bound names when that import brings an interface in.
    pub(super) fn imported_interface_binding(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            let Some(binding) = import.bound_name() else {
                continue;
            };
            if text_eq(meter, &binding.text, name)? {
                let imported = self.imported_interface(meter, import)?;
                return Ok(imported.map(|_| Identity::ImportBinding(index, binding.span)));
            }
        }
        meter.poll()?;
        Ok(None)
    }

    pub(super) fn imported_type_identity(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        if self.imported_type(meter, index, name)?.is_none() {
            return Ok(None);
        }
        self.import_identity(meter, index, name)
    }

    pub(super) fn imported_type_identity_for(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
        expected: TypeDef,
    ) -> Result<Option<Identity>, CompilerError> {
        if self.imported_type(meter, index, name)? != Some(expected) {
            return Ok(None);
        }
        self.import_identity(meter, index, name)
    }

    pub(super) fn imported_type(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<TypeDef>, CompilerError> {
        let mut imported = false;
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            let Some(binding) = import.bound_name() else {
                continue;
            };
            if !text_eq(meter, &binding.text, name)? || import.path.len() < 2 {
                continue;
            }
            let Some(segment) = import.path.last() else {
                continue;
            };
            if is_canonical_in(meter, &segment.text, NameClass::UpperCamel)? {
                imported = true;
                break;
            }
        }
        if !imported {
            return Ok(None);
        }
        map_get(
            meter,
            &self.checked.world.module(module_id(meter, index)?).types,
            name,
        )
        .map(|definition| definition.copied())
    }

    fn import_binding_class(
        &self,
        meter: &dyn Budget,
        index: usize,
        span: Span,
    ) -> Result<NameClass, CompilerError> {
        for item in self.modules[index].lowered.module.written_items() {
            meter.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            if !import
                .bound_name()
                .is_some_and(|binding| binding.span == span)
            {
                continue;
            }
            let Some(segment) = import.path.last() else {
                break;
            };
            return if is_canonical_in(meter, &segment.text, NameClass::UpperCamel)? {
                Ok(NameClass::UpperCamel)
            } else {
                Ok(NameClass::Snake)
            };
        }
        meter.poll()?;
        Ok(NameClass::Snake)
    }

    pub(super) fn import_target(
        &self,
        meter: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<ModuleId>, CompilerError> {
        map_get(
            meter,
            &self.checked.world.module(module_id(meter, index)?).imports,
            name,
        )
        .map(|target| target.copied())
    }

    pub(super) fn parameter_identity(
        &self,
        meter: &dyn Budget,
        function: FnId,
        parameter: usize,
    ) -> Result<Option<Identity>, CompilerError> {
        meter.work(1)?;
        let info = self.checked.world.fn_info(function);
        let Some(index) = module_index(meter, self.modules.len(), info.module)? else {
            return Ok(None);
        };
        let Some(param) = info.params.get(parameter) else {
            return Ok(None);
        };
        let pat = param.pattern;
        let ast::PatKind::Path {
            segments,
            args: None,
        } = &self.modules[index].lowered.module.pat(pat).kind
        else {
            return Ok(None);
        };
        let [name] = segments.as_slice() else {
            return Ok(None);
        };
        meter.poll()?;
        Ok(Some(Identity::Binding(index, name.span)))
    }

    pub(super) fn receiver_struct(
        &self,
        meter: &dyn Budget,
        index: usize,
        expr: ExprId,
    ) -> Result<Option<StructId>, CompilerError> {
        meter.lookup(4)?;
        let Some(ty) = self.checked.module_tables[index].expr_tys.get(&expr) else {
            return Ok(None);
        };
        let result = match ty {
            Ty::Struct(id, _) => Some(*id),
            Ty::Enum(id, args) if *id == self.checked.world.option => {
                args.first().and_then(|ty| match ty {
                    Ty::Struct(id, _) => Some(*id),
                    _ => None,
                })
            }
            _ => None,
        };
        meter.poll()?;
        Ok(result)
    }

    fn rename_expr_at(
        &self,
        meter: &dyn Budget,
        index: usize,
        offset: u32,
    ) -> Result<Option<ExprId>, CompilerError> {
        let mut best = None;
        for (item, expr) in self.modules[index].lowered.module.exprs.iter().enumerate() {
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
}

pub(super) fn target_at(
    meter: &dyn Budget,
    occurrences: &[Occurrence],
    module: usize,
    offset: u32,
) -> Result<Option<Identity>, CompilerError> {
    let mut best = None;
    for occurrence in occurrences {
        meter.work(1)?;
        if occurrence.module != module
            || occurrence.span.start > offset
            || offset > occurrence.span.end
        {
            continue;
        }
        let implicit = matches!(
            occurrence.role,
            Role::ShorthandField { .. } | Role::ImplicitImport { .. }
        );
        let key = (occurrence.span.len(), implicit, !occurrence.declaration);
        if best.is_none_or(|(_, best_key)| key < best_key) {
            best = Some((occurrence.identity, key));
        }
    }
    meter.poll()?;
    Ok(best.map(|(identity, _)| identity))
}

pub(super) fn type_identity(definition: TypeDef) -> Identity {
    match definition {
        TypeDef::Struct(id) => Identity::Struct(id),
        TypeDef::Enum(id) => Identity::Enum(id),
    }
}

pub(super) fn effect_lookup(
    meter: &dyn Budget,
    effects: &crate::check::effects::Effects,
    owner: Option<ModuleId>,
    path: &str,
) -> Result<Option<EffectId>, CompilerError> {
    for id in effects.all() {
        meter.work(1)?;
        if effects.owner(id) == owner && text_eq(meter, effects.path(id), path)? {
            return Ok(Some(id));
        }
    }
    meter.poll()?;
    Ok(None)
}

pub(super) fn resolve_effect(
    meter: &dyn Budget,
    world: &crate::check::world::World,
    module: ModuleId,
    segments: &[ast::Name],
    path: &str,
) -> Result<Option<EffectId>, CompilerError> {
    if let Some(local) = effect_lookup(meter, &world.effects, Some(module), path)? {
        return Ok(Some(local));
    }
    if let Some((binding, rest)) = segments.split_first()
        && !rest.is_empty()
        && let Some(target) = map_get(meter, &world.module(module).imports, &binding.text)?
    {
        let mut relative = String::new();
        let mut capacity = 0;
        let resolved = (|| {
            for segment in rest {
                meter.work(1)?;
                if !relative.is_empty() {
                    append_owned_text(meter, &mut relative, &mut capacity, ".")?;
                }
                append_owned_text(meter, &mut relative, &mut capacity, &segment.text)?;
            }
            if target.0 < crate::check::world::STD_MODULES as u32 {
                let standard = format_owned_text(
                    meter,
                    format_args!("{}.{}", world.module(*target).name, relative),
                )?;
                let found = effect_lookup(meter, &world.effects, None, &standard);
                finish_owned(meter, standard, found, |meter, standard| {
                    retire_text(meter, standard)
                })
            } else {
                effect_lookup(meter, &world.effects, Some(*target), &relative)
            }
        })();
        let resolved = finish_owned(meter, relative, resolved, |meter, relative| {
            retire_text(meter, relative)
        })?;
        if let Some(effect) = resolved {
            return Ok(Some(effect));
        }
    }
    effect_lookup(meter, &world.effects, None, path)
}

pub(super) fn map_get<'a, V>(
    meter: &dyn Budget,
    values: &'a HashMap<String, V>,
    key: &str,
) -> Result<Option<&'a V>, CompilerError> {
    meter.lookup(u64_len(meter, key.len())?)?;
    let value = values.get(key);
    meter.poll()?;
    Ok(value)
}

/// A bare import binds its last segment, so renaming the module or type the
/// segment names renames the binding and every use of it too.
pub(super) fn follow_implicit_imports(
    meter: &dyn Budget,
    occurrences: &[Occurrence],
    changes: &mut HashMap<Identity, String>,
    capacity: &mut u64,
) -> Result<(), CompilerError> {
    for binding in occurrences {
        meter.work(1)?;
        if !matches!(binding.role, Role::ImplicitImport { .. }) {
            continue;
        }
        meter.lookup(IDENTITY_KEY_BYTES)?;
        if changes.contains_key(&binding.identity) {
            continue;
        }
        for path in occurrences {
            meter.work(1)?;
            if path.role != Role::Token
                || path.module != binding.module
                || path.span != binding.span
            {
                continue;
            }
            meter.lookup(IDENTITY_KEY_BYTES)?;
            if let Some(name) = changes.get(&path.identity) {
                let name = copy_owned_text(meter, name)?;
                insert_change(meter, changes, capacity, binding.identity, name)?;
                break;
            }
        }
    }
    meter.poll()
}

pub(super) fn identity_key(identity: Identity) -> (u8, u64, u32, u32) {
    match identity {
        Identity::Module(index) => (0, index as u64, 0, 0),
        Identity::ImportBinding(index, span) => (1, index as u64, span.start, span.end),
        Identity::Function(id) => (2, u64::from(id.0), 0, 0),
        Identity::Constant(id) => (3, u64::from(id.0), 0, 0),
        Identity::Struct(id) => (4, u64::from(id.0), 0, 0),
        Identity::Enum(id) => (5, u64::from(id.0), 0, 0),
        Identity::Variant(id, variant) => (6, u64::from(id.0), variant, 0),
        Identity::Field(id, field) => (7, u64::from(id.0), field, 0),
        Identity::VariantField(id, variant, field) => (13, u64::from(id.0), variant, field),
        Identity::Generic(index, span) => (8, index as u64, span.start, span.end),
        Identity::Binding(index, span) => (9, index as u64, span.start, span.end),
        Identity::Effect(id) => (10, u64::from(id.0), 0, 0),
        Identity::Interface(index, span) => (11, index as u64, span.start, span.end),
        Identity::Requirement(interface, requirement) => {
            (12, u64::from(interface.0), requirement, 0)
        }
    }
}
