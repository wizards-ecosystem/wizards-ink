use std::cmp::Ordering;

use crate::api::Session;
use crate::api::retirement::charge_collection_retirement_walk;
use crate::ast::{self, TypeId};
use crate::check::types::InterfaceId;
use crate::check::world::{EnumInfo, StructInfo, TypeDef};
use crate::check::{ArgSource, CallRes, CallTarget, NameRes, PatRes};
use crate::compiler_control::CompilerError;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    COLLECTION_ELEMENT_RETIREMENT_WORK, append_prepaid_text, copy_prepaid_text, finish_owned,
    retire_text, u64_len,
};
use wizir::ids::{EnumId, ModuleId, StructId};
use wizir::ids::{ExprId, PatId};
use wizir::span::Span;

use super::identities::{
    dotted_path, effect_lookup, identity_key, imported_effect, map_get, origin_member, plain_name,
    resolve_effect, type_identity,
};
use super::retirement::{push_owned_node, push_slot, retire_role};
use super::{
    Bucket, IDENTITY_KEY_BYTES, Identity, MODULE_KEY_BYTES, Occurrence, Occurrences, Role,
    SPAN_KEY_BYTES, module_index,
};

impl Session {
    pub(super) fn semantic_occurrences(
        &self,
        budget: &dyn Budget,
    ) -> Result<Occurrences, CompilerError> {
        budget.work(1)?;
        let mut occurrences = Occurrences::default();
        for index in 0..self.modules.len() {
            budget.work(1)?;
            if self.modules[index].is_standard() {
                continue;
            }
            self.collect_module_occurrences(budget, index, &mut occurrences)?;
        }
        let mut key_bytes = 0u64;
        for occurrence in &occurrences.values {
            budget.work(1)?;
            key_bytes = key_bytes
                .checked_add(occurrence_key_bytes(budget, occurrence)?)
                .ok_or_else(|| budget.overflow_error())?;
        }
        budget.sort(u64_len(budget, occurrences.values.len())?, key_bytes)?;
        occurrences.values.sort_by(occurrence_cmp);
        budget.work(u64_len(budget, occurrences.values.len())?)?;
        let mut duplicates = 0usize;
        for pair in occurrences.values.windows(2) {
            if pair[0] == pair[1] {
                duplicates = duplicates
                    .checked_add(1)
                    .ok_or_else(|| budget.overflow_error())?;
                retire_role(budget, &pair[1].role)?;
            }
        }
        budget.work(
            u64_len(budget, duplicates)?
                .checked_mul(COLLECTION_ELEMENT_RETIREMENT_WORK)
                .ok_or_else(|| budget.overflow_error())?,
        )?;
        occurrences.values.dedup();
        budget.poll()?;
        Ok(occurrences)
    }

    fn collect_module_occurrences(
        &self,
        budget: &dyn Budget,
        index: usize,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];

        for binding in &tables.bindings {
            budget.work(1)?;
            push_declaration(
                budget,
                occurrences,
                Identity::Binding(index, binding.declaration),
                index,
                binding.declaration,
            )?;
        }

