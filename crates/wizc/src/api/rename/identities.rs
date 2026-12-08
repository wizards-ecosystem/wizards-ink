use std::collections::HashMap;

use crate::api::Session;
use crate::api::member_access::innermost_binding;
use crate::ast;
use crate::check::effects::EffectId;
use crate::check::types::{InterfaceId, Ty};
use crate::check::world::{TypeDef, ValueDef};
use crate::check::{CallTarget, NameRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    append_prepaid_text, copy_prepaid_text, finish_owned, format_prepaid_text, retire_text,
    text_eq, u64_len,
};
use crate::naming::{NameClass, is_canonical_in};
use wizir::ids::ExprId;
use wizir::ids::{ConstId, FnId, ModuleId, StructId};
use wizir::span::Span;

use super::edits::insert_change;
use super::occurrences::checked_module_id;
use super::{IDENTITY_KEY_BYTES, Identity, Occurrence, Role, module_index};

impl Session {
    pub(super) fn identity_name<'session>(
        &'session self,
        budget: &dyn Budget,
        identity: Identity,
    ) -> Result<Option<(&'session str, NameClass)>, CompilerError> {
        let world = &self.checked.world;
        budget.work(1)?;
        let value = match identity {
            Identity::Module(index) => self
                .modules
                .get(index)
                .map(|module| (module.name.as_str(), NameClass::Snake)),
            Identity::ImportBinding(index, item) => match self.written_item(index, item) {
                Some(ast::Item::Import(import)) => match import.bound_name() {
                    Some(binding) => {
                        Some((binding.text.as_str(), import_binding_class(budget, import)?))
                    }
                    None => None,
                },
                _ => None,
            },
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
            Identity::Interface(index, item) => match self.written_item(index, item) {
                Some(ast::Item::Interface(def)) => {
                    Some((def.name.text.as_str(), NameClass::UpperCamel))
                }
                _ => None,
            },
            Identity::Binding(index, span) => {
                Some((span.text(&self.modules[index].source), NameClass::Binder))
            }
            Identity::Requirement(interface, requirement) => world
                .interface_info(interface)
                .requirements
                .get(requirement as usize)
                .map(|requirement| (requirement.name.as_str(), NameClass::Snake)),
            Identity::Effect(id) => {
                let path = world.effects.path(id);
                budget.work(
                    u64_len(budget, path.len())?
                        .checked_add(1)
                        .ok_or_else(|| budget.overflow_error())?,
                )?;
                path.rsplit('.').next().map(|name| (name, NameClass::Snake))
            }
        };
        budget.poll()?;
        Ok(value)
    }

    pub(super) fn name_identity(
        &self,
        budget: &dyn Budget,
        index: usize,
        resolution: NameRes,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        budget.work(1)?;
        let identity = match resolution {
            NameRes::Local(_) | NameRes::Capture(_) => {
                let Some(expr) = self.rename_expr_at(budget, index, offset)? else {
                    return Ok(None);
                };
                let ast::ExprKind::Name(name) = &self.modules[index].lowered.module.expr(expr).kind
                else {
                    return Ok(None);
                };
                self.binding_identity(budget, index, name, offset)?
            }
            NameRes::Const(id) => Some(Identity::Constant(id)),
            NameRes::Fn(id) => Some(self.function_identity(budget, id)?),
            NameRes::Variant(id, variant) => Some(Identity::Variant(id, variant)),
            NameRes::StructCtor(id) => Some(Identity::Struct(id)),
            NameRes::Builtin(_) => None,
        };
        budget.poll()?;
        Ok(identity)
    }

    /// What a call names: an implementation is renamed with its requirement.
    pub(super) fn target_identity(
        &self,
        budget: &dyn Budget,
        target: CallTarget,
    ) -> Result<Option<Identity>, CompilerError> {
        Ok(match target {
            CallTarget::Fn(id) => Some(self.function_identity(budget, id)?),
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
        budget: &dyn Budget,
        id: FnId,
    ) -> Result<Identity, CompilerError> {
        let world = &self.checked.world;
        budget.work(1)?;
        let Some(conformance) = world.fn_info(id).conformance else {
            return Ok(Identity::Function(id));
        };
        let info = world.conformance_info(conformance);
        let Some(interface) = info.interface else {
            return Ok(Identity::Function(id));
        };
        for (position, implementation) in info.implementations.iter().enumerate() {
            budget.work(1)?;
            if *implementation == Some(id) {
                let requirement = u32::try_from(position).map_err(|_| budget.overflow_error())?;
                return Ok(Identity::Requirement(interface, requirement));
            }
        }
        Ok(Identity::Function(id))
    }

    /// The registered interface the `interface` item at `item` of `module` declares.
    pub(super) fn declared_interface(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        (item, def): (u32, &ast::InterfaceDef),
    ) -> Result<Option<InterfaceId>, CompilerError> {
        let world = &self.checked.world;
        budget.lookup(u64_len(budget, def.name.text.len())?)?;
        Ok(world
            .module(module)
            .interfaces
            .get(&def.name.text)
            .copied()
            .filter(|id| {
                let info = world.interface_info(*id);
                info.module == module && info.item == item
            }))
    }

    pub(super) fn binding_identity(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        let name_len = u32::try_from(name.len()).map_err(|_| budget.overflow_error())?;
        let declaration = Span::new(
            offset,
            offset
                .checked_add(name_len)
                .ok_or_else(|| budget.overflow_error())?,
        );
        let found = innermost_binding(
            budget,
            &self.checked.module_tables[index].bindings,
            name,
            offset,
            Some(declaration),
        )?;
        budget.poll()?;
        Ok(found.map(|binding| Identity::Binding(index, binding.declaration)))
    }

    pub(super) fn generic_identity(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
        offset: u32,
    ) -> Result<Option<Identity>, CompilerError> {
        let module = &self.modules[index].lowered.module;
        let contains = |span: Span| span.start <= offset && offset <= span.end;
        // A conformance's parameters reach its functions, an interface's its requirements.
        let mut scopes: [Option<(Span, &[ast::GenericParam])>; 2] = [None, None];
        for item in module.written_items() {
            budget.work(1)?;
            let candidate = match item {
                ast::Item::Struct(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Enum(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Fn(def) if contains(def.span) => Some((def.span, &def.generics[..])),
                ast::Item::Conform(def) if contains(def.span) => {
                    Some((def.span, &def.generics[..]))
                }
                ast::Item::Interface(def) if contains(def.span) => {
                    for requirement in &def.requirements {
                        budget.work(1)?;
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
                budget.work(1)?;
                if text_eq(budget, &generic.name.text, name)? {
                    return Ok(Some(Identity::Generic(index, generic.name.span)));
                }
            }
        }
        budget.poll()?;
        Ok(None)
    }

    pub(super) fn local_type_identity(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        let definition = map_get(
            budget,
            &self
                .checked
                .world
                .module(checked_module_id(budget, index)?)
                .types,
            name,
        )?;
        Ok(definition.map(|definition| type_identity(*definition)))
    }

    pub(super) fn module_type_identity(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        budget.lookup(u64_len(budget, name.len())?)?;
        let result = self
            .checked
            .world
            .declared_type(module, name)
            .map(type_identity);
        budget.poll()?;
        Ok(result)
    }

    pub(super) fn import_identity(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        Ok(self
            .bound_import(budget, index, name)?
            .map(|(item, _)| Identity::ImportBinding(index, item)))
    }

    pub(super) fn local_interface(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        for (item, written) in self.modules[index]
            .lowered
            .module
            .written_items()
            .iter()
            .enumerate()
        {
            budget.work(1)?;
            if let ast::Item::Interface(def) = written
                && !def.name.text.is_empty()
                && text_eq(budget, &def.name.text, name)?
            {
                let item = u32::try_from(item).map_err(|_| budget.overflow_error())?;
                return Ok(Some(Identity::Interface(index, item)));
            }
        }
        budget.poll()?;
        Ok(None)
    }

    /// The project module a path's first segment names.
    /// The project module the root of a two-segment import names: never for a `std.` path.
    pub(super) fn project_module(
        &self,
        budget: &dyn Budget,
        name: &str,
    ) -> Result<Option<usize>, CompilerError> {
        if text_eq(budget, name, "std")? {
            return Ok(None);
        }
        for (index, data) in self.modules.iter().enumerate() {
            budget.work(1)?;
            if !data.is_standard() && text_eq(budget, &data.name, name)? {
                return Ok(Some(index));
            }
        }
        budget.poll()?;
        Ok(None)
    }

    /// `import shapes.Describe`, where `shapes` declares the interface.
    pub(super) fn imported_interface(
        &self,
        budget: &dyn Budget,
        import: &ast::Import,
    ) -> Result<Option<Identity>, CompilerError> {
        let [module, name] = import.path.as_slice() else {
            return Ok(None);
        };
        let Some(target) = self.project_module(budget, &module.text)? else {
            return Ok(None);
        };
        self.local_interface(budget, target, &name.text)
    }

    /// The import binding a bound names when that import brings an interface in.
    pub(super) fn imported_interface_binding(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        let Some((item, import)) = self.bound_import(budget, index, name)? else {
            return Ok(None);
        };
        let imported = self.imported_interface(budget, import)?;
        Ok(imported.map(|_| Identity::ImportBinding(index, item)))
    }

    pub(super) fn imported_type_identity(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        if self.imported_type(budget, index, name)?.is_none() {
            return Ok(None);
        }
        self.import_identity(budget, index, name)
    }

    pub(super) fn imported_type_identity_for(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
        expected: TypeDef,
    ) -> Result<Option<Identity>, CompilerError> {
        if self.imported_type(budget, index, name)? != Some(expected) {
            return Ok(None);
        }
        self.import_identity(budget, index, name)
    }

    pub(super) fn imported_type(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<TypeDef>, CompilerError> {
        let mut imported = false;
        for item in self.modules[index].lowered.module.written_items() {
            budget.work(1)?;
            let ast::Item::Import(import) = item else {
                continue;
            };
            let Some(binding) = import.bound_name() else {
                continue;
            };
            if !text_eq(budget, &binding.text, name)? || import.path.len() < 2 {
                continue;
            }
            let Some(segment) = import.path.last() else {
                continue;
            };
            if is_canonical_in(budget, &segment.text, NameClass::UpperCamel)? {
                imported = true;
                break;
            }
        }
        if !imported {
            return Ok(None);
        }
        map_get(
            budget,
            &self
                .checked
                .world
                .module(checked_module_id(budget, index)?)
                .types,
            name,
        )
        .map(Option::<&_>::copied)
    }

    pub(super) fn import_target(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<ModuleId>, CompilerError> {
        map_get(
            budget,
            &self
                .checked
                .world
                .module(checked_module_id(budget, index)?)
                .imports,
            name,
        )
        .map(Option::<&_>::copied)
    }

    pub(super) fn parameter_identity(
        &self,
        budget: &dyn Budget,
        function: FnId,
        parameter: usize,
    ) -> Result<Option<Identity>, CompilerError> {
        budget.work(1)?;
        let info = self.checked.world.fn_info(function);
        let Some(index) = module_index(budget, self, info.module)? else {
            return Ok(None);
        };
        let Some(param) = info.params.get(parameter) else {
            return Ok(None);
        };
        let module = &self.modules[index].lowered.module;
        let Some(name) = plain_name(module, param.pattern) else {
            return Ok(None);
        };
        budget.poll()?;
        if !module.is_generated_pat(param.pattern) {
            return Ok(Some(Identity::Binding(index, name.span)));
        }
        // A wrapper's labeled parameter is the one its member writes under that name.
        let Some(def) = module.wrapping(info.body) else {
            return Ok(None);
        };
        let Some(member) = origin_member(budget, module, def, info.body)? else {
            return Ok(None);
        };
        for param in &member.params {
            budget.work(1)?;
            if let Some(written) = plain_name(module, param.pat)
                && text_eq(budget, &written.text, &name.text)?
            {
                return Ok(Some(Identity::Binding(index, written.span)));
            }
        }
        Ok(None)
    }

    /// The struct or enum the written declaration at `item` of module `index` registered.
    pub(super) fn written_type(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
        item: usize,
    ) -> Result<Option<TypeDef>, CompilerError> {
        let world = &self.checked.world;
        let module = checked_module_id(budget, index)?;
        let item = Some(u32::try_from(item).map_err(|_| budget.overflow_error())?);
        let found = map_get(budget, &world.module(module).types, name)?.copied();
        budget.work(1)?;
        Ok(found.filter(|definition| match *definition {
            TypeDef::Struct(id) => {
                let info = world.struct_info(id);
                info.module == module && info.item == item
            }
            TypeDef::Enum(id) => {
                let info = world.enum_info(id);
                info.module == module && info.item == item
            }
        }))
    }

    /// The constant the written declaration at `item` of module `index` registered under `name`.
    pub(super) fn written_constant(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
        item: usize,
    ) -> Result<Option<ConstId>, CompilerError> {
        let item = u32::try_from(item).map_err(|_| budget.overflow_error())?;
        Ok(self
            .module_constant(budget, index, name)?
            .filter(|id| self.checked.world.const_info(*id).item == item))
    }

    /// The constant module `index` registers under `name`.
    pub(super) fn module_constant(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<ConstId>, CompilerError> {
        let world = &self.checked.world;
        let module = checked_module_id(budget, index)?;
        Ok(match map_get(budget, &world.module(module).values, name)? {
            Some(ValueDef::Const(id)) if world.const_info(*id).module == module => Some(*id),
            _ => None,
        })
    }

    /// Why a foreign declaration cannot be renamed alone: the program writes a type named after it.
    pub(super) fn derived_name_written(
        &self,
        budget: &dyn Budget,
        occurrences: &[Occurrence],
        identity: Identity,
    ) -> Result<Option<String>, CompilerError> {
        let Identity::Constant(id) = identity else {
            return Ok(None);
        };
        let world = &self.checked.world;
        let info = world.const_info(id);
        let Some(index) = module_index(budget, self, info.module)? else {
            return Ok(None);
        };
        let module = &self.modules[index].lowered.module;
        let Some(words) = module
            .wrapping(info.value)
            .and_then(|def| crate::foreign::contract::Spliced::read(def, module))
        else {
            return Ok(None);
        };
        for occurrence in occurrences {
            budget.work(1)?;
            let Identity::Struct(written) = occurrence.identity else {
                continue;
            };
            let named = world.struct_info(written);
            if occurrence.declaration || !named.generated || named.module != info.module {
                continue;
            }
            if text_eq(budget, &named.name, words.kind.as_str())?
                || text_eq(budget, &named.name, words.instance.as_str())?
            {
                return Ok(Some(format_prepaid_text(
                    budget,
                    format_args!(
                        "the program names `{}`, which is named after `{}`: renaming the declaration alone would leave it naming nothing",
                        named.name, info.name
                    ),
                )?));
            }
        }
        Ok(None)
    }

    /// Why a name the compiler built for a foreign declaration cannot be renamed where it stands.
    pub(super) fn generated_name_refusal(
        &self,
        budget: &dyn Budget,
        identity: Identity,
    ) -> Result<Option<String>, CompilerError> {
        let world = &self.checked.world;
        budget.work(1)?;
        let message = match identity {
            Identity::Struct(id) | Identity::Field(id, _) if world.struct_info(id).generated => {
                format_prepaid_text(
                    budget,
                    format_args!(
                        "`{}` is named by the compiler after a foreign declaration: rename the declaration",
                        world.struct_info(id).name
                    ),
                )?
            }
            Identity::Function(id) => {
                let info = world.fn_info(id);
                let Some(index) = module_index(budget, self, info.module)? else {
                    return Ok(None);
                };
                let Some(def) = self.modules[index].lowered.module.wrapping(info.body) else {
                    return Ok(None);
                };
                let module = &self.modules[index].lowered.module;
                match (origin_member(budget, module, def, info.body)?, def.kind) {
                    (Some(_), ast::ForeignKind::Binding) => return Ok(None),
                    (Some(_), ast::ForeignKind::Component) => format_prepaid_text(
                        budget,
                        format_args!(
                            "`{}` is a name the component's artifact exports, so its declaration keeps it",
                            info.name
                        ),
                    )?,
                    (None, _) => format_prepaid_text(
                        budget,
                        format_args!(
                            "`{}` is built by the compiler for `{}`: rename the declaration",
                            info.name, def.name.text
                        ),
                    )?,
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(message))
    }

    pub(super) fn receiver_struct(
        &self,
        budget: &dyn Budget,
        index: usize,
        expr: ExprId,
    ) -> Result<Option<StructId>, CompilerError> {
        budget.lookup(4)?;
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
        budget.poll()?;
        Ok(result)
    }

    fn written_item(&self, index: usize, item: u32) -> Option<&ast::Item> {
        self.modules
            .get(index)?
            .lowered
            .module
            .written_items()
            .get(item as usize)
    }

    fn rename_expr_at(
        &self,
        budget: &dyn Budget,
        index: usize,
        offset: u32,
    ) -> Result<Option<ExprId>, CompilerError> {
        let mut best = None;
        for (item, expr) in self.modules[index]
            .lowered
            .module
            .written_exprs()
            .iter()
            .enumerate()
        {
            budget.work(1)?;
            let span = expr.span;
            if span.start > offset || span.end < offset || span.end == span.start {
                continue;
            }
            let width = span.end - span.start;
            if best.is_none_or(|(_, best_width)| width <= best_width) {
                let item = u32::try_from(item).map_err(|_| budget.overflow_error())?;
                best = Some((ExprId(item), width));
            }
        }
        budget.poll()?;
        Ok(best.map(|(id, _)| id))
    }

    /// The import of module `index` that binds `name`, with its item.
    fn bound_import(
        &self,
        budget: &dyn Budget,
        index: usize,
        name: &str,
    ) -> Result<Option<(u32, &ast::Import)>, CompilerError> {
        for (item, written) in self.modules[index]
            .lowered
            .module
            .written_items()
            .iter()
            .enumerate()
        {
            budget.work(1)?;
            let ast::Item::Import(import) = written else {
                continue;
            };
            let Some(binding) = import.bound_name() else {
                continue;
            };
            if text_eq(budget, &binding.text, name)? {
                let item = u32::try_from(item).map_err(|_| budget.overflow_error())?;
                return Ok(Some((item, import)));
            }
        }
        budget.poll()?;
        Ok(None)
    }
}

/// The member a wrapper function was built for, read from the mark on the primitive call its body makes.
pub(super) fn origin_member<'module>(
    budget: &dyn Budget,
    module: &'module ast::Module,
    def: &'module ast::ForeignDef,
    body: ExprId,
) -> Result<Option<&'module ast::ForeignMember>, CompilerError> {
    let mut pending = vec![body];
    while let Some(expr) = pending.pop() {
        budget.work(1)?;
        if let Some(call) = module.foreign_call(expr) {
            let member = def.members.get(call.member as usize);
            return Ok(match call.method {
                Some(method) => member.and_then(|member| member.methods.get(method as usize)),
                None => member.filter(|member| member.kind == ast::MemberKind::Fn),
            });
        }
        pending.extend(module.expression_children_in(budget, expr)?);
    }
    Ok(None)
}

/// An import that brings a type in binds a type's name, any other a value's.
fn import_binding_class(
    budget: &dyn Budget,
    import: &ast::Import,
) -> Result<NameClass, CompilerError> {
    match import.path.last() {
        Some(segment) if is_canonical_in(budget, &segment.text, NameClass::UpperCamel)? => {
            Ok(NameClass::UpperCamel)
        }
        _ => Ok(NameClass::Snake),
    }
}

/// The name a parameter pattern binds when it is a plain name.
pub(super) fn plain_name(module: &ast::Module, pat: wizir::ids::PatId) -> Option<&ast::Name> {
    let ast::PatKind::Path {
        segments,
        args: None,
    } = &module.pat(pat).kind
    else {
        return None;
    };
    match segments.as_slice() {
        [name] => Some(name),
        _ => None,
    }
}

pub(super) fn target_at(
    budget: &dyn Budget,
    occurrences: &[Occurrence],
    module: usize,
    offset: u32,
) -> Result<Option<Identity>, CompilerError> {
    let mut best = None;
    for occurrence in occurrences {
        budget.work(1)?;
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
    budget.poll()?;
    Ok(best.map(|(identity, _)| identity))
}

pub(super) fn type_identity(definition: TypeDef) -> Identity {
    match definition {
        TypeDef::Struct(id) => Identity::Struct(id),
        TypeDef::Enum(id) => Identity::Enum(id),
    }
}

pub(super) fn resolve_effect(
    budget: &dyn Budget,
    world: &crate::check::world::World,
    module: ModuleId,
    segments: &[ast::Name],
    path: &str,
) -> Result<Option<EffectId>, CompilerError> {
    if let Some(local) = effect_lookup(budget, &world.effects, Some(module), path)? {
        return Ok(Some(local));
    }
    if let Some((binding, rest)) = segments.split_first()
        && !rest.is_empty()
        && let Some(target) = map_get(budget, &world.module(module).imports, &binding.text)?
    {
        let relative = dotted_path(budget, rest)?;
        let resolved = imported_effect(budget, world, *target, &relative);
        let resolved = finish_owned(budget, relative, resolved, |budget, relative| {
            retire_text(budget, relative)
        })?;
        if let Some(effect) = resolved {
            return Ok(Some(effect));
        }
    }
    effect_lookup(budget, &world.effects, None, path)
}

pub(super) fn imported_effect(
    budget: &dyn Budget,
    world: &crate::check::world::World,
    target: ModuleId,
    relative: &str,
) -> Result<Option<EffectId>, CompilerError> {
    if target.0 < wizir::language::std_modules() as u32 {
        let standard = format_prepaid_text(
            budget,
            format_args!("{}.{}", world.module(target).name, relative),
        )?;
        let found = effect_lookup(budget, &world.effects, None, &standard);
        finish_owned(budget, standard, found, |budget, standard| {
            retire_text(budget, standard)
        })
    } else {
        effect_lookup(budget, &world.effects, Some(target), relative)
    }
}

pub(super) fn dotted_path(
    budget: &dyn Budget,
    segments: &[ast::Name],
) -> Result<String, CompilerError> {
    let mut path = String::new();
    let mut capacity = 0;
    for segment in segments {
        budget.work(1)?;
        if !path.is_empty() {
            append_prepaid_text(budget, &mut path, &mut capacity, ".")?;
        }
        append_prepaid_text(budget, &mut path, &mut capacity, &segment.text)?;
    }
    Ok(path)
}

pub(super) fn effect_lookup(
    budget: &dyn Budget,
    effects: &crate::check::effects::Effects,
    owner: Option<ModuleId>,
    path: &str,
) -> Result<Option<EffectId>, CompilerError> {
    for id in effects.all() {
        budget.work(1)?;
        if effects.owner(id) == owner && text_eq(budget, effects.path(id), path)? {
            return Ok(Some(id));
        }
    }
    budget.poll()?;
    Ok(None)
}

pub(super) fn map_get<'values, V>(
    budget: &dyn Budget,
    values: &'values HashMap<String, V>,
    key: &str,
) -> Result<Option<&'values V>, CompilerError> {
    budget.lookup(u64_len(budget, key.len())?)?;
    let value = values.get(key);
    budget.poll()?;
    Ok(value)
}

/// A bare import binds its last segment, so renaming what it names renames the binding too.
pub(super) fn follow_implicit_imports(
    budget: &dyn Budget,
    occurrences: &[Occurrence],
    changes: &mut HashMap<Identity, String>,
    capacity: &mut u64,
) -> Result<(), CompilerError> {
    for binding in occurrences {
        budget.work(1)?;
        if !matches!(binding.role, Role::ImplicitImport { .. }) {
            continue;
        }
        budget.lookup(IDENTITY_KEY_BYTES)?;
        if changes.contains_key(&binding.identity) {
            continue;
        }
        for path in occurrences {
            budget.work(1)?;
            if path.role != Role::Token
                || path.module != binding.module
                || path.span != binding.span
            {
                continue;
            }
            budget.lookup(IDENTITY_KEY_BYTES)?;
            if let Some(name) = changes.get(&path.identity) {
                let name = copy_prepaid_text(budget, name)?;
                insert_change(budget, changes, capacity, binding.identity, name)?;
                break;
            }
        }
    }
    budget.poll()
}

pub(super) fn identity_key(identity: Identity) -> (u8, u64, u32, u32) {
    match identity {
        Identity::Module(index) => (0, index as u64, 0, 0),
        Identity::ImportBinding(index, item) => (1, index as u64, item, 0),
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
        Identity::Interface(index, item) => (11, index as u64, item, 0),
        Identity::Requirement(interface, requirement) => {
            (12, u64::from(interface.0), requirement, 0)
        }
    }
}

/// Keeps the narrowest enclosing scope first and the one around it second.
fn nest<'scopes>(
    scopes: &mut [Option<(Span, &'scopes [ast::GenericParam])>; 2],
    scope: (Span, &'scopes [ast::GenericParam]),
) {
    match scopes[0] {
        Some((inner, _)) if inner.len() <= scope.0.len() => {
            if scopes[1].is_none_or(|(outer, _)| scope.0.len() < outer.len()) {
                scopes[1] = Some(scope);
            }
        }
        _ => {
            scopes[1] = scopes[0];
            scopes[0] = Some(scope);
        }
    }
}