        // These name interfaces, never types, so the type walk leaves them to `collect_interface`.
        let mut interfaces = Bucket::default();
        let collected = (|| -> Result<(), CompilerError> {
            for (position, item) in module.written_items().iter().enumerate() {
                budget.work(1)?;
                self.collect_item(
                    budget,
                    (index, position),
                    item,
                    occurrences,
                    &mut interfaces,
                )?;
            }
            if interfaces.values.len() > 1 {
                budget.sort(
                    u64_len(budget, interfaces.values.len())?,
                    u64_len(budget, interfaces.values.len())?
                        .checked_mul(4)
                        .ok_or_else(|| budget.overflow_error())?,
                )?;
                interfaces.values.sort_unstable_by_key(|id| id.0);
            }
            self.collect_module_references(budget, index, &interfaces.values, occurrences)
        })();
        finish_owned(budget, interfaces, collected, |budget, interfaces| {
            charge_collection_retirement_walk(budget, interfaces.capacity, interfaces.values.len())
        })
    }

    fn collect_item(
        &self,
        budget: &dyn Budget,
        (index, position): (usize, usize),
        item: &ast::Item,
        occurrences: &mut Occurrences,
        interfaces: &mut Bucket<TypeId>,
    ) -> Result<(), CompilerError> {
        match item {
            ast::Item::Import(import) => {
                self.collect_import(budget, (index, position), import, occurrences)
            }
            ast::Item::Struct(def) => {
                if let Some(TypeDef::Struct(id)) =
                    self.written_type(budget, index, &def.name.text, position)?
                {
                    let info = &self.checked.world.structs[id.0 as usize];
                    collect_struct_declaration(budget, index, def, (id, info), occurrences)?;
                }
                self.collect_generics(budget, index, &def.generics, occurrences, interfaces)
            }
            ast::Item::Enum(def) => {
                if let Some(TypeDef::Enum(id)) =
                    self.written_type(budget, index, &def.name.text, position)?
                {
                    let info = &self.checked.world.enums[id.0 as usize];
                    collect_enum_declaration(budget, index, def, (id, info), occurrences)?;
                }
                self.collect_generics(budget, index, &def.generics, occurrences, interfaces)
            }
            ast::Item::Fn(def) => {
                budget.lookup(8)?;
                let id = self
                    .checked
                    .world
                    .fn_id(checked_module_id(budget, index)?, def.site);
                push_declaration(
                    budget,
                    occurrences,
                    self.function_identity(budget, id)?,
                    index,
                    def.name.span,
                )?;
                self.collect_generics(budget, index, &def.generics, occurrences, interfaces)?;
                if let Some(uses) = &def.uses {
                    self.collect_uses(budget, index, uses, occurrences)?;
                }
                Ok(())
            }
            ast::Item::Const(def) => {
                if let Some(id) = self.written_constant(budget, index, &def.name.text, position)? {
                    push_declaration(
                        budget,
                        occurrences,
                        Identity::Constant(id),
                        index,
                        def.name.span,
                    )?;
                }
                Ok(())
            }
            ast::Item::Effect(def) => {
                self.collect_effect_paths(budget, index, &def.path, true, occurrences)
            }
            ast::Item::Foreign(def) => {
                self.collect_foreign(budget, (index, position), def, occurrences)
            }
            ast::Item::Test(_) => Ok(()),
            ast::Item::Interface(def) => self.collect_interface_declaration(
                budget,
                (index, position),
                def,
                occurrences,
                interfaces,
            ),
            ast::Item::Conform(def) => {
                self.collect_type_path(budget, index, &def.target, occurrences)?;
                self.collect_generics(budget, index, &def.generics, occurrences, interfaces)?;
                push_slot(
                    budget,
                    &mut interfaces.values,
                    &mut interfaces.capacity,
                    def.interface,
                )?;
                self.collect_interface(budget, index, def.interface, occurrences)
            }
        }
    }

    /// A foreign declaration's name is its constant's, a member's its wrapper's, a member parameter's its own.
    fn collect_foreign(
        &self,
        budget: &dyn Budget,
        (index, position): (usize, usize),
        def: &ast::ForeignDef,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        for member in &def.members {
            budget.work(1)?;
            for written in std::iter::once(member).chain(&member.methods) {
                if let Some(uses) = &written.uses {
                    self.collect_uses(budget, index, uses, occurrences)?;
                }
            }
        }
        let module = &self.modules[index].lowered.module;
        budget.work(u64_len(budget, module.wrappers.len())?)?;
        let Some(wrapper) = module
            .wrappers
            .iter()
            .find(|wrapper| wrapper.declaration as usize == position)
        else {
            return Ok(());
        };
        if let Some(id) = self.module_constant(budget, index, &def.name.text)?
            && (wrapper.items.0..wrapper.items.1).contains(&self.checked.world.const_info(id).item)
        {
            push_declaration(
                budget,
                occurrences,
                Identity::Constant(id),
                index,
                def.name.span,
            )?;
        }
        let module_id = checked_module_id(budget, index)?;
        let items = module
            .items
            .get(wrapper.items.0 as usize..wrapper.items.1 as usize)
            .unwrap_or_default();
        for item in items {
            budget.work(1)?;
            let ast::Item::Fn(function) = item else {
                continue;
            };
            let Some(member) = origin_member(budget, module, def, function.body)? else {
                continue;
            };
            budget.lookup(8)?;
            let id = self.checked.world.fn_id(module_id, function.site);
            push_declaration(
                budget,
                occurrences,
                self.function_identity(budget, id)?,
                index,
                member.name.span,
            )?;
            for param in &member.params {
                budget.work(1)?;
                if let Some(name) = plain_name(module, param.pat) {
                    push_declaration(
                        budget,
                        occurrences,
                        Identity::Binding(index, name.span),
                        index,
                        name.span,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn collect_module_references(
        &self,
        budget: &dyn Budget,
        index: usize,
        interfaces: &[TypeId],
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let mut next_interface = 0;
        for ty in 0..module.types.len() {
            budget.work(1)?;
            let ty = TypeId(u32::try_from(ty).map_err(|_| budget.overflow_error())?);
            if interfaces.get(next_interface) == Some(&ty) {
                next_interface += 1;
                continue;
            }
            // A generated item is built from its declaration and has no reference of its own.
            if module.is_generated_type(ty) {
                continue;
            }
            self.collect_type(budget, index, ty, occurrences)?;
        }
        for pat in 0..module.pats.len() {
            budget.work(1)?;
            let pat = PatId(u32::try_from(pat).map_err(|_| budget.overflow_error())?);
            if module.is_generated_pat(pat) {
                continue;
            }
            self.collect_pattern(budget, index, pat, occurrences)?;
        }
        for expr in 0..module.exprs.len() {
            budget.work(1)?;
            let expr = ExprId(u32::try_from(expr).map_err(|_| budget.overflow_error())?);
            if module.is_generated_expr(expr) {
                continue;
            }
            self.collect_expr(budget, index, expr, occurrences)?;
        }
        budget.poll()
    }

    fn collect_import(
        &self,
        budget: &dyn Budget,
        (index, item): (usize, usize),
        import: &ast::Import,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let (Some(binding), Some(last)) = (import.bound_name(), import.path.last()) else {
            return Ok(());
        };
        let item = u32::try_from(item).map_err(|_| budget.overflow_error())?;
        let identity = Identity::ImportBinding(index, item);
        let segment = copy_prepaid_text(budget, &last.text)?;
        let role = if import.binding.is_some() {
            Role::Alias {
                segment,
                path: (last.span.start, last.span.end),
            }
        } else {
            Role::ImplicitImport { segment }
        };
        push(
            budget,
            occurrences,
            identity,
            index,
            binding.span,
            role,
            true,
        )?;
        if let [module, _] = import.path.as_slice()
            && let Some(target) = self.project_module(budget, &module.text)?
        {
            push_reference(
                budget,
                occurrences,
                Identity::Module(target),
                index,
                module.span,
            )?;
        }
        if let Some(identity) = self.imported_item_identity(budget, index, import, &binding.text)? {
            push_reference(budget, occurrences, identity, index, last.span)?;
        }
        Ok(())
    }

    fn collect_generics(
        &self,
        budget: &dyn Budget,
        index: usize,
        generics: &[ast::GenericParam],
        occurrences: &mut Occurrences,
        interfaces: &mut Bucket<TypeId>,
    ) -> Result<(), CompilerError> {
        collect_generic_declarations(budget, index, generics, occurrences)?;
        self.collect_bounds(budget, index, generics, occurrences, interfaces)
    }

    fn collect_uses(
        &self,
        budget: &dyn Budget,
        index: usize,
        uses: &ast::UsesClause,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        for effect in &uses.effects {
            budget.work(1)?;
            self.collect_effect_paths(budget, index, &effect.segments, false, occurrences)?;
        }
        budget.poll()
    }

    fn collect_effect_paths(
        &self,
        budget: &dyn Budget,
        index: usize,
        segments: &[ast::Name],
        declaration: bool,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = checked_module_id(budget, index)?;
        if !declaration
            && let Some(first) = segments.first()
            && let Some(target) = self.import_target(budget, index, &first.text)?
            && self.effect_path_uses_import(budget, module, target, segments)?
        {
            if let Some(identity) = self.import_identity(budget, index, &first.text)? {
                push_reference(budget, occurrences, identity, index, first.span)?;
            }
            let mut relative = String::new();
            let mut relative_capacity = 0;
            let collected = (|| {
                for end in 2..=segments.len() {
                    budget.work(1)?;
                    if !relative.is_empty() {
                        append_prepaid_text(budget, &mut relative, &mut relative_capacity, ".")?;
                    }
                    append_prepaid_text(
                        budget,
                        &mut relative,
                        &mut relative_capacity,
                        &segments[end - 1].text,
                    )?;
                    let id = imported_effect(budget, &self.checked.world, target, &relative)?;
                    if let Some(id) = id {
                        push_reference(
                            budget,
                            occurrences,
                            Identity::Effect(id),
                            index,
                            segments[end - 1].span,
                        )?;
                    }
                }
                budget.poll()
            })();
            return finish_owned(budget, relative, collected, |budget, relative| {
                retire_text(budget, relative)
            });
        }

        let mut path = String::new();
        let mut path_capacity = 0;
        let collected = (|| {
            for (end, segment) in segments.iter().enumerate() {
                budget.work(1)?;
                if !path.is_empty() {
                    append_prepaid_text(budget, &mut path, &mut path_capacity, ".")?;
                }
                append_prepaid_text(budget, &mut path, &mut path_capacity, &segment.text)?;
                let id = if declaration {
                    effect_lookup(budget, &self.checked.world.effects, Some(module), &path)?
                } else {
                    resolve_effect(
                        budget,
                        &self.checked.world,
                        module,
                        &segments[..=end],
                        &path,
                    )?
                };
                if let Some(id) = id {
                    push(
                        budget,
                        occurrences,
                        Identity::Effect(id),
                        index,
                        segment.span,
                        Role::Token,
                        declaration,
                    )?;
                }
            }
            budget.poll()
        })();
        finish_owned(budget, path, collected, |budget, path| {
            retire_text(budget, path)
        })
    }

    fn collect_interface_declaration(
        &self,
        budget: &dyn Budget,
        (index, item): (usize, usize),
        def: &ast::InterfaceDef,
        occurrences: &mut Occurrences,
        interfaces: &mut Bucket<TypeId>,
    ) -> Result<(), CompilerError> {
        let item = u32::try_from(item).map_err(|_| budget.overflow_error())?;
        if !def.name.text.is_empty() {
            push_declaration(
                budget,
                occurrences,
                Identity::Interface(index, item),
                index,
                def.name.span,
            )?;
        }
        self.collect_generics(budget, index, &def.generics, occurrences, interfaces)?;
        let module = checked_module_id(budget, index)?;
        let declared = self.declared_interface(budget, module, (item, def))?;
        for (written, requirement) in def.requirements.iter().enumerate() {
            budget.work(1)?;
            if let Some(interface) = declared
                && let Some(position) = self.requirement_position(budget, interface, written)?
            {
                push_declaration(
                    budget,
                    occurrences,
                    Identity::Requirement(interface, position),
                    index,
                    requirement.name.span,
                )?;
            }
            self.collect_generics(
                budget,
                index,
                &requirement.generics,
                occurrences,
                interfaces,
            )?;
            if let Some(uses) = &requirement.uses {
                self.collect_uses(budget, index, uses, occurrences)?;
            }
        }
        Ok(())
    }

    fn collect_type_path(
        &self,
        budget: &dyn Budget,
        index: usize,
        segments: &[ast::Name],
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        match segments {
            [name] => {
                if let Some(generic) =
                    self.generic_identity(budget, index, &name.text, name.span.start)?
                {
                    push_reference(budget, occurrences, generic, index, name.span)?;
                } else if let Some(identity) =
                    self.imported_type_identity(budget, index, &name.text)?
                {
                    push_reference(budget, occurrences, identity, index, name.span)?;
                } else if let Some(identity) =
                    self.local_type_identity(budget, index, &name.text)?
                {
                    push_reference(budget, occurrences, identity, index, name.span)?;
                }
            }
            [binding, name] => {
                if let Some(import) = self.import_identity(budget, index, &binding.text)? {
                    push_reference(budget, occurrences, import, index, binding.span)?;
                    if let Some(target) = self.import_target(budget, index, &binding.text)?
                        && let Some(identity) =
                            self.module_type_identity(budget, target, &name.text)?
                    {
                        push_reference(budget, occurrences, identity, index, name.span)?;
                    }
                }
            }
            _ => {}
        }
        budget.poll()
    }

    /// A derived trait is no interface even where one has its name: the checker reads the trait.
    fn collect_interface(
        &self,
        budget: &dyn Budget,
        index: usize,
        id: TypeId,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let module = &self.modules[index].lowered.module;
        let ast::TypeRefKind::Path { segments, .. } = &module.ty(id).kind else {
            return budget.poll();
        };
        match segments.as_slice() {
            [name] if crate::check::traits::Trait::parse(&name.text).is_none() => {
                if let Some(identity) = self.local_interface(budget, index, &name.text)? {
                    push_reference(budget, occurrences, identity, index, name.span)?;
                } else if let Some(identity) =
                    self.imported_interface_binding(budget, index, &name.text)?
                {
                    push_reference(budget, occurrences, identity, index, name.span)?;
                }
            }
            [binding, name] => {
                if let Some(import) = self.import_identity(budget, index, &binding.text)? {
                    push_reference(budget, occurrences, import, index, binding.span)?;
                    if let Some(target) = self.import_target(budget, index, &binding.text)?
                        && let Some(target) = module_index(budget, self, target)?
                        && let Some(identity) = self.local_interface(budget, target, &name.text)?
                    {
                        push_reference(budget, occurrences, identity, index, name.span)?;
                    }
                }
            }
            _ => {}
        }
        budget.poll()
    }

    fn collect_type(
        &self,
        budget: &dyn Budget,
        index: usize,
        id: TypeId,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        budget.work(1)?;
        let module = &self.modules[index].lowered.module;
        let ast::TypeRefKind::Path { segments, .. } = &module.ty(id).kind else {
            if let ast::TypeRefKind::Fn {
                uses: Some(uses), ..
            } = &module.ty(id).kind
            {
                self.collect_uses(budget, index, uses, occurrences)?;
            }
            return budget.poll();
        };
        self.collect_type_path(budget, index, segments, occurrences)
    }

    fn collect_pattern(
        &self,
        budget: &dyn Budget,
        index: usize,
        id: PatId,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        budget.work(1)?;
        let ast::PatKind::Path { segments, args } = &module.pat(id).kind else {
            return budget.poll();
        };
        budget.lookup(4)?;
        let Some(resolution) = tables.pattern_resolutions.get(&id) else {
            return budget.poll();
        };
        match resolution {
            PatRes::Binding(_) => {
                if let [name] = segments.as_slice()
                    && let Some(identity) =
                        self.binding_identity(budget, index, &name.text, name.span.start)?
                {
                    push_declaration(budget, occurrences, identity, index, name.span)?;
                }
            }
            PatRes::Variant {
                enumeration,
                variant,
                fields,
            } => self.collect_variant_pattern(
                budget,
                index,
                (segments, args.as_ref()),
                (*enumeration, *variant),
                fields,
                occurrences,
            )?,
            PatRes::Struct {
                id: structure,
                fields,
            } => self.collect_struct_pattern(
                budget,
                index,
                (segments, args.as_ref()),
                *structure,
                fields,
                occurrences,
            )?,
        }
        budget.poll()
    }

    fn collect_expr(
        &self,
        budget: &dyn Budget,
        index: usize,
        id: ExprId,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let tables = &self.checked.module_tables[index];
        budget.work(1)?;
        let expr = module.expr(id);
        budget.lookup(4)?;
        if let Some(resolution) = tables.name_resolutions.get(&id).copied() {
            self.collect_name_resolution(budget, index, expr, resolution, occurrences)?;
        }
        match &expr.kind {
            ast::ExprKind::Field { base, name, .. } => {
                self.collect_field_access(budget, index, id, *base, name.span, occurrences)?;
            }
            ast::ExprKind::MethodCall {
                base, name, args, ..
            } => {
                budget.lookup(4)?;
                if let Some(call) = tables.call_resolutions.get(&id) {
                    self.collect_method_target(
                        budget,
                        index,
                        call,
                        (*base, name.span, args),
                        occurrences,
                    )?;
                }
                self.collect_field_access(budget, index, id, *base, name.span, occurrences)?;
            }
            ast::ExprKind::Call { callee, args, .. } => {
                budget.lookup(4)?;
                if let Some(call) = tables.call_resolutions.get(&id) {
                    self.collect_call_target(budget, index, call, *callee, args, occurrences)?;
                }
            }
            _ => {}
        }
        budget.poll()
    }

    pub(super) fn imported_item_identity(
        &self,
        budget: &dyn Budget,
        index: usize,
        import: &ast::Import,
        binding: &str,
    ) -> Result<Option<Identity>, CompilerError> {
        if let Some(definition) = self.imported_type(budget, index, binding)? {
            return Ok(Some(type_identity(definition)));
        }
        let imports = &self
            .checked
            .world
            .module(checked_module_id(budget, index)?)
            .imports;
        if let Some(target) = map_get(budget, imports, binding)?
            && let Some(target) = module_index(budget, self, *target)?
        {
            return Ok(Some(Identity::Module(target)));
        }
        self.imported_interface(budget, import)
    }

    fn collect_bounds(
        &self,
        budget: &dyn Budget,
        index: usize,
        generics: &[ast::GenericParam],
        occurrences: &mut Occurrences,
        interfaces: &mut Bucket<TypeId>,
    ) -> Result<(), CompilerError> {
        for generic in generics {
            for bound in &generic.bounds {
                budget.work(1)?;
                push_slot(
                    budget,
                    &mut interfaces.values,
                    &mut interfaces.capacity,
                    *bound,
                )?;
                self.collect_interface(budget, index, *bound, occurrences)?;
            }
        }
        budget.poll()
    }

    fn effect_path_uses_import(
        &self,
        budget: &dyn Budget,
        module: ModuleId,
        target: ModuleId,
        segments: &[ast::Name],
    ) -> Result<bool, CompilerError> {
        let world = &self.checked.world;
        let Some((_, rest)) = segments.split_first() else {
            return Ok(false);
        };
        if rest.is_empty() {
            return Ok(false);
        }
        let path = dotted_path(budget, segments)?;
        let uses_import = (|| {
            if effect_lookup(budget, &world.effects, Some(module), &path)?.is_some() {
                return Ok(false);
            }
            let relative = dotted_path(budget, rest)?;
            let imported = imported_effect(budget, world, target, &relative);
            let imported = finish_owned(budget, relative, imported, |budget, relative| {
                retire_text(budget, relative)
            })?;
            Ok(imported.is_some() || effect_lookup(budget, &world.effects, None, &path)?.is_none())
        })();
        finish_owned(budget, path, uses_import, |budget, path| {
            retire_text(budget, path)
        })
    }

    /// Where the requirement its interface writes at `written` was registered.
    fn requirement_position(
        &self,
        budget: &dyn Budget,
        interface: InterfaceId,
        written: usize,
    ) -> Result<Option<u32>, CompilerError> {
        let written = u32::try_from(written).map_err(|_| budget.overflow_error())?;
        let info = self.checked.world.interface_info(interface);
        for (position, registered) in info.requirements.iter().enumerate() {
            budget.work(1)?;
            if registered.position == written {
                return u32::try_from(position)
                    .map(Some)
                    .map_err(|_| budget.overflow_error());
            }
        }
        Ok(None)
    }

    fn collect_variant_pattern(
        &self,
        budget: &dyn Budget,
        index: usize,
        (segments, args): (&[ast::Name], Option<&ast::PatArgs>),
        (enumeration, variant): (EnumId, u32),
        fields: &[(u32, PatId)],
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let labels = self
            .checked
            .world
            .enum_info(enumeration)
            .variant_labels(variant);
        if let Some(args) = args
            && !labels.is_empty()
        {
            self.collect_pattern_fields(
                budget,
                index,
                (args, fields),
                |field| {
                    labels.get(field as usize).map(|label| {
                        (
                            Identity::VariantField(enumeration, variant, field),
                            label.as_str(),
                        )
                    })
                },
                occurrences,
            )?;
        }
        if segments.len() == 3
            && let Some(identity) = self.import_identity(budget, index, &segments[0].text)?
        {
            push_reference(budget, occurrences, identity, index, segments[0].span)?;
        }
        if segments.len() > 1 {
            let qualifier = &segments[segments.len() - 2];
            let identity = if segments.len() == 2 {
                self.imported_type_identity_for(
                    budget,
                    index,
                    &qualifier.text,
                    TypeDef::Enum(enumeration),
                )?
                .unwrap_or(Identity::Enum(enumeration))
            } else {
                Identity::Enum(enumeration)
            };
            push_reference(budget, occurrences, identity, index, qualifier.span)?;
        }
        if let Some(name) = segments.last() {
            push_reference(
                budget,
                occurrences,
                Identity::Variant(enumeration, variant),
                index,
                name.span,
            )?;
        }
        Ok(())
    }

    fn collect_struct_pattern(
        &self,
        budget: &dyn Budget,
        index: usize,
        (segments, args): (&[ast::Name], Option<&ast::PatArgs>),
        structure: StructId,
        fields: &[(u32, PatId)],
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        if let Some(name) = segments.last() {
            if segments.len() == 2
                && let Some(identity) = self.import_identity(budget, index, &segments[0].text)?
            {
                push_reference(budget, occurrences, identity, index, segments[0].span)?;
            }
            let identity = if segments.len() == 1 {
                self.imported_type_identity_for(
                    budget,
                    index,
                    &name.text,
                    TypeDef::Struct(structure),
                )?
                .unwrap_or(Identity::Struct(structure))
            } else {
                Identity::Struct(structure)
            };
            push_reference(budget, occurrences, identity, index, name.span)?;
        }
        if let Some(args) = args {
            let names = &self.checked.world.struct_info(structure).fields;
            self.collect_pattern_fields(
                budget,
                index,
                (args, fields),
                |field| {
                    names
                        .get(field as usize)
                        .map(|(name, _)| (Identity::Field(structure, field), name.as_str()))
                },
                occurrences,
            )?;
        }
        Ok(())
    }

    fn collect_name_resolution(
        &self,
        budget: &dyn Budget,
        index: usize,
        expr: &ast::Expr,
        resolution: NameRes,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let Some(mut identity) = self.name_identity(budget, index, resolution, expr.span.start)?
        else {
            return Ok(());
        };
        let span = terminal_name_span(expr).unwrap_or(expr.span);
        if let (NameRes::StructCtor(structure), ast::ExprKind::Name(name)) =
            (resolution, &expr.kind)
            && let Some(import) =
                self.imported_type_identity_for(budget, index, name, TypeDef::Struct(structure))?
        {
            identity = import;
        }
        push_reference(budget, occurrences, identity, index, span)?;
        if let NameRes::Variant(enumeration, _) = resolution
            && let Some((span, bare)) = enum_qualifier(module, expr)
        {
            self.collect_enum_qualifier(budget, index, enumeration, span, bare, occurrences)?;
        }
        Ok(())
    }

    fn collect_field_access(
        &self,
        budget: &dyn Budget,
        index: usize,
        id: ExprId,
        base: ExprId,
        name: Span,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        budget.lookup(4)?;
        if let Some(field) = self.checked.module_tables[index]
            .field_resolutions
            .get(&id)
            .copied()
            && let Some(structure) = self.receiver_struct(budget, index, base)?
        {
            push_reference(
                budget,
                occurrences,
                Identity::Field(structure, field),
                index,
                name,
            )?;
        }
        self.collect_import_base(budget, index, base, occurrences)
    }

    fn collect_method_target(
        &self,
        budget: &dyn Budget,
        index: usize,
        call: &CallRes,
        (base, name, args): (ExprId, Span, &[ast::Arg]),
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        if let Some(identity) = self.target_identity(budget, call.target)? {
            push_reference(budget, occurrences, identity, index, name)?;
        }
        if let CallTarget::Variant(enumeration, _) = call.target
            && let Some((span, bare)) = qualifier_name(module.expr(base))
        {
            self.collect_enum_qualifier(budget, index, enumeration, span, bare, occurrences)?;
        }
        self.collect_call_arguments(budget, index, call.target, &call.args, args, occurrences)
    }

    fn collect_call_target(
        &self,
        budget: &dyn Budget,
        index: usize,
        call: &CallRes,
        callee: ExprId,
        args: &[ast::Arg],
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        let callee = module.expr(callee);
        if let Some(mut identity) = self.target_identity(budget, call.target)? {
            let span = terminal_name_span(callee).unwrap_or(callee.span);
            if let (CallTarget::StructCtor(structure), ast::ExprKind::Name(name)) =
                (call.target, &callee.kind)
                && let Some(import) = self.imported_type_identity_for(
                    budget,
                    index,
                    name,
                    TypeDef::Struct(structure),
                )?
            {
                identity = import;
            }
            push_reference(budget, occurrences, identity, index, span)?;
        }
        if let CallTarget::Variant(enumeration, _) = call.target
            && let Some((span, bare)) = enum_qualifier(module, callee)
        {
            self.collect_enum_qualifier(budget, index, enumeration, span, bare, occurrences)?;
        }
        self.collect_call_arguments(budget, index, call.target, &call.args, args, occurrences)
    }

    /// `declared` names a destructured field's identity and declared name.
    fn collect_pattern_fields<'declared>(
        &self,
        budget: &dyn Budget,
        index: usize,
        (args, fields): (&ast::PatArgs, &[(u32, PatId)]),
        declared: impl Fn(u32) -> Option<(Identity, &'declared str)>,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        for (field, pattern) in fields {
            budget.work(1)?;
            let mut argument = None;
            for candidate in &args.args {
                budget.work(1)?;
                if candidate.pat == *pattern {
                    argument = Some(candidate);
                    break;
                }
            }
            let Some(argument) = argument else {
                continue;
            };
            budget.work(1)?;
            let Some((identity, field_name)) = declared(*field) else {
                return Err(budget.stop_error(CompilerError::Invalidated));
            };
            if let Some(label) = &argument.label {
                push_reference(budget, occurrences, identity, index, label.span)?;
            } else if let ast::PatKind::Path {
                segments,
                args: None,
            } = &module.pat(*pattern).kind
                && let [explicit] = segments.as_slice()
            {
                let binding = self
                    .binding_identity(budget, index, &explicit.text, explicit.span.start)?
                    .unwrap_or(Identity::Binding(index, explicit.span));
                collect_shorthand(
                    budget,
                    occurrences,
                    index,
                    explicit.span,
                    (binding, &explicit.text, true),
                    (identity, field_name),
                )?;
            }
        }
        budget.poll()
    }

    fn collect_enum_qualifier(
        &self,
        budget: &dyn Budget,
        index: usize,
        enumeration: EnumId,
        span: Span,
        bare: bool,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let identity = if bare {
            self.imported_type_identity_for(
                budget,
                index,
                span.text(&self.modules[index].source),
                TypeDef::Enum(enumeration),
            )?
            .unwrap_or(Identity::Enum(enumeration))
        } else {
            Identity::Enum(enumeration)
        };
        push_reference(budget, occurrences, identity, index, span)
    }

    fn collect_import_base(
        &self,
        budget: &dyn Budget,
        index: usize,
        base: ExprId,
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        let module = &self.modules[index].lowered.module;
        budget.work(1)?;
        let ast::ExprKind::Name(name) = &module.expr(base).kind else {
            return budget.poll();
        };
        budget.lookup(4)?;
        if self.checked.module_tables[index]
            .name_resolutions
            .contains_key(&base)
        {
            return budget.poll();
        }
        if let Some(identity) = self.import_identity(budget, index, name)? {
            push_reference(budget, occurrences, identity, index, module.expr(base).span)?;
        }
        budget.poll()
    }

    fn collect_call_arguments(
        &self,
        budget: &dyn Budget,
        index: usize,
        target: CallTarget,
        sources: &[ArgSource],
        args: &[ast::Arg],
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        for (parameter, source) in sources.iter().enumerate() {
            budget.work(1)?;
            let ArgSource::Given(argument) = source else {
                continue;
            };
            if matches!(target, CallTarget::StructUpdate(_)) && *argument == 0 {
                continue;
            }
            let Some(argument) = args.get(*argument as usize) else {
                continue;
            };
            match target {
                CallTarget::Fn(function) => {
                    if let Some(label) = &argument.label
                        && let Some(identity) =
                            self.parameter_identity(budget, function, parameter)?
                    {
                        push_reference(budget, occurrences, identity, index, label.span)?;
                    }
                }
                CallTarget::StructCtor(structure) | CallTarget::StructUpdate(structure) => {
                    let field = u32::try_from(parameter).map_err(|_| budget.overflow_error())?;
                    budget.work(1)?;
                    let Some((name, _)) = self
                        .checked
                        .world
                        .struct_info(structure)
                        .fields
                        .get(field as usize)
                    else {
                        return Err(budget.stop_error(CompilerError::Invalidated));
                    };
                    self.collect_field_argument(
                        budget,
                        index,
                        argument,
                        (Identity::Field(structure, field), name.as_str()),
                        occurrences,
                    )?;
                }
                CallTarget::Variant(enumeration, variant) => {
                    let field = u32::try_from(parameter).map_err(|_| budget.overflow_error())?;
                    let Some(label) = self
                        .checked
                        .world
                        .enum_info(enumeration)
                        .variant_labels(variant)
                        .get(field as usize)
                    else {
                        continue;
                    };
                    self.collect_field_argument(
                        budget,
                        index,
                        argument,
                        (
                            Identity::VariantField(enumeration, variant, field),
                            label.as_str(),
                        ),
                        occurrences,
                    )?;
                }
                CallTarget::Builtin(_) | CallTarget::Value | CallTarget::Requirement { .. } => {}
            }
        }
        budget.poll()
    }

    fn collect_field_argument(
        &self,
        budget: &dyn Budget,
        index: usize,
        argument: &ast::Arg,
        (field_identity, field_name): (Identity, &str),
        occurrences: &mut Occurrences,
    ) -> Result<(), CompilerError> {
        if let Some(label) = &argument.label {
            push_reference(budget, occurrences, field_identity, index, label.span)?;
        } else if let ast::ExprKind::Name(explicit) =
            &self.modules[index].lowered.module.expr(argument.value).kind
        {
            let span = self.modules[index].lowered.module.expr(argument.value).span;
            budget.lookup(4)?;
            if let Some(resolution) = self.checked.module_tables[index]
                .name_resolutions
                .get(&argument.value)
                .copied()
                && let Some(identity) = self.name_identity(budget, index, resolution, span.start)?
            {
                collect_shorthand(
                    budget,
                    occurrences,
                    index,
                    span,
                    (identity, explicit, false),
                    (field_identity, field_name),
                )?;
            }
        }
        Ok(())
    }
}

pub(super) fn push(
    budget: &dyn Budget,
    occurrences: &mut Occurrences,
    identity: Identity,
    module: usize,
    span: Span,
    role: Role,
    declaration: bool,
) -> Result<(), CompilerError> {
    push_owned_node(
        budget,
        &mut occurrences.values,
        &mut occurrences.capacity,
        Occurrence {
            identity,
            module,
            span,
            role,
            declaration,
        },
    )
}

pub(super) fn checked_module_id(
    budget: &dyn Budget,
    index: usize,
) -> Result<ModuleId, CompilerError> {
    let index = index
        .checked_add(wizir::language::std_modules())
        .ok_or_else(|| budget.overflow_error())?;
    Ok(ModuleId(
        u32::try_from(index).map_err(|_| budget.overflow_error())?,
    ))
}

fn occurrence_key_bytes(
    budget: &dyn Budget,
    occurrence: &Occurrence,
) -> Result<u64, CompilerError> {
    let role = match &occurrence.role {
        Role::Token => 1,
        Role::ShorthandExplicit { field } => u64_len(budget, field.len())?
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?,
        Role::ShorthandField { explicit } => u64_len(budget, explicit.len())?
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?,
        Role::ImplicitImport { segment } => u64_len(budget, segment.len())?
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?,
        Role::Alias { segment, .. } => u64_len(budget, segment.len())?
            .checked_add(9)
            .ok_or_else(|| budget.overflow_error())?,
    };
    IDENTITY_KEY_BYTES
        .checked_add(MODULE_KEY_BYTES)
        .and_then(|value| value.checked_add(SPAN_KEY_BYTES))
        .and_then(|value| value.checked_add(role))
        .and_then(|value| value.checked_add(1))
        .ok_or_else(|| budget.overflow_error())
}

fn occurrence_cmp(left: &Occurrence, right: &Occurrence) -> Ordering {
    identity_key(left.identity)
        .cmp(&identity_key(right.identity))
        .then_with(|| left.module.cmp(&right.module))
        .then_with(|| left.span.start.cmp(&right.span.start))
        .then_with(|| left.span.end.cmp(&right.span.end))
        .then_with(|| left.role.cmp(&right.role))
        .then_with(|| left.declaration.cmp(&right.declaration))
}

fn push_declaration(
    budget: &dyn Budget,
    occurrences: &mut Occurrences,
    identity: Identity,
    module: usize,
    span: Span,
) -> Result<(), CompilerError> {
    push(
        budget,
        occurrences,
        identity,
        module,
        span,
        Role::Token,
        true,
    )
}

fn collect_struct_declaration(
    budget: &dyn Budget,
    index: usize,
    def: &ast::StructDef,
    (id, info): (StructId, &StructInfo),
    occurrences: &mut Occurrences,
) -> Result<(), CompilerError> {
    push_declaration(
        budget,
        occurrences,
        Identity::Struct(id),
        index,
        def.name.span,
    )?;
    let mut kept = info.fields.iter().map(|(name, _)| name).zip(0..).peekable();
    for declared in &def.fields {
        budget.work(1)?;
        let Some((_, field)) = kept.next_if(|(name, _)| **name == declared.name.text) else {
            continue;
        };
        push_declaration(
            budget,
            occurrences,
            Identity::Field(id, field),
            index,
            declared.name.span,
        )?;
    }
    Ok(())
}

fn collect_enum_declaration(
    budget: &dyn Budget,
    index: usize,
    def: &ast::EnumDef,
    (id, info): (EnumId, &EnumInfo),
    occurrences: &mut Occurrences,
) -> Result<(), CompilerError> {
    push_declaration(
        budget,
        occurrences,
        Identity::Enum(id),
        index,
        def.name.span,
    )?;
    let mut kept = info
        .variants
        .iter()
        .map(|(name, _)| name)
        .zip(0..)
        .peekable();
    for declared in &def.variants {
        budget.work(1)?;
        let Some((_, variant)) = kept.next_if(|(name, _)| **name == declared.name.text) else {
            continue;
        };
        push_declaration(
            budget,
            occurrences,
            Identity::Variant(id, variant),
            index,
            declared.name.span,
        )?;
        for (field, label) in declared.labels.iter().enumerate() {
            budget.work(1)?;
            let field = u32::try_from(field).map_err(|_| budget.overflow_error())?;
            push_declaration(
                budget,
                occurrences,
                Identity::VariantField(id, variant, field),
                index,
                label.span,
            )?;
        }
    }
    Ok(())
}

fn push_reference(
    budget: &dyn Budget,
    occurrences: &mut Occurrences,
    identity: Identity,
    module: usize,
    span: Span,
) -> Result<(), CompilerError> {
    push(
        budget,
        occurrences,
        identity,
        module,
        span,
        Role::Token,
        false,
    )
}

fn collect_generic_declarations(
    budget: &dyn Budget,
    index: usize,
    generics: &[ast::GenericParam],
    occurrences: &mut Occurrences,
) -> Result<(), CompilerError> {
    for generic in generics {
        budget.work(1)?;
        push_declaration(
            budget,
            occurrences,
            Identity::Generic(index, generic.name.span),
            index,
            generic.name.span,
        )?;
    }
    budget.poll()
}

fn terminal_name_span(expr: &ast::Expr) -> Option<Span> {
    match &expr.kind {
        ast::ExprKind::Name(_) => Some(expr.span),
        ast::ExprKind::Field { name, .. } | ast::ExprKind::MethodCall { name, .. } => {
            Some(name.span)
        }
        _ => None,
    }
}

fn enum_qualifier(module: &ast::Module, expr: &ast::Expr) -> Option<(Span, bool)> {
    match &expr.kind {
        ast::ExprKind::Field { base, .. } | ast::ExprKind::MethodCall { base, .. } => {
            qualifier_name(module.expr(*base))
        }
        _ => None,
    }
}

fn qualifier_name(base: &ast::Expr) -> Option<(Span, bool)> {
    let span = terminal_name_span(base)?;
    Some((span, matches!(base.kind, ast::ExprKind::Name(_))))
}

fn collect_shorthand(
    budget: &dyn Budget,
    occurrences: &mut Occurrences,
    index: usize,
    span: Span,
    (explicit, explicit_text, declaration): (Identity, &str, bool),
    (field, field_name): (Identity, &str),
) -> Result<(), CompilerError> {
    push(
        budget,
        occurrences,
        explicit,
        index,
        span,
        Role::ShorthandExplicit {
            field: copy_prepaid_text(budget, field_name)?,
        },
        declaration,
    )?;
    push(
        budget,
        occurrences,
        field,
        index,
        span,
        Role::ShorthandField {
            explicit: copy_prepaid_text(budget, explicit_text)?,
        },
        false,
    )
}
